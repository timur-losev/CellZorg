// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/shard/ShardSplittingQuery.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The documents of one segment that a split's target shard does not own:
// a split copies every source segment to each of its targets, and each
// target then deletes what routes elsewhere. JVM artifact: the query, its
// weight and scorer only carry a per-segment bit set to
// IndexWriter.deleteDocuments; here the segment's documents to delete are
// computed directly and handed to the writer as hard deletes.
//
// The query reads the _id and _routing terms, which nested documents share
// with their root; this node's _id postings are in ES87BloomFilter, which
// its readers do not enumerate, so the roots' stored _id and _routing
// decide instead, and a deleted root takes its nested documents with it
// (markChildDocs), the same documents the terms select. A root without an
// _id (a no-op tombstone) has no term to match and stays.
//
// Scope: unpartitioned routing (the only routing this node serves, see
// routing.rs); a partitioned index's stored-fields visitor is not ported.

use core_codec_lucene::reader::SegmentHandle;
use core_codec_lucene::stored_fields::StoredValue;

use crate::routing::IndexRouting;

type BoxErr = Box<dyn std::error::Error + Send + Sync>;

/// What a target shard of a split keeps: IndexRouting.shardMatcherForSplit
/// over the target index's routing, the mapping's `_routing.required` and
/// whether it maps nested objects.
pub struct SplitFilter<'a> {
    pub routing: &'a IndexRouting,
    pub shard: u32,
    pub routing_required: bool,
    pub has_nested: bool,
}

impl SplitFilter<'_> {
    fn keeps(&self, id: &str, routing: Option<&str>) -> bool {
        self.routing.shard_id(id, routing) == self.shard
    }

    /// The segment's documents to delete, ascending.
    pub fn deletes(&self, handle: &mut SegmentHandle) -> Result<Vec<i32>, BoxErr> {
        let max_doc = handle.max_doc as usize;
        let number = |n: &str| handle.field(n).map(|f| f.number);
        let (id_no, routing_no) = (number("_id"), number("_routing"));
        // Queries.newNonNestedFilter: the root documents carry the primary
        // term
        let parents: Vec<bool> = match handle.numeric_dv_by_doc("_primary_term")? {
            Some(by_doc) => by_doc.iter().map(|v| !v.is_empty()).collect(),
            None => vec![true; max_doc],
        };
        let mut matching = vec![false; max_doc];
        for (doc, fields) in handle.stored_documents()?.into_iter().enumerate() {
            if !parents[doc] {
                continue;
            }
            let mut id = None;
            let mut routing = None;
            for f in fields {
                match f.value {
                    StoredValue::Binary(b) if Some(f.field_number) == id_no => id = Some(es_codec::uid::decode_id(&b)),
                    StoredValue::Str(r) if Some(f.field_number) == routing_no => routing = Some(r),
                    _ => {}
                }
            }
            // a document with a routing value goes by its routing; one
            // without, by its id (ShardSplittingQuery, unless the mapping
            // requires routing: then only nested documents lack one)
            let delete = match (&routing, &id) {
                (Some(r), _) => !self.keeps("", Some(r)),
                (None, Some(id)) if !self.routing_required || routing_no.is_none() => !self.keeps(id, None),
                _ => false,
            };
            matching[doc] = delete;
        }
        if self.has_nested {
            mark_child_docs(&parents, &mut matching);
        }
        Ok(matching.iter().enumerate().filter(|(_, m)| **m).map(|(d, _)| d as i32).collect())
    }
}

/// ShardSplittingQuery.markChildDocs: the nested documents of a deleted
/// root (they come right before it) go with it.
fn mark_child_docs(parents: &[bool], matching: &mut [bool]) {
    for doc in 0..matching.len() {
        if matching[doc] && parents[doc] {
            let mut child = doc;
            while child > 0 && !parents[child - 1] {
                child -= 1;
                matching[child] = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleted_roots_take_their_nested_documents() {
        // docs 0-1 nested under root 2, doc 3 nested under root 4
        let parents = [false, false, true, false, true];
        let mut matching = [false, false, true, false, false];
        mark_child_docs(&parents, &mut matching);
        assert_eq!(matching, [true, true, true, false, false]);
    }
}
