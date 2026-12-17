// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/document/RestMultiGetAction.java
//   action/get/MultiGetRequest.java (add, parseDocuments, parseIds, validate)
//   action/get/TransportMultiGetAction.java (executeOnce)
//   action/get/TransportShardMultiGetAction.java (per-item failures)
//   action/get/MultiGetResponse.java (toXContentChunked)
//   search/fetch/subphase/FetchSourceContext.java (parseFromRestRequest)
//   index/SliceIndexing.java (validateUserSliceValue, validateSliceRoutingRequirement)
//   rest/RestRequest.java (contentOrSourceParam)
//
// GET|POST /_mget, /{index}/_mget and /{index}/{_slice}/_mget. The body
// is read token by token as MultiGetRequest reads it, quirks included: a
// value under an unknown name fails, but an array or object under one is
// not skipped, so its contents are read as fields of the item (and the end
// of such an object ends the item). Each item is resolved to one index and
// shard on its own; what fails for one item (a missing index, a version
// conflict) is that item's failure in the response.

use es_data::json::parse_prefix;
use es_index::engine::GetResult;
use es_index::errors::EsException;

use crate::action::Node;
use crate::admin::body_parse_error;
use crate::aliases::{Cursor, Kind};
use crate::documents::{get_result_xcontent, long_value as long_value_of, parse_routing, parse_source_param, resolve_get_target, shard_get, VersionType};
use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::json::string;
use crate::rest::{failure_xcontent, RestRequest};
use crate::search_params::content_or_source_param;

/// FetchSourceContext as far as the request carries it.
#[derive(Clone, Debug, Default, PartialEq)]
struct FetchSource {
    fetch: bool,
    includes: Vec<String>,
    excludes: Vec<String>,
}

impl FetchSource {
    fn of(fetch: bool, includes: Vec<String>, excludes: Vec<String>) -> FetchSource {
        FetchSource { fetch, includes, excludes }
    }

    fn filtered(&self) -> bool {
        !self.includes.is_empty() || !self.excludes.is_empty()
    }

    /// FetchSourceContext.of(fetch, includes, excludes) over a previous
    /// context of the item: the includes replace its includes; its fetch
    /// flag and excludes carry over.
    fn with_includes(prev: Option<FetchSource>, includes: Vec<String>) -> FetchSource {
        let fetch = prev.as_ref().is_none_or(|p| p.fetch);
        FetchSource::of(fetch, includes, prev.map(|p| p.excludes).unwrap_or_default())
    }
}

/// MultiGetRequest.Item
#[derive(Clone, Debug)]
struct Item {
    index: Option<String>,
    id: Option<String>,
    routing: Option<String>,
    routing_from_slice: bool,
    stored_fields: Option<Vec<String>>,
    version: i64,
    version_type: VersionType,
    fetch_source: Option<FetchSource>,
}

/// The request-level defaults items take.
struct Defaults {
    index: Option<String>,
    stored_fields: Option<Vec<String>>,
    fetch_source: Option<FetchSource>,
    routing: Option<String>,
}

fn parsing(loc: (usize, usize), message: impl Into<String>) -> EsException {
    EsException::parsing(loc.0, loc.1, message)
}

/// ElasticsearchParseException
fn parse_exception(message: impl Into<String>) -> EsException {
    EsException::new("parse_exception", message, 400)
}

fn current_name(c: &Cursor) -> Option<String> {
    c.current().and_then(|t| t.text.clone())
}

/// MultiGetRequest.add over the body.
fn parse_body(body: &[u8], d: &Defaults, items: &mut Vec<Item>) -> Result<(), EsException> {
    // no token: Jackson's token location is still its initial 1:0
    if body.iter().all(u8::is_ascii_whitespace) {
        return Err(parsing((1, 0), "unexpected token [null], expected [START_OBJECT]"));
    }
    let root = parse_prefix(body).map_err(body_parse_error)?.0;
    let mut c = Cursor::new(&root);
    let first = c.next().map(|t| t.kind);
    if first != Some(Kind::StartObject) {
        return Err(parsing(c.loc(), format!("unexpected token [{}], expected [START_OBJECT]", first.map_or("null", Kind::name))));
    }
    let mut current: Option<String> = None;
    while let Some(kind) = c.next().map(|t| t.kind) {
        match kind {
            Kind::EndObject => break,
            Kind::FieldName => current = current_name(&c),
            Kind::StartArray => match current.as_deref() {
                Some("docs") => parse_documents(&mut c, d, items)?,
                Some("ids") => parse_ids(&mut c, d, items)?,
                other => {
                    return Err(parsing(c.loc(), format!("unknown key [{}] for a START_ARRAY, expected [docs] or [ids]", other.unwrap_or("null"))))
                }
            },
            other => {
                return Err(parsing(c.loc(), format!("unexpected token [{}], expected [FIELD_NAME] or [START_ARRAY]", other.name())));
            }
        }
    }
    Ok(())
}

/// The strings of an array up to its end, parser.text() on each element.
fn text_list(c: &mut Cursor) -> Result<Vec<String>, EsException> {
    let mut out = Vec::new();
    while let Some(kind) = c.next().map(|t| t.kind) {
        if kind == Kind::EndArray {
            break;
        }
        out.push(c.text()?);
    }
    Ok(out)
}

/// MultiGetRequest.parseDocuments. The current field name lives across
/// the items, as in ES.
fn parse_documents(c: &mut Cursor, d: &Defaults, items: &mut Vec<Item>) -> Result<(), EsException> {
    let mut current: Option<String> = None;
    while let Some(kind) = c.next().map(|t| t.kind) {
        match kind {
            Kind::EndArray => break,
            Kind::StartObject => {}
            _ => return Err(EsException::illegal_argument("docs array element should include an object")),
        }
        let mut item = Item {
            index: d.index.clone(),
            id: None,
            routing: d.routing.clone(),
            routing_from_slice: false,
            stored_fields: None,
            version: -3,
            version_type: VersionType::Internal,
            fetch_source: None,
        };
        let mut slice: Option<String> = None;
        while let Some(kind) = c.next().map(|t| t.kind) {
            let field = current.clone().unwrap_or_default();
            match kind {
                Kind::EndObject => break,
                Kind::FieldName => current = current_name(c),
                k if k.is_value() => match field.as_str() {
                    // rest.action.multi.allow_explicit_index is true by default
                    "_index" => item.index = Some(c.text()?),
                    "_id" => item.id = Some(c.text()?),
                    "routing" => {
                        item.routing = Some(c.text()?);
                        item.routing_from_slice = false;
                    }
                    "_slice" => slice = Some(c.text()?),
                    "fields" => return Err(parsing(c.loc(), "Unsupported field [fields] used, expected [stored_fields] instead")),
                    "stored_fields" => item.stored_fields = Some(vec![c.text()?]),
                    "version" => item.version = long_value(c)?,
                    "version_type" => item.version_type = VersionType::from_string(&c.text()?)?,
                    "_source" => {
                        let prev = item.fetch_source.take();
                        item.fetch_source = Some(if is_boolean_value(c) {
                            let b = c.boolean_value()?;
                            match prev {
                                None => FetchSource::of(b, Vec::new(), Vec::new()),
                                Some(p) => FetchSource::of(b, p.includes, p.excludes),
                            }
                        } else if k == Kind::String {
                            FetchSource::with_includes(prev, vec![c.text()?])
                        } else {
                            return Err(parse_exception(format!("illegal type for _source: [{}]", k.name())));
                        });
                    }
                    other => return Err(parse_exception(format!("failed to parse multi get request. unknown field [{other}]"))),
                },
                Kind::StartArray => match field.as_str() {
                    "fields" => return Err(parsing(c.loc(), "Unsupported field [fields] used, expected [stored_fields] instead")),
                    "stored_fields" => item.stored_fields = Some(text_list(c)?),
                    "_source" => {
                        let includes = text_list(c)?;
                        item.fetch_source = Some(FetchSource::with_includes(item.fetch_source.take(), includes));
                    }
                    // not skipped: the elements are read as values of the field
                    _ => {}
                },
                Kind::StartObject if field == "_source" => {
                    let (includes, excludes) = source_object(c, &mut current)?;
                    let fetch = item.fetch_source.as_ref().is_none_or(|p| p.fetch);
                    item.fetch_source = Some(FetchSource::of(fetch, includes.unwrap_or_default(), excludes.unwrap_or_default()));
                }
                // an object under another name (its fields are read next),
                // the end of an array, a null: nothing
                _ => {}
            }
        }
        if item.stored_fields.is_none() {
            item.stored_fields = d.stored_fields.clone();
        }
        if let Some(slice) = slice {
            if !item.routing_from_slice && item.routing.is_some() {
                return Err(EsException::illegal_argument("[routing] is not allowed together with [_slice]"));
            }
            validate_user_slice_value(&slice)?;
            item.routing = Some(slice);
            item.routing_from_slice = true;
        }
        if item.fetch_source.is_none() {
            item.fetch_source = d.fetch_source.clone();
        }
        items.push(item);
    }
    Ok(())
}

/// parser.longValue(), coercing: a string through Numbers.toLong, a number
/// through Jackson's getLongValue (a float truncated); Jackson's failures
/// wrapped in an x_content_parse_exception located after the token. The
/// message leaves out Jackson's `at [Source: ...]` suffix (DIVERGENCES
/// D-0001).
fn long_value(c: &Cursor) -> Result<i64, EsException> {
    let t = c.current().expect("on a value");
    let raw = t.text.clone().unwrap_or_default();
    let jackson = |kind: &str, message: String| {
        let (line, col) = (t.loc.0, t.loc.1 + raw.chars().count());
        EsException::java("x_content_parse_exception", format!("[{line}:{col}] {message}")).with_cause(EsException::java(kind, message))
    };
    let out_of_range = || format!("Numeric value ({raw}) out of range of long (-9223372036854775808 - 9223372036854775807)");
    match t.kind {
        Kind::String => long_value_of(&t.node.val),
        Kind::Number { int: true } => raw.parse::<i64>().map_err(|_| jackson("input_coercion_exception", out_of_range())),
        Kind::Number { int: false } => {
            let d: f64 = raw.parse().unwrap_or(0.0);
            if d < i64::MIN as f64 || d > i64::MAX as f64 {
                return Err(jackson("input_coercion_exception", out_of_range()));
            }
            Ok(d as i64)
        }
        kind => {
            let token = if kind == Kind::Boolean && raw == "true" { "VALUE_TRUE" } else { "VALUE_FALSE" };
            Err(jackson("json_parse_exception", format!("Current token ({token}) not numeric, can not use numeric value accessors")))
        }
    }
}

/// parser.isBooleanValue(): a boolean, or a string that is "true" or
/// "false"
fn is_boolean_value(c: &Cursor) -> bool {
    c.current().is_some_and(|t| match t.kind {
        Kind::Boolean => true,
        Kind::String => matches!(t.text.as_deref(), Some("true" | "false")),
        _ => false,
    })
}

/// The `_source` object of an item: includes / include and excludes /
/// exclude, each a string or an array of strings. The field names are the
/// current field name of the documents loop too.
fn source_object(c: &mut Cursor, current: &mut Option<String>) -> Result<(Option<Vec<String>>, Option<Vec<String>>), EsException> {
    let mut includes: Option<Vec<String>> = None;
    let mut excludes: Option<Vec<String>> = None;
    let mut to_excludes = false;
    while let Some(kind) = c.next().map(|t| t.kind) {
        match kind {
            Kind::EndObject => break,
            Kind::FieldName => {
                *current = current_name(c);
                match current.as_deref() {
                    Some("includes" | "include") => to_excludes = false,
                    Some("excludes" | "exclude") => to_excludes = true,
                    // "source definition may not contain [...]" is built with
                    // parser.text(), which throws on a field name first
                    _ => return Err(c.text().err().expect("a field name has no text")),
                }
                // the list exists once its field name is seen
                let list = if to_excludes { &mut excludes } else { &mut includes };
                list.get_or_insert_with(Vec::new);
            }
            Kind::StartArray => {
                let values = text_list(c)?;
                let list = if to_excludes { &mut excludes } else { &mut includes };
                list.get_or_insert_with(Vec::new).extend(values);
            }
            k if k.is_value() => {
                let v = c.text()?;
                let list = if to_excludes { &mut excludes } else { &mut includes };
                list.get_or_insert_with(Vec::new).push(v);
            }
            _ => return Err(parse_exception("unexpected token while parsing source settings")),
        }
    }
    Ok((includes, excludes))
}

/// MultiGetRequest.parseIds
fn parse_ids(c: &mut Cursor, d: &Defaults, items: &mut Vec<Item>) -> Result<(), EsException> {
    while let Some(kind) = c.next().map(|t| t.kind) {
        if kind == Kind::EndArray {
            break;
        }
        if !kind.is_value() {
            return Err(EsException::illegal_argument("ids array element should only contain ids"));
        }
        items.push(Item {
            index: d.index.clone(),
            id: Some(c.text()?),
            routing: d.routing.clone(),
            routing_from_slice: false,
            stored_fields: d.stored_fields.clone(),
            version: -3,
            version_type: VersionType::Internal,
            fetch_source: d.fetch_source.clone(),
        });
    }
    Ok(())
}

/// SliceIndexing.validateUserSliceValue
fn validate_user_slice_value(slice: &str) -> Result<(), EsException> {
    const MAX_SLICE_VALUE_LENGTH: usize = 128;
    if slice.is_empty() {
        return Err(EsException::illegal_argument("invalid [_slice] value: value must be non-empty"));
    }
    // String.length(): UTF-16 code units
    let len = slice.encode_utf16().count();
    if len > MAX_SLICE_VALUE_LENGTH {
        return Err(EsException::illegal_argument(format!(
            "invalid [_slice] value [{slice}]: length [{len}] exceeds max [{MAX_SLICE_VALUE_LENGTH}]"
        )));
    }
    if slice == "_all" {
        return Err(EsException::illegal_argument(format!("invalid [_slice] value [{slice}]: value is reserved")));
    }
    // [a-zA-Z0-9](?:[a-zA-Z0-9._:-]*[a-zA-Z0-9])?
    let b = slice.as_bytes();
    let edge = |c: u8| c.is_ascii_alphanumeric();
    let inner = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b':' | b'-');
    let valid = edge(b[0]) && edge(b[b.len() - 1]) && b.iter().all(|&c| inner(c));
    if !valid {
        return Err(EsException::illegal_argument(format!(
            "invalid [_slice] value [{slice}]: only [a-zA-Z0-9._:-] are allowed and max length is [{MAX_SLICE_VALUE_LENGTH}]"
        )));
    }
    Ok(())
}

/// FetchSourceContext.parseFromRestRequest
fn fetch_source_param(req: &RestRequest) -> Result<Option<FetchSource>, EsException> {
    let mut fetch: Option<bool> = None;
    let mut includes: Option<Vec<String>> = None;
    let mut excludes: Option<Vec<String>> = None;
    if let Some(s) = req.param("_source") {
        match parse_source_param(&s) {
            Some(b) => fetch = Some(b),
            None => includes = Some(split_string_by_comma(&s)),
        }
    }
    if let Some(s) = req.param("_source_includes") {
        includes = Some(split_string_by_comma(&s));
    }
    if let Some(s) = req.param("_source_excludes") {
        excludes = Some(split_string_by_comma(&s));
    }
    let exclude_vectors = req.param_as_opt_bool("_source_exclude_vectors")?;
    if exclude_vectors.is_some() || fetch.is_some() || includes.is_some() || excludes.is_some() {
        return Ok(Some(FetchSource::of(fetch.unwrap_or(true), includes.unwrap_or_default(), excludes.unwrap_or_default())));
    }
    Ok(None)
}

/// RestMultiGetAction, then TransportMultiGetAction
pub fn multi_get(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let refresh = req.param_as_bool("refresh", false)?;
    let preference = req.param("preference");
    let realtime = req.param_as_bool("realtime", true)?;
    let force_synthetic = req.param_as_bool("force_synthetic_source", false)?;
    if req.param("fields").is_some() {
        return Err(EsException::illegal_argument(
            "The parameter [fields] is no longer supported, please use [stored_fields] to retrieve stored fields or _source filtering if the field is not stored",
        ));
    }
    let stored_fields = req.param("stored_fields").map(|s| split_string_by_comma(&s));
    let fetch_source = fetch_source_param(req)?;
    // SliceIndexing.parseRoutingOrSliceWithProvenance, slices off
    let routing = parse_routing(req)?;
    // RestRequest.contentOrSourceParam
    if !req.has_content() && !req.has_param("source") {
        return Err(parse_exception("request body or source parameter is required"));
    }
    let body = content_or_source_param(req)?;
    let defaults = Defaults { index: req.param("index"), stored_fields, fetch_source, routing };
    let mut items = Vec::new();
    parse_body(&body, &defaults, &mut items)?;
    req.finish_prepare()?;
    // MultiGetRequest.validate
    let mut errors = Vec::new();
    if items.is_empty() {
        errors.push("no documents to get".to_string());
    }
    for (i, item) in items.iter().enumerate() {
        if item.index.is_none() {
            errors.push(format!("index is missing for doc {i}"));
        }
        if item.id.is_none() {
            errors.push(format!("id is missing for doc {i}"));
        }
    }
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    let unsupported = if preference.as_deref().is_some_and(|p| p.starts_with('_')) {
        Some("[preference] values starting with '_' are not supported yet")
    } else if force_synthetic {
        Some("[force_synthetic_source] is not supported yet")
    } else if items.iter().any(|i| i.stored_fields.is_some()) {
        Some("[stored_fields] is not supported yet")
    } else if items.iter().any(|i| i.fetch_source.as_ref().is_some_and(FetchSource::filtered)) {
        Some("source filtering is not supported yet")
    } else {
        None
    };
    if let Some(msg) = unsupported {
        return Err(EsException::not_supported(msg));
    }
    let docs: Vec<String> = items
        .iter()
        .map(|item| {
            let index = item.index.as_deref().expect("validated");
            let id = item.id.as_deref().expect("validated");
            let fetch = item.fetch_source.as_ref().is_none_or(|f| f.fetch);
            match get_item(node, item, index, id, realtime, refresh) {
                Ok((concrete, found)) => get_result_xcontent(&concrete, id, found.as_ref(), fetch),
                // MultiGetResponse.Failure
                Err((name, e)) => format!(r#"{{"_index":{},"_id":{},{}}}"#, string(&name), string(id), failure_xcontent(&e)),
            }
        })
        .collect();
    Ok(Response::json(200, format!(r#"{{"docs":[{}]}}"#, docs.join(","))))
}

/// One item: TransportMultiGetAction's resolution, then the shard's get.
/// Ok holds the concrete index and the document; Err the index the
/// failure names (the item's own for a resolution failure, the concrete
/// one for a shard failure) and the failure.
fn get_item(
    node: &Node,
    item: &Item,
    index: &str,
    id: &str,
    realtime: bool,
    refresh: bool,
) -> Result<(String, Option<GetResult>), (String, EsException)> {
    let (svc, routing) = resolve_get_target(node, index, item.routing.clone()).map_err(|e| (index.to_string(), e))?;
    // SliceIndexing.validateSliceRoutingRequirement: no index of this node
    // has [index.slice.enabled]
    if item.routing_from_slice {
        let e = EsException::illegal_argument(format!(
            "[_slice] is not allowed when [index.slice.enabled] is false for mget request targeting [{index}]"
        ));
        return Err((index.to_string(), e));
    }
    let concrete = svc.name().to_string();
    let found =
        shard_get(&svc, id, routing.as_deref(), realtime, refresh, item.version, item.version_type).map_err(|e| (concrete.clone(), e))?;
    Ok((concrete, found))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slice_values() {
        assert!(validate_user_slice_value("a").is_ok());
        assert!(validate_user_slice_value("a.b:c-d_e9").is_ok());
        for bad in ["", "_all", "-a", "a-", "a b", "é"] {
            assert!(validate_user_slice_value(bad).is_err(), "{bad}");
        }
        assert!(validate_user_slice_value(&"a".repeat(129)).is_err());
    }

    #[test]
    fn items_and_defaults() {
        let d = Defaults { index: Some("i".into()), stored_fields: None, fetch_source: None, routing: Some("r".into()) };
        let mut items = Vec::new();
        parse_body(br#"{"docs":[{"_id":"1","_source":false},{"_index":"j","_id":2}],"ids":["3"]}"#, &d, &mut items).unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].fetch_source, Some(FetchSource::of(false, vec![], vec![])));
        assert_eq!(items[1].index.as_deref(), Some("j"));
        assert_eq!(items[1].id.as_deref(), Some("2"));
        assert_eq!(items[2].routing.as_deref(), Some("r"));
        // an object under an unknown name: its fields are the item's, and
        // its end ends the item
        let mut items = Vec::new();
        let e = parse_body(br#"{"docs":[{"x":{"_id":"1"},"_index":"k"}]}"#, &d, &mut items).unwrap_err();
        assert_eq!(e.reason, "docs array element should include an object");
    }
}
