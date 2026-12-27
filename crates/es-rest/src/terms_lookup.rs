// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/indices/TermsLookup.java
//   server/src/main/java/org/elasticsearch/index/query/TermsQueryBuilder.java
//   (TermsLookupFetch, resolveMaxTermsCount, tooManyTermsException)
//   server/src/main/java/org/elasticsearch/index/query/AbstractGeometryQueryBuilder.java
//   (fetch: the get of an indexed shape's document)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The lookup form of the terms query: the terms are the values at `path`
// of another document's source, which the coordinator fetches with a get
// (`preference=_local`, the lookup's routing) while it rewrites the
// request, once for every distinct lookup of the request
// (QueryRewriteContext.registerUniqueAsyncAction), before any shard runs.
// A lookup that resolves to more values than the largest
// `index.max_terms_count` of the searched indices is refused then.
//
// JVM artifact: the async action, its listener and the SetOnce supplier
// the rewritten builder reads; here the request's lookups are resolved on
// first use, while the first index's query is built (after the indices
// are resolved, as ES resolves them before it rewrites), and kept for the
// request's other indices and shards.

use std::sync::Mutex;

use es_index::errors::EsException;
use serde_json::Value;

use crate::action::Node;
use crate::dsl::{err, DslError};

/// TermsLookup: the document and path the terms come from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TermsLookup {
    pub(crate) index: String,
    pub(crate) id: String,
    pub(crate) path: String,
    pub(crate) routing: Option<String>,
}

const FIELDS: &[&str] = &["index", "id", "path", "routing"];

impl TermsLookup {
    /// TermsLookup.parseTermsLookup: the ConstructingObjectParser
    /// "terms_lookup" over the lookup object (index, id and path required,
    /// routing optional).
    pub(crate) fn parse(o: &serde_json::Map<String, Value>) -> Result<TermsLookup, DslError> {
        let (mut index, mut id, mut path, mut routing) = (None, None, None, None);
        for (k, v) in o {
            let slot = match k.as_str() {
                "index" => &mut index,
                "id" => &mut id,
                "path" => &mut path,
                "routing" => &mut routing,
                _ => return Err(err("x_content_parse_exception", crate::aliases::unknown_field("terms_lookup", k, FIELDS))),
            };
            *slot = Some(string_value(k, v)?);
        }
        // ConstructingObjectParser: the missing constructor arguments
        let missing: Vec<&str> = [("index", &index), ("id", &id), ("path", &path)]
            .iter()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| *k)
            .collect();
        if !missing.is_empty() {
            return Err(err("illegal_argument_exception", format!("Required [{}]", missing.join(", "))));
        }
        Ok(TermsLookup { index: index.expect("present"), id: id.expect("present"), path: path.expect("present"), routing })
    }
}

/// ObjectParser's declareString: a string only (ValueType.STRING takes
/// VALUE_STRING alone).
fn string_value(k: &str, v: &Value) -> Result<String, DslError> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(_) => Err(err(
            "x_content_parse_exception",
            format!("[terms_lookup] {k} doesn't support values of type: VALUE_NUMBER"),
        )),
        Value::Bool(_) => Err(err(
            "x_content_parse_exception",
            format!("[terms_lookup] {k} doesn't support values of type: VALUE_BOOLEAN"),
        )),
        Value::Null => Err(err(
            "x_content_parse_exception",
            format!("[terms_lookup] {k} doesn't support values of type: VALUE_NULL"),
        )),
        Value::Array(_) => Err(err(
            "x_content_parse_exception",
            format!("[terms_lookup] {k} doesn't support values of type: START_ARRAY"),
        )),
        Value::Object(_) => Err(err(
            "x_content_parse_exception",
            format!("[terms_lookup] {k} doesn't support values of type: START_OBJECT"),
        )),
    }
}

/// The lookups of one request, each fetched once.
#[derive(Debug, Default)]
pub struct RequestLookups {
    /// resolveMaxTermsCount: the largest `index.max_terms_count` of the
    /// request's concrete indices; None where the request names none
    /// resolved here (the index the query is built for then bounds it)
    pub(crate) max_terms_count: Option<usize>,
    fetched: Mutex<Vec<(TermsLookup, Result<Vec<Value>, EsException>)>>,
    /// the sources of the documents indexed shapes come from (index, id,
    /// routing), each fetched once
    sources: Mutex<Vec<(SourceKey, Result<Option<Vec<u8>>, EsException>)>>,
}

/// A document a query reads the source of: index, id and routing.
pub(crate) type SourceKey = (String, String, Option<String>);

impl RequestLookups {
    pub(crate) fn with_max_terms_count(max_terms_count: usize) -> RequestLookups {
        RequestLookups { max_terms_count: Some(max_terms_count), fetched: Mutex::default(), sources: Mutex::default() }
    }

    /// A document's source, fetched on its first use in the request: None
    /// for a document that does not exist, an empty source for one whose
    /// source is disabled.
    pub(crate) fn source(&self, node: &Node, key: &SourceKey) -> Result<Option<Vec<u8>>, EsException> {
        let mut sources = self.sources.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, r)) = sources.iter().find(|(k, _)| k == key) {
            return r.clone();
        }
        let r = fetch_source(node, key);
        sources.push((key.clone(), r.clone()));
        r
    }

    /// The lookup's values, fetched on its first use in the request.
    pub(crate) fn values(&self, node: &Node, lookup: &TermsLookup, index_max: usize) -> Result<Vec<Value>, EsException> {
        let mut fetched = self.fetched.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, r)) = fetched.iter().find(|(l, _)| l == lookup) {
            return r.clone();
        }
        let r = fetch(node, lookup, self.max_terms_count.unwrap_or(index_max));
        fetched.push((lookup.clone(), r.clone()));
        r
    }
}

/// TermsLookupFetch.execute: a realtime get of the document; its source's
/// raw values at the path (XContentMapValues.extractRawValues over
/// getSourceAsMap), none where the document or its source is missing.
fn fetch(node: &Node, lookup: &TermsLookup, max_terms_count: usize) -> Result<Vec<Value>, EsException> {
    let (svc, routing) = crate::documents::resolve_get_target(node, &lookup.index, lookup.routing.clone())?;
    not_held_here(&svc, &lookup.id, routing.as_deref())?;
    let request = crate::synthetic_vectors::source_request(&svc.mapping(), None, false);
    let found = crate::documents::shard_get_with_source(
        &svc,
        &lookup.id,
        routing.as_deref(),
        true,
        false,
        crate::documents::MATCH_ANY,
        crate::documents::VersionType::Internal,
        false,
        &request,
    )?;
    let Some(g) = found else { return Ok(Vec::new()) };
    let source = crate::synthetic_vectors::get_source(&svc.mapping(), &g, None)?;
    // GetResponse.isSourceEmpty
    let Some(source) = source.filter(|s| !s.is_empty()) else { return Ok(Vec::new()) };
    if !crate::source_filter::detected_as_json(&source) {
        return Err(EsException::not_supported(format!(
            "a [terms] lookup of document [{}] of index [{}], whose source is not JSON, is not supported yet",
            lookup.id,
            svc.name()
        )));
    }
    let parsed = es_data::json::parse(&source).map_err(|e| EsException::internal(e.message))?;
    let map = crate::update::from_node(&parsed, true);
    let values = crate::fetch_fields::extract_raw_values(&lookup.path, &map);
    if values.len() > max_terms_count {
        // rejected while the request is rewritten, before the values are
        // copied into every clause
        return Err(EsException::illegal_argument(too_many_terms(values.len(), max_terms_count)));
    }
    values.iter().map(json_value).collect()
}

/// AbstractGeometryQueryBuilder.fetch's get: a realtime get of the
/// document (`preference=_local`) and its source.
fn fetch_source(node: &Node, (index, id, routing): &SourceKey) -> Result<Option<Vec<u8>>, EsException> {
    let (svc, routing) = crate::documents::resolve_get_target(node, index, routing.clone())?;
    not_held_here(&svc, id, routing.as_deref())?;
    let request = crate::synthetic_vectors::source_request(&svc.mapping(), None, false);
    let found = crate::documents::shard_get_with_source(
        &svc,
        id,
        routing.as_deref(),
        true,
        false,
        crate::documents::MATCH_ANY,
        crate::documents::VersionType::Internal,
        false,
        &request,
    )?;
    let Some(g) = found else { return Ok(None) };
    let source = crate::synthetic_vectors::get_source(&svc.mapping(), &g, None)?;
    Ok(Some(source.unwrap_or_default()))
}

/// A get from the shard this thread holds: a percolator query indexed
/// into the shard it fetches from (whose realtime get the shard's lock,
/// held while the document parses, keeps from running here).
fn not_held_here(svc: &es_index::indices::IndexService, id: &str, routing: Option<&str>) -> Result<(), EsException> {
    let shard = svc.id_shard(id, routing)?;
    if svc.shard_held_here(shard) {
        return Err(EsException::not_supported(format!(
            "a percolator query that fetches document [{id}] from the shard [{}][{shard}] it is indexed into is not supported yet",
            svc.name()
        )));
    }
    Ok(())
}

/// TermsQueryBuilder.tooManyTermsException's message.
pub(crate) fn too_many_terms(count: usize, max: usize) -> String {
    format!(
        "The number of terms [{count}] used in the Terms Query request has exceeded the allowed maximum of [{max}]. \
         This maximum can be set by changing the [index.max_terms_count] index level setting."
    )
}

/// A raw source value as the JSON value an inline terms array holds.
fn json_value(v: &crate::update::Value) -> Result<Value, EsException> {
    use crate::update::Value as V;
    Ok(match v {
        V::Null => Value::Null,
        V::Bool(b) => Value::Bool(*b),
        V::Str(s) => Value::String(s.clone()),
        V::Integer(text) | V::Raw(text) => serde_json::from_str(text).map_err(|e| EsException::internal(e.to_string()))?,
        V::Double(d) => serde_json::Number::from_f64(*d).map(Value::Number).unwrap_or(Value::Null),
        V::List(_) | V::Map(_) => return Err(EsException::internal("a raw source value that is not a leaf")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(s: &str) -> serde_json::Map<String, Value> {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn parses_the_lookup() {
        let l = TermsLookup::parse(&obj(r#"{"index":"i","id":"1","path":"a.b","routing":"r"}"#)).unwrap();
        assert_eq!(l, TermsLookup { index: "i".into(), id: "1".into(), path: "a.b".into(), routing: Some("r".into()) });
        let e = TermsLookup::parse(&obj(r#"{"index":"i"}"#)).unwrap_err();
        assert_eq!(e.reason, "Required [id, path]");
        let e = TermsLookup::parse(&obj(r#"{"index":"i","id":"1","path":"p","x":1}"#)).unwrap_err();
        assert_eq!((e.kind, e.reason.as_str()), ("x_content_parse_exception", "[terms_lookup] unknown field [x]"));
        let e = TermsLookup::parse(&obj(r#"{"index":"i","id":2,"path":"p"}"#)).unwrap_err();
        assert_eq!(e.reason, "[terms_lookup] id doesn't support values of type: VALUE_NUMBER");
    }

    #[test]
    fn too_many_terms_message() {
        assert!(too_many_terms(3, 2).starts_with("The number of terms [3] used in the Terms Query request has exceeded"));
    }
}
