// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/indices/RestIndicesSegmentsAction.java,
//   action/admin/indices/segments/IndicesSegmentsRequest.java (its defaults),
//   action/admin/indices/segments/TransportIndicesSegmentsAction.java (the shards, the blocks),
//   action/admin/indices/segments/IndicesSegmentResponse.java (getIndices, customXContentChunks),
//   action/admin/indices/segments/IndexSegments.java, action/admin/indices/segments/ShardSegments.java,
//   action/support/broadcast/BaseBroadcastResponse.java and rest/action/RestActions.java (the shards header)
//
// GET /_segments and GET /{index}/_segments: the segments of each shard
// copy this node holds (es_index's shard_segments).

use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::shard_segments::Segment;
use es_index::stats::XContentBuilder;

use core_codec_lucene::index_sort::{NumericMissing, NumericSelector, PlainKind, SetSelector, SortField, StringMissing};
use core_codec_lucene::java_hash::JavaHashSet;

use crate::action::Node;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;

type ShardsOfIndex = (String, Vec<(u32, Vec<Segment>)>);

/// RestIndicesSegmentsAction.
pub fn indices_segments(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
    let vector_formats = req.param_as_bool("vector_formats", false)?;
    let include_auto_calibration = req.param_as_bool("include_auto_calibration", false)?;
    // BroadcastRequest.DEFAULT_INDICES_OPTIONS
    let options = IndicesOptions::from_request(req, IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED)?;
    req.finish_prepare()?;

    // TransportBroadcastByNodeAction: the concrete indices, then the
    // METADATA_READ blocks on them (no global block exists on this node)
    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, true, &expressions)?;
    project.check_blocks(BlockLevel::MetadataRead, &names)?;
    let indices = node.indices_service()?;
    // shards(): every copy of the indices; the assigned ones answer
    let (mut total, mut successful) = (0u32, 0u32);
    let mut answered: Vec<ShardsOfIndex> = Vec::new();
    for name in &names {
        let Some(svc) = indices.get(name) else {
            return Err(EsException::not_supported(format!(
                "segments of index [{name}], served read-only from its directory, are not supported yet"
            )));
        };
        if (vector_formats || include_auto_calibration) && !svc.mapping().vector_fields(false).is_empty() {
            let param = if vector_formats { "vector_formats" } else { "include_auto_calibration" };
            return Err(EsException::not_supported(format!(
                "the [{param}] parameter of the indices segments API on index [{name}], which maps dense_vector fields, is not supported yet"
            )));
        }
        crate::admin::refuse_copies_elsewhere(&svc, "the segments of")?;
        total += svc.number_of_shards() * (1 + svc.number_of_replicas());
        let shards = svc.shard_segments()?;
        successful += shards.len() as u32;
        if !shards.is_empty() {
            answered.push((name.clone(), shards));
        }
    }
    let body = render(node, req.human(), total, successful, answered);
    Ok(Response::json(200, body))
}

/// ChunkedBroadcastResponse.toXContentChunked: the shards header, then
/// IndicesSegmentResponse.customXContentChunks.
fn render(node: &Node, human: bool, total: u32, successful: u32, answered: Vec<ShardsOfIndex>) -> String {
    let mut b = XContentBuilder::new(human);
    b.start_object(None);
    b.start_object(Some("_shards"));
    b.field_i64("total", total as i64);
    b.field_i64("successful", successful as i64);
    b.field_i64("failed", 0);
    b.end_object();
    // getIndices: HashMaps of the index names; each index's shards by id,
    // an Integer-keyed HashMap (ids below its capacity iterate in order)
    let mut by_index = JavaHashSet::new();
    for (name, _) in &answered {
        by_index.insert(name);
    }
    b.start_object(Some("indices"));
    for name in by_index.iter() {
        let (_, shards) = answered.iter().find(|(n, _)| n == name).expect("inserted");
        let mut shards: Vec<&(u32, Vec<Segment>)> = shards.iter().collect();
        shards.sort_by_key(|(id, _)| *id);
        b.start_object(Some(name));
        b.start_object(Some("shards"));
        for (id, segments) in shards {
            b.start_array(&id.to_string());
            b.start_object(None);
            // the started primary on this node; nothing relocates
            b.start_object(Some("routing"));
            b.field_str("state", "STARTED");
            b.field_bool("primary", true);
            b.field_str("node", &node.local.id);
            b.end_object();
            b.field_i64("num_committed_segments", segments.iter().filter(|s| s.committed).count() as i64);
            b.field_i64("num_search_segments", segments.iter().filter(|s| s.search).count() as i64);
            b.start_object(Some("segments"));
            for s in segments {
                segment_xcontent(&mut b, s);
            }
            b.end_object();
            b.end_object();
            b.end_array();
        }
        b.end_object();
        b.end_object();
    }
    b.end_object();
    b.end_object();
    b.into_string()
}

/// One segment's object. No merge runs in the background here, so no
/// segment carries a merge_id.
fn segment_xcontent(b: &mut XContentBuilder, s: &Segment) {
    b.start_object(Some(&s.name));
    b.field_i64("generation", s.generation);
    b.field_i64("num_docs", s.num_docs as i64);
    b.field_i64("deleted_docs", s.deleted_docs as i64);
    b.human_readable_bytes("size_in_bytes", "size", s.size_in_bytes);
    b.field_bool("committed", s.committed);
    b.field_bool("search", s.search);
    b.field_str("version", &s.version.to_string());
    b.field_bool("compound", s.compound);
    // getSegmentSortChunks
    if !s.sort.is_empty() {
        b.start_array("sort");
        for f in &s.sort {
            sort_field_xcontent(b, f);
        }
        b.end_array();
    }
    if !s.attributes.is_empty() {
        b.start_object(Some("attributes"));
        for (k, v) in &s.attributes {
            b.field_str(k, v);
        }
        b.end_object();
    }
    b.end_object();
}

/// A SortField of the segment's index sort: its field, the selector of a
/// multi-valued sort, the missing value's toString, and its direction.
fn sort_field_xcontent(b: &mut XContentBuilder, f: &SortField) {
    b.start_object(None);
    let (field, mode, missing, reverse) = match f {
        SortField::SortedNumeric { field, reverse, selector, missing, .. } => {
            let mode = match selector {
                NumericSelector::Min => "min",
                NumericSelector::Max => "max",
            };
            (field, Some(mode), missing.as_ref().map(numeric_missing), *reverse)
        }
        SortField::SortedSet { field, reverse, selector, missing } => {
            let mode = match selector {
                SetSelector::Min => "min",
                SetSelector::Max => "max",
                SetSelector::MiddleMin => "middle_min",
                SetSelector::MiddleMax => "middle_max",
            };
            (field, Some(mode), missing.map(string_missing), *reverse)
        }
        SortField::Plain { field, kind, reverse } => {
            let missing = match kind {
                PlainKind::String(m) => m.map(string_missing),
                PlainKind::Numeric(_, m) => m.as_ref().map(numeric_missing),
            };
            (field, None, missing, *reverse)
        }
        SortField::Binary { field, reverse, missing, .. } => (field, None, missing.map(string_missing), *reverse),
    };
    b.field_str("field", field);
    if let Some(mode) = mode {
        b.field_str("mode", mode);
    }
    if let Some(missing) = missing {
        b.field_str("missing", &missing);
    }
    b.field_bool("reverse", reverse);
    b.end_object();
}

/// The boxed missing value's toString.
fn numeric_missing(m: &NumericMissing) -> String {
    match m {
        NumericMissing::Int(v) => v.to_string(),
        NumericMissing::Long(v) => v.to_string(),
        NumericMissing::Float(v) => es_data::java_fmt::java_float(*v),
        NumericMissing::Double(v) => es_data::java_fmt::java_double(*v),
    }
}

/// SortField.STRING_FIRST / STRING_LAST's toString.
fn string_missing(m: StringMissing) -> String {
    match m {
        StringMissing::First => "SortField.STRING_FIRST",
        StringMissing::Last => "SortField.STRING_LAST",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_codec_lucene::index_sort::NumericType;

    fn render_sort(f: &SortField) -> String {
        let mut b = XContentBuilder::new(false);
        b.start_object(None);
        b.start_array("sort");
        sort_field_xcontent(&mut b, f);
        b.end_array();
        b.end_object();
        b.into_string()
    }

    #[test]
    fn sort_fields_print_their_selector_missing_value_and_direction() {
        let numeric = SortField::SortedNumeric {
            field: "n".into(),
            numeric_type: NumericType::Long,
            reverse: false,
            selector: NumericSelector::Min,
            missing: Some(NumericMissing::Long(i64::MAX)),
        };
        assert_eq!(
            render_sort(&numeric),
            r#"{"sort":[{"field":"n","mode":"min","missing":"9223372036854775807","reverse":false}]}"#
        );
        let double = SortField::SortedNumeric {
            field: "d".into(),
            numeric_type: NumericType::Double,
            reverse: true,
            selector: NumericSelector::Max,
            missing: Some(NumericMissing::Double(f64::NEG_INFINITY)),
        };
        assert_eq!(
            render_sort(&double),
            r#"{"sort":[{"field":"d","mode":"max","missing":"-Infinity","reverse":true}]}"#
        );
        let keyword = SortField::SortedSet {
            field: "k".into(),
            reverse: false,
            selector: SetSelector::Min,
            missing: Some(StringMissing::Last),
        };
        assert_eq!(
            render_sort(&keyword),
            r#"{"sort":[{"field":"k","mode":"min","missing":"SortField.STRING_LAST","reverse":false}]}"#
        );
    }
}
