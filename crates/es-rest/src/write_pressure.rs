// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/bulk/BulkRequest.java, action/bulk/BulkShardRequest.java (ramBytesUsed,
//     maxOperationSizeInBytes, largestOperationSize), action/bulk/BulkItemRequest.java,
//   action/index/IndexRequest.java, action/delete/DeleteRequest.java,
//     action/update/UpdateRequest.java (ramBytesUsed)
//   action/bulk/TransportAbstractBulkAction.java (doExecute: the coordinating stage),
//     action/bulk/TransportBulkAction.java (isOnlySystem),
//     action/bulk/IncrementalBulkService.java (internalAddItems: a streamed REST bulk)
//   action/support/replication/TransportWriteAction.java (checkPrimaryLimits, force),
//     action/bulk/TransportShardBulkAction.java (primaryOperationSize and count,
//     getMaxOperationMemoryOverhead, the primary's expansion)
// and Lucene 10.5.2 (Apache-2.0) core/src/java/org/apache/lucene/util/RamUsageEstimator.java
// (sizeOf(String), alignObjectSize).
//
// What a write request charges to the node's indexing pressure: the
// requests' memory as Elasticsearch estimates it (the shallow size of each
// request object, its id string and its source bytes).

use es_index::errors::EsException;
use es_index::indexing_pressure::{service, Coordinating, PrimaryExpansion, PrimaryLocal};

use crate::action::Node;
use crate::documents::WriteItem;

// RamUsageEstimator.shallowSizeOfInstance of the request classes, as the
// reference JVM computes them (HotSpot, 64 bits, compressed references and
// class pointers, 8-byte alignment: every heap below 32 GB). These sizes
// are part of the figures the statistics report.
/// BulkRequest
pub(crate) const BULK_REQUEST_SHALLOW_SIZE: i64 = 96;
/// BulkShardRequest
const BULK_SHARD_REQUEST_SHALLOW_SIZE: i64 = 80;
/// BulkItemRequest
const BULK_ITEM_REQUEST_SHALLOW_SIZE: i64 = 24;
/// IndexRequest
pub(crate) const INDEX_REQUEST_SHALLOW_SIZE: i64 = 152;
/// DeleteRequest
const DELETE_REQUEST_SHALLOW_SIZE: i64 = 104;
/// UpdateRequest
pub(crate) const UPDATE_REQUEST_SHALLOW_SIZE: i64 = 112;
/// RamUsageEstimator.STRING_SIZE (String's shallow size) and
/// NUM_BYTES_ARRAY_HEADER on that JVM
const STRING_SIZE: i64 = 24;
const NUM_BYTES_ARRAY_HEADER: i64 = 16;
/// TransportShardBulkAction.MAX_EXPANDED_OPERATION_MEMORY_OVERHEAD_FACTOR
const MAX_EXPANDED_OPERATION_MEMORY_OVERHEAD_FACTOR: i64 = 4;

/// RamUsageEstimator.sizeOf(String): a char per UTF-16 unit, aligned to 8
pub(crate) fn size_of_string(s: Option<&str>) -> i64 {
    match s {
        None => 0,
        Some(s) => {
            let size = STRING_SIZE + NUM_BYTES_ARRAY_HEADER + 2 * s.encode_utf16().count() as i64;
            (size + 7) / 8 * 8
        }
    }
}

/// DocWriteRequest.ramBytesUsed of an item
fn item_ram_bytes_used(item: &WriteItem) -> i64 {
    match &item.update {
        Some(u) => u.ram_bytes_used(),
        None if item.delete => DELETE_REQUEST_SHALLOW_SIZE + size_of_string(item.id.as_deref()),
        None => INDEX_REQUEST_SHALLOW_SIZE + size_of_string(item.id.as_deref()) + item.source.len() as i64,
    }
}

/// How the request's coordinating stage is charged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordinatingCharge {
    /// a BulkRequest (the single-document APIs, internal writes): its
    /// shallow size and its items, forced when every item writes to a
    /// system index
    Request,
    /// a streamed REST bulk (IncrementalBulkService): its items' sizes,
    /// never forced
    Streamed,
}

/// TransportBulkAction.isOnlySystem: every item's target is a system
/// index, data stream or alias (by name when it does not exist)
fn is_only_system(node: &Node, items: &[WriteItem]) -> bool {
    let mut project = None;
    let mut seen: Vec<&str> = Vec::new();
    for item in items {
        let name = item.index.as_str();
        if seen.contains(&name) {
            continue;
        }
        seen.push(name);
        let system = match node.resolve(name) {
            Some(crate::action::Resolved::Managed(svc)) => svc.is_system(),
            Some(crate::action::Resolved::Static(_)) => false,
            None => {
                let p = project.get_or_insert_with(|| crate::resolver::Project::from_node(node).ok());
                match p.as_ref().and_then(|p| p.abstraction_is_system(name)) {
                    Some(system) => system,
                    None => crate::features::is_system_name(name),
                }
            }
        };
        if !system {
            return false;
        }
    }
    true
}

/// The coordinating stage of a write request, held until it answers.
pub(crate) fn mark_coordinating(
    node: &Node,
    items: &[WriteItem],
    charge: CoordinatingCharge,
) -> Result<Coordinating<'static>, EsException> {
    let items_bytes: i64 = items.iter().map(item_ram_bytes_used).sum();
    let (bytes, force) = match charge {
        CoordinatingCharge::Request => (BULK_REQUEST_SHALLOW_SIZE + items_bytes, is_only_system(node, items)),
        CoordinatingCharge::Streamed => (items_bytes, false),
    };
    service().mark_coordinating_operation_started(items.len() as i64, bytes, force)
}

/// checkPrimaryLimits of a shard request on this node (its coordinating
/// node): BulkShardRequest.ramBytesUsed as primary bytes, and the largest
/// item against the operation size limit.
pub(crate) fn mark_primary_local(items: &[&WriteItem]) -> Result<PrimaryLocal<'static>, EsException> {
    let item_sizes = items.iter().map(|i| BULK_ITEM_REQUEST_SHALLOW_SIZE + item_ram_bytes_used(i));
    let bytes = BULK_SHARD_REQUEST_SHALLOW_SIZE + item_sizes.clone().sum::<i64>();
    let largest = item_sizes.max().unwrap_or(0);
    // TransportShardBulkAction.primaryAllowsOperationsBeyondSizeLimit: false
    service().mark_primary_operation_local_to_coordinating_node_started(items.len() as i64, bytes, largest, false)
}

/// The memory a shard request's operations may expand to on the primary:
/// four times its largest source (an update item's partial document).
/// `system`: the shard is a system index's (TransportWriteAction.force).
pub(crate) fn track_primary_expansion(items: &[&WriteItem], system: bool) -> Result<PrimaryExpansion<'static>, EsException> {
    let max_operation_size = items
        .iter()
        .map(|i| match &i.update {
            Some(u) => u.doc_size_in_bytes() as i64,
            None if i.delete => 0,
            None => i.source.len() as i64,
        })
        .max()
        .unwrap_or(0);
    service().track_primary_operation_expansion(
        items.len() as i64,
        max_operation_size * MAX_EXPANDED_OPERATION_MEMORY_OVERHEAD_FACTOR,
        system,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_are_sized_as_utf16_chars() {
        assert_eq!(size_of_string(None), 0);
        assert_eq!(size_of_string(Some("1")), 48);
        assert_eq!(size_of_string(Some("12345")), 56);
        assert_eq!(size_of_string(Some("abcdefghijklmnopqrst")), 80);
        // one UTF-16 unit for é, two for an emoji
        assert_eq!(size_of_string(Some("é")), 48);
        assert_eq!(size_of_string(Some("😀😀😀😀")), 56);
    }

    #[test]
    fn items_are_sized_as_their_requests() {
        let mut index = WriteItem::new("i".into());
        index.id = Some("1".into());
        index.source = br#"{"a":1}"#.to_vec();
        // the reference node's coordinating bytes for PUT /i/_doc/1 {"a":1}
        assert_eq!(BULK_REQUEST_SHALLOW_SIZE + item_ram_bytes_used(&index), 303);
        let mut delete = WriteItem::new("i".into());
        delete.id = Some("1".into());
        delete.delete = true;
        assert_eq!(BULK_REQUEST_SHALLOW_SIZE + item_ram_bytes_used(&delete), 248);
    }
}
