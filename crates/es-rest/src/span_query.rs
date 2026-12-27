// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/SearchAsYouTypeFieldMapper.java
//     (spanPrefixQuery)
//   server/src/main/java/org/elasticsearch/index/query/{SpanQueryBuilder,
//   SpanTermQueryBuilder,SpanOrQueryBuilder,SpanNearQueryBuilder,
//   SpanNotQueryBuilder,SpanFirstQueryBuilder,SpanContainingQueryBuilder,
//   SpanWithinQueryBuilder,SpanMultiTermQueryBuilder,
//   FieldMaskingSpanQueryBuilder,BaseTermQueryBuilder}.java
//   server/src/main/java/org/elasticsearch/index/query/AbstractQueryBuilder.java
//     (toQuery: the boost a span query takes, the named query it registers;
//     throwParsingExceptionOnMultipleFields)
//   server/src/main/java/org/elasticsearch/index/mapper/TextFieldMapper.java
//     (TextFieldType.spanPrefixQuery)
//   server/src/main/java/org/elasticsearch/index/query/{PrefixQueryBuilder,
//   WildcardQueryBuilder,FuzzyQueryBuilder}.java (doIndexMetadataRewrite /
//   doRewrite: an unmapped field rewrites to match_none)
//
// The span queries: each builder's fromXContent first (the whole query is
// parsed before any part is built, so a parse failure anywhere comes
// before a build failure), then doToQuery against the mapping. A nested
// span clause keeps the default boost (checkNoBoost); a span clause with a
// name registers its span query as a named query, as every builder's
// toQuery does.

use std::sync::Arc;

use core_codec_lucene::multi_term::TermSelector;
use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::search::{CustomQuery, MultiTermError, Query, ReaderRewrite, RewriteMethod};
use core_codec_lucene::spans::{SpanCustom, SpanQuery, SpanRewrite};
use serde_json::{Map, Value};

use crate::dsl::{
    boost_value, err, is_parse_failure, name_text, named, parse_inner, parse_named, to_query_failure,
    unsupported, Cx, DslError, FieldKind, FieldTypes,
};
use crate::multi_term::{boolean_value, int_value};

/// The names SearchModule registers span query builders under
/// (FieldMaskingSpanQueryBuilder's deprecated name included).
pub(crate) const SPAN_QUERIES: &[&str] = &[
    "span_term",
    "span_or",
    "span_near",
    "span_gap",
    "span_not",
    "span_first",
    "span_containing",
    "span_within",
    "span_multi",
    "span_field_masking",
    "field_masking_span",
];

/// FieldMaskingSpanQueryBuilder.NAME.getPreferredName()
const MASKING: &str = "span_field_masking";

/// A span query builder as fromXContent left it.
#[derive(Debug)]
struct Node {
    kind: Kind,
    boost: f32,
    name: Option<String>,
}

#[derive(Debug)]
enum Kind {
    Term { field: String, value: String, raw: Value },
    Or(Vec<Node>),
    Near { clauses: Vec<Node>, slop: i32, in_order: bool },
    /// SpanGapQueryBuilder: a clause of a span_near only (its toQuery
    /// throws UnsupportedOperationException)
    Gap { field: String, width: i32 },
    Not { include: Box<Node>, exclude: Box<Node>, pre: i32, post: i32 },
    First { inner: Box<Node>, end: i32 },
    Containing { big: Box<Node>, little: Box<Node> },
    Within { big: Box<Node>, little: Box<Node> },
    Multi(Multi),
    Masking { inner: Box<Node>, field: String },
}

/// The multi-term query a span_multi wraps.
#[derive(Debug)]
struct Multi {
    /// MultiTermQueryBuilder.fieldName()
    field: String,
    /// the wrapped query's toString(), as far as its body tells it
    query_string: String,
    inner: MultiInner,
    /// the query object as given (`{name: body}`)
    json: Value,
}

#[derive(Debug)]
enum MultiInner {
    /// a prefix query: the field type's spanPrefixQuery of its value and
    /// rewrite (the builder's own query is never built)
    Prefix { value: String, rewrite: Option<String> },
    /// a wildcard, regexp, fuzzy or range query, built as it is
    /// elsewhere (its failure kept for the build)
    Built(Result<Query, DslError>),
}

/// A span query by its name (the top of a span tree): parsed, then built.
pub(crate) fn parse(name: &str, body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let node = parse_node(name, body, types, cx)?;
    if let Kind::Gap { .. } = node.kind {
        // InnerHitContextBuilder.extractInnerHits refuses a builder that
        // is not an AbstractQueryBuilder: the shard fails as the search
        // (or a compound query holding the gap) is set up
        return Ok(Query::Custom(CustomQuery(Arc::new(GapOutsideNear))));
    }
    match build(&node, types, cx)? {
        Some(q) => Ok(q),
        // SearchExecutionContext.toQuery: a builder that built no query
        // (a span_near of a single gap) matches nothing
        None => Ok(Query::MatchNone),
    }
}

/// A span_gap outside a span_near: the IllegalStateException the shard
/// fails with.
#[derive(Debug, PartialEq)]
struct GapOutsideNear;

impl ReaderRewrite for GapOutsideNear {
    fn rewrite(&self, _reader: &mut IndexReader) -> Result<Query, BoxErr> {
        Err(Box::new(MultiTermError::IllegalState(
            "provided query builder [class org.elasticsearch.index.query.SpanNearQueryBuilder$SpanGapQueryBuilder] \
             class should inherit from AbstractQueryBuilder, but it doesn't"
                .to_string(),
        )))
    }

    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<Self>().is_some()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

// ---------------- fromXContent ----------------

fn parsing(reason: impl Into<String>) -> DslError {
    err("parsing_exception", reason)
}

fn illegal(reason: impl Into<String>) -> DslError {
    err("illegal_argument_exception", reason)
}

fn not_supported(q: &str, key: &str) -> DslError {
    parsing(format!("[{q}] query does not support [{key}]"))
}

/// What an inner query object held: a span query builder, or another
/// query (parsed: its own parse failure comes first).
enum Inner {
    Span(Node),
    Other,
}

/// parseInnerQueryBuilder of a clause.
fn inner(v: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Inner, DslError> {
    parse_inner(v, cx, |name, body, cx| {
        if SPAN_QUERIES.contains(&name.as_str()) {
            parse_node(name, body, types, cx).map(Inner::Span)
        } else {
            match parse_named(name, body, types, cx) {
                Err(e) if is_parse_failure(&e) => Err(e),
                _ => Ok(Inner::Other),
            }
        }
    })
}

/// A clause that has to be a span query, its boost the default
/// (checkNoBoost; a gap has no boost to check).
fn span_clause(v: &Value, q: &str, key: &str, types: &FieldTypes, cx: &mut Cx) -> Result<Node, DslError> {
    let type_error = || parsing(format!("{q} [{key}] must be of type span query"));
    span_clause_with(v, q, key, type_error, types, cx)
}

fn span_clause_with(
    v: &Value,
    q: &str,
    key: &str,
    type_error: impl FnOnce() -> DslError,
    types: &FieldTypes,
    cx: &mut Cx,
) -> Result<Node, DslError> {
    match inner(v, types, cx)? {
        Inner::Span(node) => {
            if node.boost != 1.0 {
                return Err(parsing(format!(
                    "{q} [{key}] as a nested span clause can't have non-default boost value [{}]",
                    es_data::java_fmt::java_float(node.boost)
                )));
            }
            Ok(node)
        }
        Inner::Other => Err(type_error()),
    }
}

/// The standard fields as each span builder reads them: `boost`
/// (parser.floatValue()) and `_name` (parser.text()).
fn standard(q: &str, key: &str, v: &Value, boost: &mut f32, name: &mut Option<String>) -> Result<bool, DslError> {
    match key {
        "boost" => *boost = boost_value(q, v)?,
        "_name" => *name = Some(name_text(q, v)?),
        _ => return Ok(false),
    }
    Ok(true)
}

/// The builder's boost(), once it is constructed (a negative boost fails).
fn finish(q: &str, kind: Kind, boost: f32, name: Option<String>) -> Result<Node, DslError> {
    if boost < 0.0 || (boost == 0.0 && boost.is_sign_negative()) {
        // checkNegativeBoost: the builder as it is then, its boost and
        // name not yet set
        return Err(match render_kind(&kind, 1.0, None) {
            Some(json) => illegal(crate::query_builder_json::boost_message(&json)),
            None => unsupported(format!("a negative [boost] on a [{q}] query holding queries that cannot be printed is not supported yet")),
        });
    }
    Ok(Node { kind, boost, name })
}

/// AbstractQueryBuilder.toXContent of a span builder, compact.
fn render_node(node: &Node) -> Option<String> {
    render_kind(&node.kind, node.boost, node.name.as_deref())
}

fn render_kind(kind: &Kind, boost: f32, name: Option<&str>) -> Option<String> {
    let s = |v: &str| crate::json::value(&Value::String(v.to_string()));
    let list = |nodes: &[Node]| -> Option<String> {
        Some(nodes.iter().map(render_node).collect::<Option<Vec<_>>>()?.join(","))
    };
    // boostAndQueryNameToXContent
    let mut tail = String::new();
    if boost != 1.0 {
        tail.push_str(&format!(",\"boost\":{}", es_data::java_fmt::java_float(boost)));
    }
    if let Some(n) = name {
        tail.push_str(&format!(",\"_name\":{}", s(n)));
    }
    let (q, inner) = match kind {
        Kind::Term { field, raw, .. } => {
            return Some(format!("{{\"span_term\":{{{}:{{\"value\":{}{tail}}}}}}}", s(field), crate::json::value(raw)));
        }
        Kind::Gap { field, width } => return Some(format!("{{\"span_gap\":{{{}:{width}}}}}", s(field))),
        Kind::Or(c) => ("span_or", format!("\"clauses\":[{}]", list(c)?)),
        Kind::Near { clauses, slop, in_order } => {
            ("span_near", format!("\"clauses\":[{}],\"slop\":{slop},\"in_order\":{in_order}", list(clauses)?))
        }
        Kind::Not { include, exclude, pre, post } => {
            let mut o = format!("\"include\":{},\"exclude\":{}", render_node(include)?, render_node(exclude)?);
            if *pre != 0 {
                o.push_str(&format!(",\"pre\":{pre}"));
            }
            if *post != 0 {
                o.push_str(&format!(",\"post\":{post}"));
            }
            ("span_not", o)
        }
        Kind::First { inner, end } => ("span_first", format!("\"match\":{},\"end\":{end}", render_node(inner)?)),
        Kind::Containing { big, little } => {
            ("span_containing", format!("\"big\":{},\"little\":{}", render_node(big)?, render_node(little)?))
        }
        Kind::Within { big, little } => {
            ("span_within", format!("\"big\":{},\"little\":{}", render_node(big)?, render_node(little)?))
        }
        Kind::Multi(m) => ("span_multi", format!("\"match\":{}", crate::query_builder_json::render_query(&m.json)?)),
        Kind::Masking { inner, field } => {
            (MASKING, format!("\"query\":{},\"field\":{}", render_node(inner)?, s(field)))
        }
    };
    Some(format!("{{\"{q}\":{{{inner}{tail}}}}}"))
}

fn object<'a>(q: &str, body: &'a Value) -> Result<&'a Map<String, Value>, DslError> {
    body.as_object().ok_or_else(|| parsing(format!("[{q}] query malformed, no start_object after query name")))
}

fn parse_node(name: &str, body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Node, DslError> {
    match name {
        "span_term" => parse_term(body),
        "span_gap" => parse_gap(body),
        "span_or" => parse_or(body, types, cx),
        "span_near" => parse_near(body, types, cx),
        "span_not" => parse_not(body, types, cx),
        "span_first" => parse_first(body, types, cx),
        "span_containing" | "span_within" => parse_contain(name, body, types, cx),
        "span_multi" => parse_multi(body, types, cx),
        _ => {
            // NamedXContentRegistry: the deprecated name of the masking
            // query (ParseField.match, no parser name)
            if name == "field_masking_span" {
                es_data::header_warning::add_warning(
                    "Deprecated field [field_masking_span] used, expected [span_field_masking] instead",
                );
            }
            parse_masking(body, types, cx)
        }
    }
}

/// maybeConvertToBytesRef(parser.objectBytes()) as text, as a text
/// field's term query reads it (BytesRefs.toBytesRef of the number or
/// boolean): None for null.
fn term_value(q: &str, key: &str, v: &Value) -> Result<Option<String>, DslError> {
    Ok(Some(match v {
        Value::Null => return Ok(None),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => i.to_string(),
            (_, Some(u)) => u.to_string(),
            _ => es_data::java_fmt::java_double(n.as_f64().unwrap_or(0.0)),
        },
        other => return Err(unsupported(format!("[{q}] a [{key}] of [{other}] is not supported yet"))),
    }))
}

/// AbstractQueryBuilder.throwParsingExceptionOnMultipleFields
fn multiple_fields(q: &str, first: &Option<String>, current: &str) -> Result<(), DslError> {
    match first {
        Some(f) => Err(parsing(format!("[{q}] query doesn't support multiple fields, found [{f}] and [{current}]"))),
        None => Ok(()),
    }
}

/// SpanTermQueryBuilder.fromXContent: `{"field": value}` or
/// `{"field": {"value"|"term": value, "boost", "_name"}}`.
fn parse_term(body: &Value) -> Result<Node, DslError> {
    const Q: &str = "span_term";
    let mut field: Option<String> = None;
    let mut value: Option<String> = None;
    let mut raw = Value::Null;
    let mut boost = 1.0f32;
    let mut name = None;
    for (key, v) in object(Q, body)? {
        multiple_fields(Q, &field, key)?;
        field = Some(key.clone());
        match v {
            Value::Object(o) => {
                for (k, v) in o {
                    match k.as_str() {
                        "term" | "value" => {
                            value = term_value(Q, k, v)?;
                            raw = v.clone();
                        }
                        _ if standard(Q, k, v, &mut boost, &mut name)? => {}
                        _ => return Err(not_supported(Q, k)),
                    }
                }
            }
            _ => {
                value = term_value(Q, key, v)?;
                raw = v.clone();
            }
        }
    }
    // BaseTermQueryBuilder's constructor
    let field = field.filter(|f| !f.is_empty()).ok_or_else(|| illegal("field name is null or empty"))?;
    let value = value.ok_or_else(|| illegal("value cannot be null"))?;
    finish(Q, Kind::Term { field, value, raw }, boost, name)
}

/// SpanGapQueryBuilder.fromXContent: `{"field": width}`.
fn parse_gap(body: &Value) -> Result<Node, DslError> {
    const Q: &str = "span_gap";
    let mut field: Option<String> = None;
    let mut width = 0;
    for (key, v) in object(Q, body)? {
        multiple_fields(Q, &field, key)?;
        field = Some(key.clone());
        match v {
            Value::Null => {}
            Value::Object(_) | Value::Array(_) => {
                return Err(unsupported(format!("[{Q}] a width of [{v}] is not supported yet")));
            }
            _ => width = int_value(Q, key, v)?,
        }
    }
    let field = field.filter(|f| !f.is_empty()).ok_or_else(|| illegal("[span_gap] field name is null or empty"))?;
    Ok(Node { kind: Kind::Gap { field, width }, boost: 1.0, name: None })
}

/// The clauses array of a span_or or span_near.
fn clauses(q: &str, key: &str, a: &[Value], types: &FieldTypes, cx: &mut Cx) -> Result<Vec<Node>, DslError> {
    a.iter().map(|v| span_clause(v, q, key, types, cx)).collect()
}

/// SpanOrQueryBuilder.fromXContent
fn parse_or(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Node, DslError> {
    const Q: &str = "span_or";
    let mut list = Vec::new();
    let mut boost = 1.0f32;
    let mut name = None;
    for (key, v) in object(Q, body)? {
        match v {
            Value::Array(a) if key == "clauses" => list.extend(clauses(Q, key, a, types, cx)?),
            Value::Array(_) => return Err(not_supported(Q, key)),
            _ if standard(Q, key, v, &mut boost, &mut name)? => {}
            _ => return Err(not_supported(Q, key)),
        }
    }
    if list.is_empty() {
        return Err(parsing("span_or must include [clauses]"));
    }
    finish(Q, Kind::Or(list), boost, name)
}

/// SpanNearQueryBuilder.fromXContent
fn parse_near(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Node, DslError> {
    const Q: &str = "span_near";
    let mut list = Vec::new();
    let mut slop = 0;
    let mut in_order = true;
    let mut boost = 1.0f32;
    let mut name = None;
    for (key, v) in object(Q, body)? {
        match v {
            Value::Array(a) if key == "clauses" => list.extend(clauses(Q, key, a, types, cx)?),
            // a value token
            Value::String(_) | Value::Number(_) | Value::Bool(_) => match key.as_str() {
                "in_order" => in_order = boolean_value(Q, key, v)?,
                "slop" => slop = int_value(Q, key, v)?,
                _ if standard(Q, key, v, &mut boost, &mut name)? => {}
                _ => return Err(not_supported(Q, key)),
            },
            _ => return Err(not_supported(Q, key)),
        }
    }
    if list.is_empty() {
        return Err(parsing("span_near must include [clauses]"));
    }
    finish(Q, Kind::Near { clauses: list, slop, in_order }, boost, name)
}

/// SpanNotQueryBuilder.fromXContent: `dist` sets both `pre` and `post`;
/// a negative one is 0.
fn parse_not(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Node, DslError> {
    const Q: &str = "span_not";
    let mut include = None;
    let mut exclude = None;
    let (mut dist, mut pre, mut post) = (None, None, None);
    let mut boost = 1.0f32;
    let mut name = None;
    for (key, v) in object(Q, body)? {
        match (key.as_str(), v) {
            ("include", Value::Object(_)) => include = Some(span_clause(v, Q, key, types, cx)?),
            ("exclude", Value::Object(_)) => exclude = Some(span_clause(v, Q, key, types, cx)?),
            (_, Value::Object(_)) => return Err(not_supported(Q, key)),
            ("dist", _) => dist = Some(int_value(Q, key, v)?),
            ("pre", _) => pre = Some(int_value(Q, key, v)?),
            ("post", _) => post = Some(int_value(Q, key, v)?),
            _ if standard(Q, key, v, &mut boost, &mut name)? => {}
            _ => return Err(not_supported(Q, key)),
        }
    }
    let include = include.ok_or_else(|| parsing("span_not must have [include] span query clause"))?;
    let exclude = exclude.ok_or_else(|| parsing("span_not must have [exclude] span query clause"))?;
    if dist.is_some() && (pre.is_some() || post.is_some()) {
        return Err(parsing("span_not can either use [dist] or [pre] & [post] (or none)"));
    }
    let (pre, post) = match dist {
        Some(d) => (d, d),
        None => (pre.unwrap_or(0), post.unwrap_or(0)),
    };
    let kind = Kind::Not { include: Box::new(include), exclude: Box::new(exclude), pre: pre.max(0), post: post.max(0) };
    finish(Q, kind, boost, name)
}

/// SpanFirstQueryBuilder.fromXContent
fn parse_first(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Node, DslError> {
    const Q: &str = "span_first";
    let mut inner = None;
    let mut end = None;
    let mut boost = 1.0f32;
    let mut name = None;
    for (key, v) in object(Q, body)? {
        match (key.as_str(), v) {
            ("match", Value::Object(_)) => inner = Some(span_clause(v, Q, key, types, cx)?),
            (_, Value::Object(_)) => return Err(not_supported(Q, key)),
            ("end", _) => end = Some(int_value(Q, key, v)?),
            _ if standard(Q, key, v, &mut boost, &mut name)? => {}
            _ => return Err(not_supported(Q, key)),
        }
    }
    let inner = inner.ok_or_else(|| parsing("span_first must have [match] span query clause"))?;
    let end = end.ok_or_else(|| parsing("span_first must have [end] set for it"))?;
    if end < 0 {
        return Err(illegal("parameter [end] needs to be positive."));
    }
    finish(Q, Kind::First { inner: Box::new(inner), end }, boost, name)
}

/// SpanContainingQueryBuilder / SpanWithinQueryBuilder.fromXContent
fn parse_contain(q: &str, body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Node, DslError> {
    let mut big = None;
    let mut little = None;
    let mut boost = 1.0f32;
    let mut name = None;
    for (key, v) in object(q, body)? {
        match (key.as_str(), v) {
            ("big", Value::Object(_)) => big = Some(span_clause(v, q, key, types, cx)?),
            ("little", Value::Object(_)) => little = Some(span_clause(v, q, key, types, cx)?),
            (_, Value::Object(_)) => return Err(not_supported(q, key)),
            _ if standard(q, key, v, &mut boost, &mut name)? => {}
            _ => return Err(not_supported(q, key)),
        }
    }
    // SpanWithinQueryBuilder.fromXContent checks for both clauses;
    // SpanContainingQueryBuilder's constructor does
    let missing = |clause: &str| match q {
        "span_within" => parsing(format!("{q} must include [{clause}]")),
        _ => illegal(format!("inner clause [{clause}] cannot be null.")),
    };
    let big = Box::new(big.ok_or_else(|| missing("big"))?);
    let little = Box::new(little.ok_or_else(|| missing("little"))?);
    let kind = if q == "span_containing" { Kind::Containing { big, little } } else { Kind::Within { big, little } };
    finish(q, kind, boost, name)
}

/// FieldMaskingSpanQueryBuilder.fromXContent
fn parse_masking(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Node, DslError> {
    let mut inner = None;
    let mut field = None;
    let mut boost = 1.0f32;
    let mut name = None;
    for (key, v) in object(MASKING, body)? {
        match (key.as_str(), v) {
            ("query", Value::Object(_)) => {
                let type_error = || parsing(format!("[{MASKING}] query must be of type span query"));
                inner = Some(span_clause_with(v, MASKING, key, type_error, types, cx)?);
            }
            (_, Value::Object(_)) => return Err(not_supported(MASKING, key)),
            ("field", _) => field = Some(name_text(MASKING, v)?),
            _ if standard(MASKING, key, v, &mut boost, &mut name)? => {}
            _ => return Err(not_supported(MASKING, key)),
        }
    }
    let inner = inner.ok_or_else(|| parsing(format!("{MASKING} must have [query] span query clause")))?;
    let field = field.ok_or_else(|| parsing(format!("{MASKING} must have [field] set for it")))?;
    if field.is_empty() {
        return Err(illegal("field name is null or empty"));
    }
    finish(MASKING, Kind::Masking { inner: Box::new(inner), field }, boost, name)
}

/// The builders that implement MultiTermQueryBuilder.
const MULTI_TERM: &[&str] = &["prefix", "wildcard", "regexp", "fuzzy", "range"];

/// SpanMultiTermQueryBuilder.fromXContent: `match` holds a multi-term
/// query.
fn parse_multi(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Node, DslError> {
    const Q: &str = "span_multi";
    let mut multi = None;
    let mut boost = 1.0f32;
    let mut name = None;
    for (key, v) in object(Q, body)? {
        match (key.as_str(), v) {
            ("match", Value::Object(_)) => multi = Some(multi_term(v, types, cx)?),
            (_, Value::Object(_)) => return Err(not_supported(Q, key)),
            // neither an object nor a value: skipped by the parser's loop
            (_, Value::Null) => {}
            (_, Value::Array(_)) => {
                return Err(unsupported(format!("[{Q}] an array for [{key}] is not supported yet")));
            }
            _ if standard(Q, key, v, &mut boost, &mut name)? => {}
            _ => return Err(not_supported(Q, key)),
        }
    }
    let multi = multi.ok_or_else(|| parsing("[span_multi] must have [match] multi term query clause"))?;
    finish(Q, Kind::Multi(multi), boost, name)
}

/// The query of a span_multi's `match`.
fn multi_term(v: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Multi, DslError> {
    let parsed = parse_inner(v, cx, |name, body, cx| {
        if name == "prefix" {
            let p = crate::multi_term::parse(crate::multi_term::MultiTerm::Prefix, body)?;
            let query_string = format!("{}:{}*", p.field, p.value);
            let inner = MultiInner::Prefix { value: p.value, rewrite: p.rewrite };
            return Ok(Some(Multi { field: p.field, query_string, inner, json: v.clone() }));
        }
        let built = match parse_named(name, body, types, cx) {
            Err(e) if is_parse_failure(&e) => return Err(e),
            built => built,
        };
        if !MULTI_TERM.contains(&name.as_str()) {
            return Ok(None);
        }
        // the builder parsed: one field, its first key
        let field = body.as_object().and_then(|o| o.keys().next()).cloned().unwrap_or_default();
        let query_string = multi_term_string(name, &field, body);
        Ok(Some(Multi { field, query_string, inner: MultiInner::Built(built), json: v.clone() }))
    })?;
    parsed.ok_or_else(|| parsing("[span_multi] [match] must be of type multi term query"))
}

/// The wrapped query's toString() (named in the hard clause limit's
/// failure): built from the query's body, the forms of WildcardQuery,
/// RegexpQuery, FuzzyQuery and TermRangeQuery.
fn multi_term_string(name: &str, field: &str, body: &Value) -> String {
    let spec = body.get(field);
    let text = |keys: &[&str]| -> String {
        match spec {
            Some(Value::Object(o)) => {
                keys.iter().find_map(|k| o.get(*k)).map(plain).unwrap_or_default()
            }
            Some(v) => plain(v),
            None => String::new(),
        }
    };
    match name {
        "wildcard" => format!("{field}:{}", text(&["value", "wildcard"])),
        "regexp" => format!("{field}:/{}/", text(&["value"])),
        "fuzzy" => format!("{field}:{}~2", text(&["value"])),
        _ => {
            let bound = |keys: &[&str]| -> (String, bool) {
                let o = spec.and_then(Value::as_object);
                for k in keys {
                    if let Some(v) = o.and_then(|o| o.get(*k)).filter(|v| !v.is_null()) {
                        return (plain(v), !k.ends_with('t') || *k == "gt" || *k == "lt");
                    }
                }
                ("*".to_string(), false)
            };
            let (from, from_exclusive) = bound(&["gte", "gt", "from"]);
            let (to, to_exclusive) = bound(&["lte", "lt", "to"]);
            format!(
                "{field}:{}{from} TO {to}{}",
                if from_exclusive && from != "*" { '{' } else { '[' },
                if to_exclusive && to != "*" { '}' } else { ']' }
            )
        }
    }
}

/// A value as text (a string as it is).
fn plain(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => crate::json::value(other),
    }
}

// ---------------- doToQuery ----------------

/// SpanGapQueryBuilder.toQuery: an UnsupportedOperationException (no
/// message), wrapped by SearchExecutionContext.toQuery.
fn unsupported_operation() -> DslError {
    to_query_failure(err("unsupported_operation_exception", "null"))
}

/// An IllegalArgumentException of a span query's constructor or a field
/// type, as SearchExecutionContext.toQuery wraps it.
fn build_failure(reason: impl Into<String>) -> DslError {
    to_query_failure(illegal(reason))
}

/// toQuery of a span builder: its span query (None: no query, a span_near
/// of a single gap), boosted and registered under its name.
fn build(node: &Node, types: &FieldTypes, cx: &mut Cx) -> Result<Option<Query>, DslError> {
    let Some(span) = to_span(node, types, cx)? else {
        return Ok(None);
    };
    let q = Query::boosted(Query::Span { query: Arc::new(span) }, node.boost);
    named(cx, query_name(&node.kind), node.name.clone(), q).map(Some)
}

fn query_name(kind: &Kind) -> &'static str {
    match kind {
        Kind::Term { .. } => "span_term",
        Kind::Or(_) => "span_or",
        Kind::Near { .. } => "span_near",
        Kind::Gap { .. } => "span_gap",
        Kind::Not { .. } => "span_not",
        Kind::First { .. } => "span_first",
        Kind::Containing { .. } => "span_containing",
        Kind::Within { .. } => "span_within",
        Kind::Multi(_) => "span_multi",
        Kind::Masking { .. } => MASKING,
    }
}

/// A nested clause's span query: built with its name registered (its
/// boost is the default).
fn clause(node: &Node, types: &FieldTypes, cx: &mut Cx) -> Result<SpanQuery, DslError> {
    if let Kind::Gap { .. } = node.kind {
        return Err(unsupported_operation());
    }
    let Some(span) = to_span(node, types, cx)? else {
        // a null clause (a span_near of a single gap) inside another span
        // query: a NullPointerException there
        return Err(unsupported("a [span_near] holding a single [span_gap] inside another span query is not supported yet"));
    };
    if let Some(name) = &node.name {
        named(cx, query_name(&node.kind), Some(name.clone()), Query::Span { query: Arc::new(span.clone()) })?;
    }
    Ok(span)
}

/// The field name a query names, as the mapping resolves it
/// (MappedFieldType.name(): a pass-through alias's source field).
fn query_field_name(field: &str, types: &FieldTypes) -> String {
    types.resolve(field).to_string()
}

fn to_span(node: &Node, types: &FieldTypes, cx: &mut Cx) -> Result<Option<SpanQuery>, DslError> {
    Ok(Some(match &node.kind {
        Kind::Term { field, value, .. } => span_term(field, value, types)?,
        Kind::Gap { .. } => return Err(unsupported_operation()),
        Kind::Or(list) => {
            let built = list.iter().map(|c| clause(c, types, cx)).collect::<Result<Vec<_>, _>>()?;
            SpanQuery::or(built).map_err(build_failure)?
        }
        Kind::Near { clauses, slop, in_order } => return span_near(clauses, *slop, *in_order, types, cx),
        Kind::Not { include, exclude, pre, post } => {
            let include = clause(include, types, cx)?;
            let exclude = clause(exclude, types, cx)?;
            SpanQuery::not(include, exclude, *pre, *post).map_err(build_failure)?
        }
        Kind::First { inner, end } => {
            SpanQuery::PositionRange { inner: Box::new(clause(inner, types, cx)?), start: 0, end: *end }
        }
        Kind::Containing { big, little } => {
            let big = clause(big, types, cx)?;
            let little = clause(little, types, cx)?;
            SpanQuery::containing(big, little).map_err(build_failure)?
        }
        Kind::Within { big, little } => {
            let big = clause(big, types, cx)?;
            let little = clause(little, types, cx)?;
            SpanQuery::within(big, little).map_err(build_failure)?
        }
        Kind::Multi(m) => span_multi(m, types)?,
        Kind::Masking { inner, field } => {
            // doToQuery: getFieldType before the inner query
            types.require_mapped(field)?;
            let inner = Box::new(clause(inner, types, cx)?);
            SpanQuery::FieldMasking { inner, field: query_field_name(field, types) }
        }
    }))
}

/// Whether the field is mapped (context.getFieldType(field) != null).
fn is_mapped(field: &str, types: &FieldTypes) -> bool {
    types.kind(field) != FieldKind::Unmapped
}

/// SpanTermQueryBuilder.doToQuery: an unmapped field matches nothing; a
/// field without positions fails; a text field's term is the value as it
/// is (TextFieldType.termQuery, indexedValueForSearch). A pass-through
/// alias reads its source field's type and terms; the failures name the
/// field as the query gives it.
fn span_term(field: &str, value: &str, types: &FieldTypes) -> Result<SpanQuery, DslError> {
    let given = field;
    let field = types.resolve(given);
    types.require_mapped(given)?;
    if !is_mapped(field, types) {
        return Ok(crate::span_rewrite::span_match_no_docs(given, &format!("unmapped field: {given}")));
    }
    let mapped = crate::match_builders::MappedType::new(field, types);
    if !crate::match_query::MatchField::has_positions(&mapped) {
        return Err(build_failure(format!(
            "Span term query requires position data, but field {given} was indexed without position data"
        )));
    }
    Ok(SpanQuery::Term { field: field.to_string(), term: value.as_bytes().to_vec() })
}

/// SpanNearQueryBuilder.doToQuery: a single clause is that clause's query;
/// else a SpanNearQuery.Builder on the first clause's field, each clause
/// built and added in turn (a clause of another field fails, as a gap of
/// another field or a gap in an unordered query does).
fn span_near(
    clauses: &[Node],
    slop: i32,
    in_order: bool,
    types: &FieldTypes,
    cx: &mut Cx,
) -> Result<Option<SpanQuery>, DslError> {
    let gap_of = |n: &Node| match &n.kind {
        Kind::Gap { field, width } => Some((query_field_name(field, types), *width)),
        _ => None,
    };
    let first = match gap_of(&clauses[0]) {
        Some(_) => None,
        None => Some(clause(&clauses[0], types, cx)?),
    };
    if clauses.len() == 1 {
        return Ok(first);
    }
    let field: Option<String> = match (&first, gap_of(&clauses[0])) {
        (Some(q), _) => q.field().map(str::to_string),
        (None, Some((f, _))) => Some(f),
        (None, None) => None,
    };
    let mut built: Vec<SpanQuery> = Vec::with_capacity(clauses.len());
    let add_gap = |built: &mut Vec<SpanQuery>, width: i32| -> Result<(), DslError> {
        if !in_order {
            return Err(build_failure("Gaps can only be added to ordered near queries"));
        }
        built.push(SpanQuery::Gap { field: field.clone().unwrap_or_default(), width });
        Ok(())
    };
    match (first, gap_of(&clauses[0])) {
        (Some(q), _) => built.push(q),
        (None, Some((_, width))) => add_gap(&mut built, width)?,
        (None, None) => unreachable!("a clause is a gap or a query"),
    }
    for c in &clauses[1..] {
        match gap_of(c) {
            Some((gap_field, width)) => {
                if field.as_deref() != Some(gap_field.as_str()) {
                    return Err(build_failure("[span_near] clauses must have same field"));
                }
                add_gap(&mut built, width)?;
            }
            None => {
                let q = clause(c, types, cx)?;
                if q.field() != field.as_deref() {
                    return Err(build_failure(format!(
                        "Cannot add clause {q} to SpanNearQuery for field {}",
                        field.as_deref().unwrap_or("null")
                    )));
                }
                built.push(q);
            }
        }
    }
    SpanQuery::near(built, slop, in_order).map(Some).map_err(build_failure)
}

/// SpanMultiTermQueryBuilder.doToQuery: an unmapped field's query
/// rewrites to match_none; a field without positions fails; a prefix
/// query is the field type's spanPrefixQuery, another the wrapper of its
/// MultiTermQuery (a top-terms rewrite kept, else
/// SpanBooleanQueryRewriteWithMaxClause with the hard clause limit). A
/// pass-through alias reads its source field (the wrapped query's field);
/// the failures name the field as the query gives it.
fn span_multi(m: &Multi, types: &FieldTypes) -> Result<SpanQuery, DslError> {
    let given = m.field.as_str();
    let field = types.resolve(given);
    let no_match = |reason: &str| crate::span_rewrite::span_match_no_docs(given, reason);
    if types.flattened_key(field).is_none() {
        types.require_mapped(given)?;
    }
    // Rewriteable.rewrite: prefix, wildcard and fuzzy queries (and a range
    // whose field is unmapped: its relation is disjoint) on an unmapped
    // field are match_none; a regexp query's AutomatonQuery on it finds no
    // term to expand to
    if !is_mapped(field, types) && types.flattened_key(field).is_none() {
        return Ok(no_match("Inner query rewrote to match_none"));
    }
    let mapped = crate::match_builders::MappedType::new(field, types);
    if !crate::match_query::MatchField::has_positions(&mapped) {
        return Err(build_failure(format!(
            "Span multi term query requires position data, but field {given} was indexed without position data"
        )));
    }
    let max_clause = |terms: TermSelector| {
        let rewrite = crate::span_rewrite::SpanBooleanRewriteWithMaxClause {
            field: field.to_string(),
            terms,
            query_string: m.query_string.clone(),
            max_expansions: core_codec_lucene::intervals::max_clause_count() as i32,
            hard_limit: true,
        };
        SpanQuery::Custom(SpanCustom(Arc::new(rewrite)))
    };
    match &m.inner {
        MultiInner::Prefix { value, rewrite } => {
            // QueryParsers.parseRewriteMethod: a top-terms method keeps
            // its size
            let method = rewrite.as_deref().map(crate::multi_term::rewrite_method).transpose().map_err(to_query_failure)?;
            let value = crate::dsl::indexed_value_for_search(field, value.clone(), types);
            // the spanPrefixQuery of a search_as_you_type structure: its
            // prefix field's term, or MappedFieldType's refusal on the
            // prefix field itself
            match types.mapped(field).and_then(|f| f.sayt.as_ref()) {
                Some(crate::dsl::SaytField::Prefix { .. }) => {
                    return Err(build_failure(format!(
                        "Can only use span prefix queries on text fields - not on [{field}] which is of type [prefix]"
                    )))
                }
                Some(sayt) => {
                    if let Some(q) = crate::match_query::sayt_span_prefix(field, sayt, &value) {
                        return Ok(q);
                    }
                }
                // TextFieldType.spanPrefixQuery: the index_prefixes
                // sub-field's term
                None => {
                    use crate::match_query::MatchField;
                    let prefixes = mapped.index_prefixes();
                    if let Some(q) = crate::match_query::text_span_prefix(field, prefixes, mapped.has_positions(), &value) {
                        return Ok(q);
                    }
                }
            }
            let terms = TermSelector::Automaton {
                automaton: Arc::new(core_codec_lucene::automaton::prefix_automaton(value.as_bytes())),
                binary: true,
            };
            Ok(match method.and_then(top_terms_size) {
                Some(size) => SpanQuery::MultiTerm { field: field.to_string(), terms, rewrite: SpanRewrite::TopTerms(size), query: m.query_string.clone() },
                None => max_clause(terms),
            })
        }
        MultiInner::Built(built) => {
            let mut q = built.clone()?;
            // the ConstantScoreQuery and BoostQuery around it unwrapped
            loop {
                q = match q {
                    Query::ConstantScore(inner) => *inner,
                    Query::Boost { query, .. } => *query,
                    other => break q = other,
                };
            }
            match q {
                Query::MatchNone => Ok(no_match("MatchNoDocsQuery")),
                // an AutomatonQuery whose method is constant-score
                Query::Automaton { field: f, automaton, binary, .. } if f == field => {
                    Ok(max_clause(TermSelector::Automaton { automaton, binary }))
                }
                Query::MultiTerm { field: f, terms, method } if f == field => Ok(match top_terms_size(method) {
                    Some(size) => SpanQuery::MultiTerm { field: f, terms, rewrite: SpanRewrite::TopTerms(size), query: m.query_string.clone() },
                    None => max_clause(terms),
                }),
                _ => Err(unsupported(format!(
                    "a [span_multi] over the query [{}] on field [{field}] is not supported yet",
                    m.query_string
                ))),
            }
        }
    }
}

/// TopTermsRewrite.getSize of a top-terms method.
fn top_terms_size(method: RewriteMethod) -> Option<usize> {
    match method {
        RewriteMethod::TopTerms(n) | RewriteMethod::TopTermsBoost(n) | RewriteMethod::TopTermsBlendedFreqs(n) => Some(n),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::{parse_query, FieldMap, MappedField, ExistsVia};
    use serde_json::json;

    fn types() -> FieldMap {
        let mut m = FieldMap::new();
        m.insert("t".into(), MappedField::new(FieldKind::Text, ExistsVia::FieldExists));
        m.get_mut("t").unwrap().type_name = "text";
        m.insert("u".into(), MappedField::new(FieldKind::Text, ExistsVia::FieldExists));
        m.get_mut("u").unwrap().type_name = "text";
        let mut np = MappedField::new(FieldKind::Text, ExistsVia::FieldExists);
        np.type_name = "text";
        np.has_positions = false;
        m.insert("np".into(), np);
        let mut k = MappedField::new(FieldKind::Keyword, ExistsVia::FieldExists);
        k.type_name = "keyword";
        m.insert("k".into(), k);
        m
    }

    fn q(v: Value) -> Result<Query, DslError> {
        let m = types();
        parse_query(&v, &FieldTypes::Mapping(&m))
    }

    fn reason(r: Result<Query, DslError>) -> String {
        let e = r.expect_err("a failure");
        format!("{}: {}", e.kind, e.reason)
    }

    fn span(r: Result<Query, DslError>) -> SpanQuery {
        match r.expect("a query") {
            Query::Span { query } => (*query).clone(),
            other => panic!("not a span query: {other:?}"),
        }
    }

    #[test]
    fn builds_the_span_tree() {
        let near = span(q(json!({"span_near": {"clauses": [
            {"span_term": {"t": "a"}},
            {"span_gap": {"t": 2}},
            {"span_or": {"clauses": [{"span_term": {"t": {"value": "b"}}}, {"span_term": {"t": 7}}]}}
        ], "slop": 1}})));
        assert_eq!(near.to_string(), "spanNear([t:a, SpanGap(t:2), spanOr([t:b, t:7])], 1, true)");
        let not = span(q(json!({"span_not": {"include": {"span_term": {"t": "a"}}, "exclude": {"span_term": {"t": "b"}}, "dist": -3}})));
        assert_eq!(not.to_string(), "spanNot(t:a, t:b, 0, 0)");
        let first = span(q(json!({"span_first": {"match": {"span_term": {"t": "a"}}, "end": 3}})));
        assert_eq!(first.to_string(), "spanFirst(t:a, 3)");
        let masked = span(q(json!({"field_masking_span": {"query": {"span_term": {"u": "a"}}, "field": "t"}})));
        assert_eq!(masked.to_string(), "mask(u:a) as t");
        let unmapped = span(q(json!({"span_term": {"x": "a"}})));
        assert_eq!(unmapped.to_string(), "SpanMatchNoDocsQuery(\"unmapped field: x\")");
        let multi = span(q(json!({"span_multi": {"match": {"prefix": {"t": "ab"}}}})));
        assert_eq!(multi.to_string(), "SpanMultiTermQueryWrapper(t:ab*)");
        let top = span(q(json!({"span_multi": {"match": {"prefix": {"t": {"value": "ab", "rewrite": "top_terms_3"}}}}})));
        assert!(matches!(top, SpanQuery::MultiTerm { rewrite: SpanRewrite::TopTerms(3), .. }));
        // a single clause is that clause; a single gap no query at all
        assert_eq!(span(q(json!({"span_near": {"clauses": [{"span_term": {"t": "a"}}]}}))).to_string(), "t:a");
        assert!(matches!(q(json!({"span_near": {"clauses": [{"span_gap": {"t": 1}}]}})), Ok(Query::MatchNone)));
    }

    #[test]
    fn parse_failures_come_first() {
        assert_eq!(
            reason(q(json!({"span_or": {"clauses": [{"span_term": {"t": {"value": "a", "boost": 2}}}]}}))),
            "parsing_exception: span_or [clauses] as a nested span clause can't have non-default boost value [2.0]"
        );
        assert_eq!(
            reason(q(json!({"span_near": {"clauses": [{"term": {"t": "a"}}]}}))),
            "parsing_exception: span_near [clauses] must be of type span query"
        );
        assert_eq!(
            reason(q(json!({"span_field_masking": {"query": {"match_all": {}}, "field": "t"}}))),
            "parsing_exception: [span_field_masking] query must be of type span query"
        );
        assert_eq!(
            reason(q(json!({"span_multi": {"match": {"term": {"t": "a"}}}}))),
            "parsing_exception: [span_multi] [match] must be of type multi term query"
        );
        assert_eq!(
            reason(q(json!({"span_term": {"t": "a", "u": "b"}}))),
            "parsing_exception: [span_term] query doesn't support multiple fields, found [t] and [u]"
        );
        assert_eq!(reason(q(json!({"span_term": {}}))), "illegal_argument_exception: field name is null or empty");
        assert_eq!(reason(q(json!({"span_term": {"t": null}}))), "illegal_argument_exception: value cannot be null");
        assert_eq!(
            reason(q(json!({"span_not": {"include": {"span_term": {"t": "a"}}, "exclude": {"span_term": {"t": "b"}}, "dist": 1, "pre": 2}}))),
            "parsing_exception: span_not can either use [dist] or [pre] & [post] (or none)"
        );
        assert_eq!(
            reason(q(json!({"span_first": {"match": {"span_term": {"t": "a"}}, "end": -1}}))),
            "illegal_argument_exception: parameter [end] needs to be positive."
        );
        assert_eq!(reason(q(json!({"span_within": {"big": {"span_term": {"t": "a"}}}}))), "parsing_exception: span_within must include [little]");
        // the build failure of the first clause waits for the parse of the second
        assert_eq!(
            reason(q(json!({"span_or": {"clauses": [{"span_term": {"np": "a"}}, {"span_term": {"t": {"boost": 3, "value": "b"}}}]}}))),
            "parsing_exception: span_or [clauses] as a nested span clause can't have non-default boost value [3.0]"
        );
    }

    #[test]
    fn build_failures() {
        assert_eq!(
            reason(q(json!({"span_term": {"np": "a"}}))),
            "query_shard_exception: failed to create query: Span term query requires position data, but field np was indexed without position data"
        );
        assert_eq!(
            reason(q(json!({"span_or": {"clauses": [{"span_term": {"t": "a"}}, {"span_term": {"u": "b"}}]}}))),
            "query_shard_exception: failed to create query: Clauses must have same field."
        );
        assert_eq!(
            reason(q(json!({"span_near": {"clauses": [{"span_term": {"t": "a"}}, {"span_term": {"u": "b"}}]}}))),
            "query_shard_exception: failed to create query: Cannot add clause u:b to SpanNearQuery for field t"
        );
        assert_eq!(
            reason(q(json!({"span_near": {"clauses": [{"span_term": {"t": "a"}}, {"span_gap": {"u": 1}}]}}))),
            "query_shard_exception: failed to create query: [span_near] clauses must have same field"
        );
        assert_eq!(
            reason(q(json!({"span_near": {"clauses": [{"span_term": {"t": "a"}}, {"span_gap": {"t": 1}}], "in_order": false}}))),
            "query_shard_exception: failed to create query: Gaps can only be added to ordered near queries"
        );
        assert_eq!(
            reason(q(json!({"span_containing": {"big": {"span_term": {"t": "a"}}, "little": {"span_term": {"u": "b"}}}}))),
            "query_shard_exception: failed to create query: big and little not same field"
        );
        assert_eq!(
            reason(q(json!({"span_multi": {"match": {"prefix": {"k": "a"}}}}))),
            "query_shard_exception: failed to create query: Span multi term query requires position data, but field k was indexed without position data"
        );
    }
}
