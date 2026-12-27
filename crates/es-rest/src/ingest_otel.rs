// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/ingest-otel/src/main/java/org/elasticsearch/ingest/otel/NormalizeForStreamProcessor.java
//   modules/ingest-otel/src/main/java/org/elasticsearch/ingest/otel/EcsOTelResourceAttributes.java
//   server/src/main/java/org/elasticsearch/common/util/Maps.java (flatten)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The normalize_for_stream processor: a document that is not
// OpenTelemetry-shaped has its ECS fields moved into OpenTelemetry
// namespaces - a few renamed (message to body.text, log.level to
// severity_text, span.id to span_id, trace.id to trace_id), the others
// flattened under `attributes`, and those that are OpenTelemetry resource
// attributes under `resource.attributes`. A JSON message is parsed: with
// an @timestamp it is merged into the document (ECS JSON), else kept under
// body.structured.
//
// The maps the processor makes are java.util.HashMaps: their entries come
// out in HashMap order (hash_map_order), and the flattening, which lets a
// later key overwrite an earlier one, walks them in that order.
//
// JVM artifacts: RENAME_KEYS and KEEP_KEYS are immutable collections whose
// iteration order the JVM randomizes per run; the renames touch distinct
// fields, so they run here in the order the map declares them, and the
// keep keys only pick entries out.

use core_codec_lucene::java_hash::hash_map_order;
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;

use crate::ingest::ConfigMap;
use crate::ingest_doc::{class_name, node, IngestDoc};
use crate::ingest_pipeline::Kind;

const TYPE: &str = "normalize_for_stream";

/// RENAME_KEYS: ECS names and their OpenTelemetry counterparts
const RENAME_KEYS: [(&str, &str); 4] =
    [("span.id", "span_id"), ("message", "body.text"), ("log.level", "severity_text"), ("trace.id", "trace_id")];

/// KEEP_KEYS: @timestamp, attributes and resource, and every prefix of a
/// renamed field
const KEEP_KEYS: [&str; 8] = ["@timestamp", "attributes", "resource", "span_id", "body", "body.text", "severity_text", "trace_id"];

const ATTRIBUTES_KEY: &str = "attributes";
const RESOURCE_KEY: &str = "resource";
const SCOPE_KEY: &str = "scope";
const BODY_KEY: &str = "body";
const TEXT_KEY: &str = "text";
const STRUCTURED_KEY: &str = "structured";

/// EcsOTelResourceAttributes.LATEST
const RESOURCE_ATTRIBUTES: [&str; 38] = [
    "agent.type",
    "agent.build.original",
    "agent.name",
    "agent.id",
    "agent.ephemeral_id",
    "agent.version",
    "container.image.tag",
    "device.model.identifier",
    "container.image.hash.all",
    "service.node.name",
    "process.pid",
    "device.id",
    "host.mac",
    "host.type",
    "container.id",
    "cloud.availability_zone",
    "host.ip",
    "container.name",
    "container.image.name",
    "device.model.name",
    "host.name",
    "host.id",
    "process.executable",
    "user_agent.original",
    "service.environment",
    "cloud.region",
    "service.name",
    "faas.name",
    "device.manufacturer",
    "process.args",
    "host.architecture",
    "cloud.provider",
    "container.runtime",
    "service.version",
    "cloud.service.name",
    "cloud.account.id",
    "process.command_line",
    "faas.version",
];

#[derive(Debug)]
pub(crate) struct NormalizeForStreamProcessor;

/// NormalizeForStreamProcessor.Factory.create: no options
pub(crate) fn create_normalize_for_stream(_tag: Option<&str>, _config: &mut ConfigMap) -> Result<Kind, EsException> {
    Ok(Kind::NormalizeForStream(Box::new(NormalizeForStreamProcessor)))
}

/// A java.util.HashMap's entries in its iteration order.
fn hash_ordered(entries: Vec<(String, JNode)>) -> Vec<(String, JNode)> {
    let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
    let order = hash_map_order(&keys);
    let mut slots: Vec<Option<(String, JNode)>> = entries.into_iter().map(Some).collect();
    order.into_iter().map(|i| slots[i].take().expect("each once")).collect()
}

/// HashMap.put
fn put(map: &mut Vec<(String, JNode)>, key: &str, value: JNode) {
    match map.iter_mut().find(|(k, _)| k == key) {
        Some((_, v)) => *v = value,
        None => map.push((key.to_string(), value)),
    }
}

fn remove(map: &mut Vec<(String, JNode)>, key: &str) -> Option<JNode> {
    let i = map.iter().position(|(k, _)| k == key)?;
    Some(map.remove(i).1)
}

fn obj(entries: Vec<(String, JNode)>) -> JNode {
    node(JVal::Obj(entries))
}

/// Maps.flatten(map, false, false): nested maps become dotted keys (lists
/// stay as they are), in a HashMap filled as the map is walked in its own
/// HashMap order.
fn flatten(map: Vec<(String, JNode)>) -> Vec<(String, JNode)> {
    fn walk(map: Vec<(String, JNode)>, prefix: &str, out: &mut Vec<(String, JNode)>) {
        for (key, value) in hash_ordered(map) {
            let path = format!("{prefix}{key}");
            match value.val {
                JVal::Obj(inner) => walk(inner, &format!("{path}."), out),
                other => put(out, &path, node(other)),
            }
        }
    }
    let mut out = Vec::new();
    walk(map, "", &mut out);
    hash_ordered(out)
}

/// isOTelDocument
fn is_otel_document(source: &[(String, JNode)]) -> bool {
    let get = |k: &str| source.iter().find(|(key, _)| key == k).map(|(_, v)| &v.val);
    fn field<'a>(m: &'a [(String, JNode)], k: &str) -> Option<&'a JVal> {
        m.iter().find(|(key, _)| key == k).map(|(_, v)| &v.val)
    }
    match get(RESOURCE_KEY) {
        Some(JVal::Obj(resource)) => {
            if !matches!(field(resource, ATTRIBUTES_KEY), None | Some(JVal::Null) | Some(JVal::Obj(_))) {
                return false;
            }
        }
        _ => return false,
    }
    if !matches!(get(SCOPE_KEY), None | Some(JVal::Null) | Some(JVal::Obj(_))) {
        return false;
    }
    if !matches!(get(ATTRIBUTES_KEY), None | Some(JVal::Null) | Some(JVal::Obj(_))) {
        return false;
    }
    match get(BODY_KEY) {
        None | Some(JVal::Null) => true,
        Some(JVal::Obj(body)) => {
            if !matches!(field(body, TEXT_KEY), None | Some(JVal::Null) | Some(JVal::Str(_))) {
                return false;
            }
            !matches!(field(body, STRUCTURED_KEY), Some(JVal::Str(_)))
        }
        Some(_) => false,
    }
}

impl NormalizeForStreamProcessor {
    pub(crate) fn processor_type(&self) -> &'static str {
        TYPE
    }

    pub(crate) fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        if is_otel_document(doc.source_fields()) {
            return Ok(());
        }
        // a structured message; any failure leaves the message as it is
        let mut body = None;
        if let Ok(Some(message)) = doc.get_field_string("message", true) {
            let message = message.trim_matches(|c: char| c <= ' ');
            if message.starts_with('{') && message.ends_with('}') {
                if let Ok(JNode { val: JVal::Obj(parsed), .. }) = crate::ingest_parse::parse_json_text(message, true, true) {
                    // JsonProcessor.apply: the parser's map, a HashMap
                    let parsed = hash_ordered(parsed);
                    let source = doc.source_map_mut();
                    remove(source, "message");
                    if parsed.iter().any(|(k, _)| k == "@timestamp") {
                        // ECS JSON: merged into the root of the document
                        crate::ingest_parse::recursive_merge(source, parsed);
                    } else {
                        body = Some(vec![(STRUCTURED_KEY.to_string(), obj(parsed))]);
                    }
                }
            }
        }
        // the keep keys' original values (not @timestamp) go to the new
        // attributes, as the document does not bear their OTel semantics
        let mut attributes = Vec::new();
        {
            let source = doc.source_map_mut();
            for key in KEEP_KEYS {
                if key == "@timestamp" {
                    continue;
                }
                if let Some(value) = remove(source, key) {
                    put(&mut attributes, key, value);
                }
            }
            if let Some(body) = body {
                put(source, BODY_KEY, obj(body));
            }
            // the attributes map takes its place now, filled at the end
            put(source, ATTRIBUTES_KEY, obj(Vec::new()));
        }
        self.rename_special_keys(doc)?;
        // every other top-level key moves under the attributes
        let source = doc.source_map_mut();
        let mut kept = Vec::with_capacity(source.len());
        for (key, value) in std::mem::take(source) {
            if KEEP_KEYS.contains(&key.as_str()) {
                kept.push((key, value));
            } else {
                put(&mut attributes, &key, value);
            }
        }
        *source = kept;
        let mut flattened = flatten(attributes);
        // moveResourceAttributes: the resource attributes out of the
        // flattened attributes, walked in their HashMap order
        let mut resource_attributes = Vec::new();
        flattened.retain(|(key, value)| {
            if RESOURCE_ATTRIBUTES.contains(&key.as_str()) {
                resource_attributes.push((key.clone(), value.clone()));
                false
            } else {
                true
            }
        });
        put(source, ATTRIBUTES_KEY, obj(flattened));
        let resource = vec![(ATTRIBUTES_KEY.to_string(), obj(hash_ordered(resource_attributes)))];
        put(source, RESOURCE_KEY, obj(resource));
        Ok(())
    }

    /// renameSpecialKeys, by the current access pattern
    fn rename_special_keys(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        let flexible = doc.flexible();
        for (non_otel, otel) in RENAME_KEYS {
            let mut value = None;
            if doc.has_field(non_otel)? {
                value = Some(doc.get_field_value(non_otel, true)?.unwrap_or_else(|| node(JVal::Null)));
                doc.remove_field(non_otel, false)?;
                // the parents left empty are removed
                let mut name = non_otel;
                while let Some(dot) = name.rfind('.').filter(|&d| d > 0) {
                    name = &name[..dot];
                    // getFieldValue(parent, Map.class[, ignoreMissing in
                    // flexible mode, where a dotted key leaves no parent])
                    let parent = doc.get_field_value(name, flexible)?;
                    match parent.map(|p| p.val) {
                        Some(JVal::Obj(entries)) if entries.is_empty() => doc.remove_field(name, false)?,
                        Some(JVal::Obj(_)) => break,
                        None => {}
                        Some(other) => return Err(cannot_cast_to_map(name, &other)),
                    }
                }
            } else if !flexible && non_otel.contains('.') {
                // classic: a top-level key with the dotted name
                value = remove(doc.source_map_mut(), non_otel);
            }
            let Some(value) = value else { continue };
            if !flexible {
                doc.set_field_value(otel, value)?;
                continue;
            }
            // flexible: each parent built as an object, as classic would
            let mut map = doc.source_map_mut();
            let mut remaining = otel;
            while let Some(dot) = remaining.find('.').filter(|&d| d > 0) {
                let field = &remaining[..dot];
                remaining = &remaining[dot + 1..];
                if !matches!(map.iter().find(|(k, _)| k == field).map(|(_, v)| &v.val), Some(JVal::Obj(_))) {
                    put(map, field, obj(Vec::new()));
                }
                let entry = map.iter_mut().find(|(k, _)| k == field).expect("put above");
                let JVal::Obj(inner) = &mut entry.1.val else { unreachable!("a map") };
                map = inner;
            }
            put(map, remaining, value);
        }
        Ok(())
    }
}

/// IngestDocument.cast of a value that is no map
fn cannot_cast_to_map(path: &str, value: &JVal) -> EsException {
    EsException::illegal_argument(format!(
        "field [{path}] of type [{}] cannot be cast to [java.util.Map]",
        class_name(&node(value.clone()))
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(source: &str) -> String {
        let parsed = es_data::json::parse(source.as_bytes()).unwrap();
        let mut doc = IngestDoc::new("i", Some("1"), 1, None, es_index::version_type::VersionType::Internal, parsed);
        NormalizeForStreamProcessor.execute(&mut doc).unwrap();
        let mut out = String::new();
        es_data::json::copy_structure(&doc.source, &mut out);
        out
    }

    #[test]
    fn otel_documents_are_left_alone() {
        let otel = r#"{"resource":{"attributes":{"a":1}},"body":{"text":"x"}}"#;
        assert_eq!(run(otel), otel);
    }

    #[test]
    fn ecs_fields_move_to_otel_namespaces() {
        let out = run(r#"{"@timestamp":"t","message":"hi","log":{"level":"info"},"host":{"name":"h"},"x":{"y":1}}"#);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["@timestamp"], "t");
        assert_eq!(v["body"]["text"], "hi");
        assert_eq!(v["severity_text"], "info");
        assert_eq!(v["attributes"]["x.y"], 1);
        assert_eq!(v["resource"]["attributes"]["host.name"], "h");
        assert!(v.get("log").is_none() && v.get("host").is_none());
    }

    #[test]
    fn json_messages_are_structured_or_merged() {
        let v: serde_json::Value = serde_json::from_str(&run(r#"{"message":"{\"a\":1}"}"#)).unwrap();
        assert_eq!(v["body"]["structured"]["a"], 1);
        let v: serde_json::Value = serde_json::from_str(&run(r#"{"message":"{\"@timestamp\":\"t\",\"message\":\"m\"}"}"#)).unwrap();
        assert_eq!(v["@timestamp"], "t");
        assert_eq!(v["body"]["text"], "m");
    }
}
