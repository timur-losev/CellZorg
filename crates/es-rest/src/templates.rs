// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/indices/RestPutComponentTemplateAction.java,
//     RestGetComponentTemplateAction.java, RestDeleteComponentTemplateAction.java,
//     RestPutComposableIndexTemplateAction.java, RestGetComposableIndexTemplateAction.java,
//     RestDeleteComposableIndexTemplateAction.java
//   action/admin/indices/template/put/PutComponentTemplateAction.java (Request.validate)
//   action/admin/indices/template/put/TransportPutComponentTemplateAction.java (masterOperation)
//   action/admin/indices/template/put/TransportPutComposableIndexTemplateAction.java
//     (Request.validate, validateIndexTemplate)
//   action/admin/indices/template/get/GetComponentTemplateAction.java (Response.toXContentChunked)
//   action/admin/indices/template/get/TransportGetComponentTemplateAction.java
//   action/admin/indices/template/get/GetComposableIndexTemplateAction.java (Request,
//     Response.toXContentChunked)
//   action/admin/indices/template/get/TransportGetComposableIndexTemplateAction.java
//   action/admin/indices/template/delete/TransportDeleteComponentTemplateAction.java (Request.validate)
//   action/admin/indices/template/delete/TransportDeleteComposableIndexTemplateAction.java
//     (Request.validate)
//   cluster/metadata/ComponentTemplate.java (PARSER, toXContent)
//   cluster/metadata/ComposableIndexTemplate.java (PARSER, toXContent,
//     DataStreamTemplate.PARSER)
//   cluster/metadata/Template.java (PARSER, parseMappings, toXContent)
//   cluster/metadata/AliasMetadata.java (Builder.fromXContent, Builder.filter)
//   cluster/metadata/MetadataIndexTemplateService.java (normalizeComponentTemplate,
//     wrapMappingsIfNecessary)
//   common/settings/Settings.java (fromXContent, maybeNormalizePrefix)
//   index/mapper/MapperService.java (parseMapping)
//   rest/RestUtils.java (consumeDeprecatedLocalParameter)
// and libs/x-content/src/main/java/org/elasticsearch/xcontent/ (ObjectParser.parse,
// parseSub, parseValue, assertSupports; ConstructingObjectParser constructor
// arguments; XContentBuilder.timestampFieldsFromUnixEpochMillis).
//
// The component template APIs. The body is read token by token as the
// ConstructingObjectParsers read it (every field of both parsers is a
// constructor argument, so a repeated one fails once its value is read),
// then normalized as the transport action does: settings get the "index."
// prefix, and mappings without a single `_doc` level are rebuilt from a
// java.util.HashMap under one (MapperService.parseMapping reads them with
// XContentParser.map()), which reorders their members by hash at every
// level. Storage, validation and the map's order: es_index::templates.

use es_codec::index_metadata::{compress, compress_unflushed, AliasMetadata, SettingValue};
use es_data::json::{parse_prefix, Node as JNode};
#[cfg(test)]
use es_data::json::parse as parse_json;
use es_index::errors::EsException;
use es_index::index_templates::{ComposableIndexTemplate, DataStreamTemplate};
use es_index::templates::{java_hash_ordered, ComponentTemplate, Template, TemplateSettings, INDEX_HIDDEN};
use serde_json::Value;

use crate::action::Node;
use crate::admin::body_parse_error;
use crate::aggs::format_date_millis;
use crate::aliases::{alias_xcontent, expect_start_object, filter_text, string_array, unknown_field, validate_alias_filter, xcp, Cursor, Kind};
use crate::resolver::resolve_date_math;
use crate::documents::long_value;
use crate::glob::{glob_match, is_simple_match_pattern};
use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::json::{string, value as json_value};
use crate::rest::{parse_boolean, RestRequest};
use crate::settings_xcontent::to_xcontent_nullable;

/// ComponentTemplate.PARSER's fields, in declaration order
const COMPONENT_TEMPLATE_FIELDS: [&str; 6] = ["template", "version", "_meta", "deprecated", "created_date_millis", "modified_date_millis"];
/// Template.PARSER's fields, in declaration order
const TEMPLATE_FIELDS: [&str; 5] = ["settings", "mappings", "aliases", "lifecycle", "data_stream_options"];
/// ComposableIndexTemplate.PARSER's fields, in declaration order
const INDEX_TEMPLATE_FIELDS: [&str; 13] = [
    "index_patterns",
    "template",
    "composed_of",
    "priority",
    "version",
    "_meta",
    "data_stream",
    "allow_auto_create",
    "ignore_missing_component_templates",
    "deprecated",
    "created_date_millis",
    "modified_date_millis",
    "registry_installed",
];
/// DataStreamTemplate.PARSER's fields, in declaration order
const DATA_STREAM_TEMPLATE_FIELDS: [&str; 3] = ["hidden", "allow_custom_routing", "failure_store"];

/// ObjectParser.ValueType: whether a field takes a token
fn supports(field: &str, kind: Option<Kind>) -> bool {
    let Some(kind) = kind else { return false };
    match field {
        // OBJECT
        "template" | "_meta" | "settings" | "aliases" | "lifecycle" | "data_stream" => kind == Kind::StartObject,
        // LONG
        "version" | "priority" | "created_date_millis" | "modified_date_millis" => matches!(kind, Kind::Number { .. } | Kind::String),
        // BOOLEAN
        "deprecated" | "allow_auto_create" | "registry_installed" | "hidden" | "allow_custom_routing" | "failure_store" => {
            matches!(kind, Kind::Boolean | Kind::String)
        }
        // STRING_ARRAY
        "index_patterns" | "composed_of" | "ignore_missing_component_templates" => matches!(kind, Kind::StartArray | Kind::String),
        // VALUE_OBJECT_ARRAY
        "mappings" => !matches!(kind, Kind::EndObject | Kind::EndArray | Kind::FieldName),
        // OBJECT_OR_NULL
        "data_stream_options" => matches!(kind, Kind::StartObject | Kind::Null),
        _ => false,
    }
}

/// ObjectParser.parseSub: an END_OBJECT, END_ARRAY or FIELD_NAME where a
/// value should be fails before the field's parser runs.
pub(crate) fn check_sub(c: &Cursor, parser: &str) -> Result<(), EsException> {
    match c.kind() {
        Some(k @ (Kind::EndObject | Kind::EndArray | Kind::FieldName)) => Err(xcp(c.loc(), format!("[{parser}]{} is unexpected", k.name()))),
        _ => Ok(()),
    }
}

/// ComponentTemplate.parse
fn parse_component_template(root: &JNode) -> Result<ComponentTemplate, EsException> {
    const P: &str = "component_template";
    let mut c = Cursor::new(root);
    expect_start_object(&mut c, P)?;
    let mut out = ComponentTemplate::default();
    let mut template: Option<Template> = None;
    let mut seen: Vec<&'static str> = Vec::new();
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        let Some(field) = COMPONENT_TEMPLATE_FIELDS.iter().copied().find(|f| *f == name) else {
            return Err(xcp(name_loc, unknown_field(P, &name, &COMPONENT_TEMPLATE_FIELDS)));
        };
        if !supports(field, kind) {
            return Err(xcp(c.loc(), format!("[{P}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name))));
        }
        check_sub(&c, P)?;
        let parsed = (|| -> Result<(), EsException> {
            let node_val = &c.current().expect("on the value").node.val;
            match field {
                "template" => {
                    let t = parse_template(&mut c)?;
                    repeat_check(&seen, field)?;
                    template = Some(t);
                }
                "version" => {
                    let v = long_value(node_val)?;
                    repeat_check(&seen, field)?;
                    out.version = Some(v);
                }
                "_meta" => {
                    // XContentParser.map(): HashMaps
                    let m = java_hash_ordered(&c.map_ordered());
                    repeat_check(&seen, field)?;
                    out.meta = Some(m);
                }
                "deprecated" => {
                    let b = c.boolean_value()?;
                    repeat_check(&seen, field)?;
                    out.deprecated = Some(b);
                }
                "created_date_millis" => {
                    let v = long_value(node_val)?;
                    repeat_check(&seen, field)?;
                    out.created_date_millis = Some(v);
                }
                "modified_date_millis" => {
                    let v = long_value(node_val)?;
                    repeat_check(&seen, field)?;
                    out.modified_date_millis = Some(v);
                }
                _ => unreachable!("declared fields only"),
            }
            Ok(())
        })();
        if let Err(e) = parsed {
            if e.error_type == "feature_not_supported" {
                return Err(e);
            }
            return Err(xcp(c.loc(), format!("[{P}] failed to parse field [{name}]")).with_cause(e));
        }
        seen.push(field);
    }
    out.template = template.ok_or_else(|| EsException::illegal_argument("Required [template]"))?;
    Ok(out)
}

/// ComposableIndexTemplate.parse
pub(crate) fn parse_index_template(root: &JNode) -> Result<ComposableIndexTemplate, EsException> {
    const P: &str = "index_template";
    let mut c = Cursor::new(root);
    expect_start_object(&mut c, P)?;
    let mut out = ComposableIndexTemplate::default();
    let mut patterns: Option<Vec<String>> = None;
    let mut seen: Vec<&'static str> = Vec::new();
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        let Some(field) = INDEX_TEMPLATE_FIELDS.iter().copied().find(|f| *f == name) else {
            return Err(xcp(name_loc, unknown_field(P, &name, &INDEX_TEMPLATE_FIELDS)));
        };
        if !supports(field, kind) {
            return Err(xcp(c.loc(), format!("[{P}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name))));
        }
        check_sub(&c, P)?;
        let parsed = (|| -> Result<(), EsException> {
            let node_val = &c.current().expect("on the value").node.val;
            match field {
                "index_patterns" => {
                    let v = string_array(&mut c)?;
                    repeat_check(&seen, field)?;
                    patterns = Some(v);
                }
                "template" => {
                    let t = parse_template(&mut c)?;
                    repeat_check(&seen, field)?;
                    out.template = Some(t);
                }
                "composed_of" => {
                    let v = string_array(&mut c)?;
                    repeat_check(&seen, field)?;
                    out.composed_of = v;
                }
                "priority" => {
                    let v = long_value(node_val)?;
                    repeat_check(&seen, field)?;
                    out.priority = Some(v);
                }
                "version" => {
                    let v = long_value(node_val)?;
                    repeat_check(&seen, field)?;
                    out.version = Some(v);
                }
                "_meta" => {
                    // XContentParser.map(): HashMaps
                    let m = java_hash_ordered(&c.map_ordered());
                    repeat_check(&seen, field)?;
                    out.meta = Some(m);
                }
                "data_stream" => {
                    let d = parse_data_stream_template(&mut c)?;
                    repeat_check(&seen, field)?;
                    out.data_stream = Some(d);
                }
                "allow_auto_create" => {
                    let v = c.boolean_value()?;
                    repeat_check(&seen, field)?;
                    out.allow_auto_create = Some(v);
                }
                "ignore_missing_component_templates" => {
                    let v = string_array(&mut c)?;
                    repeat_check(&seen, field)?;
                    out.ignore_missing_component_templates = Some(v);
                }
                "deprecated" => {
                    let v = c.boolean_value()?;
                    repeat_check(&seen, field)?;
                    out.deprecated = Some(v);
                }
                "created_date_millis" => {
                    let v = long_value(node_val)?;
                    repeat_check(&seen, field)?;
                    out.created_date_millis = Some(v);
                }
                "modified_date_millis" => {
                    let v = long_value(node_val)?;
                    repeat_check(&seen, field)?;
                    out.modified_date_millis = Some(v);
                }
                "registry_installed" => {
                    let v = c.boolean_value()?;
                    repeat_check(&seen, field)?;
                    out.registry_installed = v;
                }
                _ => unreachable!("declared fields only"),
            }
            Ok(())
        })();
        if let Err(e) = parsed {
            if e.error_type == "feature_not_supported" {
                return Err(e);
            }
            return Err(xcp(c.loc(), format!("[{P}] failed to parse field [{name}]")).with_cause(e));
        }
        seen.push(field);
    }
    out.index_patterns = patterns.ok_or_else(|| EsException::illegal_argument("Required [index_patterns]"))?;
    Ok(out)
}

/// DataStreamTemplate.PARSER ("failure_store" is read and dropped)
fn parse_data_stream_template(c: &mut Cursor) -> Result<DataStreamTemplate, EsException> {
    const P: &str = "data_stream_template";
    expect_start_object(c, P)?;
    let mut d = DataStreamTemplate::default();
    let mut seen: Vec<&'static str> = Vec::new();
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        let Some(field) = DATA_STREAM_TEMPLATE_FIELDS.iter().copied().find(|f| *f == name) else {
            return Err(xcp(name_loc, unknown_field(P, &name, &DATA_STREAM_TEMPLATE_FIELDS)));
        };
        if !supports(field, kind) {
            return Err(xcp(c.loc(), format!("[{P}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name))));
        }
        check_sub(c, P)?;
        let parsed = (|| -> Result<(), EsException> {
            let v = c.boolean_value()?;
            repeat_check(&seen, field)?;
            match field {
                "hidden" => d.hidden = v,
                "allow_custom_routing" => d.allow_custom_routing = v,
                _ => {}
            }
            Ok(())
        })();
        if let Err(e) = parsed {
            return Err(xcp(c.loc(), format!("[{P}] failed to parse field [{name}]")).with_cause(e));
        }
        seen.push(field);
    }
    Ok(d)
}

/// ConstructingObjectParser: a constructor argument given twice
fn repeat_check(seen: &[&str], field: &str) -> Result<(), EsException> {
    if seen.contains(&field) {
        return Err(EsException::illegal_argument(format!("Can't repeat param [{field}]")));
    }
    Ok(())
}

/// Template.parse
fn parse_template(c: &mut Cursor) -> Result<Template, EsException> {
    const P: &str = "template";
    expect_start_object(c, P)?;
    let mut t = Template::default();
    let mut seen: Vec<&'static str> = Vec::new();
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        let Some(field) = TEMPLATE_FIELDS.iter().copied().find(|f| *f == name) else {
            return Err(xcp(name_loc, unknown_field(P, &name, &TEMPLATE_FIELDS)));
        };
        if !supports(field, kind) {
            return Err(xcp(c.loc(), format!("[{P}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name))));
        }
        check_sub(c, P)?;
        let parsed = (|| -> Result<(), EsException> {
            match field {
                "settings" => {
                    let s = parse_settings(c)?;
                    repeat_check(&seen, field)?;
                    t.settings = Some(s);
                }
                "mappings" => {
                    let m = parse_mappings(c)?;
                    repeat_check(&seen, field)?;
                    t.mappings = Some(m);
                }
                "aliases" => {
                    let a = parse_aliases(c)?;
                    repeat_check(&seen, field)?;
                    t.aliases = Some(a);
                }
                "lifecycle" => {
                    let l = crate::lifecycle_xcontent::parse_lifecycle(c)?;
                    repeat_check(&seen, field)?;
                    t.lifecycle = Some(l);
                }
                "data_stream_options" => {
                    let o = crate::data_stream_options::parse_options_template(c)?;
                    repeat_check(&seen, field)?;
                    t.data_stream_options = o;
                }
                _ => unreachable!("declared fields only"),
            }
            Ok(())
        })();
        if let Err(e) = parsed {
            if e.error_type == "feature_not_supported" {
                return Err(e);
            }
            return Err(xcp(c.loc(), format!("[{P}] failed to parse field [{name}]")).with_cause(e));
        }
        seen.push(field);
    }
    Ok(t)
}

/// Settings.fromXContent (null values allowed): nested objects become
/// dotted keys; a later key replaces an earlier one.
pub(crate) fn parse_settings(c: &mut Cursor) -> Result<TemplateSettings, EsException> {
    fn walk(c: &mut Cursor, prefix: &str, out: &mut TemplateSettings) -> Result<(), EsException> {
        while let Some((name, _)) = c.next_field_name() {
            let key = format!("{prefix}{name}");
            let Some(t) = c.next() else {
                return Err(EsException::parsing(c.loc().0, c.loc().1, "Failed to parse object: unexpected token [null] found"));
            };
            match t.kind {
                Kind::StartObject => walk(c, &format!("{key}."), out)?,
                Kind::StartArray => {
                    let mut list = Vec::new();
                    loop {
                        match c.next().map(|t| (t.kind, t.text.clone())) {
                            Some((Kind::EndArray, _)) => break,
                            Some((Kind::String | Kind::Number { .. } | Kind::Boolean, text)) => list.push(text.unwrap_or_default()),
                            _ => {
                                return Err(EsException {
                                    status: 500,
                                    ..EsException::java("illegal_state_exception", "only value lists are allowed in serialized settings")
                                })
                            }
                        }
                    }
                    out.insert(key, Some(SettingValue::List(list)));
                }
                Kind::Null => {
                    out.insert(key, None);
                }
                Kind::String | Kind::Number { .. } | Kind::Boolean => {
                    out.insert(key, Some(SettingValue::Str(t.text.clone().unwrap_or_default())));
                }
                other => {
                    let (line, col) = t.loc;
                    return Err(EsException::parsing(line, col, format!("Failed to parse object: unexpected token [{}] found", other.name())));
                }
            }
        }
        Ok(())
    }
    let mut out = TemplateSettings::new();
    walk(c, "", &mut out)?;
    Ok(out)
}

/// Template.parseMappings: an object is written back as JSON in its own
/// order; a base64 string (CompressedXContent bytes) is not taken here.
fn parse_mappings(c: &mut Cursor) -> Result<Vec<u8>, EsException> {
    match c.kind() {
        Some(Kind::StartObject) => Ok(json_value(&c.map_ordered()).into_bytes()),
        Some(Kind::String) => Err(EsException::not_supported("[mappings] given as a base64 string are not supported yet")),
        other => Err(EsException::illegal_argument(format!("Unexpected token: {}", other.map_or("null", Kind::name)))),
    }
}

/// Template.PARSER's aliases: a HashMap of AliasMetadata.Builder.fromXContent
/// results, keyed by name (a later alias of a name replaces the earlier).
fn parse_aliases(c: &mut Cursor) -> Result<Vec<(String, AliasMetadata)>, EsException> {
    let mut parsed: Vec<(String, AliasMetadata)> = Vec::new();
    loop {
        match c.next().map(|t| t.kind) {
            Some(Kind::EndObject) | None => break,
            Some(_) => {
                let (name, alias) = alias_metadata_from_xcontent(c)?;
                match parsed.iter_mut().find(|(n, _)| *n == name) {
                    Some(slot) => slot.1 = alias,
                    None => parsed.push((name, alias)),
                }
            }
        }
    }
    let names: Vec<&str> = parsed.iter().map(|(n, _)| n.as_str()).collect();
    Ok(core_codec_lucene::java_hash::hash_map_order(&names).into_iter().map(|i| parsed[i].clone()).collect())
}

/// AliasMetadata.Builder.fromXContent: the parser on the alias's name;
/// fields it does not know, and values of other types, are skipped.
fn alias_metadata_from_xcontent(c: &mut Cursor) -> Result<(String, AliasMetadata), EsException> {
    // currentName(): a field name's text (or, on a value, the field
    // before it)
    let name = current_name(c);
    let mut a = AliasMetadata::default();
    if c.next().is_none() {
        return Ok((name, a));
    }
    let mut field: Option<String> = None;
    loop {
        let Some(t) = c.next() else {
            return Err(EsException::illegal_argument("unexpected null token while parsing alias"));
        };
        let (kind, text) = (t.kind, t.text.clone());
        match kind {
            Kind::EndObject => break,
            Kind::FieldName => field = text,
            Kind::StartObject => {
                if field.as_deref() == Some("filter") {
                    // Builder.filter(Map): an empty map is no filter
                    a.filter = filter_text(&c.map_ordered()).map(String::into_bytes);
                } else {
                    c.skip_children();
                }
            }
            Kind::String => {
                let v = text.unwrap_or_default();
                match field.as_deref() {
                    Some("routing") => {
                        a.index_routing = Some(v.clone());
                        a.search_routing = Some(v);
                    }
                    Some("index_routing" | "indexRouting") => a.index_routing = Some(v),
                    Some("search_routing" | "searchRouting") => a.search_routing = Some(v),
                    Some("filter") => return Err(EsException::not_supported("an alias [filter] given as a base64 string is not supported yet")),
                    _ => {}
                }
            }
            Kind::StartArray => c.skip_children(),
            Kind::Boolean => {
                let v = text.as_deref() == Some("true");
                match field.as_deref() {
                    Some("is_write_index") => a.write_index = Some(v),
                    Some("is_hidden") => a.is_hidden = Some(v),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok((name, a))
}

/// XContentParser.currentName()
fn current_name(c: &Cursor) -> String {
    match c.current() {
        Some(t) if t.kind == Kind::FieldName => t.text.clone().unwrap_or_default(),
        _ => "null".into(),
    }
}

/// MetadataIndexTemplateService.normalizeComponentTemplate
fn normalize(mut t: ComponentTemplate) -> Result<ComponentTemplate, EsException> {
    normalize_template(&mut t.template)?;
    Ok(t)
}

/// The settings and mappings of a template as normalizeComponentTemplate
/// and addIndexTemplateV2 normalize them.
pub(crate) fn normalize_template(t: &mut Template) -> Result<(), EsException> {
    if let Some(s) = t.settings.take() {
        // Settings.maybeNormalizePrefix("index.")
        t.settings = Some(s.into_iter().map(|(k, v)| if k.starts_with("index.") { (k, v) } else { (format!("index.{k}"), v) }).collect());
    }
    if let Some(m) = t.mappings.take() {
        // CompressedXContent(String) compresses the given source in one
        // shot; a wrapped one is built through CompressedXContent(ToXContent)
        let wrapped = wrap_mappings_if_necessary(m.clone())?;
        t.mappings_compressed = Some(if wrapped == m { compress_unflushed(&m) } else { compress(&wrapped) });
        t.mappings = Some(wrapped);
    }
    Ok(())
}

/// MetadataIndexTemplateService.wrapMappingsIfNecessary: mappings that are
/// not a single `_doc` level are put under one, as the HashMap
/// MapperService.parseMapping read them into.
fn wrap_mappings_if_necessary(m: Vec<u8>) -> Result<Vec<u8>, EsException> {
    let v: Value = serde_json::from_slice(&m).map_err(|e| EsException::internal(format!("mapping source is not JSON: {e}")))?;
    let Value::Object(map) = &v else { return Ok(m) };
    if map.is_empty() || (map.len() == 1 && map.contains_key("_doc")) {
        return Ok(m);
    }
    let wrapped = Value::Object(serde_json::Map::from_iter([("_doc".to_string(), java_hash_ordered(&v))]));
    Ok(json_value(&wrapped).into_bytes())
}

/// RestPutComponentTemplateAction: PUT|POST /_component_template/{name}
pub fn put_component_template(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let name = req.param("name").unwrap_or_default();
    let _master_timeout = req.param_as_time("master_timeout")?;
    let create = req.param_as_bool("create", false)?;
    let _cause = req.param("cause");
    let body = req.required_content()?;
    // the parser stops at the end of the root object: what follows it is
    // never read
    let (root, _) = parse_prefix(body).map_err(body_parse_error)?;
    let template = parse_component_template(&root)?;
    req.finish_prepare()?;
    // PutComponentTemplateAction.Request.validate
    let mut errors = Vec::new();
    if name.trim().is_empty() {
        errors.push("name is missing".to_string());
    }
    if template.created_date_millis.is_some() {
        errors.push("Provided a template property which is managed by the system: created_date_millis".into());
    }
    if template.modified_date_millis.is_some() {
        errors.push("Provided a template property which is managed by the system: modified_date_millis".into());
    }
    crate::data_stream_options::validate_template_options(&template.template.data_stream_options, &mut errors);
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    let template = normalize(template)?;
    node.indices_service()?.put_component_template(&name, create, template, &validate_alias_filter, &resolve_date_math)?;
    Ok(Response::json(200, r#"{"acknowledged":true}"#.to_string()))
}

/// RestPutComposableIndexTemplateAction: PUT|POST /_index_template/{name}
pub fn put_index_template(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let name = req.param("name").unwrap_or_default();
    let _master_timeout = req.param_as_time("master_timeout")?;
    let create = req.param_as_bool("create", false)?;
    let _cause = req.param("cause");
    let body = req.required_content()?;
    // the parser stops at the end of the root object: what follows it is
    // never read
    let (root, _) = parse_prefix(body).map_err(body_parse_error)?;
    let template = parse_index_template(&root)?;
    if template.registry_installed {
        return Err(EsException::illegal_argument("[registry_installed] is a system-managed field and cannot be set by a user"));
    }
    req.finish_prepare()?;
    // TransportPutComposableIndexTemplateAction.Request.validate, on the
    // settings as given
    let mut errors = Vec::new();
    if name.trim().is_empty() {
        errors.push("name is missing".to_string());
    }
    let raw_settings = template.template.as_ref().and_then(|t| t.settings.clone());
    if template.template.is_some()
        && template.index_patterns.iter().any(|p| p == "*")
        && raw_settings.as_ref().is_some_and(|s| s.contains_key(INDEX_HIDDEN))
    {
        errors.push(format!("global composable templates may not specify the setting {INDEX_HIDDEN}"));
    }
    if template.priority.is_some_and(|p| p < 0) {
        errors.push("index template priority must be >= 0".into());
    }
    if let Some(t) = &template.template {
        crate::data_stream_options::validate_template_options(&t.data_stream_options, &mut errors);
    }
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    // the dot-prefix validation module's action filter
    crate::dot_prefix::validate_template_patterns(Some(req), &template.index_patterns);
    let mut template = template;
    if let Some(t) = template.template.as_mut() {
        normalize_template(t)?;
    }
    node.indices_service()?.put_index_template(
        &name,
        create,
        template,
        raw_settings.as_ref(),
        &validate_alias_filter,
        &resolve_date_math,
    )?;
    Ok(Response::json(200, r#"{"acknowledged":true}"#.to_string()))
}

/// RestDeleteComposableIndexTemplateAction: DELETE /_index_template/{name}
pub fn delete_index_template(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let names = split_string_by_comma(&req.param("name").unwrap_or_default());
    let _master_timeout = req.param_as_time("master_timeout")?;
    req.finish_prepare()?;
    if !names.iter().any(|n| !n.is_empty()) {
        return Err(EsException::validation(&["no template names specified".to_string()]));
    }
    node.indices_service()?.delete_index_templates(&names)?;
    Ok(Response::json(200, r#"{"acknowledged":true}"#.to_string()))
}

/// RestGetComposableIndexTemplateAction: GET /_index_template[/{name}] and
/// HEAD /_index_template/{name}
pub fn get_index_template(node: &Node, req: &RestRequest, head: bool) -> Result<Response, EsException> {
    let name = req.param("name");
    let _master_timeout = req.param_as_time("master_timeout")?;
    if name.as_deref().is_some_and(|n| n.contains(',')) {
        return Err(EsException::illegal_argument("template name may not contain ','"));
    }
    let include_defaults = req.param_as_bool("include_defaults", false)?;
    // RestUtils.consumeDeprecatedLocalParameter: validated, no effect (and a
    // deprecation warning)
    req.consume_deprecated_local_parameter()?;
    // hide_registry_installed is put, if absent, as the negation of
    // include_managed_fields, which is read either way
    let include_managed = req.param_as_bool("include_managed_fields", false)?;
    // responseParams: read while rendering
    let hide_registry_installed = req.param("hide_registry_installed");
    let flat_settings = req.param("flat_settings");
    let _settings_filter = req.param("settings_filter");
    req.finish_prepare()?;

    let stored = node.indices_service()?.index_templates();
    let implicit_all = name.is_none();
    let results: Vec<(String, es_codec::smile::SmileValue)> = match &name {
        None => stored,
        Some(n) if is_simple_match_pattern(n) => {
            // a new HashMap filled in the stored map's order
            let matched: Vec<(String, es_codec::smile::SmileValue)> = stored.into_iter().filter(|(k, _)| glob_match(n, k)).collect();
            let keys: Vec<&str> = matched.iter().map(|(k, _)| k.as_str()).collect();
            core_codec_lucene::java_hash::hash_map_order(&keys).into_iter().map(|i| matched[i].clone()).collect()
        }
        Some(n) => match stored.into_iter().find(|(k, _)| k == n) {
            Some(t) => vec![t],
            None => {
                return Err(EsException::new("resource_not_found_exception", format!("index template matching [{n}] not found"), 404))
            }
        },
    };
    let status = if !results.is_empty() || implicit_all { 200 } else { 404 };
    if head {
        return Ok(Response::json(status, String::new()));
    }
    let mut typed = Vec::with_capacity(results.len());
    for (k, v) in &results {
        let t = ComposableIndexTemplate::from_gateway(v);
        t.modelled(k)?;
        typed.push((k, t));
    }
    // response parameters are read with paramAsBoolean while a template
    // that needs them is encoded: a bad value fails that chunk and the
    // HTTP layer drops the connection without a response
    let flat = match flat_settings.as_deref() {
        None => false,
        Some("") => true,
        Some(v) => match parse_boolean(v) {
            Ok(b) => b,
            Err(_) if typed.iter().any(|(_, t)| t.template.as_ref().is_some_and(|t| t.settings.is_some())) => {
                return Ok(Response::close_without_reply())
            }
            Err(_) => false,
        },
    };
    let hide = match hide_registry_installed.as_deref() {
        None => !include_managed,
        Some("") => true,
        Some(v) => match parse_boolean(v) {
            Ok(b) => b,
            Err(_) if typed.iter().any(|(_, t)| t.registry_installed) => return Ok(Response::close_without_reply()),
            Err(_) => false,
        },
    };
    let human = req.human();
    let items: Vec<String> = typed
        .iter()
        .map(|(k, t)| {
            // include_defaults: the default rollover of a lifecycle
            format!(r#"{{"name":{},"index_template":{}}}"#, string(k), index_template_xcontent(t, flat, human, hide, include_defaults))
        })
        .collect();
    Ok(Response::json(status, format!(r#"{{"index_templates":[{}]}}"#, items.join(","))))
}

/// ComposableIndexTemplate.toXContent (API context)
pub(crate) fn index_template_xcontent(
    t: &ComposableIndexTemplate,
    flat: bool,
    human: bool,
    hide_registry_installed: bool,
    rollover: bool,
) -> String {
    let list = |v: &[String]| format!("[{}]", v.iter().map(|s| string(s)).collect::<Vec<_>>().join(","));
    let mut fields = vec![format!(r#""index_patterns":{}"#, list(&t.index_patterns))];
    if let Some(tpl) = &t.template {
        fields.push(format!(r#""template":{}"#, template_xcontent(tpl, flat, rollover)));
    }
    fields.push(format!(r#""composed_of":{}"#, list(&t.composed_of)));
    if let Some(p) = t.priority {
        fields.push(format!(r#""priority":{p}"#));
    }
    if let Some(v) = t.version {
        fields.push(format!(r#""version":{v}"#));
    }
    if let Some(m) = &t.meta {
        fields.push(format!(r#""_meta":{}"#, json_value(m)));
    }
    if let Some(d) = &t.data_stream {
        fields.push(format!(r#""data_stream":{{"hidden":{},"allow_custom_routing":{}}}"#, d.hidden, d.allow_custom_routing));
    }
    if let Some(a) = t.allow_auto_create {
        fields.push(format!(r#""allow_auto_create":{a}"#));
    }
    if let Some(i) = &t.ignore_missing_component_templates {
        fields.push(format!(r#""ignore_missing_component_templates":{}"#, list(i)));
    }
    if let Some(d) = t.deprecated {
        fields.push(format!(r#""deprecated":{d}"#));
    }
    if t.registry_installed && !hide_registry_installed {
        fields.push(r#""registry_installed":true"#.into());
    }
    for (raw, readable, millis) in
        [("created_date_millis", "created_date", t.created_date_millis), ("modified_date_millis", "modified_date", t.modified_date_millis)]
    {
        if let Some(ms) = millis {
            if human {
                fields.push(format!(r#"{}:{}"#, string(readable), string(&format_date_millis(ms))));
            }
            fields.push(format!(r#"{}:{ms}"#, string(raw)));
        }
    }
    format!("{{{}}}", fields.join(","))
}

/// RestDeleteComponentTemplateAction: DELETE /_component_template/{name}
pub fn delete_component_template(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let names = split_string_by_comma(&req.param("name").unwrap_or_default());
    let _master_timeout = req.param_as_time("master_timeout")?;
    req.finish_prepare()?;
    if !names.iter().any(|n| !n.is_empty()) {
        return Err(EsException::validation(&["no component template names specified".to_string()]));
    }
    node.indices_service()?.delete_component_templates(&names, &glob_match)?;
    Ok(Response::json(200, r#"{"acknowledged":true}"#.to_string()))
}

/// RestGetComponentTemplateAction: GET /_component_template[/{name}] and
/// HEAD /_component_template/{name}
pub fn get_component_template(node: &Node, req: &RestRequest, head: bool) -> Result<Response, EsException> {
    let name = req.param("name");
    let _master_timeout = req.param_as_time("master_timeout")?;
    let include_defaults = req.param_as_bool("include_defaults", false)?;
    // RestUtils.consumeDeprecatedLocalParameter: validated, no effect (and a
    // deprecation warning)
    req.consume_deprecated_local_parameter()?;
    // responseParams = Settings.FORMAT_PARAMS: read while rendering
    let flat_settings = req.param("flat_settings");
    let _settings_filter = req.param("settings_filter");
    req.finish_prepare()?;

    let stored = node.indices_service()?.component_templates();
    let implicit_all = name.is_none();
    let results: Vec<(String, es_codec::smile::SmileValue)> = match &name {
        None => stored,
        Some(n) if is_simple_match_pattern(n) => {
            // a new HashMap filled in the stored map's order
            let matched: Vec<(String, es_codec::smile::SmileValue)> = stored.into_iter().filter(|(k, _)| glob_match(n, k)).collect();
            let keys: Vec<&str> = matched.iter().map(|(k, _)| k.as_str()).collect();
            core_codec_lucene::java_hash::hash_map_order(&keys).into_iter().map(|i| matched[i].clone()).collect()
        }
        Some(n) => match stored.into_iter().find(|(k, _)| k == n) {
            Some(t) => vec![t],
            None => {
                return Err(EsException::new(
                    "resource_not_found_exception",
                    format!("component template matching [{n}] not found"),
                    404,
                ))
            }
        },
    };
    let status = if !results.is_empty() || implicit_all { 200 } else { 404 };
    if head {
        return Ok(Response::json(status, String::new()));
    }
    let mut typed = Vec::with_capacity(results.len());
    for (k, v) in &results {
        typed.push((k, ComponentTemplate::from_gateway(v).map_err(|u| u.into_exception(k))?));
    }
    // Settings.toXContent reads flat_settings with paramAsBoolean while a
    // template with settings is encoded; a bad value fails that chunk and
    // the HTTP layer drops the connection without a response
    let flat = match flat_settings.as_deref() {
        None => false,
        Some("") => true,
        Some(v) => match parse_boolean(v) {
            Ok(b) => b,
            Err(_) if typed.iter().any(|(_, t)| t.template.settings.is_some()) => return Ok(Response::close_without_reply()),
            Err(_) => false,
        },
    };
    let human = req.human();
    let items: Vec<String> = typed
        .iter()
        .map(|(k, t)| {
            // include_defaults: the default rollover of a lifecycle
            format!(r#"{{"name":{},"component_template":{}}}"#, string(k), component_template_xcontent(t, flat, human, include_defaults))
        })
        .collect();
    Ok(Response::json(status, format!(r#"{{"component_templates":[{}]}}"#, items.join(","))))
}

/// ComponentTemplate.toXContent (API context)
pub(crate) fn component_template_xcontent(t: &ComponentTemplate, flat: bool, human: bool, rollover: bool) -> String {
    let mut fields = vec![format!(r#""template":{}"#, template_xcontent(&t.template, flat, rollover))];
    if let Some(v) = t.version {
        fields.push(format!(r#""version":{v}"#));
    }
    if let Some(m) = &t.meta {
        fields.push(format!(r#""_meta":{}"#, json_value(m)));
    }
    if let Some(d) = t.deprecated {
        fields.push(format!(r#""deprecated":{d}"#));
    }
    for (raw, readable, millis) in
        [("created_date_millis", "created_date", t.created_date_millis), ("modified_date_millis", "modified_date", t.modified_date_millis)]
    {
        if let Some(ms) = millis {
            if human {
                fields.push(format!(r#"{}:{}"#, string(readable), string(&format_date_millis(ms))));
            }
            fields.push(format!(r#"{}:{ms}"#, string(raw)));
        }
    }
    format!("{{{}}}", fields.join(","))
}

/// Template.toXContent (API context): mappings reduced, printed when not
/// empty; aliases with their filters as maps; the lifecycle with its
/// explicit nulls, and with `rollover` the default rollover configuration;
/// the data stream options with their explicit nulls.
pub fn template_xcontent(t: &Template, flat: bool, rollover: bool) -> String {
    let mut fields = Vec::new();
    if let Some(s) = &t.settings {
        fields.push(format!(r#""settings":{{{}}}"#, to_xcontent_nullable(s.iter().map(|(k, v)| (k, v.as_ref())), flat)));
    }
    if let Some(m) = t.reduced_mappings() {
        fields.push(format!(r#""mappings":{}"#, json_value(&m)));
    }
    if let Some(aliases) = &t.aliases {
        let members: Vec<String> = aliases.iter().map(|(n, a)| alias_xcontent(n, a)).collect();
        fields.push(format!(r#""aliases":{{{}}}"#, members.join(",")));
    }
    if let Some(l) = &t.lifecycle {
        fields.push(format!(r#""lifecycle":{}"#, json_value(&l.to_json(true, rollover))));
    }
    if let Some(o) = es_index::data_stream_options::OptionsTemplate::member_json(&t.data_stream_options, true) {
        fields.push(format!(r#""data_stream_options":{}"#, json_value(&o)));
    }
    format!("{{{}}}", fields.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Result<ComponentTemplate, String> {
        let root = parse_json(json.as_bytes()).unwrap();
        parse_component_template(&root).map_err(|e| {
            let mut out = format!("{}: {}", e.error_type, e.reason);
            let mut cause = e.caused_by.as_deref();
            while let Some(c) = cause {
                out.push_str(&format!(" / {}: {}", c.error_type, c.reason));
                cause = c.caused_by.as_deref();
            }
            out
        })
    }

    #[test]
    fn component_template_bodies_fail_like_elasticsearch() {
        // probed on Elasticsearch 9.6.0
        let cases = [
            (r#"{"template":{"bogus":1}}"#, "x_content_parse_exception: [1:22] [component_template] failed to parse field [template] / x_content_parse_exception: [1:14] [template] unknown field [bogus]"),
            (r#"{"template":{"aliases":[]}}"#, "x_content_parse_exception: [1:24] [component_template] failed to parse field [template] / x_content_parse_exception: [1:24] [template] aliases doesn't support values of type: START_ARRAY"),
            (r#"{"template":{"mappings":null}}"#, "x_content_parse_exception: [1:25] [component_template] failed to parse field [template] / x_content_parse_exception: [1:25] [template] failed to parse field [mappings] / illegal_argument_exception: Unexpected token: VALUE_NULL"),
            (r#"{"template":{}, "version": null}"#, "x_content_parse_exception: [1:28] [component_template] version doesn't support values of type: VALUE_NULL"),
            (r#"{"template":{}, "created_date": "x"}"#, "x_content_parse_exception: [1:17] [component_template] unknown field [created_date] did you mean [created_date_millis]?"),
            (r#"[]"#, "x_content_parse_exception: [1:1] [component_template] Expected START_OBJECT but was: START_ARRAY"),
            (r#"{}"#, "illegal_argument_exception: Required [template]"),
        ];
        for (body, expected) in cases {
            assert_eq!(parse(body).unwrap_err(), expected, "{body}");
        }
    }

    #[test]
    fn odd_alias_values_are_skipped() {
        let t = parse(r#"{"template":{"aliases":{"a1":1}}}"#).unwrap();
        assert_eq!(t.template.aliases, Some(vec![("a1".to_string(), AliasMetadata::default())]));
        let t = parse(r#"{"template":{"aliases":{"a1":{"bogus":1,"routing":"r","filter":{}}}}, "version": "3"}"#).unwrap();
        let a = &t.template.aliases.as_ref().unwrap()[0].1;
        assert_eq!((a.index_routing.as_deref(), a.filter.is_none()), (Some("r"), true));
        assert_eq!(t.version, Some(3));
    }

    #[test]
    fn mappings_are_wrapped_in_hash_order() {
        let wrapped = wrap_mappings_if_necessary(br#"{"properties":{"b":{"type":"long"},"a":{"type":"keyword"}},"dynamic":"strict"}"#.to_vec()).unwrap();
        let v: Value = serde_json::from_slice(&wrapped).unwrap();
        assert_eq!(v.as_object().unwrap().keys().collect::<Vec<_>>(), ["_doc"]);
        let given = br#"{"_doc":{"z":1,"a":2}}"#.to_vec();
        assert_eq!(wrap_mappings_if_necessary(given.clone()).unwrap(), given);
        assert_eq!(wrap_mappings_if_necessary(b"{}".to_vec()).unwrap(), b"{}".to_vec());
    }
}
