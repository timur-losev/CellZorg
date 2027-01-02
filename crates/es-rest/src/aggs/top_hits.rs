// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/:
//   aggregations/metrics/TopHitsAggregationBuilder.java (parse, the
//     setters' checks, doBuild's result window check)
//   aggregations/metrics/TopHitsAggregatorFactory.java (the sub-search's
//     options), aggregations/metrics/TopHitsAggregator.java (each bucket's
//     top docs, the max score, the fetched hits)
//   aggregations/metrics/InternalTopHits.java (reduce, getProperty, the
//     rendering), internal/SubSearchContext.java, SearchService.java (what
//     the aggregation's sub-search inherits from the request)
//   aggregations/bucket/nested/{NestedAggregationBuilder,ReverseNestedAggregationBuilder}.java
//     (doBuild: the nested scope a sort below them is built in)

//! The `top_hits` aggregation. Each bucket's documents are collected
//! with the query's scores (aggs.rs); once the shard's aggregations are
//! collected, search.rs picks each bucket's top documents and fetches
//! them (`select` and `ShardTopHits::fetched`), as TopHitsAggregator's
//! buildAggregation runs the fetch phase on the shard. The coordinating
//! node merges the shards' hits (`reduce`).

use std::sync::Arc;

use core_codec_lucene::reader::IndexReader;
use es_data::json::Node as JNode;
use es_index::errors::EsException;
use serde_json::{Map, Value};

use super::reduced::{PathError, Prop, Property, Reduced};
use super::{token_name, x_content_int, AggKind, AggSpec, IntFailure, Resolved, ShardAgg};
use crate::dsl::DslError;
use crate::fetch_doc_fields::StoredFieldsContext;
use crate::fetch_fields::FieldAndFormat;
use crate::highlight::HighlightRequest;
use crate::search::ScriptFieldSpec;
use crate::sort::{ShardSort, SortSpec, SortValue, SortedHit};
use crate::source_filter::FetchSourceContext;

pub(super) const NAME: &str = "top_hits";

/// TopHitsAggregationBuilder: what the aggregation's sub-search fetches
/// and how it orders a bucket's documents.
#[derive(Clone, Debug)]
pub struct TopHitsSpec {
    pub(crate) from: i32,
    pub(crate) size: i32,
    pub(crate) version: bool,
    pub(crate) seq_no_primary_term: bool,
    pub(crate) explain: bool,
    pub(crate) track_scores: bool,
    pub(crate) source: Option<FetchSourceContext>,
    pub(crate) stored_fields: Option<StoredFieldsContext>,
    pub(crate) docvalue_fields: Option<Vec<FieldAndFormat>>,
    /// its own `fields`, which replace the request's
    pub(crate) fields: Option<Vec<FieldAndFormat>>,
    pub(crate) script_fields: Option<Vec<ScriptFieldSpec>>,
    pub(crate) sort: Option<Vec<SortSpec>>,
    pub(crate) highlight: Option<HighlightRequest>,
}

fn parsing(reason: String) -> DslError {
    super::parsing(reason)
}

fn iae(reason: String) -> DslError {
    DslError { kind: "illegal_argument_exception", ..super::parsing(reason) }
}

/// A failure of a parser this one hands a section to, without the
/// position it reports in the section as re-read here (DIVERGENCES
/// D-0001: no line and col).
fn whole(mut e: EsException) -> DslError {
    let mut cause = Some(&mut e);
    while let Some(c) = cause {
        c.parse_location = None;
        // an XContentParseException's "[line:col] " prefix
        if let Some(rest) = strip_location(&c.reason) {
            c.reason = rest.to_string();
        }
        cause = c.caused_by.as_deref_mut();
    }
    DslError { exception: Some(Box::new(e)), ..super::parsing(String::new()) }
}

/// A reason without its leading "[line:col] ".
fn strip_location(reason: &str) -> Option<&str> {
    let inner = reason.strip_prefix('[')?;
    let (pos, rest) = inner.split_once("] ")?;
    let (line, col) = pos.split_once(':')?;
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    (digits(line) && digits(col)).then_some(rest)
}

/// The section as the content parser reads it.
fn node(v: &Value) -> Result<JNode, DslError> {
    let bytes = serde_json::to_vec(v).map_err(|e| super::internal(e.into()))?;
    es_data::json::parse(&bytes).map_err(|e| DslError { kind: "x_content_parse_exception", ..super::parsing(e.message) })
}

fn unknown(key: &str, v: &Value) -> DslError {
    parsing(format!("Unknown key for a {} in [{key}].", token_name(v)))
}

/// XContentParser.intValue (with coercion)
fn int(key: &str, v: &Value) -> Result<i32, DslError> {
    x_content_int(v).map_err(|e| match e {
        IntFailure::Chain(chain) => {
            let (kind, reason) = chain.into_iter().next().expect("a failure");
            DslError { kind, ..super::parsing(reason) }
        }
        IntFailure::Unserved(m) => super::unsupported(m),
        IntFailure::Token(t) => super::unsupported(format!("[{NAME}] [{key}] given as a {t} is not supported yet")),
    })
}

/// XContentParser.booleanValue: a boolean, or the strings true and false
fn boolean(key: &str, v: &Value) -> Result<bool, DslError> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::String(s) if s == "true" => Ok(true),
        Value::String(s) if s == "false" => Ok(false),
        Value::String(s) => Err(iae(format!("Failed to parse value [{s}] as only [true] or [false] are allowed."))),
        other => Err(super::unsupported(format!("[{NAME}] [{key}] given as a {} is not supported yet", token_name(other)))),
    }
}

/// TopHitsAggregationBuilder.parse: each option by its token.
pub(super) fn parse(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let mut spec = TopHitsSpec {
        from: 0,
        size: 3,
        version: false,
        seq_no_primary_term: false,
        explain: false,
        track_scores: false,
        source: None,
        stored_fields: None,
        docvalue_fields: None,
        fields: None,
        script_fields: None,
        sort: None,
        highlight: None,
    };
    for (k, v) in b {
        match v {
            Value::Object(_) => match k.as_str() {
                "_source" => spec.source = Some(FetchSourceContext::from_xcontent(&node(v)?).map_err(whole)?),
                "script_fields" => {
                    let parsed = crate::search::parse_script_fields(&node(v)?).map_err(whole)?;
                    spec.script_fields.get_or_insert_with(Vec::new).extend(parsed);
                }
                "highlight" => spec.highlight = Some(crate::highlight::parse(&node(v)?).map_err(whole)?),
                "sort" => spec.sort.get_or_insert_with(Vec::new).extend(crate::sort::parse_body(&node(v)?).map_err(whole)?),
                _ => return Err(unknown(k, v)),
            },
            Value::Array(_) => match k.as_str() {
                "stored_fields" => spec.stored_fields = Some(StoredFieldsContext::from_xcontent(&node(v)?).map_err(whole)?),
                "docvalue_fields" => spec
                    .docvalue_fields
                    .get_or_insert_with(Vec::new)
                    .extend(crate::fetch_fields::parse_field_list("docvalue_fields", &node(v)?).map_err(whole)?),
                "fields" => spec
                    .fields
                    .get_or_insert_with(Vec::new)
                    .extend(crate::fetch_fields::parse_field_list("fields", &node(v)?).map_err(whole)?),
                "sort" => spec.sort.get_or_insert_with(Vec::new).extend(crate::sort::parse_body(&node(v)?).map_err(whole)?),
                "_source" => spec.source = Some(FetchSourceContext::from_xcontent(&node(v)?).map_err(whole)?),
                _ => return Err(unknown(k, v)),
            },
            // a value token
            _ => match k.as_str() {
                "from" => {
                    let from = int(k, v)?;
                    if from < 0 {
                        return Err(iae(format!("[from] must be greater than or equal to 0. Found [{from}] in [{name}]")));
                    }
                    spec.from = from;
                }
                "size" => {
                    let size = int(k, v)?;
                    if size < 0 {
                        return Err(iae(format!("[size] must be greater than or equal to 0. Found [{size}] in [{name}]")));
                    }
                    spec.size = size;
                }
                "version" => spec.version = boolean(k, v)?,
                "seq_no_primary_term" => spec.seq_no_primary_term = boolean(k, v)?,
                "explain" => spec.explain = boolean(k, v)?,
                "track_scores" => spec.track_scores = boolean(k, v)?,
                "_source" => spec.source = Some(FetchSourceContext::from_xcontent(&node(v)?).map_err(whole)?),
                "stored_fields" => spec.stored_fields = Some(StoredFieldsContext::from_xcontent(&node(v)?).map_err(whole)?),
                // sort(String): a field sort, or the score's for `_score`
                "sort" if !v.is_null() => {
                    let text = match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    let parsed = crate::sort::parse_body(&node(&Value::String(text))?).map_err(whole)?;
                    spec.sort.get_or_insert_with(Vec::new).extend(parsed);
                }
                _ => return Err(unknown(k, v)),
            },
        }
    }
    Ok((AggKind::TopHits(Box::new(spec)), String::new()))
}

impl TopHitsSpec {
    /// doBuild: from + size within index.max_inner_result_window.
    pub(crate) fn check_window(&self, name: &str, max: i64) -> Result<(), EsException> {
        let window = self.from as i64 + self.size as i64;
        if window > max {
            return Err(EsException::illegal_argument(format!(
                "Top hits result window is too large, the top hits aggregator [{name}]'s from + size must be less than or equal \
                 to: [{max}] but was [{window}]. This limit can be set by changing the [index.max_inner_result_window] index \
                 level setting."
            )));
        }
        Ok(())
    }
}

/// A nested or reverse_nested aggregation above a top_hits: its path
/// (none: a reverse_nested one to the root).
#[derive(Clone, Copy, Debug)]
pub enum ScopeStep<'a> {
    Nested(&'a str),
    Reverse(Option<&'a str>),
}

/// Each top_hits aggregation of the tree, depth first in request order
/// (the order search.rs plans them in and `for_each` numbers them), with
/// the nested and reverse_nested aggregations above it, outermost first.
pub fn specs(specs: &[AggSpec]) -> Vec<(&str, &TopHitsSpec, Vec<ScopeStep<'_>>)> {
    let mut out = Vec::new();
    fn walk<'a>(specs: &'a [AggSpec], steps: &mut Vec<ScopeStep<'a>>, out: &mut Vec<(&'a str, &'a TopHitsSpec, Vec<ScopeStep<'a>>)>) {
        for s in specs {
            if let AggKind::TopHits(t) = &s.kind {
                out.push((&s.name, t, steps.clone()));
            }
            let step = match &s.kind {
                AggKind::Nested(path) => Some(ScopeStep::Nested(path)),
                AggKind::ReverseNested(path) => Some(ScopeStep::Reverse(path.as_deref())),
                _ => None,
            };
            steps.extend(step);
            walk(&s.subs, steps, out);
            if step.is_some() {
                steps.pop();
            }
        }
    }
    walk(specs, &mut Vec::new(), &mut out);
    out
}

/// The nested scope (NestedScope.getObjectMapper) those aggregations
/// leave: a nested aggregation's object, a reverse_nested one's (the root
/// without a path); one whose path is no nested object leaves the scope
/// as it was (its factory is built without nextLevel).
pub fn nested_scope(steps: &[ScopeStep], nested: &std::collections::BTreeMap<String, crate::dsl::NestedInfo>) -> Option<String> {
    let mut scope: Option<String> = None;
    for step in steps {
        match step {
            ScopeStep::Nested(path) | ScopeStep::Reverse(Some(path)) if nested.contains_key(*path) => scope = Some(path.to_string()),
            ScopeStep::Reverse(None) => scope = None,
            _ => {}
        }
    }
    scope
}

/// A hit of a shard's top_hits: the fetched hit rendered without its
/// sort values (`head` and `tail` around where they go), its doc, score
/// and raw sort values, those as the shard formatted them.
#[derive(Clone, Debug)]
pub struct TopHit {
    pub doc: i32,
    /// NaN when the docs were sorted without track_scores
    pub score: f32,
    pub values: Vec<SortValue>,
    pub formatted: Vec<String>,
    pub head: String,
    pub tail: String,
}

/// One bucket's InternalTopHits on a shard: the docs collected, then
/// (search.rs) the top ones fetched.
#[derive(Clone, Debug, Default)]
pub struct ShardTopHits {
    /// each collected doc (shard-global) with the query's score
    pub collected: Vec<(i32, f32)>,
    pub total: u64,
    pub max_score: f32,
    /// a sorted bucket's TopFieldDocs: the shard's sort
    pub sort: Option<ShardSort>,
    /// a sorted bucket's TopFieldDocs as another node sent them: their
    /// merged sort fields
    pub wire_sort: Option<Vec<es_transport::search_phases::MergeSortField>>,
    pub hits: Vec<TopHit>,
    /// rest_total_hits_as_int (SearchHits renders the total as a number)
    pub total_as_int: bool,
}

/// TopHitsAggregator's collector of one bucket: the bucket's docs with
/// their scores.
pub(super) fn collect(reader: &IndexReader, matching: &[Vec<i32>], spec: &AggSpec, r: &Resolved) -> Result<ShardAgg, DslError> {
    let scores = r.scores.as_ref().expect("the request's scores");
    let mut collected = Vec::new();
    for (i, (leaf, docs)) in reader.leaves.iter().zip(matching).enumerate() {
        let leaf_scores = &scores[i];
        for &doc in docs {
            let at = leaf_scores
                .binary_search_by_key(&doc, |&(d, _)| d)
                .map_err(|_| super::internal(format!("doc [{doc}] of [{}] has no score", spec.name).into()))?;
            collected.push((leaf.doc_base + doc, leaf_scores[at].1));
        }
    }
    let total = collected.len() as u64;
    Ok(ShardAgg::TopHits(Box::new(ShardTopHits { collected, total, max_score: f32::NAN, ..Default::default() })))
}

/// The marker search.rs renders in place of a hit's sort values, where
/// the reduce puts them (a control character a JSON text never holds
/// unescaped).
pub const SORT_MARK: &str = "\u{1}";

/// TopHitsAggregator.buildAggregation's top docs of a bucket: by score
/// (then doc) without a sort, through the sort's comparators with one;
/// `top_n` the collectors' size (from + size, or a rescore window, within
/// maxDoc). Returns each doc with its score (NaN when sorted without
/// track_scores) and sort values, and the max score.
pub fn select(
    collected: &[(i32, f32)],
    top_n: usize,
    sorted: Option<Vec<SortedHit>>,
    track_scores: bool,
) -> Result<(Vec<(i32, f32, Vec<SortValue>)>, f32), EsException> {
    if !collected.is_empty() && top_n == 0 {
        // TopScoreDocCollectorManager and TopFieldCollectorManager, made
        // for the bucket's first doc
        return Err(EsException::illegal_argument(
            "numHits must be > 0; please use TotalHitCountCollectorManager if you just need the total hit count",
        ));
    }
    match sorted {
        None => {
            let mut docs: Vec<(i32, f32)> = collected.to_vec();
            docs.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            docs.truncate(top_n);
            let max = docs.first().map_or(f32::NAN, |d| d.1);
            Ok((docs.into_iter().map(|(d, s)| (d, s, Vec::new())).collect(), max))
        }
        Some(hits) => {
            // FieldDoc scores stay NaN unless TopFieldCollector.populateScores
            // runs (track_scores), whose max is MaxScoreCollector's
            let max = if track_scores { collected.iter().map(|d| d.1).fold(f32::NAN, f32::max) } else { f32::NAN };
            let out = hits.into_iter().map(|h| (h.doc, if track_scores { h.score } else { f32::NAN }, h.values)).collect();
            Ok((out, max))
        }
    }
}

/// InternalTopHits' reducer: the shards' hits merged (TopDocs.merge by
/// score, shard and doc, or through the sort; the shard is the result's
/// position in the reduce), `from` skipped, `size` kept; each sorted hit's
/// values re-rendered RAW, a BytesRef keeping the shard's formatting.
pub(super) fn reduce(spec: &AggSpec, th: &TopHitsSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let shards: Vec<&ShardTopHits> = aggs
        .iter()
        .map(|a| match a {
            ShardAgg::TopHits(t) => t.as_ref(),
            _ => unreachable!("a top_hits result"),
        })
        .collect();
    let (from, size) = (th.from as usize, th.size as usize);
    let total: u64 = shards.iter().map(|s| s.total).sum();
    let max_score = shards.iter().map(|s| s.max_score).filter(|m| !m.is_nan()).fold(f32::NAN, f32::max);
    // (shard, position) of each merged hit
    let wire = shards.iter().any(|s| s.wire_sort.is_some());
    let picked: Vec<(usize, usize)> = match shards.first().and_then(|s| s.sort.as_ref()) {
        // results read from the wire: merged by their merged sort fields
        _ if wire => {
            let fields: Vec<_> = shards.iter().map(|s| s.wire_sort.clone().unwrap_or_default()).collect();
            let lists: Vec<Vec<SortedHit>> = shards
                .iter()
                .map(|s| s.hits.iter().map(|h| SortedHit { doc: h.doc, score: h.score, values: h.values.clone() }).collect())
                .collect();
            let (_, merged) = crate::sort::merge_wire(&fields, lists, from, size).map_err(whole)?;
            merged
                .into_iter()
                .map(|(s, h)| (s, shards[s].hits.iter().position(|x| x.doc == h.doc).expect("a shard hit")))
                .collect()
        }
        Some(leader) => {
            let sorts: Vec<&ShardSort> = shards.iter().map(|s| s.sort.as_ref().unwrap_or(leader)).collect();
            let lists: Vec<Vec<SortedHit>> = shards
                .iter()
                .map(|s| s.hits.iter().map(|h| SortedHit { doc: h.doc, score: h.score, values: h.values.clone() }).collect())
                .collect();
            let merged = crate::sort::merge(&sorts, lists, from, size).map_err(whole)?;
            merged
                .into_iter()
                .map(|(s, h)| (s, shards[s].hits.iter().position(|x| x.doc == h.doc).expect("a shard hit")))
                .collect()
        }
        None => {
            let mut all: Vec<(f32, usize, i32, usize)> = Vec::new();
            for (s, shard) in shards.iter().enumerate() {
                all.extend(shard.hits.iter().enumerate().map(|(p, h)| (h.score, s, h.doc, p)));
            }
            all.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
            all.into_iter().skip(from).take(size).map(|(_, s, _, p)| (s, p)).collect()
        }
    };
    let sorted = wire || shards.first().is_some_and(|s| s.sort.is_some());
    let mut hits_json = Vec::with_capacity(picked.len());
    let mut first: Option<FirstHit> = None;
    for &(s, p) in &picked {
        let hit = &shards[s].hits[p];
        let mut one = hit.head.clone();
        let mut prop_values = None;
        if sorted && !hit.values.is_empty() {
            let values: Vec<String> = hit
                .values
                .iter()
                .zip(&hit.formatted)
                .map(|(v, f)| match v {
                    SortValue::Bytes(Some(_)) => f.clone(),
                    other => crate::sort::raw(other),
                })
                .collect();
            one.push(',');
            one.push_str(&crate::sort::render_formatted(&values));
            prop_values = Some(hit.values.iter().zip(values).map(|(v, f)| PropValue::of(v, f)).collect());
        }
        one.push_str(&hit.tail);
        if first.is_none() {
            first = Some(FirstHit { score: hit.score, sort: prop_values.unwrap_or_default(), json: one.clone() });
        }
        hits_json.push(one);
    }
    let total_json = if shards.first().is_some_and(|s| s.total_as_int) {
        total.to_string()
    } else {
        format!(r#"{{"value":{total},"relation":"eq"}}"#)
    };
    let max_json = if max_score.is_nan() { "null".to_string() } else { es_data::java_fmt::json_float(max_score) };
    let json = format!(r#"{{"hits":{{"total":{total_json},"max_score":{max_json},"hits":[{}]}}}}"#, hits_json.join(","));
    let props = Props { count: picked.len(), first };
    Ok(Reduced::leaf(&spec.name, NAME, "InternalTopHits", json, Prop::TopHits(Arc::new(props))))
}

/// A sort value as getSortValues gives it: a number, or what the
/// formatting made of it (a String, or null).
#[derive(Debug)]
enum PropValue {
    Number(f64),
    Text,
    Null,
}

impl PropValue {
    fn of(v: &SortValue, formatted: String) -> PropValue {
        match v {
            SortValue::Int(x) => PropValue::Number(*x as f64),
            SortValue::Long(x) => PropValue::Number(*x as f64),
            SortValue::Float(x) => PropValue::Number(*x as f64),
            SortValue::Double(x) => PropValue::Number(*x),
            SortValue::Bytes(_) if formatted == "null" => PropValue::Null,
            SortValue::Bytes(_) => PropValue::Text,
        }
    }
}

#[derive(Debug)]
struct FirstHit {
    score: f32,
    sort: Vec<PropValue>,
    /// the rendered hit (its `_source` read back by `_source.x` paths)
    json: String,
}

/// What InternalTopHits.getProperty reads: the number of hits and the
/// first.
#[derive(Debug)]
pub(crate) struct Props {
    count: usize,
    first: Option<FirstHit>,
}

/// String.split on `:`, `>` or `.` (trailing empty strings removed).
fn java_split(s: &str) -> Vec<String> {
    let mut parts: Vec<String> = s.split([':', '>', '.']).map(str::to_string).collect();
    while parts.len() > 1 && parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    if parts.len() == 1 && parts[0].is_empty() && !s.is_empty() {
        parts.clear();
    }
    parts
}

fn out_of_bounds(index: usize, len: usize) -> PathError {
    PathError::Failure(DslError {
        exception: Some(Box::new(EsException::new(
            "array_index_out_of_bounds_exception",
            format!("Index {index} out of bounds for length {len}"),
            500,
        ))),
        ..super::parsing(String::new())
    })
}

/// The class of a value of a source map (XContentHelper.convertToMap,
/// ordered).
fn source_value(v: &Value) -> Result<Property<'static>, PathError> {
    Ok(match v {
        Value::Number(n) => Property::Number(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(_) => Property::Other("String"),
        Value::Bool(_) => Property::Other("Boolean"),
        Value::Array(_) => Property::Other("ArrayList"),
        Value::Object(_) => Property::Other("LinkedHashMap"),
        Value::Null => return Err(PathError::Failure(iae(NULL_VALUE.into()))),
    })
}

/// BucketHelpers.resolveBucketValue on a null property
const NULL_VALUE: &str = "buckets_path must reference either a number value or a single value numeric metric aggregation";

/// InternalTopHits.getProperty
pub(crate) fn property(name: &str, props: &Props, path: &[String]) -> Result<Property<'static>, PathError> {
    if path.is_empty() {
        return Ok(Property::Other("InternalTopHits"));
    }
    if path.len() != 1 {
        return Err(PathError::Failure(iae(format!(
            "property paths for top_hits [{name}] can only contain a single field in _source, score or sort values, got [{}]",
            path.join(", ")
        ))));
    }
    let tokens = java_split(&path[0].to_lowercase());
    if props.count > 1 {
        return Err(PathError::Failure(iae(format!("property paths for top_hits [{name}] require configuring it with size to 1"))));
    }
    let Some(top) = &props.first else {
        return Err(out_of_bounds(0, 0));
    };
    let token = |i: usize| tokens.get(i).ok_or_else(|| out_of_bounds(i, tokens.len()));
    let unsupported = || PathError::Failure(iae(format!("path not supported for [{name}]: [{}]", path.join(", "))));
    match token(0)?.as_str() {
        "_sort" => {
            if top.sort.len() != 1 {
                return Err(PathError::Failure(iae(format!(
                    "property path for top_hits [\" + getName() + \"] requires a single sort value, got {}",
                    top.sort.len()
                ))));
            }
            match &top.sort[0] {
                PropValue::Number(v) => Ok(Property::Number(*v)),
                PropValue::Text => Ok(Property::Other("String")),
                PropValue::Null => Err(PathError::Failure(iae(NULL_VALUE.into()))),
            }
        }
        "_score" => Ok(Property::Number(top.score as f64)),
        "_source" => {
            let hit: Value = serde_json::from_str(&top.json).map_err(|e| PathError::Failure(super::internal(e.into())))?;
            let key = token(1)?;
            match hit.get("_source").and_then(|s| s.get(key.as_str())) {
                Some(v) if !v.is_null() => source_value(v),
                _ => Err(unsupported()),
            }
        }
        _ => Err(unsupported()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_like_java() {
        assert_eq!(java_split("_source.salary"), vec!["_source", "salary"]);
        assert_eq!(java_split("_sort"), vec!["_sort"]);
        assert_eq!(java_split("_source."), vec!["_source"]);
        assert_eq!(java_split("a>b:c"), vec!["a", "b", "c"]);
    }

    #[test]
    fn selects_by_score_then_doc() {
        let (docs, max) = select(&[(3, 1.0), (1, 2.0), (2, 1.0)], 2, None, false).unwrap();
        assert_eq!(docs.iter().map(|d| d.0).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(max, 2.0);
        assert!(select(&[(1, 1.0)], 0, None, false).is_err());
        assert!(select(&[], 0, None, false).unwrap().0.is_empty());
    }

    #[test]
    fn parses_the_options() {
        let b: Map<String, Value> = serde_json::from_str(r#"{"from":1,"size":"2","version":"true","sort":"n"}"#).unwrap();
        let (kind, _) = parse("th", &b).unwrap();
        let AggKind::TopHits(t) = kind else { panic!() };
        assert_eq!((t.from, t.size, t.version), (1, 2, true));
        assert_eq!(t.sort.as_ref().map(Vec::len), Some(1));
        let b: Map<String, Value> = serde_json::from_str(r#"{"foo":[]}"#).unwrap();
        assert_eq!(parse("th", &b).err().expect("a failure").reason, "Unknown key for a START_ARRAY in [foo].");
        let b: Map<String, Value> = serde_json::from_str(r#"{"size":-1}"#).unwrap();
        assert_eq!(parse("th", &b).err().expect("a failure").reason, "[size] must be greater than or equal to 0. Found [-1] in [th]");
    }
}
