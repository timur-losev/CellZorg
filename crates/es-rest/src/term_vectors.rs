// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (a StringFieldType without stored term vectors)
//   rest/action/document/RestTermVectorsAction.java (readURIParameters)
//   rest/action/document/RestMultiTermVectorsAction.java
//   action/termvectors/TermVectorsRequest.java (parseRequest, validate, setSplitShardCountSummary)
//   action/termvectors/MultiTermVectorsRequest.java (add, validate)
//   action/termvectors/TransportTermVectorsAction.java (shards, resolveRequest)
//   action/termvectors/TransportMultiTermVectorsAction.java (executeOnce; RoutingMissingException items)
//   action/termvectors/TransportShardMultiTermsVectorAction.java (shardOperation)
//   action/termvectors/TermVectorsWriter.java, TermVectorsFields.java
//   action/termvectors/TermVectorsResponse.java, MultiTermVectorsResponse.java
//   action/termvectors/TermVectorsFilter.java
//   index/termvectors/TermVectorsService.java
//   index/mapper/SourceValueFetcher.java (toString)
//
// GET|POST /{index}/_termvectors[/{id}] and /[{index}/]_mtermvectors: the
// term vector of a document (its stored term vectors, the fields asked for
// that store none analyzed again from its stored fields or source, or an
// artificial document parsed with the index's mapping), with the field
// and term statistics of the shard's reader. The get never reads the
// translog: a realtime request refreshes the internal reader when the
// document is not in it yet, and the statistics then come from that
// reader.
//
// What ES leaves to its internals is reproduced: the response's fields
// iterate in the order of the HashMap the serialized vectors are read back
// into (TermVectorsFields), _mtermvectors ids in HashSet order after the
// docs, the validation message of the last failing item only, URL
// parameters overriding the body of a single request (its routing always),
// an artificial document's id from a node-wide counter (routing it, and
// read by the get), the values of a field of an artificial document from
// the first Lucene document holding it (the first nested one), and the
// filter's document frequency of a term absent from the index, which is
// whatever the terms enum was left on (see doc_freq_for_filter).
//
// JVM artifacts not carried over: the byte encoding of the vectors between
// the shard and the response (TermVectorsWriter / TermVectorsFields, with
// their "potentially negative" vints); the values it carries are kept as
// they are, statistics missing as None.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Instant;

use core_analysis_lucene::Analyzer;
use core_codec_lucene::indexing_chain::{DocField, InvertToken, InvertValue};
use core_codec_lucene::java_hash::{hash_map_order, JavaHashSet};
use core_codec_lucene::memory_index::{memory_term_vector, MemoryValue};
use core_codec_lucene::priority_queue::PriorityQueue;
use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::stored_fields::StoredValue;
use core_codec_lucene::term_vectors::{TvField, TvTerm};
use es_data::analysis::Resolved;
use es_data::json::{copy_structure, parse_prefix, string, JVal};
use es_data::mapping::{FieldMapping, LeafKind, Mapping, METADATA_FIELDS};
use es_data::document::SeqNos;
use es_index::engine::{EngineError, FoundDoc, Scope};
use es_index::errors::EsException;
use es_index::glob::{glob_match, is_simple_match_pattern};
use es_index::indices::IndexService;
use es_index::version_type::VersionType;

use crate::action::Node;
use crate::admin::body_parse_error;
use crate::aliases::{Cursor, Kind};
use crate::documents::{parse_routing, parse_version, read_block, resolve_get_index, resolve_get_target};
use crate::http::Response;
use crate::rest::{failure_xcontent, RestRequest};
use crate::search_params::content_or_source_param;
use crate::update::Value;

/// Versions.MATCH_ANY
const MATCH_ANY: i64 = -3;
/// Analyzer.getOffsetGap
const OFFSET_GAP: u32 = 1;

/// TermVectorsRequest.randomInt: the ids of artificial documents
static ARTIFICIAL_IDS: AtomicI32 = AtomicI32::new(0);

/// TermVectorsRequest.Flag
#[derive(Clone, Copy, Debug)]
struct Flags {
    positions: bool,
    offsets: bool,
    payloads: bool,
    field_statistics: bool,
    term_statistics: bool,
}

/// TermVectorsRequest.FilterSettings
#[derive(Clone, Debug, Default)]
struct FilterSettings {
    max_num_terms: Option<i32>,
    min_term_freq: Option<i32>,
    max_term_freq: Option<i32>,
    min_doc_freq: Option<i32>,
    max_doc_freq: Option<i32>,
    min_word_length: Option<i32>,
    max_word_length: Option<i32>,
}

/// TermVectorsRequest
#[derive(Clone, Debug)]
struct TvRequest {
    index: Option<String>,
    id: Option<String>,
    /// the artificial document, as copied from the request
    doc: Option<String>,
    routing: Option<String>,
    routing_from_slice: bool,
    version: i64,
    version_type: VersionType,
    preference: Option<String>,
    /// a set (distinct names); None when no field is selected
    selected_fields: Option<Vec<String>>,
    realtime: bool,
    /// a map; None when empty
    per_field_analyzer: Option<Vec<(String, String)>>,
    filter: Option<FilterSettings>,
    flags: Flags,
}

impl TvRequest {
    fn new(index: Option<String>, id: Option<String>) -> TvRequest {
        TvRequest {
            index,
            id,
            doc: None,
            routing: None,
            routing_from_slice: false,
            version: MATCH_ANY,
            version_type: VersionType::Internal,
            preference: None,
            selected_fields: None,
            realtime: true,
            per_field_analyzer: None,
            filter: None,
            flags: Flags { positions: true, offsets: true, payloads: true, field_statistics: true, term_statistics: false },
        }
    }

    /// selectedFields(String...): an empty list selects nothing (null)
    fn select(&mut self, fields: Vec<String>) {
        let mut set: Vec<String> = Vec::new();
        for f in fields {
            if !set.contains(&f) {
                set.push(f);
            }
        }
        self.selected_fields = (!set.is_empty()).then_some(set);
    }

    fn is_selected(&self, field: &str) -> bool {
        self.selected_fields.as_ref().is_none_or(|s| s.iter().any(|f| f == field))
    }

    fn analyzer_for(&self, field: &str) -> Option<&str> {
        self.per_field_analyzer.as_ref()?.iter().find(|(f, _)| f == field).map(|(_, a)| a.as_str())
    }

    /// validate (SingleShardRequest.validateNonNullIndex first)
    fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.index.is_none() {
            errors.push("index is missing".to_string());
        }
        if self.id.is_none() && self.doc.is_none() {
            errors.push("id or doc is missing".to_string());
        }
        errors
    }
}

/// ElasticsearchParseException
fn parse_exception(message: impl Into<String>) -> EsException {
    EsException::new("parse_exception", message, 400)
}

fn current_name(c: &Cursor) -> Option<String> {
    c.current().and_then(|t| t.text.clone())
}

/// parser.text() as JsonXContentParser gives it: a value token's text
/// (Jackson's "null" for a null)
fn text(c: &Cursor) -> Result<String, EsException> {
    match c.kind() {
        Some(Kind::Null) => Ok("null".to_string()),
        _ => c.text(),
    }
}

/// parser.longValue() (numbers coerced, strings parsed)
fn long_value(c: &Cursor) -> Result<i64, EsException> {
    let t = c.current().expect("on a value");
    crate::documents::long_value(&t.node.val)
}

/// parser.intValue() (coerced: a fraction truncated, a string parsed)
pub(crate) fn int_value(c: &Cursor) -> Result<i32, EsException> {
    let t = c.current().expect("on a value");
    let raw = t.text.clone().unwrap_or_default();
    let (line, col) = t.loc;
    let out_of_range = || {
        // reported at the parser's current location: after the number
        let col = col + raw.len();
        let message = format!("Numeric value ({raw}) out of range of int (-2147483648 - 2147483647)");
        EsException::java("x_content_parse_exception", format!("[{line}:{col}] {message}"))
            .with_cause(EsException::java("input_coercion_exception", message))
    };
    match t.kind {
        Kind::Number { int: true } => raw.parse::<i32>().map_err(|_| out_of_range()),
        Kind::Number { int: false } => {
            let d: f64 = raw.parse().unwrap_or(0.0);
            if d < i32::MIN as f64 || d > i32::MAX as f64 {
                return Err(out_of_range());
            }
            Ok(d as i32)
        }
        // AbstractXContentParser.parseInt: Double.parseDouble, range-checked
        Kind::String => crate::documents::int_value(t.node),
        kind => {
            // Jackson's _parseNumericValue, at the parser's current
            // location: after the token
            let width = match kind {
                Kind::Boolean => raw.len(),
                Kind::Null => 4,
                Kind::StartObject | Kind::StartArray => 1,
                _ => 0,
            };
            let col = col + width;
            let token = match kind {
                Kind::Boolean if raw == "true" => "VALUE_TRUE",
                Kind::Boolean => "VALUE_FALSE",
                other => other.name(),
            };
            let message = format!("Current token ({token}) not numeric, can not use numeric value accessors");
            Err(EsException::java("x_content_parse_exception", format!("[{line}:{col}] {message}"))
                .with_cause(EsException::java("json_parse_exception", message)))
        }
    }
}

/// The class parser.map() gives a value, as the per_field_analyzer
/// message names it.
fn java_class(v: &JVal) -> &'static str {
    match v {
        JVal::Bool(_) => "class java.lang.Boolean",
        JVal::Num { raw, is_int: true } => match raw.parse::<i64>() {
            Ok(n) if i32::try_from(n).is_ok() => "class java.lang.Integer",
            Ok(_) => "class java.lang.Long",
            Err(_) => "class java.math.BigInteger",
        },
        JVal::Num { .. } => "class java.lang.Double",
        JVal::Arr(_) => "class java.util.ArrayList",
        JVal::Obj(_) => "class java.util.HashMap",
        JVal::Str(_) => "class java.lang.String",
        JVal::Null => "null",
    }
}

/// readPerFieldAnalyzer(parser.map()): on an object, its entries (HashMap
/// order decides which non-string value is reported); anything else reads
/// as an empty map, consuming nothing.
fn per_field_analyzer(c: &mut Cursor) -> Result<Option<Vec<(String, String)>>, EsException> {
    if c.kind() != Some(Kind::StartObject) {
        return Ok(None);
    }
    let node = c.current().expect("on an object").node;
    c.skip_children();
    let JVal::Obj(entries) = &node.val else { unreachable!("an object token") };
    // parser.map(): a later duplicate key replaces the value in place
    let mut map: Vec<(String, &JVal)> = Vec::new();
    for (k, v) in entries {
        match map.iter_mut().find(|(key, _)| key == k) {
            Some(e) => e.1 = &v.val,
            None => map.push((k.clone(), &v.val)),
        }
    }
    let keys: Vec<&str> = map.iter().map(|(k, _)| k.as_str()).collect();
    let mut out = Vec::new();
    for i in hash_map_order(&keys) {
        let (k, v) = &map[i];
        match v {
            JVal::Str(s) => out.push((k.clone(), s.clone())),
            JVal::Null => {
                return Err(internal_failure(EsException::java(
                    "null_pointer_exception",
                    "Cannot invoke \"Object.getClass()\" because the return value of \"java.util.Map$Entry.getValue()\" is null",
                )))
            }
            other => {
                return Err(parse_exception(format!(
                    "expecting the analyzer at [{k}] to be a String, but found [{}] instead",
                    java_class(other)
                )))
            }
        }
    }
    Ok((!out.is_empty()).then_some(out))
}

/// readFilterSettings: the tokens up to the next END_OBJECT
fn read_filter_settings(c: &mut Cursor) -> Result<FilterSettings, EsException> {
    let mut settings = FilterSettings::default();
    let mut current: Option<String> = None;
    while let Some(kind) = c.next().map(|t| t.kind) {
        match kind {
            Kind::EndObject => break,
            Kind::FieldName => current = current_name(c),
            _ => {
                let Some(name) = current.as_deref() else { continue };
                let slot = match name {
                    "max_num_terms" => &mut settings.max_num_terms,
                    "min_term_freq" => &mut settings.min_term_freq,
                    "max_term_freq" => &mut settings.max_term_freq,
                    "min_doc_freq" => &mut settings.min_doc_freq,
                    "max_doc_freq" => &mut settings.max_doc_freq,
                    "min_word_length" => &mut settings.min_word_length,
                    "max_word_length" => &mut settings.max_word_length,
                    _ => {
                        return Err(parse_exception(format!(
                            "failed to parse term vectors request. the field [{name}] is not valid for filter parameter for term vector request"
                        )))
                    }
                };
                *slot = Some(int_value(c)?);
            }
        }
    }
    Ok(settings)
}

/// TermVectorsRequest.parseRequest: the tokens up to the next END_OBJECT
/// (a body's root object, or an item of _mtermvectors' docs).
fn parse_request(c: &mut Cursor, r: &mut TvRequest) -> Result<(), EsException> {
    let mut current: Option<String> = None;
    let mut fields: Vec<String> = Vec::new();
    // Elasticsearch reads on past the end of the input for ever; this
    // stops there
    while let Some(kind) = c.next().map(|t| t.kind) {
        match kind {
            Kind::EndObject => break,
            Kind::FieldName => {
                current = current_name(c);
                continue;
            }
            _ => {}
        }
        let Some(name) = current.clone() else { continue };
        match name.as_str() {
            "fields" => {
                if kind != Kind::StartArray {
                    return Err(parse_exception("failed to parse term vectors request. field [fields] must be an array"));
                }
                while let Some(k) = c.next().map(|t| t.kind) {
                    if k == Kind::EndArray {
                        break;
                    }
                    fields.push(text(c)?);
                }
            }
            "offsets" => r.flags.offsets = c.boolean_value()?,
            "positions" => r.flags.positions = c.boolean_value()?,
            "payloads" => r.flags.payloads = c.boolean_value()?,
            "term_statistics" | "termStatistics" => r.flags.term_statistics = c.boolean_value()?,
            "field_statistics" | "fieldStatistics" => r.flags.field_statistics = c.boolean_value()?,
            "dfs" => return Err(EsException::illegal_argument("distributed frequencies is not supported anymore for term vectors")),
            "per_field_analyzer" | "perFieldAnalyzer" => r.per_field_analyzer = per_field_analyzer(c)?,
            "filter" => r.filter = Some(read_filter_settings(c)?),
            // the following is important for multi request parsing
            "_index" => r.index = Some(text(c)?),
            "_id" => {
                if r.doc.is_some() {
                    return Err(parse_exception(
                        "failed to parse term vectors request. either [id] or [doc] can be specified, but not both!",
                    ));
                }
                r.id = Some(text(c)?);
            }
            "doc" => {
                if r.id.is_some() {
                    return Err(parse_exception(
                        "failed to parse term vectors request. either [id] or [doc] can be specified, but not both!",
                    ));
                }
                // jsonBuilder().copyCurrentStructure, and a random id for
                // routing the artificial document
                let node = c.current().expect("on a value").node;
                let mut doc = String::new();
                copy_structure(node, &mut doc);
                c.skip_children();
                r.doc = Some(doc);
                r.id = Some(ARTIFICIAL_IDS.fetch_add(1, Ordering::SeqCst).to_string());
            }
            "routing" => {
                if r.routing_from_slice {
                    return Err(EsException::illegal_argument("[routing] is not allowed together with [_slice]"));
                }
                r.routing = Some(text(c)?);
            }
            "_slice" => {
                if !r.routing_from_slice && r.routing.is_some() {
                    return Err(EsException::illegal_argument("[routing] is not allowed together with [_slice]"));
                }
                let slice = text(c)?;
                crate::multi_get::validate_user_slice_value(&slice)?;
                r.routing = Some(slice);
                r.routing_from_slice = true;
            }
            "version" => r.version = long_value(c)?,
            "version_type" => r.version_type = VersionType::from_string(&text(c)?)?,
            other => return Err(parse_exception(format!("failed to parse term vectors request. unknown field [{other}]"))),
        }
    }
    if !fields.is_empty() {
        r.select(fields);
    }
    Ok(())
}

/// Strings.commaDelimitedListToStringArray
fn comma_delimited(s: Option<String>) -> Vec<String> {
    match s {
        None => Vec::new(),
        Some(s) if s.is_empty() => Vec::new(),
        Some(s) => s.split(',').map(str::to_string).collect(),
    }
}

/// String.replaceAll("\\s", "")
fn strip_whitespace(s: &str) -> String {
    s.chars().filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r')).collect()
}

/// RestTermVectorsAction.readURIParameters
fn read_uri_parameters(r: &mut TvRequest, req: &RestRequest) -> Result<(), EsException> {
    // addFieldStringsFromParameter: the body's fields and the parameter's
    // (whitespace removed from those not already selected)
    if let Some(fields) = req.param("fields") {
        let mut selected = r.selected_fields.clone().unwrap_or_default();
        for field in comma_delimited(Some(fields)) {
            if !selected.contains(&field) {
                let field = strip_whitespace(&field);
                if !selected.contains(&field) {
                    selected.push(field);
                }
            }
        }
        r.select(selected);
    }
    r.flags.offsets = req.param_as_bool("offsets", r.flags.offsets)?;
    r.flags.positions = req.param_as_bool("positions", r.flags.positions)?;
    r.flags.payloads = req.param_as_bool("payloads", r.flags.payloads)?;
    // SliceIndexing.parseRoutingOrSliceWithProvenance: set whether given
    // or not
    r.routing = parse_routing(req)?;
    r.routing_from_slice = false;
    r.realtime = req.param_as_bool("realtime", r.realtime)?;
    let version = parse_version(req)?;
    if version != MATCH_ANY {
        r.version = version;
    }
    if let Some(v) = req.param("version_type") {
        r.version_type = VersionType::from_string(&v)?;
    }
    r.preference = req.param("preference");
    r.flags.term_statistics = req.param_as_bool("termStatistics", r.flags.term_statistics)?;
    r.flags.term_statistics = req.param_as_bool("term_statistics", r.flags.term_statistics)?;
    r.flags.field_statistics = req.param_as_bool("fieldStatistics", r.flags.field_statistics)?;
    r.flags.field_statistics = req.param_as_bool("field_statistics", r.flags.field_statistics)?;
    Ok(())
}

/// The body as a token cursor's root (an empty body is none).
fn parse_body(req: &RestRequest) -> Result<Option<es_data::json::Node>, EsException> {
    if !req.has_content() && !req.has_param("source") {
        return Ok(None);
    }
    let body = content_or_source_param(req)?;
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    Ok(Some(parse_prefix(&body).map_err(body_parse_error)?.0))
}

/// "[preference] values starting with '_'": shard copy selection this
/// node does not model
fn check_preference(preference: Option<&str>) -> Result<(), EsException> {
    if preference.is_some_and(|p| p.starts_with('_')) {
        return Err(EsException::not_supported("[preference] values starting with '_' are not supported yet"));
    }
    Ok(())
}

/// RestTermVectorsAction, then TransportTermVectorsAction
pub fn term_vectors(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let mut r = TvRequest::new(req.param("index"), req.param("id"));
    if let Some(root) = parse_body(req)? {
        parse_request(&mut Cursor::new(&root), &mut r)?;
    }
    read_uri_parameters(&mut r, req)?;
    req.finish_prepare()?;
    let errors = r.validate();
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    check_preference(r.preference.as_deref())?;
    let index = r.index.clone().expect("validated");
    let (svc, routing) = resolve_get_target(node, &index, r.routing.clone())?;
    r.routing = routing;
    slice_requirement(&svc, &r, &index, "term vectors request")?;
    // shards(): an artificial document without routing goes to the first
    // shard (OperationRouting.searchShards, sorted by shard id)
    let shard = match (&r.doc, &r.routing) {
        (Some(_), None) => {
            // TermVectorsRequest.setSplitShardCountSummary then runs
            // IndexRouting.getShard over the counter's id: a required
            // _routing refuses the artificial document
            svc.check_routing_required(r.id.as_deref().expect("assigned"), None)?;
            0
        }
        _ => svc.id_shard(r.id.as_deref().expect("validated"), r.routing.as_deref())?,
    };
    let body = shard_term_vectors(&svc, shard, &r)?;
    Ok(Response::json(200, body))
}

/// SliceIndexing.validateSliceRoutingRequirement, for an index that is not
/// slice-enabled; the term vectors of a slice-enabled index are not served
/// yet.
fn slice_requirement(svc: &IndexService, r: &TvRequest, index: &str, what: &str) -> Result<(), EsException> {
    if svc.mapping().slice_enabled {
        return Err(EsException::not_supported("term vectors of a slice-enabled index are not supported yet"));
    }
    if r.routing_from_slice {
        return Err(EsException::illegal_argument(format!(
            "[_slice] is not allowed when [index.slice.enabled] is false for {what} targeting [{index}]"
        )));
    }
    Ok(())
}

/// RestMultiTermVectorsAction, then TransportMultiTermVectorsAction
pub fn multi_term_vectors(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let mut template = TvRequest::new(req.param("index"), None);
    read_uri_parameters(&mut template, req)?;
    let mut ids = JavaHashSet::new();
    for id in comma_delimited(req.param("ids")) {
        ids.insert(&strip_whitespace(&id));
    }
    let mut requests: Vec<TvRequest> = Vec::new();
    // MultiTermVectorsRequest.add(template, parser)
    if let Some(root) = parse_body(req)? {
        let mut c = Cursor::new(&root);
        let mut current: Option<String> = None;
        while let Some(kind) = c.next().map(|t| t.kind) {
            match kind {
                Kind::EndObject => break,
                Kind::FieldName => current = current_name(&c),
                Kind::StartArray => match current.as_deref() {
                    Some("docs") => {
                        while let Some(k) = c.next().map(|t| t.kind) {
                            if k == Kind::EndArray {
                                break;
                            }
                            if k != Kind::StartObject {
                                return Err(EsException::illegal_argument("docs array element should include an object"));
                            }
                            let mut item = template.clone();
                            parse_request(&mut c, &mut item)?;
                            requests.push(item);
                        }
                    }
                    Some("ids") => {
                        while let Some(k) = c.next().map(|t| t.kind) {
                            if k == Kind::EndArray {
                                break;
                            }
                            if !k.is_value() {
                                return Err(EsException::illegal_argument("ids array element should only contain ids"));
                            }
                            ids.insert(&text(&c)?);
                        }
                    }
                    other => {
                        return Err(parse_exception(format!("no parameter named [{}] and type ARRAY", other.unwrap_or("null"))));
                    }
                },
                Kind::StartObject if current.is_some() => {
                    if current.as_deref() == Some("parameters") {
                        parse_request(&mut c, &mut template)?;
                    } else {
                        return Err(parse_exception(format!(
                            "no parameter named [{}] and type OBJECT",
                            current.as_deref().unwrap_or_default()
                        )));
                    }
                }
                _ => {
                    if let Some(name) = &current {
                        return Err(parse_exception(format!("_mtermvectors: Parameter [{name}] not supported")));
                    }
                }
            }
        }
    }
    for id in ids.iter() {
        let mut item = template.clone();
        item.id = Some(id.to_string());
        requests.push(item);
    }
    req.finish_prepare()?;
    // MultiTermVectorsRequest.validate: addValidationError(message, the
    // item's exception) carries on from the item's errors, so only the last
    // failing item's remain
    if requests.is_empty() {
        return Err(EsException::validation(&["multi term vectors: no documents requested".to_string()]));
    }
    let mut errors: Vec<String> = Vec::new();
    for (i, r) in requests.iter().enumerate() {
        let item = r.validate();
        if !item.is_empty() {
            errors = item;
            errors.push(format!("at multi term vectors for doc {i}"));
        }
    }
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    check_preference(template.preference.as_deref())?;
    let docs: Vec<String> = requests
        .iter_mut()
        .map(|r| {
            let index = r.index.clone().expect("validated");
            let id = r.id.clone().expect("validated");
            match multi_item(node, r, &index, &id) {
                Ok(body) => body,
                // MultiTermVectorsResponse.Failure
                Err((name, e)) => format!(r#"{{"_index":{},"_id":{},{}}}"#, string(&name), string(&id), failure_xcontent(&e)),
            }
        })
        .collect();
    Ok(Response::json(200, format!(r#"{{"docs":[{}]}}"#, docs.join(","))))
}

/// One item: TransportMultiTermVectorsAction's resolution (failures name
/// the item's index), then the shard request (failures name the concrete
/// index).
fn multi_item(node: &Node, r: &mut TvRequest, index: &str, id: &str) -> Result<String, (String, EsException)> {
    // resolveIndexRouting before concreteSingleIndex (an alias of several
    // indices fails there first)
    if let Ok(project) = crate::resolver::Project::from_node(node) {
        r.routing = crate::resolver::resolve_index_routing(&project, r.routing.clone(), index).map_err(|e| (index.to_string(), e))?;
    }
    let (svc, routing) = resolve_get_index(node, index, r.routing.clone()).map_err(|e| (index.to_string(), e))?;
    r.routing = routing;
    slice_requirement(&svc, r, index, "mtermvectors request").map_err(|e| (index.to_string(), e))?;
    let concrete = svc.name().to_string();
    // OperationRouting.shardId: a RoutingMissingException names the
    // concrete index (an artificial document's counter id included)
    svc.check_routing_required(id, r.routing.as_deref()).map_err(|e| (concrete.clone(), e))?;
    let shard = svc.id_shard(id, r.routing.as_deref()).map_err(|e| (index.to_string(), e))?;
    read_block(&svc).map_err(|e| (concrete.clone(), e))?;
    shard_term_vectors(&svc, shard, r).map_err(|e| (concrete, e))
}

/// ElasticsearchException("failed to execute term vector request", cause)
fn internal_failure(cause: EsException) -> EsException {
    EsException::new("exception", "failed to execute term vector request", 500).with_cause(cause)
}

/// A field of the term vectors the response is written from.
struct Vector {
    field: TvField,
}

/// TermVectorsService.getTermVectors on the shard, as the response's JSON.
fn shard_term_vectors(svc: &IndexService, shard: u32, request: &TvRequest) -> Result<String, EsException> {
    let start = Instant::now();
    // field usage: the searchers the get and the statistics take are the
    // shard's wrapped (tracked) ones
    let _field_usage = crate::field_usage::track(vec![svc.shard_metrics(shard).ok()]);
    crate::field_usage::enter(0);
    let found = shard_vectors(svc, shard, request)?;
    let ShardVectors { r, mut reader, vectors, exists, version } = found;
    let index = svc.name().to_string();
    let id = r.id.clone().expect("validated");
    let mut b = format!(r#"{{"_index":{}"#, string(&index));
    if r.doc.is_none() {
        b.push_str(&format!(r#","_id":{}"#, string(&id)));
    }
    if let (Some(vectors), true) = (&vectors, exists) {
        // TermVectorsWriter: each field's top-level terms, their sum of
        // term frequencies (field statistics) and each term's total
        // frequency (term statistics)
        use core_codec_lucene::reader_calls::{has_terms, ReaderCall};
        for field in vectors.keys().filter(|f| reader.leaves.iter().any(|l| has_terms(&l.seg, f))) {
            crate::field_usage::calls(&[ReaderCall::Terms(field.clone())]);
            if r.flags.field_statistics || r.flags.term_statistics {
                crate::field_usage::calls(&[ReaderCall::TermFrequencies(field.clone())]);
            }
        }
    }
    let body = match (&vectors, exists) {
        (Some(vectors), true) => Some(write_fields(&mut reader, vectors, &r)?),
        (None, true) => Some("{}".to_string()),
        _ => None,
    };
    b.push_str(&format!(r#","_version":{version},"found":{exists},"took":{}"#, start.elapsed().as_millis()));
    if let Some(body) = body {
        b.push_str(&format!(r#","term_vectors":{body}"#));
    }
    b.push('}');
    Ok(b)
}

/// What the shard finds for a request: the request with its field
/// patterns expanded, the reader whose statistics a response reports, and
/// the document's term vectors (None when it has none, or does not exist).
struct ShardVectors {
    r: TvRequest,
    reader: IndexReader,
    vectors: Option<BTreeMap<String, Vector>>,
    exists: bool,
    version: i64,
}

/// TermVectorsService.getTermVectors on the shard.
fn shard_vectors(svc: &IndexService, shard: u32, request: &TvRequest) -> Result<ShardVectors, EsException> {
    // a percolator query's more_like_this, parsed while its document is
    // written to this shard, whose lock this thread holds
    if svc.shard_held_here(shard) {
        return Err(EsException::not_supported(format!(
            "a percolator query that reads term vectors from the shard [{}][{shard}] it is indexed into is not supported yet",
            svc.name()
        )));
    }
    let mapping = svc.mapping();
    let mut r = request.clone();
    // handle potential wildcards in fields
    if let Some(selected) = &r.selected_fields {
        r.selected_fields = Some(handle_field_wildcards(&mapping, selected));
    }
    let id = r.id.clone().expect("validated");
    let from_engine = |e: EngineError| EsException::from_engine(e, svc.name(), svc.uuid(), shard);
    // the get, and the reader whose statistics are reported: the one the
    // document was found in, else the external one
    let (found, mut reader) = {
        let mut guard = svc.shard(shard)?;
        let found = guard.engine.get_for_term_vectors(&id, r.realtime).map_err(from_engine)?;
        if let Some(f) = &found {
            if r.version_type.is_version_conflict_for_reads(f.get.version, r.version) {
                let reason =
                    format!("[{id}]: version conflict, {}", r.version_type.explain_conflict_for_reads(f.get.version, r.version));
                return Err(from_engine(EngineError::VersionConflict { reason }));
            }
        }
        let scope = found.as_ref().map_or(Scope::External, |f| f.scope);
        let reader = guard.engine.open_reader(scope).map_err(|e| EsException::internal(e.to_string()))?;
        (found, reader)
    };
    let mut version = 0i64;
    let exists;
    let vectors: Option<BTreeMap<String, Vector>> = if let Some(doc) = &r.doc {
        exists = true;
        Some(generate_from_doc(&mapping, &r, doc)?)
    } else if let Some(f) = &found {
        let stored = stored_term_vectors(&mut reader, f)?;
        // the get's id lookup, then the document's term vectors of each field
        {
            use core_codec_lucene::reader_calls::ReaderCall;
            crate::field_usage::calls(&[ReaderCall::Terms("_id".into()), ReaderCall::Postings { field: "_id".into(), flags: 0 }]);
        }
        for field in stored.iter().flat_map(|s| s.keys()) {
            crate::field_usage::term_vectors(field);
        }
        let mut selected = r.selected_fields.clone();
        // generate term vectors for the fields whose analyzer is overridden
        if selected.is_none() && r.per_field_analyzer.is_some() {
            let Some(stored) = &stored else {
                return Err(internal_failure(EsException::java(
                    "null_pointer_exception",
                    "Cannot invoke \"org.apache.lucene.index.Fields.iterator()\" because \"fieldsObject\" is null",
                )));
            };
            selected = Some(stored.keys().filter(|f| r.analyzer_for(f).is_some()).cloned().collect());
        }
        version = f.get.version;
        exists = true;
        match selected {
            Some(selected) => add_generated(&mapping, f, stored, &r, &selected)?,
            None => stored,
        }
    } else {
        exists = false;
        None
    };
    Ok(ShardVectors { r, reader, vectors, exists, version })
}

/// A more_like_this item as its term vectors request
/// (MoreLikeThisQueryBuilder.Item.toTermVectorsRequest): no positions,
/// offsets, payloads or statistics.
pub(crate) struct MltTermVectorsItem {
    pub index: String,
    /// the document's id; for an artificial document, the id its request
    /// gives it (set by `mlt_term_vectors`)
    pub id: Option<String>,
    /// an artificial document, as written in the query
    pub doc: Option<String>,
    pub fields: Option<Vec<String>>,
    pub per_field_analyzer: Option<Vec<(String, String)>>,
    pub routing: Option<String>,
    pub version: i64,
    pub version_type: VersionType,
}

/// MoreLikeThisQueryBuilder.fetchResponse and getFieldsFor: the term
/// vectors of each item that exists, per field its terms with their
/// frequency in the document, the items run as a multi term vectors
/// request does. A failing item is left out, unless its document needs a
/// routing it was not given (or a slice): that fails the query.
pub(crate) fn mlt_term_vectors(
    node: &Node,
    items: &mut [MltTermVectorsItem],
) -> Result<Vec<core_codec_lucene::more_like_this::VectorFields>, EsException> {
    let mut out = Vec::new();
    for item in items.iter_mut() {
        let mut r = TvRequest::new(Some(item.index.clone()), item.id.clone());
        r.select(item.fields.clone().unwrap_or_default());
        r.routing = item.routing.clone();
        r.version = item.version;
        r.version_type = item.version_type;
        r.per_field_analyzer = item.per_field_analyzer.clone();
        r.flags = Flags { positions: false, offsets: false, payloads: false, field_statistics: false, term_statistics: false };
        if let Some(doc) = &item.doc {
            // TermVectorsRequest.doc(doc, generateRandomId = true): the
            // item takes the request's id
            r.doc = Some(doc.clone());
            r.id = Some(ARTIFICIAL_IDS.fetch_add(1, Ordering::SeqCst).to_string());
            item.id = r.id.clone();
        }
        let id = r.id.clone().expect("an id or a document");
        match mlt_item(node, &mut r, &item.index, &id) {
            Ok(Some(fields)) => out.push(fields),
            Ok(None) => {}
            // checkRoutingMissingException
            Err(e) if matches!(e.error_type.as_str(), "routing_missing_exception" | "slice_missing_exception") => return Err(e),
            // a shard this node cannot read here (held by this thread):
            // not a failure Elasticsearch has, so not one to leave out
            Err(e) if e.error_type == "feature_not_supported" => return Err(e),
            Err(_) => {}
        }
    }
    Ok(out)
}

/// One item of a more_like_this query: `multi_item`'s resolution, then the
/// shard's term vectors as fields and terms.
fn mlt_item(
    node: &Node,
    r: &mut TvRequest,
    index: &str,
    id: &str,
) -> Result<Option<core_codec_lucene::more_like_this::VectorFields>, EsException> {
    if let Ok(project) = crate::resolver::Project::from_node(node) {
        r.routing = crate::resolver::resolve_index_routing(&project, r.routing.clone(), index)?;
    }
    let (svc, routing) = resolve_get_index(node, index, r.routing.clone())?;
    r.routing = routing;
    slice_requirement(&svc, r, index, "mtermvectors request")?;
    svc.check_routing_required(id, r.routing.as_deref())?;
    let shard = svc.id_shard(id, r.routing.as_deref())?;
    read_block(&svc)?;
    let found = shard_vectors(&svc, shard, r)?;
    if !found.exists {
        return Ok(None);
    }
    let fields = found
        .vectors
        .unwrap_or_default()
        .into_iter()
        .map(|(name, v)| {
            let terms = v.field.terms.iter().map(|t| (String::from_utf8_lossy(&t.term).into_owned(), t.freq as i64)).collect();
            (name, terms)
        })
        .collect();
    Ok(Some(fields))
}

/// handleFieldWildcards: each pattern names the field types it matches
/// (metadata fields included); a name matching none is kept unless it is
/// a pattern.
fn handle_field_wildcards(mapping: &Mapping, selected: &[String]) -> Vec<String> {
    let mut names: Vec<&str> = crate::fetch_fields::mapped_fields(mapping).into_iter().map(|(f, _)| f.full_path.as_str()).collect();
    names.extend(METADATA_FIELDS.iter().copied());
    let mut out: Vec<String> = Vec::new();
    let mut add = |f: &str| {
        if !out.iter().any(|o| o == f) {
            out.push(f.to_string());
        }
    };
    for pattern in selected {
        let expanded: Vec<&str> = if is_simple_match_pattern(pattern) {
            names.iter().copied().filter(|n| glob_match(pattern, n)).collect()
        } else {
            names.iter().copied().filter(|n| n == pattern).collect()
        };
        if expanded.is_empty() {
            if !is_simple_match_pattern(pattern) {
                add(pattern);
            }
        } else {
            expanded.into_iter().for_each(&mut add);
        }
    }
    out
}

/// What the term vectors service needs of a field type.
struct TvFieldType<'m> {
    /// isValidField: a string field type with terms (not _nested_path)
    valid: bool,
    /// its TextSearchInfo stores term vectors
    stores_term_vectors: bool,
    /// the index analyzer and its position increment and offset gaps
    analyzer: Analyzer,
    position_increment_gap: u32,
    offset_gap: u32,
    /// the mapper (None for a metadata field) and where its source values are
    mapper: Option<(&'m FieldMapping, &'m str)>,
}

/// mapperService.fieldType(name) for this service: the mapped string
/// fields (multi-fields included) and the _routing and _ignored metadata
/// fields; other names are no field type it can use.
fn field_type<'m>(mapping: &'m Mapping, field: &str) -> Option<TvFieldType<'m>> {
    if field == "_routing" || field == "_ignored" {
        // indexAnalyzer's default for a field without one: KEYWORD_ANALYZER
        return Some(TvFieldType {
            valid: true,
            stores_term_vectors: false,
            analyzer: Analyzer::Keyword,
            position_increment_gap: 0,
            offset_gap: OFFSET_GAP,
            mapper: None,
        });
    }
    let (fm, source_path) = crate::fetch_fields::mapped_fields(mapping).into_iter().find(|(f, _)| f.full_path == field)?;
    let index_analyzer = || fm.index_analyzer(&mapping.analysis);
    Some(match &fm.kind {
        LeafKind::Text { position_increment_gap, term_vector, .. } => TvFieldType {
            valid: fm.index,
            stores_term_vectors: *term_vector != "no",
            analyzer: index_analyzer().analyzer.clone(),
            position_increment_gap: *position_increment_gap,
            offset_gap: index_analyzer().offset_gap.max(0) as u32,
            mapper: Some((fm, source_path)),
        },
        // SearchAsYouTypeFieldType: the root's term vectors (the
        // analyzer's own gap)
        LeafKind::SearchAsYouType { term_vector, .. } => TvFieldType {
            valid: fm.index,
            stores_term_vectors: *term_vector != "no",
            analyzer: index_analyzer().analyzer.clone(),
            position_increment_gap: index_analyzer().position_increment_gap.max(0) as u32,
            offset_gap: index_analyzer().offset_gap.max(0) as u32,
            mapper: Some((fm, source_path)),
        },
        // MatchOnlyTextFieldType: a StringFieldType that stores no term
        // vectors, so they are generated from _source with its index
        // analyzer (the analyzer's own gap: no position_increment_gap
        // parameter is configurable)
        LeafKind::MatchOnlyText => TvFieldType {
            valid: fm.index,
            stores_term_vectors: false,
            analyzer: index_analyzer().analyzer.clone(),
            position_increment_gap: index_analyzer().position_increment_gap.max(0) as u32,
            offset_gap: index_analyzer().offset_gap.max(0) as u32,
            mapper: Some((fm, source_path)),
        },
        // the field's normalizer (KeywordFieldMapper.indexAnalyzers), or
        // Lucene.KEYWORD_ANALYZER: a NamedAnalyzer keeping KeywordAnalyzer's
        // gap
        LeafKind::Keyword { normalizer, .. } => match mapping.analysis.keyword_normalizer(normalizer.as_deref()) {
            Some(n) => TvFieldType {
                valid: fm.index,
                stores_term_vectors: false,
                analyzer: n.analyzer.clone(),
                position_increment_gap: n.position_increment_gap.max(0) as u32,
                offset_gap: n.offset_gap.max(0) as u32,
                mapper: Some((fm, source_path)),
            },
            None => TvFieldType {
                valid: fm.index,
                stores_term_vectors: false,
                analyzer: Analyzer::Keyword,
                position_increment_gap: 0,
                offset_gap: OFFSET_GAP,
                mapper: Some((fm, source_path)),
            },
        },
        _ => TvFieldType {
            valid: false,
            stores_term_vectors: false,
            analyzer: Analyzer::Keyword,
            position_increment_gap: 0,
            offset_gap: OFFSET_GAP,
            mapper: Some((fm, source_path)),
        },
    })
}

/// The stored term vectors of the found document, by field name (None
/// when it has none: Lucene's TermVectors.get gives null).
fn stored_term_vectors(reader: &mut IndexReader, found: &FoundDoc) -> Result<Option<BTreeMap<String, Vector>>, EsException> {
    let internal = |e: core_codec_lucene::reader::BoxErr| EsException::internal(e.to_string());
    let Some(leaf) = reader.leaves.iter().find(|l| l.seg.seg_name == found.segment) else {
        return Err(EsException::internal(format!("segment [{}] is not in the reader", found.segment)));
    };
    let Some(view) = leaf.seg.term_vectors_view().map_err(internal)? else {
        return Ok(None);
    };
    let doc = view.docs.get(found.doc as usize).cloned().unwrap_or_default();
    if doc.is_empty() {
        return Ok(None);
    }
    let mut out = BTreeMap::new();
    for field in doc {
        let name = leaf.seg.fields.iter().find(|f| f.number == field.number).map(|f| f.name.clone()).unwrap_or_default();
        out.insert(name, Vector { field });
    }
    Ok(Some(out))
}

/// getAnalyzerAtField: the per-field analyzer asked for (IndexAnalyzers:
/// the analyzers of the index, with their gaps), else the field's index
/// analyzer. A name the index has no analyzer for is null, which
/// MemoryIndex.addField refuses.
fn analyzer_at_field(
    mapping: &Mapping,
    r: &TvRequest,
    field: &str,
    ft: &TvFieldType,
) -> Result<(Analyzer, u32, u32), EsException> {
    let Some(name) = r.analyzer_for(field) else {
        return Ok((ft.analyzer.clone(), ft.position_increment_gap, ft.offset_gap));
    };
    match mapping.analysis.get(name) {
        Resolved::Found(a) => {
            Ok((a.analyzer.clone(), a.position_increment_gap.max(0) as u32, a.offset_gap.max(0) as u32))
        }
        Resolved::NotSupported(e) => Err(EsException::not_supported(e.reason())),
        Resolved::Missing => Err(internal_failure(EsException::illegal_argument("analyzer must not be null"))),
    }
}

/// generateTermVectors: a MemoryIndex document of the values, each field
/// analyzed with its analyzer; its term vectors.
fn memory_vectors(
    mapping: &Mapping,
    r: &TvRequest,
    values: Vec<(String, Vec<String>)>,
) -> Result<BTreeMap<String, Vector>, EsException> {
    let mut out = BTreeMap::new();
    for (field, texts) in values {
        let Some(ft) = field_type(mapping, &field) else { continue };
        let (analyzer, gap, offset_gap) = analyzer_at_field(mapping, r, &field, &ft)?;
        let analyzed: Vec<MemoryValue> = texts
            .iter()
            .map(|t| {
                let a = analyzer.analyze(t);
                MemoryValue {
                    tokens: a
                        .tokens
                        .into_iter()
                        .map(|t| InvertToken {
                            term: t.term.into_bytes(),
                            position_increment: t.position_increment,
                            start_offset: t.start_offset,
                            end_offset: t.end_offset,
                            payload: None,
                        })
                        .collect(),
                    final_offset: a.final_offset,
                }
            })
            .collect();
        if let Some(field_vector) = memory_term_vector(&analyzed, gap, offset_gap, r.flags.offsets) {
            out.insert(field, Vector { field: field_vector });
        }
    }
    Ok(out)
}

/// addGeneratedTermVectors: the selected string fields that store no term
/// vectors (or whose analyzer is overridden), analyzed from the document's
/// stored fields, else its source; merged over the stored ones.
fn add_generated(
    mapping: &Mapping,
    found: &FoundDoc,
    stored: Option<BTreeMap<String, Vector>>,
    r: &TvRequest,
    selected: &[String],
) -> Result<Option<BTreeMap<String, Vector>>, EsException> {
    let mut valid: Vec<&str> = Vec::new();
    for field in selected {
        let Some(ft) = field_type(mapping, field) else { continue };
        if !ft.valid {
            continue;
        }
        // already retrieved, only if the analyzer hasn't been overridden
        if ft.stores_term_vectors && r.analyzer_for(field).is_none() {
            continue;
        }
        valid.push(field);
    }
    if valid.is_empty() {
        return Ok(stored);
    }
    // the get's fields: stored values, _routing and _ignored
    let mut values: Vec<(String, Vec<String>)> = Vec::new();
    let mut from_source: Vec<(&str, &str)> = Vec::new();
    for field in &valid {
        let got: Vec<String> = match *field {
            "_routing" => found.get.routing.iter().cloned().collect(),
            "_ignored" => found.get.ignored.clone(),
            name => found.get.stored.iter().filter(|(n, _)| n == name).map(|(_, v)| stored_text(v)).collect(),
        };
        let is_stored = match *field {
            "_routing" | "_ignored" => !got.is_empty(),
            name => field_type(mapping, name).and_then(|ft| ft.mapper).is_some_and(|(fm, _)| fm.store),
        };
        if is_stored {
            if !got.is_empty() {
                values.push((field.to_string(), got));
            }
        } else if let Some((_, path)) = field_type(mapping, field).and_then(|ft| ft.mapper) {
            from_source.push((field, path));
        }
    }
    if !from_source.is_empty() && !found.get.source.is_empty() {
        let root = es_data::json::parse(&found.get.source).map_err(|e| EsException::internal(e.message))?;
        let source = crate::update::from_node(&root, false);
        for (field, path) in from_source {
            let v = source_values(&source, path);
            if !v.is_empty() {
                values.push((field.to_string(), v));
            }
        }
    }
    let generated = memory_vectors(mapping, r, values)?;
    // mergeFields: the generated fields, then the stored ones not generated
    let mut merged = generated;
    for (name, v) in stored.unwrap_or_default() {
        merged.entry(name).or_insert(v);
    }
    Ok(Some(merged))
}

/// A stored value as GetResult's field values hold it, as a string.
fn stored_text(v: &StoredValue) -> String {
    match v {
        StoredValue::Str(s) => s.clone(),
        StoredValue::Binary(b) => String::from_utf8_lossy(b).into_owned(),
        StoredValue::Int(i) => i.to_string(),
        StoredValue::Long(l) => l.to_string(),
        StoredValue::Float(f) => es_data::java_fmt::java_float(*f),
        StoredValue::Double(d) => crate::fetch_fields::java_to_string(&Value::Double(*d)),
    }
}

/// SourceValueFetcher.toString(sourcePaths).fetchValues: the value at the
/// path, lists unwrapped breadth first, each value's toString.
pub(crate) fn source_values(source: &Value, path: &str) -> Vec<String> {
    let Some(found) = crate::fetch_fields::extract_value(path, source, None) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut queue = std::collections::VecDeque::from([found]);
    while let Some(v) = queue.pop_front() {
        match v {
            Value::List(items) => queue.extend(items),
            Value::Null => {}
            other => out.push(crate::fetch_fields::java_to_string(&other)),
        }
    }
    out
}

/// generateTermVectorsFromDoc: the artificial document parsed with the
/// index's mapping; each selected string field, in the first Lucene
/// document holding it (nested ones first), takes the values indexed
/// there.
fn generate_from_doc(mapping: &Mapping, r: &TvRequest, doc: &str) -> Result<BTreeMap<String, Vector>, EsException> {
    let seq = SeqNos { version: 1, seq_no: 0, primary_term: 0 };
    let parsed = es_data::document::parse_routed_document(mapping, Some("_id_for_tv_api"), r.routing.as_deref(), doc.as_bytes(), &seq)
        .map_err(EsException::from)?;
    let mut seen: HashSet<String> = HashSet::new();
    let mut values: Vec<(String, Vec<String>)> = Vec::new();
    let docs: Vec<&Vec<DocField>> = parsed.nested.iter().chain(std::iter::once(&parsed.fields)).collect();
    for lucene_doc in docs {
        for field in lucene_doc.iter() {
            if !field_type(mapping, &field.name).is_some_and(|ft| ft.valid) || !r.is_selected(&field.name) {
                continue;
            }
            if !seen.insert(field.name.clone()) {
                continue;
            }
            // getValues: the indexed instances of the field in this document
            let v: Vec<String> = lucene_doc
                .iter()
                .filter(|f| f.name == field.name)
                .filter_map(|f| match &f.invert {
                    Some((_, _, InvertValue::Term(bytes) | InvertValue::Feature { term: bytes, .. })) => {
                        Some(String::from_utf8_lossy(bytes).into_owned())
                    }
                    Some((_, _, InvertValue::Tokens { .. })) => f.text.clone(),
                    // a field that fails the document: not indexed
                    Some((_, _, InvertValue::Failing(_))) | None => None,
                })
                .collect();
            values.push((field.name.clone(), v));
        }
    }
    memory_vectors(mapping, r, values)
}

/// A field's statistics over the reader (MultiTerms.getTerms) and the
/// reader's statistics of the vector's terms.
struct TopLevel {
    /// the leaves holding the field
    leaves: usize,
    doc_count: i64,
    sum_doc_freq: i64,
    sum_ttf: i64,
    /// per term of the vector: (docFreq, totalTermFreq) where found
    found: Vec<Option<(i64, i64)>>,
    /// a single leaf: its smallest and largest term, and per term of the
    /// vector the document frequency of the first term after it
    min_max: Option<(Vec<u8>, Vec<u8>)>,
    ceiling: Vec<i64>,
}

fn top_level(reader: &mut IndexReader, field: &str, terms: &[TvTerm]) -> Result<TopLevel, EsException> {
    let internal = |e: core_codec_lucene::reader::BoxErr| EsException::internal(e.to_string());
    let mut t = TopLevel {
        leaves: 0,
        doc_count: 0,
        sum_doc_freq: 0,
        sum_ttf: 0,
        found: vec![None; terms.len()],
        min_max: None,
        ceiling: vec![0; terms.len()],
    };
    for leaf in reader.leaves.iter_mut() {
        let Some(data) = leaf.seg.field_data(field).map_err(internal)? else {
            continue;
        };
        if data.terms.is_empty() {
            continue;
        }
        t.leaves += 1;
        t.doc_count += data.doc_count as i64;
        t.sum_doc_freq += data.sum_doc_freq as i64;
        t.sum_ttf += data.sum_total_term_freq as i64;
        for (i, term) in terms.iter().enumerate() {
            if let Some(state) = data.terms.get(&term.term) {
                let (df, ttf) = t.found[i].unwrap_or((0, 0));
                t.found[i] = Some((df + state.doc_freq as i64, ttf + state.total_term_freq));
            }
            t.ceiling[i] = data.terms.range(term.term.clone()..).next().map_or(0, |(_, s)| s.doc_freq as i64);
        }
        let min = data.terms.keys().next().cloned().unwrap_or_default();
        let max = data.terms.keys().next_back().cloned().unwrap_or_default();
        t.min_max = Some((min, max));
    }
    Ok(t)
}

/// TermVectorsFilter.selectBestTerms for one field: the terms kept (by
/// index in the vector) with their scores.
fn select_best_terms(settings: &FilterSettings, vector: &TvField, top: &TopLevel) -> Result<HashMap<usize, f32>, EsException> {
    let max_num_terms = settings.max_num_terms.unwrap_or(25);
    let min_term_freq = settings.min_term_freq.unwrap_or(0);
    let max_term_freq = settings.max_term_freq.unwrap_or(i32::MAX);
    let min_doc_freq = settings.min_doc_freq.unwrap_or(0);
    let max_doc_freq = settings.max_doc_freq.unwrap_or(i32::MAX);
    let min_word_length = settings.min_word_length.unwrap_or(0);
    let max_word_length = settings.max_word_length.unwrap_or(0);
    // without terms in the reader, the vector's own (docCount 1)
    let num_docs = if top.leaves == 0 { 1 } else { top.doc_count };
    let limit = max_num_terms.min(vector.terms.len() as i32);
    // the Lucene PriorityQueue's size check (ArrayUtil.MAX_ARRAY_LENGTH)
    if limit < 0 {
        return Err(internal_failure(EsException::illegal_argument(format!(
            "maxSize must be >= 0 and < 2147483631; got: {limit}"
        ))));
    }
    let mut queue = PriorityQueue::new(|a: &(usize, f32), b: &(usize, f32)| a.1 < b.1);
    let mut stale = 0i64;
    for (i, term) in vector.terms.iter().enumerate() {
        let doc_freq = doc_freq_for_filter(top, i, &term.term, &mut stale);
        // remove noise words
        let word = String::from_utf8_lossy(&term.term);
        let len = word.encode_utf16().count() as i64;
        let freq = term.freq as i64;
        let noise = (min_word_length > 0 && len < min_word_length as i64)
            || (max_word_length > 0 && len > max_word_length as i64)
            || (min_term_freq > 0 && freq < min_term_freq as i64)
            || freq > max_term_freq as i64;
        if noise {
            continue;
        }
        let accepted = !(min_doc_freq > 0 && doc_freq < min_doc_freq as i64) && doc_freq <= max_doc_freq as i64 && doc_freq != 0;
        if !accepted {
            continue;
        }
        // ClassicSimilarity.idf(docFreq, docCount), times the frequency
        let idf = ((num_docs as f64 + 1.0) / (doc_freq as f64 + 1.0)).ln() + 1.0;
        let score = term.freq as f32 * idf as f32;
        // ScoreTermsQueue.addOrUpdate
        if (queue.len() as i64) < limit as i64 {
            queue.add((i, score));
        } else {
            let Some(top) = queue.top_mut() else {
                return Err(internal_failure(EsException::java(
                    "null_pointer_exception",
                    "Cannot read field \"score\" because \"scoreTermTop\" is null",
                )));
            };
            if top.1 < score {
                *top = (i, score);
                queue.update_top();
            }
        }
    }
    let mut kept = HashMap::new();
    while let Some((i, score)) = queue.pop() {
        kept.insert(i, score);
    }
    Ok(kept)
}

/// The document frequency the filter's terms enum reports after
/// seekExact(term). Found: the reader's. Not found: across several leaves
/// MultiTermsEnum reports 0; within one leaf the segment's enum keeps the
/// state a failed seek leaves: a term outside the field's range does not
/// move it (the previous state, 0 at first), one inside it stops at the
/// next term of its block, whose statistics it then reports (modelled for
/// a field of one terms block). Without the field in the reader, the
/// vector's own terms answer (docFreq 1).
fn doc_freq_for_filter(top: &TopLevel, i: usize, term: &[u8], stale: &mut i64) -> i64 {
    match top.leaves {
        0 => 1,
        1 => {
            if let Some((df, _)) = top.found[i] {
                *stale = df;
            } else if let Some((min, max)) = &top.min_max {
                if term >= min.as_slice() && term <= max.as_slice() {
                    *stale = top.ceiling[i];
                }
            }
            *stale
        }
        _ => top.found[i].map_or(0, |(df, _)| df),
    }
}

/// TermVectorsWriter.setFields and TermVectorsResponse.toXContent: the
/// selected fields, read back in the order of the HashMap the header's
/// field offsets go into.
fn write_fields(reader: &mut IndexReader, vectors: &BTreeMap<String, Vector>, r: &TvRequest) -> Result<String, EsException> {
    let mut written: Vec<(String, String)> = Vec::new();
    for (name, v) in vectors {
        if !r.is_selected(name) {
            continue;
        }
        let f = &v.field;
        let top = top_level(reader, name, &f.terms)?;
        let scores = match &r.filter {
            Some(settings) => Some(select_best_terms(settings, f, &top)?),
            None => None,
        };
        let positions = r.flags.positions && f.positions;
        let offsets = r.flags.offsets && f.offsets;
        let payloads = r.flags.payloads && f.payloads;
        let mut b = String::from("{");
        if r.flags.field_statistics {
            b.push_str(&format!(
                r#""field_statistics":{{"sum_doc_freq":{},"doc_count":{},"sum_ttf":{}}},"#,
                top.sum_doc_freq, top.doc_count, top.sum_ttf
            ));
        }
        b.push_str(r#""terms":{"#);
        let mut first = true;
        for (i, term) in f.terms.iter().enumerate() {
            let score = match &scores {
                Some(kept) => match kept.get(&i) {
                    Some(s) => Some(*s),
                    None => continue,
                },
                None => None,
            };
            if !first {
                b.push(',');
            }
            first = false;
            b.push_str(&string(&String::from_utf8_lossy(&term.term)));
            b.push_str(":{");
            if r.flags.term_statistics {
                if let Some((df, ttf)) = top.found[i] {
                    if df > 0 {
                        b.push_str(&format!(r#""doc_freq":{df},"ttf":{ttf},"#));
                    }
                }
            }
            b.push_str(&format!(r#""term_freq":{}"#, term.freq));
            if positions || offsets || payloads {
                let tokens: Vec<String> = term
                    .occurrences
                    .iter()
                    .map(|o| {
                        let mut parts = Vec::new();
                        if positions {
                            parts.push(format!(r#""position":{}"#, o.position));
                        }
                        if offsets {
                            parts.push(format!(r#""start_offset":{},"end_offset":{}"#, o.start_offset, o.end_offset));
                        }
                        if payloads && !o.payload.is_empty() {
                            parts.push(format!(r#""payload":{}"#, string(&crate::fetch_fields::base64_encode(&o.payload))));
                        }
                        format!("{{{}}}", parts.join(","))
                    })
                    .collect();
                b.push_str(&format!(r#","tokens":[{}]"#, tokens.join(",")));
            }
            if let Some(s) = score {
                b.push_str(&format!(r#","score":{}"#, es_data::java_fmt::java_float(s.max(0.0))));
            }
            b.push('}');
        }
        b.push_str("}}");
        written.push((name.clone(), b));
    }
    // StreamInput.readMap: Maps.newHashMapWithExpectedSize(n)
    let n = written.len();
    let capacity = if n < 2 { n + 1 } else { (n as f64 / 0.75 + 1.0) as usize };
    let mut set = JavaHashSet::with_capacity(capacity);
    for (name, _) in &written {
        set.insert(name);
    }
    let parts: Vec<String> = set
        .iter()
        .map(|name| {
            let (_, body) = written.iter().find(|(n, _)| n == name).expect("inserted");
            format!("{}:{body}", string(name))
        })
        .collect();
    Ok(format!("{{{}}}", parts.join(",")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(body: &str) -> Result<TvRequest, EsException> {
        let root = es_data::json::parse(body.as_bytes()).unwrap();
        let mut r = TvRequest::new(Some("i".into()), None);
        parse_request(&mut Cursor::new(&root), &mut r)?;
        Ok(r)
    }

    #[test]
    fn parses_the_body() {
        let r = request(r#"{"fields":["a","b","a"],"offsets":false,"term_statistics":true,"filter":{"max_num_terms":3},"per_field_analyzer":{"a":"keyword"},"_id":"7","version":4}"#).unwrap();
        assert_eq!(r.selected_fields, Some(vec!["a".to_string(), "b".to_string()]));
        assert!(!r.flags.offsets && r.flags.positions && r.flags.term_statistics);
        assert_eq!(r.filter.unwrap().max_num_terms, Some(3));
        assert_eq!(r.per_field_analyzer, Some(vec![("a".to_string(), "keyword".to_string())]));
        assert_eq!((r.id.as_deref(), r.version), (Some("7"), 4));
        let e = request(r#"{"_id":"1","doc":{"a":1}}"#).unwrap_err();
        assert_eq!(e.reason, "failed to parse term vectors request. either [id] or [doc] can be specified, but not both!");
        let e = request(r#"{"fields":"a"}"#).unwrap_err();
        assert_eq!(e.reason, "failed to parse term vectors request. field [fields] must be an array");
        let e = request(r#"{"per_field_analyzer":{"x":"a","t":3}}"#).unwrap_err();
        assert_eq!(e.reason, "expecting the analyzer at [t] to be a String, but found [class java.lang.Integer] instead");
    }

    #[test]
    fn an_artificial_document_takes_an_id_from_the_counter() {
        let a = request(r#"{"doc":{"t":"x"}}"#).unwrap();
        let b = request(r#"{"doc":{"t":"y"}}"#).unwrap();
        let (a, b): (i32, i32) = (a.id.unwrap().parse().unwrap(), b.id.unwrap().parse().unwrap());
        assert!(b > a);
    }
}
