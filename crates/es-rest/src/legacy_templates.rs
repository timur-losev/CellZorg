// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/indices/RestPutIndexTemplateAction.java,
//     RestGetIndexTemplateAction.java, RestDeleteIndexTemplateAction.java
//   rest/action/admin/indices/RestCreateIndexAction.java (prepareMappings)
//   action/admin/indices/template/put/PutIndexTemplateRequest.java (source(Map),
//     mapping(Map), aliases(Map), aliases(BytesReference), validate)
//   action/admin/indices/template/get/GetIndexTemplatesRequest.java (validate)
//   action/admin/indices/template/get/TransportGetIndexTemplatesAction.java
//     (localClusterStateOperation)
//   action/admin/indices/template/get/GetIndexTemplatesResponse.java (toXContent)
//   action/admin/indices/template/delete/DeleteIndexTemplateRequest.java (validate)
//   cluster/metadata/IndexTemplateMetadata.java (Builder.toXContent, reduceMapping)
//   common/xcontent/XContentHelper.java (convertToMap)
//   common/xcontent/support/XContentMapValues.java (nodeIntegerValue)
//   common/Numbers.java (toLongExact, toIntExact)
//   common/settings/Settings.java (Builder.loadFromMap, fromXContent)
//   rest/RestUtils.java (consumeDeprecatedLocalParameter)
// and libs/x-content/src/main/java/org/elasticsearch/xcontent/support/
// AbstractXContentParser.java (readMap: a body that is not an object reads
// as an empty map).
//
// The legacy index template APIs. The put body is read into a
// java.util.HashMap and walked in its order, each value cast the way
// PutIndexTemplateRequest casts it: a value of the wrong type fails as the
// Java cast or call fails (a ClassCastException or NullPointerException
// answered with status 500). The template service: es_index::legacy_templates.
// Every put answer carries a deprecation warning (the routes are
// deprecated and kept).

use core_codec_lucene::java_hash::hash_map_order;
use es_data::document::java_value_string;
use es_data::json::{parse_prefix, JVal, Node as JNode};
use es_index::errors::EsException;
use es_index::legacy_templates::{IndexTemplateMetadata, PutLegacyTemplate};
use es_index::templates::{java_hash_ordered, TemplateSettings};
use es_codec::index_metadata::SettingValue;
use serde_json::{Map, Value};

use crate::action::Node;
use crate::admin::{body_parse_error, to_value};
use crate::aliases::{alias_xcontent, create_index_aliases};
use crate::glob::{glob_match, is_simple_match_pattern};
use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::json::{string, value as json_value};
use crate::rest::{parse_boolean, RestRequest};
use crate::settings_xcontent::to_xcontent_nullable;

/// XContentHelper.convertToMap(bytes, false): the root object, its members
/// in a HashMap; a body whose first token is not `{` reads as an empty map
/// (what follows the root object is never read).
pub(crate) fn convert_to_map(body: &[u8]) -> Result<Vec<(String, JNode)>, EsException> {
    if body.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Ok(Vec::new());
    }
    let (root, _) = parse_prefix(body).map_err(body_parse_error)?;
    match root.val {
        JVal::Obj(fields) => Ok(fields),
        _ => Ok(Vec::new()),
    }
}

/// The class Jackson's value is read as (XContentParser.map())
fn java_class(v: &JVal) -> &'static str {
    match v {
        JVal::Str(_) => "java.lang.String",
        JVal::Bool(_) => "java.lang.Boolean",
        JVal::Num { raw, is_int: true } => match raw.parse::<i64>() {
            Ok(n) if i32::try_from(n).is_ok() => "java.lang.Integer",
            Ok(_) => "java.lang.Long",
            Err(_) => "java.math.BigInteger",
        },
        JVal::Num { is_int: false, .. } => "java.lang.Double",
        JVal::Arr(_) => "java.util.ArrayList",
        JVal::Obj(_) => "java.util.HashMap",
        JVal::Null => "null",
    }
}

/// `(Map<String, Object>) value` on a value that is not a map
fn class_cast(v: &JVal) -> EsException {
    let class = java_class(v);
    EsException {
        status: 500,
        ..EsException::java(
            "class_cast_exception",
            format!("class {class} cannot be cast to class java.util.Map ({class} and java.util.Map are in module java.base of loader 'bootstrap')"),
        )
    }
}

fn java_500(kind: &str, reason: &str) -> EsException {
    EsException { status: 500, ..EsException::java(kind, reason) }
}

/// Integer.parseInt (radix 10)
fn java_parse_int(s: &str) -> Option<i32> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let v: i64 = s.parse().ok()?;
    i32::try_from(v).ok()
}

/// XContentMapValues.nodeIntegerValue(node, default): a number through
/// Numbers.toIntExact, anything else through Integer.parseInt(toString()).
fn node_integer_value(v: &JVal, default: i32) -> Result<i32, EsException> {
    let overflow = || java_500("arithmetic_exception", "integer overflow");
    match v {
        JVal::Null => Ok(default),
        JVal::Num { raw, is_int: true } => match raw.parse::<i64>() {
            Ok(n) => i32::try_from(n).map_err(|_| overflow()),
            Err(_) => Err(java_500("arithmetic_exception", "BigInteger out of long range")),
        },
        JVal::Num { raw, is_int: false } => {
            let d: f64 = raw.parse().unwrap_or(f64::NAN);
            // Math.round, saturating at the long range
            let rounded = (d + 0.5).floor();
            let rounded = if rounded.is_nan() { 0.0 } else { rounded.clamp(i64::MIN as f64, i64::MAX as f64) };
            if d != rounded {
                return Err(EsException::illegal_argument(format!(
                    "{} is not an integer value",
                    es_data::java_fmt::java_double(d)
                )));
            }
            i32::try_from(d as i64).map_err(|_| overflow())
        }
        other => {
            let text = java_value_string(other);
            java_parse_int(&text).ok_or_else(|| EsException::java("number_format_exception", format!("For input string: \"{text}\"")))
        }
    }
}

/// Settings.Builder.loadFromMap: the map written as JSON (HashMap order)
/// and read back by Settings.fromXContent (nulls kept, nested objects as
/// dotted keys, a later key replacing an earlier one).
fn load_settings(node: &JNode) -> Result<TemplateSettings, EsException> {
    // the written JSON holds each value's Java toString; parser.text() of a
    // scalar reads it back
    fn walk(fields: &[(String, JNode)], prefix: &str, out: &mut TemplateSettings) -> Result<(), ()> {
        let keys: Vec<&str> = fields.iter().map(|(k, _)| k.as_str()).collect();
        for i in hash_map_order(&keys) {
            let (name, node) = &fields[i];
            let key = format!("{prefix}{name}");
            match &node.val {
                JVal::Obj(inner) => walk(inner, &format!("{key}."), out)?,
                JVal::Arr(items) => {
                    let mut list = Vec::with_capacity(items.len());
                    for item in items {
                        match &item.val {
                            JVal::Str(_) | JVal::Num { .. } | JVal::Bool(_) => list.push(java_value_string(&item.val)),
                            _ => return Err(()),
                        }
                    }
                    out.insert(key, Some(SettingValue::List(list)));
                }
                JVal::Null => {
                    out.insert(key, None);
                }
                scalar => {
                    out.insert(key, Some(SettingValue::Str(java_value_string(scalar))));
                }
            }
        }
        Ok(())
    }
    let JVal::Obj(fields) = &node.val else { unreachable!("an object") };
    let mut out = TemplateSettings::new();
    walk(fields, "", &mut out).map_err(|()| {
        java_500("settings_exception", &format!("Failed to load settings from [{}]", json_value(&java_hash_ordered(&to_value(node)))))
            .with_cause(java_500("illegal_state_exception", "only value lists are allowed in serialized settings"))
    })?;
    Ok(out)
}

/// PutIndexTemplateRequest.source(Map), over the HashMap the body was read
/// into (after prepareMappings).
fn source(out: &mut PutLegacyTemplate, fields: &[(String, JNode)]) -> Result<(), EsException> {
    let keys: Vec<&str> = fields.iter().map(|(k, _)| k.as_str()).collect();
    for i in hash_map_order(&keys) {
        let (key, node) = &fields[i];
        match key.as_str() {
            "index_patterns" => match &node.val {
                JVal::Str(s) => out.patterns = vec![s.clone()],
                JVal::Arr(items) => {
                    // stream().map(Object::toString)
                    let mut patterns = Vec::with_capacity(items.len());
                    for item in items {
                        if matches!(item.val, JVal::Null) {
                            return Err(EsException { null_reason: true, ..java_500("null_pointer_exception", "") });
                        }
                        patterns.push(java_value_string(&item.val));
                    }
                    out.patterns = patterns;
                }
                _ => return Err(EsException::illegal_argument("Malformed [index_patterns] value, should be a string or a list of strings")),
            },
            "order" => out.order = node_integer_value(&node.val, out.order)?,
            "version" => match &node.val {
                JVal::Num { raw, is_int: true } if raw.parse::<i64>().ok().and_then(|n| i32::try_from(n).ok()).is_some() => {
                    out.version = raw.parse::<i64>().ok().map(|n| n as i32);
                }
                _ => return Err(EsException::illegal_argument("Malformed [version] value, should be an integer")),
            },
            "settings" => match &node.val {
                JVal::Obj(_) => out.settings = load_settings(node)?,
                _ => return Err(EsException::illegal_argument("Malformed [settings] section, should include an inner object")),
            },
            "mappings" => match &node.val {
                // prepareMappings put the object under `_doc`; mapping(Map)
                // wraps it once more, as it is never a single `_doc` itself
                JVal::Obj(_) => {
                    out.mappings = Some(Value::Object(Map::from_iter([("_doc".to_string(), java_hash_ordered(&to_value(node)))])));
                }
                JVal::Null => {
                    return Err(java_500("null_pointer_exception", "Cannot invoke \"java.util.Map.entrySet()\" because \"mappings\" is null"))
                }
                other => return Err(class_cast(other)),
            },
            "aliases" => match &node.val {
                JVal::Obj(_) => out.aliases = create_index_aliases(&to_value(node))?,
                // aliases(Map) writes null, which no xcontent type detects
                JVal::Null => {
                    return Err(java_500(
                        "not_x_content_exception",
                        "Compressor detection can only be called on some xcontent bytes or compressed xcontent bytes",
                    ))
                }
                other => return Err(class_cast(other)),
            },
            _ => return Err(EsException::new("parse_exception", format!("unknown key [{key}] in the template "), 400)),
        }
    }
    Ok(())
}

/// RestPutIndexTemplateAction.DEPRECATION_WARNING
const DEPRECATION_WARNING: &str = "Legacy index templates are deprecated in favor of composable templates.";

/// RestPutIndexTemplateAction: PUT|POST /_template/{name}
pub fn put_template(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    // DeprecationRestHandler (Route.deprecateAndKeep): the warning comes
    // before the handler runs, so a failed put carries it too
    es_data::header_warning::add_warning(DEPRECATION_WARNING);
    let name = req.param("name").unwrap_or_default();
    let mut request = PutLegacyTemplate {
        name,
        patterns: split_string_by_comma(&req.param("index_patterns").unwrap_or_default()),
        order: req.param_as_int("order")?.unwrap_or(0),
        ..Default::default()
    };
    let _master_timeout = req.param_as_time("master_timeout")?;
    request.create = req.param_as_bool("create", false)?;
    let _cause = req.param("cause");
    let fields = convert_to_map(req.required_content()?)?;
    // prepareMappings
    if let Some((_, m)) = fields.iter().find(|(k, _)| k == "mappings") {
        if let JVal::Obj(inner) = &m.val {
            if inner.len() == 1 && inner[0].0 == "_doc" {
                return Err(EsException::illegal_argument("The mapping definition cannot be nested under a type [_doc]."));
            }
        }
    }
    source(&mut request, &fields)?;
    req.finish_prepare()?;
    // PutIndexTemplateRequest.validate
    if request.patterns.is_empty() {
        return Err(EsException::validation(&["index patterns are missing".to_string()]));
    }
    node.indices_service()?.put_legacy_template(request)?;
    Ok(Response::json(200, r#"{"acknowledged":true}"#.to_string()))
}

/// RestDeleteIndexTemplateAction: DELETE /_template/{name}, the name a
/// single pattern
pub fn delete_template(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let name = req.param("name").unwrap_or_default();
    let _master_timeout = req.param_as_time("master_timeout")?;
    req.finish_prepare()?;
    node.indices_service()?.delete_legacy_templates(&name)?;
    Ok(Response::json(200, r#"{"acknowledged":true}"#.to_string()))
}

/// RestGetIndexTemplateAction: GET /_template[/{name}] and HEAD
/// /_template/{name}
pub fn get_templates(node: &Node, req: &RestRequest, head: bool) -> Result<Response, EsException> {
    let names = split_string_by_comma(&req.param("name").unwrap_or_default());
    let _master_timeout = req.param_as_time("master_timeout")?;
    // RestUtils.consumeDeprecatedLocalParameter: validated, no effect (and a
    // deprecation warning)
    req.consume_deprecated_local_parameter()?;
    // responseParams = Settings.FORMAT_PARAMS: read while rendering
    let flat_settings = req.param("flat_settings");
    let _settings_filter = req.param("settings_filter");
    req.finish_prepare()?;
    // GetIndexTemplatesRequest.validate: each name must have text
    let missing: Vec<String> = names.iter().filter(|n| !n.chars().any(|c| !c.is_whitespace())).map(|_| "name is missing".to_string()).collect();
    if !missing.is_empty() {
        return Err(EsException::validation(&missing));
    }
    let stored = node.indices_service()?.legacy_templates();
    let implicit_all = names.is_empty();
    // positions in the stored map; a template a name and a pattern both
    // match is listed twice
    let mut results: Vec<usize> = Vec::new();
    if implicit_all {
        results.extend(0..stored.len());
    }
    for name in &names {
        if is_simple_match_pattern(name) {
            results.extend((0..stored.len()).filter(|&i| glob_match(name, &stored[i].0)));
        } else if let Some(i) = stored.iter().position(|(k, _)| k == name) {
            results.push(i);
        }
    }
    let status = if !results.is_empty() || implicit_all { 200 } else { 404 };
    if head {
        return Ok(Response::json(status, String::new()));
    }
    let mut typed: Vec<(&str, &IndexTemplateMetadata)> = Vec::with_capacity(results.len());
    for i in results {
        let (k, t) = &stored[i];
        typed.push((k, t.as_ref().map_err(|u| u.clone().into_legacy_template_exception(k))?));
    }
    // Settings.toXContent reads flat_settings while the first template is
    // written; a bad value fails the response, whose builder is then left
    // unclosed
    let flat = match flat_settings.as_deref() {
        None => false,
        Some("") => true,
        Some(v) => match parse_boolean(v) {
            Ok(b) => b,
            Err(mut e) if !typed.is_empty() => {
                e.suppressed.push(
                    java_500("illegal_state_exception", "Failed to close the XContentBuilder")
                        .with_cause(java_500("i_o_exception", "Unclosed object or array found")),
                );
                return Err(e);
            }
            Err(_) => false,
        },
    };
    let items: Vec<String> = typed.iter().map(|(k, t)| format!("{}:{}", string(k), template_xcontent(t, flat))).collect();
    Ok(Response::json(status, format!("{{{}}}", items.join(","))))
}

/// IndexTemplateMetadata.Builder.toXContent with reduce_mappings: the
/// mapping without its type
fn template_xcontent(t: &IndexTemplateMetadata, flat: bool) -> String {
    let mut fields = vec![format!(r#""order":{}"#, t.order)];
    if let Some(v) = t.version {
        fields.push(format!(r#""version":{v}"#));
    }
    fields.push(format!(r#""index_patterns":[{}]"#, t.patterns.iter().map(|p| string(p)).collect::<Vec<_>>().join(",")));
    fields.push(format!(r#""settings":{{{}}}"#, to_xcontent_nullable(t.settings.iter().map(|(k, v)| (k, v.as_ref())), flat)));
    let mappings = match &t.mappings {
        // reduceMapping: the single type's mapping
        Some(Value::Object(m)) => m.values().next().map(json_value).unwrap_or_else(|| "{}".into()),
        _ => "{}".into(),
    };
    fields.push(format!(r#""mappings":{mappings}"#));
    let aliases: Vec<String> = t.aliases.iter().map(|(n, a)| alias_xcontent(n, a)).collect();
    fields.push(format!(r#""aliases":{{{}}}"#, aliases.join(",")));
    format!("{{{}}}", fields.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;
    use es_data::json::parse as parse_json;

    fn value(json: &str) -> JVal {
        parse_json(json.as_bytes()).unwrap().val
    }

    #[test]
    fn integers_coerce_as_node_integer_value_does() {
        // probed on Elasticsearch 9.6.0
        let ok = |j: &str| node_integer_value(&value(j), 9).unwrap();
        let err = |j: &str| {
            let e = node_integer_value(&value(j), 9).unwrap_err();
            (e.status, e.error_type, e.reason)
        };
        assert_eq!((ok("null"), ok("2.0"), ok("1e2"), ok(r#""+5""#), ok("-1")), (9, 2, 100, 5, -1));
        assert_eq!(err("1e20"), (400, "illegal_argument_exception".into(), "1.0E20 is not an integer value".into()));
        assert_eq!(err("1.5"), (400, "illegal_argument_exception".into(), "1.5 is not an integer value".into()));
        assert_eq!(err("1e10"), (500, "arithmetic_exception".into(), "integer overflow".into()));
        assert_eq!(err("2147483648"), (500, "arithmetic_exception".into(), "integer overflow".into()));
        assert_eq!(err("99999999999999999999"), (500, "arithmetic_exception".into(), "BigInteger out of long range".into()));
        assert_eq!(err(r#""""#), (400, "number_format_exception".into(), "For input string: \"\"".into()));
        assert_eq!(err(r#"" 3""#), (400, "number_format_exception".into(), "For input string: \" 3\"".into()));
        assert_eq!(err("true"), (400, "number_format_exception".into(), "For input string: \"true\"".into()));
        assert_eq!(err("[1]"), (400, "number_format_exception".into(), "For input string: \"[1]\"".into()));
        assert_eq!(err(r#"{"a":1}"#), (400, "number_format_exception".into(), "For input string: \"{a=1}\"".into()));
    }

    #[test]
    fn casts_name_the_java_class() {
        let reason = |j: &str| class_cast(&value(j)).reason;
        assert!(reason("[]").starts_with("class java.util.ArrayList cannot be cast to class java.util.Map (java.util.ArrayList and"));
        assert!(reason("3000000000").starts_with("class java.lang.Long "));
        assert!(reason("99999999999999999999").starts_with("class java.math.BigInteger "));
        assert!(reason("1.5").starts_with("class java.lang.Double "));
        assert_eq!(class_cast(&value("5")).status, 500);
    }

    #[test]
    fn bodies_that_are_not_objects_read_as_empty_maps() {
        assert!(convert_to_map(b"[]").unwrap().is_empty());
        assert!(convert_to_map(b"5").unwrap().is_empty());
        assert!(convert_to_map(b"   ").unwrap().is_empty());
        assert_eq!(convert_to_map(br#"{"order":1} trailing"#).unwrap().len(), 1);
        assert!(convert_to_map(br#"{"order":1,"order":2}"#).is_err());
    }
}
