// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/ingest/RestPutPipelineAction.java, RestGetPipelineAction.java,
//     RestDeletePipelineAction.java
//   action/ingest/GetPipelineResponse.java (status, toXContentChunked)
//   action/ingest/PutPipelineTransportAction.java, DeletePipelineTransportAction.java,
//     GetPipelineTransportAction.java
//   ingest/IngestService.java (putPipeline, validatePipeline,
//     validateNoSystemPropertiesInPipelineConfig, isRolloverOnWrite and
//     resolvePipelinesFromIndexTemplates: the pipelines of a lazy rollover)
//   ingest/Pipeline.java (create)
//   ingest/ConfigurationUtils.java (readOptionalStringProperty, readIntProperty,
//     readOptionalMap, readOptionalBooleanProperty, readList, readOptionalList,
//     readProcessorConfigs, readProcessor, extractConditional, normalizeScript,
//     newConfigurationException, addMetadataToException)
//   common/xcontent/XContentHelper.java (convertToMap)
//   ingest/IngestService.java (resolvePipelinesAndUpdateIndexRequest,
//     setPipelineOnRequest, executeBulkRequest, executePipelines,
//     updateIndexRequestSource, stats)
//   ingest/IngestDocument.java (executePipeline)
//   ingest/IngestService.java (executePipelines: the target index changed by
//     a pipeline, the final pipeline's refusal, the index cycle; getAndResetPipelines,
//     PipelineIterator, newIngestDocument, updateIndexRequestMetadata,
//     innerUpdatePipelines: the processor metrics kept)
//   ingest/IngestPipelineException.java, ingest/IngestInfo.java
//   ingest/ConfigurationUtils.java (readStringProperty, readBooleanProperty,
//     readObject, readMediaTypeProperty, readOptionalListOrString,
//     addMetadataToException; readProcessor: ignore_failure, on_failure,
//     the configuration left over)
//   ingest/IngestPipelineMetric.java, IngestMetric.java
//   action/index/IndexRequest.java (ramBytesUsed, addPipeline,
//     getExecutedPipelines)
//   action/bulk/TransportAbstractBulkAction.java (applyPipelines,
//     processBulkIndexIngestRequest)
//   action/bulk/BulkRequestModifier.java (markItemAsFailed)
//   rest/action/ingest/RestSimulateIngestAction.java, action/bulk/SimulateBulkRequest.java,
//     action/bulk/TransportSimulateBulkAction.java (doInternalExecute, validateMappings,
//     mergeMappings), action/ingest/SimulateIndexResponse.java, ingest/SimulateIngestService.java
// and libs/x-content/src/main/java/org/elasticsearch/xcontent/XContentBuilder.java
// (timestampFieldsFromUnixEpochMillis), lucene/core RamUsageEstimator.java
// (sizeOf(String), via Elasticsearch's IndexRequest.ramBytesUsed).
//
// The ingest pipeline APIs: put, get and delete. A pipeline is validated as
// Pipeline.create builds it, against the processors this node has: set,
// fail, pipeline and reroute (its nodes info lists them). A processor of
// another type an Elasticsearch node provides is refused as not supported
// yet, as is a conditional (`if`) processor; any other type fails as
// Elasticsearch fails an unknown one. At index time the pipelines of each
// index request are resolved and run over the document (crate::ingest_pipeline),
// and its source is re-written from the map it was read into, as
// Elasticsearch writes it.

use serde_json::{Map, Value};

use core_codec_lucene::java_hash::hash_map_order;
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;
use es_index::ingest::{self, java_class, PipelineConfiguration, PipelineLimits, CREATED_DATE_MILLIS, MODIFIED_DATE_MILLIS};

use std::rc::Rc;

use crate::action::Node;
use crate::admin::to_value;
use crate::ingest_doc::IngestDoc;
use crate::ingest_pipeline::{execute_pipeline, Compound, Condition, ExecContext, Kind, MetricEvent, Pipeline, Processor};
use crate::ingest_processors::{FailProcessor, RerouteProcessor, SetProcessor};
use crate::documents::WriteItem;
use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::rest::{java_parse_long, RestRequest};
use es_index::stats::XContentBuilder;

/// Pipeline.CREATED_DATE, Pipeline.MODIFIED_DATE
const CREATED_DATE: &str = "created_date";
const MODIFIED_DATE: &str = "modified_date";

/// The processor types an Elasticsearch 9.6.0 node with the default
/// distribution lists in its nodes info (`GET /_nodes/ingest` on a live
/// node): a pipeline naming one is refused as not supported yet.
const ES_PROCESSOR_TYPES: &[&str] = &[
    "append",
    "attachment",
    "bytes",
    "cef",
    "circle",
    "community_id",
    "convert",
    "csv",
    "date",
    "date_index_name",
    "dissect",
    "dot_expander",
    "drop",
    "enrich",
    "fail",
    "fingerprint",
    "foreach",
    "geo_grid",
    "geoip",
    "grok",
    "gsub",
    "html_strip",
    "ip_location",
    "join",
    "json",
    "kv",
    "lowercase",
    "network_direction",
    "normalize_for_stream",
    "pipeline",
    "recover_failure_document",
    "redact",
    "registered_domain",
    "remove",
    "rename",
    "reroute",
    "script",
    "set",
    "set_security_user",
    "sort",
    "split",
    "terminate",
    "trim",
    "uppercase",
    "uri_parts",
    "urldecode",
    "user_agent",
];

/// RestPutPipelineAction: PUT /_ingest/pipeline/{id}
pub fn put_pipeline(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let svc = node.indices_service()?;
    let limits = PipelineLimits::from(&svc.cluster_settings());
    // the body's size, before it is parsed
    if req.content_length() > limits.max_pipeline_size.bytes {
        return Err(EsException::illegal_argument(format!(
            "pipeline request body of size [{}] exceeds the maximum allowed size of [{}]; this limit is controlled by the [{}] setting",
            es_index::byte_size::ByteSizeValue::of_bytes(req.content_length()).to_java_string(),
            limits.max_pipeline_size.to_java_string(),
            ingest::MAX_PIPELINE_SIZE
        )));
    }
    let if_version = match req.param("if_version") {
        None => None,
        // Integer.parseInt
        Some(text) => match java_parse_long(&text).and_then(|v| i32::try_from(v).ok()) {
            Some(v) => Some(v),
            None => {
                return Err(EsException::illegal_argument(format!(
                    "invalid value [{text}] specified for [if_version]. must be an integer value"
                )))
            }
        },
    };
    // contentOrSourceParam
    if !req.has_content() && !req.has_param("source") {
        return Err(EsException::new("parse_exception", "request body or source parameter is required", 400));
    }
    let source = crate::search_params::content_or_source_param(req)?;
    let _master_timeout = req.param_as_time("master_timeout")?;
    let _ack_timeout = req.param_as_time("timeout")?;
    let id = req.param("id").unwrap_or_default();
    req.finish_prepare()?;

    // XContentHelper.convertToMap: the config as given (its order is the
    // stored one; the checks read it as an unordered map)
    let fields = crate::legacy_templates::convert_to_map(&source)?;
    let config: Map<String, Value> = fields.iter().map(|(k, v)| (k.clone(), to_value(v))).collect();
    let stored = svc.ingest_pipelines();
    if ingest::is_no_op_update(stored.as_deref(), &id, &config, if_version) {
        return Ok(acknowledged());
    }
    let size = ingest::serialized_size(&id, &config)?;
    ingest::validate_pipeline_limits(&id, size, stored.as_deref().unwrap_or_default(), &limits)?;
    validate_pipeline(&id, &fields)?;
    svc.put_pipeline(&id, config, if_version, &limits, now_millis())?;
    Ok(acknowledged())
}

/// RestGetPipelineAction: GET /_ingest/pipeline[/{id}]
pub fn get_pipeline(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let summary = req.param_as_bool("summary", false)?;
    let ids: Vec<String> = req.param("id").map(|i| split_string_by_comma(&i)).unwrap_or_default();
    req.finish_prepare()?;
    let stored = node.indices_service()?.ingest_pipelines().unwrap_or_default();
    let pipelines = ingest::get_pipelines(&stored, &ids);
    // GetPipelineResponse.status: 404 when none is found
    let status = if pipelines.is_empty() { 404 } else { 200 };
    let mut b = XContentBuilder::new(req.human());
    b.start_object(None);
    for p in &pipelines {
        pipeline_xcontent(&mut b, p, summary);
    }
    b.end_object();
    Ok(Response::json(status, b.into_string()))
}

/// GetPipelineResponse.pipelineChunk
fn pipeline_xcontent(b: &mut XContentBuilder, p: &PipelineConfiguration, summary: bool) {
    b.start_object(Some(&p.id));
    if !summary {
        for (k, v) in &p.config {
            match (k.as_str(), v.as_i64()) {
                (CREATED_DATE_MILLIS, Some(millis)) => crate::recovery::timestamp_fields(b, CREATED_DATE_MILLIS, CREATED_DATE, millis),
                (MODIFIED_DATE_MILLIS, Some(millis)) => crate::recovery::timestamp_fields(b, MODIFIED_DATE_MILLIS, MODIFIED_DATE, millis),
                _ => {
                    b.field_raw(k, &crate::json::value(v));
                }
            }
        }
    }
    b.end_object();
}

/// RestDeletePipelineAction: DELETE /_ingest/pipeline/{id}
pub fn delete_pipeline(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let _ack_timeout = req.param_as_time("timeout")?;
    let id = req.param("id").unwrap_or_default();
    req.finish_prepare()?;
    node.indices_service()?.delete_pipelines(&id)?;
    forget_deleted_pipelines(node);
    Ok(acknowledged())
}

fn acknowledged() -> Response {
    Response::json(200, r#"{"acknowledged":true}"#.to_string())
}

fn now_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or_default()
}

// ------------------------------------------------------------ execution

/// The node's ingest statistics (IngestService's total metric and each
/// pipeline's IngestMetric and byte stats): nanoseconds of ingest time
/// are reported as milliseconds.
#[derive(Debug, Default, Clone, Copy)]
pub struct IngestMetric {
    pub count: i64,
    pub time_nanos: u128,
    pub current: i64,
    pub failed: i64,
    pub bytes_ingested: i64,
    pub bytes_produced: i64,
}

impl IngestMetric {
    pub fn time_millis(&self) -> i64 {
        (self.time_nanos / 1_000_000) as i64
    }
}

#[derive(Default)]
struct IngestStats {
    total: IngestMetric,
    pipelines: std::collections::HashMap<String, IngestMetric>,
    /// each pipeline's top-level processors' metrics, with their types
    processors: std::collections::HashMap<String, Vec<(&'static str, IngestMetric)>>,
}

impl IngestMetric {
    fn apply(&mut self, event: MetricEvent) {
        match event {
            MetricEvent::Pre => self.current += 1,
            MetricEvent::Post(nanos) => {
                self.current -= 1;
                self.count += 1;
                self.time_nanos += nanos;
            }
            MetricEvent::Failed => self.failed += 1,
        }
    }
}

/// A change to a pipeline's metric (None) or one of its processors'.
pub(crate) fn record_metric(pipeline: &str, slot: Option<usize>, event: MetricEvent) {
    let mut s = stats().lock().unwrap();
    match slot {
        None => s.pipelines.entry(pipeline.to_string()).or_default().apply(event),
        Some(i) => {
            if let Some(m) = s.processors.get_mut(pipeline).and_then(|v| v.get_mut(i)) {
                m.1.apply(event);
            }
        }
    }
}

/// IngestService.innerUpdatePipelines for the processor metrics of a
/// pipeline as it now is: kept where the processor at the same place has
/// the same type (when the number of processors is the same), new ones
/// otherwise.
pub(crate) fn reconcile_processor_metrics(pipeline: &Pipeline) {
    let types: Vec<&'static str> = pipeline.processor_names().into_iter().map(|(_, t)| t).collect();
    let mut s = stats().lock().unwrap();
    let entry = s.processors.entry(pipeline.id.clone()).or_default();
    if entry.len() != types.len() {
        *entry = types.iter().map(|t| (*t, IngestMetric::default())).collect();
        return;
    }
    for (m, t) in entry.iter_mut().zip(types) {
        if m.0 != t {
            *m = (t, IngestMetric::default());
        }
    }
}

/// The metrics of a pipeline's top-level processors, by name and type, as
/// the node statistics list them.
pub fn processor_metrics(node: &Node, id: &str) -> Vec<(String, &'static str, IngestMetric)> {
    let Some(pipeline) = stored_pipeline(node, id) else {
        return Vec::new();
    };
    reconcile_processor_metrics(&pipeline);
    let s = stats().lock().unwrap();
    let metrics = s.processors.get(id).cloned().unwrap_or_default();
    pipeline.processor_names().into_iter().zip(metrics).map(|((name, t), (_, m))| (name, t, m)).collect()
}

/// A stored pipeline, read from its config (None when there is no such
/// pipeline, or when its config no longer reads).
fn stored_pipeline(node: &Node, id: &str) -> Option<Pipeline> {
    let stored = node.indices_service().ok()?.ingest_pipelines()?;
    let config = stored.into_iter().find(|p| p.id == id)?.config;
    parse_stored(id, &config).ok()
}

/// Pipeline.create over a stored config.
pub(crate) fn parse_stored(id: &str, config: &Map<String, Value>) -> Result<Pipeline, EsException> {
    let bytes = serde_json::to_vec(config).map_err(|e| EsException::internal(e.to_string()))?;
    let fields = crate::legacy_templates::convert_to_map(&bytes)?;
    create_pipeline(id, &fields)
}

/// Drops the metrics of the pipelines that no longer exist (a deleted
/// pipeline's metrics go with it).
fn forget_deleted_pipelines(node: &Node) {
    let ids: Vec<String> = node.indices_service().ok().and_then(|s| s.ingest_pipelines()).unwrap_or_default().into_iter().map(|p| p.id).collect();
    let mut s = stats().lock().unwrap();
    s.pipelines.retain(|id, _| ids.contains(id));
    s.processors.retain(|id, _| ids.contains(id));
}

fn stats() -> &'static std::sync::Mutex<IngestStats> {
    static STATS: std::sync::OnceLock<std::sync::Mutex<IngestStats>> = std::sync::OnceLock::new();
    STATS.get_or_init(Default::default)
}

/// The total metric and those of the given pipelines (zero for one that
/// has not run).
pub fn ingest_metrics(ids: &[String]) -> (IngestMetric, Vec<IngestMetric>) {
    let s = stats().lock().unwrap();
    (s.total, ids.iter().map(|id| s.pipelines.get(id).copied().unwrap_or_default()).collect())
}

/// IndexRequest.ramBytesUsed: the request's shallow size, the id's
/// (RamUsageEstimator.sizeOf(String): the String instance and a char
/// array of its length, aligned to 8 bytes) and the source's length. The
/// shallow sizes are those of a 64-bit JVM with compressed oops, the
/// layout Elasticsearch runs with below 32gb of heap.
fn ram_bytes_used(item: &WriteItem) -> i64 {
    // RamUsageEstimator.shallowSizeOfInstance(IndexRequest.class): the
    // JVM's layout of the class, read off a 9.6.0 node's statistics
    // (207 bytes for the id "7" and the 7-byte source {"x":1})
    const INDEX_REQUEST_SHALLOW_SIZE: i64 = 152;
    // STRING_SIZE + NUM_BYTES_ARRAY_HEADER
    const STRING_AND_ARRAY_HEADER: i64 = 24 + 16;
    let id = match &item.id {
        None => 0,
        Some(id) => (STRING_AND_ARRAY_HEADER + 2 * id.encode_utf16().count() as i64 + 7) / 8 * 8,
    };
    INDEX_REQUEST_SHALLOW_SIZE + id + item.source.len() as i64
}

/// The ingest phase of a bulk request: per item its failure, if any, and
/// how long the phase took (None: no item had a pipeline).
pub(crate) struct IngestPhase {
    pub failures: Vec<Option<EsException>>,
    /// per failed item, what its failure store needs: None when the
    /// failure may not be stored (the source did not parse)
    pub stores: Vec<Option<FailedIngest>>,
    /// per item: a processor dropped the document
    pub dropped: Vec<bool>,
    pub took_millis: Option<u128>,
}

/// A document that failed in a pipeline: the index the pipeline that
/// failed ran for (the failure store to resolve), and the document's
/// metadata before any pipeline ran, which a stored failure goes back to.
#[derive(Clone, Debug)]
pub(crate) struct FailedIngest {
    pub failed_index: String,
    original: OriginalMetadata,
}

#[derive(Clone, Debug)]
struct OriginalMetadata {
    index: String,
    id: Option<String>,
    routing: Option<String>,
    version: i64,
    version_type: es_index::version_type::VersionType,
}

impl FailedIngest {
    /// An item that failed before any pipeline ran, as it is.
    pub(crate) fn unchanged(item: &WriteItem) -> FailedIngest {
        FailedIngest {
            failed_index: item.index.clone(),
            original: OriginalMetadata {
                index: item.index.clone(),
                id: item.id.clone(),
                routing: item.routing.clone(),
                version: item.version,
                version_type: item.version_type,
            },
        }
    }

    /// updateIndexRequestMetadata(indexRequest, originalDocumentMetadata)
    pub(crate) fn restore(&self, item: &mut WriteItem) {
        let o = &self.original;
        item.index = o.index.clone();
        item.id = o.id.clone();
        item.routing = o.routing.clone();
        item.version = o.version;
        item.version_type = o.version_type;
    }
}

/// IngestService.resolvePipelines for a write target: the index's
/// settings (an alias or a data stream through its write index), else
/// the templates a new index would take. A data stream marked to roll
/// over on its next write (isRolloverOnWrite: the name as requested)
/// takes the templates' pipelines alone, those of the backing index the
/// rollover will create.
fn target_pipelines(node: &Node, index: &str, create: bool) -> Result<ingest::Pipelines, EsException> {
    use crate::action::Resolved;
    let of = |svc: &es_index::indices::IndexService| ingest::Pipelines::from_settings(|k| svc.setting_text(k));
    let rollover_on_write = node
        .indices
        .as_ref()
        .and_then(|indices| indices.data_streams().ok())
        .is_some_and(|streams| streams.streams.iter().any(|ds| ds.name == index && ds.rollover_on_write));
    if rollover_on_write {
        return node.indices_service()?.template_pipelines(index);
    }
    if crate::documents::is_date_math(index) {
        // resolvePipelinesFromMetadata: the concrete index the date math
        // resolves to (an invalid expression fails the request); aliases
        // and templates by the name as requested, which no alias has
        return match node.resolve(&crate::resolver::resolve_date_math(index)?) {
            Some(Resolved::Managed(svc)) => Ok(of(&svc)),
            Some(Resolved::Static(_)) => Ok(ingest::Pipelines::none()),
            None => node.indices_service()?.template_pipelines(index),
        };
    }
    match node.resolve(index) {
        Some(Resolved::Managed(svc)) => return Ok(of(&svc)),
        // refused once the item reaches its index
        Some(Resolved::Static(_)) => return Ok(ingest::Pipelines::none()),
        None => {}
    }
    if let Ok(project) = crate::resolver::Project::from_node(node) {
        if project.has_abstraction(index) {
            return Ok(match crate::resolver::resolve_write_index(&project, index, create) {
                Ok(write_index) => match node.resolve(&write_index) {
                    Some(Resolved::Managed(svc)) => of(&svc),
                    _ => ingest::Pipelines::none(),
                },
                // the item fails with this once it reaches its index
                Err(_) => ingest::Pipelines::none(),
            });
        }
    }
    node.indices_service()?.template_pipelines(index)
}

/// TransportAbstractBulkAction.applyPipelines and
/// IngestService.executeBulkRequest for the index requests of a bulk
/// request: each request's pipeline (its own, else its index's default
/// pipeline) and its index's final pipeline run in turn over the document
/// (IngestService.executePipelines); a pipeline that sends the document to
/// another index hands it to that index's pipelines. The source is read as
/// a map (IndexRequest.sourceAsMap: HashMaps) and written back from it. A
/// missing pipeline, a processor's failure, or a source that does not
/// parse fails the item.
/// The items `skip` marks (failed before the ingest phase) run none.
pub(crate) fn run_pipelines(node: &Node, items: &mut [WriteItem], skip: &[bool]) -> Result<IngestPhase, EsException> {
    run_pipelines_with(node, items, &[], skip)
}

/// IngestPipelineException(pipeline, cause): the cause, wrapped with the
/// pipeline as its origin.
fn pipeline_exception(pipeline: &str, cause: EsException) -> EsException {
    EsException {
        wrapper_headers: vec![(crate::ingest_pipeline::PIPELINE_ORIGIN_HEADER.to_string(), vec![pipeline.to_string()])],
        ..cause
    }
}

fn illegal_state(msg: String) -> EsException {
    EsException { status: 500, ..EsException::java("illegal_state_exception", msg) }
}

/// The pipelines still to run on a document: (id, is the final pipeline).
fn pipeline_slots(default_pipeline: Option<String>, final_pipeline: Option<String>) -> std::collections::VecDeque<(String, bool)> {
    let mut slots = std::collections::VecDeque::new();
    if let Some(p) = default_pipeline.filter(|p| p != ingest::NOOP_PIPELINE_NAME) {
        slots.push_back((p, false));
    }
    if let Some(p) = final_pipeline.filter(|p| p != ingest::NOOP_PIPELINE_NAME) {
        slots.push_back((p, true));
    }
    slots
}

/// updateIndexRequestMetadata: the request takes the document's metadata.
fn update_request_metadata(item: &mut WriteItem, doc: &IngestDoc) -> Result<(), EsException> {
    let long = |key: &str| match doc.meta(key).map(|v| &v.val) {
        Some(JVal::Num { raw, is_int: true }) => raw.parse::<i64>().ok(),
        Some(JVal::Num { raw, .. }) => raw.parse::<f64>().ok().map(|d| d as i64),
        _ => None,
    };
    item.index = doc.meta_str("_index").unwrap_or_default().to_string();
    item.id = doc.meta_str("_id").map(str::to_string);
    item.routing = doc.meta_str("_routing").map(str::to_string);
    if let Some(v) = long("_version") {
        item.version = v;
    }
    if let Some(t) = doc.meta_str("_version_type") {
        item.version_type = es_index::version_type::VersionType::from_string(t)?;
    }
    if let Some(n) = long("_if_seq_no") {
        item.if_seq_no = n;
    }
    if let Some(n) = long("_if_primary_term") {
        item.if_primary_term = n;
    }
    if doc.meta("_dynamic_templates").is_some_and(|v| !matches!(v.val, JVal::Null)) {
        return Err(EsException::not_supported("dynamic templates set by an ingest pipeline are not supported yet"));
    }
    Ok(())
}

/// How the pipelines of one document ended.
enum ItemOutcome {
    Kept,
    /// a processor dropped the document (IngestService: onDropped)
    Dropped,
    /// failed; with what its failure store needs, when it may be stored
    Failed(EsException, Option<FailedIngest>),
}

/// IngestService.executePipelines for one document, from parsing its
/// source to writing it back.
fn run_item(
    node: &Node,
    item: &mut WriteItem,
    mut slots: std::collections::VecDeque<(String, bool)>,
    lookup: &dyn Fn(&str) -> Result<Option<Rc<Pipeline>>, EsException>,
    cx: &ExecContext,
) -> ItemOutcome {
    // newIngestDocument: IndexRequest.sourceAsMap (the parser's own
    // failure, never stored)
    let root = match es_data::json::parse(&item.source).map_err(crate::admin::body_parse_error) {
        Ok(root) => root,
        Err(e) => return ItemOutcome::Failed(e, None),
    };
    let original = OriginalMetadata {
        index: item.index.clone(),
        id: item.id.clone(),
        routing: item.routing.clone(),
        version: item.version,
        version_type: item.version_type,
    };
    let mut doc = IngestDoc::new(&item.index, item.id.as_deref(), item.version, item.routing.as_deref(), item.version_type, root);
    let fail = |e: EsException, failed_index: String| ItemOutcome::Failed(e, Some(FailedIngest { failed_index, original: original.clone() }));
    while let Some((id, is_final)) = slots.pop_front() {
        doc.reset_reroute();
        let original_index = item.index.clone();
        let ran = (|| {
            let pipeline = lookup(&id)?.ok_or_else(|| EsException::illegal_argument(format!("pipeline with id [{id}] does not exist")))?;
            // IndexRequest.addPipeline
            if item.list_executed_pipelines {
                item.executed_pipelines.push(id.clone());
            }
            execute_pipeline(&mut doc, &pipeline, cx)
        })();
        match ran {
            Err(e) => return fail(e, original_index),
            Ok(true) => {}
            Ok(false) => return ItemOutcome::Dropped,
        }
        if let Err(e) = update_request_metadata(item, &doc) {
            return fail(e, original_index);
        }
        // the self-reference check of a pipeline a script ran in
        if let Some(cause) = doc.self_reference.take() {
            let doc_id = item.id.clone().unwrap_or_else(|| "null".to_string());
            let e = EsException::illegal_argument(format!(
                "Failed to generate the source document for ingest pipeline [{id}] for document [{}/{doc_id}]",
                item.index
            ))
            .with_cause(cause);
            return fail(pipeline_exception(&id, e), original_index);
        }
        let new_index = item.index.clone();
        if new_index != original_index {
            let doc_id = item.id.clone().unwrap_or_else(|| "null".to_string());
            if is_final {
                return fail(
                    pipeline_exception(
                        &id,
                        illegal_state(format!(
                            "final pipeline [{id}] can't change the target index (from [{original_index}] to [{new_index}]) for document [{doc_id}]"
                        )),
                    ),
                    original_index,
                );
            }
            // no pipeline sends a document into a child stream of an
            // enabled stream it has not passed through
            if let Some(parent) = crate::streams::rerouted_into_child_stream(node, &new_index, doc.index_history()) {
                return fail(
                    pipeline_exception(
                        &id,
                        EsException::illegal_argument(format!(
                            "Pipeline [{id}] can't change the target index (from [{original_index}] to [{}] child stream [{new_index}]) History: [{}]",
                            parent.stream_name(),
                            doc.index_history().join(", ")
                        )),
                    ),
                    original_index,
                );
            }
            if !doc.update_index_history(&new_index) {
                let mut cycle = doc.index_history().to_vec();
                cycle.push(new_index.clone());
                return fail(
                    pipeline_exception(
                        &id,
                        illegal_state(format!(
                            "index cycle detected while processing pipeline [{id}] for document [{doc_id}]: [{}]",
                            cycle.join(", ")
                        )),
                    ),
                    original_index,
                );
            }
            // the new target's pipelines; a document sent there without
            // the reroute processor skips its default pipeline
            let resolved = match target_pipelines(node, &new_index, item.create) {
                Ok(p) => p,
                Err(e) => return fail(e, original_index),
            };
            let default_pipeline = doc.is_reroute().then_some(resolved.default_pipeline);
            slots = pipeline_slots(default_pipeline, Some(resolved.final_pipeline));
        }
    }
    // updateIndexRequestSource: the map written back
    let mut out = String::new();
    let source = doc.source.clone();
    if let Err(e) = write_as_map(&source, &mut out) {
        return ItemOutcome::Failed(e, None);
    }
    item.source = out.into_bytes();
    ItemOutcome::Kept
}

/// run_pipelines with a simulate request's pipeline substitutions
/// (SimulateIngestService): each validated as a pipeline is put, the first
/// failure failing the request, once an item has pipelines to run; a
/// substitution stands in for the stored pipeline of its id, and its runs
/// are not counted in the node's statistics.
fn run_pipelines_with(
    node: &Node,
    items: &mut [WriteItem],
    substitutions: &[(String, Vec<(String, JNode)>)],
    skip: &[bool],
) -> Result<IngestPhase, EsException> {
    let mut failures: Vec<Option<EsException>> = vec![None; items.len()];
    let mut stores: Vec<Option<FailedIngest>> = vec![None; items.len()];
    // resolvedPipelineCache: per target
    let mut cache: Vec<((String, bool), ingest::Pipelines)> = Vec::new();
    let mut plans: Vec<Option<(String, String)>> = vec![None; items.len()];
    let mut any = false;
    for (i, item) in items.iter().enumerate() {
        if item.delete || skip.get(i) == Some(&true) {
            continue;
        }
        let key = (item.index.clone(), item.create);
        let resolved = match cache.iter().find(|(k, _)| *k == key) {
            Some((_, p)) => p.clone(),
            None => {
                let p = target_pipelines(node, &item.index, item.create)?;
                cache.push((key, p.clone()));
                p
            }
        };
        // an update: its upsert document (or doc_as_upsert doc), if any
        let own_pipeline = match &item.update {
            Some(u) => match u.ingest_target() {
                Some((_, _, own)) => own,
                None => continue,
            },
            None => true,
        };
        // setPipelineOnRequest: the request's own pipeline first
        let default_pipeline = item.pipeline.clone().filter(|_| own_pipeline).unwrap_or(resolved.default_pipeline);
        let final_pipeline = resolved.final_pipeline;
        if default_pipeline == ingest::NOOP_PIPELINE_NAME && final_pipeline == ingest::NOOP_PIPELINE_NAME {
            continue;
        }
        any = true;
        plans[i] = Some((default_pipeline, final_pipeline));
    }
    if !any {
        let dropped = vec![false; items.len()];
        return Ok(IngestPhase { failures, stores, dropped, took_millis: None });
    }
    // getPipelineSubstitutions: a HashMap of the substitutions
    let ids: Vec<&str> = substitutions.iter().map(|(id, _)| id.as_str()).collect();
    let mut substitutes: Vec<(String, Rc<Pipeline>)> = Vec::new();
    for i in hash_map_order(&ids) {
        let mut pipeline = validate_pipeline(&substitutions[i].0, &substitutions[i].1)?;
        pipeline.record_metrics = false;
        substitutes.push((substitutions[i].0.clone(), Rc::new(pipeline)));
    }
    let started = std::time::Instant::now();
    let stored = node.indices_service()?.ingest_pipelines().unwrap_or_default();
    // the pipelines read so far (IngestService holds them read)
    let parsed: std::cell::RefCell<Vec<(String, Rc<Pipeline>)>> = Default::default();
    let lookup = |id: &str| -> Result<Option<Rc<Pipeline>>, EsException> {
        if let Some((_, p)) = substitutes.iter().find(|(s, _)| s == id) {
            return Ok(Some(p.clone()));
        }
        if let Some((_, p)) = parsed.borrow().iter().find(|(s, _)| s == id) {
            return Ok(Some(p.clone()));
        }
        let Some(config) = stored.iter().find(|p| p.id == id) else {
            return Ok(None);
        };
        let pipeline = Rc::new(parse_stored(id, &config.config)?);
        reconcile_processor_metrics(&pipeline);
        parsed.borrow_mut().push((id.to_string(), pipeline.clone()));
        Ok(Some(pipeline))
    };
    let cx = ExecContext { lookup: &lookup, metric: &record_metric };
    let mut dropped = vec![false; items.len()];
    for (i, item) in items.iter_mut().enumerate() {
        let Some((default_pipeline, final_pipeline)) = plans[i].take() else {
            continue;
        };
        let doc_started = std::time::Instant::now();
        let slots = pipeline_slots(Some(default_pipeline), Some(final_pipeline));
        // an update's upsert (or doc) index request: no index, id or
        // routing of its own (UpdateHelper gives it the update's when it
        // is written), its own version
        let mut upsert = item.update.as_ref().and_then(|u| u.ingest_target()).map(|(source, version, _)| {
            let mut request = WriteItem::new(String::new());
            request.version = version;
            request.source = source;
            request
        });
        let target: &mut WriteItem = match upsert.as_mut() {
            Some(request) => request,
            None => &mut *item,
        };
        // PipelineIterator.peekFirst: the first pipeline, when it exists
        // (and is not a substitute)
        let first = slots
            .front()
            .map(|(id, _)| id.clone())
            .filter(|id| !substitutes.iter().any(|(s, _)| s == id) && stored.iter().any(|p| p.id == *id));
        {
            let mut s = stats().lock().unwrap();
            s.total.current += 1;
            if let Some(first) = &first {
                s.pipelines.entry(first.clone()).or_default().bytes_ingested += ram_bytes_used(target);
            }
        }
        let mut outcome = run_item(node, target, slots, &lookup, &cx);
        let elapsed = doc_started.elapsed().as_nanos();
        let mut s = stats().lock().unwrap();
        s.total.current -= 1;
        s.total.count += 1;
        s.total.time_nanos += elapsed;
        if let ItemOutcome::Kept = outcome {
            if let Some(first) = &first {
                s.pipelines.entry(first.clone()).or_default().bytes_produced += ram_bytes_used(target);
            }
        }
        if let Some(request) = upsert {
            match &mut outcome {
                ItemOutcome::Kept => {
                    if let Err(e) = item.update.as_mut().expect("an update").set_ingested(request.source) {
                        outcome = ItemOutcome::Failed(e, None);
                    }
                    // the upsert request's pipelines have run (its
                    // pipeline is the no-op one from here on)
                    item.pipeline = Some(ingest::NOOP_PIPELINE_NAME.to_string());
                }
                // an update's failure is not redirected to a failure store
                ItemOutcome::Failed(_, store) => *store = None,
                ItemOutcome::Dropped => {}
            }
        }
        match outcome {
            ItemOutcome::Kept => {}
            ItemOutcome::Failed(e, store) => {
                s.total.failed += 1;
                failures[i] = Some(e);
                stores[i] = store;
            }
            ItemOutcome::Dropped => dropped[i] = true,
        }
    }
    Ok(IngestPhase { failures, stores, dropped, took_millis: Some(started.elapsed().as_millis()) })
}

/// XContentBuilder.map over the map XContentParser.map() read: every
/// object a HashMap (its keys in that map's iteration order), numbers as
/// Integer, Long, BigInteger or Double, written back as JSON.
pub(crate) fn write_as_map(n: &JNode, out: &mut String) -> Result<(), EsException> {
    match &n.val {
        JVal::Obj(fields) => {
            let keys: Vec<&str> = fields.iter().map(|(k, _)| k.as_str()).collect();
            out.push('{');
            for (j, i) in hash_map_order(&keys).into_iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                out.push_str(&crate::json::string(&fields[i].0));
                out.push(':');
                write_as_map(&fields[i].1, out)?;
            }
            out.push('}');
        }
        JVal::Arr(items) => {
            out.push('[');
            for (j, item) in items.iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                write_as_map(item, out)?;
            }
            out.push(']');
        }
        JVal::Str(s) => out.push_str(&crate::json::string(s)),
        JVal::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        JVal::Null => out.push_str("null"),
        JVal::Num { raw, is_int: true } => {
            // Integer, Long or BigInteger: its toString
            let digits = raw.strip_prefix('-').unwrap_or(raw);
            if digits.bytes().all(|b| b == b'0') {
                out.push('0');
            } else {
                out.push_str(raw);
            }
        }
        JVal::Num { raw, is_int: false } => {
            // a Double, written by Jackson's writeNumber(double): the
            // non-finite values as quoted names
            let d: f64 = raw.parse().map_err(|_| EsException::internal(format!("unreadable number [{raw}]")))?;
            if d.is_infinite() {
                out.push_str(if d > 0.0 { "\"Infinity\"" } else { "\"-Infinity\"" });
            } else {
                out.push_str(&es_data::java_fmt::java_double(d));
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------ validation

/// ConfigurationUtils.newConfigurationException(type, tag, property, reason):
/// an ElasticsearchParseException with the processor's type and tag and
/// the property as metadata.
pub(crate) fn configuration_exception(processor_type: Option<&str>, tag: Option<&str>, property: Option<&str>, reason: &str) -> EsException {
    let msg = match property {
        None => reason.to_string(),
        Some(p) => format!("[{p}] {reason}"),
    };
    add_processor_metadata(EsException::new("parse_exception", msg, 400), processor_type, tag, property)
}

/// ConfigurationUtils.addMetadataToException
fn add_processor_metadata(mut e: EsException, processor_type: Option<&str>, tag: Option<&str>, property: Option<&str>) -> EsException {
    if let Some(t) = processor_type {
        e = e.with_meta("processor_type", t);
    }
    if let Some(t) = tag {
        e = e.with_meta("processor_tag", t);
    }
    if let Some(p) = property {
        e = e.with_meta("property_name", p);
    }
    e
}

/// A map as XContentParser.map() reads it: a HashMap whose entries
/// `remove` takes out one by one.
pub(crate) struct ConfigMap<'a> {
    entries: Vec<(&'a str, &'a JNode)>,
}

impl<'a> ConfigMap<'a> {
    pub(crate) fn new(fields: &'a [(String, JNode)]) -> ConfigMap<'a> {
        ConfigMap { entries: fields.iter().map(|(k, v)| (k.as_str(), v)).collect() }
    }

    pub(crate) fn contains_key(&self, key: &str) -> bool {
        self.entries.iter().any(|(k, _)| *k == key)
    }

    /// Map.remove: the value, None for an absent key or a null value
    pub(crate) fn remove(&mut self, key: &str) -> Option<&'a JNode> {
        let i = self.entries.iter().position(|(k, _)| *k == key)?;
        let (_, v) = self.entries.remove(i);
        (!matches!(v.val, JVal::Null)).then_some(v)
    }

    /// The entries left, as the map holds them.
    pub(crate) fn entries(&self) -> Vec<(&'a str, &'a JNode)> {
        self.entries.clone()
    }

    /// The keys left, in HashMap iteration order.
    fn remaining_keys(&self) -> Vec<&'a str> {
        let keys: Vec<&str> = self.entries.iter().map(|(k, _)| *k).collect();
        hash_map_order(&keys).into_iter().map(|i| keys[i]).collect()
    }
}

/// The class of a value XContentParser.map() reads.
pub(crate) fn class_of(n: &JNode) -> &'static str {
    match &n.val {
        JVal::Obj(_) => "java.util.HashMap",
        _ => java_class(&to_value(n)),
    }
}

/// ConfigurationUtils.readOptionalStringProperty
pub(crate) fn read_optional_string(
    processor_type: Option<&str>,
    tag: Option<&str>,
    config: &mut ConfigMap,
    property: &str,
) -> Result<Option<String>, EsException> {
    match config.remove(property) {
        None => Ok(None),
        Some(JNode { val: JVal::Str(s), .. }) => Ok(Some(s.clone())),
        Some(other) => Err(configuration_exception(
            processor_type,
            tag,
            Some(property),
            &format!("property isn't a string, but of type [{}]", class_of(other)),
        )),
    }
}

/// ConfigurationUtils.readStringProperty without a default
pub(crate) fn read_string(processor_type: Option<&str>, tag: Option<&str>, config: &mut ConfigMap, property: &str) -> Result<String, EsException> {
    if !config.entries.iter().any(|(k, v)| *k == property && !matches!(v.val, JVal::Null)) {
        config.remove(property);
        return Err(configuration_exception(processor_type, tag, Some(property), "required property is missing"));
    }
    Ok(read_optional_string(processor_type, tag, config, property)?.unwrap_or_default())
}

/// ConfigurationUtils.readBooleanProperty
pub(crate) fn read_boolean(
    processor_type: Option<&str>,
    tag: Option<&str>,
    config: &mut ConfigMap,
    property: &str,
    default: bool,
) -> Result<bool, EsException> {
    match config.remove(property) {
        None => Ok(default),
        Some(JNode { val: JVal::Bool(b), .. }) => Ok(*b),
        Some(other) => Err(configuration_exception(
            processor_type,
            tag,
            Some(property),
            &format!("property isn't a boolean, but of type [{}]", class_of(other)),
        )),
    }
}

/// ConfigurationUtils.readObject
pub(crate) fn read_object<'a>(processor_type: Option<&str>, tag: Option<&str>, config: &mut ConfigMap<'a>, property: &str) -> Result<&'a JNode, EsException> {
    config.remove(property).ok_or_else(|| configuration_exception(processor_type, tag, Some(property), "required property is missing"))
}

/// ConfigurationUtils.readMediaTypeProperty
pub(crate) fn read_media_type(
    processor_type: Option<&str>,
    tag: Option<&str>,
    config: &mut ConfigMap,
    property: &str,
    default: &str,
) -> Result<crate::ingest_doc::MediaType, EsException> {
    let media_type = read_optional_string(processor_type, tag, config, property)?.unwrap_or_else(|| default.to_string());
    crate::ingest_doc::MediaType::parse(&media_type).ok_or_else(|| {
        configuration_exception(processor_type, tag, Some(property), &format!("property does not contain a supported media type [{media_type}]"))
    })
}

/// ConfigurationUtils.readOptionalListOrString: a string or a list of
/// them (a list holding anything else is refused: Elasticsearch fails it
/// with a ClassCastException later on).
pub(crate) fn read_optional_list_or_string(
    processor_type: Option<&str>,
    tag: Option<&str>,
    config: &mut ConfigMap,
    property: &str,
) -> Result<Vec<String>, EsException> {
    match config.remove(property) {
        None => Ok(Vec::new()),
        Some(JNode { val: JVal::Str(s), .. }) => Ok(vec![s.clone()]),
        Some(JNode { val: JVal::Arr(items), .. }) => items
            .iter()
            .map(|i| match &i.val {
                JVal::Str(s) => Ok(s.clone()),
                _ => Err(EsException::not_supported(format!(
                    "a [{property}] list holding a value other than a string is not supported yet"
                ))),
            })
            .collect(),
        Some(other) => Err(configuration_exception(
            processor_type,
            tag,
            Some(property),
            &format!("property isn't a list, but of type [{}]", class_of(other)),
        )),
    }
}

/// Object.toString of a value XContentParser.map() reads (maps print in
/// HashMap order).
pub(crate) fn java_to_string(n: &JNode) -> String {
    match &n.val {
        JVal::Null => "null".into(),
        JVal::Bool(b) => b.to_string(),
        JVal::Str(s) => s.clone(),
        // an integer token is the Integer, Long or BigInteger it holds; any
        // other number the Double
        JVal::Num { raw, is_int: true } => match raw.parse::<i64>() {
            Ok(v) => v.to_string(),
            Err(_) => raw.clone(),
        },
        JVal::Num { raw, is_int: false } => es_data::java_fmt::java_double(raw.parse::<f64>().unwrap_or_default()),
        JVal::Arr(items) => format!("[{}]", items.iter().map(java_to_string).collect::<Vec<_>>().join(", ")),
        JVal::Obj(fields) => {
            let keys: Vec<&str> = fields.iter().map(|(k, _)| k.as_str()).collect();
            let parts: Vec<String> =
                hash_map_order(&keys).into_iter().map(|i| format!("{}={}", fields[i].0, java_to_string(&fields[i].1))).collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

/// IngestService.validatePipeline for a config XContentHelper.convertToMap
/// read: the system properties refused, then Pipeline.create.
fn validate_pipeline(id: &str, fields: &[(String, JNode)]) -> Result<Pipeline, EsException> {
    let config = ConfigMap::new(fields);
    // validateNoSystemPropertiesInPipelineConfig
    for key in [CREATED_DATE_MILLIS, CREATED_DATE, MODIFIED_DATE_MILLIS, MODIFIED_DATE] {
        if config.contains_key(key) {
            return Err(EsException::new(
                "parse_exception",
                format!("Provided a pipeline property which is managed by the system: {key}."),
                400,
            ));
        }
    }
    // the name check (validateIndexOrAliasName) is a critical deprecation
    if let Err(error) = es_index::aliases::validate_index_or_alias_name(id) {
        es_data::header_warning::add_warning(&format!(
            "Pipeline name [{id}] will be disallowed in a future version for the following reason: {error}"
        ));
    }
    create_pipeline(id, fields)
}

/// Pipeline.create: a stored pipeline's config read into a pipeline.
pub(crate) fn create_pipeline(id: &str, fields: &[(String, JNode)]) -> Result<Pipeline, EsException> {
    let mut config = ConfigMap::new(fields);
    read_optional_string(None, None, &mut config, "description")?;
    // readIntProperty: Integer.parseInt of the value's text
    if let Some(v) = config.remove("version") {
        let text = java_to_string(v);
        if java_parse_long(&text).and_then(|n| i32::try_from(n).ok()).is_none() {
            return Err(configuration_exception(None, None, Some("version"), &format!("property cannot be converted to an int [{text}]")));
        }
    }
    if let Some(v) = config.remove("_meta") {
        if !matches!(v.val, JVal::Obj(_)) {
            return Err(configuration_exception(
                None,
                None,
                Some("_meta"),
                &format!("property isn't a map, but of type [{}]", class_of(v)),
            ));
        }
    }
    if let Some(v) = config.remove("deprecated") {
        if !matches!(v.val, JVal::Bool(_)) {
            return Err(configuration_exception(
                None,
                None,
                Some("deprecated"),
                &format!("property isn't a boolean, but of type [{}]", class_of(v)),
            ));
        }
    }
    let mut flexible = false;
    if let Some(pattern) = read_optional_string(None, None, &mut config, "field_access_pattern")? {
        // IngestPipelineFieldAccessPattern.isValidAccessPattern
        if pattern != "classic" && pattern != "flexible" {
            return Err(EsException::new(
                "parse_exception",
                format!("pipeline [{id}] doesn't support value of [{pattern}] for parameter [field_access_pattern]"),
                400,
            ));
        }
        flexible = pattern == "flexible";
    }
    // readList: required
    let processors = match config.remove("processors") {
        None => return Err(configuration_exception(None, None, Some("processors"), "required property is missing")),
        Some(JNode { val: JVal::Arr(items), .. }) => items,
        Some(other) => {
            return Err(configuration_exception(
                None,
                None,
                Some("processors"),
                &format!("property isn't a list, but of type [{}]", class_of(other)),
            ))
        }
    };
    let processors = read_processor_configs(processors)?;
    let on_failure = match config.remove("on_failure") {
        None => None,
        Some(JNode { val: JVal::Arr(items), .. }) => Some(items),
        Some(other) => {
            return Err(configuration_exception(
                None,
                None,
                Some("on_failure"),
                &format!("property isn't a list, but of type [{}]", class_of(other)),
            ))
        }
    };
    let on_failure = match on_failure {
        Some(items) => Some(read_processor_configs(items)?),
        None => None,
    };
    // readOptionalStringOrLongProperty: the dates a stored pipeline holds
    for key in [CREATED_DATE_MILLIS, MODIFIED_DATE_MILLIS] {
        if let Some(v) = config.remove(key) {
            let ok = match &v.val {
                JVal::Str(_) => true,
                JVal::Num { raw, is_int: true } => raw.parse::<i64>().is_ok(),
                _ => false,
            };
            if !ok {
                return Err(configuration_exception(
                    None,
                    None,
                    Some(key),
                    &format!("property isn't a string or long, but of type [{}]", class_of(v)),
                ));
            }
        }
    }
    let left = config.remaining_keys();
    if !left.is_empty() {
        return Err(EsException::new(
            "parse_exception",
            format!("pipeline [{id}] doesn't support one or more provided configuration parameters [{}]", left.join(", ")),
            400,
        ));
    }
    if on_failure.as_ref().is_some_and(Vec::is_empty) {
        return Err(EsException::new("parse_exception", format!("pipeline [{id}] cannot have an empty on_failure option defined"), 400));
    }
    let mut pipeline = Pipeline {
        id: id.to_string(),
        root: Compound { ignore_failure: false, processors, on_failure: on_failure.unwrap_or_default() },
        flexible,
        record_metrics: true,
    };
    pipeline.number_metrics();
    Ok(pipeline)
}

/// ConfigurationUtils.readProcessorConfigs: each entry of each map read
/// as a processor (a map's entries in its HashMap order), the failures
/// gathered (the first one carries the others as suppressed).
fn read_processor_configs(configs: &[JNode]) -> Result<Vec<Processor>, EsException> {
    let mut failures = Vec::new();
    let mut processors = Vec::new();
    for item in configs {
        // the List<Map<String, Object>> element cast
        let JVal::Obj(entries) = &item.val else {
            if matches!(item.val, JVal::Null) {
                // the JDK's helpful NullPointerException message
                let reason = r#"Cannot invoke "java.util.Map.entrySet()" because "processorConfigWithKey" is null"#;
                return Err(EsException { status: 500, ..EsException::java("null_pointer_exception", reason) });
            }
            let class = class_of(item);
            let reason = format!(
                "class {class} cannot be cast to class java.util.Map ({class} and java.util.Map are in module java.base of loader 'bootstrap')"
            );
            return Err(EsException { status: 500, ..EsException::java("class_cast_exception", reason) });
        };
        let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
        for i in hash_map_order(&keys) {
            let (processor_type, value) = &entries[i];
            if matches!(value.val, JVal::Null) {
                failures.push(configuration_exception(Some(processor_type), None, None, "processor config cannot be [null]"));
                continue;
            }
            match read_processor(processor_type, value) {
                Ok(p) => processors.push(p),
                Err(e) => failures.push(e),
            }
        }
    }
    match EsException::first_suppressing_others(failures) {
        Some(e) => Err(e),
        None => Ok(processors),
    }
}

/// ConfigurationUtils.readProcessor
pub(crate) fn read_processor(processor_type: &str, value: &JNode) -> Result<Processor, EsException> {
    match &value.val {
        JVal::Obj(fields) => read_processor_map(processor_type, fields),
        // a script given as a string: its inline source
        JVal::Str(_) if processor_type == "script" => read_processor_map(processor_type, &[("source".to_string(), value.clone())]),
        _ => Err(configuration_exception(
            Some(processor_type),
            None,
            None,
            &format!("property isn't a map, but of type [{}]", class_of(value)),
        )),
    }
}

/// The processor types this node runs (the processor factories it has),
/// sorted.
pub(crate) const PROCESSOR_TYPES: [&str; 37] = [
    "append",
    "bytes",
    "community_id",
    "convert",
    "csv",
    "date",
    "date_index_name",
    "dissect",
    "dot_expander",
    "drop",
    "fail",
    "fingerprint",
    "foreach",
    "grok",
    "gsub",
    "html_strip",
    "join",
    "json",
    "kv",
    "lowercase",
    "network_direction",
    "normalize_for_stream",
    "pipeline",
    "recover_failure_document",
    "remove",
    "rename",
    "reroute",
    "script",
    "set",
    "sort",
    "split",
    "terminate",
    "trim",
    "uppercase",
    "uri_parts",
    "urldecode",
    "user_agent",
];

fn read_processor_map(processor_type: &str, fields: &[(String, JNode)]) -> Result<Processor, EsException> {
    let mut config = ConfigMap::new(fields);
    let tag = read_optional_string(None, None, &mut config, "tag")?;
    let description = read_optional_string(None, tag.as_deref(), &mut config, "description")?;
    // extractConditional: normalizeScript, then Script.parse
    let mut condition = None;
    if let Some(script) = config.remove("if") {
        let normalized = match &script.val {
            JVal::Obj(_) => to_value(script),
            JVal::Str(s) => serde_json::json!({ "source": s }),
            _ => {
                return Err(configuration_exception(
                    Some("conditional"),
                    None,
                    Some("script"),
                    &format!("property isn't a map or string, but of type [{}]", class_of(script)),
                ))
            }
        };
        condition = Some(crate::script::parse_script_json(&normalized)?);
    }
    let factory: fn(Option<&str>, &mut ConfigMap) -> Result<Kind, EsException> = match processor_type {
        "set" => SetProcessor::create,
        "fail" => FailProcessor::create,
        "reroute" => RerouteProcessor::create,
        "pipeline" => crate::ingest_processors::create_pipeline_processor,
        "lowercase" => |tag, config| crate::ingest_mutate::StringProcessor::create("lowercase", tag, config),
        "uppercase" => |tag, config| crate::ingest_mutate::StringProcessor::create("uppercase", tag, config),
        "trim" => |tag, config| crate::ingest_mutate::StringProcessor::create("trim", tag, config),
        "urldecode" => |tag, config| crate::ingest_mutate::StringProcessor::create("urldecode", tag, config),
        "bytes" => |tag, config| crate::ingest_mutate::StringProcessor::create("bytes", tag, config),
        "gsub" => |tag, config| crate::ingest_mutate::StringProcessor::create("gsub", tag, config),
        "html_strip" => |tag, config| crate::ingest_mutate::StringProcessor::create("html_strip", tag, config),
        "split" => crate::ingest_mutate::create_split,
        "join" => crate::ingest_mutate::create_join,
        "sort" => crate::ingest_mutate::create_sort,
        "append" => crate::ingest_mutate::AppendProcessor::create,
        "remove" => crate::ingest_mutate::create_remove,
        "rename" => crate::ingest_mutate::create_rename,
        "dissect" => crate::ingest_mutate::create_dissect,
        "drop" => crate::ingest_mutate::create_drop,
        "script" => crate::ingest_mutate::create_script,
        "terminate" => crate::ingest_parse::create_terminate,
        "dot_expander" => crate::ingest_parse::create_dot_expander,
        "convert" => crate::ingest_parse::create_convert,
        "json" => crate::ingest_parse::create_json,
        "csv" => crate::ingest_parse::create_csv,
        "kv" => crate::ingest_parse::create_kv,
        "foreach" => crate::ingest_parse::create_foreach,
        "uri_parts" => crate::ingest_parse::create_uri_parts,
        "date" => crate::ingest_date::create_date,
        "community_id" => crate::ingest_network::create_community_id,
        "recover_failure_document" => crate::ingest_parse::create_recover_failure_document,
        "date_index_name" => crate::ingest_date::create_date_index_name,
        "user_agent" => crate::ingest_user_agent::create_user_agent,
        "fingerprint" => crate::ingest_fingerprint::create_fingerprint,
        "network_direction" => crate::ingest_network::create_network_direction,
        "registered_domain" => crate::ingest_registered_domain::create_registered_domain,
        "grok" => crate::grok::create_grok,
        "normalize_for_stream" => crate::ingest_otel::create_normalize_for_stream,
        _ if ES_PROCESSOR_TYPES.contains(&processor_type) => {
            return Err(EsException::not_supported(format!("ingest processors are not supported yet: [{processor_type}]")))
        }
        _ => {
            return Err(configuration_exception(
                Some(processor_type),
                tag.as_deref(),
                None,
                &format!("No processor type exists with name [{processor_type}]"),
            ))
        }
    };
    let ignore_failure = read_boolean(None, None, &mut config, "ignore_failure", false)?;
    let on_failure = match config.remove("on_failure") {
        None => None,
        Some(JNode { val: JVal::Arr(items), .. }) => Some(read_processor_configs(items)?),
        Some(other) => {
            return Err(configuration_exception(
                None,
                None,
                Some("on_failure"),
                &format!("property isn't a list, but of type [{}]", class_of(other)),
            ))
        }
    };
    if on_failure.as_ref().is_some_and(Vec::is_empty) {
        return Err(configuration_exception(Some(processor_type), tag.as_deref(), Some("on_failure"), "processors list cannot be empty"));
    }
    let created = factory(tag.as_deref(), &mut config).and_then(|kind| {
        let left = config.remaining_keys();
        if !left.is_empty() {
            return Err(EsException::new(
                "parse_exception",
                format!("processor [{processor_type}] doesn't support one or more provided configuration parameters [{}]", left.join(", ")),
                400,
            ));
        }
        Ok(kind)
    });
    // newConfigurationException(type, tag, null, e)
    let kind = created.map_err(|e| add_processor_metadata(e, Some(processor_type), tag.as_deref(), None))?;
    // DotExpanderProcessor.Factory passes no description on
    let own_description = if processor_type == "dot_expander" { None } else { description.clone() };
    let processor = Processor { tag: tag.clone(), description: own_description, kind, metric_slot: None, condition: None };
    let on_failure = on_failure.unwrap_or_default();
    let mut processor = if !on_failure.is_empty() || ignore_failure {
        // OnFailureProcessor
        Processor {
            tag: None,
            description: None,
            kind: Kind::OnFailure(Box::new(Compound { ignore_failure, processors: vec![processor], on_failure })),
            metric_slot: None,
            condition: None,
        }
    } else {
        processor
    };
    // ConditionalProcessor around it all: its script compiled now (the
    // failure keeps the processor's own type, which the outer
    // newConfigurationException puts last)
    if let Some(script) = condition {
        let compiled = crate::write_script::Applier::compile_ingest(&script, true)
            .map_err(|e| add_processor_metadata(e, Some(processor_type), tag.as_deref(), None))?;
        processor.condition = Some(Box::new(Condition { applier: compiled, source: script.id_or_code.clone() }));
        processor.tag = tag;
        processor.description = description;
    }
    Ok(processor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validate(body: &str) -> Result<(), EsException> {
        let fields = crate::legacy_templates::convert_to_map(body.as_bytes()).unwrap();
        validate_pipeline("p", &fields).map(|_| ())
    }

    fn reason(body: &str) -> String {
        validate(body).unwrap_err().reason
    }

    #[test]
    fn empty_pipelines_pass() {
        assert!(validate(r#"{"processors":[]}"#).is_ok());
        assert!(validate(r#"{"processors":[{}],"description":"d","version":"7","_meta":{},"deprecated":true}"#).is_ok());
        assert!(validate(r#"{"processors":[],"field_access_pattern":"flexible"}"#).is_ok());
    }

    #[test]
    fn property_errors() {
        assert_eq!(reason("{}"), "[processors] required property is missing");
        assert_eq!(reason("[]"), "[processors] required property is missing");
        assert_eq!(reason(r#"{"processors":"x"}"#), "[processors] property isn't a list, but of type [java.lang.String]");
        assert_eq!(reason(r#"{"description":1,"processors":[]}"#), "[description] property isn't a string, but of type [java.lang.Integer]");
        assert_eq!(reason(r#"{"version":5000000000,"processors":[]}"#), "[version] property cannot be converted to an int [5000000000]");
        assert_eq!(reason(r#"{"version":1.0,"processors":[]}"#), "[version] property cannot be converted to an int [1.0]");
        assert_eq!(reason(r#"{"processors":[],"on_failure":[]}"#), "pipeline [p] cannot have an empty on_failure option defined");
        assert_eq!(
            reason(r#"{"processors":[],"created_date_millis":1}"#),
            "Provided a pipeline property which is managed by the system: created_date_millis."
        );
        let e = validate(r#"{"processors":[],"_meta":1}"#).unwrap_err();
        assert_eq!(e.reason, "[_meta] property isn't a map, but of type [java.lang.Integer]");
        assert_eq!(e.metadata, vec![("property_name".to_string(), vec!["_meta".to_string()])]);
    }

    #[test]
    fn processors_fail_and_are_gathered() {
        let e = validate(r#"{"processors":[{"foo":{"tag":"t"}},{"bar":null}]}"#).unwrap_err();
        assert_eq!(e.reason, "No processor type exists with name [foo]");
        assert_eq!(e.suppressed.len(), 1);
        assert_eq!(e.suppressed[0].reason, "processor config cannot be [null]");
        let e = validate(r#"{"processors":[{"enrich":{}}]}"#).unwrap_err();
        assert_eq!(e.error_type, "feature_not_supported");
        let e = validate(r#"{"processors":[{"set":{"tag":"t"}}]}"#).unwrap_err();
        assert_eq!(e.reason, "[field] required property is missing");
        let meta: Vec<&str> = e.metadata.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(meta.len(), 3);
        let e = validate(r#"{"processors":[{"set":{"field":"a","value":1,"x":1,"y":2}}]}"#).unwrap_err();
        assert_eq!(e.reason, "processor [set] doesn't support one or more provided configuration parameters [x, y]");
        let e = validate(r#"{"processors":[{"fail":{"message":"{{x"}}]}"#).unwrap_err();
        assert_eq!((e.error_type.as_str(), e.reason.as_str()), ("script_exception", "Improperly closed variable @[query-template:1]"));
        assert!(validate(r#"{"processors":[{"set":{"field":"a","copy_from":"b"}},{"reroute":{"dataset":"d"}},{"pipeline":{"name":"x"}}]}"#).is_ok());
        let e = validate(r#"{"processors":["x"]}"#).unwrap_err();
        assert_eq!((e.error_type.as_str(), e.status), ("class_cast_exception", 500));
    }
}

/// RestSimulateIngestAction: GET or POST /_ingest[/{index}]/_simulate. The
/// body's docs become the index requests of a SimulateBulkRequest; their
/// pipelines run (with the request's pipeline substitutions), and each
/// document that comes through is parsed with the mapping its index has, or
/// the one its templates would give it (TransportSimulateBulkAction
/// .validateMappings), without anything being written. Template
/// substitutions and mapping additions are refused as not supported yet.
pub fn simulate_ingest(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let default_index = req.param("index");
    // the _source parameters apply to update items, which this API has none of
    let _fetch = crate::source_filter::FetchSourceContext::parse_from_rest_request(req)?;
    let default_pipeline = req.param("pipeline");
    if !req.has_content() && !req.has_param("source") {
        return Err(EsException::new("parse_exception", "request body or source parameter is required", 400));
    }
    let source = crate::search_params::content_or_source_param(req)?;
    let merge_type = req.param("merge_type");
    req.finish_prepare()?;

    // XContentHelper.convertToMap, then the substitutions taken out
    let fields = crate::legacy_templates::convert_to_map(&source)?;
    let mut body = ConfigMap::new(&fields);
    let substitutions: Vec<(String, Vec<(String, JNode)>)> = match body.remove("pipeline_substitutions") {
        None => Vec::new(),
        Some(JNode { val: JVal::Obj(entries), .. }) => entries
            .iter()
            .map(|(id, config)| match &config.val {
                JVal::Obj(c) => Ok((id.clone(), c.clone())),
                _ => Err(EsException::not_supported(format!("a [pipeline_substitutions] entry [{id}] that is not an object is not supported yet"))),
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err(EsException::not_supported("[pipeline_substitutions] that is not an object is not supported yet")),
    };
    for key in ["component_template_substitutions", "index_template_substitutions", "mapping_addition"] {
        if body.remove(key).is_some() {
            return Err(EsException::not_supported(format!("[{key}] in a simulate ingest request is not supported yet")));
        }
    }
    let lines = simulate_bulk_lines(&mut body)?;
    let mut items = crate::documents::simulate_items(&lines, default_index, default_pipeline, req.media.rest_api_version == Some(8))?;

    // TransportAbstractBulkAction.applyPipelines, then doInternalExecute
    let phase = run_pipelines_with(node, &mut items, &substitutions, &[])?;
    if let Some(t) = merge_type.as_deref() {
        if t != "index" && t != "template" {
            return Err(EsException::illegal_argument(format!("Unsupported merge type '{t}'. Valid values are 'index' and 'template'.")));
        }
    }
    let mut docs = Vec::with_capacity(items.len());
    for ((item, failure), dropped) in items.iter().zip(phase.failures).zip(phase.dropped) {
        let id = item.id.as_deref().map(crate::json::string);
        if dropped {
            // the noop UpdateResponse of BulkRequestModifier.markItemAsDropped
            docs.push(format!(
                r#"{{"doc":{{"_index":{},"_id":{},"_version":{},"result":"noop","_shards":{{"total":0,"successful":0,"failed":0}},"_seq_no":-2,"_primary_term":0}}}}"#,
                crate::json::string(&item.index),
                crate::json::string(item.id.as_deref().unwrap_or("auto-generated")),
                item.request_version()
            ));
            continue;
        }
        if let Some(e) = failure {
            docs.push(format!(
                r#"{{"doc":{{"_id":{},"_index":{},"error":{{{}}}}}}}"#,
                id.unwrap_or_else(|| "null".into()),
                crate::json::string(&item.index),
                crate::rest::exception_fields(&e, false)
            ));
            continue;
        }
        let (effective, validation) = validate_mapping(node, item)?;
        let root = es_data::json::parse(&item.source).map_err(crate::admin::body_parse_error)?;
        let mut source_json = String::new();
        write_as_map(&root, &mut source_json)?;
        let mut doc = format!(
            r#""_id":{},"_index":{},"_version":{},"_source":{source_json},"executed_pipelines":[{}]"#,
            // SimulateIndexResponse: an absent id
            id.unwrap_or_else(|| crate::json::string("<n/a>")),
            crate::json::string(&item.index),
            item.version,
            item.executed_pipelines.iter().map(|p| crate::json::string(p)).collect::<Vec<_>>().join(",")
        );
        match validation {
            Ok(ignored) if !ignored.is_empty() => {
                let fields: Vec<String> = ignored.iter().map(|f| format!(r#"{{"field":{}}}"#, crate::json::string(f))).collect();
                doc.push_str(&format!(r#","ignored_fields":[{}]"#, fields.join(",")));
            }
            Ok(_) => {}
            Err(e) => doc.push_str(&format!(r#","error":{{{}}}"#, crate::rest::exception_fields(&e, false))),
        }
        doc.push_str(&format!(r#","effective_mapping":{}"#, effective.map(|v| v.to_string()).unwrap_or_else(|| "{}".into())));
        docs.push(format!(r#"{{"doc":{{{doc}}}}}"#));
    }
    Ok(Response::json(200, format!(r#"{{"docs":[{}]}}"#, docs.join(","))))
}

/// RestSimulateIngestAction.convertToBulkRequestXContentBytes: an index
/// action line per document (its _index and _id) and the fields of its
/// _source, in the order of the map they were read into.
fn simulate_bulk_lines(body: &mut ConfigMap) -> Result<Vec<u8>, EsException> {
    // ConfigurationUtils.readList
    let docs = match body.remove("docs") {
        None => return Err(configuration_exception(None, None, Some("docs"), "required property is missing")),
        Some(JNode { val: JVal::Arr(docs), .. }) => docs,
        Some(other) => {
            return Err(configuration_exception(
                None,
                None,
                Some("docs"),
                &format!("property isn't a list, but of type [{}]", class_of(other)),
            ))
        }
    };
    if docs.is_empty() {
        return Err(EsException::illegal_argument("must specify at least one document in [docs]"));
    }
    let mut out = Vec::new();
    for doc in docs {
        let fields = match &doc.val {
            JVal::Null => return Err(EsException::illegal_argument("malformed [docs] section, should include an inner object")),
            JVal::Obj(fields) => fields,
            _ => return Err(EsException::not_supported("a [docs] entry that is not an object is not supported yet")),
        };
        let mut config = ConfigMap::new(fields);
        // ConfigurationUtils.readMap
        let source = match config.remove("_source") {
            None => return Err(configuration_exception(None, None, Some("_source"), "required property is missing")),
            Some(n @ JNode { val: JVal::Obj(_), .. }) => n,
            Some(other) => {
                return Err(configuration_exception(
                    None,
                    None,
                    Some("_source"),
                    &format!("property isn't a map, but of type [{}]", class_of(other)),
                ))
            }
        };
        let index = read_optional_string(None, None, &mut config, "_index")?;
        let id = read_optional_string(None, None, &mut config, "_id")?;
        let mut action = Map::new();
        if let Some(index) = index {
            action.insert("_index".into(), Value::String(index));
        }
        if let Some(id) = id {
            action.insert("_id".into(), Value::String(id));
        }
        out.extend(serde_json::json!({ "index": action }).to_string().into_bytes());
        out.push(b'\n');
        let mut data = String::new();
        write_as_map(source, &mut data)?;
        out.extend(data.into_bytes());
        out.push(b'\n');
    }
    Ok(out)
}

/// TransportSimulateBulkAction.validateMappings for one document: the
/// effective mapping (the index's, or what its templates resolve to), and
/// the fields its parse ignored or the exception it failed with. A target
/// without a mapping is not validated.
fn validate_mapping(node: &Node, item: &WriteItem) -> Result<(Option<Value>, Result<Vec<String>, EsException>), EsException> {
    use crate::action::Resolved;
    let svc = node.indices_service()?;
    // an index, an alias or a data stream: its write index's mapping
    let existing = match node.resolve(&item.index) {
        Some(Resolved::Managed(index)) => Some(Ok(index)),
        Some(Resolved::Static(_)) => {
            return Err(EsException::not_supported(format!("simulating ingest into the read-only index [{}] is not supported yet", item.index)))
        }
        None => match crate::resolver::Project::from_node(node) {
            Ok(project) if project.has_abstraction(&item.index) => Some(
                match item.create {
                    true => crate::resolver::resolve_create_write_index(&project, &item.index, &item.source),
                    // IndexAbstraction.getWriteIndex(request, project): a
                    // data stream's write index whatever the op type
                    false => crate::resolver::resolve_write_index(&project, &item.index, true),
                }
                .and_then(|w| match node.resolve(&w) {
                    Some(Resolved::Managed(index)) => Ok(index),
                    _ => Err(EsException::not_supported(format!("simulating ingest into [{w}] is not supported yet"))),
                }),
            ),
            _ => None,
        },
    };
    let parse = |mapping: &es_data::mapping::Mapping| -> Result<Vec<String>, EsException> {
        let seq = es_data::document::SeqNos { version: 1, seq_no: -2, primary_term: 0 };
        let parsed =
            es_data::document::parse_routed_document(mapping, item.id.as_deref(), item.routing.as_deref(), &item.source, &seq)
                .map_err(EsException::from)?;
        // the _ignored StringFields of the document
        Ok(parsed
            .fields
            .iter()
            .filter(|f| f.name == "_ignored")
            .filter_map(|f| match &f.invert {
                Some((_, _, core_codec_lucene::indexing_chain::InvertValue::Term(t))) => Some(String::from_utf8_lossy(t).into_owned()),
                _ => None,
            })
            .collect())
    };
    match existing {
        Some(Err(e)) => Ok((None, Err(e))),
        Some(Ok(index)) => match index.mapping_source() {
            None => Ok((None, Ok(Vec::new()))),
            Some(source) => {
                let result = parse(&index.mapping());
                Ok((Some(source), result))
            }
        },
        None => match svc.simulated_template_mapping(&item.index)? {
            Err(e) => Ok((None, Err(e))),
            Ok(None) => Ok((None, Ok(Vec::new()))),
            Ok(Some(source)) => {
                // a throwaway index of default settings takes the mapping
                let result = (|| {
                    let analysis = es_index::settings::index_analyzers(&Default::default(), &item.index)?;
                    let bytes = serde_json::to_vec(&source).expect("JSON serializes");
                    let mut mapping = es_index::index_templates::compose_mappings(&[bytes], &analysis, None, false)?
                        .unwrap_or_else(|| es_data::mapping::Mapping::parse(&serde_json::json!({})).expect("an empty mapping parses"));
                    mapping.apply_index_defaults();
                    parse(&mapping)
                })();
                Ok((Some(source), result))
            }
        },
    }
}
