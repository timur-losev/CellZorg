// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/ingest/:
//   Pipeline.java (execute), CompoundProcessor.java (innerExecute,
//     executeOnFailureOuter, executeOnFailure, putFailureMetadata,
//     removeFailureMetadata, newCompoundProcessorException), OnFailureProcessor.java,
//   PipelineProcessor.java (execute), IngestProcessorException.java,
//   GraphStructureException.java, IngestDocument.java (executePipeline, MAX_PIPELINES),
//   IngestService.java (getProcessorName, collectProcessorMetrics)
//
// Running a pipeline over an ingest document: its processors in turn,
// each failure either ignored (ignore_failure), handled by the on_failure
// processors (the failure described in the `_ingest` map while they run),
// or passed up wrapped with the failed processor's type and tag and the
// pipelines running. A pipeline processor runs another pipeline on the
// same document, a cycle or more than 100 nested pipelines failing it.
// Each run is counted in the pipeline's and its top-level processors'
// metrics.

use std::rc::Rc;
use std::time::Instant;

use es_data::json::JVal;
use es_index::errors::EsException;

use crate::ingest_doc::{node, string_node, IngestDoc, Template};
use crate::ingest_processors::{FailProcessor, RerouteProcessor, SetProcessor};

/// CompoundProcessor.PROCESSOR_TYPE_EXCEPTION_HEADER and its siblings
pub(crate) const PROCESSOR_TYPE_HEADER: &str = "processor_type";
pub(crate) const PROCESSOR_TAG_HEADER: &str = "processor_tag";
pub(crate) const PIPELINE_ORIGIN_HEADER: &str = "pipeline_origin";

/// CompoundProcessor.ON_FAILURE_*_FIELD
const ON_FAILURE_MESSAGE_FIELD: &str = "on_failure_message";
const ON_FAILURE_PROCESSOR_TYPE_FIELD: &str = "on_failure_processor_type";
const ON_FAILURE_PROCESSOR_TAG_FIELD: &str = "on_failure_processor_tag";
const ON_FAILURE_PIPELINE_FIELD: &str = "on_failure_pipeline";

/// IngestDocument.MAX_PIPELINES (es.ingest.max_pipelines)
const MAX_PIPELINES: usize = 100;

/// A pipeline, ready to run.
#[derive(Debug)]
pub(crate) struct Pipeline {
    pub(crate) id: String,
    pub(crate) root: Compound,
    /// field_access_pattern: flexible
    pub(crate) flexible: bool,
    /// whether its runs count in the node's statistics (a simulate
    /// request's substitute pipelines do not)
    pub(crate) record_metrics: bool,
}

/// CompoundProcessor
#[derive(Debug)]
pub(crate) struct Compound {
    pub(crate) ignore_failure: bool,
    pub(crate) processors: Vec<Processor>,
    pub(crate) on_failure: Vec<Processor>,
}

/// A processor with its tag and, for one whose metrics the node
/// statistics list, its place in that list.
#[derive(Debug)]
pub(crate) struct Processor {
    pub(crate) tag: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) kind: Kind,
    pub(crate) metric_slot: Option<usize>,
    /// ConditionalProcessor: the processor runs only when its `if`
    /// condition holds
    pub(crate) condition: Option<Box<Condition>>,
}

/// ConditionalProcessor's script: compiled, and its id or source
/// (getCondition)
#[derive(Debug)]
pub(crate) struct Condition {
    pub(crate) applier: crate::write_script::Applier,
    pub(crate) source: String,
}

#[derive(Debug)]
pub(crate) enum Kind {
    Set(SetProcessor),
    Fail(FailProcessor),
    Reroute(RerouteProcessor),
    /// the ingest-common processors of ingest_mutate.rs
    Common(crate::ingest_mutate::Common),
    /// PipelineProcessor: the name template, ignore_missing_pipeline
    Pipeline(Template, bool),
    /// OnFailureProcessor: one processor with its own ignore_failure and
    /// on_failure processors
    OnFailure(Box<Compound>),
    /// the ingest-common processors of ingest_parse.rs
    Parse(crate::ingest_parse::Parse),
    /// ForEachProcessor: a processor run over each element of a field
    ForEach(Box<crate::ingest_parse::ForEach>),
    /// the date processors of ingest_date.rs
    Date(Box<crate::ingest_date::DateKind>),
    /// the network processors of ingest_network.rs
    Network(Box<crate::ingest_network::CommunityIdProcessor>),
    /// UserAgentProcessor
    UserAgent(Box<crate::ingest_user_agent::UserAgentProcessor>),
    /// FingerprintProcessor
    Fingerprint(Box<crate::ingest_fingerprint::FingerprintProcessor>),
    /// NetworkDirectionProcessor
    NetworkDirection(Box<crate::ingest_network::NetworkDirectionProcessor>),
    /// RegisteredDomainProcessor
    RegisteredDomain(Box<crate::ingest_registered_domain::RegisteredDomainProcessor>),
    /// GrokProcessor
    Grok(Box<crate::grok::GrokProcessor>),
    /// NormalizeForStreamProcessor (ingest-otel)
    NormalizeForStream(Box<crate::ingest_otel::NormalizeForStreamProcessor>),
}

impl Processor {
    /// Processor.getType: a processor with a condition is a
    /// ConditionalProcessor
    pub(crate) fn processor_type(&self) -> &'static str {
        if self.condition.is_some() {
            return "conditional";
        }
        self.kind_type()
    }

    /// The type of the processor a condition wraps.
    pub(crate) fn kind_type(&self) -> &'static str {
        match &self.kind {
            Kind::Set(_) => "set",
            Kind::Fail(_) => "fail",
            Kind::Reroute(_) => "reroute",
            Kind::Common(p) => p.processor_type(),
            Kind::Pipeline(..) => "pipeline",
            Kind::OnFailure(_) => "on_failure",
            Kind::Parse(p) => p.processor_type(),
            Kind::ForEach(_) => "foreach",
            Kind::Date(p) => p.processor_type(),
            Kind::Network(p) => p.processor_type(),
            Kind::UserAgent(p) => p.processor_type(),
            Kind::Fingerprint(p) => p.processor_type(),
            Kind::NetworkDirection(p) => p.processor_type(),
            Kind::RegisteredDomain(p) => p.processor_type(),
            Kind::Grok(p) => p.processor_type(),
            Kind::NormalizeForStream(p) => p.processor_type(),
        }
    }
}

impl Pipeline {
    /// Numbers the processors the node statistics list
    /// (collectProcessorMetrics: the top-level ones, an on_failure wrapper
    /// unwrapped to the processor it wraps).
    pub(crate) fn number_metrics(&mut self) {
        let mut next = 0;
        for p in &mut self.root.processors {
            let target = match &mut p.kind {
                Kind::OnFailure(inner) => &mut inner.processors[0],
                _ => p,
            };
            target.metric_slot = Some(next);
            next += 1;
        }
    }

    /// The (name, type) of each processor the statistics list
    /// (IngestService.getProcessorName: the type, the name of the
    /// pipeline a pipeline processor calls, rendered without a model,
    /// and the tag, joined by colons).
    pub(crate) fn processor_names(&self) -> Vec<(String, &'static str)> {
        self.root
            .processors
            .iter()
            .map(|p| {
                let p = match &p.kind {
                    Kind::OnFailure(inner) => &inner.processors[0],
                    _ => p,
                };
                let mut name = p.kind_type().to_string();
                if let Kind::Pipeline(template, _) = &p.kind {
                    name.push(':');
                    name.push_str(&crate::ingest_doc::render_without_model(template).unwrap_or_default());
                }
                if let Some(tag) = p.tag.as_deref().filter(|t| !t.is_empty()) {
                    name.push(':');
                    name.push_str(tag);
                }
                (name, p.kind_type())
            })
            .collect()
    }
}

/// A change to a metric (IngestMetric.preIngest, postIngest, ingestFailed).
#[derive(Clone, Copy, Debug)]
pub(crate) enum MetricEvent {
    Pre,
    Post(u128),
    Failed,
}

/// What running a pipeline needs from the node.
pub(crate) struct ExecContext<'a> {
    /// IngestService.getPipeline: the pipeline of an id, if there is one
    pub(crate) lookup: &'a dyn Fn(&str) -> Result<Option<Rc<Pipeline>>, EsException>,
    /// a pipeline's metric (None) or one of its processors' changed
    pub(crate) metric: &'a dyn Fn(&str, Option<usize>, MetricEvent),
}

pub(crate) fn graph_structure(msg: String) -> EsException {
    EsException::new("graph_structure_exception", msg, 500)
}

pub(crate) fn wrapper_header<'a>(e: &'a EsException, key: &str) -> Option<&'a Vec<String>> {
    e.wrapper_headers.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// CompoundProcessor.newCompoundProcessorException: the failure wrapped in
/// an IngestProcessorException carrying the processor's type and tag and
/// the pipelines running, unless it already is one.
fn processor_exception(e: EsException, processor: &Processor, doc: &IngestDoc) -> EsException {
    typed_processor_exception(e, processor.processor_type(), processor.tag.as_deref(), doc)
}

/// newCompoundProcessorException for a processor of the given type and tag
pub(crate) fn typed_processor_exception(mut e: EsException, processor_type: &str, tag: Option<&str>, doc: &IngestDoc) -> EsException {
    if wrapper_header(&e, PROCESSOR_TYPE_HEADER).is_some() {
        return e;
    }
    e.wrapper_headers.clear();
    e.wrapper_headers.push((PROCESSOR_TYPE_HEADER.to_string(), vec![processor_type.to_string()]));
    if let Some(tag) = tag {
        e.wrapper_headers.push((PROCESSOR_TAG_HEADER.to_string(), vec![tag.to_string()]));
    }
    let stack = doc.pipeline_stack();
    if !stack.is_empty() {
        e.wrapper_headers.push((PIPELINE_ORIGIN_HEADER.to_string(), stack));
    }
    e
}

/// IngestDocument.executePipeline with Pipeline.execute: Ok(true) to keep
/// the document, Ok(false) when a processor dropped it.
pub(crate) fn execute_pipeline(doc: &mut IngestDoc, pipeline: &Pipeline, cx: &ExecContext) -> Result<bool, EsException> {
    run_pipeline(doc, pipeline, cx, &mut |doc| execute_compound(&pipeline.root, doc, Some(pipeline), cx))
}

/// IngestDocument.executePipeline around a pipeline's processors, which
/// `body` runs (as Pipeline.execute does, or a simulation's tracking
/// processors).
pub(crate) fn run_pipeline(
    doc: &mut IngestDoc,
    pipeline: &Pipeline,
    cx: &ExecContext,
    body: &mut dyn FnMut(&mut IngestDoc) -> Result<bool, EsException>,
) -> Result<bool, EsException> {
    // an empty pipeline is skipped, its metrics untouched
    if pipeline.root.processors.is_empty() {
        return Ok(true);
    }
    if doc.executed_pipelines().len() >= MAX_PIPELINES {
        return Err(graph_structure(format!(
            "Too many nested pipelines. Cannot have more than {MAX_PIPELINES} nested pipelines"
        )));
    }
    if !doc.enter_pipeline(&pipeline.id) {
        return Err(graph_structure(format!("Cycle detected for pipeline: {}", pipeline.id)));
    }
    let previous = put_ingest(doc, "pipeline", string_node(&pipeline.id));
    let record = |event| {
        if pipeline.record_metrics {
            (cx.metric)(&pipeline.id, None, event);
        }
    };
    record(MetricEvent::Pre);
    let started = Instant::now();
    doc.push_access_pattern(pipeline.flexible);
    let result = body(doc);
    doc.pop_access_pattern();
    record(MetricEvent::Post(started.elapsed().as_nanos()));
    if result.is_err() {
        record(MetricEvent::Failed);
    }
    doc.reset_terminate();
    doc.leave_pipeline(&pipeline.id);
    match previous {
        Some(p) => {
            put_ingest(doc, "pipeline", p);
        }
        None => remove_ingest(doc, "pipeline"),
    }
    result
}

fn put_ingest(doc: &mut IngestDoc, key: &str, value: es_data::json::Node) -> Option<es_data::json::Node> {
    let map = doc.ingest_map_mut();
    match map.iter_mut().find(|(k, _)| k == key) {
        Some((_, v)) => Some(std::mem::replace(v, value)),
        None => {
            map.push((key.to_string(), value));
            None
        }
    }
}

fn remove_ingest(doc: &mut IngestDoc, key: &str) {
    doc.ingest_map_mut().retain(|(k, _)| k != key);
}

/// CompoundProcessor.innerExecute; `pipeline` is the one whose processor
/// metrics are kept (none for the processors a foreach wraps)
fn execute_compound(compound: &Compound, doc: &mut IngestDoc, pipeline: Option<&Pipeline>, cx: &ExecContext) -> Result<bool, EsException> {
    let mut i = 0;
    while i < compound.processors.len() && !doc.is_reroute() && !doc.is_terminate() {
        let processor = &compound.processors[i];
        let record = |event| {
            if let (Some(pipeline), Some(slot)) = (pipeline.filter(|p| p.record_metrics), processor.metric_slot) {
                (cx.metric)(&pipeline.id, Some(slot), event);
            }
        };
        // ConditionalProcessor.execute: the condition first; the
        // processor's metrics count only the runs it allowed
        let result = match evaluate(processor, doc) {
            Ok(false) => {
                i += 1;
                continue;
            }
            Ok(true) => {
                record(MetricEvent::Pre);
                let started = Instant::now();
                let result = execute_processor(processor, doc, pipeline, cx);
                record(MetricEvent::Post(started.elapsed().as_nanos()));
                result
            }
            Err(e) => Err(e),
        };
        match result {
            Ok(true) => {}
            Ok(false) => return Ok(false),
            // executeOnFailureOuter
            Err(e) => {
                record(MetricEvent::Failed);
                if compound.ignore_failure {
                    i += 1;
                    continue;
                }
                let e = processor_exception(e, processor, doc);
                if compound.on_failure.is_empty() {
                    return Err(e);
                }
                return execute_on_failure(compound, doc, e, pipeline, cx);
            }
        }
        i += 1;
    }
    Ok(true)
}

/// CompoundProcessor.executeOnFailure
fn execute_on_failure(compound: &Compound, doc: &mut IngestDoc, cause: EsException, pipeline: Option<&Pipeline>, cx: &ExecContext) -> Result<bool, EsException> {
    put_failure_metadata(doc, &cause);
    for processor in &compound.on_failure {
        let result = match evaluate(processor, doc) {
            Ok(false) => continue,
            Ok(true) => execute_processor(processor, doc, pipeline, cx),
            Err(e) => Err(e),
        };
        match result {
            Ok(true) => {}
            Ok(false) => return Ok(false),
            Err(e) => {
                remove_failure_metadata(doc);
                return Err(processor_exception(e, processor, doc));
            }
        }
    }
    remove_failure_metadata(doc);
    Ok(true)
}

/// CompoundProcessor.putFailureMetadata: the root cause's message, the
/// failed processor's type and tag (null when absent) and the pipeline it
/// ran in.
pub(crate) fn put_failure_metadata(doc: &mut IngestDoc, cause: &EsException) {
    let header = |key| wrapper_header(cause, key).and_then(|v| v.first()).cloned();
    let root = cause.root_cause();
    let message = if root.null_reason { node(JVal::Null) } else { string_node(&root.reason) };
    let or_null = |v: Option<String>| v.map_or_else(|| node(JVal::Null), |s| string_node(&s));
    put_ingest(doc, ON_FAILURE_MESSAGE_FIELD, message);
    put_ingest(doc, ON_FAILURE_PROCESSOR_TYPE_FIELD, or_null(header(PROCESSOR_TYPE_HEADER)));
    put_ingest(doc, ON_FAILURE_PROCESSOR_TAG_FIELD, or_null(header(PROCESSOR_TAG_HEADER)));
    if let Some(p) = header(PIPELINE_ORIGIN_HEADER) {
        put_ingest(doc, ON_FAILURE_PIPELINE_FIELD, string_node(&p));
    }
}

pub(crate) fn remove_failure_metadata(doc: &mut IngestDoc) {
    for key in [ON_FAILURE_MESSAGE_FIELD, ON_FAILURE_PROCESSOR_TYPE_FIELD, ON_FAILURE_PROCESSOR_TAG_FIELD, ON_FAILURE_PIPELINE_FIELD] {
        remove_ingest(doc, key);
    }
}

/// ConditionalProcessor.evaluate: true for a processor without a condition
fn evaluate(processor: &Processor, doc: &IngestDoc) -> Result<bool, EsException> {
    match &processor.condition {
        None => Ok(true),
        Some(condition) => condition.applier.condition(doc),
    }
}

/// A processor that runs on its own (no pipeline, no wrapped processors):
/// Ok(false) when it dropped the document
pub(crate) fn execute_leaf(processor: &Processor, doc: &mut IngestDoc) -> Result<bool, EsException> {
    match &processor.kind {
        Kind::Set(p) => p.execute(doc).map(|()| true),
        Kind::Fail(p) => Err(p.execute(doc)),
        Kind::Reroute(p) => p.execute(doc).map(|()| true),
        Kind::Common(p) => p.execute(doc),
        Kind::Parse(p) => p.execute(doc).map(|()| true),
        Kind::Date(p) => p.execute(doc).map(|()| true),
        Kind::Network(p) => p.execute(doc).map(|()| true),
        Kind::UserAgent(p) => p.execute(doc).map(|()| true),
        Kind::Fingerprint(p) => p.execute(doc).map(|()| true),
        Kind::NetworkDirection(p) => p.execute(doc).map(|()| true),
        Kind::RegisteredDomain(p) => p.execute(doc).map(|()| true),
        Kind::Grok(p) => p.execute(doc).map(|()| true),
        Kind::NormalizeForStream(p) => p.execute(doc).map(|()| true),
        Kind::OnFailure(_) | Kind::Pipeline(..) | Kind::ForEach(_) => unreachable!("a leaf processor"),
    }
}

/// A processor run outside a pipeline's own list (a foreach's, or one a
/// simulation tracks): its metrics kept by no pipeline
pub(crate) fn execute_detached(processor: &Processor, doc: &mut IngestDoc, cx: &ExecContext) -> Result<bool, EsException> {
    execute_processor(processor, doc, None, cx)
}

fn execute_processor(processor: &Processor, doc: &mut IngestDoc, pipeline: Option<&Pipeline>, cx: &ExecContext) -> Result<bool, EsException> {
    match &processor.kind {
        Kind::Set(_)
        | Kind::Fail(_)
        | Kind::Reroute(_)
        | Kind::Common(_)
        | Kind::Parse(_)
        | Kind::Date(_)
        | Kind::Network(_)
        | Kind::UserAgent(_)
        | Kind::Fingerprint(_)
        | Kind::NetworkDirection(_)
        | Kind::RegisteredDomain(_)
        | Kind::Grok(_)
        | Kind::NormalizeForStream(_) => {
            execute_leaf(processor, doc)
        }
        Kind::OnFailure(inner) => execute_compound(inner, doc, pipeline, cx),
        // a foreach's processor, its condition (a ConditionalProcessor
        // around it) checked on each element
        Kind::ForEach(f) => f.execute(doc, &mut |inner, doc| {
            if !evaluate(inner, doc)? {
                return Ok(true);
            }
            execute_processor(inner, doc, None, cx)
        }),
        // PipelineProcessor.execute
        Kind::Pipeline(name, ignore_missing) => {
            let name = doc.render(name)?;
            match (cx.lookup)(&name)? {
                Some(called) => execute_pipeline(doc, &called, cx),
                None if *ignore_missing => Ok(true),
                None => Err(EsException {
                    status: 500,
                    ..EsException::java("illegal_state_exception", format!("Pipeline processor configured for non-existent pipeline [{name}]"))
                }),
            }
        }
    }
}
