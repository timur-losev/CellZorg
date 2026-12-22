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
//     validateNoSystemPropertiesInPipelineConfig)
//   ingest/Pipeline.java (create)
//   ingest/ConfigurationUtils.java (readOptionalStringProperty, readIntProperty,
//     readOptionalMap, readOptionalBooleanProperty, readList, readOptionalList,
//     readProcessorConfigs, readProcessor, extractConditional, normalizeScript,
//     newConfigurationException, addMetadataToException)
//   common/xcontent/XContentHelper.java (convertToMap)
// and libs/x-content/src/main/java/org/elasticsearch/xcontent/XContentBuilder.java
// (timestampFieldsFromUnixEpochMillis).
//
// The ingest pipeline APIs: put, get and delete. A pipeline is validated as
// Pipeline.create builds it, against the processors this node has: none
// (its nodes info lists no ingest processor). A processor of a type an
// Elasticsearch node provides is refused as not supported yet; any other
// type fails as Elasticsearch fails an unknown one. So a pipeline holds no
// processor here, and the pipelines stored are empty ones.

use serde_json::{Map, Value};

use core_codec_lucene::java_hash::hash_map_order;
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;
use es_index::ingest::{self, java_class, PipelineConfiguration, PipelineLimits, CREATED_DATE_MILLIS, MODIFIED_DATE_MILLIS};

use crate::action::Node;
use crate::admin::to_value;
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
    Ok(acknowledged())
}

fn acknowledged() -> Response {
    Response::json(200, r#"{"acknowledged":true}"#.to_string())
}

fn now_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or_default()
}

// ------------------------------------------------------------ validation

/// ConfigurationUtils.newConfigurationException(type, tag, property, reason):
/// an ElasticsearchParseException with the processor's type and tag and
/// the property as metadata.
fn configuration_exception(processor_type: Option<&str>, tag: Option<&str>, property: Option<&str>, reason: &str) -> EsException {
    let msg = match property {
        None => reason.to_string(),
        Some(p) => format!("[{p}] {reason}"),
    };
    let mut e = EsException::new("parse_exception", msg, 400);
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
struct ConfigMap<'a> {
    entries: Vec<(&'a str, &'a JNode)>,
}

impl<'a> ConfigMap<'a> {
    fn new(fields: &'a [(String, JNode)]) -> ConfigMap<'a> {
        ConfigMap { entries: fields.iter().map(|(k, v)| (k.as_str(), v)).collect() }
    }

    fn contains_key(&self, key: &str) -> bool {
        self.entries.iter().any(|(k, _)| *k == key)
    }

    /// Map.remove: the value, None for an absent key or a null value
    fn remove(&mut self, key: &str) -> Option<&'a JNode> {
        let i = self.entries.iter().position(|(k, _)| *k == key)?;
        let (_, v) = self.entries.remove(i);
        (!matches!(v.val, JVal::Null)).then_some(v)
    }

    /// The keys left, in HashMap iteration order.
    fn remaining_keys(&self) -> Vec<&'a str> {
        let keys: Vec<&str> = self.entries.iter().map(|(k, _)| *k).collect();
        hash_map_order(&keys).into_iter().map(|i| keys[i]).collect()
    }
}

/// The class of a value XContentParser.map() reads.
fn class_of(n: &JNode) -> &'static str {
    match &n.val {
        JVal::Obj(_) => "java.util.HashMap",
        _ => java_class(&to_value(n)),
    }
}

/// ConfigurationUtils.readOptionalStringProperty
fn read_optional_string(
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

/// Object.toString of a value XContentParser.map() reads (maps print in
/// HashMap order).
fn java_to_string(n: &JNode) -> String {
    match &n.val {
        JVal::Null => "null".into(),
        JVal::Bool(b) => b.to_string(),
        JVal::Str(s) => s.clone(),
        JVal::Num { .. } => match to_value(n) {
            Value::Number(num) if num.is_f64() => es_data::java_fmt::java_double(num.as_f64().unwrap_or_default()),
            other => other.to_string(),
        },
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
fn validate_pipeline(id: &str, fields: &[(String, JNode)]) -> Result<(), EsException> {
    let mut config = ConfigMap::new(fields);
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
    // the name check (validateIndexOrAliasName) only logs a deprecation
    // warning, which this node does not send (DIVERGENCES D-0006)

    // Pipeline.create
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
    if let Some(pattern) = read_optional_string(None, None, &mut config, "field_access_pattern")? {
        // IngestPipelineFieldAccessPattern.isValidAccessPattern
        if pattern != "classic" && pattern != "flexible" {
            return Err(EsException::new(
                "parse_exception",
                format!("pipeline [{id}] doesn't support value of [{pattern}] for parameter [field_access_pattern]"),
                400,
            ));
        }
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
    let processor_count = read_processor_configs(processors)?;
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
    let on_failure_count = match on_failure {
        Some(items) => Some(read_processor_configs(items)?),
        None => None,
    };
    let _ = processor_count;
    let left = config.remaining_keys();
    if !left.is_empty() {
        return Err(EsException::new(
            "parse_exception",
            format!("pipeline [{id}] doesn't support one or more provided configuration parameters [{}]", left.join(", ")),
            400,
        ));
    }
    if on_failure_count == Some(0) {
        return Err(EsException::new("parse_exception", format!("pipeline [{id}] cannot have an empty on_failure option defined"), 400));
    }
    Ok(())
}

/// ConfigurationUtils.readProcessorConfigs: each entry of each map read
/// as a processor, the failures gathered (the first one carries the
/// others as suppressed). Returns how many processors were read: none
/// can be here, so the count is that of the empty maps' entries (zero).
fn read_processor_configs(configs: &[JNode]) -> Result<usize, EsException> {
    let mut failures = Vec::new();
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
        for (processor_type, value) in entries {
            if matches!(value.val, JVal::Null) {
                failures.push(configuration_exception(Some(processor_type), None, None, "processor config cannot be [null]"));
                continue;
            }
            failures.push(read_processor(processor_type, value));
        }
    }
    match EsException::first_suppressing_others(failures) {
        Some(e) => Err(e),
        None => Ok(0),
    }
}

/// ConfigurationUtils.readProcessor: the failure reading the processor
/// (there is no processor factory here, so reading one always fails).
fn read_processor(processor_type: &str, value: &JNode) -> EsException {
    match &value.val {
        JVal::Obj(fields) => read_processor_map(processor_type, fields),
        JVal::Str(_) if processor_type == "script" => read_processor_map(processor_type, &[]),
        _ => configuration_exception(
            Some(processor_type),
            None,
            None,
            &format!("property isn't a map, but of type [{}]", class_of(value)),
        ),
    }
}

fn read_processor_map(processor_type: &str, fields: &[(String, JNode)]) -> EsException {
    let mut config = ConfigMap::new(fields);
    let tag = match read_optional_string(None, None, &mut config, "tag") {
        Ok(t) => t,
        Err(e) => return e,
    };
    if let Err(e) = read_optional_string(None, tag.as_deref(), &mut config, "description") {
        return e;
    }
    // extractConditional: normalizeScript, then Script.parse
    if let Some(script) = config.remove("if") {
        let normalized = match &script.val {
            JVal::Obj(_) => to_value(script),
            JVal::Str(s) => serde_json::json!({ "source": s }),
            _ => {
                return configuration_exception(
                    Some("conditional"),
                    None,
                    Some("script"),
                    &format!("property isn't a map or string, but of type [{}]", class_of(script)),
                )
            }
        };
        if let Err(e) = crate::script::parse_script_json(&normalized) {
            return e;
        }
    }
    if ES_PROCESSOR_TYPES.contains(&processor_type) {
        return EsException::not_supported(format!("ingest processors are not supported yet: [{processor_type}]"));
    }
    configuration_exception(Some(processor_type), tag.as_deref(), None, &format!("No processor type exists with name [{processor_type}]"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validate(body: &str) -> Result<(), EsException> {
        let fields = crate::legacy_templates::convert_to_map(body.as_bytes()).unwrap();
        validate_pipeline("p", &fields)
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
        let e = validate(r#"{"processors":[{"set":{}}]}"#).unwrap_err();
        assert_eq!(e.error_type, "feature_not_supported");
        let e = validate(r#"{"processors":["x"]}"#).unwrap_err();
        assert_eq!((e.error_type.as_str(), e.status), ("class_cast_exception", 500));
    }
}
