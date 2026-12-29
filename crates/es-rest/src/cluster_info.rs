// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/info/RestClusterInfoAction.java (routes, prepareRequest, the response)
//   common/Strings.java (tokenizeByCommaToSet: the targets, a HashSet)
//   script/ScriptStats.java (toXContentChunked), script/ScriptService.java and
//     script/ScriptCache.java (stats: the general cache's counters)
//   ingest/IngestStats.java (toXContentChunked, Stats.toXContent)
//
// GET /_info/{target}: the cluster name, then the nodes statistics of each
// target (http, ingest, thread_pool, script) merged over the nodes, in the
// iteration order of the targets' HashSet. Also the `script` and `ingest`
// sections the nodes stats API renders.

use std::collections::BTreeSet;

use core_codec_lucene::java_hash::hash_map_order;
use es_index::errors::EsException;
use es_index::stats::XContentBuilder;

use crate::action::Node;
use crate::http::Response;
use crate::rest::{unrecognized_names, RestRequest};

/// RestClusterInfoAction.AVAILABLE_TARGET_NAMES
const TARGETS: [&str; 4] = ["http", "ingest", "thread_pool", "script"];

/// ScriptStats.toXContentChunked of this node: the general script cache's
/// counters. Nothing compiles scripts here, so they stay zero and there
/// are no per-context statistics.
pub fn render_script(b: &mut XContentBuilder) {
    b.start_object(Some("script"));
    b.field_i64("compilations", 0);
    b.field_i64("cache_evictions", 0);
    b.field_i64("compilation_limit_triggered", 0);
    b.start_array("contexts");
    b.end_array();
    b.end_object();
}

/// A stored pipeline's id and its top-level processors' names, types and
/// metrics.
pub type PipelineStats = (String, Vec<(String, &'static str, crate::ingest::IngestMetric)>);

/// IngestStats.toXContentChunked of this node: the total metric, then
/// each stored pipeline's (sorted by ingest time, count and bytes
/// produced, a stable sort over id order: the IngestService's map is an
/// HPPC one whose order is not modelled, DIVERGENCES D-0078), with its
/// top-level processors' metrics.
pub fn render_ingest(b: &mut XContentBuilder, stats: &[PipelineStats]) {
    let pipelines: Vec<String> = stats.iter().map(|(id, _)| id.clone()).collect();
    let (total, metrics) = crate::ingest::ingest_metrics(&pipelines);
    let stat = |b: &mut XContentBuilder, m: &crate::ingest::IngestMetric| {
        b.field_i64("count", m.count);
        b.human_readable_time_millis("time_in_millis", "time", m.time_millis());
        b.field_i64("current", m.current);
        b.field_i64("failed", m.failed);
    };
    b.start_object(Some("ingest"));
    b.start_object(Some("total"));
    stat(b, &total);
    b.end_object();
    b.start_object(Some("pipelines"));
    let mut order: Vec<usize> = (0..pipelines.len()).collect();
    order.sort_by_key(|&i| (metrics[i].time_millis(), metrics[i].count, metrics[i].bytes_produced));
    for i in order {
        let m = &metrics[i];
        b.start_object(Some(&pipelines[i]));
        stat(b, m);
        b.human_readable_bytes("ingested_as_first_pipeline_in_bytes", "ingested_as_first_pipeline", m.bytes_ingested);
        b.human_readable_bytes("produced_as_first_pipeline_in_bytes", "produced_as_first_pipeline", m.bytes_produced);
        b.start_array("processors");
        for (name, processor_type, m) in &stats[i].1 {
            b.start_object(None);
            b.start_object(Some(name));
            b.field_str("type", processor_type);
            b.start_object(Some("stats"));
            stat(b, m);
            b.end_object();
            b.end_object();
            b.end_object();
        }
        b.end_array();
        b.end_object();
    }
    b.end_object();
    b.end_object();
}

/// The pipelines the node holds, with their processors' metrics.
pub fn pipeline_ids(node: &Node) -> Vec<PipelineStats> {
    let stored = node.indices_service().ok().and_then(|s| s.ingest_pipelines()).unwrap_or_default();
    stored.into_iter().map(|p| (p.id.clone(), crate::ingest::processor_metrics(node, &p.id))).collect()
}

/// prepareRequest: the targets, in the order their HashSet iterates.
fn targets(req: &RestRequest) -> Result<Vec<&'static str>, EsException> {
    let raw = req.param("target").unwrap_or_default();
    // tokenizeByCommaToSet: trimmed tokens, the empty ones dropped
    let mut tokens: Vec<String> = Vec::new();
    for token in raw.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        if !tokens.iter().any(|t| t == token) {
            tokens.push(token.to_string());
        }
    }
    let names: Vec<&str> = if tokens.len() == 1 && tokens[0] == "_all" {
        TARGETS.to_vec()
    } else if tokens.iter().any(|t| t == "_all") {
        return Err(EsException::illegal_argument(format!(
            "request [{}] contains _all and individual target [{raw}]",
            req.path
        )));
    } else {
        let invalid: BTreeSet<&String> = tokens.iter().filter(|t| !TARGETS.contains(&t.as_str())).collect();
        if !invalid.is_empty() {
            let candidates: BTreeSet<&str> = TARGETS.into_iter().collect();
            return Err(EsException::illegal_argument(unrecognized_names(&req.path, &invalid, &candidates, "target")));
        }
        tokens.iter().filter_map(|t| TARGETS.iter().copied().find(|n| n == t)).collect()
    };
    Ok(hash_map_order(&names).into_iter().map(|i| names[i]).collect())
}

/// GET /_info/{target}
pub fn cluster_info(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let targets = targets(req)?;
    req.finish_prepare()?;
    let mut b = XContentBuilder::new(req.human());
    b.start_object(None);
    b.field_str("cluster_name", &node.settings.cluster_name);
    for target in targets {
        match target {
            // HttpStats.merge over one node
            "http" => crate::http_stats::tracker().to_xcontent(&mut b),
            "ingest" => render_ingest(&mut b, &pipeline_ids(node)),
            // ThreadPoolStats.merge sorts the pools by name, as the node's
            // statistics already are
            "thread_pool" => crate::nodes_stats::render_thread_pool(&mut b, &crate::nodes_stats::wire_pools(&node.thread_pools.stats())),
            _ => render_script(&mut b),
        }
    }
    b.end_object();
    Ok(Response::json(200, b.into_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_and_ingest_sections() {
        let mut b = XContentBuilder::new(true);
        b.start_object(None);
        render_script(&mut b);
        render_ingest(&mut b, &[]);
        render_ingest(&mut b, &[("p".to_string(), Vec::new())]);
        b.end_object();
        assert_eq!(
            b.as_str(),
            concat!(
                r#"{"script":{"compilations":0,"cache_evictions":0,"compilation_limit_triggered":0,"contexts":[]},"#,
                r#""ingest":{"total":{"count":0,"time":"0s","time_in_millis":0,"current":0,"failed":0},"pipelines":{}},"#,
                r#""ingest":{"total":{"count":0,"time":"0s","time_in_millis":0,"current":0,"failed":0},"pipelines":{"p":{"count":0,"#,
                r#""time":"0s","time_in_millis":0,"current":0,"failed":0,"ingested_as_first_pipeline":"0b","#,
                r#""ingested_as_first_pipeline_in_bytes":0,"produced_as_first_pipeline":"0b","#,
                r#""produced_as_first_pipeline_in_bytes":0,"processors":[]}}}}"#
            )
        );
    }

    #[test]
    fn targets_follow_the_hash_set_order() {
        let names = ["http", "ingest", "thread_pool", "script"];
        let order: Vec<&str> = hash_map_order(&names).into_iter().map(|i| names[i]).collect();
        assert_eq!(order, ["thread_pool", "http", "script", "ingest"]);
    }
}
