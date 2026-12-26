// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/ingest/RestSimulatePipelineAction.java
//   action/ingest/SimulatePipelineRequest.java (parse, parseWithPipelineId,
//     parseDocs), SimulatePipelineTransportAction.java,
//     SimulateExecutionService.java, SimulatePipelineResponse.java,
//     SimulateDocumentBaseResult.java, SimulateDocumentVerboseResult.java,
//     SimulateProcessorResult.java, WriteableIngestDocument.java
//   ingest/TrackingResultProcessor.java, IngestDocument.java (the copy
//     constructor), IngestDocMetadata.java (metadataMap, clone),
//   common/util/CollectionUtils.java (deepCopy)
//
// The simulate pipeline API: a pipeline, inline or stored, run over the
// documents of the request, each answered with the document it left (or
// its failure, or null when dropped); verbose, with the result of every
// processor in the order they ran. A result holds a copy of the document
// as it was then: the copy's maps are new HashMaps pre-sized for their
// entries, so their keys print in the order those maps iterate.
//
// JVM artifact: TrackingResultProcessor decorates a copy of the pipeline's
// processor tree before running it; here the tree is walked as it is,
// with the tracking done where each processor runs. The results are
// those Java's decorated tree records.

use std::cell::RefCell;
use std::rc::Rc;

use core_codec_lucene::java_hash::{hash_map_copy_order, hash_map_order};
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;
use es_index::version_type::VersionType;

use crate::ingest::{class_of, configuration_exception, create_pipeline, java_to_string, write_as_map, ConfigMap};
use crate::ingest_doc::{node, IngestDoc};
use crate::ingest_pipeline::{
    execute_detached, execute_pipeline, put_failure_metadata, remove_failure_metadata, run_pipeline, typed_processor_exception,
    wrapper_header, Compound, Condition, ExecContext, Kind, MetricEvent, Pipeline, Processor, PROCESSOR_TYPE_HEADER,
};
use crate::action::Node;
use crate::http::Response;
use crate::rest::{failure_xcontent, java_parse_long, RestRequest};

/// SimulatePipelineRequest.SIMULATED_PIPELINE_ID
const SIMULATED_PIPELINE_ID: &str = "_simulate_pipeline";

/// RestSimulatePipelineAction: GET or POST /_ingest/pipeline[/{id}]/_simulate
pub fn simulate_pipeline(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    if !req.has_content() && !req.has_param("source") {
        return Err(EsException::new("parse_exception", "request body or source parameter is required", 400));
    }
    let source = crate::search_params::content_or_source_param(req)?;
    let id = req.param("id");
    let verbose = req.param_as_bool("verbose", false)?;
    req.finish_prepare()?;
    let compat_v8 = req.media.rest_api_version == Some(8);

    let fields = crate::legacy_templates::convert_to_map(&source)?;
    let mut config = ConfigMap::new(&fields);
    let stored = node.indices_service()?.ingest_pipelines().unwrap_or_default();
    // the pipelines read so far (IngestService holds them read)
    let parsed: RefCell<Vec<(String, Rc<Pipeline>)>> = Default::default();
    let lookup = |id: &str| -> Result<Option<Rc<Pipeline>>, EsException> {
        if let Some((_, p)) = parsed.borrow().iter().find(|(s, _)| s == id) {
            return Ok(Some(p.clone()));
        }
        let Some(config) = stored.iter().find(|p| p.id == id) else {
            return Ok(None);
        };
        let pipeline = Rc::new(crate::ingest::parse_stored(id, &config.config)?);
        crate::ingest::reconcile_processor_metrics(&pipeline);
        parsed.borrow_mut().push((id.to_string(), pipeline.clone()));
        Ok(Some(pipeline))
    };
    let pipeline = match &id {
        // parseWithPipelineId: the stored pipeline, then the docs
        Some(id) => lookup(id)?.ok_or_else(|| EsException::illegal_argument(format!("pipeline [{id}] does not exist")))?,
        // parse: Pipeline.create over the request's pipeline, which no
        // statistics count
        None => {
            let pipeline_config = match config.remove("pipeline") {
                None => return Err(configuration_exception(None, None, Some("pipeline"), "required property is missing")),
                Some(JNode { val: JVal::Obj(c), .. }) => c,
                Some(other) => {
                    return Err(configuration_exception(
                        None,
                        None,
                        Some("pipeline"),
                        &format!("property isn't a map, but of type [{}]", class_of(other)),
                    ))
                }
            };
            let mut pipeline = create_pipeline(SIMULATED_PIPELINE_ID, pipeline_config)?;
            pipeline.record_metrics = false;
            Rc::new(pipeline)
        }
    };
    let docs = parse_docs(&mut config, compat_v8)?;

    let metric = crate::ingest::record_metric;
    let cx = ExecContext { lookup: &lookup, metric: &metric };
    let mut results = Vec::with_capacity(docs.len());
    for mut doc in docs {
        results.push(if verbose { execute_verbose(&mut doc, &pipeline, &cx) } else { execute_document(&mut doc, &pipeline, &cx) });
    }
    Ok(Response::json(200, format!(r#"{{"docs":[{}]}}"#, results.join(","))))
}

/// SimulatePipelineRequest.parseDocs
fn parse_docs(config: &mut ConfigMap, compat_v8: bool) -> Result<Vec<IngestDoc>, EsException> {
    let docs = match config.remove("docs") {
        None => return Err(configuration_exception(None, None, Some("docs"), "required property is missing")),
        Some(JNode { val: JVal::Arr(items), .. }) => items,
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
    let mut out = Vec::with_capacity(docs.len());
    for object in docs {
        let JVal::Obj(fields) = &object.val else {
            return Err(EsException::illegal_argument("malformed [docs] section, should include an inner object"));
        };
        let mut data = ConfigMap::new(fields);
        let source = match data.remove("_source") {
            None => return Err(configuration_exception(None, None, Some("_source"), "required property is missing")),
            Some(s @ JNode { val: JVal::Obj(_), .. }) => s.clone(),
            Some(other) => {
                return Err(configuration_exception(
                    None,
                    None,
                    Some("_source"),
                    &format!("property isn't a map, but of type [{}]", class_of(other)),
                ))
            }
        };
        let index = read_string_or_int(&mut data, "_index")?.unwrap_or_else(|| "_index".to_string());
        let id = read_string_or_int(&mut data, "_id")?.unwrap_or_else(|| "_id".to_string());
        let routing = read_string_or_int(&mut data, "_routing")?;
        if data.contains_key("_type") && compat_v8 {
            es_data::header_warning::add_warning("[types removal] specifying _type in pipeline simulation requests is deprecated");
        }
        let mut version = es_index::version_type::MATCH_ANY;
        if data.contains_key("_version") {
            let Some(text) = read_string_or_long(&mut data, "_version")? else {
                return Err(EsException::illegal_argument("[_version] cannot be null"));
            };
            version = parse_long(&text)?;
        }
        let mut version_type = None;
        if data.contains_key("_version_type") {
            let text = crate::ingest::read_string(None, None, &mut data, "_version_type")?;
            version_type = Some(VersionType::from_string(&text)?);
        }
        let mut doc = IngestDoc::new(&index, Some(&id), version, routing.as_deref(), version_type.unwrap_or(VersionType::Internal), source);
        if version_type.is_none() {
            doc.remove_meta("_version_type");
        }
        for key in ["_if_seq_no", "_if_primary_term"] {
            if data.contains_key(key) {
                let Some(text) = read_string_or_long(&mut data, key)? else {
                    return Err(EsException::illegal_argument(format!("[{key}] cannot be null")));
                };
                let n = parse_long(&text)?;
                doc.set_field_value(key, node(JVal::Num { raw: n.to_string(), is_int: true }))?;
            }
        }
        if data.contains_key("_dynamic_templates") {
            let templates = match data.remove("_dynamic_templates") {
                None => return Err(configuration_exception(None, None, Some("_dynamic_templates"), "required property is missing")),
                Some(t @ JNode { val: JVal::Obj(_), .. }) => t.clone(),
                Some(other) => {
                    return Err(configuration_exception(
                        None,
                        None,
                        Some("_dynamic_templates"),
                        &format!("property isn't a map, but of type [{}]", class_of(other)),
                    ))
                }
            };
            doc.set_field_value("_dynamic_templates", templates)?;
        }
        out.push(doc);
    }
    Ok(out)
}

/// ConfigurationUtils.readOptionalStringOrIntProperty
fn read_string_or_int(config: &mut ConfigMap, property: &str) -> Result<Option<String>, EsException> {
    match config.remove(property) {
        None => Ok(None),
        Some(JNode { val: JVal::Str(s), .. }) => Ok(Some(s.clone())),
        Some(JNode { val: JVal::Num { raw, is_int: true }, .. }) if raw.parse::<i32>().is_ok() => Ok(Some(raw.clone())),
        Some(other) => Err(configuration_exception(
            None,
            None,
            Some(property),
            &format!("property isn't a string or int, but of type [{}]", class_of(other)),
        )),
    }
}

/// ConfigurationUtils.readOptionalStringOrLongProperty
fn read_string_or_long(config: &mut ConfigMap, property: &str) -> Result<Option<String>, EsException> {
    match config.remove(property) {
        None => Ok(None),
        Some(JNode { val: JVal::Str(s), .. }) => Ok(Some(s.clone())),
        Some(JNode { val: JVal::Num { raw, is_int: true }, .. }) if raw.parse::<i64>().is_ok() => Ok(Some(raw.clone())),
        Some(other) => Err(configuration_exception(
            None,
            None,
            Some(property),
            &format!("property isn't a string or long, but of type [{}]", class_of(other)),
        )),
    }
}

/// Long.parseLong, failing with its NumberFormatException
fn parse_long(text: &str) -> Result<i64, EsException> {
    java_parse_long(text)
        .ok_or_else(|| EsException::new("number_format_exception", format!("For input string: \"{text}\""), 400))
}

// ------------------------------------------------------------ the results

/// SimulateDocumentBaseResult: the document the pipeline left, null when
/// it dropped it, or its failure.
fn execute_document(doc: &mut IngestDoc, pipeline: &Pipeline, cx: &ExecContext) -> String {
    match execute_pipeline(doc, pipeline, cx) {
        Ok(true) => match snapshot(doc) {
            Ok(json) => format!("{{{json}}}"),
            Err(e) => format!("{{{}}}", failure_xcontent(&e)),
        },
        Ok(false) => "null".to_string(),
        Err(e) => format!("{{{}}}", failure_xcontent(&e)),
    }
}

/// WriteableIngestDocument.toXContent over a copy of the document (new
/// IngestDocument(other)): `"doc":{...}`, its metadata that is not null as
/// strings, then `_source` and `_ingest`.
fn snapshot(doc: &IngestDoc) -> Result<String, EsException> {
    // ensureNoSelfReferences of the copy
    if let Some(cause) = &doc.self_reference {
        return Err(cause.clone());
    }
    // the metadata HashMap (pre-sized for all nine names, so 16 buckets),
    // then its clone, pre-sized for the keys it holds
    let meta = doc.meta_entries();
    let keys: Vec<&str> = meta.iter().map(|(k, _)| k.as_str()).collect();
    let original: Vec<&str> = hash_map_order(&keys).into_iter().map(|i| keys[i]).collect();
    let mut out = String::from(r#""doc":{"#);
    let mut first = true;
    for i in hash_map_copy_order(&original) {
        let key = original[i];
        let value = &meta.iter().find(|(k, _)| k == key).expect("a metadata key").1;
        if matches!(value.val, JVal::Null) {
            continue;
        }
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str(&format!("{}:{}", crate::json::string(key), crate::json::string(&java_to_string(value))));
    }
    if !first {
        out.push(',');
    }
    out.push_str(r#""_source":"#);
    write_copied(&doc.source, &mut out)?;
    out.push_str(r#","_ingest":"#);
    write_copied(&doc.ingest, &mut out)?;
    out.push('}');
    Ok(out)
}

/// A value as CollectionUtils.deepCopy copies it and XContent writes the
/// copy: each map a HashMap pre-sized for its entries, filled in the order
/// the original HashMap iterates.
fn write_copied(n: &JNode, out: &mut String) -> Result<(), EsException> {
    match &n.val {
        JVal::Obj(fields) => {
            let keys: Vec<&str> = fields.iter().map(|(k, _)| k.as_str()).collect();
            let original: Vec<usize> = hash_map_order(&keys);
            let original_keys: Vec<&str> = original.iter().map(|&i| keys[i]).collect();
            out.push('{');
            for (j, i) in hash_map_copy_order(&original_keys).into_iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                let (k, v) = &fields[original[i]];
                out.push_str(&crate::json::string(k));
                out.push(':');
                write_copied(v, out)?;
            }
            out.push('}');
        }
        JVal::Arr(items) => {
            out.push('[');
            for (j, item) in items.iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                write_copied(item, out)?;
            }
            out.push(']');
        }
        _ => write_as_map(n, out)?,
    }
    Ok(())
}

/// SimulateProcessorResult
struct ProcessorResult {
    processor_type: &'static str,
    tag: Option<String>,
    description: Option<String>,
    /// the copy of the document, as `"doc":{...}`
    doc: Option<String>,
    failure: Option<EsException>,
    /// the condition and what it gave
    conditional: Option<(String, bool)>,
}

impl ProcessorResult {
    fn new(processor: &Processor, doc: Option<&IngestDoc>, failure: Option<EsException>, conditional: Option<(String, bool)>) -> ProcessorResult {
        let (doc, failure) = match doc.map(snapshot) {
            None => (None, failure),
            Some(Ok(json)) => (Some(json), failure),
            // a failing copy: its failure, the processor's suppressed by it
            Some(Err(mut e)) => {
                if let Some(f) = failure {
                    e.suppressed.push(f);
                }
                (None, Some(e))
            }
        };
        ProcessorResult {
            processor_type: processor.kind_type(),
            tag: processor.tag.clone(),
            description: processor.description.clone(),
            doc,
            failure,
            conditional,
        }
    }

    /// getStatus
    fn status(&self) -> &'static str {
        if self.conditional.as_ref().is_some_and(|(_, r)| !r) {
            return "skipped";
        }
        match (&self.failure, &self.doc) {
            (Some(_), None) => "error",
            (Some(_), Some(_)) => "error_ignored",
            (None, None) if self.processor_type != "pipeline" => "dropped",
            _ => "success",
        }
    }

    fn to_xcontent(&self) -> String {
        let mut out = format!(r#"{{"processor_type":{},"status":"{}""#, crate::json::string(self.processor_type), self.status());
        if let Some(d) = &self.description {
            out.push_str(&format!(r#","description":{}"#, crate::json::string(d)));
        }
        if let Some(t) = &self.tag {
            out.push_str(&format!(r#","tag":{}"#, crate::json::string(t)));
        }
        if let Some((condition, result)) = &self.conditional {
            out.push_str(&format!(r#","if":{{"condition":{},"result":{result}}}"#, crate::json::string(condition)));
        }
        match (&self.failure, &self.doc) {
            (Some(f), Some(_)) => out.push_str(&format!(r#","ignored_error":{{{}}}"#, failure_xcontent(f))),
            (Some(f), None) => out.push_str(&format!(",{}", failure_xcontent(f))),
            _ => {}
        }
        if let Some(doc) = &self.doc {
            out.push(',');
            out.push_str(doc);
        }
        out.push('}');
        out
    }
}

/// SimulateDocumentVerboseResult: the processors' results, whatever the
/// pipeline's outcome.
fn execute_verbose(doc: &mut IngestDoc, pipeline: &Pipeline, cx: &ExecContext) -> String {
    let tracker = Tracker { results: RefCell::new(Vec::new()), cx };
    let _ = tracker.pipeline(doc, pipeline, true);
    let results: Vec<String> = tracker.results.into_inner().iter().map(ProcessorResult::to_xcontent).collect();
    format!(r#"{{"processor_results":[{}]}}"#, results.join(","))
}

/// The TrackingResultProcessors of a decorated pipeline.
struct Tracker<'a> {
    results: RefCell<Vec<ProcessorResult>>,
    /// the node's lookup and metrics (the decorated pipelines count in no
    /// statistics; a cycle check's run of a stored pipeline does)
    cx: &'a ExecContext<'a>,
}

fn no_metric(_: &str, _: Option<usize>, _: MetricEvent) {}

impl Tracker<'_> {
    fn push(&self, result: ProcessorResult) {
        self.results.borrow_mut().push(result);
    }

    /// IngestDocument.executePipeline of a decorated pipeline
    fn pipeline(&self, doc: &mut IngestDoc, pipeline: &Pipeline, check_cycles: bool) -> Result<bool, EsException> {
        let quiet = ExecContext { lookup: self.cx.lookup, metric: &no_metric };
        run_pipeline(doc, pipeline, &quiet, &mut |doc| self.compound(&pipeline.root, None, doc, check_cycles))
    }

    /// The decorated CompoundProcessor: its processors under the parent's
    /// condition (or their own), its on_failure processors under their own
    fn compound(&self, compound: &Compound, parent: Option<&Condition>, doc: &mut IngestDoc, check_cycles: bool) -> Result<bool, EsException> {
        let mut i = 0;
        while i < compound.processors.len() && !doc.is_reroute() && !doc.is_terminate() {
            let processor = &compound.processors[i];
            let condition = processor.condition.as_deref().or(parent);
            match self.processor(processor, condition, compound.ignore_failure, doc, check_cycles) {
                Ok(true) => {}
                Ok(false) => return Ok(false),
                Err(e) => {
                    if compound.ignore_failure {
                        i += 1;
                        continue;
                    }
                    // the tracking processor's type and tag are the
                    // processor's own (a condition is unwrapped)
                    let e = typed_processor_exception(e, processor.kind_type(), processor.tag.as_deref(), doc);
                    if compound.on_failure.is_empty() {
                        return Err(e);
                    }
                    return self.on_failure(compound, doc, e, check_cycles);
                }
            }
            i += 1;
        }
        Ok(true)
    }

    fn on_failure(&self, compound: &Compound, doc: &mut IngestDoc, cause: EsException, check_cycles: bool) -> Result<bool, EsException> {
        put_failure_metadata(doc, &cause);
        for processor in &compound.on_failure {
            match self.processor(processor, processor.condition.as_deref(), compound.ignore_failure, doc, check_cycles) {
                Ok(true) => {}
                Ok(false) => return Ok(false),
                Err(e) => {
                    remove_failure_metadata(doc);
                    return Err(typed_processor_exception(e, processor.kind_type(), processor.tag.as_deref(), doc));
                }
            }
        }
        remove_failure_metadata(doc);
        Ok(true)
    }

    /// A processor of a decorated compound: a wrapped one decorated in
    /// turn, any other tracked
    fn processor(&self, processor: &Processor, condition: Option<&Condition>, ignore_failure: bool, doc: &mut IngestDoc, check_cycles: bool) -> Result<bool, EsException> {
        match &processor.kind {
            Kind::OnFailure(inner) => self.compound(inner, condition, doc, check_cycles),
            _ => self.track(processor, condition, ignore_failure, doc, check_cycles),
        }
    }

    /// TrackingResultProcessor.execute
    fn track(&self, processor: &Processor, condition: Option<&Condition>, ignore_failure: bool, doc: &mut IngestDoc, check_cycles: bool) -> Result<bool, EsException> {
        let conditional = match condition {
            None => None,
            Some(c) => {
                if !c.applier.condition(doc)? {
                    self.push(ProcessorResult::new(processor, None, None, Some((c.source.clone(), false))));
                    return Ok(true);
                }
                Some((c.source.clone(), true))
            }
        };
        if let Kind::Pipeline(name, ignore_missing) = &processor.kind {
            let name = doc.render(name)?;
            let Some(called) = (self.cx.lookup)(&name)? else {
                let e = EsException::illegal_argument(format!("Pipeline processor configured for non-existent pipeline [{name}]"));
                self.push(ProcessorResult::new(processor, ignore_missing.then_some(&*doc), Some(e.clone()), conditional));
                return if *ignore_missing { Ok(true) } else { Err(e) };
            };
            if check_cycles {
                // a run on a copy, for the cycles between pipelines
                let mut copy = doc.clone();
                if let Err(e) = execute_pipeline(&mut copy, &called, self.cx) {
                    if e.error_type == "graph_structure_exception" && wrapper_header(&e, PROCESSOR_TYPE_HEADER).is_some() {
                        self.push(ProcessorResult::new(processor, ignore_failure.then_some(&*doc), Some(e.clone()), conditional));
                        return Err(e);
                    }
                }
            }
            // decorateAndExecutePipeline: the pipeline processor's result,
            // then the called pipeline's processors
            self.push(ProcessorResult::new(processor, None, None, conditional));
            return self.pipeline(doc, &called, false);
        }
        // a foreach is tracked as one processor, the one it wraps not
        match execute_detached(processor, doc, self.cx) {
            Err(e) => {
                self.push(ProcessorResult::new(processor, ignore_failure.then_some(&*doc), Some(e.clone()), conditional));
                Err(e)
            }
            Ok(true) => {
                self.push(ProcessorResult::new(processor, Some(doc), None, conditional));
                Ok(true)
            }
            Ok(false) => {
                self.push(ProcessorResult::new(processor, None, None, conditional));
                Ok(false)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(source: &str) -> IngestDoc {
        let source = es_data::json::parse(source.as_bytes()).unwrap();
        let mut d = IngestDoc::new("index", Some("id"), -3, None, VersionType::Internal, source);
        d.remove_meta("_version_type");
        d
    }

    #[test]
    fn snapshot_prints_metadata_as_strings() {
        let d = doc(r#"{"foo":"bar"}"#);
        let s = snapshot(&d).unwrap();
        assert!(s.starts_with(r#""doc":{"#), "{s}");
        assert!(s.contains(r#""_version":"-3""#), "{s}");
        assert!(s.contains(r#""_source":{"foo":"bar"}"#), "{s}");
        assert!(!s.contains("_version_type"), "{s}");
        assert!(!s.contains("_routing"), "{s}");
    }

    #[test]
    fn statuses() {
        let p = Processor { tag: None, description: None, kind: Kind::Common(crate::ingest_mutate::Common::Drop), metric_slot: None, condition: None };
        let d = doc("{}");
        let r = |doc: Option<&IngestDoc>, f: Option<EsException>, c: Option<(String, bool)>| ProcessorResult::new(&p, doc, f, c).status();
        assert_eq!(r(Some(&d), None, None), "success");
        assert_eq!(r(None, None, None), "dropped");
        assert_eq!(r(None, Some(EsException::illegal_argument("x")), None), "error");
        assert_eq!(r(Some(&d), Some(EsException::illegal_argument("x")), None), "error_ignored");
        assert_eq!(r(None, None, Some(("c".into(), false))), "skipped");
    }
}
