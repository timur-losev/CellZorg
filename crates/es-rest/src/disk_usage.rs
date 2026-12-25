// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/indices/RestAnalyzeIndexDiskUsageAction.java,
//   action/admin/indices/diskusage/AnalyzeIndexDiskUsageRequest.java,
//   action/admin/indices/diskusage/TransportAnalyzeIndexDiskUsageAction.java
//     (the shards, the blocks, newResponse),
//   action/admin/indices/diskusage/AnalyzeIndexDiskUsageResponse.java,
//   action/admin/indices/diskusage/IndexDiskUsageStats.java (toXContent),
//   action/support/broadcast/BaseBroadcastResponse.java and
//   rest/action/RestActions.java (the shards header)
//
// POST /{index}/_disk_usage: the disk usage of each field of each index,
// summed over the index's shards (es_index's disk_usage analyzes one
// shard's last commit).

use std::collections::BTreeMap;

use es_index::blocks::BlockLevel;
use es_index::byte_size::ByteSizeValue;
use es_index::disk_usage::{IndexDiskUsageStats, PerFieldDiskUsage};
use es_index::errors::EsException;
use es_index::stats::XContentBuilder;

use crate::action::Node;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::resolver::{concrete_index_names, Project};
use crate::rest::{parse_boolean, RestRequest};

/// AnalyzeIndexDiskUsageRequest.DEFAULT_INDICES_OPTIONS:
/// IndicesOptions.fromOptions(false, false, true, true).
const DEFAULT_INDICES_OPTIONS: IndicesOptions = IndicesOptions {
    ignore_unavailable: false,
    allow_no_indices: false,
    match_open: true,
    match_closed: true,
    include_hidden: false,
    ..IndicesOptions::STRICT_EXPAND_OPEN
};

/// RestAnalyzeIndexDiskUsageAction.prepareRequest, then
/// TransportAnalyzeIndexDiskUsageAction.
pub fn analyze_disk_usage(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    // Booleans.parseBoolean(param, false): a value without text is false
    let run = match req.param("run_expensive_tasks") {
        Some(v) if v.chars().any(|c| !c.is_whitespace()) => parse_boolean(&v)?,
        _ => false,
    };
    if !run {
        return Err(EsException::illegal_argument(
            "analyzing the disk usage of an index is expensive and resource-intensive, \
             the parameter [run_expensive_tasks] must be set to [true] in order for the task to be performed.",
        ));
    }
    let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
    let options = IndicesOptions::from_request(req, DEFAULT_INDICES_OPTIONS)?;
    let flush = req.param_as_bool("flush", true)?;
    req.finish_prepare()?;
    // validate()
    if expressions.is_empty() {
        return Err(EsException::validation(&["indices must be specified for disk usage request".to_string()]));
    }

    // TransportBroadcastAction: the concrete indices, then the
    // METADATA_READ blocks on them (no global block exists on this node)
    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, true, &expressions)?;
    project.check_blocks(BlockLevel::MetadataRead, &names)?;
    let indices = node.indices_service()?;
    // shards(): one group per shard of each index, each answered by its
    // copy on this node
    let mut services = Vec::with_capacity(names.len());
    for name in &names {
        let Some(svc) = indices.get(name) else {
            return Err(EsException::not_supported(format!(
                "the disk usage of index [{name}], served read-only from its directory, is not supported yet"
            )));
        };
        services.push((name.clone(), svc));
    }
    let (mut total, mut successful) = (0u32, 0u32);
    let mut combined: BTreeMap<String, IndexDiskUsageStats> = BTreeMap::new();
    for (name, svc) in services {
        total += svc.number_of_shards();
        for (_, stats) in svc.analyze_disk_usage(flush)? {
            successful += 1;
            combined.entry(name.clone()).or_default().add(&stats);
        }
    }
    Ok(Response::json(200, render(total, successful, &combined)))
}

/// BaseBroadcastResponse's shards header, then
/// AnalyzeIndexDiskUsageResponse.addCustomXContentFields: each index by
/// name (Map.Entry.comparingByKey).
fn render(total: u32, successful: u32, combined: &BTreeMap<String, IndexDiskUsageStats>) -> String {
    let mut b = XContentBuilder::new(false);
    b.start_object(None);
    b.start_object(Some("_shards"));
    b.field_i64("total", total as i64);
    b.field_i64("successful", successful as i64);
    b.field_i64("failed", 0);
    b.end_object();
    let mut entries: Vec<(&String, &IndexDiskUsageStats)> = combined.iter().collect();
    entries.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    for (name, stats) in entries {
        b.start_object(Some(name));
        stats_xcontent(&mut b, stats);
        b.end_object();
    }
    b.end_object();
    b.into_string()
}

/// builder.field(name, ByteSizeValue): its toString, whatever `human` says.
fn byte_size(b: &mut XContentBuilder, name: &str, bytes: u64) {
    b.field_str(name, &ByteSizeValue::of_bytes(bytes as i64).to_java_string());
}

/// IndexDiskUsageStats.toXContent
fn stats_xcontent(b: &mut XContentBuilder, stats: &IndexDiskUsageStats) {
    byte_size(b, "store_size", stats.index_size_in_bytes);
    b.field_i64("store_size_in_bytes", stats.index_size_in_bytes as i64);
    b.start_object(Some("all_fields"));
    per_field_xcontent(b, &stats.total());
    b.end_object();
    b.start_object(Some("fields"));
    for (name, usage) in stats.sorted_fields() {
        b.start_object(Some(name));
        per_field_xcontent(b, usage);
        b.end_object();
    }
    b.end_object();
}

/// PerFieldDiskUsage.toXContent
fn per_field_xcontent(b: &mut XContentBuilder, u: &PerFieldDiskUsage) {
    let pair = |b: &mut XContentBuilder, name: &str, bytes: u64| {
        byte_size(b, name, bytes);
        b.field_i64(&format!("{name}_in_bytes"), bytes as i64);
    };
    byte_size(b, "total", u.total());
    b.field_i64("total_in_bytes", u.total() as i64);
    b.start_object(Some("inverted_index"));
    byte_size(b, "total", u.inverted_index);
    b.field_i64("total_in_bytes", u.inverted_index as i64);
    b.end_object();
    pair(b, "stored_fields", u.stored_fields);
    pair(b, "doc_values", u.doc_values);
    pair(b, "points", u.points);
    pair(b, "norms", u.norms);
    pair(b, "term_vectors", u.term_vectors);
    pair(b, "knn_vectors", u.knn_vectors);
    pair(b, "bloom_filter", u.bloom_filter);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_response_lists_each_part_with_its_size() {
        let mut stats = IndexDiskUsageStats { index_size_in_bytes: 2048, ..Default::default() };
        stats.fields.insert("f".into(), PerFieldDiskUsage { points: 10, ..Default::default() });
        let combined = BTreeMap::from([("i".to_string(), stats)]);
        let body: serde_json::Value = serde_json::from_str(&render(1, 1, &combined)).unwrap();
        assert_eq!(body["_shards"], serde_json::json!({"total": 1, "successful": 1, "failed": 0}));
        assert_eq!(body["i"]["store_size"], "2kb");
        assert_eq!(body["i"]["all_fields"]["total_in_bytes"], 10);
        assert_eq!(body["i"]["fields"]["f"]["points"], "10b");
        assert_eq!(body["i"]["fields"]["f"]["inverted_index"], serde_json::json!({"total": "0b", "total_in_bytes": 0}));
    }
}
