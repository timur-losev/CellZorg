// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/admin/indices/alias/Alias.java (fromXContent, KNOWN_FIELDS)
//   action/admin/indices/create/CreateIndexRequest.java (aliases)
//   action/admin/indices/alias/IndicesAliasesRequest.java (AliasActions parsers,
//     setters, validate, INDICES_OPTIONS, PARSER)
//   action/admin/indices/alias/IndicesAliasesResponse.java (AliasActionResult)
//   action/admin/indices/alias/TransportIndicesAliasesAction.java (masterOperation,
//     concreteAliases, concreteDataStreamAliases)
//   action/admin/indices/alias/get/GetAliasesRequest.java,
//     action/admin/indices/alias/get/TransportGetAliasesAction.java (postProcess)
//   rest/action/admin/indices/RestIndicesAliasesAction.java, RestIndexPutAliasAction.java,
//     RestIndexDeleteAliasesAction.java, RestGetAliasesAction.java
//   cluster/metadata/ProjectMetadata.java (findAliases, findDataStreamAliases, findAliasInfo)
//   indices/IndicesService.java (buildAliasFilter)
//   cluster/metadata/AliasMetadata.java (Builder.toXContent)
//   cluster/metadata/AliasValidator.java (validateAliasFilter)
//   search/internal/ShardSearchRequest.java (parseAliasFilter)
//   common/xcontent/SuggestingErrorOnUnknown.java
//   action/support/IndicesOptions.java (STRICT_EXPAND_OPEN_CLOSED_HIDDEN_NO_SELECTORS)
// and libs/x-content/src/main/java/org/elasticsearch/xcontent/ (ObjectParser,
// ConstructingObjectParser, AbstractObjectParser.parseArray: error shapes)
// with libs/x-content/impl/.../json/JsonXContentParser.java (text).
//
// Elasticsearch reads these bodies token by token; where a parser walks
// tokens rather than a tree (Alias.fromXContent, the put-alias body), this
// port walks the same token stream, so odd bodies fail or succeed the same
// way. Create-index aliases are first rebuilt from a java.util.HashMap, as
// CreateIndexRequest.source does, which orders their members by hash.

use std::collections::BTreeSet;

use core_codec_lucene::java_hash::{hash_map_order, JavaHashSet};
use core_codec_lucene::search::Query;
use es_codec::index_metadata::{AliasMetadata, IndexMetadata};
use es_data::json::{parse as parse_json, JVal, Node as JNode};
use es_index::aliases::{aliases_not_found, AliasAction};
use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use serde_json::Value;

use crate::action::Node;
use crate::admin::{body_parse_error, to_value};
use crate::dsl;
use crate::glob::{glob_match, is_simple_match_pattern};
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::{string, value as json_value};
use crate::resolver::{concrete_index_names, data_stream_names, resolve_date_math, Project};
use crate::rest::{parse_boolean, suggestions, RestRequest};

// ------------------------------------------------------------- tokens

/// XContentParser.Token
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    StartObject,
    EndObject,
    StartArray,
    EndArray,
    FieldName,
    String,
    Number { int: bool },
    Boolean,
    Null,
}

impl Kind {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Kind::StartObject => "START_OBJECT",
            Kind::EndObject => "END_OBJECT",
            Kind::StartArray => "START_ARRAY",
            Kind::EndArray => "END_ARRAY",
            Kind::FieldName => "FIELD_NAME",
            Kind::String => "VALUE_STRING",
            Kind::Number { .. } => "VALUE_NUMBER",
            Kind::Boolean => "VALUE_BOOLEAN",
            Kind::Null => "VALUE_NULL",
        }
    }

    /// Token.isValue (VALUE_NULL is not)
    pub(crate) fn is_value(self) -> bool {
        matches!(self, Kind::String | Kind::Number { .. } | Kind::Boolean)
    }
}

pub(crate) struct Tok<'a> {
    pub(crate) kind: Kind,
    /// XContentLocation of the token
    pub(crate) loc: (usize, usize),
    /// the value the token belongs to (for a field name, its value)
    pub(crate) node: &'a JNode,
    /// field name, string, number or boolean text
    pub(crate) text: Option<String>,
    /// for a start token, the index of its end token
    end: usize,
}

fn tokens<'a>(n: &'a JNode, key: Option<&'a str>, out: &mut Vec<Tok<'a>>) {
    if let Some(k) = key {
        let at = out.len();
        out.push(Tok { kind: Kind::FieldName, loc: n.key.unwrap_or((n.line, n.column)), node: n, text: Some(k.to_string()), end: at });
    }
    let start = out.len();
    let mut push = |kind: Kind, loc: (usize, usize), text: Option<String>| {
        let at = out.len();
        out.push(Tok { kind, loc, node: n, text, end: at });
    };
    match &n.val {
        JVal::Obj(fields) => {
            push(Kind::StartObject, (n.line, n.column), None);
            for (k, c) in fields {
                tokens(c, Some(k), out);
            }
            let at = out.len();
            out.push(Tok { kind: Kind::EndObject, loc: n.end, node: n, text: None, end: at });
            out[start].end = at;
        }
        JVal::Arr(items) => {
            push(Kind::StartArray, (n.line, n.column), None);
            for c in items {
                tokens(c, None, out);
            }
            let at = out.len();
            out.push(Tok { kind: Kind::EndArray, loc: n.end, node: n, text: None, end: at });
            out[start].end = at;
        }
        JVal::Str(s) => push(Kind::String, (n.line, n.column), Some(s.clone())),
        JVal::Num { raw, is_int } => push(Kind::Number { int: *is_int }, (n.line, n.column), Some(raw.clone())),
        JVal::Bool(b) => push(Kind::Boolean, (n.line, n.column), Some(b.to_string())),
        JVal::Null => push(Kind::Null, (n.line, n.column), None),
    }
}

/// An XContentParser over a parsed document.
pub(crate) struct Cursor<'a> {
    toks: Vec<Tok<'a>>,
    /// the current token; None before the first
    pos: Option<usize>,
}

impl<'a> Cursor<'a> {
    pub(crate) fn new(root: &'a JNode) -> Cursor<'a> {
        let mut toks = Vec::new();
        tokens(root, None, &mut toks);
        Cursor { toks, pos: None }
    }

    /// nextToken: the new current token, None at the end of the input
    pub(crate) fn next(&mut self) -> Option<&Tok<'a>> {
        let p = self.pos.map_or(0, |p| p + 1).min(self.toks.len());
        self.pos = Some(p);
        self.toks.get(p)
    }

    pub(crate) fn current(&self) -> Option<&Tok<'a>> {
        self.pos.and_then(|p| self.toks.get(p))
    }

    pub(crate) fn kind(&self) -> Option<Kind> {
        self.current().map(|t| t.kind)
    }

    /// getTokenLocation (the last token's once the input is consumed)
    pub(crate) fn loc(&self) -> (usize, usize) {
        match self.current() {
            Some(t) => t.loc,
            None => self.toks.last().map_or((1, 1), |t| t.loc),
        }
    }

    /// skipChildren: from a start token to its end token
    pub(crate) fn skip_children(&mut self) {
        if let Some(t) = self.current() {
            if matches!(t.kind, Kind::StartObject | Kind::StartArray) {
                self.pos = Some(t.end);
            }
        }
    }

    /// text(): the text of a value token
    pub(crate) fn text(&self) -> Result<String, EsException> {
        match self.current() {
            Some(t) if t.kind.is_value() => Ok(t.text.clone().unwrap_or_default()),
            other => {
                let (line, col) = self.loc();
                Err(EsException::illegal_argument(format!(
                    "Expected text at {line}:{col} but found {}",
                    other.map_or("null", |t| t.kind.name())
                )))
            }
        }
    }

    /// booleanValue()
    pub(crate) fn boolean_value(&self) -> Result<bool, EsException> {
        let t = self.current().expect("on a value");
        match t.kind {
            Kind::Boolean => Ok(t.text.as_deref() == Some("true")),
            Kind::String => strict_boolean(t.text.as_deref().unwrap_or("")),
            kind => {
                // Jackson's getBooleanValue, wrapped by the JSON parser at
                // the parser's current location: after the token
                let width = match kind {
                    Kind::Number { .. } => t.text.as_deref().map_or(0, |s| s.chars().count()),
                    Kind::Null => 4,
                    Kind::StartObject | Kind::StartArray => 1,
                    _ => 0,
                };
                let (line, col) = (t.loc.0, t.loc.1 + width);
                let token = match kind {
                    Kind::Number { int: true } => "VALUE_NUMBER_INT",
                    Kind::Number { int: false } => "VALUE_NUMBER_FLOAT",
                    other => other.name(),
                };
                let message = format!("Current token ({token}) not of boolean type");
                Err(EsException::java("x_content_parse_exception", format!("[{line}:{col}] {message}"))
                    .with_cause(EsException::java("json_parse_exception", message)))
            }
        }
    }

    /// nextFieldName: one token on; its name if it is a field name
    pub(crate) fn next_field_name(&mut self) -> Option<(String, (usize, usize))> {
        let t = self.next()?;
        match t.kind {
            Kind::FieldName => Some((t.text.clone().unwrap_or_default(), t.loc)),
            _ => None,
        }
    }

    /// mapOrdered() on a START_OBJECT: the object, the parser left on its
    /// END_OBJECT
    pub(crate) fn map_ordered(&mut self) -> Value {
        let node = self.current().expect("on an object").node;
        self.skip_children();
        to_value(node)
    }
}

/// Booleans.parseBoolean (strict)
fn strict_boolean(text: &str) -> Result<bool, EsException> {
    parse_boolean(text)
}

/// XContentParseException(location, message)
pub(crate) fn xcp(loc: (usize, usize), message: impl std::fmt::Display) -> EsException {
    EsException::java("x_content_parse_exception", format!("[{}:{}] {message}", loc.0, loc.1))
}

/// ObjectParser's message for an unknown field (SuggestingErrorOnUnknown)
pub(crate) fn unknown_field(parser: &str, field: &str, candidates: &[&str]) -> String {
    format!("[{parser}] unknown field [{field}]{}", did_you_mean(field, candidates))
}

/// SuggestingErrorOnUnknown.suggest: the close candidates as a message
/// suffix, empty when there are none.
pub(crate) fn did_you_mean(name: &str, candidates: &[&str]) -> String {
    let scored = suggestions(name, candidates.iter().copied());
    match scored.as_slice() {
        [] => String::new(),
        [(_, one)] => format!(" did you mean [{one}]?"),
        many => format!(" did you mean any of [{}]?", many.iter().map(|(_, c)| *c).collect::<Vec<_>>().join(", ")),
    }
}

/// A filter object as Alias / AliasActions keep it: none when empty, else
/// the JSON XContentBuilder writes for the map.
pub(crate) fn filter_text(map: &Value) -> Option<String> {
    match map {
        Value::Object(m) if m.is_empty() => None,
        other => Some(json_value(other)),
    }
}

// ------------------------------------------------- create index aliases

/// A JSON tree as java.util.HashMap holds it after an unordered parse: the
/// members of every object in hash order.
pub fn java_hash_ordered(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let keys: Vec<&str> = m.keys().map(String::as_str).collect();
            let entries: Vec<(&String, &Value)> = m.iter().collect();
            Value::Object(
                hash_map_order(&keys).into_iter().map(|i| (entries[i].0.clone(), java_hash_ordered(entries[i].1))).collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(java_hash_ordered).collect()),
        other => other.clone(),
    }
}

/// Alias.KNOWN_FIELDS (preferred names only)
const ALIAS_KNOWN_FIELDS: [&str; 6] = ["filter", "routing", "index_routing", "search_routing", "is_write_index", "is_hidden"];

/// CreateIndexRequest.aliases(Map) with Alias.fromXContent: the map is
/// written as JSON and read back token by token. The aliases come back in
/// the order of the request's HashSet<Alias> (by name hash, the first of a
/// name kept), names not yet date-math resolved.
pub fn create_index_aliases(map: &Value) -> Result<Vec<(String, AliasMetadata)>, EsException> {
    let json = json_value(&java_hash_ordered(map));
    let root = parse_json(json.as_bytes()).map_err(body_parse_error)?;
    let mut c = Cursor::new(&root);
    let mut parsed: Vec<(String, AliasMetadata)> = Vec::new();
    // move to the first alias
    c.next();
    loop {
        match c.next().map(|t| t.kind) {
            Some(Kind::EndObject) => break,
            _ => {
                let alias = alias_from_xcontent(&mut c)?;
                if !parsed.iter().any(|(n, _)| n == &alias.0) {
                    parsed.push(alias);
                }
            }
        }
    }
    // HashSet<Alias>: Alias.hashCode is the name's
    let mut set = JavaHashSet::new();
    for (name, _) in &parsed {
        set.insert(name);
    }
    Ok(set.iter().map(|n| parsed.iter().find(|(p, _)| p == n).expect("inserted").clone()).collect())
}

/// Alias.fromXContent, the parser on the token naming the alias.
fn alias_from_xcontent(c: &mut Cursor) -> Result<(String, AliasMetadata), EsException> {
    // currentName(): the field name (the end of input yields none, and the
    // next line fails first)
    let name = c.current().and_then(|t| t.text.clone()).unwrap_or_else(|| "null".into());
    let mut alias = AliasMetadata::default();
    if c.next().is_none() {
        return Err(EsException::illegal_argument("No alias is specified"));
    }
    let mut current_field: Option<String> = None;
    loop {
        let Some(t) = c.next() else {
            return Err(EsException::illegal_argument("No alias is specified"));
        };
        let (kind, text) = (t.kind, t.text.clone());
        match kind {
            Kind::EndObject => break,
            Kind::FieldName => {
                let f = text.unwrap_or_default();
                if !ALIAS_KNOWN_FIELDS.contains(&f.as_str()) {
                    return Err(EsException::illegal_argument(format!("Unknown field [{f}] in alias [{name}]")));
                }
                current_field = Some(f);
            }
            Kind::StartObject => {
                if current_field.as_deref() == Some("filter") {
                    // Alias.filter(Map) replaces any earlier filter
                    alias.filter = filter_text(&c.map_ordered()).map(String::into_bytes);
                }
            }
            Kind::String => {
                let value = text.unwrap_or_default();
                match current_field.as_deref() {
                    Some("routing") => {
                        alias.index_routing = Some(value.clone());
                        alias.search_routing = Some(value);
                    }
                    Some("index_routing") => alias.index_routing = Some(value),
                    Some("search_routing") => alias.search_routing = Some(value),
                    f => {
                        return Err(EsException::illegal_argument(format!(
                            "Unsupported String type value [{value}] for field [{}] in alias [{name}]",
                            f.unwrap_or("null")
                        )))
                    }
                }
            }
            Kind::Boolean => {
                let value = text.as_deref() == Some("true");
                match current_field.as_deref() {
                    Some("is_write_index") => alias.write_index = Some(value),
                    Some("is_hidden") => alias.is_hidden = Some(value),
                    f => {
                        return Err(EsException::illegal_argument(format!(
                            "Unsupported boolean type value [{value}] for field [{}] in alias [{name}]",
                            f.unwrap_or("null")
                        )))
                    }
                }
            }
            other => return Err(EsException::illegal_argument(format!("Unknown token [{}] in alias [{name}]", other.name()))),
        }
    }
    Ok((name, alias))
}

// ------------------------------------------------------ filter handling

/// AliasValidator.validateAliasFilter: the filter must parse as a query
/// against the index's mappings.
pub fn validate_alias_filter(meta: &IndexMetadata, alias: &str, filter: &[u8]) -> Result<(), EsException> {
    let mut kinds = match &meta.mapping {
        Some(bytes) => {
            let mapping: Value = serde_json::from_slice(bytes).map_err(|e| EsException::internal(e.to_string()))?;
            // the index's analyzers (its settings were validated as the
            // index was made)
            let analysis = es_index::settings::index_analyzers(&meta.settings, &meta.name)?;
            dsl::kinds_from_mapping_with(&mapping, &analysis)
        }
        None => dsl::FieldMap::default(),
    };
    kinds.time_series = meta.setting("index.mode").is_some_and(|m| m.eq_ignore_ascii_case("time_series"));
    // newSearchExecutionContext(..., System::currentTimeMillis, ...): date
    // math reads the current time
    kinds.now_millis = Some(es_index::shard::now_millis());
    let failed = |cause: EsException| {
        EsException::illegal_argument(format!("failed to parse filter for alias [{alias}]")).with_cause(cause)
    };
    let query: Value = serde_json::from_slice(filter).map_err(|e| failed(EsException::java("json_parse_exception", e.to_string())))?;
    match dsl::parse_alias_filter(&query, &dsl::FieldTypes::Mapping(&kinds)) {
        Ok(_) => Ok(()),
        // a query this port cannot run yet is not an invalid filter
        Err(e) if e.kind == "unsupported_query_exception" => Err(EsException::not_supported(format!(
            "alias [{alias}] filter: {}",
            e.reason
        ))),
        // validateAliasFilter calls QueryBuilder.toQuery itself: what a
        // field type throws is not wrapped as a search wraps it
        Err(e) => Err(failed(crate::action::dsl_exception(e.without_to_query_wrapping()))),
    }
}

/// ShardSearchRequest.parseAliasFilter: the filter of one alias as is, of
/// several as the should clauses of a bool query; none when an alias has
/// no filter.
pub fn alias_filter(project: &Project, index: &str, aliases: &[String], types: &dsl::FieldTypes) -> Result<Option<Query>, EsException> {
    let meta = &project.indices[index];
    let mut filters = Vec::new();
    if meta.data_stream.is_some() {
        for (alias, query) in data_stream_alias_filters(project, index, aliases)? {
            let parsed = dsl::parse_alias_filter(&query, types).map_err(|e| {
                EsException::new("alias_filter_parsing_exception", format!("[{alias}], Invalid alias filter"), 400)
                    .with_index(index, &meta.uuid)
                    .with_cause(crate::action::dsl_exception(e))
            })?;
            filters.push(parsed);
        }
        return Ok(match filters.len() {
            0 => None,
            1 => filters.pop(),
            _ => Some(Query::Bool { must: Vec::new(), should: filters, must_not: Vec::new(), filter: Vec::new(), minimum_should_match: 0 }),
        });
    }
    for alias in aliases {
        let am = meta.aliases.get(alias).ok_or_else(|| {
            es_index::aliases::invalid_alias_name(alias, "Unknown alias name was passed to alias Filter")
        })?;
        let Some(filter) = &am.filter else {
            return Ok(None);
        };
        let query: Value = serde_json::from_slice(filter).map_err(|e| EsException::internal(e.to_string()))?;
        let parsed = dsl::parse_alias_filter(&query, types).map_err(|e| {
            EsException::new("alias_filter_parsing_exception", format!("[{alias}], Invalid alias filter"), 400)
                .with_index(index, &meta.uuid)
                .with_cause(crate::action::dsl_exception(e))
        })?;
        filters.push(parsed);
    }
    Ok(match filters.len() {
        0 => None,
        1 => filters.pop(),
        _ => Some(Query::Bool { must: Vec::new(), should: filters, must_not: Vec::new(), filter: Vec::new(), minimum_should_match: 0 }),
    })
}

/// The filters of the aliases an index was reached through, as stored
/// (ShardSearchRequest.parseAliasFilter's inputs, for the can_match
/// rewrites); None when one of them has no filter (the index is searched
/// unfiltered).
pub fn alias_filter_sources(project: &Project, index: &str, aliases: &[String]) -> Result<Option<Vec<Value>>, EsException> {
    let meta = &project.indices[index];
    if meta.data_stream.is_some() {
        let filters: Vec<Value> = data_stream_alias_filters(project, index, aliases)?.into_iter().map(|(_, f)| f).collect();
        return Ok((!filters.is_empty()).then_some(filters));
    }
    let mut filters = Vec::new();
    for alias in aliases {
        let am = meta.aliases.get(alias).ok_or_else(|| {
            es_index::aliases::invalid_alias_name(alias, "Unknown alias name was passed to alias Filter")
        })?;
        let Some(filter) = &am.filter else {
            return Ok(None);
        };
        filters.push(serde_json::from_slice(filter).map_err(|e| EsException::internal(e.to_string()))?);
    }
    Ok((!filters.is_empty()).then_some(filters))
}

/// IndicesService.buildAliasFilter for a backing index: each data stream
/// alias's filter for the index's data stream, an alias without one for
/// it left out.
fn data_stream_alias_filters(project: &Project, index: &str, aliases: &[String]) -> Result<Vec<(String, Value)>, EsException> {
    let ds = project.indices[index].data_stream.as_deref().unwrap_or_default();
    let mut out = Vec::new();
    for alias in aliases {
        let Some(a) = project.aliases.get(alias).filter(|a| a.data_stream) else {
            return Err(EsException::internal(format!("[{alias}] is not a data stream alias")));
        };
        if let Some(f) = a.data_stream_filter(ds) {
            out.push((alias.clone(), serde_json::from_slice(f).map_err(|e| EsException::internal(e.to_string()))?));
        }
    }
    Ok(out)
}

/// AliasMetadata.Builder.toXContent (not binary): the stored filter is
/// copied as written.
pub fn alias_xcontent(name: &str, am: &AliasMetadata) -> String {
    let mut out = format!("{}:{{", string(name));
    let mut fields: Vec<String> = Vec::new();
    if let Some(f) = &am.filter {
        fields.push(format!(r#""filter":{}"#, String::from_utf8_lossy(f)));
    }
    if let Some(r) = &am.index_routing {
        fields.push(format!(r#""index_routing":{}"#, string(r)));
    }
    if let Some(r) = &am.search_routing {
        fields.push(format!(r#""search_routing":{}"#, string(r)));
    }
    if let Some(w) = am.write_index {
        fields.push(format!(r#""is_write_index":{w}"#));
    }
    if let Some(h) = am.is_hidden {
        fields.push(format!(r#""is_hidden":{h}"#));
    }
    out.push_str(&fields.join(","));
    out.push('}');
    out
}

// --------------------------------------------------------- alias actions

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ActionType {
    Add,
    Remove,
    RemoveIndex,
}

impl ActionType {
    fn field_name(self) -> &'static str {
        match self {
            ActionType::Add => "add",
            ActionType::Remove => "remove",
            ActionType::RemoveIndex => "remove_index",
        }
    }

    /// the enum constant's name
    fn constant(self) -> &'static str {
        match self {
            ActionType::Add => "ADD",
            ActionType::Remove => "REMOVE",
            ActionType::RemoveIndex => "REMOVE_INDEX",
        }
    }
}

/// IndicesAliasesRequest.AliasActions
#[derive(Clone, Debug)]
struct AliasActions {
    kind: ActionType,
    indices: Option<Vec<String>>,
    aliases: Vec<String>,
    original_aliases: Vec<String>,
    filter: Option<String>,
    routing: Option<String>,
    index_routing: Option<String>,
    search_routing: Option<String>,
    write_index: Option<bool>,
    is_hidden: Option<bool>,
    must_exist: Option<bool>,
}

impl AliasActions {
    fn new(kind: ActionType) -> AliasActions {
        AliasActions {
            kind,
            indices: None,
            aliases: Vec::new(),
            original_aliases: Vec::new(),
            filter: None,
            routing: None,
            index_routing: None,
            search_routing: None,
            write_index: None,
            is_hidden: None,
            must_exist: None,
        }
    }

    fn unsupported(&self, field: &str) -> EsException {
        EsException::illegal_argument(format!("[{field}] is unsupported for [{}]", self.kind.constant()))
    }

    fn index(&mut self, index: String) -> Result<(), EsException> {
        if index.is_empty() {
            return Err(EsException::illegal_argument("[index] can't be empty string"));
        }
        self.indices = Some(vec![index]);
        Ok(())
    }

    fn set_indices(&mut self, indices: Vec<String>) -> Result<(), EsException> {
        if indices.is_empty() {
            return Err(EsException::illegal_argument("[indices] can't be empty"));
        }
        if indices.iter().any(String::is_empty) {
            return Err(EsException::illegal_argument("[indices] can't contain empty string"));
        }
        self.indices = Some(indices);
        Ok(())
    }

    fn alias(&mut self, alias: Option<String>) -> Result<(), EsException> {
        if self.kind == ActionType::RemoveIndex {
            return Err(self.unsupported("alias"));
        }
        let alias = alias.filter(|a| !a.is_empty()).ok_or_else(|| EsException::illegal_argument("[alias] can't be empty string"))?;
        self.aliases = vec![alias];
        self.original_aliases = self.aliases.clone();
        Ok(())
    }

    fn set_aliases(&mut self, aliases: Vec<String>) -> Result<(), EsException> {
        if self.kind == ActionType::RemoveIndex {
            return Err(self.unsupported("aliases"));
        }
        if aliases.is_empty() {
            return Err(EsException::illegal_argument("[aliases] can't be empty"));
        }
        if aliases.iter().any(String::is_empty) {
            return Err(EsException::illegal_argument("[aliases] can't contain empty string"));
        }
        self.aliases = aliases;
        self.original_aliases = self.aliases.clone();
        Ok(())
    }

    fn index_routing(&self) -> Option<&String> {
        self.index_routing.as_ref().or(self.routing.as_ref())
    }

    fn search_routing(&self) -> Option<&String> {
        self.search_routing.as_ref().or(self.routing.as_ref())
    }

    /// AliasActions.validate (on addAliasAction)
    fn validate(&self) -> Result<(), EsException> {
        if self.indices.is_none() {
            return Err(EsException::illegal_argument("One of [index] or [indices] is required"));
        }
        if self.kind != ActionType::RemoveIndex && self.aliases.is_empty() {
            return Err(EsException::illegal_argument("One of [alias] or [aliases] is required"));
        }
        Ok(())
    }
}

/// ObjectParser.ValueType: the tokens a field accepts
#[derive(Clone, Copy)]
enum ValueType {
    String,
    StringArray,
    Object,
    /// ValueType.INT (numbers and strings, read as text)
    Int,
    Boolean,
}

impl ValueType {
    fn supports(self, kind: Kind) -> bool {
        match self {
            ValueType::String => kind == Kind::String,
            ValueType::StringArray => matches!(kind, Kind::StartArray | Kind::String),
            ValueType::Object => kind == Kind::StartObject,
            ValueType::Int => matches!(kind, Kind::Number { .. } | Kind::String),
            ValueType::Boolean => matches!(kind, Kind::Boolean | Kind::String),
        }
    }
}

/// The fields of the add / remove / remove_index parsers.
fn action_field(kind: ActionType, field: &str) -> Option<ValueType> {
    let common = match field {
        "index" | "alias" => Some(ValueType::String),
        "indices" | "aliases" => Some(ValueType::StringArray),
        _ => None,
    };
    common.or(match (kind, field) {
        (ActionType::Add, "filter") => Some(ValueType::Object),
        (
            ActionType::Add,
            "routing" | "index_routing" | "indexRouting" | "index-routing" | "search_routing" | "searchRouting" | "search-routing",
        ) => Some(ValueType::Int),
        (ActionType::Add, "is_write_index" | "is_hidden") => Some(ValueType::Boolean),
        (ActionType::Remove, "must_exist") => Some(ValueType::Boolean),
        _ => None,
    })
}

fn action_field_names(kind: ActionType) -> Vec<&'static str> {
    let mut names = vec!["index", "indices", "alias", "aliases"];
    match kind {
        ActionType::Add => names.extend([
            "filter",
            "routing",
            "index_routing",
            "indexRouting",
            "index-routing",
            "search_routing",
            "searchRouting",
            "search-routing",
            "is_write_index",
            "is_hidden",
        ]),
        ActionType::Remove => names.push("must_exist"),
        ActionType::RemoveIndex => {}
    }
    names
}

/// ObjectParser.parse: on START_OBJECT, else one token further, which
/// must be one.
pub(crate) fn expect_start_object(c: &mut Cursor, parser: &str) -> Result<(), EsException> {
    if c.kind() != Some(Kind::StartObject) {
        let kind = c.next().map(|t| t.kind);
        if kind != Some(Kind::StartObject) {
            return Err(xcp(c.loc(), format!("[{parser}] Expected START_OBJECT but was: {}", kind.map_or("null", Kind::name))));
        }
    }
    Ok(())
}

/// AbstractObjectParser.parseArray with text() items (declareStringArray)
pub(crate) fn string_array(c: &mut Cursor) -> Result<Vec<String>, EsException> {
    if c.kind() != Some(Kind::StartArray) {
        return Ok(vec![c.text()?]);
    }
    let mut out = Vec::new();
    loop {
        let kind = c.next().map(|t| t.kind);
        match kind {
            Some(Kind::EndArray) | None => break,
            Some(k) if k.is_value() || k == Kind::Null || k == Kind::StartObject => out.push(c.text()?),
            Some(k) => {
                return Err(EsException::java("illegal_state_exception", format!("expected value but got [{}]", k.name())))
            }
        }
    }
    Ok(out)
}

/// The add / remove / remove_index ObjectParser.
fn parse_action(c: &mut Cursor, kind: ActionType) -> Result<AliasActions, EsException> {
    let parser = kind.field_name();
    expect_start_object(c, parser)?;
    let mut action = AliasActions::new(kind);
    let mut field: Option<(String, (usize, usize))> = None;
    loop {
        let Some(t) = c.next() else { break };
        let (tk, text, loc) = (t.kind, t.text.clone(), t.loc);
        match tk {
            Kind::EndObject => break,
            Kind::FieldName => field = Some((text.unwrap_or_default(), loc)),
            _ => {
                let Some((name, name_loc)) = field.take() else {
                    return Err(xcp(loc, format!("[{parser}] no field found")));
                };
                let Some(vt) = action_field(kind, &name) else {
                    return Err(xcp(name_loc, unknown_field(parser, &name, &action_field_names(kind))));
                };
                if !vt.supports(tk) {
                    return Err(xcp(loc, format!("[{parser}] {name} doesn't support values of type: {}", tk.name())));
                }
                let set = (|| -> Result<(), EsException> {
                    match name.as_str() {
                        "index" => {
                            if action.indices.is_some() {
                                return Err(EsException::illegal_argument("Only one of [index] and [indices] is supported"));
                            }
                            action.index(c.text()?)
                        }
                        "indices" => {
                            let indices = string_array(c)?;
                            if action.indices.is_some() {
                                return Err(EsException::illegal_argument("Only one of [index] and [indices] is supported"));
                            }
                            action.set_indices(indices)
                        }
                        "alias" => {
                            if !action.aliases.is_empty() {
                                return Err(EsException::illegal_argument("Only one of [alias] and [aliases] is supported"));
                            }
                            action.alias(Some(c.text()?))
                        }
                        "aliases" => {
                            let aliases = string_array(c)?;
                            if !action.aliases.is_empty() {
                                return Err(EsException::illegal_argument("Only one of [alias] and [aliases] is supported"));
                            }
                            action.set_aliases(aliases)
                        }
                        "filter" => {
                            action.filter = filter_text(&c.map_ordered());
                            Ok(())
                        }
                        "routing" => {
                            action.routing = Some(c.text()?);
                            Ok(())
                        }
                        "index_routing" | "indexRouting" | "index-routing" => {
                            action.index_routing = Some(c.text()?);
                            Ok(())
                        }
                        "search_routing" | "searchRouting" | "search-routing" => {
                            action.search_routing = Some(c.text()?);
                            Ok(())
                        }
                        "is_write_index" => {
                            action.write_index = Some(c.boolean_value()?);
                            Ok(())
                        }
                        "is_hidden" => {
                            action.is_hidden = Some(c.boolean_value()?);
                            Ok(())
                        }
                        "must_exist" => {
                            action.must_exist = Some(c.boolean_value()?);
                            Ok(())
                        }
                        _ => unreachable!("declared fields only"),
                    }
                })();
                set.map_err(|e| xcp(c.loc(), format!("[{parser}] failed to parse field [{name}]")).with_cause(e))?;
            }
        }
    }
    Ok(action)
}

/// AliasActions.PARSER, the ConstructingObjectParser "alias_action": one
/// of add, remove and remove_index; None for an empty entry.
fn parse_alias_action(c: &mut Cursor) -> Result<Option<AliasActions>, EsException> {
    expect_start_object(c, "alias_action")?;
    let mut found: Vec<AliasActions> = Vec::new();
    let mut field: Option<(String, (usize, usize))> = None;
    loop {
        let Some(t) = c.next() else { break };
        let (tk, text, loc) = (t.kind, t.text.clone(), t.loc);
        match tk {
            Kind::EndObject => break,
            Kind::FieldName => field = Some((text.unwrap_or_default(), loc)),
            _ => {
                let Some((name, name_loc)) = field.take() else {
                    return Err(xcp(loc, "[alias_action] no field found"));
                };
                let kind = match name.as_str() {
                    "add" => ActionType::Add,
                    "remove" => ActionType::Remove,
                    "remove_index" => ActionType::RemoveIndex,
                    _ => return Err(xcp(name_loc, unknown_field("alias_action", &name, &["add", "remove", "remove_index"]))),
                };
                if tk != Kind::StartObject {
                    return Err(xcp(loc, format!("[alias_action] {name} doesn't support values of type: {}", tk.name())));
                }
                let action = parse_action(c, kind)
                    .map_err(|e| xcp(c.loc(), format!("[alias_action] failed to parse field [{name}]")).with_cause(e))?;
                found.push(action);
            }
        }
    }
    if found.len() > 1 {
        // buildTarget, once the object ends
        return Err(EsException::java(
            "x_content_parse_exception",
            "Failed to build [alias_action] after last required field arrived",
        )
        .with_cause(EsException::illegal_argument("Too many operations declared on operation entry")));
    }
    Ok(found.pop())
}

/// IndicesAliasesRequest.PARSER ("aliases"): the actions, each validated
/// as addAliasAction does once the list is read.
fn parse_update_aliases(root: &JNode) -> Result<Vec<AliasActions>, EsException> {
    let mut c = Cursor::new(root);
    expect_start_object(&mut c, "aliases")?;
    let mut actions = Vec::new();
    let mut field: Option<(String, (usize, usize))> = None;
    loop {
        let Some(t) = c.next() else { break };
        let (tk, text, loc) = (t.kind, t.text.clone(), t.loc);
        match tk {
            Kind::EndObject => break,
            Kind::FieldName => field = Some((text.unwrap_or_default(), loc)),
            _ => {
                let Some((name, name_loc)) = field.take() else {
                    return Err(xcp(loc, "[aliases] no field found"));
                };
                if name != "actions" {
                    return Err(xcp(name_loc, unknown_field("aliases", &name, &["actions"])));
                }
                if !matches!(tk, Kind::StartObject | Kind::StartArray) {
                    return Err(xcp(loc, format!("[aliases] actions doesn't support values of type: {}", tk.name())));
                }
                let wrap = |c: &Cursor, e: EsException| xcp(c.loc(), "[aliases] failed to parse field [actions]").with_cause(e);
                // parseArray: one object, or an array of them
                let mut list: Vec<Option<AliasActions>> = Vec::new();
                if tk == Kind::StartObject {
                    list.push(parse_alias_action(&mut c).map_err(|e| wrap(&c, e))?);
                } else {
                    loop {
                        let kind = c.next().map(|t| t.kind);
                        match kind {
                            Some(Kind::EndArray) | None => break,
                            Some(k) if k.is_value() || k == Kind::Null || k == Kind::StartObject => {
                                list.push(parse_alias_action(&mut c).map_err(|e| wrap(&c, e))?)
                            }
                            Some(k) => {
                                let e = EsException::java("illegal_state_exception", format!("expected value but got [{}]", k.name()));
                                return Err(wrap(&c, e));
                            }
                        }
                    }
                }
                for action in list {
                    let Some(action) = action else {
                        return Err(wrap(
                            &c,
                            EsException::java(
                                "null_pointer_exception",
                                "Cannot invoke \"org.elasticsearch.action.admin.indices.alias.IndicesAliasesRequest$AliasActions.validate()\" because \"aliasAction\" is null",
                            ),
                        ));
                    };
                    action.validate().map_err(|e| wrap(&c, e))?;
                    actions.push(action);
                }
            }
        }
    }
    Ok(actions)
}

// ------------------------------------------------------------ transport

/// IndicesAliasesRequest.INDICES_OPTIONS: concrete indices only (aliases
/// are not resolved), open ones, no empty wildcard
const UPDATE_ALIASES_OPTIONS: IndicesOptions = IndicesOptions {
    ignore_unavailable: false,
    match_open: true,
    match_closed: false,
    include_hidden: false,
    allow_no_indices: false,
    allow_alias_to_multiple_indices: true,
    allow_closed_indices: true,
    allow_selectors: false,
    include_failure_indices: false,
    ignore_throttled: false,
    ignore_aliases: true,
};

/// TransportIndicesAliasesAction.concreteDataStreamAliases: an add names
/// its aliases as given; a remove expands them among the data stream
/// aliases of the data stream (every one for `*` or `_all`).
fn concrete_data_stream_aliases(action: &AliasActions, project: &Project, data_stream: &str) -> Vec<String> {
    if action.kind != ActionType::Remove {
        return action.aliases.clone();
    }
    let all = action.aliases.is_empty() || (action.aliases.len() == 1 && (action.aliases[0] == "_all" || action.aliases[0] == "*"));
    // project.dataStreamAliases() values: names in order here
    project
        .aliases
        .values()
        .filter(|a| a.data_stream && a.data_streams.iter().any(|d| d == data_stream))
        .filter(|a| all || action.aliases.iter().any(|p| glob_match(p, &a.name)))
        .map(|a| a.name.clone())
        .collect()
}

fn find_aliases<'p>(project: &'p Project, patterns: &[String], index: &str) -> Vec<(&'p String, &'p AliasMetadata)> {
    let parsed: Vec<(&str, bool)> = patterns
        .iter()
        .map(|p| match p.strip_prefix('-') {
            Some(rest) => (rest, false),
            None => (p.as_str(), true),
        })
        .collect();
    let match_all = parsed.is_empty();
    let mut out = Vec::new();
    for (alias, am) in &project.indices[index].aliases {
        let mut matched = match_all;
        for (pattern, include) in &parsed {
            if *include {
                if !matched {
                    matched = *pattern == "_all" || glob_match(pattern, alias);
                }
            } else if matched {
                matched = !glob_match(pattern, alias);
            }
        }
        if matched {
            out.push((alias, am));
        }
    }
    out
}

/// IndicesAliasesResponse.AliasActionResult
struct ActionResult {
    indices: Vec<String>,
    action: AliasActions,
    error: Option<EsException>,
}

/// TransportIndicesAliasesAction.masterOperation +
/// MetadataIndexAliasesService, then the response.
fn execute_alias_actions(node: &Node, actions: Vec<AliasActions>, ack_timeout: Option<i64>) -> Result<Response, EsException> {
    let (acknowledged, results) = run_alias_actions(node, actions, ack_timeout)?;
    let errors = results.iter().any(|r| r.error.is_some());
    let mut body = format!(r#"{{"acknowledged":{acknowledged},"errors":{errors}"#);
    if errors {
        let rendered: Vec<String> = results
            .iter()
            .map(|r| {
                let mut indices = r.indices.clone();
                indices.sort();
                let mut s = format!(
                    r#"{{"action":{{"type":{},"indices":[{}],"aliases":[{}]}},"status":{}"#,
                    string(r.action.kind.field_name()),
                    indices.iter().map(|i| string(i)).collect::<Vec<_>>().join(","),
                    r.action.original_aliases.iter().map(|a| string(a)).collect::<Vec<_>>().join(","),
                    r.error.as_ref().map_or(200, |e| e.status)
                );
                if let Some(e) = &r.error {
                    s.push_str(&format!(r#","error":{{{}}}"#, crate::rest::exception_fields(e, false)));
                }
                s.push('}');
                s
            })
            .collect();
        body.push_str(&format!(r#","action_results":[{}]"#, rendered.join(",")));
    }
    body.push('}');
    Ok(Response::json(200, body))
}

/// The alias actions a joined node forwards, run as the elected master
/// runs them (TransportAction.execute: validate, then masterOperation):
/// whether they were acknowledged, and for each action, in order, the
/// indices it resolved to and its error
pub(crate) fn run_wire_alias_actions(
    node: &Node,
    wire: &[es_transport::indices_aliases::AliasAction],
    ack_timeout: Option<i64>,
) -> Result<(bool, Vec<(Vec<String>, Option<EsException>)>), EsException> {
    if wire.is_empty() {
        return Err(EsException::validation(&["Must specify at least one alias action".to_string()]));
    }
    let actions = wire
        .iter()
        .map(|w| AliasActions {
            kind: match w.kind {
                0 => ActionType::Add,
                1 => ActionType::Remove,
                _ => ActionType::RemoveIndex,
            },
            indices: Some(w.indices.clone()),
            aliases: w.aliases.clone(),
            original_aliases: w.original_aliases.clone(),
            filter: w.filter.clone(),
            routing: w.routing.clone(),
            index_routing: w.index_routing.clone(),
            search_routing: w.search_routing.clone(),
            write_index: w.write_index,
            is_hidden: w.is_hidden,
            must_exist: w.must_exist,
        })
        .collect();
    let (acknowledged, results) = run_alias_actions(node, actions, ack_timeout)?;
    // one result per action, in the actions' order
    debug_assert_eq!(results.len(), wire.len());
    Ok((acknowledged, results.into_iter().map(|r| (r.indices, r.error)).collect()))
}

/// TransportIndicesAliasesAction.masterOperation +
/// MetadataIndexAliasesService: whether the update was acknowledged, and
/// one result per action, in order
fn run_alias_actions(node: &Node, actions: Vec<AliasActions>, ack_timeout: Option<i64>) -> Result<(bool, Vec<ActionResult>), EsException> {
    let project = Project::from_node(node)?;
    // TransportIndicesAliasesAction.checkBlock: the actions' index
    // expressions as given (a wildcard names no blocked index)
    let mut named: Vec<String> = Vec::new();
    for action in &actions {
        for index in action.indices.iter().flatten() {
            if !named.contains(index) {
                named.push(index.clone());
            }
        }
    }
    project.check_blocks(BlockLevel::MetadataWrite, &named)?;
    let mut final_actions: Vec<AliasAction> = Vec::new();
    let mut results: Vec<ActionResult> = Vec::new();
    let mut aliases = JavaHashSet::new();
    for action in actions {
        let indices = action.indices.clone().expect("validated");
        let mut removed = 0usize;
        let mut resolved_indices: Vec<String> = Vec::new();
        let data_streams = data_stream_names(&project, UPDATE_ALIASES_OPTIONS, &indices)?;
        let concrete = if !data_streams.is_empty() {
            let non_backing: Vec<String> = concrete_index_names(&project, UPDATE_ALIASES_OPTIONS, true, &indices)?
                .into_iter()
                .filter(|i| project.indices.get(i).is_none_or(|m| m.data_stream.is_none()))
                .collect();
            match action.kind {
                ActionType::Add => {
                    // parameters data stream aliases don't support
                    for (set, name) in [
                        (action.routing.is_some(), "routing"),
                        (action.index_routing().is_some(), "index_routing"),
                        (action.search_routing().is_some(), "search_routing"),
                        (action.is_hidden.is_some(), "is_hidden"),
                    ] {
                        if set {
                            return Err(EsException::illegal_argument(format!(
                                "aliases that point to data streams don't support {name}"
                            )));
                        }
                    }
                    if !non_backing.is_empty() {
                        return Err(EsException::illegal_argument(format!(
                            "expressions [{}] that match with both data streams and regular indices are disallowed",
                            indices.join(", ")
                        )));
                    }
                    for ds in &data_streams {
                        for alias in concrete_data_stream_aliases(&action, &project, ds) {
                            final_actions.push(AliasAction::AddDataStreamAlias {
                                alias,
                                data_stream: ds.clone(),
                                write_data_stream: action.write_index,
                                filter: action.filter.clone(),
                            });
                        }
                    }
                    results.push(ActionResult { indices: data_streams, action, error: None });
                    continue;
                }
                ActionType::Remove => {
                    for ds in &data_streams {
                        for alias in concrete_data_stream_aliases(&action, &project, ds) {
                            final_actions.push(AliasAction::RemoveDataStreamAlias {
                                alias,
                                data_stream: ds.clone(),
                                must_exist: action.must_exist,
                            });
                            removed += 1;
                        }
                    }
                    if non_backing.is_empty() {
                        let error = (removed == 0).then(|| aliases_not_found(&action.original_aliases));
                        results.push(ActionResult { indices: data_streams, action, error });
                        continue;
                    }
                    // regular indices match as well: removing from both
                    // is allowed
                    resolved_indices.extend(data_streams);
                }
                ActionType::RemoveIndex => {
                    return Err(EsException::illegal_argument(format!("Unsupported action [{}]", action.kind.constant())));
                }
            }
            non_backing
        } else {
            concrete_index_names(&project, UPDATE_ALIASES_OPTIONS, false, &indices)?
        };
        for index in &concrete {
            if let Some(ds) = project.indices[index].data_stream.as_deref() {
                return Err(EsException::illegal_argument(format!(
                    "The provided expressions [{}] match a backing index belonging to data stream [{ds}]. Data stream backing indices don't support aliases.",
                    indices.join(",")
                )));
            }
        }
        for a in &action.original_aliases {
            aliases.insert(a);
        }
        for index in &concrete {
            match action.kind {
                ActionType::Add => {
                    for alias in &action.aliases {
                        let resolved = resolve_date_math(alias)?;
                        final_actions.push(AliasAction::Add {
                            index: index.clone(),
                            alias: resolved,
                            metadata: AliasMetadata {
                                filter: action.filter.clone().map(String::into_bytes),
                                index_routing: action.index_routing().cloned(),
                                search_routing: action.search_routing().cloned(),
                                write_index: action.write_index,
                                is_hidden: action.is_hidden,
                            },
                        });
                    }
                }
                ActionType::Remove => {
                    // concreteAliases: remove expands alias wildcards
                    let mut names: Vec<String> =
                        find_aliases(&project, &action.aliases, index).into_iter().map(|(n, _)| n.clone()).collect();
                    if names.is_empty() && action.must_exist == Some(true) {
                        names = action.aliases.clone();
                    }
                    for alias in names {
                        final_actions.push(AliasAction::Remove { index: index.clone(), alias, must_exist: action.must_exist });
                        removed += 1;
                    }
                }
                ActionType::RemoveIndex => final_actions.push(AliasAction::RemoveIndex { index: index.clone() }),
            }
        }
        let error = (action.kind == ActionType::Remove && removed == 0)
            .then(|| aliases_not_found(&action.original_aliases));
        resolved_indices.extend(concrete);
        results.push(ActionResult { indices: resolved_indices, action, error });
    }
    if final_actions.is_empty() && !results.is_empty() {
        let names: Vec<String> = aliases.iter().map(str::to_string).collect();
        return Err(aliases_not_found(&names));
    }
    let indices = node.indices_service()?;
    let started = std::time::Instant::now();
    let published = indices.update_aliases(&final_actions, &validate_alias_filter)?;
    Ok((crate::ack::acknowledged(ack_timeout, published, started.elapsed()), results))
}

// -------------------------------------------------------------- handlers

/// RestIndicesAliasesAction: POST /_aliases
pub fn update_aliases(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let ack_timeout = req.param_as_time("timeout")?;
    let body = req.required_content()?;
    let root = parse_json(body).map_err(body_parse_error)?;
    let actions = parse_update_aliases(&root)?;
    if actions.is_empty() {
        return Err(EsException::illegal_argument("No action specified"));
    }
    req.finish_prepare()?;
    execute_alias_actions(node, actions, ack_timeout)
}

/// RestIndexPutAliasAction: PUT|POST /{index}/_alias/{name} and friends.
/// The body is read token by token: a field name applies to every value
/// after it, nested objects included.
pub fn put_alias(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let mut indices = split_string_by_comma(&req.param("index").unwrap_or_default());
    let mut alias = req.param("name");
    let mut filter: Option<Value> = None;
    let mut routing: Option<String> = None;
    let mut index_routing: Option<String> = None;
    let mut search_routing: Option<String> = None;
    let mut write_index: Option<bool> = None;
    if req.has_content() {
        let root = parse_json(req.content()).map_err(body_parse_error)?;
        let mut c = Cursor::new(&root);
        if c.next().is_none() {
            return Err(EsException::illegal_argument("No index alias is specified"));
        }
        let mut current: Option<String> = None;
        while let Some(t) = c.next() {
            let (kind, text, loc) = (t.kind, t.text.clone(), t.loc);
            match kind {
                Kind::FieldName => current = text,
                k if k.is_value() => {
                    let text = text.unwrap_or_default();
                    match current.as_deref() {
                        Some("index") => indices = split_string_by_comma(&text),
                        Some("alias") => alias = Some(text),
                        Some("routing") => routing = Some(text),
                        Some("indexRouting" | "index-routing" | "index_routing") => index_routing = Some(text),
                        Some("searchRouting" | "search-routing" | "search_routing") => search_routing = Some(text),
                        Some("is_write_index") => write_index = Some(c.boolean_value()?),
                        f => return Err(EsException::illegal_argument(format!("Unsupported field [{}]", f.unwrap_or("null")))),
                    }
                }
                Kind::StartObject => {
                    if current.as_deref() == Some("filter") {
                        filter = Some(c.map_ordered());
                    }
                }
                Kind::EndObject => {}
                other => return Err(EsException::parsing(loc.0, loc.1, format!("Unexpected token [{}]", other.name()))),
            }
        }
    }
    let _master_timeout = req.param_as_time("master_timeout")?;
    let ack_timeout = req.param_as_time("timeout")?;
    req.finish_prepare()?;
    let mut action = AliasActions::new(ActionType::Add);
    action.set_indices(indices)?;
    action.alias(alias)?;
    action.routing = routing;
    if search_routing.is_some() {
        action.search_routing = search_routing;
    }
    if index_routing.is_some() {
        action.index_routing = index_routing;
    }
    if let Some(f) = &filter {
        action.filter = filter_text(f);
    }
    action.write_index = write_index;
    action.validate()?;
    execute_alias_actions(node, vec![action], ack_timeout)
}

/// RestIndexDeleteAliasesAction: DELETE /{index}/_alias/{name}
pub fn delete_alias(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let indices = split_string_by_comma(&req.param("index").unwrap_or_default());
    let aliases = split_string_by_comma(&req.param("name").unwrap_or_default());
    let _master_timeout = req.param_as_time("master_timeout")?;
    let ack_timeout = req.param_as_time("timeout")?;
    req.finish_prepare()?;
    let mut action = AliasActions::new(ActionType::Remove);
    action.set_indices(indices)?;
    action.set_aliases(aliases)?;
    action.validate()?;
    execute_alias_actions(node, vec![action], ack_timeout)
}

/// IndicesOptions.STRICT_EXPAND_OPEN_CLOSED_HIDDEN_NO_SELECTORS
/// (GetAliasesRequest.DEFAULT_INDICES_OPTIONS)
pub(crate) const GET_ALIASES_OPTIONS: IndicesOptions = IndicesOptions {
    ignore_unavailable: false,
    match_open: true,
    match_closed: true,
    include_hidden: true,
    allow_no_indices: true,
    allow_alias_to_multiple_indices: true,
    allow_closed_indices: true,
    allow_selectors: false,
    include_failure_indices: false,
    ignore_throttled: false,
    ignore_aliases: false,
};

/// RestGetAliasesAction.computeMissingAliases: the explicitly requested
/// aliases (no wildcard, not excluded later) not in the result, sorted.
fn missing_aliases(requested: &[String], returned: &BTreeSet<String>) -> BTreeSet<String> {
    let mut missing = BTreeSet::new();
    if requested.is_empty() {
        return missing;
    }
    let first_wildcard = requested.iter().position(|a| is_simple_match_pattern(a)).unwrap_or(requested.len());
    for (i, alias) in requested.iter().enumerate() {
        if alias == "_all" || is_simple_match_pattern(alias) || (i > first_wildcard && alias.starts_with('-')) {
            continue;
        }
        let mut j = (i + 1).max(first_wildcard);
        while j < requested.len() {
            if let Some(excluded) = requested[j].strip_prefix('-') {
                if glob_match(excluded, alias) || excluded == "_all" {
                    break;
                }
            }
            j += 1;
        }
        if j == requested.len() && !returned.contains(alias) {
            missing.insert(alias.clone());
        }
    }
    missing
}

/// TransportGetAliasesAction: findAliases over the concrete indices, then
/// postProcess's HashMap (the indices with aliases first, then, when no
/// alias was named, the other indices outside data streams), in its
/// iteration order.
pub(crate) fn aliases_by_index<'p>(
    project: &'p Project,
    aliases: &[String],
    concrete: &'p [String],
) -> Vec<(&'p str, Vec<(&'p String, &'p AliasMetadata)>)> {
    let mut found: Vec<(&str, Vec<(&String, &AliasMetadata)>)> = Vec::new();
    for index in concrete {
        let matched = find_aliases(project, aliases, index);
        if !matched.is_empty() {
            found.push((index, matched));
        }
    }
    let with_aliases = found.len();
    let mut map = if with_aliases == 0 {
        JavaHashSet::new()
    } else {
        JavaHashSet::with_capacity(((with_aliases as f64) / 0.75).ceil() as usize)
    };
    for (index, _) in &found {
        map.insert(index);
    }
    let no_aliases_named = aliases.is_empty();
    for index in concrete {
        if project.indices[index].data_stream.is_some() {
            continue;
        }
        if no_aliases_named && !found.iter().any(|(i, _)| i == index) {
            map.insert(index);
            found.push((index, Vec::new()));
        }
    }
    let order: Vec<String> = map.iter().map(str::to_string).collect();
    order
        .iter()
        .map(|index| {
            let at = found.iter().position(|(i, _)| i == index).expect("in the map");
            (found[at].0, std::mem::take(&mut found[at].1))
        })
        .collect()
}

/// RestGetAliasesAction + TransportGetAliasesAction: GET|HEAD /_alias,
/// /_alias/{name}, /{index}/_alias, /{index}/_alias/{name}.
pub fn get_alias(node: &Node, req: &RestRequest, head: bool) -> Result<Response, EsException> {
    let names_provided = req.has_param("name");
    // paramAsStringArrayOrEmptyIfAll
    let mut aliases = split_string_by_comma(&req.param("name").unwrap_or_default());
    if aliases.len() == 1 && (aliases[0] == "_all" || aliases[0] == "*") {
        aliases.clear();
    }
    let indices = split_string_by_comma(&req.param("index").unwrap_or_default());
    let options = IndicesOptions::from_request(req, GET_ALIASES_OPTIONS)?;
    let _master_timeout = req.param_as_time("master_timeout")?;
    // REST API version 8 still takes `local`, read for validation only
    if req.media.rest_api_version == Some(8) && req.has_param("local") {
        let local = req.param_as_bool("local", false)?;
        es_data::header_warning::add_warning(&format!(
            "the [?local={local}] query parameter to get-aliases requests has no effect and will be removed in a future version"
        ));
    }
    req.finish_prepare()?;
    let project = Project::from_node(node)?;
    let concrete = concrete_index_names(&project, options, true, &indices)?;
    // TransportGetAliasesAction.checkBlock
    project.check_blocks(BlockLevel::MetadataRead, &concrete)?;
    let found = aliases_by_index(&project, &aliases, &concrete);
    // postProcess -> findDataStreamAliases: the requested data streams with
    // the data stream aliases pointing to them that the names match, each
    // list sorted by name (the data streams in name order: an
    // ImmutableOpenMap, whose order is the JVM's)
    let mut requested_streams = data_stream_names(&project, options, &indices)?;
    requested_streams.sort();
    let mut ds_found: Vec<(String, Vec<&crate::resolver::AliasInfo>)> = Vec::new();
    for ds in requested_streams {
        let matched: Vec<&crate::resolver::AliasInfo> = project
            .aliases
            .values()
            .filter(|a| a.data_stream && a.data_streams.contains(&ds) && find_alias_name_matches(&aliases, &a.name))
            .collect();
        if !matched.is_empty() {
            ds_found.push((ds, matched));
        }
    }
    let mut displayed: BTreeSet<&str> = BTreeSet::new();
    let mut returned: BTreeSet<String> = BTreeSet::new();
    if names_provided {
        for (index, list) in &found {
            if !list.is_empty() {
                displayed.insert(index);
                returned.extend(list.iter().map(|(a, _)| (*a).clone()));
            }
        }
        for (_, list) in &ds_found {
            returned.extend(list.iter().map(|a| a.name.clone()));
        }
    }
    let missing = missing_aliases(&aliases, &returned);
    let mut fields: Vec<String> = Vec::new();
    let status = if missing.is_empty() {
        200
    } else {
        let names: Vec<&str> = missing.iter().map(String::as_str).collect();
        let message = if missing.len() == 1 {
            format!("alias [{}] missing", names.join(","))
        } else {
            format!("aliases [{}] missing", names.join(","))
        };
        fields.push(format!(r#""error":{}"#, string(&message)));
        fields.push(r#""status":404"#.to_string());
        404
    };
    for (index, list) in &found {
        if names_provided && !displayed.contains(index) {
            continue;
        }
        let rendered: Vec<String> = list.iter().map(|(a, am)| alias_xcontent(a, am)).collect();
        fields.push(format!(r#"{}:{{"aliases":{{{}}}}}"#, string(index), rendered.join(",")));
    }
    for (ds, list) in &ds_found {
        let rendered: Vec<String> = list
            .iter()
            .map(|a| {
                let mut members = Vec::new();
                if project.aliases[&a.name].write_index.as_ref().and_then(|w| project.indices.get(w)).and_then(|m| m.data_stream.as_ref())
                    == Some(ds)
                {
                    members.push(r#""is_write_index":true"#.to_string());
                }
                if let Some(f) = a.data_stream_filter(ds) {
                    members.push(format!(r#""filter":{}"#, String::from_utf8_lossy(f)));
                }
                format!("{}:{{{}}}", string(&a.name), members.join(","))
            })
            .collect();
        fields.push(format!(r#"{}:{{"aliases":{{{}}}}}"#, string(ds), rendered.join(",")));
    }
    let body = if head { String::new() } else { format!("{{{}}}", fields.join(",")) };
    Ok(Response::json(status, body))
}

/// findAliasInfo's pattern test for one alias name.
fn find_alias_name_matches(patterns: &[String], alias: &str) -> bool {
    let mut matched = patterns.is_empty();
    for p in patterns {
        match p.strip_prefix('-') {
            None => {
                if !matched {
                    matched = p == "_all" || glob_match(p, alias);
                }
            }
            Some(excluded) => {
                if matched {
                    matched = !glob_match(excluded, alias);
                }
            }
        }
    }
    matched
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_aliases(json: &str) -> Result<Vec<(String, AliasMetadata)>, String> {
        let v: Value = serde_json::from_str(json).unwrap();
        create_index_aliases(&v).map_err(|e| e.reason)
    }

    #[test]
    fn create_index_aliases_parse_token_by_token_like_elasticsearch() {
        // observed on Elasticsearch 9.6.0
        assert_eq!(create_aliases(r#"{"a1":"x"}"#).unwrap_err(), "No alias is specified");
        assert_eq!(create_aliases(r#"{"a1":null}"#).unwrap_err(), "No alias is specified");
        assert_eq!(create_aliases(r#"{"a1":"x","a2":{}}"#).unwrap_err(), "Unknown field [a2] in alias [a1]");
        assert_eq!(create_aliases(r#"{"a1":{"routing":1}}"#).unwrap_err(), "Unknown token [VALUE_NUMBER] in alias [a1]");
        assert_eq!(create_aliases(r#"{"a1":{"indexRouting":"x"}}"#).unwrap_err(), "Unknown field [indexRouting] in alias [a1]");
        assert_eq!(create_aliases(r#"{"a1":[]}"#).unwrap_err(), "Unknown token [END_ARRAY] in alias [a1]");
        let names = |r: Vec<(String, AliasMetadata)>| r.into_iter().map(|(n, _)| n).collect::<Vec<_>>();
        assert_eq!(names(create_aliases(r#"{"a1":{"routing":{}}}"#).unwrap()), ["a1"]);
        assert_eq!(names(create_aliases(r#"{"a1":{"routing":{},"is_hidden":true}}"#).unwrap()), ["a1", "is_hidden"]);
        let r = create_aliases(r#"{"a1":{"filter":{}}}"#).unwrap();
        assert_eq!(r[0].1.filter, None);
        // the filter is rebuilt from a HashMap: lt before gte
        let r = create_aliases(r#"{"a":{"filter":{"range":{"n":{"gte":1.5,"lt":10}}},"routing":"r","is_write_index":true}}"#).unwrap();
        assert_eq!(String::from_utf8(r[0].1.filter.clone().unwrap()).unwrap(), r#"{"range":{"n":{"lt":10,"gte":1.5}}}"#);
        assert_eq!((r[0].1.index_routing.as_deref(), r[0].1.search_routing.as_deref(), r[0].1.write_index), (Some("r"), Some("r"), Some(true)));
    }

    fn update_error(json: &str) -> String {
        let root = parse_json(json.as_bytes()).unwrap();
        let mut e = match parse_update_aliases(&root) {
            Err(e) => e,
            Ok(a) => panic!("parsed {} actions", a.len()),
        };
        let mut chain = vec![format!("{}: {}", e.error_type, e.reason)];
        while let Some(c) = e.caused_by.take() {
            chain.push(format!("{}: {}", c.error_type, c.reason));
            e = *c;
        }
        chain.join(" / ")
    }

    #[test]
    fn alias_actions_fail_like_elasticsearch() {
        // observed on Elasticsearch 9.6.0
        assert_eq!(
            update_error(r#"{"actions":[{"add":{"index":"zzx"}}]}"#),
            "x_content_parse_exception: [1:36] [aliases] failed to parse field [actions] / illegal_argument_exception: One of [alias] or [aliases] is required"
        );
        assert_eq!(
            update_error(r#"{"actions":[{"add":{"index":"zzx","alias":"a"},"remove":{"index":"zzx","alias":"a"}}]}"#),
            "x_content_parse_exception: [1:84] [aliases] failed to parse field [actions] / x_content_parse_exception: Failed to build [alias_action] after last required field arrived / illegal_argument_exception: Too many operations declared on operation entry"
        );
        assert_eq!(
            update_error(r#"{"actions":[{"add":{"index":"zzx","alias":"a","bogus":1}}]}"#),
            "x_content_parse_exception: [1:55] [aliases] failed to parse field [actions] / x_content_parse_exception: [1:55] [alias_action] failed to parse field [add] / x_content_parse_exception: [1:47] [add] unknown field [bogus]"
        );
        assert_eq!(
            update_error(r#"{"actions":[{"add":{"index":"zzx","indices":["y"],"alias":"a"}}]}"#),
            "x_content_parse_exception: [1:49] [aliases] failed to parse field [actions] / x_content_parse_exception: [1:49] [alias_action] failed to parse field [add] / x_content_parse_exception: [1:49] [add] failed to parse field [indices] / illegal_argument_exception: Only one of [index] and [indices] is supported"
        );
        assert_eq!(
            update_error(r#"{"actions":[{"remove":{"index":"zzx","alias":"a","filter":{}}}]}"#),
            "x_content_parse_exception: [1:59] [aliases] failed to parse field [actions] / x_content_parse_exception: [1:59] [alias_action] failed to parse field [remove] / x_content_parse_exception: [1:50] [remove] unknown field [filter]"
        );
        assert_eq!(
            update_error(r#"{"actions":[{"add":{"index":"zzx","alias":"a","is_write_index":"maybe"}}]}"#),
            "x_content_parse_exception: [1:64] [aliases] failed to parse field [actions] / x_content_parse_exception: [1:64] [alias_action] failed to parse field [add] / x_content_parse_exception: [1:64] [add] failed to parse field [is_write_index] / illegal_argument_exception: Failed to parse value [maybe] as only [true] or [false] are allowed."
        );
        assert_eq!(
            update_error(r#"{"actions":[{"bogus":{}}]}"#),
            "x_content_parse_exception: [1:22] [aliases] failed to parse field [actions] / x_content_parse_exception: [1:14] [alias_action] unknown field [bogus]"
        );
        assert_eq!(
            update_error(r#"{"actions":[{"add":{"index":"","alias":"a"}}]}"#),
            "x_content_parse_exception: [1:29] [aliases] failed to parse field [actions] / x_content_parse_exception: [1:29] [alias_action] failed to parse field [add] / x_content_parse_exception: [1:29] [add] failed to parse field [index] / illegal_argument_exception: [index] can't be empty string"
        );
        assert_eq!(
            update_error(r#"{"actions":[{"add":{"index":"zzx","alias":"a","routing":null}}]}"#),
            "x_content_parse_exception: [1:57] [aliases] failed to parse field [actions] / x_content_parse_exception: [1:57] [alias_action] failed to parse field [add] / x_content_parse_exception: [1:57] [add] routing doesn't support values of type: VALUE_NULL"
        );
        assert_eq!(
            update_error(r#"{"actions":[{}]}"#),
            "x_content_parse_exception: [1:15] [aliases] failed to parse field [actions] / null_pointer_exception: Cannot invoke \"org.elasticsearch.action.admin.indices.alias.IndicesAliasesRequest$AliasActions.validate()\" because \"aliasAction\" is null"
        );
        assert_eq!(
            update_error(r#"{"actions":[{"remove_index":{"index":"zzx","alias":"a"}}]}"#),
            "x_content_parse_exception: [1:52] [aliases] failed to parse field [actions] / x_content_parse_exception: [1:52] [alias_action] failed to parse field [remove_index] / x_content_parse_exception: [1:52] [remove_index] failed to parse field [alias] / illegal_argument_exception: [alias] is unsupported for [REMOVE_INDEX]"
        );
        assert_eq!(
            update_error(r#"{"actions":[{"add":{"index":"zzx","alias":"a","filter":"x"}}]}"#),
            "x_content_parse_exception: [1:56] [aliases] failed to parse field [actions] / x_content_parse_exception: [1:56] [alias_action] failed to parse field [add] / x_content_parse_exception: [1:56] [add] filter doesn't support values of type: VALUE_STRING"
        );
        assert_eq!(update_error(r#"{"bogus":1}"#), "x_content_parse_exception: [1:2] [aliases] unknown field [bogus]");
        // one object stands for a list of one; a string is a list of one alias
        let root = parse_json(br#"{"actions":{"add":{"index":"i","aliases":"a","routing":1}}}"#).unwrap();
        let actions = parse_update_aliases(&root).unwrap();
        assert_eq!((actions[0].aliases.clone(), actions[0].routing.clone()), (vec!["a".to_string()], Some("1".to_string())));
    }

    #[test]
    fn missing_aliases_follow_exclusions() {
        let req = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let none = BTreeSet::new();
        assert_eq!(missing_aliases(&req(&["zznope", "zznope2", "zz*"]), &none).into_iter().collect::<Vec<_>>(), ["zznope", "zznope2"]);
        assert!(missing_aliases(&req(&["a", "*", "-a"]), &none).is_empty());
        assert_eq!(missing_aliases(&req(&["a", "-a"]), &none).into_iter().collect::<Vec<_>>(), ["-a", "a"]);
    }
}
