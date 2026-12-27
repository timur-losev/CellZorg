// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below), and
//   apache/lucene 10.5.2 lucene/core/src/java/org/apache/lucene/search/
//   {NamedMatches,MatchesUtils,BooleanWeight,DisjunctionMaxQuery}.java
//   (Apache-2.0, notice in THIRD_PARTY_LICENSES.md)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (modules/percolator/src/main/java/org/elasticsearch/percolator/...):
//   PercolatorFieldMapper.java (parse, parseQueryBuilder, createQueryBuilderField,
//     processQuery's UNKNOWN result, PercolatorFieldType.termQuery,
//     createCandidateQuery, extractTermsAndRanges), BinaryRange.java
//   PercolateQueryBuilder.java (PARSER, the constructors, doRewrite, doToQuery,
//     createStore, readQueryBuilder, newPercolateSearchContext)
//   PercolateQuery.java (createWeight: the candidates' scores, explain)
//   PercolatorMatchedSlotSubFetchPhase.java (the slot and matched queries fields)
//   PercolatorHighlightSubFetchPhase.java (each slot's highlight fields)
// and server/src/main/java/org/elasticsearch/index/query/AbstractQueryBuilder.java
// (parseTopLevelQuery's query name consumer, parseInnerQueryBuilder, rewrite),
// Rewriteable.java (rewriteAndFetch), TermsQueryBuilder.java and
// AbstractGeometryQueryBuilder.java (doRewrite's fetches),
// server/src/main/java/org/elasticsearch/index/mapper/BinaryFieldMapper.java
// (CustomBinaryDocValuesField's encoding); from Lucene, findNamedMatches,
// fromSubMatches and the matches of BooleanWeight and DisjunctionMaxQuery.
//
// The percolator: a field that indexes a query (the query builder
// serialized as the transport layer writes it, beside what QueryAnalyzer
// extracts of it), the percolate query that runs the stored queries of an
// index against documents given in the request (or fetched), and the
// fetch sub phase that names the documents (slots) each hit matched and
// the named queries of it that matched them. What QueryAnalyzer extracts
// (query_analyzer.rs) is indexed as Elasticsearch indexes it, and the
// percolate query's candidate query reads it to pick the stored queries
// worth running against the documents (each is run, whatever the score
// mode: DIVERGENCES D-0121).

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use core_codec_lucene::indexing_chain::{DocField, DocValue};
use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::explain::Explanation;
use core_codec_lucene::search::{CustomQuery, Query, ReaderRewrite, ScoreFunction, ScoreFunctionRef};
use es_codec::stream::{StreamIn, StreamOut};
use es_data::document::DocError;
use es_data::json::{JVal, Node as JNode};
use es_data::mapping::percolator::Percolator;
use es_data::mapping::Mapping;
use es_index::errors::EsException;
use es_index::sample_index::{SampleError, SampleIndex};
use serde_json::Value;

use crate::dsl::{check_value_type, err, Cx, DslError, FieldKind, FieldMap, FieldTypes, ValueType};
use crate::fetch_fields::{DocumentField, Fetched};
use crate::query_analyzer::AnalyzeError;
use crate::query_wire;

const NAME: &str = "percolate";

/// TransportVersion.current() of 9.6.0, which createQueryBuilderField
/// writes before the query builder (an index created on or after 8.8.0)
const TRANSPORT_VERSION: i32 = 9_610_006;

/// PercolatorMatchedSlotSubFetchPhase.FIELD_NAME_PREFIX
const SLOT_FIELD_PREFIX: &str = "_percolator_document_slot";

/// The ClassCastException of a span query's cast of a NamedQuery (the
/// JDK's message for the two Lucene 10.5.2 classes in their modules)
const NAMED_SPAN_CAST: &str = "class org.apache.lucene.search.NamedMatches$NamedQuery cannot be cast to class org.apache.lucene.queries.spans.SpanQuery (org.apache.lucene.search.NamedMatches$NamedQuery is in module org.apache.lucene.core@10.5.2 of loader 'app'; org.apache.lucene.queries.spans.SpanQuery is in module org.apache.lucene.queries@10.5.2 of loader 'app')";

/// Install what indexes percolator queries (once, at node start).
pub fn install() {
    es_data::document::install_percolator_queries(Box::new(Queries));
}

// ---------------------------------------------------------------------------
// PercolatorFieldMapper.parse

struct Queries;

fn doc_err(kind: &str, reason: impl Into<String>) -> DocError {
    DocError { error_type: kind.to_string(), reason: reason.into(), caused_by: None, java: false, parse_location: None, metadata: Vec::new() }
}

fn doc_error(e: &EsException) -> DocError {
    DocError {
        caused_by: e.caused_by.as_deref().map(|c| Box::new(doc_error(c))),
        java: !e.is_elasticsearch,
        metadata: e.metadata.clone(),
        ..doc_err(&e.error_type, e.reason.clone())
    }
}

impl es_data::document::PercolatorQueries for Queries {
    fn parse(&self, mapping: &Mapping, p: &Percolator, query: &JNode) -> Result<Vec<DocField>, (DocError, String)> {
        let value = parse_query_builder(query)?;
        // the query as the percolate context builds it (no unmapped
        // fields): its parse and toQuery failures, the latter thrown once
        // the parser stands at the query's end
        // (its nowInMillis: the time the document is parsed)
        let mut map = FieldMap::clone(&percolate_context(mapping));
        map.now_millis = Some(es_index::shard::now_millis());
        map.analysis_wrappers = true;
        // the fetches of rewriteAndFetch: the node's client; the index
        // the document is written to (an item of a more_like_this query
        // defaults to it)
        map.client = crate::node_client::installed_client();
        map.index_name = es_index::indices::writing_index().unwrap_or_default();
        // (QueryBuilder.toQuery: no SearchExecutionContext.toQuery
        // wrapping)
        let lucene = crate::dsl::parse_query_named_wrapped(&value, &FieldTypes::Mapping(&map))
            .map_err(|e| (doc_error(&crate::action::dsl_exception(e.without_to_query_wrapping())), query.end_location()))?;
        // Rewriteable.rewriteAndFetch without a shard, then
        // createQueryBuilderField
        let builder = query_wire::from_json(&value).map_err(|u| {
            let e = EsException::not_supported(format!("a percolator query holding a [{}] query is not supported yet", u.0));
            (doc_error(&e), query.end_location())
        })?;
        // the fetches, which the parse above made (and cached) already
        let mut fetched_any = false;
        let types = FieldTypes::Mapping(&map);
        let builder = builder
            .fetch(&mut |f: &query_wire::Fetch| -> Result<query_wire::Kind, DslError> {
                fetched_any = true;
                let kind = match f {
                    query_wire::Fetch::TermsLookup { lookup, .. } => {
                        let lookup = crate::terms_lookup::TermsLookup::parse(lookup.as_object().expect("a lookup object"))?;
                        let values = types
                            .client()
                            .terms_lookup(&lookup, usize::MAX)
                            .map_err(|e| DslError { exception: Some(Box::new(e)), ..crate::dsl::err("exception", "") })?;
                        f.fetched(Some(&values), None)
                    }
                    query_wire::Fetch::IndexedShape { body, .. } => f.fetched(None, crate::geo_shape_query::fetch_shape(body, &types)?),
                };
                kind.ok_or_else(|| crate::dsl::unsupported("a percolator query whose fetched shape is missing"))
            })
            .map_err(|e| (doc_error(&crate::action::dsl_exception(e.without_to_query_wrapping())), query.end_location()))?;
        // (doToQuery of a more_like_this query of documents fetches
        // their term vectors)
        if fetched_any || builder.reads_documents() {
            es_index::shard::request_flush_after_write();
        }
        let rewritten = query_wire::rewrite(builder.clone());
        // processQuery reads the rewritten builder's query (a clause
        // rewritten to match_none empties its parent; a fetched
        // geo_shape has no strategy)
        let lucene = if fetched_any || rewritten.bytes() != builder.bytes() {
            crate::dsl::parse_query_named_wrapped(&rewritten.to_json(), &FieldTypes::Mapping(&map))
                .map_err(|e| (doc_error(&crate::action::dsl_exception(e.without_to_query_wrapping())), query.end_location()))?
        } else {
            lucene
        };
        let builder = rewritten;
        // toQuery in the percolate context, which rewrites to named
        // queries: a span query's cast of a named span clause
        if builder.named_span_clause() {
            let e = DocError { java: true, ..doc_err("class_cast_exception", NAMED_SPAN_CAST) };
            return Err((e, query.end_location()));
        }
        let mut out = StreamOut::new();
        out.write_vint(TRANSPORT_VERSION);
        builder.write(&mut out);
        let bytes = out.into_bytes();
        // BinaryFieldMapper.indexValue: CustomBinaryDocValuesField, the
        // count of values, then each one's length and bytes
        let mut dv = StreamOut::new();
        dv.write_vint(1);
        dv.write_vint(bytes.len() as i32);
        dv.write_bytes(&bytes);
        let mut qb = DocField::new(p.query_builder_field());
        qb.doc_value = Some(DocValue::Binary(dv.into_bytes()));
        // processQuery
        // (toQuery then processQuery: a query builder built against the
        // shard's field infos fails here)
        let analysis = crate::query_analyzer::analyze(&lucene, &map).map_err(|e| {
            let error = match e {
                AnalyzeError::Illegal(reason) => doc_err("illegal_argument_exception", reason),
                AnalyzeError::Build(e) => match e.downcast_ref::<DslError>() {
                    Some(d) => doc_error(&crate::action::dsl_exception(d.clone().without_to_query_wrapping())),
                    None => match crate::search::runtime_failure(&*e, &lucene) {
                        Some(x) => doc_error(&x),
                        None => doc_err("illegal_state_exception", e.to_string()),
                    },
                },
            };
            (error, query.end_location())
        })?;
        let mut fields = vec![qb];
        fields.extend(crate::query_analyzer::process_query(p, &analysis));
        Ok(fields)
    }
}

/// PercolatorFieldMapper.parseQueryBuilder: parseTopLevelQuery over the
/// field's value, refusing has_child, has_parent and knn as each is
/// parsed. The value as JSON.
fn parse_query_builder(query: &JNode) -> Result<Value, (DocError, String)> {
    match &query.val {
        JVal::Obj(entries) if entries.is_empty() => {
            // parseInnerQueryBuilder: '{}' at its END_OBJECT
            let at = query.end_location();
            return Err((doc_err("illegal_argument_exception", format!("query malformed, empty clause found at [{at}]")), at));
        }
        JVal::Obj(_) => {}
        other => {
            // the token after the value: where nextToken left the parser
            let width = match other {
                JVal::Null => 4,
                JVal::Bool(b) => if *b { 4 } else { 5 },
                JVal::Num { raw, .. } => raw.len(),
                JVal::Str(s) => serde_json::to_string(s).map(|s| s.len()).unwrap_or(0),
                JVal::Arr(_) | JVal::Obj(_) => 0,
            };
            let (line, col) = (query.line, query.column + width);
            let e = DocError {
                parse_location: Some((line, col)),
                ..doc_err("parsing_exception", "[_na] query malformed, must start with start_object")
            };
            return Err((e, format!("{line}:{col}")));
        }
    }
    refuse_queries(query)?;
    Ok(node_value(query))
}

/// The queries parseQueryBuilder's consumer refuses, met in the order
/// they finish parsing (inner queries first); one inside a bool clause is
/// rethrown by bool's ObjectParser as the failure of that field.
fn refuse_queries(q: &JNode) -> Result<(), (DocError, String)> {
    let JVal::Obj(entries) = &q.val else { return Ok(()) };
    let Some((name, body)) = entries.first() else { return Ok(()) };
    if let JVal::Obj(fields) = &body.val {
        for (key, v) in fields {
            let inner: Vec<&JNode> = match (name.as_str(), key.as_str()) {
                ("bool", "must" | "should" | "filter" | "must_not") | ("dis_max", "queries") => elements(v),
                ("constant_score", "filter")
                | ("boosting", "positive" | "negative")
                | ("function_score" | "nested" | "has_child" | "has_parent" | "script_score" | "field_masking_span", "query") => vec![v],
                ("function_score", "functions") => elements(v)
                    .into_iter()
                    .filter_map(|f| match &f.val {
                        JVal::Obj(o) => o.iter().find(|(k, _)| k == "filter").map(|(_, n)| n),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            for i in inner {
                refuse_queries(i).map_err(|(e, at)| match name.as_str() {
                    "bool" => (
                        DocError {
                            caused_by: Some(Box::new(e)),
                            ..doc_err("x_content_parse_exception", format!("[{at}] [bool] failed to parse field [{key}]"))
                        },
                        at,
                    ),
                    _ => (e, at),
                })?;
            }
        }
    }
    match name.as_str() {
        "has_child" | "has_parent" | "knn" => Err((
            doc_err("illegal_argument_exception", format!("the [{name}] query is unsupported inside a percolator query")),
            body.end_location(),
        )),
        _ => Ok(()),
    }
}

fn elements(v: &JNode) -> Vec<&JNode> {
    match &v.val {
        JVal::Arr(items) => items.iter().collect(),
        _ => vec![v],
    }
}

/// A parsed value as JSON (its numbers as serde reads their text)
fn node_value(n: &JNode) -> Value {
    match &n.val {
        JVal::Null => Value::Null,
        JVal::Bool(b) => Value::Bool(*b),
        JVal::Num { raw, .. } => serde_json::from_str(raw).unwrap_or(Value::Null),
        JVal::Str(s) => Value::String(s.clone()),
        JVal::Arr(items) => Value::Array(items.iter().map(node_value).collect()),
        JVal::Obj(entries) => Value::Object(entries.iter().map(|(k, v)| (k.clone(), node_value(v))).collect()),
    }
}

thread_local! {
    /// the percolate field types of the mappings this thread indexed
    /// queries for, by the mapping source's hash
    static CONTEXTS: std::cell::RefCell<HashMap<u64, Arc<FieldMap>>> = std::cell::RefCell::new(HashMap::new());
}

/// QueryRewriteContext.failIfFieldMappingNotFound's text field type
/// (TextFieldMapper.Builder over the index's analyzers), when the index
/// maps unmapped fields as text (index.percolator.map_unmapped_fields_as_text)
fn unmapped_text(mapping: &Mapping) -> Option<Arc<crate::dsl::MappedField>> {
    if !mapping.param_defaults.map_unmapped_fields_as_text {
        return None;
    }
    let text = serde_json::json!({"properties": {"text": {"type": "text"}}});
    let map = crate::dsl::kinds_from_mapping_with(&text, &mapping.analysis);
    map.get("text").cloned().map(Arc::new)
}

/// PercolateQueryBuilder.newPercolateSearchContext over the mapping:
/// unmapped fields refused, or read as text fields where the index maps
/// them so (configureContext)
fn percolate_context(mapping: &Mapping) -> Arc<FieldMap> {
    let source = es_data::mapping_source::mapping_source_bytes(mapping);
    let as_text = mapping.param_defaults.map_unmapped_fields_as_text;
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        source.hash(&mut h);
        as_text.hash(&mut h);
        h.finish()
    };
    if let Some(m) = CONTEXTS.with(|c| c.borrow().get(&key).cloned()) {
        return m;
    }
    let value: Value = serde_json::from_slice(&source).unwrap_or_default();
    let mut map: FieldMap = crate::dsl::kinds_from_mapping_with(&value, &mapping.analysis);
    crate::dsl::index_flags_from(&mut map, mapping);
    map.limits.allow_unmapped_fields = false;
    map.all_fields_exist = true;
    map.unmapped_text = unmapped_text(mapping);
    let map = Arc::new(map);
    CONTEXTS.with(|c| {
        let mut cache = c.borrow_mut();
        if cache.len() > 64 {
            cache.clear();
        }
        cache.insert(key, map.clone());
    });
    map
}

// ---------------------------------------------------------------------------
// PercolateQueryBuilder

/// Where the documents to percolate come from
enum Documents {
    /// `document` or `documents`, each copied as JSON (parseDocument)
    Given(Vec<Vec<u8>>),
    /// `index` and `id`: the indexed document, fetched by the rewrite
    Indexed { index: String, id: String, routing: Option<String> },
}

/// PercolateQueryBuilder.fromXContent, doRewrite and doToQuery
pub(crate) fn parse(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| err("parsing_exception", format!("[{NAME}] query malformed, no start_object after query name")))?;
    let (mut field, mut document, mut documents, mut id, mut index, mut routing) = (None, None, None, None, None, None);
    let (mut version, mut set_name, mut query_name, mut boost) = (None, None, None, 1.0f32);
    // the members of the exclusive (and required) set, as they came
    let mut exclusive: Vec<&str> = Vec::new();
    let string = |v: &Value| v.as_str().unwrap_or_default().to_string();
    for (k, v) in obj {
        let ty = match k.as_str() {
            "field" | "id" | "index" | "routing" | "preference" | "name" | "_name" => ValueType::String,
            "document" => ValueType::Object,
            "documents" => ValueType::ObjectArray,
            // declareLong and declareFloat take a number or a string
            "version" | "boost" => ValueType::Float,
            _ => return Err(err("x_content_parse_exception", format!("[{NAME}] unknown field [{k}]"))),
        };
        check_value_type(NAME, k, ty, v)?;
        if matches!(k.as_str(), "document" | "documents" | "id") {
            exclusive.push(k);
        }
        match k.as_str() {
            "field" => field = Some(string(v)),
            "id" => id = Some(string(v)),
            "index" => index = Some(string(v)),
            "routing" => routing = Some(string(v)),
            // TransportGetAction on one node: every preference reads the
            // only copy there is
            "preference" => {}
            "name" => set_name = Some(string(v)),
            "_name" => query_name = Some(string(v)),
            "document" => document = Some(serde_json::to_vec(v).expect("JSON")),
            "documents" => {
                documents = Some(match v {
                    Value::Array(items) => items.iter().map(|d| serde_json::to_vec(d).expect("JSON")).collect(),
                    one => vec![serde_json::to_vec(one).expect("JSON")],
                })
            }
            "version" => {
                version = Some(match v {
                    Value::Number(n) => n.as_i64().ok_or_else(|| err("x_content_parse_exception", format!("[{NAME}] failed to parse field [version]")))?,
                    other => string(other)
                        .parse::<i64>()
                        .map_err(|_| err("x_content_parse_exception", format!("[{NAME}] failed to parse field [version]")))?,
                })
            }
            _ => boost = crate::dsl::boost_value(NAME, v)?,
        }
    }
    // ObjectParser.parse: the exclusive, then the required field sets;
    // ConstructingObjectParser: the missing constructor arguments, then
    // the constructor
    if exclusive.len() > 1 {
        return Err(err(
            "illegal_argument_exception",
            format!("The following fields are not allowed together: [{}] ", exclusive.join(", ")),
        ));
    }
    if exclusive.is_empty() {
        return Err(err("illegal_argument_exception", "Required one of fields [document, documents, id], but none were specified."));
    }
    let Some(field) = field else {
        return Err(err("illegal_argument_exception", "Required [field]"));
    };
    let built = |reason: &str| DslError {
        caused_by: vec![("illegal_argument_exception", reason.to_string())],
        ..err("x_content_parse_exception", format!("Failed to build [{NAME}] after last required field arrived"))
    };
    let source = match (id, document, documents) {
        (Some(id), ..) => {
            let Some(index) = index else { return Err(built("[index] is a required argument")) };
            if version.is_some() {
                return Err(crate::dsl::unsupported(format!(
                    "the [version] of the indexed document of a [{NAME}] query is not supported yet"
                )));
            }
            Documents::Indexed { index, id, routing }
        }
        (None, Some(d), _) => Documents::Given(vec![d]),
        (None, None, Some(ds)) => Documents::Given(ds),
        (None, None, None) => unreachable!("one of the required set"),
    };
    crate::dsl::check_boost(NAME, body, boost)?;
    let FieldTypes::Mapping(map) = types;
    // doRewrite: no documents makes it a get of no index and no id; the
    // coordinator fetches an indexed document once
    if matches!(&source, Documents::Given(d) if d.is_empty()) {
        let mut e = EsException::new("action_request_validation_exception", "Validation Failed: 1: index is missing;2: id is missing;", 400);
        e.is_elasticsearch = true;
        return Err(DslError { exception: Some(Box::new(e)), ..err("exception", "") });
    }
    // the coordinator's mapping-free parse only checks the body (the
    // indexed document is fetched once the indices are resolved)
    if map.parse_only || map.coordinator {
        return crate::dsl::named(cx, NAME, query_name, Query::MatchAll);
    }
    let sources = match source {
        Documents::Given(d) => d,
        Documents::Indexed { index, id, routing } => {
            let key = (index.clone(), id.clone(), routing);
            let whole = |e: EsException| DslError { exception: Some(Box::new(e)), ..err("exception", "") };
            match types.client().document_source(&key).map_err(whole)? {
                None => {
                    return Err(whole(EsException::new(
                        "resource_not_found_exception",
                        format!("indexed document [{index}/{id}] couldn't be found"),
                        404,
                    )))
                }
                Some(s) if s.is_empty() => {
                    return Err(whole(EsException::illegal_argument(format!("indexed document [{index}/{id}] source disabled"))))
                }
                Some(s) => vec![s],
            }
        }
    };
    let query = to_query(&field, set_name, sources, map)?;
    // PercolateQuery's weight scores without the boost
    crate::dsl::named(cx, NAME, query_name, query)
}

/// doToQuery
fn to_query(field: &str, set_name: Option<String>, sources: Vec<Vec<u8>>, map: &FieldMap) -> Result<Query, DslError> {
    if !map.limits.allow_expensive_queries {
        return Err(crate::dsl::expensive::refused(format!(
            "[{NAME}] queries cannot be executed when 'search.allow_expensive_queries' is set to false."
        )));
    }
    let Some(mapped) = map.get(field) else {
        return Err(err("query_shard_exception", format!("field [{field}] does not exist")));
    };
    if mapped.type_name != es_data::mapping::percolator::PERCOLATOR {
        return Err(err(
            "query_shard_exception",
            format!("expected field [{field}] to be of type [percolator], but is of type [{}]", mapped.type_name),
        ));
    }
    let node = map.client.node().filter(|_| !map.index_name.is_empty()).ok_or_else(|| {
        crate::dsl::unsupported(format!("a [{NAME}] query on an index given by its directory is not supported yet"))
    })?;
    let whole = |e: EsException| DslError { exception: Some(Box::new(e)), ..err("exception", "") };
    let (svc, _) = crate::documents::resolve_get_index(&node, &map.index_name, None).map_err(whole)?;
    let mapping = svc.mapping();
    let Some(es_data::mapping::LeafKind::Percolator(p)) = mapping.lookup(field).map(|f| &f.kind) else {
        return Err(err("query_shard_exception", format!("field [{field}] does not exist")));
    };
    let qb_field = p.query_builder_field().to_string();
    // SearchExecutionContext.parseDocument of each, under toQuery's
    // QueryShardException
    let index = es_index::sample_index::percolate_index(&mapping, &sources).map_err(|e| {
        let thrown = match e {
            SampleError::Document(d) => EsException::from(d),
            SampleError::Rejected(reason) => EsException::illegal_argument(reason),
            SampleError::Io(e) => EsException::internal(e.to_string()),
        };
        let mut failed = EsException::new("query_shard_exception", format!("failed to create query: {}", thrown.reason), 400);
        failed.caused_by = Some(Box::new(thrown));
        whole(failed)
    })?;
    let mut context = map.clone();
    context.limits.allow_unmapped_fields = false;
    context.unmapped_text = unmapped_text(&mapping);
    let documents = Arc::new(PercolatorDocuments::new(index, sources).map_err(|e| whole(EsException::internal(e.to_string())))?);
    let candidate = documents.candidate_query(p).map_err(|e| whole(EsException::internal(e.to_string())))?;
    let name = set_name.unwrap_or_else(|| field.to_string());
    Ok(Query::Custom(CustomQuery(Arc::new(PercolateQuery {
        name,
        qb_field,
        documents,
        candidate,
        context: Arc::new(context),
        stored: Mutex::new(HashMap::new()),
    }))))
}

/// PercolatorFieldType.createCandidateQuery: the stored queries worth
/// running (the candidates), and the query's Query.toString
struct CandidateQuery {
    query: Query,
    text: String,
}

/// Query.toString in a default field of its own (Term.toString of a term:
/// its UTF-8 text, else BytesRef.toString)
fn term_query_text(field: &str, term: &[u8]) -> String {
    format!("{field}:{}", core_codec_lucene::weight_explain::term_text(term))
}

/// String.compareTo: UTF-16 code unit order
fn java_sorted(mut texts: Vec<String>) -> Vec<String> {
    texts.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    texts
}

/// The index of the documents percolated (MemoryIndex or the
/// multi-document searcher), with its root documents by slot when it
/// holds nested ones
struct PercolatorDocuments {
    index: Mutex<SampleIndex>,
    /// the documents percolated, as given (PercolateQuery.getDocuments)
    sources: Vec<Vec<u8>>,
    max_doc: i32,
    /// buildRootDocsSlots: the root documents' ids, when some documents
    /// are nested ones (they are excluded from the stored queries' matches)
    root_docs: Option<Vec<i32>>,
}

impl PercolatorDocuments {
    fn new(mut index: SampleIndex, sources: Vec<Vec<u8>>) -> Result<PercolatorDocuments, BoxErr> {
        let reader = index.reader_mut();
        let max_doc: i32 = reader.leaves.iter().map(|l| l.seg.max_doc).sum();
        let mut roots: Vec<i32> =
            core_codec_lucene::search::search(reader, &crate::nested_helper::non_nested_filter(), max_doc.max(1) as usize)?
                .into_iter()
                .map(|h| h.doc)
                .collect();
        roots.sort_unstable();
        let root_docs = (roots.len() as i32 != max_doc).then_some(roots);
        Ok(PercolatorDocuments { index: Mutex::new(index), sources, max_doc, root_docs })
    }

    /// filterNestedDocs: a stored query matches root documents only
    fn filtered(&self, q: Query) -> Query {
        match self.root_docs {
            Some(_) => Query::Bool {
                must: vec![q],
                should: vec![],
                must_not: vec![],
                filter: vec![crate::nested_helper::non_nested_filter()],
                minimum_should_match: 0,
            },
            None => q,
        }
    }

    /// The documents a query matches, by doc id, with their scores
    fn matches(&self, q: &Query) -> Result<Vec<(i32, f32)>, BoxErr> {
        let mut index = self.index.lock().unwrap_or_else(|e| e.into_inner());
        let reader: &mut IndexReader = index.reader_mut();
        let mut hits: Vec<(i32, f32)> =
            core_codec_lucene::search::search(reader, q, self.max_doc.max(1) as usize)?.into_iter().map(|h| (h.doc, h.score)).collect();
        hits.sort_by_key(|h| h.0);
        Ok(hits)
    }

    /// extractTermsAndRanges, then createCandidateQuery: every term of the
    /// first leaf as field, separator, term (fields by number, terms in
    /// order), the bounds of each field of one-dimension points (in the
    /// order a HashMap of their names iterates); a CoveringQuery of the
    /// terms and ranges whose minimum is the stored query's
    /// minimum_should_match_field, unless they and the failed clause
    /// exceed the clause count (then a TermInSetQuery and the ranges), or
    /// the stored queries whose extraction failed
    fn candidate_query(&self, p: &Percolator) -> Result<CandidateQuery, BoxErr> {
        let mut index = self.index.lock().unwrap_or_else(|e| e.into_inner());
        let reader: &mut IndexReader = index.reader_mut();
        let mut terms = Vec::new();
        let mut ranges: Vec<(String, Vec<u8>, Vec<u8>)> = Vec::new();
        if let Some(leaf) = reader.leaves.first_mut() {
            let mut infos: Vec<(i32, String, i32)> =
                leaf.seg.fields.iter().map(|f| (f.number, f.name.clone(), f.point_index_dims)).collect();
            infos.sort_by_key(|f| f.0);
            for (_, name, dims) in infos {
                if let Some(data) = leaf.seg.field_data(&name)? {
                    for term in data.terms.keys() {
                        let mut t = name.as_bytes().to_vec();
                        t.push(crate::query_analyzer::FIELD_VALUE_SEPARATOR);
                        t.extend_from_slice(term);
                        terms.push(t);
                    }
                }
                if dims == 1 {
                    if let Some((min, max)) = leaf.seg.point_bounds(&name)? {
                        ranges.push((name, min, max));
                    }
                }
            }
        }
        let names: Vec<&str> = ranges.iter().map(|r| r.0.as_str()).collect();
        let order = core_codec_lucene::java_hash::hash_map_order(&names);
        let ranges: Vec<&(String, Vec<u8>, Vec<u8>)> = order.into_iter().map(|i| &ranges[i]).collect();
        let can_use_msm = 1 + terms.len() + ranges.len() <= core_codec_lucene::intervals::max_clause_count();
        let range_field = p.range_field();
        let mut sub_queries = Vec::new();
        let mut sub_texts = Vec::new();
        for (name, min, max) in &ranges {
            let range = crate::query_analyzer::encode_range(name, min, max);
            let half = range.len() / 2;
            sub_texts.push(format!(
                "{range_field}:<ranges:[{} TO {}]>",
                core_codec_lucene::weight_explain::bytes_ref_string(&range[..half]),
                core_codec_lucene::weight_explain::bytes_ref_string(&range[half..])
            ));
            sub_queries.push(Query::RangeField {
                field: range_field.to_string(),
                range,
                relation: core_codec_lucene::range_field::RangeRelation::Intersects,
            });
        }
        let terms_field = p.extracted_terms_field();
        let failed_field = p.extraction_result_field();
        let failed = Query::Term { field: failed_field.to_string(), term: es_data::mapping::percolator::EXTRACTION_FAILED.as_bytes().to_vec() };
        let failed_text = term_query_text(failed_field, es_data::mapping::percolator::EXTRACTION_FAILED.as_bytes());
        let mut should = Vec::new();
        let mut texts = Vec::new();
        if can_use_msm {
            for t in &terms {
                sub_texts.push(term_query_text(terms_field, t));
                sub_queries.push(Query::Term { field: terms_field.to_string(), term: t.clone() });
            }
            let minimum = crate::terms_set::long_field_minimum(p.minimum_should_match_field());
            // CoveringQuery.toString: its queries' texts sorted
            texts.push(format!(
                "CoveringQuery(queries=[{}], minimumNumberMatch={})",
                java_sorted(sub_texts).join(", "),
                minimum.0.to_string()
            ));
            should.push(Query::Covering { queries: sub_queries, minimum });
        } else {
            // TermInSetQuery: its terms sorted, once each
            let mut sorted = terms.clone();
            sorted.sort();
            sorted.dedup();
            let listed: Vec<String> = sorted.iter().map(|t| core_codec_lucene::weight_explain::term_text(t)).collect();
            texts.push(format!("{terms_field}:({})", listed.join(" ")));
            should.push(Query::TermSet { field: terms_field.to_string(), terms: sorted });
            should.extend(sub_queries);
            texts.extend(sub_texts);
        }
        should.push(failed);
        texts.push(failed_text);
        let query = Query::Bool { must: vec![], should, must_not: vec![], filter: vec![], minimum_should_match: 0 };
        Ok(CandidateQuery { query, text: texts.join(" ") })
    }

    /// percolatorIndexSearcher.explain(query, 0): the query's explanation
    /// of the index's first document (a nested one where the first
    /// percolated document holds some), by the searcher's similarity
    /// (BM25Similarity) and without a query cache
    fn explain_first(&self, q: &Query, context: &FieldMap) -> Result<Explanation, BoxErr> {
        let mut index = self.index.lock().unwrap_or_else(|e| e.into_inner());
        let text = crate::explain::EsQueryText::new(context);
        let cx = core_codec_lucene::weight_explain::ExplainContext {
            sim: core_codec_lucene::search::Similarity::LUCENE_BM25,
            sim_name: "BM25Similarity",
            text: &text,
            query_cache: false,
        };
        Ok(core_codec_lucene::weight_explain::explain_docs(index.reader_mut(), q, &cx, &[(0, 0)])?.remove(0))
    }

    /// Lucene.searchWithoutBulkScorer(searcher, query, 1): the top score
    fn top_score(&self, q: &Query) -> Result<Option<f32>, BoxErr> {
        let mut index = self.index.lock().unwrap_or_else(|e| e.into_inner());
        Ok(core_codec_lucene::search::search(index.reader_mut(), q, 1)?.first().map(|h| h.score))
    }
}

/// PercolateQuery: each document of the index holding a stored query (a
/// candidate) matches when its query matches one of the percolated
/// documents, scoring as the best of them does
struct PercolateQuery {
    /// the query's name (`name`, else the field's), for the slot field
    name: String,
    /// the percolator field's query_builder_field
    qb_field: String,
    documents: Arc<PercolatorDocuments>,
    /// the stored queries worth running
    candidate: CandidateQuery,
    /// the percolate context the stored queries are built in
    context: Arc<FieldMap>,
    /// each segment's stored queries, read once
    stored: Mutex<HashMap<String, Arc<Vec<Option<Vec<u8>>>>>>,
}

impl PercolateQuery {
    /// PercolateQuery.toString: each document's source and a newline,
    /// then the candidate query
    fn text(&self) -> String {
        let mut sources = String::new();
        for s in &self.documents.sources {
            sources.push_str(&String::from_utf8_lossy(s));
            sources.push('\n');
        }
        format!("PercolateQuery{{document_sources={{{sources}}},inner={{{}}}}}", self.candidate.text)
    }
}

impl fmt::Debug for PercolateQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PercolateQuery").field("name", &self.name).field("field", &self.qb_field).finish()
    }
}

impl PercolateQuery {
    /// The stored queries of a segment (BinaryDocValues by doc)
    fn stored_of(&self, seg: &core_codec_lucene::reader::SegmentHandle) -> Result<Arc<Vec<Option<Vec<u8>>>>, BoxErr> {
        if let Some(s) = self.stored.lock().unwrap_or_else(|e| e.into_inner()).get(&seg.seg_name) {
            return Ok(s.clone());
        }
        let values = Arc::new(seg.binary_dv_by_doc(&self.qb_field)?.unwrap_or_default());
        self.stored.lock().unwrap_or_else(|e| e.into_inner()).insert(seg.seg_name.clone(), values.clone());
        Ok(values)
    }

    /// createStore's query of a document: its stored builder read, then
    /// built in the percolate context (None: no stored query)
    fn stored_query(&self, stored: &[Option<Vec<u8>>], doc: usize) -> Result<Option<(Value, Query)>, BoxErr> {
        let Some(Some(bytes)) = stored.get(doc) else { return Ok(None) };
        let json = read_query_builder(bytes)?;
        let query = crate::dsl::parse_query_names_dropped(&json, &FieldTypes::Mapping(&self.context)).map_err(|e| Box::new(e) as BoxErr)?;
        Ok(Some((json, query)))
    }

    /// PercolatorMatchedSlotSubFetchPhase.process for one hit: the slots
    /// of the documents its query matches and, for each, its named
    /// queries that matched (none: the hit holds no stored query or
    /// matches no document)
    fn fetch_fields(&self, seg: &core_codec_lucene::reader::SegmentHandle, doc: i32, single: bool) -> Result<Vec<DocumentField>, BoxErr> {
        let stored = self.stored_of(seg)?;
        let Some((json, query)) = self.stored_query(&stored, doc as usize)? else { return Ok(Vec::new()) };
        let matched = self.documents.matches(&self.documents.filtered(query))?;
        if matched.is_empty() {
            return Ok(Vec::new());
        }
        let field = if single { SLOT_FIELD_PREFIX.to_string() } else { format!("{SLOT_FIELD_PREFIX}_{}", self.name) };
        let slots: Vec<i64> = matched
            .iter()
            .map(|&(d, _)| match &self.documents.root_docs {
                // Arrays.binarySearch of a root document
                Some(roots) => roots.binary_search(&d).map(|i| i as i64).unwrap_or_else(|i| -(i as i64) - 1),
                None => d as i64,
            })
            .collect();
        let mut out = vec![DocumentField { name: field.clone(), values: slots.iter().map(|&s| Fetched::Long(s)).collect(), ignored: Vec::new() }];
        for (i, &(d, _)) in matched.iter().enumerate() {
            let names = self.named_matches(&json, d)?;
            if names.is_empty() {
                continue;
            }
            out.push(DocumentField {
                name: format!("{field}_{}_matched_queries", slots[i]),
                values: names.into_iter().map(Fetched::Str).collect(),
                ignored: Vec::new(),
            });
        }
        Ok(out)
    }

    /// NamedMatches.findNamedMatches(weight.matches(doc)): the names of
    /// the query's named queries the document matches, breadth first
    fn named_matches(&self, json: &Value, doc: i32) -> Result<Vec<String>, BoxErr> {
        let Some(tree) = self.matches_of(json, doc)? else { return Ok(Vec::new()) };
        let mut names = Vec::new();
        let mut queue = std::collections::VecDeque::from([tree]);
        while let Some(m) = queue.pop_front() {
            match m {
                Matches::Named(name, inner) => {
                    names.push(name);
                    queue.push_back(*inner);
                }
                Matches::Sub(subs) => queue.extend(subs),
                Matches::Terms | Matches::NoTerms => {}
            }
        }
        Ok(names)
    }

    /// Weight.matches of a query (as JSON) for a document of the
    /// percolated index: None when it does not match the document
    fn matches_of(&self, q: &Value, doc: i32) -> Result<Option<Matches>, BoxErr> {
        let Some((name, body)) = q.as_object().and_then(|o| o.iter().next()) else { return Ok(None) };
        let built = crate::dsl::parse_query_names_dropped(q, &FieldTypes::Mapping(&self.context)).map_err(|e| Box::new(e) as BoxErr)?;
        if !self.documents.matches(&self.documents.filtered(built))?.iter().any(|&(d, _)| d == doc) {
            return Ok(None);
        }
        let clauses = |keys: &[&str]| -> Vec<&Value> {
            keys.iter()
                .filter_map(|k| body.get(*k))
                .flat_map(|v| match v {
                    Value::Array(items) => items.iter().collect::<Vec<_>>(),
                    one => vec![one],
                })
                .collect()
        };
        let inner = match name.as_str() {
            // BooleanQuery's clauses as BoolQueryBuilder adds them (must,
            // must_not, should, filter): those that match (a prohibited one
            // has none)
            "bool" | "dis_max" => {
                let subs = match name.as_str() {
                    "bool" => clauses(&["must", "should", "filter"]),
                    _ => clauses(&["queries"]),
                };
                let mut found = Vec::new();
                for s in subs {
                    if let Some(m) = self.matches_of(s, doc)? {
                        found.push(m);
                    }
                }
                from_sub_matches(found)
            }
            "constant_score" => match clauses(&["filter"]).first() {
                Some(f) => self.matches_of(f, doc)?.unwrap_or(Matches::NoTerms),
                None => Matches::NoTerms,
            },
            "boosting" | "function_score" => {
                let key = if name == "boosting" { "positive" } else { "query" };
                match clauses(&[key]).first() {
                    Some(f) => self.matches_of(f, doc)?.unwrap_or(Matches::NoTerms),
                    None => Matches::NoTerms,
                }
            }
            // ConstantScoreWeight's default: a match without terms
            "match_all" | "range" | "exists" => Matches::NoTerms,
            _ => match leaf_field(body).map(|f| FieldTypes::Mapping(&self.context).kind(f)) {
                Some(FieldKind::Number(_) | FieldKind::Date(..) | FieldKind::Ip) => Matches::NoTerms,
                _ => Matches::Terms,
            },
        };
        Ok(Some(match query_name(body) {
            Some(n) => Matches::Named(n.to_string(), Box::new(inner)),
            None => inner,
        }))
    }
}

/// A query's `_name` as toXContent writes it: in its body, or in the
/// object of the field a field-keyed query (match, range, wildcard, ...)
/// is written under
fn query_name(body: &Value) -> Option<&str> {
    if let Some(n) = body.get("_name").and_then(Value::as_str) {
        return Some(n);
    }
    let obj = body.as_object()?;
    match obj.len() {
        1 => obj.values().next()?.get("_name").and_then(Value::as_str),
        _ => None,
    }
}

/// The field a leaf query's body is keyed by
fn leaf_field(body: &Value) -> Option<&str> {
    body.as_object()?.keys().map(String::as_str).find(|k| !matches!(*k, "boost" | "_name"))
}

/// A Matches tree as far as findNamedMatches reads it
enum Matches {
    /// NamedMatches over the query's own
    Named(String, Box<Matches>),
    /// MatchesUtils.fromSubMatches of two or more
    Sub(Vec<Matches>),
    Terms,
    /// MatchesUtils.MATCH_WITH_NO_TERMS
    NoTerms,
}

/// MatchesUtils.fromSubMatches (of a non-empty list)
fn from_sub_matches(subs: Vec<Matches>) -> Matches {
    let with_terms = subs.iter().filter(|m| !matches!(m, Matches::NoTerms)).count();
    match with_terms {
        0 => Matches::NoTerms,
        1 => subs.into_iter().find(|m| !matches!(m, Matches::NoTerms)).expect("one"),
        _ => Matches::Sub(subs),
    }
}

/// readQueryBuilder: the binary doc value's count and length, the
/// transport version, then the named writeable (a version this node
/// cannot read is refused: the fallback re-parses the source)
fn read_query_builder(bytes: &[u8]) -> Result<Value, BoxErr> {
    let mut input = StreamIn::new(bytes);
    let corrupt = |e: es_codec::stream::StreamError| -> BoxErr { format!("a stored percolator query that does not read: {}", e.0).into() };
    let _count = input.read_vint().map_err(corrupt)?;
    let _length = input.read_vint().map_err(corrupt)?;
    let version = input.read_vint().map_err(corrupt)?;
    if version != TRANSPORT_VERSION {
        return Err(Box::new(EsException::not_supported(format!(
            "reading a percolator query stored with the transport version [{version}] is not supported yet"
        ))));
    }
    match query_wire::Builder::read(&mut input) {
        Ok(b) => Ok(b.to_json()),
        Err(query_wire::ReadError::Stream(e)) => Err(corrupt(e)),
        Err(query_wire::ReadError::Unsupported(name)) => {
            Err(Box::new(EsException::not_supported(format!("reading a percolator query holding a [{name}] query is not supported yet"))))
        }
    }
}

impl ReaderRewrite for PercolateQuery {
    /// createWeight's scorer over each segment: a candidate matches when
    /// its query matches a percolated document, scoring its top score
    ///
    /// Rewritten here into every live document (DocScores) under the
    /// weight's function (PercolateWeight), which keeps the matches with
    /// their scores, ignores the boost and explains as the weight does.
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        // the candidate query's matches (createWeight's approximation)
        let max_doc: i32 = reader.leaves.iter().map(|l| l.seg.max_doc).sum();
        let mut candidates: Vec<i32> = core_codec_lucene::search::search(reader, &self.candidate.query, max_doc.max(1) as usize)?
            .into_iter()
            .map(|h| h.doc)
            .collect();
        candidates.sort_unstable();
        let mut every = std::collections::BTreeMap::new();
        let mut matched = HashMap::new();
        for leaf in &reader.leaves {
            let stored = self.stored_of(&leaf.seg)?;
            let mut docs = Vec::new();
            let mut hits = HashMap::new();
            let base = leaf.doc_base;
            let from = candidates.partition_point(|&d| d < base);
            let to = candidates.partition_point(|&d| d < base + leaf.seg.max_doc);
            for doc in 0..leaf.seg.max_doc {
                if leaf.live.as_ref().is_none_or(|l| l[doc as usize]) {
                    docs.push((doc, 0.0));
                }
            }
            for &global in &candidates[from..to] {
                let doc = global - base;
                let Some((_, query)) = self.stored_query(&stored, doc as usize)? else { continue };
                if let Some(score) = self.documents.top_score(&self.documents.filtered(query.clone()))? {
                    hits.insert(doc, (score, query));
                }
            }
            every.insert(leaf.seg.seg_name.clone(), docs);
            matched.insert(leaf.seg.seg_name.clone(), hits);
        }
        let weight = PercolateWeight {
            matched,
            documents: self.documents.clone(),
            context: self.context.clone(),
            text: self.text(),
        };
        Ok(Query::FunctionScore {
            query: Box::new(Query::DocScores(Arc::new(every))),
            function: ScoreFunctionRef(Arc::new(weight)),
        })
    }

    fn query_string(&self, _field: &str) -> Option<String> {
        Some(self.text())
    }

    /// PercolateQuery.equals: identity
    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<PercolateQuery>().is_some_and(|o| std::ptr::eq(o, self))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// PercolateQuery's weight over a reader: each segment's matching
/// candidates with their scores and stored queries.
struct PercolateWeight {
    matched: HashMap<String, HashMap<i32, (f32, Query)>>,
    documents: Arc<PercolatorDocuments>,
    context: Arc<FieldMap>,
    /// PercolateQuery.toString
    text: String,
}

impl fmt::Debug for PercolateWeight {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PercolateWeight")
    }
}

impl PercolateWeight {
    fn hit(&self, seg: &core_codec_lucene::reader::SegmentHandle, doc: i32) -> Option<&(f32, Query)> {
        self.matched.get(&seg.seg_name).and_then(|m| m.get(&doc))
    }
}

impl ScoreFunction for PercolateWeight {
    fn queries(&self) -> Vec<Query> {
        Vec::new()
    }

    fn with_queries(&self, _queries: Vec<Query>) -> ScoreFunctionRef {
        ScoreFunctionRef(Arc::new(PercolateWeight {
            matched: self.matched.clone(),
            documents: self.documents.clone(),
            context: self.context.clone(),
            text: self.text.clone(),
        }))
    }

    /// createWeight ignores the boost
    fn keeps_boost(&self) -> bool {
        true
    }

    /// a leaf: the candidates are its own
    fn weights_wrapped(&self) -> bool {
        false
    }

    fn score_leaf(
        &self,
        seg: &mut core_codec_lucene::reader::SegmentHandle,
        matches: std::collections::BTreeMap<i32, f32>,
        _query_docs: Vec<Vec<i32>>,
        _boost: f32,
    ) -> Result<std::collections::BTreeMap<i32, f32>, BoxErr> {
        Ok(matches.into_keys().filter_map(|d| self.hit(seg, d).map(|h| (d, h.0))).collect())
    }

    /// Weight.explain: a matching candidate scores its top score, detailed
    /// by its query's explanation of the first percolated document
    fn explain_doc(
        &self,
        seg: &mut core_codec_lucene::reader::SegmentHandle,
        doc: i32,
        _inner: Explanation,
        _query_docs: Vec<Vec<i32>>,
        _query_texts: Vec<String>,
        _boost: f32,
    ) -> Result<Explanation, BoxErr> {
        Ok(match self.hit(seg, doc) {
            Some((score, query)) => {
                Explanation::float(*score, NAME_EXPLAINED, vec![self.documents.explain_first(query, &self.context)?])
            }
            None => Explanation::no_match(NAME_EXPLAINED, vec![]),
        })
    }

    /// PercolateQuery.toString
    fn query_string(&self, _inner: &str) -> String {
        self.text.clone()
    }

    fn equals(&self, other: &dyn ScoreFunction) -> bool {
        other.as_any().downcast_ref::<PercolateWeight>().is_some_and(|o| std::ptr::eq(o, self))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// The description of PercolateQuery's weight explanations
const NAME_EXPLAINED: &str = "PercolateQuery";

/// Whether a rewritten query is a percolate query's
pub(crate) fn is_percolate_weight(function: &ScoreFunctionRef) -> bool {
    function.0.as_any().is::<PercolateWeight>()
}

// ---------------------------------------------------------------------------
// PercolatorMatchedSlotSubFetchPhase

/// The percolate queries of a query, as locatePercolatorQuery finds them
/// (under bool, dis_max, constant_score, boost and function_score)
pub(crate) fn locate(q: &Query) -> Vec<Arc<dyn ReaderRewrite>> {
    let mut out = Vec::new();
    locate_in(q, &mut out);
    out
}

fn locate_in(q: &Query, out: &mut Vec<Arc<dyn ReaderRewrite>>) {
    match q {
        Query::Custom(CustomQuery(c)) if c.as_any().is::<PercolateQuery>() => out.push(c.clone()),
        Query::Bool { must, should, must_not, filter, .. } => {
            for c in must.iter().chain(should).chain(must_not).chain(filter) {
                locate_in(c, out);
            }
        }
        Query::DisMax { disjuncts, .. } => disjuncts.iter().for_each(|c| locate_in(c, out)),
        Query::ConstantScore(inner) | Query::Boost { query: inner, .. } | Query::FunctionScore { query: inner, .. } => {
            locate_in(inner, out)
        }
        _ => {}
    }
}

/// What is not ported of a percolate query's search: its profile, whose
/// children are the candidate query's clauses as BooleanWeight and
/// CoveringQuery weigh them (CoveringQuery's in the hash order of a
/// Multiset, which BytesRef hashes seeded per JVM make differ from node
/// to node), counted as their two-phase scorers advance
pub(crate) fn refuse_profile(q: &Query) -> Result<(), EsException> {
    match locate(q).is_empty() {
        true => Ok(()),
        false => Err(EsException::not_supported(format!("profiling a [{NAME}] query is not supported yet"))),
    }
}

/// The slot fields of a hit for the percolate queries of its search
pub(crate) fn hit_fields(
    queries: &[Arc<dyn ReaderRewrite>],
    seg: &core_codec_lucene::reader::SegmentHandle,
    doc: i32,
) -> Result<Vec<DocumentField>, EsException> {
    let mut out = Vec::new();
    for q in queries {
        let pq = q.as_any().downcast_ref::<PercolateQuery>().expect("located");
        let fields = pq.fetch_fields(seg, doc, queries.len() == 1).map_err(|e| {
            crate::search::runtime_failure(e.as_ref(), &Query::MatchAll).unwrap_or_else(|| EsException::internal(e.to_string()))
        })?;
        out.extend(fields);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// PercolatorHighlightSubFetchPhase

/// The highlight fields of a hit for the percolate queries of its search:
/// for each query whose slot field the hit holds, each matched slot's
/// document highlighted under the hit's stored query, read from the
/// percolated index with the slot as its doc id (as Elasticsearch reads
/// it, nested documents among them or not), named by the field, the slot
/// (several documents) and the query's name (several percolate queries)
pub(crate) fn highlight_fields(
    queries: &[Arc<dyn ReaderRewrite>],
    seg: &core_codec_lucene::reader::SegmentHandle,
    doc: i32,
    slot_fields: &[DocumentField],
    plan: &crate::highlight::HighlightPlan,
) -> Result<Vec<(String, Vec<String>)>, EsException> {
    let failure = |e: BoxErr| crate::search::runtime_failure(e.as_ref(), &Query::MatchAll).unwrap_or_else(|| EsException::internal(e.to_string()));
    let single = queries.len() == 1;
    let mut out = Vec::new();
    for q in queries {
        let pq = q.as_any().downcast_ref::<PercolateQuery>().expect("located");
        let stored = pq.stored_of(seg).map_err(failure)?;
        let Some((_, query)) = pq.stored_query(&stored, doc as usize).map_err(failure)? else { continue };
        let field_name = if single { SLOT_FIELD_PREFIX.to_string() } else { format!("{SLOT_FIELD_PREFIX}_{}", pq.name) };
        // a hit that matched none of this query's documents
        let Some(field) = slot_fields.iter().find(|f| f.name == field_name) else { continue };
        let query = crate::highlight::HighlightQuery::Query(query);
        let many = pq.documents.sources.len() > 1;
        let nested_paths: Vec<String> = pq.context.nested.keys().cloned().collect();
        let mut index = pq.documents.index.lock().unwrap_or_else(|e| e.into_inner());
        let reader: &mut IndexReader = index.reader_mut();
        let stored_docs = match plan.reads_stored() {
            true => Some(reader.leaves[0].seg.stored_documents().map_err(failure)?),
            false => None,
        };
        for value in &field.values {
            let Fetched::Long(slot) = value else { continue };
            let slot = *slot as usize;
            let Some(source) = pq.documents.sources.get(slot) else { continue };
            let root = es_data::json::parse(source).map_err(|e| EsException::internal(e.message))?;
            let map = crate::update::from_node(&root, false);
            let runtime = crate::search::runtime_values(plan.runtime(), &reader.leaves[0].seg, slot as i32, &map)?;
            // SearchHit.unpooled(slot, "unknown")
            let hit = crate::fetch_fields::HitData {
                id: "unknown",
                ignored: &[],
                version: None,
                tsid: None,
                routing_hash: None,
                runtime: &runtime,
                doc_values: &[],
            };
            let stored_values: Vec<(String, core_codec_lucene::stored_fields::StoredValue)> = match &stored_docs {
                Some(docs) => docs
                    .get(slot)
                    .map(|d| {
                        d.iter()
                            .filter_map(|sf| {
                                reader.leaves[0].seg.fields.iter().find(|f| f.number == sf.field_number).map(|f| (f.name.clone(), sf.value.clone()))
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                None => Vec::new(),
            };
            let mut cache = core_codec_lucene::matches::SegmentDocsCache::default();
            // the slot as a doc id: a nested document where some precede it
            let other_doc =
                pq.documents.root_docs.as_ref().is_some_and(|roots| roots.get(slot) != Some(&(slot as i32))).then_some(nested_paths.as_slice());
            let mut input =
                crate::highlight::HitInput { reader, leaf: 0, doc: slot as i32, source: &map, hit: &hit, stored: &stored_values, other_doc };
            for (key, fragments) in plan.fields_of(&mut input, &query, &mut cache)? {
                let name = match (single, many) {
                    (true, false) => key,
                    (false, false) => format!("{}_{key}", pq.name),
                    (true, true) => format!("{slot}_{key}"),
                    (false, true) => format!("{}_{slot}_{key}", pq.name),
                };
                out.retain(|(k, _): &(String, Vec<String>)| *k != name);
                out.push((name, fragments));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(s: &str) -> JNode {
        es_data::json::parse(s.as_bytes()).unwrap()
    }

    fn query_of(doc: &str) -> JNode {
        match node(doc).val {
            JVal::Obj(mut e) => e.remove(0).1,
            _ => unreachable!(),
        }
    }

    #[test]
    fn refuses_join_and_knn_queries() {
        let (e, at) = parse_query_builder(&query_of(r#"{"q":{"has_child":{"type":"x","query":{"match_all":{}}}}}"#)).unwrap_err();
        assert_eq!((e.error_type.as_str(), e.reason.as_str(), at.as_str()), ("illegal_argument_exception", "the [has_child] query is unsupported inside a percolator query", "1:55"));
        let (e, at) = parse_query_builder(&query_of(r#"{"q":{"bool":{"must":{"has_child":{"type":"x","query":{"match_all":{}}}}}}}"#)).unwrap_err();
        assert_eq!((e.reason.as_str(), at.as_str()), ("[1:71] [bool] failed to parse field [must]", "1:71"));
        assert_eq!(e.caused_by.unwrap().reason, "the [has_child] query is unsupported inside a percolator query");
        let (e, at) = parse_query_builder(&query_of(r#"{"q":{"dis_max":{"queries":[{"has_child":{"type":"x","query":{"match_all":{}}}}]}}}"#)).unwrap_err();
        assert_eq!((e.error_type.as_str(), at.as_str()), ("illegal_argument_exception", "1:78"));
        assert!(parse_query_builder(&query_of(r#"{"q":{"term":{"knn":"x"}}}"#)).is_ok());
    }

    #[test]
    fn malformed_queries() {
        let (e, at) = parse_query_builder(&query_of(r#"{"q":"str"}"#)).unwrap_err();
        assert_eq!((e.error_type.as_str(), e.parse_location, at.as_str()), ("parsing_exception", Some((1, 11)), "1:11"));
        let (e, at) = parse_query_builder(&query_of(r#"{"q":{}}"#)).unwrap_err();
        assert_eq!((e.reason.as_str(), at.as_str()), ("query malformed, empty clause found at [1:7]", "1:7"));
    }

    #[test]
    fn breadth_first_names() {
        let tree = from_sub_matches(vec![
            Matches::Named("x".into(), Box::new(Matches::Named("y".into(), Box::new(Matches::Terms)))),
            Matches::NoTerms,
            Matches::Named("z".into(), Box::new(Matches::NoTerms)),
        ]);
        let mut names = Vec::new();
        let mut queue = std::collections::VecDeque::from([tree]);
        while let Some(m) = queue.pop_front() {
            match m {
                Matches::Named(n, inner) => {
                    names.push(n);
                    queue.push_back(*inner);
                }
                Matches::Sub(s) => queue.extend(s),
                _ => {}
            }
        }
        assert_eq!(names, ["x", "z", "y"]);
        assert!(matches!(from_sub_matches(vec![Matches::NoTerms, Matches::Terms]), Matches::Terms));
    }

    /// percolatorIndexSearcher.explain(query, 0): BM25Similarity, no query
    /// cache, so a filter clause's term weight explains unscored
    #[test]
    fn explains_a_stored_query_on_the_first_document() {
        let mapping = Arc::new(
            Mapping::parse(&serde_json::json!({"properties": {"t": {"type": "text"}, "f": {"type": "keyword"}}})).unwrap(),
        );
        let sources = vec![br#"{"t":"quick fox","f":"a"}"#.to_vec()];
        let index = es_index::sample_index::percolate_index(&mapping, &sources).unwrap();
        let documents = PercolatorDocuments::new(index, sources).unwrap();
        let term = |field: &str, text: &str| Query::Term { field: field.into(), term: text.as_bytes().to_vec() };
        let q = Query::Bool {
            must: vec![term("t", "fox")],
            should: vec![],
            must_not: vec![],
            filter: vec![term("f", "a")],
            minimum_should_match: 0,
        };
        let e = documents.explain_first(&q, &FieldMap::default()).unwrap();
        assert!(e.matched);
        assert_eq!(e.description, "sum of:");
        assert_eq!(e.details[0].description, "weight(t:fox in 0) [BM25Similarity], result of:");
        let filter = &e.details[1];
        assert_eq!(filter.description, "match on required clause, product of:");
        let unscored = &filter.details[1];
        assert_eq!(unscored.description, "weight(f:a in 0) [BM25Similarity], result of:");
        assert_eq!(unscored.value.float_value(), 0.0);
        assert_eq!(unscored.details[0].description, "score(freq=1.0), with freq of:");
        assert_eq!(unscored.details[0].details[0].description, "freq, occurrences of term within document");
    }

    /// index.percolator.map_unmapped_fields_as_text: an unmapped name reads
    /// as a text field, a mapped, metadata or _id name as its own type
    #[test]
    fn unmapped_fields_as_text() {
        let mut mapping =
            Mapping::parse(&serde_json::json!({"properties": {"q": {"type": "percolator"}, "k": {"type": "keyword"}}})).unwrap();
        let refused = percolate_context(&mapping);
        assert_eq!(FieldTypes::Mapping(&refused).kind("x"), FieldKind::Unmapped);
        assert!(FieldTypes::Mapping(&refused).require_mapped("x").is_err());
        mapping.param_defaults.map_unmapped_fields_as_text = true;
        let context = percolate_context(&mapping);
        let types = FieldTypes::Mapping(&context);
        let text = unmapped_text(&mapping).unwrap();
        assert_eq!(text.type_name, "text");
        assert_eq!(types.kind("x"), text.kind);
        assert_eq!(types.mapped("x.y").map(|f| f.type_name), Some("text"));
        assert!(types.require_mapped("x").is_ok());
        assert_eq!(types.mapped("k").map(|f| f.type_name), Some("keyword"));
        assert_eq!(types.kind("_id"), FieldKind::Id);
        assert!(types.mapped("_seq_no").is_none_or(|f| f.type_name != "text"));
    }

    /// createCandidateQuery over the percolated document's terms and
    /// one-dimension points, its toString as Elasticsearch prints it
    #[test]
    fn candidate_query_of_terms_and_points() {
        let mapping = Arc::new(
            Mapping::parse(&serde_json::json!({"properties": {
                "q": {"type": "percolator"}, "t": {"type": "text"}, "n": {"type": "long"}
            }}))
            .unwrap(),
        );
        let Some(es_data::mapping::LeafKind::Percolator(p)) = mapping.lookup("q").map(|f| &f.kind) else { panic!() };
        let sources = vec![br#"{"t":"b a","n":5}"#.to_vec()];
        let index = es_index::sample_index::percolate_index(&mapping, &sources).unwrap();
        let documents = PercolatorDocuments::new(index, sources).unwrap();
        let candidate = documents.candidate_query(p).unwrap();
        let Query::Bool { should, .. } = &candidate.query else { panic!("{:?}", candidate.query) };
        assert!(matches!(&should[0], Query::Covering { .. }));
        assert_eq!(should[1], Query::Term { field: "q.extraction_result".into(), term: b"failed".to_vec() });
        let text = &candidate.text;
        assert!(text.starts_with("CoveringQuery(queries=["), "{text}");
        assert!(text.ends_with("], minimumNumberMatch=long(q.minimum_should_match_field)) q.extraction_result:failed"), "{text}");
        // the terms sorted, as strings
        let a = text.find("q.extracted_terms:t\u{0}a").unwrap();
        let b = text.find("q.extracted_terms:t\u{0}b").unwrap();
        assert!(a < b);
        // the long's points and _seq_no's, each a range of its field
        assert_eq!(text.matches("q.range_field:<ranges:[").count(), 2, "{text}");
    }
}
