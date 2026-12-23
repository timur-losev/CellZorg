// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/retriever/RetrieverBuilder.java (parseTopLevelRetrieverBuilder,
//     parseInnerRetrieverBuilder, declareBaseParserFields)
//   search/retriever/{StandardRetrieverBuilder,KnnRetrieverBuilder}.java (PARSER,
//     extractToSearchSourceBuilder)
//   search/SearchModule.java (registerRetrieverParsers)
//   search/diversification/DiversifyRetrieverBuilder.java (PARSER, validate)
//   search/retriever/RescorerRetrieverBuilder.java (PARSER, fromXContent,
//     extractMinWindowSize, finalizeSourceBuilder)
//   search/retriever/CompoundRetrieverBuilder.java (rewrite: the inner source)
//   search/retriever/RankDocsRetrieverBuilder.java (extractToSearchSourceBuilder)
//   search/builder/SearchSourceBuilder.java (the retriever key: parseXContent,
//     rewrite, validate)
//
// The `retriever` of a search body. SearchSourceBuilder parses it with the
// rest of the body (RetrieverBuilder.parseTopLevelRetrieverBuilder: an
// object holding one retriever by name), then SearchRequest.validate
// refuses a retriever beside a query, a knn section, search_after,
// terminate_after or a sort. After the indices are resolved,
// TransportSearchAction rewrites the source: a retriever that is not
// compound extracts itself into the source it came from and is gone
// (extractToSearchSourceBuilder); the shards never see it.
//
// - `standard`: its query, under a bool query whose filter clauses are its
//   `filter` queries when it has filters or a min_score (the query, if
//   any, as the bool's must clause); then its search_after,
//   terminate_after, sort, min_score and collapse into the source. Its
//   `_name` is only used by compound retrievers.
// - `knn`: one knn section entry (field, query_vector, k, num_candidates,
//   visit_percentage, similarity, rescore_vector), its filters and its
//   `_name`; built with the retriever's k as the size (k is required). A
//   top-level knn retriever does not apply its min_score.
//
// The extraction is done here by rewriting the body: the retriever is
// replaced by the keys it extracts, written from the parsed body with its
// numbers as given, and the rest of the search reads that body.
//
// Not served, each an explicit error: the `rescorer` and `diversify`
// retrievers, the knn retriever's
// query_vector_builder. Retrievers registered only by
// x-pack plugins (rrf, linear, ...) cannot be listed from this repository's
// sources: they answer as unknown, as the query names do.

use es_data::json::{string, JVal, Node as JNode};
use es_index::errors::EsException;

use crate::aliases::{did_you_mean, unknown_field, xcp};

/// SearchModule.registerRetrieverParsers: the retrievers the server
/// registers (the plugins bundled with it register none).
const REGISTERED: &[&str] = &["standard", "knn", "rescorer", "diversify"];

/// StandardRetrieverBuilder.PARSER, then declareBaseParserFields.
const STANDARD_FIELDS: &[&str] =
    &["query", "search_after", "terminate_after", "sort", "collapse", "filter", "_name", "min_score"];

/// Validates a query object as AbstractQueryBuilder.parseTopLevelQuery
/// parses it (the caller's query translator).
pub(crate) type QueryCheck<'c> = &'c dyn Fn(&JNode) -> Result<(), EsException>;

/// A retriever as parsed: the parts of the body it extracts.
pub(crate) enum Retriever<'a> {
    Standard(Standard<'a>),
    Knn(Knn<'a>),
    Diversify(Box<Diversify<'a>>),
    Rescorer(Box<Rescorer<'a>>),
}

impl Retriever<'_> {
    /// RetrieverBuilder.getName
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Retriever::Standard(_) => "standard",
            Retriever::Knn(_) => "knn",
            Retriever::Diversify(_) => DIVERSIFY,
            Retriever::Rescorer(_) => RESCORER,
        }
    }

    /// RetrieverBuilder.hasMinScore
    fn has_min_score(&self) -> bool {
        match self {
            Retriever::Standard(s) => s.min_score.is_some(),
            Retriever::Knn(k) => k.min_score,
            Retriever::Diversify(d) => d.min_score.is_some(),
            Retriever::Rescorer(r) => r.min_score.is_some(),
        }
    }
}

/// RescorerRetrieverBuilder.NAME
const RESCORER: &str = "rescorer";

/// The fields RescorerRetrieverBuilder.PARSER declares, in their order
/// (then RetrieverBuilder.declareBaseParserFields').
const RESCORER_FIELDS: &[&str] = &["retriever", "rescore", "filter", "_name", "min_score"];

/// A `rescorer` retriever (RescorerRetrieverBuilder): its one inner
/// retriever, whose search the rescorers rescore; its rank window is the
/// smallest of their windows.
pub(crate) struct Rescorer<'a> {
    pub(crate) inner: Retriever<'a>,
    /// the `rescore` value: one rescorer object or an array of them
    pub(crate) rescore: &'a JNode,
    /// each rescorer's window_size (RescorerBuilder.DEFAULT_WINDOW_SIZE
    /// when not given)
    pub(crate) windows: Vec<i32>,
    pub(crate) filters: Vec<&'a JNode>,
    pub(crate) min_score: Option<f32>,
    pub(crate) name: Option<String>,
}

impl Rescorer<'_> {
    /// extractMinWindowSize: the rank window size
    pub(crate) fn rank_window_size(&self) -> i32 {
        self.windows.iter().copied().fold(i32::MAX, i32::min)
    }

    /// CompoundRetrieverBuilder.validate: the source's size within the
    /// rank window, no scroll, a window that is not negative.
    fn validation_errors(&self, size: Option<i32>, scroll: bool) -> Vec<String> {
        let mut errors = Vec::new();
        let window = self.rank_window_size();
        if let Some(size) = size.filter(|s| *s > window) {
            errors.push(format!("[{RESCORER}] requires [window_size: {window}] be greater than or equal to [size: {size}]"));
        }
        if scroll {
            errors.push(format!("cannot specify [{RESCORER}] and [scroll]"));
        }
        if window < 0 {
            errors.push(format!("[window_size] parameter cannot be negative, found [{window}]"));
        }
        errors
    }
}

/// DiversifyRetrieverBuilder.NAME
const DIVERSIFY: &str = "diversify";

/// The fields DiversifyRetrieverBuilder.PARSER declares, in their order,
/// then declareBaseParserFields'.
const DIVERSIFY_FIELDS: &[&str] = &[
    "retriever",
    "type",
    "field",
    "rank_window_size",
    "query_vector",
    "query_vector_builder",
    "lambda",
    "size",
    "filter",
    "_name",
    "min_score",
];

/// RankBuilder.DEFAULT_RANK_WINDOW_SIZE (SearchService.DEFAULT_SIZE)
pub(crate) const DEFAULT_RANK_WINDOW_SIZE: i32 = 10;
/// DiversifyRetrieverBuilder.DEFAULT_SIZE_VALUE
const DEFAULT_DIVERSIFY_SIZE: i32 = 10;

/// A `diversify` retriever (DiversifyRetrieverBuilder): its one inner
/// retriever, whose top rank_window_size hits it diversifies by MMR on
/// the dense vectors of `field`.
pub(crate) struct Diversify<'a> {
    pub(crate) inner: Retriever<'a>,
    pub(crate) field: String,
    pub(crate) rank_window_size: i32,
    /// the size given, else min(DEFAULT_SIZE_VALUE, rank_window_size)
    pub(crate) size: i32,
    pub(crate) lambda: Option<f32>,
    pub(crate) query_vector: Option<es_data::vector_value::QueryVectorInput>,
    query_vector_builder: bool,
    /// its pre-filters, which apply to the inner retriever
    pub(crate) filters: Vec<&'a JNode>,
    pub(crate) min_score: Option<f32>,
    pub(crate) name: Option<String>,
}

#[derive(Default)]
pub(crate) struct Standard<'a> {
    query: Option<&'a JNode>,
    filters: Vec<&'a JNode>,
    min_score: Option<&'a JNode>,
    search_after: Option<&'a JNode>,
    /// the value, when it is not DEFAULT_TERMINATE_AFTER
    terminate_after: Option<&'a JNode>,
    sort: Option<&'a JNode>,
    collapse: Option<&'a JNode>,
    /// a `_name` was given (RetrieverBuilder.retrieverName)
    named: bool,
}

pub(crate) struct Knn<'a> {
    object: &'a JNode,
    filters: Vec<&'a JNode>,
    /// a min_score was given (RetrieverBuilder.minScore)
    min_score: bool,
    /// a `_name` was given (RetrieverBuilder.retrieverName)
    named: bool,
}

fn at(v: &JNode) -> (usize, usize) {
    (v.line, v.column)
}

/// RetrieverBuilder.parseTopLevelRetrieverBuilder over the `retriever`
/// key's object (parseInnerRetrieverBuilder). `check` validates the
/// queries inside it (None: they were validated before).
pub(crate) fn parse<'a>(node: &'a JNode, check: Option<QueryCheck>) -> Result<Retriever<'a>, EsException> {
    let JVal::Obj(fields) = &node.val else {
        // SearchSourceBuilder hands it an object only
        return Err(EsException::parsing(node.line, node.column, "retriever malformed, must start with [START_OBJECT]"));
    };
    let Some((name, value)) = fields.first() else {
        return Err(EsException::parsing(node.end.0, node.end.1, "retriever malformed, empty clause found"));
    };
    if !matches!(value.val, JVal::Obj(_)) {
        return Err(EsException::parsing(
            value.line,
            value.column,
            format!("[{name}] retriever malformed, no [START_OBJECT] after retriever name"),
        ));
    }
    let retriever = match name.as_str() {
        "standard" => Retriever::Standard(parse_standard(value, check)?),
        "knn" => Retriever::Knn(parse_knn(value, check)?),
        DIVERSIFY => Retriever::Diversify(Box::new(parse_diversify(value, check)?)),
        // RescorerRetrieverBuilder.fromXContent: any failure as a
        // ParsingException of its message, where the parser stands
        RESCORER => Retriever::Rescorer(Box::new(parse_rescorer(value, check).map_err(|(e, (line, column))| {
            if e.status != 400 || e.error_type == "feature_not_supported" {
                return e;
            }
            EsException::parsing(line, column, e.reason.clone()).with_cause(e)
        })?)),
        other => {
            // NamedXContentRegistry.parseNamedObject: NamedObjectNotFoundException
            // where the parser stands (the retriever's object), kept as the
            // ParsingException's cause; an XContentParseException's message
            // leads with that location
            let reason = format!("unknown retriever [{other}]{}", did_you_mean(other, REGISTERED));
            let cause = EsException::java(
                "named_object_not_found_exception",
                format!("[{}:{}] unknown field [{other}]", value.line, value.column),
            );
            return Err(EsException::parsing(value.line, value.column, reason).with_cause(cause));
        }
    };
    if let Some((_, next)) = fields.get(1) {
        // the token after the retriever's object is the next field name
        let (line, column) = next.key.unwrap_or(at(next));
        return Err(EsException::parsing(
            line,
            column,
            format!("[{name}] malformed retriever, expected [END_OBJECT] but found [FIELD_NAME]"),
        ));
    }
    Ok(retriever)
}

/// ObjectParser.ValueType of each field StandardRetrieverBuilder.PARSER
/// declares.
fn standard_supports(name: &str, v: &JVal) -> bool {
    match name {
        "query" | "collapse" => matches!(v, JVal::Obj(_)),
        "search_after" | "sort" | "filter" => matches!(v, JVal::Obj(_) | JVal::Arr(_)),
        "terminate_after" | "min_score" => matches!(v, JVal::Num { .. } | JVal::Str(_)),
        "_name" => matches!(v, JVal::Str(_)),
        _ => unreachable!("a declared field"),
    }
}

/// declareObjectArray's elements: one query object, or an array of them.
fn filter_nodes<'a>(v: &'a JNode) -> Result<Vec<&'a JNode>, EsException> {
    let items: Vec<&JNode> = match &v.val {
        JVal::Arr(items) => items.iter().collect(),
        _ => vec![v],
    };
    for item in &items {
        if !matches!(item.val, JVal::Obj(_)) {
            return Err(EsException::parsing(item.line, item.column, "[_na] query malformed, must start with start_object"));
        }
    }
    Ok(items)
}

/// XContentParser.floatValue of a number's or a string's text.
fn float_value(v: &JNode) -> Result<f32, EsException> {
    let text = match &v.val {
        JVal::Num { raw, .. } => raw.as_str(),
        JVal::Str(s) => s.as_str(),
        _ => unreachable!("checked by standard_supports"),
    };
    es_data::document::java_parse_float(text).map_err(Into::into)
}

fn parse_standard<'a>(object: &'a JNode, check: Option<QueryCheck>) -> Result<Standard<'a>, EsException> {
    let JVal::Obj(fields) = &object.val else { unreachable!("an object") };
    let mut s = Standard::default();
    for (name, v) in fields {
        let Some(&declared) = STANDARD_FIELDS.iter().find(|d| **d == name) else {
            return Err(xcp(v.key.unwrap_or(at(v)), unknown_field("standard", name, STANDARD_FIELDS)));
        };
        if !standard_supports(declared, &v.val) {
            return Err(xcp(at(v), format!("[standard] {name} doesn't support values of type: {}", v.val.token_name())));
        }
        // ObjectParser.parseValue wraps a value's parse failure; the
        // queries' own failures are reported as the innermost cause, as the
        // search DSL translator reports them (DIVERGENCES D-0001)
        let wrap = |e: EsException| xcp(at(v), format!("[standard] failed to parse field [{name}]")).with_cause(e);
        match declared {
            "query" => {
                if let Some(check) = check {
                    check(v)?;
                }
                s.query = Some(v);
            }
            "filter" => {
                let items = filter_nodes(v).map_err(wrap)?;
                if let Some(check) = check {
                    for item in &items {
                        check(item)?;
                    }
                }
                s.filters = items;
            }
            "search_after" => {
                if let JVal::Obj(_) = v.val {
                    // SearchAfterBuilder.fromXContent
                    let e = EsException::parsing(
                        v.line,
                        v.column,
                        "Expected [START_ARRAY] in [search_after] but found [START_OBJECT] inside search_after",
                    );
                    return Err(wrap(e));
                }
                crate::sort::parse_search_after(v).map_err(wrap)?;
                s.search_after = Some(v);
            }
            "terminate_after" => {
                let n = crate::documents::int_value(v).map_err(wrap)?;
                s.terminate_after = (n != crate::query_phase::DEFAULT_TERMINATE_AFTER).then_some(v);
            }
            "sort" => {
                crate::sort::parse_body(v).map_err(wrap)?;
                s.sort = Some(v);
            }
            "collapse" => {
                crate::collapse::parse(v).map_err(wrap)?;
                s.collapse = Some(v);
            }
            "_name" => s.named = true,
            "min_score" => {
                float_value(v).map_err(wrap)?;
                s.min_score = Some(v);
            }
            _ => unreachable!("a declared field"),
        }
    }
    Ok(s)
}

fn parse_knn<'a>(object: &'a JNode, check: Option<QueryCheck>) -> Result<Knn<'a>, EsException> {
    crate::knn::parse_retriever(object)?;
    let JVal::Obj(fields) = &object.val else { unreachable!("an object") };
    let filters = match fields.iter().find(|(k, _)| k == "filter") {
        Some((_, v)) => filter_nodes(v)?,
        None => Vec::new(),
    };
    if let Some(check) = check {
        for item in &filters {
            check(item)?;
        }
    }
    let min_score = fields.iter().any(|(k, _)| k == "min_score");
    let named = fields.iter().any(|(k, _)| k == "_name");
    Ok(Knn { object, filters, min_score, named })
}

/// DiversifyRetrieverBuilder.PARSER, a ConstructingObjectParser: the
/// ObjectParser loop over the declared fields, then the required
/// constructor arguments (retriever, type, field), then the builder
/// (ResultDiversificationType.fromString), whose failure is wrapped.
fn parse_diversify<'a>(object: &'a JNode, check: Option<QueryCheck>) -> Result<Diversify<'a>, EsException> {
    let JVal::Obj(fields) = &object.val else { unreachable!("an object") };
    let mut inner = None;
    let (mut kind, mut field, mut rank_window_size, mut size, mut lambda, mut min_score) = (None, None, None, None, None, None);
    let (mut query_vector, mut query_vector_builder, mut name) = (None, false, None);
    let mut filters = Vec::new();
    for (key, v) in fields {
        let Some(&declared) = DIVERSIFY_FIELDS.iter().find(|d| **d == key) else {
            return Err(xcp(v.key.unwrap_or(at(v)), unknown_field(DIVERSIFY, key, DIVERSIFY_FIELDS)));
        };
        // ObjectParser.ValueType of each declared field
        let supported = match declared {
            "retriever" | "query_vector_builder" => matches!(v.val, JVal::Obj(_)),
            "type" | "field" | "_name" => matches!(v.val, JVal::Str(_)),
            "rank_window_size" | "size" | "lambda" | "min_score" => matches!(v.val, JVal::Num { .. } | JVal::Str(_)),
            "query_vector" => matches!(v.val, JVal::Obj(_) | JVal::Arr(_) | JVal::Str(_) | JVal::Num { .. }),
            "filter" => matches!(v.val, JVal::Obj(_) | JVal::Arr(_)),
            _ => unreachable!("a declared field"),
        };
        if !supported {
            return Err(xcp(at(v), format!("[{DIVERSIFY}] {key} doesn't support values of type: {}", v.val.token_name())));
        }
        let wrap = |e: EsException| xcp(at(v), format!("[{DIVERSIFY}] failed to parse field [{key}]")).with_cause(e);
        let text = |v: &JNode| match &v.val {
            JVal::Str(s) => s.clone(),
            _ => unreachable!("a string"),
        };
        match declared {
            "retriever" => {
                // declareNamedObject: the named retriever's failure is
                // rethrown as the field's, then wrapped as the field's
                let named = match &v.val {
                    JVal::Obj(f) => f.first().map(|(n, _)| n.clone()).unwrap_or_default(),
                    _ => unreachable!("an object"),
                };
                let parsed = parse(v, check)
                    .map_err(|e| wrap(xcp(at(v), format!("[retriever] failed to parse field [{named}]")).with_cause(e)))?;
                inner = Some(parsed);
            }
            "type" => kind = Some(text(v)),
            "field" => field = Some(text(v)),
            "rank_window_size" => rank_window_size = Some(crate::documents::int_value(v).map_err(wrap)?),
            "size" => size = Some(crate::documents::int_value(v).map_err(wrap)?),
            "lambda" => lambda = Some(float_value(v).map_err(wrap)?),
            "min_score" => min_score = Some(float_value(v).map_err(wrap)?),
            "_name" => name = Some(text(v)),
            "query_vector" => {
                let parsed = crate::knn::vector_data(v).map_err(|(loc, e)| {
                    xcp(loc, format!("[{DIVERSIFY}] failed to parse field [query_vector]")).with_cause(e)
                })?;
                query_vector = Some(parsed);
            }
            "query_vector_builder" => query_vector_builder = true,
            "filter" => {
                let items = filter_nodes(v).map_err(wrap)?;
                if let Some(check) = check {
                    for item in &items {
                        check(item)?;
                    }
                }
                filters = items;
            }
            _ => unreachable!("a declared field"),
        }
    }
    // Target.finish: the required constructor arguments missing, in their
    // declared order
    let missing: Vec<&str> = [("retriever", inner.is_some()), ("type", kind.is_some()), ("field", field.is_some())]
        .iter()
        .filter(|(_, given)| !given)
        .map(|(n, _)| *n)
        .collect();
    if !missing.is_empty() {
        return Err(EsException::illegal_argument(format!("Required [{}]", missing.join(", "))));
    }
    // the builder: ResultDiversificationType.fromString (equalsIgnoreCase)
    let kind = kind.expect("required");
    if !kind.eq_ignore_ascii_case("mmr") {
        let cause = EsException::illegal_argument(format!("unknown result diversification type [{kind}]"));
        return Err(EsException::java(
            "x_content_parse_exception",
            format!("Failed to build [{DIVERSIFY}] after last required field arrived"),
        )
        .with_cause(cause));
    }
    let inner = inner.expect("required");
    if query_vector_builder {
        return Err(EsException::not_supported(format!(
            "the [query_vector_builder] of a [{DIVERSIFY}] retriever is not supported yet"
        )));
    }
    if matches!(inner, Retriever::Diversify(_)) {
        return Err(EsException::not_supported(format!(
            "a [{DIVERSIFY}] retriever inside a compound retriever is not supported yet"
        )));
    }
    let rank_window_size = rank_window_size.unwrap_or(DEFAULT_RANK_WINDOW_SIZE);
    Ok(Diversify {
        inner,
        field: field.expect("required"),
        rank_window_size,
        size: size.unwrap_or(DEFAULT_DIVERSIFY_SIZE.min(rank_window_size)),
        lambda,
        query_vector,
        query_vector_builder,
        filters,
        min_score,
        name,
    })
}

/// RescorerRetrieverBuilder.PARSER, a ConstructingObjectParser: the
/// inner retriever and the rescorers, required (each rescorer's own parse
/// is the search's, which knows the index's field types), then the base
/// fields. A failure comes with where the parser stood: the value of the
/// field it failed on (its end once read), or the object's end.
fn parse_rescorer<'a>(
    object: &'a JNode,
    check: Option<QueryCheck>,
) -> Result<Rescorer<'a>, (EsException, (usize, usize))> {
    let JVal::Obj(fields) = &object.val else { unreachable!("an object") };
    let (mut inner, mut rescore, mut min_score, mut name) = (None, None, None, None);
    let mut filters = Vec::new();
    // the constructor argument that arrived last (the builder runs then)
    let mut last: Option<(&str, &JNode)> = None;
    for (key, v) in fields {
        let fail = |e: EsException| (e, v.end);
        let Some(&declared) = RESCORER_FIELDS.iter().find(|d| **d == key) else {
            return Err((xcp(v.key.unwrap_or(at(v)), unknown_field(RESCORER, key, RESCORER_FIELDS)), at(v)));
        };
        let supported = match declared {
            "retriever" => matches!(v.val, JVal::Obj(_)),
            "rescore" | "filter" => matches!(v.val, JVal::Obj(_) | JVal::Arr(_)),
            "_name" => matches!(v.val, JVal::Str(_)),
            "min_score" => matches!(v.val, JVal::Num { .. } | JVal::Str(_)),
            _ => unreachable!("a declared field"),
        };
        if !supported {
            return Err((xcp(at(v), format!("[{RESCORER}] {key} doesn't support values of type: {}", v.val.token_name())), at(v)));
        }
        let wrap = |e: EsException| xcp(at(v), format!("[{RESCORER}] failed to parse field [{key}]")).with_cause(e);
        match declared {
            "retriever" => {
                let named = match &v.val {
                    JVal::Obj(f) => f.first().map(|(n, _)| n.clone()).unwrap_or_default(),
                    _ => unreachable!("an object"),
                };
                let parsed = parse(v, check)
                    .map_err(|e| fail(wrap(xcp(at(v), format!("[retriever] failed to parse field [{named}]")).with_cause(e))))?;
                inner = Some(parsed);
                last = Some((key, v));
            }
            "rescore" => {
                rescore = Some(v);
                last = Some((key, v));
            }
            "_name" => {
                name = Some(match &v.val {
                    JVal::Str(s) => s.clone(),
                    _ => unreachable!("a string"),
                })
            }
            "min_score" => min_score = Some(float_value(v).map_err(|e| fail(wrap(e)))?),
            "filter" => {
                let items = filter_nodes(v).map_err(|e| fail(wrap(e)))?;
                if let Some(check) = check {
                    for item in &items {
                        check(item).map_err(fail)?;
                    }
                }
                filters = items;
            }
            _ => unreachable!("a declared field"),
        }
    }
    let missing: Vec<&str> =
        [("retriever", inner.is_some()), ("rescore", rescore.is_some())].iter().filter(|(_, given)| !given).map(|(n, _)| *n).collect();
    if !missing.is_empty() {
        return Err((EsException::illegal_argument(format!("Required [{}]", missing.join(", "))), object.end));
    }
    let rescore = rescore.expect("required");
    // each rescorer's window_size, as RescorerBuilder.parseFromXContent
    // reads it (a malformed one fails the search's own parse of it)
    let items: Vec<&JNode> = match &rescore.val {
        JVal::Arr(items) => items.iter().collect(),
        _ => vec![rescore],
    };
    let mut windows = Vec::with_capacity(items.len());
    for item in items {
        let window = match &item.val {
            JVal::Obj(f) => match f.iter().find(|(k, _)| k == "window_size") {
                Some((_, w)) => crate::documents::int_value(w).ok(),
                None => Some(crate::rescore::DEFAULT_WINDOW_SIZE),
            },
            _ => None,
        };
        windows.push(window.unwrap_or(crate::rescore::DEFAULT_WINDOW_SIZE));
    }
    // the builder (RescorerRetrieverBuilder's constructor), run as the
    // last constructor argument arrived: its failure is that field's
    if windows.is_empty() {
        let (key, v) = last.expect("both arguments arrived");
        let cause = EsException::illegal_argument("Missing rescore definition");
        let built = EsException::java("x_content_parse_exception", format!("Failed to build [{RESCORER}] after last required field arrived"))
            .with_cause(cause);
        return Err((xcp(v.end, format!("[{RESCORER}] failed to parse field [{key}]")).with_cause(built), v.end));
    }
    let inner = inner.expect("required");
    if matches!(inner, Retriever::Diversify(_) | Retriever::Rescorer(_)) {
        let e = EsException::not_supported(format!("a [{}] retriever inside a [{RESCORER}] retriever is not supported yet", inner.name()));
        return Err((e, object.end));
    }
    Ok(Rescorer { inner, rescore, windows, filters, min_score, name })
}

impl Diversify<'_> {
    /// DiversifyRetrieverBuilder.validate (it does not call
    /// CompoundRetrieverBuilder.validate): its own checks only.
    fn validation_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.query_vector.is_some() && self.query_vector_builder {
            errors.push(format!(
                "[{DIVERSIFY}] MMR result diversification can have one of [query_vector] or [query_vector_builder], but not both"
            ));
        }
        if self.size <= 0 {
            errors.push(format!("[{DIVERSIFY}] MMR result diversification [size] of {} must be greater than zero", self.size));
        }
        if self.size > self.rank_window_size {
            errors.push(format!(
                "[{DIVERSIFY}] MMR result diversification [size] of {} cannot be greater than the [rank_window_size] of {}",
                self.size, self.rank_window_size
            ));
        }
        if self.lambda.is_none_or(|l| !(0.0..=1.0).contains(&l)) {
            let given = self.lambda.map_or("null".to_string(), es_data::java_fmt::java_float);
            errors.push(format!(
                "[{DIVERSIFY}] MMR result diversification must have a [lambda] between 0.0 and 1.0. The value provided was {given}"
            ));
        }
        if matches!(self.query_vector, Some(es_data::vector_value::QueryVectorInput::Encoded(_))) {
            errors.push(format!("[{DIVERSIFY}] retriever cannot have a [query_vector] that is string encoded"));
        }
        errors
    }

    /// RankDocsRetrieverBuilder.hasMinScore: its own min_score, or its
    /// source's
    pub(crate) fn has_min_score(&self) -> bool {
        self.min_score.is_some() || self.inner.has_min_score()
    }
}

/// SearchSourceBuilder.validate: the body's retriever's own validation
/// errors (RetrieverBuilder.validate), before the source's checks of what
/// it sits beside; none when the body or its retriever does not parse.
pub(crate) fn validation_errors(body: &[u8], size: Option<i32>, scroll: bool) -> Vec<String> {
    match body_retriever(body) {
        Some(root) => match &root.val {
            JVal::Obj(fields) => match fields.iter().find(|(k, _)| k == "retriever") {
                Some((_, node)) => match parse(node, None) {
                    Ok(Retriever::Diversify(d)) => d.validation_errors(),
                    Ok(Retriever::Rescorer(r)) => r.validation_errors(size, scroll),
                    _ => Vec::new(),
                },
                None => Vec::new(),
            },
            _ => Vec::new(),
        },
        None => Vec::new(),
    }
}

/// What a compound retriever at the top of a search runs
/// (CompoundRetrieverBuilder.rewrite): its inner retriever's search, the
/// combination of that search's hits, then the source's own search over
/// the combined rank docs (RankDocsRetrieverBuilder).
pub(crate) struct CompoundPlan {
    /// RetrieverBuilder.getName of the compound retriever and of its inner
    /// retriever
    pub(crate) name: &'static str,
    pub(crate) inner_name: &'static str,
    /// the keys of the inner search's source (createSearchSourceBuilder,
    /// then finalizeSourceBuilder), with their JSON text, but its `pit`
    pub(crate) inner_keys: Vec<(&'static str, String)>,
    /// the inner retriever's topDocsQuery, as a query (None: match_all)
    pub(crate) tail_query: Option<String>,
    /// the topDocsQuery matches the inner search's hits only (a knn
    /// retriever's: a RankDocsQueryBuilder of them)
    pub(crate) tail_inner_docs: bool,
    pub(crate) rank_window_size: i32,
    /// RankDocsRetrieverBuilder.hasMinScore, and the compound retriever's
    /// own min_score
    pub(crate) has_min_score: bool,
    pub(crate) min_score: Option<f32>,
    pub(crate) combine: Combine,
}

/// How a compound retriever combines its inner search's hits
/// (combineInnerRetrieverResults).
pub(crate) enum Combine {
    /// DiversifyRetrieverBuilder: MMR over the field's vectors, with the
    /// lambda, size and query vector
    Mmr { field: String, lambda: f32, size: i32, query_vector: Option<Vec<f32>> },
    /// RescorerRetrieverBuilder: the (rescored) hits as they come
    Rescore,
}

/// The body's retriever when it is compound (TransportSearchAction
/// .shouldOpenPIT), as it rewrites itself: the pre-filters handed down to
/// its inner retriever once, which extracts itself into the inner search's
/// source as a child of a compound retriever (compoundUsed); the sorts of
/// that source end with the shard and doc tiebreaker, and a diversify
/// retriever asks for the scores and the field's embeddings.
pub(crate) fn compound(body: &[u8]) -> Result<Option<CompoundPlan>, EsException> {
    let Some(root) = body_retriever(body) else { return Ok(None) };
    let JVal::Obj(fields) = &root.val else { return Ok(None) };
    let Some((_, node)) = fields.iter().find(|(k, _)| k == "retriever") else { return Ok(None) };
    // the compound retriever's parts: its inner retriever, pre-filters,
    // name, min_score and rank window, and how it combines
    struct Parts<'a> {
        name: &'static str,
        inner: Retriever<'a>,
        filters: Vec<&'a JNode>,
        named: bool,
        min_score: Option<f32>,
        has_min_score: bool,
        rank_window_size: i32,
        combine: Combine,
        rescore: Option<&'a JNode>,
    }
    let d = match parse(node, None)? {
        Retriever::Diversify(d) => {
            let has_min_score = d.has_min_score();
            let d = *d;
            let query_vector = match d.query_vector {
                Some(es_data::vector_value::QueryVectorInput::Floats(v)) => Some(v),
                // refused by the validation
                _ => None,
            };
            Parts {
                name: DIVERSIFY,
                inner: d.inner,
                filters: d.filters,
                named: d.name.is_some(),
                min_score: d.min_score,
                has_min_score,
                rank_window_size: d.rank_window_size,
                combine: Combine::Mmr { field: d.field, lambda: d.lambda.unwrap_or_default(), size: d.size, query_vector },
                rescore: None,
            }
        }
        Retriever::Rescorer(r) => {
            let has_min_score = r.min_score.is_some() || r.inner.has_min_score();
            let rank_window_size = r.rank_window_size();
            let r = *r;
            Parts {
                name: RESCORER,
                inner: r.inner,
                filters: r.filters,
                named: r.name.is_some(),
                min_score: r.min_score,
                has_min_score,
                rank_window_size,
                combine: Combine::Rescore,
                rescore: Some(r.rescore),
            }
        }
        _ => return Ok(None),
    };
    let inner_named = match &d.inner {
        Retriever::Standard(s) => s.named,
        Retriever::Knn(k) => k.named,
        Retriever::Diversify(_) | Retriever::Rescorer(_) => unreachable!("refused by the parse"),
    };
    if d.named || inner_named {
        // the names the rank docs queries would carry into matched_queries
        return Err(EsException::not_supported(format!(
            "the [_name] of a [{}] retriever, or of the retriever inside it, is not supported yet",
            d.name
        )));
    }
    let has_min_score = d.has_min_score;
    let inner_name = d.inner.name();
    let mut inner = d.inner;
    match &mut inner {
        Retriever::Standard(s) => s.filters.extend(d.filters.iter().copied()),
        Retriever::Knn(k) => k.filters.extend(d.filters.iter().copied()),
        Retriever::Diversify(_) | Retriever::Rescorer(_) => unreachable!("refused by the parse"),
    }
    // StandardRetrieverBuilder.extractToSearchSourceBuilder(compoundUsed)
    let mut sorts: Vec<String> = Vec::new();
    let mut tail_inner_docs = false;
    let tail_query = match &inner {
        Retriever::Standard(s) => {
            for (given, key) in [(s.search_after.is_some(), "search_after"), (s.terminate_after.is_some(), "terminate_after")] {
                if given {
                    return Err(EsException::illegal_argument(format!(
                        "[{key}] cannot be used in children of compound retrievers"
                    )));
                }
            }
            if let Some(sort) = s.sort {
                match &sort.val {
                    JVal::Arr(items) => sorts.extend(items.iter().map(|i| {
                        let mut text = String::new();
                        write(i, &mut text);
                        text
                    })),
                    _ => {
                        let mut text = String::new();
                        write(sort, &mut text);
                        sorts.push(text);
                    }
                }
            }
            // StandardRetrieverBuilder.topDocsQuery: the query (match_all
            // when none), filtered by the pre-filters
            let mut query = String::new();
            match s.query {
                Some(q) => write(q, &mut query),
                None => query.push_str(r#"{"match_all":{}}"#),
            }
            if s.filters.is_empty() {
                Some(query)
            } else {
                let mut text = format!(r#"{{"bool":{{"filter":[{query}"#);
                for f in &s.filters {
                    text.push(',');
                    write(f, &mut text);
                }
                text.push_str("]}}");
                Some(text)
            }
        }
        Retriever::Knn(k) => {
            // KnnRetrieverBuilder.topDocsQuery: its rank docs, filtered by
            // the pre-filters
            tail_inner_docs = true;
            (!k.filters.is_empty()).then(|| {
                let mut text = String::from(r#"{"bool":{"filter":"#);
                write_list(&k.filters, &mut text);
                text.push_str("}}");
                text
            })
        }
        Retriever::Diversify(_) | Retriever::Rescorer(_) => unreachable!("refused by the parse"),
    };
    let mut inner_keys: Vec<(&'static str, String)> = vec![
        ("track_total_hits", "false".to_string()),
        ("stored_fields", r#""_none_""#.to_string()),
        ("size", d.rank_window_size.to_string()),
    ];
    inner_keys.extend(extracted(&inner).into_iter().filter(|(k, _)| *k != "sort"));
    // the shard and doc of each hit recorded in its sort values
    if sorts.is_empty() {
        sorts.push(r#""_score""#.to_string());
    }
    sorts.push(r#""_shard_doc""#.to_string());
    inner_keys.push(("sort", format!("[{}]", sorts.join(","))));
    match &d.combine {
        // DiversifyRetrieverBuilder.finalizeSourceBuilder (the embeddings
        // are asked for by the caller)
        Combine::Mmr { .. } => inner_keys.push(("track_scores", "true".to_string())),
        // RescorerRetrieverBuilder.finalizeSourceBuilder: the rescorers
        Combine::Rescore => {
            let mut text = String::new();
            write(d.rescore.expect("a rescorer's"), &mut text);
            inner_keys.push(("rescore", text));
        }
    }
    Ok(Some(CompoundPlan {
        name: d.name,
        inner_name,
        inner_keys,
        tail_query,
        tail_inner_docs,
        rank_window_size: d.rank_window_size,
        has_min_score,
        min_score: d.min_score,
        combine: d.combine,
    }))
}

/// The `rescore` value of a rescorer retriever at `node` (the body's
/// `retriever`), which the search parses with the index's field types.
pub(crate) fn rescore_section(node: &JNode) -> Option<&JNode> {
    match parse(node, None) {
        Ok(Retriever::Rescorer(r)) => Some(r.rescore),
        _ => None,
    }
}

fn body_retriever(body: &[u8]) -> Option<JNode> {
    if body.is_empty() {
        return None;
    }
    es_data::json::parse(body).ok()
}

/// JSON text of a value, its numbers as given.
pub(crate) fn write(n: &JNode, out: &mut String) {
    match &n.val {
        JVal::Null => out.push_str("null"),
        JVal::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        JVal::Num { raw, .. } => out.push_str(raw),
        JVal::Str(s) => out.push_str(&string(s)),
        JVal::Arr(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(item, out);
            }
            out.push(']');
        }
        JVal::Obj(fields) => {
            out.push('{');
            for (i, (k, v)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&string(k));
                out.push(':');
                write(v, out);
            }
            out.push('}');
        }
    }
}

fn write_list(items: &[&JNode], out: &mut String) {
    out.push('[');
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write(item, out);
    }
    out.push(']');
}

/// The keys a retriever extracts into the source, with their JSON text.
fn extracted(retriever: &Retriever) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    match retriever {
        Retriever::Standard(s) => {
            if !s.filters.is_empty() || s.min_score.is_some() {
                let mut q = String::from(r#"{"bool":{"#);
                let mut clauses = Vec::new();
                if !s.filters.is_empty() {
                    let mut filter = String::from(r#""filter":"#);
                    write_list(&s.filters, &mut filter);
                    clauses.push(filter);
                }
                if let Some(query) = s.query {
                    let mut must = String::from(r#""must":"#);
                    write(query, &mut must);
                    clauses.push(must);
                }
                q.push_str(&clauses.join(","));
                q.push_str("}}");
                out.push(("query", q));
            } else if let Some(query) = s.query {
                let mut q = String::new();
                write(query, &mut q);
                out.push(("query", q));
            }
            for (key, node) in [
                ("search_after", s.search_after),
                ("terminate_after", s.terminate_after),
                ("sort", s.sort),
                ("min_score", s.min_score),
                ("collapse", s.collapse),
            ] {
                if let Some(node) = node {
                    let mut text = String::new();
                    write(node, &mut text);
                    out.push((key, text));
                }
            }
        }
        Retriever::Knn(k) => {
            let JVal::Obj(fields) = &k.object.val else { unreachable!("an object") };
            let mut entry = String::from("{");
            let mut first = true;
            let mut push = |key: &str, text: &str, entry: &mut String| {
                if !first {
                    entry.push(',');
                }
                first = false;
                entry.push_str(&string(key));
                entry.push(':');
                entry.push_str(text);
            };
            for (key, v) in fields {
                if matches!(key.as_str(), "filter" | "_name" | "min_score") {
                    continue;
                }
                let mut text = String::new();
                write(v, &mut text);
                push(key, &text, &mut entry);
            }
            if !k.filters.is_empty() {
                let mut text = String::new();
                write_list(&k.filters, &mut text);
                push("filter", &text, &mut entry);
            }
            if let Some((_, name)) = fields.iter().find(|(key, _)| key == "_name") {
                let mut text = String::new();
                write(name, &mut text);
                push("_name", &text, &mut entry);
            }
            entry.push('}');
            out.push(("knn", format!("[{entry}]")));
        }
        // a compound retriever is run before the source is rewritten
        // (crate::compound_retriever), never extracted
        Retriever::Diversify(_) | Retriever::Rescorer(_) => unreachable!("a compound retriever is not extracted"),
    }
    out
}

/// SearchSourceBuilder.rewrite with a retriever that is not compound:
/// the body with the retriever replaced by what it extracts (a key it
/// extracts replaces the body's own), None when the body has none.
pub(crate) fn extract(body: &[u8]) -> Result<Option<Vec<u8>>, EsException> {
    if body.is_empty() {
        return Ok(None);
    }
    let Ok(root) = es_data::json::parse(body) else {
        // the body's parse failed before, in the REST layer
        return Ok(None);
    };
    let JVal::Obj(fields) = &root.val else {
        return Ok(None);
    };
    let Some((_, node)) = fields.iter().find(|(k, _)| k == "retriever") else {
        return Ok(None);
    };
    let retriever = parse(node, None)?;
    if let Retriever::Diversify(_) | Retriever::Rescorer(_) = retriever {
        return Err(EsException::internal("a compound retriever runs before the source is rewritten"));
    }
    let added = extracted(&retriever);
    let mut out = String::from("{");
    let mut first = true;
    for (k, v) in fields {
        if k == "retriever" || added.iter().any(|(key, _)| key == k) {
            continue;
        }
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str(&string(k));
        out.push(':');
        write(v, &mut out);
    }
    for (k, text) in &added {
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str(&string(k));
        out.push(':');
        out.push_str(text);
    }
    out.push('}');
    Ok(Some(out.into_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rewrite(body: &str) -> String {
        String::from_utf8(extract(body.as_bytes()).unwrap().unwrap()).unwrap()
    }

    fn parse_error(body: &str) -> String {
        let root = es_data::json::parse(body.as_bytes()).unwrap();
        let JVal::Obj(fields) = &root.val else { unreachable!() };
        let e = parse(&fields[0].1, None).err().unwrap();
        match e.parse_location {
            Some((l, c)) => format!("{}: [{l}:{c}] {}", e.error_type, e.reason),
            None => format!("{}: {}", e.error_type, e.reason),
        }
    }

    #[test]
    fn standard_extracts_into_the_source() {
        assert_eq!(
            rewrite(r#"{"size":3,"retriever":{"standard":{"query":{"term":{"a":1.50}},"sort":["b"],"search_after":[6]}}}"#),
            r#"{"size":3,"query":{"term":{"a":1.50}},"search_after":[6],"sort":["b"]}"#
        );
        assert_eq!(
            rewrite(r#"{"retriever":{"standard":{"filter":{"term":{"a":1}},"query":{"match_all":{}},"_name":"x"}}}"#),
            r#"{"query":{"bool":{"filter":[{"term":{"a":1}}],"must":{"match_all":{}}}}}"#
        );
        assert_eq!(
            rewrite(r#"{"min_score":3,"retriever":{"standard":{"min_score":"0.5","terminate_after":0}}}"#),
            r#"{"query":{"bool":{}},"min_score":"0.5"}"#
        );
        assert_eq!(rewrite(r#"{"retriever":{"standard":{}}}"#), "{}");
    }

    #[test]
    fn knn_extracts_a_section_entry() {
        assert_eq!(
            rewrite(
                r#"{"retriever":{"knn":{"_name":"n","field":"v","filter":[{"term":{"a":1}}],"query_vector":[1,2.0],"k":2,"min_score":1}}}"#
            ),
            r#"{"knn":[{"field":"v","query_vector":[1,2.0],"k":2,"filter":[{"term":{"a":1}}],"_name":"n"}]}"#
        );
    }

    #[test]
    fn parse_errors() {
        assert_eq!(parse_error(r#"{"retriever":{}}"#), "parsing_exception: [1:15] retriever malformed, empty clause found");
        assert_eq!(
            parse_error(r#"{"retriever":{"standard":1}}"#),
            "parsing_exception: [1:26] [standard] retriever malformed, no [START_OBJECT] after retriever name"
        );
        assert_eq!(parse_error(r#"{"retriever":{"standart":{}}}"#), "parsing_exception: [1:26] unknown retriever [standart] did you mean [standard]?");
        let root = es_data::json::parse(br#"{"retriever":{"kn":{}}}"#).unwrap();
        let JVal::Obj(fields) = &root.val else { unreachable!() };
        let cause = parse(&fields[0].1, None).err().unwrap().caused_by.unwrap();
        assert_eq!((cause.error_type.as_str(), cause.reason.as_str()), ("named_object_not_found_exception", "[1:20] unknown field [kn]"));
        assert_eq!(
            parse_error(r#"{"retriever":{"standard":{},"knn":{}}}"#),
            "parsing_exception: [1:29] [standard] malformed retriever, expected [END_OBJECT] but found [FIELD_NAME]"
        );
        assert_eq!(
            parse_error(r#"{"retriever":{"standard":{"size":1}}}"#),
            "x_content_parse_exception: [1:27] [standard] unknown field [size]"
        );
        assert_eq!(
            parse_error(r#"{"retriever":{"standard":{"sort":"a"}}}"#),
            "x_content_parse_exception: [1:34] [standard] sort doesn't support values of type: VALUE_STRING"
        );
        assert_eq!(parse_error(r#"{"retriever":{"knn":{}}}"#), "illegal_argument_exception: Required [field, k]");
        assert_eq!(
            parse_error(r#"{"retriever":{"knn":{"field":"v","k":1}}}"#),
            "x_content_parse_exception: Failed to build [knn] after last required field arrived"
        );
        assert_eq!(parse_error(r#"{"retriever":{"rescorer":{}}}"#), "parsing_exception: [1:27] Required [retriever, rescore]");
        assert_eq!(
            parse_error(r#"{"retriever":{"rescorer":{"x":1}}}"#),
            "parsing_exception: [1:31] [1:27] [rescorer] unknown field [x]"
        );
    }
}
