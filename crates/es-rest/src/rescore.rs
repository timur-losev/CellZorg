// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below), and
//   apache/lucene 10.5.2 lucene/core/src/java/org/apache/lucene/search/
//   QueryRescorer.java (Apache-2.0, notice in THIRD_PARTY_LICENSES.md)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/:
//   rescore/{RescorerBuilder (parseFromXContent, window_size),
//     QueryRescorerBuilder (its ObjectParser), QueryRescoreMode,
//     QueryRescorer (rescore, combine, explain), Rescorer (topN,
//     SCORE_DOC_COMPARATOR), RescorePhase (validateSort),
//     ScriptRescorerBuilder (its ObjectParser, the script_score query
//     over match_all), ScriptRescorer (rescore, combine, explain)}.java,
//   DefaultSearchContext.java (preProcess: the sort and the window),
//   query/QueryPhaseCollectorManager.java (numDocs over the windows)
//   internal/SearchContext.java (rescoreDocIds: each rescorer's rescored
//     documents for the shard result)
//   builder/SearchSourceBuilder.java (parseXContent: the rescore key)
//
// The `rescore` section of a search: each rescorer, in turn, scores the
// top `window_size` hits of a shard again with its own query and combines
// the two scores; the hits past the window keep their first score, times
// the query weight, and the whole list is sorted again. The shard
// collects at least each window's number of hits for it.
//
// The query rescorer and the script rescorer are served: the script
// rescorer's score script (script_score.rs) replaces the score of each hit
// of the window, given the first score as `_score`; the hits past the
// window keep theirs. x-pack's rescorers are not registered.
//
// JVM artifacts not carried over: ScriptRescorer runs a script_score query
// over a KnnScoreDocQuery of the window (the hits with their first scores)
// through Lucene's QueryRescorer; here the script runs on each hit of the
// window, leaf by leaf, with its first score.

use core_codec_lucene::explain::Explanation;
use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::weight_explain::{explain_docs, ExplainContext, ExplainUnsupported};
use core_codec_lucene::search::{scores_by_leaf, Hit, Query, Similarity};
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;

use crate::aliases::{unknown_field, xcp};
use crate::dsl::{self, DslError};
use crate::search_usage::SearchUsage;

/// RescorerBuilder.DEFAULT_WINDOW_SIZE
pub(crate) const DEFAULT_WINDOW_SIZE: i32 = 10;

/// QueryRescoreMode
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScoreMode {
    Avg,
    Max,
    Min,
    Total,
    Multiply,
}

impl ScoreMode {
    /// QueryRescoreMode.fromString: the constant's name, any case
    fn from_name(name: &str) -> Result<ScoreMode, EsException> {
        Ok(match name.to_lowercase().as_str() {
            "avg" => ScoreMode::Avg,
            "max" => ScoreMode::Max,
            "min" => ScoreMode::Min,
            "total" => ScoreMode::Total,
            "multiply" => ScoreMode::Multiply,
            _ => return Err(EsException::illegal_argument(format!("illegal score_mode [{name}]"))),
        })
    }

    /// QueryRescoreMode.toString (each mode's own: total is "sum",
    /// multiply "product")
    fn name(self) -> &'static str {
        match self {
            ScoreMode::Avg => "avg",
            ScoreMode::Max => "max",
            ScoreMode::Min => "min",
            ScoreMode::Total => "sum",
            ScoreMode::Multiply => "product",
        }
    }

    fn combine(self, primary: f32, secondary: f32) -> f32 {
        match self {
            ScoreMode::Avg => (primary + secondary) / 2.0,
            ScoreMode::Max => primary.max(secondary),
            ScoreMode::Min => primary.min(secondary),
            ScoreMode::Total => primary + secondary,
            ScoreMode::Multiply => primary * secondary,
        }
    }
}

/// A QueryRescorerBuilder of the request, its query built against the
/// index's field types.
#[derive(Clone, Debug)]
pub(crate) struct QueryRescorer {
    /// window_size as given (None: the default)
    pub(crate) window_size: Option<i32>,
    pub(crate) query: Query,
    /// the rescore query's named queries (MatchedQueriesPhase reads them)
    pub(crate) named: Vec<(String, Query)>,
    pub(crate) query_weight: f32,
    pub(crate) rescore_query_weight: f32,
    pub(crate) score_mode: ScoreMode,
    pub(crate) kind: Kind,
}

/// What scores a rescorer's window.
#[derive(Clone, Debug)]
pub(crate) enum Kind {
    /// the rescore query (QueryRescorer)
    Query,
    /// a score script (ScriptRescorer); None where the request is only
    /// parsed (the coordinator), the script compiled on the shards
    Script(Option<crate::script_score::ScoreScript>),
}

impl QueryRescorer {
    /// RescorerBuilder.buildContext: the window it rescores
    pub(crate) fn window(&self) -> i32 {
        self.window_size.unwrap_or(DEFAULT_WINDOW_SIZE)
    }
}

fn loc(v: &JNode) -> (usize, usize) {
    (v.line, v.column)
}

/// ParsingException(location, message)
fn parsing(at: (usize, usize), message: impl Into<String>) -> EsException {
    EsException::parsing(at.0, at.1, message.into())
}

/// The token name XContentParser gives a value
fn token(v: &JNode) -> &'static str {
    v.val.token_name()
}

/// One token of the `rescore` value as XContentParser streams it.
enum Tok<'a> {
    /// START_OBJECT; the index of its END_OBJECT
    StartObj(&'a JNode, usize),
    EndObj((usize, usize)),
    StartArr(&'a JNode),
    EndArr((usize, usize)),
    Field(&'a str),
    /// a value token (VALUE_NULL included)
    Value(&'a JNode),
}

fn tokens<'a>(node: &'a JNode, out: &mut Vec<Tok<'a>>) {
    match &node.val {
        JVal::Obj(fields) => {
            let at = out.len();
            out.push(Tok::StartObj(node, 0));
            for (name, v) in fields {
                out.push(Tok::Field(name));
                tokens(v, out);
            }
            let end = out.len();
            out[at] = Tok::StartObj(node, end);
            out.push(Tok::EndObj(node.end));
        }
        JVal::Arr(items) => {
            out.push(Tok::StartArr(node));
            for v in items {
                tokens(v, out);
            }
            out.push(Tok::EndArr(node.end));
        }
        _ => out.push(Tok::Value(node)),
    }
}

/// The `rescore` section (SearchSourceBuilder.parseXContent): one rescorer
/// object, or an array of them. The rescorer's loop reads tokens until an
/// END_OBJECT, so an entry that is not an object reads on into the entries
/// after it; the stream is followed token by token, as ES reads it, until
/// it is back at the section's end.
pub(crate) fn parse(
    node: &JNode,
    types: &dsl::FieldTypes,
    usage: &mut Option<&mut SearchUsage>,
) -> Result<Vec<QueryRescorer>, EsException> {
    let mut toks = Vec::new();
    tokens(node, &mut toks);
    let mut p = Stream { toks: &toks, at: 0, types };
    let mut out = p.section(usage)?;
    // the body's own loop, while the section left tokens of its value
    while p.at + 1 < toks.len() {
        p.at += 1;
        match &toks[p.at] {
            Tok::StartObj(..) | Tok::StartArr(_) => out = p.section(usage)?,
            Tok::Value(v) if v.val.token_name() != "VALUE_NULL" => {
                return Err(parsing(loc(v), format!("Unknown key for a {} in [rescore].", token(v))));
            }
            t => return Err(parsing(p.location(t), format!("Unknown key for a {} in [rescore].", p.name(t)))),
        }
    }
    Ok(out)
}

struct Stream<'a, 'b> {
    toks: &'b [Tok<'a>],
    at: usize,
    types: &'b dsl::FieldTypes<'b>,
}

impl<'a, 'b> Stream<'a, 'b> {
    fn location(&self, t: &Tok) -> (usize, usize) {
        match t {
            Tok::StartObj(v, _) | Tok::StartArr(v) | Tok::Value(v) => loc(v),
            Tok::EndObj(at) | Tok::EndArr(at) => *at,
            Tok::Field(_) => unreachable!("a field name follows its object's start"),
        }
    }

    fn name(&self, t: &Tok) -> &'static str {
        match t {
            Tok::StartObj(..) => "START_OBJECT",
            Tok::EndObj(_) => "END_OBJECT",
            Tok::StartArr(_) => "START_ARRAY",
            Tok::EndArr(_) => "END_ARRAY",
            Tok::Field(_) => "FIELD_NAME",
            Tok::Value(v) => token(v),
        }
    }

    /// The section's value from the current token: an object is one
    /// rescorer, an array a list of them
    fn section(&mut self, usage: &mut Option<&mut SearchUsage>) -> Result<Vec<QueryRescorer>, EsException> {
        let mut out = Vec::new();
        if let Tok::StartArr(_) = self.toks[self.at] {
            loop {
                self.at += 1;
                if let Tok::EndArr(_) = self.toks[self.at] {
                    break;
                }
                out.push(self.rescorer(usage)?);
            }
        } else {
            out.push(self.rescorer(usage)?);
        }
        if let Some(u) = usage.as_deref_mut() {
            u.track_section_usage("rescore");
        }
        Ok(out)
    }

    /// RescorerBuilder.parseFromXContent, the stream on the entry's first
    /// token
    fn rescorer(&mut self, usage: &mut Option<&mut SearchUsage>) -> Result<QueryRescorer, EsException> {
        let mut field: Option<&str> = None;
        let mut rescorer: Option<QueryRescorer> = None;
        let mut window_size: Option<i32> = None;
        let end = loop {
            self.at += 1;
            let t = &self.toks[self.at];
            match t {
                Tok::EndObj(at) => break *at,
                Tok::Field(name) => field = Some(name),
                Tok::Value(v) if !matches!(v.val, JVal::Null) => match field {
                    // ParseField.match: the field name is required
                    None => {
                        return Err(EsException {
                            status: 500,
                            ..EsException::java("null_pointer_exception", "fieldName cannot be null")
                        });
                    }
                    Some("window_size") => window_size = Some(crate::documents::int_value(v)?),
                    Some(name) => return Err(parsing(loc(v), format!("rescore doesn't support [{name}]"))),
                },
                Tok::StartObj(v, close) => {
                    // an object without a field name is read into
                    if let Some(name) = field {
                        if rescorer.is_some() {
                            return Err(parsing(loc(v), "Can't have more than one rescore type in a [rescore] object"));
                        }
                        rescorer = Some(named_rescorer(name, v, self.types)?);
                        if let Some(u) = usage.as_deref_mut() {
                            u.track_rescorer_usage(name);
                        }
                        self.at = *close;
                    }
                }
                _ => {
                    let after = field.unwrap_or("null");
                    return Err(parsing(self.location(t), format!("unexpected token [{}] after [{after}]", self.name(t))));
                }
            }
        };
        let Some(mut rescorer) = rescorer else {
            return Err(parsing(end, "missing rescore type"));
        };
        rescorer.window_size = window_size;
        Ok(rescorer)
    }
}

/// parser.namedObject(RescorerBuilder.class, name): the rescorers
/// SearchModule registers
fn named_rescorer(name: &str, v: &JNode, types: &dsl::FieldTypes) -> Result<QueryRescorer, EsException> {
    match name {
        "query" => query_rescorer(v, types),
        "script" => script_rescorer(v, types),
        _ => {
            // NamedObjectNotFoundException where the parser stands: the
            // object's start
            let at = loc(v);
            Err(EsException::java(
                "named_object_not_found_exception",
                format!("[{}:{}] unknown field [{name}]", at.0, at.1),
            ))
        }
    }
}

/// QueryRescorerBuilder.fromXContent: its ObjectParser ("query"), then
/// the builder (a missing query fails it).
fn query_rescorer(node: &JNode, types: &dsl::FieldTypes) -> Result<QueryRescorer, EsException> {
    const NAME: &str = "query";
    const FIELDS: &[&str] = &["rescore_query", "query_weight", "rescore_query_weight", "score_mode"];
    let JVal::Obj(fields) = &node.val else { unreachable!("an object") };
    let mut query: Option<(Query, Vec<(String, Query)>)> = None;
    let mut query_weight = 1.0f32;
    let mut rescore_query_weight = 1.0f32;
    let mut score_mode = ScoreMode::Total;
    let failed = |v: &JNode, field: &str, cause: EsException| {
        xcp(loc(v), format!("[{NAME}] failed to parse field [{field}]")).with_cause(cause)
    };
    for (name, v) in fields {
        let key = v.key.unwrap_or(loc(v));
        if !FIELDS.contains(&name.as_str()) {
            return Err(xcp(key, unknown_field(NAME, name, FIELDS)));
        }
        // ObjectParser.parseSub: a value of a type the field does not take
        let takes = match name.as_str() {
            "rescore_query" => matches!(v.val, JVal::Obj(_)),
            "score_mode" => matches!(v.val, JVal::Str(_)),
            _ => matches!(v.val, JVal::Num { .. } | JVal::Str(_)),
        };
        if !takes {
            return Err(xcp(loc(v), format!("[{NAME}] {name} doesn't support values of type: {}", token(v))));
        }
        match name.as_str() {
            "rescore_query" => {
                let value = crate::admin::to_value(v);
                let parsed = dsl::parse_search_query(&value, types).map_err(|e| query_failure(e, v))?;
                if parsed.knn_count > 0 {
                    return Err(EsException::not_supported("a knn query inside a rescore query is not supported yet"));
                }
                query = Some((parsed.query, parsed.named));
            }
            "query_weight" => query_weight = float_value(v).map_err(|e| failed(v, name, e))?,
            "rescore_query_weight" => rescore_query_weight = float_value(v).map_err(|e| failed(v, name, e))?,
            _ => {
                let JVal::Str(s) = &v.val else { unreachable!("checked") };
                score_mode = ScoreMode::from_name(s).map_err(|e| failed(v, name, e))?;
            }
        }
    }
    let Some((query, named)) = query else {
        return Err(EsException::illegal_argument("rescore_query cannot be null"));
    };
    Ok(QueryRescorer { window_size: None, query, named, query_weight, rescore_query_weight, score_mode, kind: Kind::Query })
}

/// ScriptRescorerBuilder.fromXContent: its ObjectParser ("script", an
/// object), then the builder's script_score query over match_all, built
/// against the shard (innerBuildContext: SearchExecutionContext.toQuery).
fn script_rescorer(node: &JNode, types: &dsl::FieldTypes) -> Result<QueryRescorer, EsException> {
    const NAME: &str = "script";
    let JVal::Obj(fields) = &node.val else { unreachable!("an object") };
    let mut script = None;
    for (name, v) in fields {
        if name != "script" {
            return Err(xcp(v.key.unwrap_or(loc(v)), unknown_field(NAME, name, &["script"])));
        }
        if !matches!(v.val, JVal::Obj(_)) {
            return Err(xcp(loc(v), format!("[{NAME}] script doesn't support values of type: {}", token(v))));
        }
        let parsed = crate::script::parse_script_json(&crate::admin::to_value(v))
            .map_err(|e| xcp(loc(v), format!("[{NAME}] failed to parse field [script]")).with_cause(e))?;
        script = Some(parsed);
    }
    // the ScriptScoreQueryBuilder constructor
    let Some(script) = script else {
        return Err(EsException::illegal_argument("script_score: script must not be null"));
    };
    let dsl::FieldTypes::Mapping(map) = types;
    let compiled = if map.parse_only || map.coordinator {
        None
    } else {
        // innerBuildContext: an ElasticsearchException of its own, outside
        // SearchExecutionContext.toQuery
        if !map.limits.allow_expensive_queries {
            let mut refused = EsException::new("exception", crate::dsl::expensive::queries("script"), 500);
            refused.is_elasticsearch = true;
            return Err(refused);
        }
        let built = crate::script_score::compile("script_score", &script, map, |cause| {
            let mut out = EsException::new("query_shard_exception", format!("failed to create query: {}", cause.reason), 400);
            out.caused_by = Some(Box::new(cause));
            DslError { exception: Some(Box::new(out)), ..dsl::err("query_shard_exception", "compile error") }
        });
        Some(built.map_err(crate::action::dsl_exception)?)
    };
    Ok(QueryRescorer {
        window_size: None,
        query: Query::MatchAll,
        named: Vec::new(),
        query_weight: 1.0,
        rescore_query_weight: 1.0,
        score_mode: ScoreMode::Total,
        kind: Kind::Script(compiled),
    })
}

/// A failure of the rescore's scoring as Elasticsearch reports it
fn scoring_failure(e: core_codec_lucene::reader::BoxErr, query: &Query) -> EsException {
    crate::search::runtime_failure(&*e, query).unwrap_or_else(|| EsException::internal(e.to_string()))
}

/// ScriptRescorer.rescore over the window's hits: the script's score of
/// each (the script_score query's checked float), the first score its
/// `_score`; Lucene's QueryRescorer then orders the window by score.
fn script_scores(reader: &IndexReader, top: &mut [Hit], script: &crate::script_score::ScoreScript) -> Result<(), EsException> {
    let bases: Vec<i32> = reader.leaves.iter().map(|l| l.doc_base).collect();
    for (leaf, l) in reader.leaves.iter().enumerate() {
        let end = bases.get(leaf + 1).copied().unwrap_or(i32::MAX);
        let mut runner = None;
        for h in top.iter_mut().filter(|h| h.doc >= l.doc_base && h.doc < end) {
            let runner = runner.get_or_insert_with(|| script.leaf(&l.seg));
            let doc = h.doc - l.doc_base;
            let score = runner.execute(doc, h.score).map_err(|e| scoring_failure(e, &Query::MatchAll))? as f32;
            if score < 0.0 || score.is_nan() {
                return Err(EsException::illegal_argument(format!(
                    "script_score script returned an invalid score [{}] for doc [{doc}]. Must be a non-negative score!",
                    es_data::java_fmt::java_float(score)
                )));
            }
            h.score = score;
        }
    }
    Ok(())
}

/// The rescore query's failure: a parse failure is wrapped by the
/// ObjectParser's field (the query is parsed with the request); one of
/// building it against the shard is the shard's.
fn query_failure(e: DslError, v: &JNode) -> EsException {
    if dsl::is_parse_failure(&e) {
        xcp(loc(v), "[query] failed to parse field [rescore_query]").with_cause(crate::action::dsl_exception(e))
    } else {
        crate::action::dsl_exception(e)
    }
}

/// ObjectParser's float value: a number, or a string Float.parseFloat reads
fn float_value(v: &JNode) -> Result<f32, EsException> {
    let text = match &v.val {
        JVal::Num { raw, .. } => raw.as_str(),
        JVal::Str(s) => s.as_str(),
        _ => unreachable!("checked"),
    };
    es_data::document::java_parse_float(text).map_err(Into::into)
}

/// DefaultSearchContext.preProcess: a rescored search sorts by score
/// alone (RescorePhase.validateSort), and each window is within
/// index.max_rescore_window.
pub(crate) fn check(rescorers: &[QueryRescorer], sorted: bool, max_window: usize) -> Result<(), EsException> {
    if rescorers.is_empty() {
        return Ok(());
    }
    if sorted {
        return Err(EsException::illegal_argument("Cannot use [sort] option in conjunction with [rescore]."));
    }
    for r in rescorers {
        if r.window() as i64 > max_window as i64 {
            return Err(EsException::illegal_argument(format!(
                "Rescore window [{}] is too large. It must be less than [{max_window}]. This prevents allocating massive \
                 heaps for storing the results to be rescored. This limit can be set by changing the \
                 [{}] index level setting.",
                r.window(),
                es_index::settings::INDEX_MAX_RESCORE_WINDOW
            )));
        }
    }
    Ok(())
}

/// QueryPhaseCollectorManager: the hits a shard collects, at least each
/// rescore window.
pub(crate) fn num_docs(from_size: usize, rescorers: &[QueryRescorer]) -> usize {
    rescorers.iter().fold(from_size, |n, r| n.max(r.window().max(0) as usize))
}

/// Rescorer.SCORE_DOC_COMPARATOR: score descending (Float.compare), then
/// doc ascending
fn score_doc_order(a: &Hit, b: &Hit) -> std::cmp::Ordering {
    java_float_compare(b.score, a.score).then(a.doc.cmp(&b.doc))
}

/// Float.compare: -0.0 below 0.0, NaN above everything
fn java_float_compare(a: f32, b: f32) -> std::cmp::Ordering {
    if a < b {
        std::cmp::Ordering::Less
    } else if a > b {
        std::cmp::Ordering::Greater
    } else {
        // floatToIntBits: one NaN
        let bits = |f: f32| if f.is_nan() { 0x7fc0_0000 } else { f.to_bits() as i32 };
        bits(a).cmp(&bits(b))
    }
}

/// RescorePhase.execute over a shard's hits (score-ordered, shard-global
/// doc ids): each rescorer in turn (QueryRescorer.rescore). Also gives
/// the documents each rescorer's window held (RescoreContext's rescored
/// docs, in the window's order), which the explanations read.
pub(crate) fn rescore(
    reader: &mut IndexReader,
    mut hits: Vec<Hit>,
    rescorers: &[QueryRescorer],
    sim: Similarity,
) -> Result<(Vec<Hit>, Vec<Vec<i32>>), EsException> {
    let mut rescored = vec![Vec::new(); rescorers.len()];
    for (r, window_docs) in rescorers.iter().zip(&mut rescored) {
        if hits.is_empty() {
            break;
        }
        // Rescorer.topN: a negative window sizes the window's array
        if r.window() < 0 {
            return Err(EsException { status: 500, ..EsException::java("negative_array_size_exception", r.window().to_string()) });
        }
        let window = r.window() as usize;
        let n = window.min(hits.len());
        *window_docs = hits[..n].iter().map(|h| h.doc).collect();
        if let Kind::Script(script) = &r.kind {
            let script = script.as_ref().ok_or_else(|| EsException::internal("a script rescorer that was not built"))?;
            let mut rest = hits.split_off(n);
            let mut top = hits;
            script_scores(reader, &mut top, script)?;
            top.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal).then(a.doc.cmp(&b.doc)));
            // ScriptRescorer.combine: the window's hits in place of the
            // first ones; the rest keep their scores, all sorted again
            hits = top;
            if !rest.is_empty() {
                hits.append(&mut rest);
                hits.sort_by(score_doc_order);
            }
            continue;
        }
        // Lucene's QueryRescorer over the window's hits: the rescore query's
        // score of each one it matches
        let scores = scores_by_leaf(reader, &r.query, sim).map_err(|e| scoring_failure(e, &r.query))?;
        let bases: Vec<i32> = reader.leaves.iter().map(|l| l.doc_base).collect();
        let mut rest = hits.split_off(n);
        let mut top = hits;
        for h in &mut top {
            let leaf = bases.partition_point(|&b| b <= h.doc) - 1;
            let first = h.score * r.query_weight;
            h.score = match scores[leaf].get(&(h.doc - bases[leaf])) {
                Some(&s) => r.score_mode.combine(first, s * r.rescore_query_weight),
                None => first,
            };
        }
        // Lucene's order: score descending, then doc ascending
        top.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal).then(a.doc.cmp(&b.doc)));
        // QueryRescorer.combine: the window's hits, then the rest scaled by
        // the query weight, all sorted again
        hits = top;
        if !rest.is_empty() {
            for h in &mut rest {
                h.score *= r.query_weight;
            }
            hits.append(&mut rest);
            hits.sort_by(score_doc_order);
        }
    }
    Ok((hits, rescored))
}

/// SearchContext.rescoreDocIds as RescoreDocIds.writeTo writes it: each
/// rescorer whose window held documents, by its index (a HashMap of small
/// keys, in ascending order), with those documents. A query rescorer's set
/// (Collectors.toUnmodifiableSet) iterates in an order salted for each JVM
/// run, given here ascending; a script rescorer's (Collectors.toSet, a
/// HashSet) in the HashSet's order of the window's documents.
pub(crate) fn wire_doc_ids(rescorers: &[QueryRescorer], windows: &[Vec<i32>]) -> Vec<(i32, Vec<i32>)> {
    rescorers
        .iter()
        .zip(windows)
        .enumerate()
        .filter(|(_, (_, w))| !w.is_empty())
        .map(|(i, (r, w))| {
            let docs = match r.kind {
                Kind::Query => {
                    let mut docs = w.clone();
                    docs.sort_unstable();
                    docs.dedup();
                    docs
                }
                Kind::Script(_) => java_hash_set_order(w),
            };
            (i as i32, docs)
        })
        .collect()
}

/// The iteration order of a java.util.HashSet<Integer> the values are
/// added to in turn: by bucket (Integer.hashCode spread by HashMap.hash,
/// masked by a table of 16 that doubles past 0.75 of its size), each
/// bucket in the order its values came (a resize keeps that order).
fn java_hash_set_order(values: &[i32]) -> Vec<i32> {
    let mut seen = std::collections::HashSet::new();
    let unique: Vec<i32> = values.iter().copied().filter(|v| seen.insert(*v)).collect();
    let mut table = 16usize;
    while unique.len() > table * 3 / 4 {
        table *= 2;
    }
    let bucket = |v: i32| {
        let h = v as u32;
        ((h ^ (h >> 16)) as usize) & (table - 1)
    };
    let mut order: Vec<(usize, usize, i32)> = unique.iter().enumerate().map(|(k, &v)| (bucket(v), k, v)).collect();
    order.sort_unstable();
    order.into_iter().map(|(_, _, v)| v).collect()
}

/// Each rescorer's Rescorer.explain over a hit's explanation, in turn
/// (ExplainPhase): `doc` is shard-global, `rescored` what `rescore` gave.
pub(crate) fn explain(
    reader: &mut IndexReader,
    rescorers: &[QueryRescorer],
    rescored: &[Vec<i32>],
    doc: i32,
    mut explanation: Explanation,
    cx: &ExplainContext,
) -> Result<Explanation, EsException> {
    let leaf = reader.leaves.partition_point(|l| l.doc_base <= doc) - 1;
    let local = doc - reader.leaves[leaf].doc_base;
    for (r, window) in rescorers.iter().zip(rescored) {
        let in_window = window.contains(&doc);
        explanation = match &r.kind {
            // QueryRescorer.explain
            Kind::Query => {
                let primary = r.query_weight;
                let prim = if explanation.matched {
                    let value = explanation.value.float_value() * primary;
                    Explanation::float(
                        value,
                        "product of:",
                        vec![explanation, Explanation::float(primary, "primaryWeight", vec![])],
                    )
                } else {
                    Explanation::no_match("First pass did not match", vec![explanation])
                };
                let second = if in_window {
                    let e = explain_docs(reader, &r.query, cx, &[(leaf, local)]).map_err(|e| explain_failure(e, &r.query))?;
                    e.into_iter().next().filter(|e| e.matched)
                } else {
                    None
                };
                match second {
                    Some(e) => {
                        let secondary = r.rescore_query_weight;
                        let sec = Explanation::float(
                            e.value.float_value() * secondary,
                            "product of:",
                            vec![e, Explanation::float(secondary, "secondaryWeight", vec![])],
                        );
                        let score = r.score_mode.combine(prim.value.float_value(), sec.value.float_value());
                        Explanation::float(score, format!("{} of:", r.score_mode.name()), vec![prim, sec])
                    }
                    None => prim,
                }
            }
            // ScriptRescorer.explain: the script_score query over the
            // window's hits with their scores (KnnScoreDocQuery) when the
            // script reads `_score`, else over match_all
            Kind::Script(script) => {
                let script = script.as_ref().ok_or_else(|| EsException::internal("a script rescorer that was not built"))?;
                if !explanation.matched {
                    Explanation::no_match("no match", vec![explanation])
                } else if !in_window {
                    explanation
                } else if script.needs_score() {
                    let sub = Explanation::matched(explanation.value, "within top k documents", vec![]);
                    let seg = &reader.leaves[leaf].seg;
                    let e = script.explain_score(seg, local, sub).map_err(|e| explain_failure(e, &Query::MatchAll))?;
                    let score_exp = Explanation::matched(explanation.value, "_score: ", vec![explanation]);
                    Explanation::matched(e.value, format!("{}, computed as:", e.description), vec![score_exp])
                } else {
                    let sub = Explanation::float(1.0, "*:*", vec![]);
                    let seg = &reader.leaves[leaf].seg;
                    script.explain_score(seg, local, sub).map_err(|e| explain_failure(e, &Query::MatchAll))?
                }
            }
        };
    }
    Ok(explanation)
}

/// A failure to explain a hit, as Elasticsearch reports it (a query the
/// explanation is not built for yet is not supported).
pub(crate) fn explain_failure(e: core_codec_lucene::reader::BoxErr, query: &Query) -> EsException {
    if let Some(u) = e.downcast_ref::<ExplainUnsupported>() {
        return EsException::not_supported(u.0.clone());
    }
    scoring_failure(e, query)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_java_hash_set_of_doc_ids_iterates_by_bucket_then_insertion() {
        assert_eq!(java_hash_set_order(&[3, 0, 2, 1]), [0, 1, 2, 3]);
        // 17 and 1 share bucket 1 of 16, in the order they came; 65536
        // spreads to 65537, bucket 1 too
        assert_eq!(java_hash_set_order(&[17, 2, 1, 65536]), [17, 1, 65536, 2]);
        // a 13th value doubles the table to 32: 16 leaves bucket 0
        let mut values = vec![16];
        values.extend(0..12);
        let mut expected: Vec<i32> = (0..12).collect();
        expected.push(16);
        assert_eq!(java_hash_set_order(&values), expected);
        assert_eq!(java_hash_set_order(&[16, 0]), [16, 0]);
    }

    #[test]
    fn score_modes_combine() {
        assert_eq!(ScoreMode::from_name("Total").unwrap(), ScoreMode::Total);
        assert_eq!(ScoreMode::from_name("x").unwrap_err().reason, "illegal score_mode [x]");
        assert_eq!(ScoreMode::Avg.combine(1.0, 2.0), 1.5);
        assert_eq!(ScoreMode::Multiply.combine(3.0, 2.0), 6.0);
        assert_eq!(ScoreMode::Min.combine(3.0, 2.0), 2.0);
    }

    #[test]
    fn num_docs_covers_the_windows() {
        let r = |w: Option<i32>| QueryRescorer {
            window_size: w,
            query: Query::MatchAll,
            named: Vec::new(),
            query_weight: 1.0,
            rescore_query_weight: 1.0,
            score_mode: ScoreMode::Total,
            kind: Kind::Query,
        };
        assert_eq!(num_docs(3, &[r(None)]), 10);
        assert_eq!(num_docs(30, &[r(Some(5)), r(Some(20))]), 30);
        assert_eq!(num_docs(3, &[r(Some(5)), r(Some(20))]), 20);
    }
}
