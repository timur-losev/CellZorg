// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/search/slice/: SliceBuilder, SliceQuery, TermsSliceQuery,
//   DocValuesSliceQuery, DocIdSliceQuery;
//   server/.../search/SearchService.java (parseSource: the slice's shard optimization by index version);
//   server/.../search/DefaultSearchContext.java (preProcess: index.max_slices_per_scroll; buildFilteredQuery)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The search body's `slice` (sliced scroll): parsed with the body, checked
// on each shard as SearchService.parseSource rebuilds it, and turned into
// a filter of the shard's documents. A slice of a whole index hashes each
// document's `_id` term (murmur3, seed 7919) or the values of a numeric
// doc-values field (hppc's BitMixer) and keeps the documents whose hash is
// the slice's id modulo the number of slices: which documents a slice
// returns is a response contract.

use std::any::Any;
use std::collections::BTreeMap;
use std::sync::Arc;

use core_codec_lucene::bit_mixer;
use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::search::{CustomQuery, Query, ReaderRewrite};
use core_codec_lucene::string_helper::murmurhash3_x86_32;
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;

use crate::aliases::{unknown_field, xcp};
use crate::dsl::{FieldKind, FieldTypes};

/// IndexVersions.SHARD_OBLIVIOUS_SLICING: a scroll over an index created
/// at or after it slices every shard alike, never by shard.
pub(crate) const SHARD_OBLIVIOUS_SLICING: i32 = 9_099_000;

/// IndexSettings.MAX_SLICES_PER_SCROLL
pub(crate) const INDEX_MAX_SLICES_PER_SCROLL: &str = "index.max_slices_per_scroll";

/// TermsSliceQuery.SEED: a fixed seed, so that every copy of a shard
/// slices alike
const TERMS_SEED: i32 = 7919;

/// A SliceBuilder as the body gave it (-1: not given).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SliceSpec {
    pub field: Option<String>,
    pub id: i32,
    pub max: i32,
}

/// SliceBuilder.fromXContent: an ObjectParser over `field` (a string),
/// `id` and `max` (ints), each setter checking the two numbers against
/// each other as they arrive.
pub(crate) fn parse(node: &JNode) -> Result<SliceSpec, EsException> {
    const DECLARED: &[&str] = &["field", "id", "max"];
    let JVal::Obj(fields) = &node.val else { unreachable!("the body reads `slice` from an object only") };
    let mut spec = SliceSpec { field: None, id: -1, max: -1 };
    for (name, v) in fields {
        let at = (v.line, v.column);
        if !DECLARED.contains(&name.as_str()) {
            return Err(xcp(v.key.unwrap_or(at), unknown_field("slice", name, DECLARED)));
        }
        // ObjectParser.ValueType: STRING reads a string, INT a number or a
        // string
        let supported = match name.as_str() {
            "field" => matches!(v.val, JVal::Str(_)),
            _ => matches!(v.val, JVal::Num { .. } | JVal::Str(_)),
        };
        if !supported {
            return Err(xcp(at, format!("[slice] {name} doesn't support values of type: {}", v.val.token_name())));
        }
        let set = match name.as_str() {
            "field" => {
                spec.field = v.val.text();
                Ok(())
            }
            "id" => crate::documents::int_value(v).and_then(|id| set_id(&mut spec, id)),
            _ => crate::documents::int_value(v).and_then(|max| set_max(&mut spec, max)),
        };
        set.map_err(|e| xcp(at, format!("[slice] failed to parse field [{name}]")).with_cause(e))?;
    }
    Ok(spec)
}

/// SliceBuilder.setId
fn set_id(spec: &mut SliceSpec, id: i32) -> Result<(), EsException> {
    if id < 0 {
        return Err(EsException::illegal_argument("id must be greater than or equal to 0"));
    }
    if spec.max != -1 && id >= spec.max {
        return Err(EsException::illegal_argument("max must be greater than id"));
    }
    spec.id = id;
    Ok(())
}

/// SliceBuilder.setMax
fn set_max(spec: &mut SliceSpec, max: i32) -> Result<(), EsException> {
    if max <= 1 {
        return Err(EsException::illegal_argument("max must be greater than 1"));
    }
    if spec.id != -1 && spec.id >= max {
        return Err(EsException::illegal_argument("max must be greater than id"));
    }
    spec.max = max;
    Ok(())
}

impl SliceSpec {
    /// SearchService.parseSource: SliceBuilder.withShardOptimization /
    /// withoutShardOptimization rebuild the slice through its checking
    /// constructor (an id or a max the body left out fails here, on the
    /// shard).
    pub(crate) fn rebuilt(&self) -> Result<(), EsException> {
        let mut fresh = SliceSpec { field: self.field.clone(), id: -1, max: -1 };
        set_id(&mut fresh, self.id)?;
        set_max(&mut fresh, self.max)
    }

    /// DefaultSearchContext.preProcess: a scroll's slices against the
    /// index's limit.
    pub(crate) fn check_limit(&self, limit: usize) -> Result<(), EsException> {
        if self.max as i64 > limit as i64 {
            return Err(EsException::illegal_argument(format!(
                "The number of slices [{}] is too large. It must be less than [{limit}]. This limit can be set by \
                 changing the [{INDEX_MAX_SLICES_PER_SCROLL}] index level setting.",
                self.max
            )));
        }
        Ok(())
    }

    /// SliceBuilder.createSliceQuery's checks of the field, against the
    /// index's field types: what the slice hashes.
    /// `slice_enabled`: the index is slice-enabled, so only the _id search
    /// terms are hashed (TermFilter.SLICED_ID_TERMS).
    pub(crate) fn hashing(&self, types: &FieldTypes, is_scroll: bool, slice_enabled: bool) -> Result<Hashing, EsException> {
        match self.field.as_deref() {
            // DocIdSliceQuery: a point in time search
            None if !is_scroll => Ok(Hashing::DocId),
            None | Some("_id") if slice_enabled => Ok(Hashing::SlicedIdTerms),
            None | Some("_id") => Ok(Hashing::IdTerms),
            Some(field) => {
                if !types.is_metadata(field) && !types.is_field_mapped(field) {
                    return Err(EsException::illegal_argument(format!("field {field} not found")));
                }
                if numeric_doc_values(types, field) {
                    // DocValuesSliceQuery reads the field by the name the
                    // slice gave
                    Ok(Hashing::DocValues(field.to_string()))
                } else {
                    Err(EsException::illegal_argument(format!("cannot load numeric doc values on {field}")))
                }
            }
        }
    }

    /// SliceBuilder.toFilter on the shard at `shard_index` of the request's
    /// `num_shards` (ShardSearchRequest.shardRequestIndex and
    /// numberOfShards); `by_shard`: the slice may give whole shards to a
    /// slice (optimizeByShard). Query::MatchNone: the shard is not part of
    /// the slice (buildFilteredQuery then runs nothing else).
    pub(crate) fn to_filter(&self, hashing: &Hashing, by_shard: bool, shard_index: usize, num_shards: usize) -> Query {
        let (id, max) = (self.id as usize, self.max as usize);
        if num_shards == 1 || !by_shard {
            return slice_query(hashing, self.id, self.max);
        }
        if max > num_shards {
            // more slices than shards: a shard belongs to the slices of its
            // position, which split its documents among themselves
            let target_shard = id % num_shards;
            if target_shard != shard_index {
                // NOT_PART_OF_SLICE: "this shard is not part of the slice"
                return Query::MatchNone;
            }
            let mut slices_in_shard = max / num_shards;
            if max % num_shards > target_shard {
                slices_in_shard += 1;
            }
            if slices_in_shard == 1 {
                // Queries.ALL_DOCS_INSTANCE
                return Query::MatchAll;
            }
            return slice_query(hashing, (id / num_shards) as i32, slices_in_shard as i32);
        }
        // as many shards as slices or more: whole shards per slice
        if id != shard_index % max {
            return Query::MatchNone;
        }
        Query::MatchAll
    }
}

/// What a slice of an index's documents hashes (createSliceQuery):
/// TermsSliceQuery over `_id` (every term, TermFilter.ALL_TERMS; in a
/// slice-enabled index the per-document search terms, SLICED_ID_TERMS) or
/// DocValuesSliceQuery.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Hashing {
    IdTerms,
    /// TermFilter.SLICED_ID_TERMS: the terms whose last byte is `#` (a
    /// compound term ends with a character of its slice, never `#`)
    SlicedIdTerms,
    DocValues(String),
    /// DocIdSliceQuery: a contiguous range of the reader's doc ids (a
    /// point in time search without a field)
    DocId,
}

/// IndexNumericFieldData: the field types whose search field data reads
/// numeric doc values (MappedFieldType.hasDocValues first).
fn numeric_doc_values(types: &FieldTypes, field: &str) -> bool {
    if types.is_metadata(field) {
        // SeqNoFieldMapper and VersionFieldMapper's types: sorted numeric
        // field data
        return matches!(field, "_seq_no" | "_version");
    }
    match types.mapped(field) {
        Some(f) => f.doc_values && matches!(f.kind, FieldKind::Number(_) | FieldKind::Date(..) | FieldKind::Boolean),
        None => false,
    }
}

fn slice_query(hashing: &Hashing, id: i32, max: i32) -> Query {
    Query::Custom(CustomQuery(Arc::new(SliceQuery { hashing: hashing.clone(), id, max })))
}

/// TermsSliceQuery / DocValuesSliceQuery: the documents of each segment
/// whose hash falls in the slice, resolved against the reader.
#[derive(Debug)]
struct SliceQuery {
    hashing: Hashing,
    id: i32,
    max: i32,
}

impl SliceQuery {
    /// SliceQuery.contains: Math.floorMod(value, max) == id
    fn contains(&self, value: i64) -> bool {
        value.rem_euclid(self.max as i64) == self.id as i64
    }
}

impl ReaderRewrite for SliceQuery {
    /// The matching documents of every segment, constant score (the slice
    /// is only ever a filter).
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        let mut by_segment: BTreeMap<String, Vec<(i32, f32)>> = BTreeMap::new();
        // DocIdSliceQuery.createWeight: the slice's share of the reader's
        // maxDoc, the first `remainder` slices one larger
        let max_doc: i32 = reader.leaves.iter().map(|l| l.seg.max_doc).sum();
        let (remainder, quotient) = (max_doc % self.max, max_doc / self.max);
        let (slice_start, slice_size) = if self.id < remainder {
            ((quotient + 1) * self.id, quotient + 1)
        } else {
            (remainder * (quotient + 1) + (self.id - remainder) * quotient, quotient)
        };
        for leaf in reader.leaves.iter_mut() {
            let mut docs: Vec<i32> = Vec::new();
            match &self.hashing {
                // TermsSliceQuery.build: each term's documents when the
                // term hashes into the slice (documents without a term are
                // in no slice)
                Hashing::IdTerms | Hashing::SlicedIdTerms => {
                    let sliced = self.hashing == Hashing::SlicedIdTerms;
                    let states: Vec<_> = match leaf.seg.field_data("_id")? {
                        Some(data) => data
                            .terms
                            .iter()
                            .filter(|(term, _)| !sliced || term.last() == Some(&b'#'))
                            .filter(|(term, _)| self.contains(murmurhash3_x86_32(term, TERMS_SEED) as i64))
                            .map(|(_, state)| state.clone())
                            .collect(),
                        None => Vec::new(),
                    };
                    for state in states {
                        docs.extend(leaf.seg.postings("_id", &state)?.into_iter().map(|(doc, _)| doc));
                    }
                    docs.sort_unstable();
                    docs.dedup();
                }
                // DocValuesSliceQuery: a document with values when one of
                // them mixes into the slice, one without as the value 0
                Hashing::DocId => {
                    let (leaf_start, leaf_end) = (leaf.doc_base, leaf.doc_base + leaf.seg.max_doc);
                    let start = leaf_start.max(slice_start) - leaf.doc_base;
                    let end = leaf_end.min(slice_start + slice_size) - leaf.doc_base;
                    docs.extend(start..end.max(start));
                }
                Hashing::DocValues(field) => {
                    let values = leaf.seg.numeric_dv_by_doc(field)?;
                    for doc in 0..leaf.seg.max_doc {
                        let matches = match values.as_ref().map(|v| &v[doc as usize]).filter(|v| !v.is_empty()) {
                            Some(values) => values.iter().any(|&v| self.contains(bit_mixer::mix(v) as i64)),
                            None => self.contains(0),
                        };
                        if matches {
                            docs.push(doc);
                        }
                    }
                }
            }
            if !docs.is_empty() {
                by_segment.insert(leaf.seg.seg_name.clone(), docs.into_iter().map(|d| (d, 1.0)).collect());
            }
        }
        Ok(Query::DocScores(Arc::new(by_segment)))
    }

    /// SliceQuery.equals (TermsSliceQuery adds its term filter, always
    /// ALL_TERMS here)
    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other
            .as_any()
            .downcast_ref::<SliceQuery>()
            .is_some_and(|o| self.hashing == o.hashing && self.id == o.id && self.max == o.max)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use es_data::json::parse as parse_json;

    fn parsed(body: &str) -> Result<SliceSpec, EsException> {
        parse(&parse_json(body.as_bytes()).expect("json"))
    }

    #[test]
    fn setters_check_each_other() {
        assert_eq!(parsed(r#"{"id": "0", "max": 2}"#).unwrap(), SliceSpec { field: None, id: 0, max: 2 });
        let e = parsed(r#"{"max": 2, "id": 2}"#).unwrap_err();
        assert_eq!(e.reason, "[1:18] [slice] failed to parse field [id]");
        assert_eq!(e.caused_by.as_ref().unwrap().reason, "max must be greater than id");
        let e = parsed(r#"{"id": 3, "max": 3}"#).unwrap_err();
        assert_eq!(e.caused_by.as_ref().unwrap().reason, "max must be greater than id");
        let e = parsed(r#"{"max": 1}"#).unwrap_err();
        assert_eq!(e.caused_by.as_ref().unwrap().reason, "max must be greater than 1");
        let e = parsed(r#"{"id": -1}"#).unwrap_err();
        assert_eq!(e.caused_by.as_ref().unwrap().reason, "id must be greater than or equal to 0");
        // a missing id or max fails only when the shard rebuilds the slice
        let spec = parsed(r#"{"max": 3}"#).unwrap();
        assert_eq!(spec.rebuilt().unwrap_err().reason, "id must be greater than or equal to 0");
        let spec = parsed(r#"{"id": 0}"#).unwrap();
        assert_eq!(spec.rebuilt().unwrap_err().reason, "max must be greater than 1");
        let e = parsed(r#"{"field": 1}"#).unwrap_err();
        assert_eq!(e.reason, "[1:11] [slice] field doesn't support values of type: VALUE_NUMBER");
    }

    #[test]
    fn whole_shards_go_to_slices() {
        let spec = SliceSpec { field: None, id: 1, max: 2 };
        // two slices over four shards: the odd shards
        let kept: Vec<bool> =
            (0..4).map(|s| spec.to_filter(&Hashing::IdTerms, true, s, 4) == Query::MatchAll).collect();
        assert_eq!(kept, [false, true, false, true]);
        // five slices over two shards: slice 1 is the second of shard 1's two
        let spec = SliceSpec { field: None, id: 1, max: 5 };
        assert_eq!(spec.to_filter(&Hashing::IdTerms, true, 0, 2), Query::MatchNone);
        assert_eq!(spec.to_filter(&Hashing::IdTerms, true, 1, 2), slice_query(&Hashing::IdTerms, 0, 2));
        // three slices over two shards: slice 1 has shard 1 alone
        let spec = SliceSpec { field: None, id: 1, max: 3 };
        assert_eq!(spec.to_filter(&Hashing::IdTerms, true, 1, 2), Query::MatchAll);
    }

    #[test]
    fn floor_mod() {
        let q = SliceQuery { hashing: Hashing::IdTerms, id: 1, max: 3 };
        assert!(q.contains(-2));
        assert!(q.contains(4));
        assert!(!q.contains(-1));
    }
}
