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
//   action/support/broadcast/BaseBroadcastResponse.java and rest/action/RestActions.java (the shards header),
//   action/support/broadcast/node/TransportBroadcastByNodeAction.java (the node requests),
//   index/engine/Segment.java (its fields), common/io/stream/StreamInput.java (readMap's HashMap)
//
// GET /_segments and GET /{index}/_segments: the segments of each shard
// copy this node holds (es_index's shard_segments), and of the copies on
// the nodes that joined it (indices:monitor/segments[n]).

use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::shard_segments::Segment;
use es_index::stats::XContentBuilder;

use core_codec_lucene::index_sort::{NumericMissing, NumericSelector, PlainKind, SetSelector, SortField, StringMissing};
use core_codec_lucene::java_hash::{expected_size_map_order, JavaHashSet};
use es_transport::indices_segments::{IndicesSegmentsRequest, ShardSegments, WireSegment, INDICES_SEGMENTS_ACTION_NAME};

use crate::action::Node;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;

/// A segment as IndicesSegmentResponse renders it (this node's, or one a
/// joined node sent)
pub(crate) struct SegmentView {
    pub name: String,
    pub generation: i64,
    pub num_docs: i32,
    pub deleted_docs: i32,
    pub size_in_bytes: i64,
    pub committed: bool,
    pub search: bool,
    pub version: Option<String>,
    pub compound: Option<bool>,
    pub merge_id: Option<String>,
    pub sort: Vec<SortField>,
    /// in the order the response's map iterates
    pub attributes: Vec<(String, String)>,
}

impl SegmentView {
    /// A segment of this node: no merge runs in the background here, so
    /// none carries a merge_id
    fn local(s: Segment) -> SegmentView {
        SegmentView {
            version: Some(s.version.to_string()),
            name: s.name,
            generation: s.generation,
            num_docs: s.num_docs,
            deleted_docs: s.deleted_docs,
            size_in_bytes: s.size_in_bytes,
            committed: s.committed,
            search: s.search,
            compound: Some(s.compound),
            merge_id: None,
            sort: s.sort,
            attributes: s.attributes,
        }
    }

    /// A segment a joined node sent: its attributes as the map
    /// StreamInput.readMap fills (Maps.newHashMapWithExpectedSize)
    /// iterates
    fn remote(s: WireSegment) -> Result<SegmentView, EsException> {
        let generation = s.generation().map_err(|e| EsException::internal(e.to_string()))?;
        let attributes = match s.attributes {
            None => Vec::new(),
            Some(map) => {
                let keys: Vec<&str> = map.iter().map(|(k, _)| k.as_str()).collect();
                expected_size_map_order(&keys).into_iter().map(|i| map[i].clone()).collect()
            }
        };
        Ok(SegmentView {
            name: s.name,
            generation,
            num_docs: s.doc_count,
            deleted_docs: s.del_doc_count,
            size_in_bytes: s.size_in_bytes,
            committed: s.committed,
            search: s.search,
            version: s.version,
            compound: s.compound,
            merge_id: s.merge_id,
            sort: s.sort,
            attributes,
        })
    }
}

/// ShardSegments: a copy's routing and segments
pub(crate) struct CopySegments {
    pub shard: u32,
    pub state: String,
    pub primary: bool,
    pub node: String,
    pub relocating_node: Option<String>,
    pub segments: Vec<SegmentView>,
}

/// What TransportIndicesSegmentsAction gathers: the copies counted, those
/// that answered, the failures, and each index's answering copies (name,
/// uuid, copies)
pub(crate) struct Collected {
    pub total: u32,
    pub successful: u32,
    pub failures: Vec<crate::broadcast_by_node::ShardFailure>,
    pub indices: Vec<(String, String, Vec<CopySegments>)>,
}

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
    let c = collect(node, &names, &expressions, options, vector_formats, include_auto_calibration)?;
    let body = render(req.human(), c.total, c.successful, &c.failures, c.indices);
    Ok(Response::json(200, body))
}

/// TransportIndicesSegmentsAction over the resolved indices `names`: the
/// segments of each copy on this node, then of the copies on the nodes
/// that joined it (a node request each, with the request's indices as
/// given and options)
pub(crate) fn collect(
    node: &Node,
    names: &[String],
    expressions: &[String],
    options: IndicesOptions,
    vector_formats: bool,
    include_auto_calibration: bool,
) -> Result<Collected, EsException> {
    let indices = node.indices_service()?;
    // shards(): every copy of the indices; the assigned ones answer
    let (mut total, mut successful) = (0u32, 0u32);
    let mut answered: Vec<(String, String, Vec<CopySegments>)> = Vec::new();
    for name in names {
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
        total += svc.number_of_shards() * (1 + svc.number_of_replicas());
        let shards = svc.shard_segments()?;
        successful += shards.len() as u32;
        // the started primaries on this node; nothing relocates
        let copies: Vec<CopySegments> = shards
            .into_iter()
            .map(|(shard, segments)| CopySegments {
                shard,
                state: "STARTED".to_string(),
                primary: true,
                node: node.local.id.clone(),
                relocating_node: None,
                segments: segments.into_iter().map(SegmentView::local).collect(),
            })
            .collect();
        answered.push((name.clone(), svc.uuid().to_string(), copies));
    }
    // the copies on the nodes that joined this one: a node request each
    let remote = crate::broadcast_by_node::remote_copies(node, names)?;
    let mut failures = Vec::new();
    if !remote.is_empty() {
        let request = IndicesSegmentsRequest {
            broadcast: es_transport::broadcast_by_node::BroadcastRequest {
                parent_task: None,
                indices: expressions.to_vec(),
                indices_options: options.to_wire(),
                timeout: None,
            },
            include_vector_formats_info: vector_formats,
            include_auto_calibration,
        };
        let answers = crate::broadcast_by_node::send(
            INDICES_SEGMENTS_ACTION_NAME,
            &remote,
            &|out, version| request.write(out, version),
            &ShardSegments::read,
            std::time::Duration::MAX,
        );
        for s in answers.results {
            let Some((_, _, copies)) = answered.iter_mut().find(|(_, uuid, _)| *uuid == s.index.uuid) else { continue };
            copies.push(CopySegments {
                shard: s.shard as u32,
                state: s.routing.state.name().to_string(),
                primary: s.routing.primary,
                node: s.routing.current_node_id.clone().unwrap_or_default(),
                relocating_node: s.routing.relocating_node_id.clone(),
                segments: s.segments.into_iter().map(SegmentView::remote).collect::<Result<_, _>>()?,
            });
            successful += 1;
        }
        failures = answers.failures;
    }
    answered.retain(|(_, _, copies)| !copies.is_empty());
    Ok(Collected { total, successful, failures, indices: answered })
}

/// ChunkedBroadcastResponse.toXContentChunked: the shards header, then
/// IndicesSegmentResponse.customXContentChunks.
fn render(
    human: bool,
    total: u32,
    successful: u32,
    failures: &[crate::broadcast_by_node::ShardFailure],
    answered: Vec<(String, String, Vec<CopySegments>)>,
) -> String {
    let mut b = XContentBuilder::new(human);
    b.start_object(None);
    b.field_raw("_shards", &crate::broadcast_by_node::shards_header(total, successful, failures));
    // getIndices: HashMaps of the index names; each index's shards by id,
    // an Integer-keyed HashMap (ids below its capacity iterate in order),
    // each shard's copies in the order they answered
    let mut by_index = JavaHashSet::new();
    for (name, _, _) in &answered {
        by_index.insert(name);
    }
    b.start_object(Some("indices"));
    for name in by_index.iter() {
        let (_, _, copies) = answered.iter().find(|(n, _, _)| n == name).expect("inserted");
        let mut ids: Vec<u32> = copies.iter().map(|c| c.shard).collect();
        ids.sort_unstable();
        ids.dedup();
        b.start_object(Some(name));
        b.start_object(Some("shards"));
        for id in ids {
            b.start_array(&id.to_string());
            for c in copies.iter().filter(|c| c.shard == id) {
                b.start_object(None);
                b.start_object(Some("routing"));
                b.field_str("state", &c.state);
                b.field_bool("primary", c.primary);
                b.field_str("node", &c.node);
                if let Some(r) = &c.relocating_node {
                    b.field_str("relocating_node", r);
                }
                b.end_object();
                b.field_i64("num_committed_segments", c.segments.iter().filter(|s| s.committed).count() as i64);
                b.field_i64("num_search_segments", c.segments.iter().filter(|s| s.search).count() as i64);
                b.start_object(Some("segments"));
                for s in &c.segments {
                    segment_xcontent(&mut b, s);
                }
                b.end_object();
                b.end_object();
            }
            b.end_array();
        }
        b.end_object();
        b.end_object();
    }
    b.end_object();
    b.end_object();
    b.into_string()
}

/// One segment's object
fn segment_xcontent(b: &mut XContentBuilder, s: &SegmentView) {
    b.start_object(Some(&s.name));
    b.field_i64("generation", s.generation);
    b.field_i64("num_docs", s.num_docs as i64);
    b.field_i64("deleted_docs", s.deleted_docs as i64);
    b.human_readable_bytes("size_in_bytes", "size", s.size_in_bytes);
    b.field_bool("committed", s.committed);
    b.field_bool("search", s.search);
    if let Some(v) = &s.version {
        b.field_str("version", v);
    }
    if let Some(c) = s.compound {
        b.field_bool("compound", c);
    }
    if let Some(m) = &s.merge_id {
        b.field_str("merge_id", m);
    }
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
