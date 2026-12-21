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
// query_vector_builder and rescore_vector. Retrievers registered only by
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
}

pub(crate) struct Knn<'a> {
    object: &'a JNode,
    filters: Vec<&'a JNode>,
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
        "rescorer" | "diversify" => {
            return Err(EsException::not_supported(format!("the [{name}] retriever is not supported yet")));
        }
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
            "_name" => {}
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
    Ok(Knn { object, filters })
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
        assert_eq!(parse_error(r#"{"retriever":{"rescorer":{}}}"#), "feature_not_supported: the [rescorer] retriever is not supported yet");
    }
}
