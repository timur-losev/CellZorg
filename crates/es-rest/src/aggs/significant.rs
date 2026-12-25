// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/aggregations/bucket/terms/SignificantTermsAggregationBuilder.java
//     (parse, the defaults, the setters' checks)
//   search/aggregations/bucket/terms/SignificantTermsAggregatorFactory.java
//     (the shard size, the bytes and numeric suppliers, ExecutionMode,
//     matchNoDocs)
//   search/aggregations/bucket/terms/SignificanceLookup.java (the superset
//     size, the background frequencies)
//   common/lucene/index/FilterableTermsEnum.java (a term's document
//     frequency inside the background filter)
//   search/aggregations/bucket/terms/MapStringTermsAggregator.java,
//     GlobalOrdinalsStringTermsAggregator.java, NumericTermsAggregator.java
//     (SignificantTermsResults: the buckets' iteration order, the shard
//     queue, the subset size)
//   search/aggregations/bucket/terms/BucketSignificancePriorityQueue.java
//   search/aggregations/bucket/terms/InternalSignificantTerms.java,
//     InternalMappedSignificantTerms.java, SignificantStringTerms.java,
//     SignificantLongTerms.java, UnmappedSignificantTerms.java (reduce,
//     rendering, the writeable names)
//   search/aggregations/bucket/terms/heuristic/{SignificanceHeuristic,
//     NXYSignificanceHeuristic,JLHScore,PercentageScore,ChiSquare,
//     MutualInformation,GND}.java
//   search/aggregations/AggregationErrors.java (reduceTypeMismatch)
//   common/util/AbstractPagedHashMap.java, ObjectObjectPagedHashMap.java,
//     ObjectArrayPriorityQueue.java (the reduce's bucket map and queue)
// and libs/x-content/src/main/java/org/elasticsearch/xcontent/ObjectParser.java
// (an unknown field read as a named significance heuristic)
//
// The `significant_terms` aggregation: the terms of a bucket's documents
// (the subset) scored against their frequency in the shard's documents (the
// superset, or those of a background filter). Equal scores leave the
// shard's queue and the reduce's in an order that depends on the order
// the buckets reach them: the shard's iteration order (insertion order of
// the bucket ords, or global ordinal order), the reduce's paged hash map
// (slot order by String.hashCode with linear probing) and the queues' heap
// mechanics are ported for that.
//
// JVM artifact: SignificanceLookup's per-term lookups during collection
// (a cached TermsEnum, a fresh IndexSearcher per count). Here the
// background frequency of every value the field holds on the shard is
// read before collection; each is what the lookup would have answered.

use std::collections::HashMap;
use std::sync::Arc;

use core_codec_lucene::priority_queue::PriorityQueue;
use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::search::Query;
use es_index::errors::EsException;
use serde_json::{Map, Value};

use super::histogram::{bool_value, long_value, setter_failure, string_value, type_failure};
use super::include_exclude::{self, IncludeExclude};
use super::reduced::{Body, Bucket, BucketKey, Multi, Reduced};
use super::value_type::ValueType;
use super::{
    collect_level, date_value_string, filtered, int_value, internal, leaf_ordinals, missing, nanos_to_millis,
    numeric_keys, parsing, reduce_aggs, string, unsupported, value_type, AggKind, AggSpec, DocCounts, Format, KeyFormat,
    Resolved, ShardAgg, Source,
};
use crate::dsl::{DslError, FieldTypes};
use crate::json::java_double;

pub(super) const NAME: &str = "significant_terms";

/// SignificantStringTerms.NAME, SignificantLongTerms.NAME
const STRING_TERMS: &str = "sigsterms";
const LONG_TERMS: &str = "siglterms";

/// The registered significance heuristics' names (SearchModule)
const HEURISTICS: [&str; 6] = ["jlh", "mutual_information", "chi_square", "gnd", "percentage", "script_heuristic"];

/// The builder's declared fields (declareFields with script and format,
/// then its own), which ObjectParser offers beside the heuristics' names
/// when a field is unknown
const FIELDS: [&str; 14] = [
    "field",
    "missing",
    "value_type",
    "valueType",
    "format",
    "script",
    "shard_size",
    "min_doc_count",
    "shard_min_doc_count",
    "size",
    "execution_hint",
    "background_filter",
    "include",
    "exclude",
];

/// A SignificanceHeuristic as parsed
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Heuristic {
    Jlh,
    Percentage,
    ChiSquare { include_negatives: bool, background_is_superset: bool },
    MutualInformation { include_negatives: bool, background_is_superset: bool },
    Gnd { background_is_superset: bool },
}

/// SignificantTermsAggregationBuilder as parsed
#[derive(Debug, Clone, PartialEq)]
pub struct SigSpec {
    pub size: i32,
    /// -1: not given
    pub shard_size: i32,
    pub min_doc_count: i64,
    pub shard_min_doc_count: i64,
    pub execution_hint: Option<String>,
    pub include_exclude: Option<IncludeExclude>,
    pub missing: Option<Value>,
    pub value_type: Option<ValueType>,
    pub heuristic: Heuristic,
    /// the background filter's query, as given
    pub background_filter: Option<Box<Value>>,
}

impl SigSpec {
    /// The query filter_queries translates for the aggregation
    pub(super) fn background(&self) -> Option<&Value> {
        self.background_filter.as_deref()
    }
}

/// SignificantTermsAggregationBuilder.DEFAULT_BUCKET_COUNT_THRESHOLDS:
/// min_doc_count 3, shard_min_doc_count 0, size 10, shard_size -1
fn default_spec() -> SigSpec {
    SigSpec {
        size: 10,
        shard_size: -1,
        min_doc_count: 3,
        shard_min_doc_count: 0,
        execution_hint: None,
        include_exclude: None,
        missing: None,
        value_type: None,
        heuristic: Heuristic::Jlh,
        background_filter: None,
    }
}

// ------------------------------------------------------------------ parse

/// SignificantTermsAggregationBuilder.parse: ObjectParser over the body in
/// its order, each setter failing as it is called; an unknown field is a
/// significance heuristic by name.
pub(super) fn parse(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let mut spec = default_spec();
    let mut field = None;
    let keys: Vec<&String> = b.keys().collect();
    for (i, (k, v)) in b.iter().enumerate() {
        match k.as_str() {
            "field" => field = Some(string_value(NAME, k, v)?.to_string()),
            "missing" => spec.missing = Some(missing::parse(NAME, name, v)?),
            "value_type" => spec.value_type = Some(value_type::parse(NAME, v)?),
            "valueType" => {
                return Err(unsupported(format!("[{NAME}] the deprecated name [valueType] of [value_type] is not supported yet")))
            }
            // (metric_format keeps it)
            "format" => {
                string_value(NAME, k, v)?;
            }
            "script" => return Err(unsupported(format!("[{NAME}] option [script] is not supported yet"))),
            "shard_size" => {
                let n = int_value(NAME, k, v)?;
                if n <= 0 {
                    return Err(setter_failure(NAME, k, format!("[shardSize] must be greater than  0. Found [{n}] in [{name}]")));
                }
                spec.shard_size = n;
            }
            "min_doc_count" | "shard_min_doc_count" => {
                let n = long_value(NAME, k, v)?;
                if n < 0 {
                    let setter = if k == "min_doc_count" { "minDocCount" } else { "shardMinDocCount" };
                    return Err(setter_failure(
                        NAME,
                        k,
                        format!("[{setter}] must be greater than or equal to 0. Found [{n}] in [{name}]"),
                    ));
                }
                if k == "min_doc_count" {
                    spec.min_doc_count = n;
                } else {
                    spec.shard_min_doc_count = n;
                }
            }
            "size" => {
                let n = int_value(NAME, k, v)?;
                if n <= 0 {
                    return Err(setter_failure(NAME, k, format!("[size] must be greater than 0. Found [{n}] in [{name}]")));
                }
                spec.size = n;
            }
            "execution_hint" => spec.execution_hint = Some(string_value(NAME, k, v)?.to_string()),
            // declareObject: parseTopLevelQuery, translated with the
            // filter aggregations' queries
            "background_filter" => {
                if !v.is_object() {
                    return Err(type_failure(NAME, k, v));
                }
                spec.background_filter = Some(Box::new(v.clone()));
            }
            "include" => spec.include_exclude = Some(include_exclude::set_include(spec.include_exclude.take(), v)?),
            "exclude" => spec.include_exclude = Some(include_exclude::set_exclude(spec.include_exclude.take(), v)?),
            h if HEURISTICS.contains(&h) => {
                // the token after the value, where a heuristic's parser
                // looks for its object when the value is not one
                let next = if i + 1 < keys.len() { "FIELD_NAME" } else { "END_OBJECT" };
                spec.heuristic = parse_heuristic(h, v, next)?;
            }
            _ => {
                let mut candidates: Vec<&str> = FIELDS.to_vec();
                candidates.extend(HEURISTICS);
                return Err(DslError {
                    kind: "x_content_parse_exception",
                    reason: crate::aliases::unknown_field(NAME, k, &candidates),
                    caused_by: vec![("named_object_not_found_exception", format!("unknown field [{k}]"))],
                    ..parsing("")
                });
            }
        }
    }
    let field = field.ok_or_else(|| DslError {
        kind: "illegal_argument_exception",
        ..parsing("Required one of fields [field, script], but none were specified.")
    })?;
    Ok((AggKind::SignificantTerms(Box::new(spec)), field))
}

/// A heuristic's parser (ObjectParser for jlh and percentage, which take
/// no field; ConstructingObjectParser for the others) over its value;
/// `next`: the token that follows the value in the aggregation's body.
fn parse_heuristic(name: &str, v: &Value, next: &str) -> Result<Heuristic, DslError> {
    if name == "script_heuristic" {
        return Err(unsupported(format!("[{NAME}] significance heuristic [script_heuristic] is not supported yet")));
    }
    let o = match v {
        Value::Object(o) => o,
        // ObjectParser.parse: a value that is not an object makes it read
        // the next token, which must start one
        Value::Array(items) => {
            let token = match items.first() {
                None => "END_ARRAY",
                Some(Value::Object(_)) => {
                    return Err(unsupported(format!("[{NAME}] a [{name}] heuristic given as an array is not supported yet")))
                }
                Some(first) => super::token_name(first),
            };
            return Err(expected_object(name, token));
        }
        _ => return Err(expected_object(name, next)),
    };
    let (mut include_negatives, mut background_is_superset) = (false, true);
    let declared: &[&str] = match name {
        "jlh" | "percentage" => &[],
        "gnd" => &["background_is_superset"],
        _ => &["include_negatives", "background_is_superset"],
    };
    for (k, value) in o {
        if !declared.contains(&k.as_str()) {
            return Err(DslError {
                kind: "x_content_parse_exception",
                reason: crate::aliases::unknown_field(name, k, declared),
                ..parsing("")
            });
        }
        let b = bool_value(name, k, value)?;
        if k == "include_negatives" {
            include_negatives = b;
        } else {
            background_is_superset = b;
        }
    }
    Ok(match name {
        "jlh" => Heuristic::Jlh,
        "percentage" => Heuristic::Percentage,
        "gnd" => Heuristic::Gnd { background_is_superset },
        "chi_square" => Heuristic::ChiSquare { include_negatives, background_is_superset },
        _ => Heuristic::MutualInformation { include_negatives, background_is_superset },
    })
}

fn expected_object(name: &str, token: &str) -> DslError {
    DslError { kind: "x_content_parse_exception", ..parsing(format!("[{name}] Expected START_OBJECT but was: {token}")) }
}

// ------------------------------------------------------------- heuristics

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", ..parsing(reason) }
}

/// SignificanceHeuristic.checkFrequencyValidity
fn check_frequency_validity(subset_freq: i64, subset_size: i64, superset_freq: i64, superset_size: i64, f: &str) -> Result<(), DslError> {
    if subset_freq < 0 || subset_size < 0 || superset_freq < 0 || superset_size < 0 {
        return Err(iae(format!("Frequencies of subset and superset must be positive in {f}.getScore()")));
    }
    if subset_freq > subset_size {
        return Err(iae(format!("subsetFreq > subsetSize, in {f}")));
    }
    if superset_freq > superset_size {
        return Err(iae(format!("supersetFreq > supersetSize, in {f}")));
    }
    Ok(())
}

/// NXYSignificanceHeuristic.SCORE_ERROR_MESSAGE (a text block: it ends
/// with a line break)
const SCORE_ERROR_MESSAGE: &str = ", does your background filter not include all documents in the bucket? If so and it is \
                                   intentional, set \"background_is_superset\": false\n";

/// NXYSignificanceHeuristic.Frequencies
struct Frequencies {
    n00: f64,
    n01: f64,
    n10: f64,
    n11: f64,
    n0_: f64,
    n1_: f64,
    n_0: f64,
    n_1: f64,
    n: f64,
}

/// NXYSignificanceHeuristic.computeNxys, with checkFrequencies
fn compute_nxys(
    subset_freq: i64,
    subset_size: i64,
    superset_freq: i64,
    superset_size: i64,
    background_is_superset: bool,
    f: &str,
) -> Result<Frequencies, DslError> {
    check_frequency_validity(subset_freq, subset_size, superset_freq, superset_size, f)?;
    if background_is_superset {
        if subset_freq > superset_freq {
            return Err(iae(format!("subsetFreq > supersetFreq{SCORE_ERROR_MESSAGE}")));
        }
        if subset_size > superset_size {
            return Err(iae(format!("subsetSize > supersetSize{SCORE_ERROR_MESSAGE}")));
        }
        if superset_freq - subset_freq > superset_size - subset_size {
            return Err(iae(format!("supersetFreq - subsetFreq > supersetSize - subsetSize{SCORE_ERROR_MESSAGE}")));
        }
    }
    let (sf, ss, pf, ps) = (subset_freq, subset_size, superset_freq, superset_size);
    Ok(if background_is_superset {
        Frequencies {
            n00: (ps - pf - (ss - sf)) as f64,
            n01: (ss - sf) as f64,
            n10: (pf - sf) as f64,
            n11: sf as f64,
            n0_: (ps - pf) as f64,
            n1_: pf as f64,
            n_0: (ps - ss) as f64,
            n_1: ss as f64,
            n: ps as f64,
        }
    } else {
        Frequencies {
            n00: (ps - pf) as f64,
            n01: (ss - sf) as f64,
            n10: pf as f64,
            n11: sf as f64,
            n0_: (ps - pf + ss - sf) as f64,
            n1_: (pf + sf) as f64,
            n_0: ps as f64,
            n_1: ss as f64,
            n: (ps + ss) as f64,
        }
    })
}

/// MutualInformation.getMITerm: 0 * log(0/0) and 0 * log(0) read as 0
fn mi_term(nxy: f64, nx_: f64, n_y: f64, n: f64) -> f64 {
    let numerator = (n * nxy).abs();
    let denominator = (nx_ * n_y).abs();
    let factor = (nxy / n).abs();
    if numerator < 1.0e-7 && factor < 1.0e-7 {
        0.0
    } else {
        factor * (numerator / denominator).ln()
    }
}

impl Heuristic {
    /// getScore
    fn score(&self, subset_freq: i64, subset_size: i64, superset_freq: i64, superset_size: i64) -> Result<f64, DslError> {
        match *self {
            Heuristic::Jlh => {
                check_frequency_validity(subset_freq, subset_size, superset_freq, superset_size, "JLHScore")?;
                if subset_size == 0 || superset_size == 0 {
                    return Ok(0.0);
                }
                let superset_freq = if superset_freq == 0 { 1 } else { superset_freq };
                let subset_probability = subset_freq as f64 / subset_size as f64;
                let superset_probability = superset_freq as f64 / superset_size as f64;
                let absolute = subset_probability - superset_probability;
                if absolute <= 0.0 {
                    return Ok(0.0);
                }
                Ok(absolute * (subset_probability / superset_probability))
            }
            Heuristic::Percentage => {
                check_frequency_validity(subset_freq, subset_size, superset_freq, superset_size, "PercentageScore")?;
                if superset_freq == 0 {
                    return Ok(0.0);
                }
                Ok(subset_freq as f64 / superset_freq as f64)
            }
            Heuristic::ChiSquare { include_negatives, background_is_superset } => {
                let f = compute_nxys(subset_freq, subset_size, superset_freq, superset_size, background_is_superset, "ChiSquare")?;
                if !include_negatives && f.n11 / f.n_1 < f.n10 / f.n_0 {
                    return Ok(f64::NEG_INFINITY);
                }
                let d = f.n11 * f.n00 - f.n01 * f.n10;
                Ok(f.n * (d * d) / (f.n_1 * f.n1_ * f.n0_ * f.n_0))
            }
            Heuristic::MutualInformation { include_negatives, background_is_superset } => {
                let f = compute_nxys(
                    subset_freq,
                    subset_size,
                    superset_freq,
                    superset_size,
                    background_is_superset,
                    "MutualInformation",
                )?;
                let mut score = (mi_term(f.n00, f.n0_, f.n_0, f.n)
                    + mi_term(f.n01, f.n0_, f.n_1, f.n)
                    + mi_term(f.n10, f.n1_, f.n_0, f.n)
                    + mi_term(f.n11, f.n1_, f.n_1, f.n))
                    / 2.0f64.ln();
                if score.is_nan() {
                    score = f64::NEG_INFINITY;
                }
                if !include_negatives && f.n11 / f.n_1 < f.n10 / f.n_0 {
                    score = f64::NEG_INFINITY;
                }
                Ok(score)
            }
            Heuristic::Gnd { background_is_superset } => {
                let f = compute_nxys(subset_freq, subset_size, superset_freq, superset_size, background_is_superset, "GND")?;
                let (fx, fy, fxy, n) = (f.n1_, f.n_1, f.n11, f.n);
                if fxy == 0.0 {
                    return Ok(0.0);
                }
                if fx == fy && fx == fxy {
                    return Ok(1.0);
                }
                let score = (fx.ln().max(fy.ln()) - fxy.ln()) / (n.ln() - fx.ln().min(fy.ln()));
                Ok((-1.0 * score).exp())
            }
        }
    }
}

// ------------------------------------------------------- the shard's part

/// What the factory resolved for one significant_terms aggregation of the
/// tree, and what is read before collection.
pub(super) struct Built {
    /// CardinalityUpperBound.ONE: no ancestor makes more than one bucket
    one: bool,
    /// a global aggregation is an ancestor (matchNoDocs looks for one)
    under_global: bool,
    /// the background filter's query, translated
    background: Option<Query>,
    /// what the aggregator's creation leaves: its mode and lookup
    prepared: Option<Prepared>,
}

/// The aggregator as the factory's supplier made it
struct Prepared {
    mode: Mode,
    superset_size: i64,
    /// the background frequency of each value the field holds on the shard,
    /// by the value as its format prints it (what the term query reads)
    freq: Arc<HashMap<String, i64>>,
}

/// How a bytes source's buckets are kept: GlobalOrdinalsStringTermsAggregator
/// without remapping (dense, in global ordinal order), with it (bucket
/// ords in insertion order), or MapStringTermsAggregator (insertion
/// order); a numeric source's NumericTermsAggregator keeps them in
/// insertion order too.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Dense,
    Remap,
    Map,
    Numeric,
}

impl Built {
    /// The factory's view: the ancestors (the nearest last) and the
    /// translated background filter
    pub(super) fn new(ancestors: &[&AggKind], background: Option<Query>) -> Built {
        let one = ancestors.iter().all(|a| match a {
            AggKind::Filter(_)
            | AggKind::Global
            | AggKind::Missing(_)
            | AggKind::Nested(_)
            | AggKind::ReverseNested(_)
            | AggKind::Sampler(_)
            | AggKind::Diversified(_) => true,
            // FiltersAggregator: one bucket per filter and the other bucket
            AggKind::Filters(f) => f.filters.len() + usize::from(f.other.is_some()) == 1,
            _ => false,
        });
        Built { one, under_global: ancestors.iter().any(|a| matches!(a, AggKind::Global)), background, prepared: None }
    }
}

/// The supplier's checks and the lookup of each significant_terms
/// aggregation of the tree, as the aggregators are created (a parent
/// before its sub-aggregations): SignificanceLookup's superset size and
/// background frequencies, then the bytes or numeric supplier.
/// `global`: the shard's match_all, filtered (AggregationContext.filterQuery).
pub(super) fn prepare(
    reader: &mut IndexReader,
    specs: &[AggSpec],
    resolved: &mut [Resolved],
    types: &FieldTypes,
    global: &Query,
    match_none: bool,
) -> Result<(), DslError> {
    for (spec, r) in specs.iter().zip(resolved.iter_mut()) {
        if let AggKind::SignificantTerms(s) = &spec.kind {
            let prepared = prepare_one(reader, spec, s, r, types, global, match_none)?;
            r.sig.as_mut().expect("resolved").prepared = prepared;
        }
        prepare(reader, &spec.subs, &mut r.subs, types, global, match_none)?;
    }
    Ok(())
}

/// A ClassCastException of the global ordinals mode over a missing value
/// (MissingValues wraps the source, which still has ordinals but is no
/// FieldData any more), answered 500 with the JDK's message
fn class_cast() -> DslError {
    let reason = "class org.elasticsearch.search.aggregations.support.MissingValues$6 cannot be cast to class \
                  org.elasticsearch.search.aggregations.support.ValuesSource$Bytes$WithOrdinals$FieldData \
                  (org.elasticsearch.search.aggregations.support.MissingValues$6 and \
                  org.elasticsearch.search.aggregations.support.ValuesSource$Bytes$WithOrdinals$FieldData are in module \
                  org.elasticsearch.server@9.6.0 of loader 'app')";
    let e = EsException { is_elasticsearch: false, ..EsException::new("class_cast_exception", reason, 500) };
    DslError { exception: Some(Box::new(e)), ..parsing("") }
}

fn prepare_one(
    reader: &mut IndexReader,
    spec: &AggSpec,
    s: &SigSpec,
    r: &Resolved,
    types: &FieldTypes,
    global: &Query,
    match_none: bool,
) -> Result<Option<Prepared>, DslError> {
    let built = r.sig.as_ref().expect("resolved");
    // ValuesSourceAggregatorFactory: an unmapped field without a missing
    // value makes UnmappedSignificantTerms; with one, the factory reads
    // the field type the unmapped field lacks
    if matches!(r.source, Source::Unmapped) {
        if s.missing.is_some() {
            return Err(unsupported(format!("[{NAME}] on the unmapped field [{}] with a [missing] value is not supported yet", spec.field)));
        }
        return Ok(None);
    }
    // SignificanceLookup: the background filter inside the alias, nested
    // and slice filters, or those filters alone when there are any
    let filter = match &built.background {
        Some(bg) => Some(and(bg.clone(), global.clone())),
        None if matches!(global, Query::MatchAll) => None,
        None => Some(global.clone()),
    };
    let superset_size = match &filter {
        None => reader.leaves.iter().map(|l| l.seg.max_doc as i64).sum(),
        Some(f) => core_codec_lucene::search::count(reader, f).map_err(internal)? as i64,
    };
    // the supplier
    let mode = match r.source {
        Source::Bytes(format) => {
            let mut execution = match s.execution_hint.as_deref() {
                None => None,
                Some("global_ordinals") => Some(Mode::Remap),
                Some("global_ordinals_hash") => {
                    es_data::header_warning::add_warning("global_ordinals_hash is deprecated. Please use [global_ordinals] instead.");
                    Some(Mode::Remap)
                }
                Some("map") => Some(Mode::Map),
                Some(other) => {
                    return Err(iae(format!("Unknown `execution_hint`: [{other}], expected any of [map, global_ordinals]")))
                }
            };
            if match_none && !built.under_global {
                execution = Some(Mode::Map);
            }
            let execution = execution.unwrap_or(Mode::Remap);
            if let Some(ie) = &s.include_exclude {
                include_exclude::bytes_filter(ie, &spec.name, format)?;
            }
            match execution {
                Mode::Remap if s.missing.is_some() => return Err(class_cast()),
                // remapGlobalOrd is false for a single owning bucket
                // without sub-aggregations or include/exclude
                Mode::Remap if built.one && spec.subs.is_empty() && s.include_exclude.is_none() => Mode::Dense,
                m => m,
            }
        }
        Source::Long { format, .. } => {
            let format = r.format.unwrap_or(format);
            if let Some(ie) = &s.include_exclude {
                include_exclude::long_filter(ie, &spec.name, |t| include_exclude::long_value(format, t))?;
            }
            if let Some(v) = &s.missing {
                if missing::number(v, format)?.is_float() {
                    return Err(floating(&spec.name));
                }
            }
            Mode::Numeric
        }
        Source::Double(_) => {
            if let Some(ie) = &s.include_exclude {
                include_exclude::long_filter(ie, &spec.name, include_exclude::double_value)?;
            }
            return Err(floating(&spec.name));
        }
        Source::Unmapped | Source::GeoPoint => unreachable!("refused above or by resolve"),
    };
    let freq = background_frequencies(reader, spec, s, r, types, filter.as_ref())?;
    Ok(Some(Prepared { mode, superset_size, freq: Arc::new(freq) }))
}

fn floating(name: &str) -> DslError {
    iae(format!("Aggregation [{name}] does not support floating point values"))
}

fn and(a: Query, b: Query) -> Query {
    Query::Bool { must: Vec::new(), should: Vec::new(), must_not: Vec::new(), filter: vec![a, b], minimum_should_match: 0 }
}

/// The background frequency of every value of the field on the shard
/// (its doc values or field data over all documents, and the missing
/// value), by the value as the format prints it: SignificanceLookup's term
/// query on that text (inside a nested query for a field under nested
/// objects); a term query's frequency read from the terms dictionary
/// (deleted documents included without a filter; inside the filter, its
/// live documents), any other query's live matches counted inside the
/// filter.
fn background_frequencies(
    reader: &mut IndexReader,
    spec: &AggSpec,
    s: &SigSpec,
    r: &Resolved,
    types: &FieldTypes,
    filter: Option<&Query>,
) -> Result<HashMap<String, i64>, DslError> {
    let mut texts: Vec<String> = Vec::new();
    match r.source {
        Source::Bytes(format) => {
            let mut terms: std::collections::BTreeSet<Vec<u8>> = std::collections::BTreeSet::new();
            for (i, leaf) in reader.leaves.iter().enumerate() {
                if let Some((_, t)) = leaf_ordinals(i, leaf, &spec.field, types, r.text.as_ref())? {
                    terms.extend(t);
                }
            }
            if let Some(v) = &s.missing {
                terms.insert(missing::bytes(v, format)?);
            }
            for t in terms {
                texts.push(format.format(&t)?);
            }
        }
        Source::Long { format, nanos } => {
            let format = r.format.unwrap_or(format);
            let mut values = std::collections::BTreeSet::new();
            for leaf in &reader.leaves {
                if let Some(by_doc) = leaf.seg.numeric_dv_by_doc(&spec.field).map_err(internal)? {
                    for v in by_doc.iter().flatten() {
                        values.insert(if nanos { nanos_to_millis(*v)? } else { *v });
                    }
                }
            }
            if let Some(v) = &s.missing {
                values.insert(missing::number(v, format)?.long);
            }
            for v in values {
                texts.push(long_text(format, v)?);
            }
        }
        _ => {}
    }
    let bits = match filter {
        Some(f) => {
            let docs = core_codec_lucene::search::matching_docs(reader, f).map_err(internal)?;
            Some(
                reader
                    .leaves
                    .iter()
                    .zip(docs)
                    .map(|(l, d)| {
                        let mut b = vec![false; l.seg.max_doc as usize];
                        d.into_iter().for_each(|x| b[x as usize] = true);
                        b
                    })
                    .collect::<Vec<_>>(),
            )
        }
        None => None,
    };
    let nested_parent = types.nested_parent(&spec.field).map(str::to_string);
    let mut out = HashMap::with_capacity(texts.len());
    for text in texts {
        let mut on_field = Map::new();
        on_field.insert(spec.field.clone(), Value::String(text.clone()));
        let term = serde_json::json!({ "term": on_field });
        let json = match &nested_parent {
            Some(path) => serde_json::json!({ "nested": { "path": path, "query": term, "score_mode": "avg" } }),
            None => term,
        };
        let q = crate::dsl::parse_query(&json, types)?;
        let freq = match &q {
            Query::Term { field, term } => {
                let mut df = 0i64;
                for (i, leaf) in reader.leaves.iter_mut().enumerate() {
                    let state = match leaf.seg.field_data(field).map_err(internal)? {
                        Some(data) => match data.terms.get(term.as_slice()) {
                            Some(state) => state.clone(),
                            None => continue,
                        },
                        None => continue,
                    };
                    match &bits {
                        None => df += state.doc_freq as i64,
                        Some(bits) => {
                            let postings = leaf.seg.postings(field, &state).map_err(internal)?;
                            df += postings.iter().filter(|(d, _)| bits[i][*d as usize]).count() as i64;
                        }
                    }
                }
                df
            }
            _ => {
                let q = match filter {
                    Some(f) => and(q.clone(), f.clone()),
                    None => q.clone(),
                };
                core_codec_lucene::search::count(reader, &q).map_err(internal)? as i64
            }
        };
        out.insert(text, freq);
    }
    Ok(out)
}

/// DocValueFormat.format(long).toString(): getKeyAsString of a long key
fn long_text(format: Format, v: i64) -> Result<String, DslError> {
    Ok(match format {
        Format::Raw => v.to_string(),
        Format::Boolean => (v != 0).to_string(),
        Format::Date(f) => date_value_string(f, v)?,
        Format::Decimal(f) => f.format_long(v),
    })
}

/// A shard's InternalSignificantTerms
#[derive(Debug, Clone)]
pub struct ShardSig {
    /// None: UnmappedSignificantTerms
    keys: Option<Keys>,
    subset_size: i64,
    superset_size: i64,
    buckets: Vec<SigBucket>,
}

#[derive(Debug, Clone, Copy)]
enum Keys {
    /// SignificantStringTerms
    Bytes(KeyFormat),
    /// SignificantLongTerms
    Long(Format),
}

#[derive(Debug, Clone)]
enum SigKey {
    Bytes(Vec<u8>),
    Long(i64),
}

#[derive(Debug, Clone)]
struct SigBucket {
    key: SigKey,
    /// getKeyAsString
    key_text: String,
    subset_df: i64,
    superset_df: i64,
    subs: Vec<ShardAgg>,
}

/// ObjectArrayPriorityQueue.insertWithOverflow over Lucene's heap (the
/// same upHeap and downHeap): the element is added while the queue has
/// room, else it replaces the top when the top is less than it; the
/// rejected element is returned.
fn insert_with_overflow<T, F: Fn(&T, &T) -> bool>(pq: &mut PriorityQueue<T, F>, max_size: usize, element: T, less: &F) -> Option<T> {
    if pq.len() < max_size {
        pq.add(element);
        None
    } else if !pq.is_empty() && less(pq.top().expect("not empty"), &element) {
        let top = std::mem::replace(pq.top_mut().expect("not empty"), element);
        pq.update_top();
        Some(top)
    } else {
        Some(element)
    }
}

/// The aggregator's buildAggregations for one owning bucket (the docs of
/// `matching`): its buckets in the mode's iteration order, each under
/// shard_min_doc_count skipped, scored with the shard's sizes, the queue's
/// top shard_size kept (best first), then their sub-aggregations.
pub(super) fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    s: &SigSpec,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    let subset_size: i64 = matching.iter().map(|m| m.len() as i64).sum();
    let built = r.sig.as_ref().expect("resolved");
    let Some(prepared) = &built.prepared else {
        return Ok(ShardAgg::Significant(Box::new(ShardSig { keys: None, subset_size: 0, superset_size: 0, buckets: Vec::new() })));
    };
    // SignificantTermsAggregatorFactory.doCreateInternal: the shard size
    // when the request left it unset
    let shard_size = if s.shard_size == -1 {
        2 * super::suggest_shard_side_queue_size(s.size as usize)
    } else {
        s.shard_size as usize
    };
    let leaves = matching.len();
    // the buckets in iteration order: key, doc count, docs per leaf
    let (keys, mut entries, value_count): (Keys, Vec<(SigKey, u64, Vec<Vec<i32>>)>, Option<usize>) = match r.source {
        Source::Bytes(format) => {
            let missing = match &s.missing {
                Some(v) => Some(missing::bytes(v, format)?),
                None => None,
            };
            let filter = match &s.include_exclude {
                Some(ie) => Some(include_exclude::bytes_filter(ie, &spec.name, format)?),
                None => None,
            };
            let missing = missing.filter(|m| filter.as_ref().is_none_or(|f| f.accept(m)));
            let mut order: Vec<(Vec<u8>, u64, Vec<Vec<i32>>)> = Vec::new();
            let mut index: HashMap<Vec<u8>, usize> = HashMap::new();
            let mut all_terms: std::collections::BTreeSet<Vec<u8>> = std::collections::BTreeSet::new();
            for (i, (leaf, docs)) in reader.leaves.iter().zip(matching).enumerate() {
                let doc_counts = DocCounts::load(leaf).map_err(internal)?;
                let mut add = |term: &[u8], d: i32, n: u64| {
                    let at = *index.entry(term.to_vec()).or_insert_with(|| {
                        order.push((term.to_vec(), 0, vec![Vec::new(); leaves]));
                        order.len() - 1
                    });
                    order[at].1 += n;
                    order[at].2[i].push(d);
                };
                match leaf_ordinals(i, leaf, &spec.field, types, r.text.as_ref())? {
                    Some((ords, terms)) => {
                        let accepted: Option<Vec<bool>> = filter.as_ref().map(|f| terms.iter().map(|t| f.accept(t)).collect());
                        let ok = |o: usize| accepted.as_ref().is_none_or(|a| a[o]);
                        for &d in docs {
                            let doc_ords = &ords[d as usize];
                            if doc_ords.is_empty() {
                                if let Some(m) = &missing {
                                    add(m, d, doc_counts.of(d));
                                }
                            }
                            for o in doc_ords {
                                if ok(*o as usize) {
                                    add(&terms[*o as usize], d, doc_counts.of(d));
                                }
                            }
                        }
                        all_terms.extend(terms.into_iter().enumerate().filter(|(o, _)| ok(*o)).map(|(_, t)| t));
                    }
                    None => {
                        if let Some(m) = &missing {
                            for &d in docs {
                                add(m, d, doc_counts.of(d));
                            }
                        }
                    }
                }
            }
            let value_count = all_terms.len();
            let entries = match prepared.mode {
                // DenseGlobalOrds: every global ordinal in order, those
                // without docs skipped unless min_doc_count is 0
                Mode::Dense => {
                    let mut by_term: HashMap<Vec<u8>, (u64, Vec<Vec<i32>>)> =
                        order.into_iter().map(|(t, c, d)| (t, (c, d))).collect();
                    all_terms
                        .into_iter()
                        .filter_map(|t| match by_term.remove(&t) {
                            Some((c, d)) => Some((t, c, d)),
                            None if s.min_doc_count == 0 => Some((t, 0, vec![Vec::new(); leaves])),
                            None => None,
                        })
                        .collect()
                }
                // RemapGlobalOrds.collectZeroDocEntriesIfNeeded: with
                // min_doc_count 0 the accepted global ordinals join the
                // bucket ords after the collected ones
                Mode::Remap if s.min_doc_count == 0 => {
                    for t in all_terms {
                        if !index.contains_key(&t) {
                            index.insert(t.clone(), order.len());
                            order.push((t, 0, vec![Vec::new(); leaves]));
                        }
                    }
                    order
                }
                _ => order,
            };
            let entries = entries.into_iter().map(|(t, c, d)| (SigKey::Bytes(t), c, d)).collect();
            (Keys::Bytes(format), entries, (prepared.mode == Mode::Dense).then_some(value_count))
        }
        Source::Long { format, nanos } => {
            let format = r.format.unwrap_or(format);
            let missing = match &s.missing {
                Some(v) => Some(missing::number(v, format)?.long),
                None => None,
            };
            let filter = match &s.include_exclude {
                Some(ie) => Some(include_exclude::long_filter(ie, &spec.name, |t| include_exclude::long_value(format, t))?),
                None => None,
            };
            let key = |v| if nanos { nanos_to_millis(v) } else { Ok(v) };
            let keyed = filtered(numeric_keys(reader, matching, &spec.field, key, missing)?, filter.as_ref());
            let mut order: Vec<(SigKey, u64, Vec<Vec<i32>>)> = Vec::new();
            let mut index: HashMap<i64, usize> = HashMap::new();
            for (i, pairs) in keyed.into_iter().enumerate() {
                for (d, k, n) in pairs {
                    let at = *index.entry(k).or_insert_with(|| {
                        order.push((SigKey::Long(k), 0, vec![Vec::new(); leaves]));
                        order.len() - 1
                    });
                    order[at].1 += n;
                    order[at].2[i].push(d);
                }
            }
            (Keys::Long(format), order, None)
        }
        _ => unreachable!("prepare refused the other sources"),
    };
    let buckets_in_ord = value_count.unwrap_or(entries.len());
    let size = buckets_in_ord.min(shard_size);
    // BucketSignificancePriorityQueue: by score alone
    let less = |a: &(f64, usize), b: &(f64, usize)| a.0 < b.0;
    let mut pq = PriorityQueue::new(less);
    let mut scored: Vec<(String, i64)> = Vec::with_capacity(entries.len());
    for (i, (key, count, _)) in entries.iter().enumerate() {
        let text = match (key, keys) {
            (SigKey::Bytes(t), Keys::Bytes(f)) => f.format(t)?,
            (SigKey::Long(v), Keys::Long(f)) => long_text(f, *v)?,
            _ => unreachable!("keys of the source's type"),
        };
        let doc_count = *count as i64;
        if doc_count < s.shard_min_doc_count {
            scored.push((text, 0));
            continue;
        }
        let superset_df = prepared.freq.get(&text).copied().unwrap_or(0);
        let score = s.heuristic.score(doc_count, subset_size, superset_df, prepared.superset_size)?;
        scored.push((text, superset_df));
        insert_with_overflow(&mut pq, size, (score, i), &less);
    }
    let mut top = vec![0usize; pq.len()];
    for slot in top.iter_mut().rev() {
        *slot = pq.pop().expect("a bucket").1;
    }
    let mut buckets = Vec::with_capacity(top.len());
    for i in top {
        let docs = std::mem::take(&mut entries[i].2);
        let subs = collect_level(reader, &docs, &spec.subs, &r.subs, types, None)?;
        let (key_text, superset_df) = std::mem::take(&mut scored[i]);
        buckets.push(SigBucket {
            key: entries[i].0.clone(),
            key_text,
            subset_df: entries[i].1 as i64,
            superset_df,
            subs,
        });
    }
    Ok(ShardAgg::Significant(Box::new(ShardSig {
        keys: Some(keys),
        subset_size,
        superset_size: prepared.superset_size,
        buckets,
    })))
}

// ----------------------------------------------------------------- reduce

/// AbstractPagedHashMap.DEFAULT_MAX_LOAD_FACTOR
const DEFAULT_MAX_LOAD_FACTOR: f32 = 0.6;

/// Long.highestOneBit
fn highest_one_bit(v: i64) -> i64 {
    match v {
        0 => 0,
        v if v < 0 => i64::MIN,
        v => 1 << (63 - v.leading_zeros()),
    }
}

/// ObjectObjectPagedHashMap<String, V> (with AbstractPagedHashMap): open
/// addressing over a power of two slots by String.hashCode, linear probing,
/// doubled when it holds its max load; iteration in slot order. Each slot
/// holds a key and the index of its value.
struct PagedMap {
    slots: Vec<Option<(String, usize)>>,
    mask: i64,
    size: i64,
    max_size: i64,
}

impl PagedMap {
    fn new(capacity: i64) -> PagedMap {
        let buckets = 1 + (capacity as f32 / DEFAULT_MAX_LOAD_FACTOR) as i64;
        let buckets = (highest_one_bit(buckets - 1) << 1).max(1);
        PagedMap { slots: vec![None; buckets as usize], mask: buckets - 1, size: 0, max_size: Self::max_size_for(buckets) }
    }

    fn max_size_for(buckets: i64) -> i64 {
        (buckets as f32 * DEFAULT_MAX_LOAD_FACTOR) as i64
    }

    fn slot(key: &str, mask: i64) -> i64 {
        core_codec_lucene::java_hash::string_hash_code(key) as i64 & mask
    }

    fn get(&self, key: &str) -> Option<usize> {
        let mut index = Self::slot(key, self.mask);
        loop {
            match &self.slots[index as usize] {
                None => return None,
                Some((k, v)) if k == key => return Some(*v),
                Some(_) => index = (index + 1) & self.mask,
            }
        }
    }

    /// put of a key not in the map
    fn put(&mut self, key: String, value: usize) {
        if self.size >= self.max_size {
            self.grow();
        }
        let mut index = Self::slot(&key, self.mask);
        while self.slots[index as usize].is_some() {
            index = (index + 1) & self.mask;
        }
        self.slots[index as usize] = Some((key, value));
        self.size += 1;
    }

    fn grow(&mut self) {
        let buckets = self.slots.len() as i64;
        let new_buckets = buckets << 1;
        self.slots.resize(new_buckets as usize, None);
        self.mask = new_buckets - 1;
        for i in 0..buckets {
            if self.slots[i as usize].is_some() {
                self.remove_and_add(i);
            }
        }
        for i in buckets..new_buckets {
            if self.slots[i as usize].is_some() {
                self.remove_and_add(i);
            } else {
                break;
            }
        }
        self.max_size = Self::max_size_for(new_buckets);
    }

    /// removeAndAdd: the slot's entry is taken out and put back from its
    /// key's slot
    fn remove_and_add(&mut self, index: i64) {
        let entry = self.slots[index as usize].take().expect("used");
        let mut i = Self::slot(&entry.0, self.mask);
        while self.slots[i as usize].is_some() {
            i = (i + 1) & self.mask;
        }
        self.slots[i as usize] = Some(entry);
    }

    /// The values in slot order
    fn values(&self) -> impl Iterator<Item = usize> + '_ {
        self.slots.iter().flatten().map(|(_, v)| *v)
    }
}

/// One key's buckets across the shards
struct Merged<'a> {
    key: SigKey,
    key_text: String,
    subset_df: i64,
    superset_df: i64,
    subs: Vec<&'a [ShardAgg]>,
}

/// InternalSignificantTerms' leader reducer: the shards that returned data
/// (an unmapped one cannot lead and is skipped), their sizes summed, each
/// bucket merged by its key as a string; then every merged bucket scored
/// with the global sizes and kept when it scores above 0 with min_doc_count
/// docs, the queue's best `size` given best first.
pub(super) fn reduce(spec: &AggSpec, s: &SigSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let shards: Vec<&ShardSig> = aggs
        .iter()
        .map(|a| match a {
            ShardAgg::Significant(x) => x.as_ref(),
            _ => unreachable!("a significant_terms aggregation's shard results"),
        })
        .collect();
    let mapped: Vec<&ShardSig> = shards.iter().copied().filter(|x| x.keys.is_some()).collect();
    let Some(leader) = mapped.first() else {
        // UnmappedSignificantTerms: its getType is SignificantStringTerms'
        return Ok(Reduced {
            name: spec.name.clone(),
            meta: None,
            ty: STRING_TERMS,
            body: Body::Multi(Multi { class: "UnmappedSignificantTerms", head: String::new(), keyed: false, histogram: None, buckets: Vec::new() }),
        });
    };
    let lead_keys = leader.keys.expect("mapped");
    let mut map = PagedMap::new(leader.buckets.len() as i64);
    let mut merged: Vec<Merged> = Vec::new();
    let (mut subset_size, mut superset_size) = (0i64, 0i64);
    for shard in &mapped {
        if !matches!(
            (lead_keys, shard.keys.expect("mapped")),
            (Keys::Bytes(_), Keys::Bytes(_)) | (Keys::Long(_), Keys::Long(_))
        ) {
            return Err(iae(format!(
                "Merging/Reducing the aggregations failed when computing the aggregation [{}] because the field you gave in \
                 the aggregation query existed as two different types in two different indices",
                spec.name
            )));
        }
        subset_size += shard.subset_size;
        superset_size += shard.superset_size;
        for b in &shard.buckets {
            let at = match map.get(&b.key_text) {
                Some(at) => at,
                None => {
                    merged.push(Merged {
                        key: b.key.clone(),
                        key_text: b.key_text.clone(),
                        subset_df: 0,
                        superset_df: 0,
                        subs: Vec::new(),
                    });
                    map.put(b.key_text.clone(), merged.len() - 1);
                    merged.len() - 1
                }
            };
            let m = &mut merged[at];
            m.subs.push(b.subs.as_slice());
            m.subset_df += b.subset_df;
            m.superset_df += b.superset_df;
        }
    }
    let size = (s.size as usize).min(merged.len());
    let less = |a: &(f64, usize), b: &(f64, usize)| a.0 < b.0;
    let mut pq = PriorityQueue::new(less);
    let mut scores = vec![0.0; merged.len()];
    for at in map.values() {
        let m = &merged[at];
        let score = s.heuristic.score(m.subset_df, subset_size, m.superset_df, superset_size)?;
        scores[at] = score;
        if score > 0.0 && m.subset_df >= s.min_doc_count {
            insert_with_overflow(&mut pq, size, (score, at), &less);
        }
    }
    let mut top = vec![0usize; pq.len()];
    for slot in top.iter_mut().rev() {
        *slot = pq.pop().expect("a bucket").1;
    }
    let (ty, class) = match lead_keys {
        Keys::Bytes(_) => (STRING_TERMS, "SignificantStringTerms"),
        Keys::Long(_) => (LONG_TERMS, "SignificantLongTerms"),
    };
    let mut buckets = Vec::with_capacity(top.len());
    for at in top {
        let m = &merged[at];
        let (key, mut fields) = match (&m.key, lead_keys) {
            (SigKey::Long(v), Keys::Long(format)) => {
                let shown = match format {
                    Format::Raw => String::new(),
                    // DocValueFormat.BOOLEAN.format gives a Boolean
                    Format::Boolean => format!(r#","key_as_string":{}"#, m.key_text),
                    _ => format!(r#","key_as_string":{}"#, string(&m.key_text)),
                };
                (BucketKey::Long(*v), format!(r#""key":{v}{shown}"#))
            }
            _ => (BucketKey::Text(m.key_text.clone()), format!(r#""key":{}"#, string(&m.key_text))),
        };
        fields.push_str(&format!(
            r#","doc_count":{},"score":{},"bg_count":{}"#,
            m.subset_df,
            json_double(scores[at]),
            m.superset_df
        ));
        let aggs = reduce_aggs(&spec.subs, &m.subs)?;
        buckets.push(Bucket { key_text: m.key_text.clone(), key, doc_count: m.subset_df as u64, fields, aggs });
    }
    Ok(Reduced {
        name: spec.name.clone(),
        meta: None,
        ty,
        body: Body::Multi(Multi {
            class,
            head: format!(r#""doc_count":{subset_size},"bg_count":{superset_size},"#),
            keyed: false,
            histogram: None,
            buckets,
        }),
    })
}

/// A double as XContentBuilder writes it: Infinity and NaN quoted
/// (QUOTE_NON_NUMERIC_NUMBERS)
fn json_double(v: f64) -> String {
    if v.is_finite() {
        java_double(v)
    } else {
        string(&java_double(v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heuristics_score_as_elasticsearch_does() {
        // probe: 4 of 8 docs matched, the term in 4 of them and 5 of all
        let jlh = Heuristic::Jlh.score(4, 4, 5, 8).unwrap();
        assert_eq!(java_double(jlh), "0.6000000000000001");
        assert_eq!(Heuristic::Percentage.score(4, 4, 5, 8).unwrap(), 0.8);
        let chi = Heuristic::ChiSquare { include_negatives: false, background_is_superset: true };
        assert_eq!(chi.score(4, 4, 5, 8).unwrap(), 4.8);
        let gnd = Heuristic::Gnd { background_is_superset: true };
        assert_eq!(java_double(gnd.score(4, 4, 5, 8).unwrap()), "0.7247503017084217");
        let e = Heuristic::Jlh.score(5, 4, 5, 8).unwrap_err();
        assert_eq!(e.reason, "subsetFreq > subsetSize, in JLHScore");
        let e = chi.score(2, 4, 1, 8).unwrap_err();
        assert!(e.reason.starts_with("subsetFreq > supersetFreq, does your background filter"));
        assert!(e.reason.ends_with("false\n"));
    }

    #[test]
    fn paged_map_iterates_in_slot_order() {
        // capacity 0: one slot, grown before the first put
        let mut m = PagedMap::new(0);
        assert_eq!((m.slots.len(), m.max_size), (1, 0));
        for (i, k) in ["t1", "u1", "t2", "x"].iter().enumerate() {
            m.put(k.to_string(), i);
        }
        assert_eq!(m.slots.len(), 8);
        for (i, k) in ["t1", "u1", "t2", "x"].iter().enumerate() {
            assert_eq!(m.get(k), Some(i));
        }
        assert_eq!(m.values().count(), 4);
        assert_eq!(highest_one_bit(5), 4);
        assert_eq!(highest_one_bit(0), 0);
    }

    #[test]
    fn unknown_fields_suggest_heuristics() {
        let b: Map<String, Value> = serde_json::from_str(r#"{"field":"f","jlp":{}}"#).unwrap();
        let e = parse("s", &b).err().unwrap();
        assert_eq!(e.reason, "[significant_terms] unknown field [jlp] did you mean [jlh]?");
        assert_eq!(e.caused_by, vec![("named_object_not_found_exception", "unknown field [jlp]".to_string())]);
        let b: Map<String, Value> = serde_json::from_str(r#"{"field":"f","jlh":1}"#).unwrap();
        assert_eq!(parse("s", &b).err().unwrap().reason, "[jlh] Expected START_OBJECT but was: END_OBJECT");
        let b: Map<String, Value> = serde_json::from_str(r#"{"field":"f","gnd":{"include_negatives":true}}"#).unwrap();
        assert_eq!(parse("s", &b).err().unwrap().reason, "[gnd] unknown field [include_negatives]");
    }
}
