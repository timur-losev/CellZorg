// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/query/functionscore/FunctionScoreQueryBuilder.java (fromXContent,
//     parseFiltersAndFunctions, doToQuery, FilterFunctionBuilder)
//   index/query/functionscore/{ScoreFunctionBuilder,WeightBuilder,
//     RandomScoreFunctionBuilder,FieldValueFactorFunctionBuilder,
//     ScriptScoreFunctionBuilder}.java
//   index/query/functionscore/{DecayFunctionBuilder,DecayFunctionParser,
//     GaussDecayFunctionBuilder,LinearDecayFunctionBuilder,
//     ExponentialDecayFunctionBuilder}.java
//   common/lucene/search/function/{FunctionScoreQuery,CombineFunction,
//     ScoreFunction,WeightFactorFunction,FieldValueFactorFunction,
//     RandomScoreFunction,ScriptScoreFunction,MinScoreScorer}.java (scoring;
//     CustomBoostFactorWeight.explain, explainScore, CombineFunction.explain)
//   search/MultiValueMode.java (fromString, pick of sorted doubles)
//   index/fielddata/FieldData.java (toString: a numeric field's values as
//     sorted strings)
//   index/mapper/UnsearchableFieldType.java (fielddataBuilder)
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/ScaledFloatFieldMapper.java
//     (ScaledFloatLeafFieldData: the scaled longs as doubles)
//
// The function_score query. The builder parses the query, the functions
// (each with its filter, weight and name) and the modes; on the shard each
// function is built against the mapping (the field data it reads, a decay
// function's origin, scale and offset parsed for the field's type), and the
// query is the wrapped query's matches scored again:
//
// - each function scores a document its filter matches (all of them
//   without a filter): a weight alone, a random number from a hash of a
//   field's first value (or of the document), a field's first value
//   through a modifier, a decay of the distance between the field's
//   values and an origin, or a score script's result (script_score.rs),
//   given the query's score; a weight multiplies the function's score;
// - the score mode combines the scores of the functions that matched
//   (first, multiply, sum, avg by the weights, min, max; 1 when none
//   matched), the boost mode combines that with the query's score, the
//   function's part capped at max_boost; a negative or NaN result fails
//   the search;
// - min_score drops the documents scoring below it.
//
// One function without a filter is scored alone (the score mode does not
// apply). A filter or function named with `_name` is also a named query
// scoring the function's score.
//
// Not served (refused, not ignored): what script_score.rs refuses of a
// script, decay functions on geo_point and date_nanos fields or without a date
// origin (now), functions reading fields of types other than the numeric,
// date, boolean and (for random_score) keyword ones, a random_score field
// that is not mapped in an index with mappings.
//
// JVM artifacts not carried over: the leaf functions' per-document
// iterators over doc values are each leaf's values read once into
// vectors; the function query's two-phase min-score iterator is a filter
// over the leaf's scored matches.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use core_codec_lucene::explain::Explanation;
use core_codec_lucene::half_float::sortable_short_to_half_float;
use core_codec_lucene::reader::{BoxErr, SegmentHandle};
use core_codec_lucene::search::{Query, ScoreFunction as EngineFunction, ScoreFunctionRef};
use core_codec_lucene::segment_writer::{sortable_int_to_float, sortable_long_to_double};
use core_codec_lucene::term_collector::QueryTerm;
use es_data::java_fmt::java_double;
use es_index::errors::EsException;
use serde_json::Value;

use crate::dsl::{err, unsupported, Cx, DslError, FieldKind, FieldTypes};
use crate::number_query::NumberType;
use crate::script_term_stats::TermLeaf;

const NAME: &str = "function_score";

/// The score functions SearchModule registers (registerScoreFunctions)
const SCORE_FUNCTIONS: &[&str] = &["script_score", "gauss", "linear", "exp", "random_score", "field_value_factor"];

/// MISPLACED_FUNCTION_MESSAGE_PREFIX
const MISPLACED: &str = "you can either define [functions] array or a single function, not both. ";

/// FunctionScoreQuery.ScoreMode
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScoreMode {
    First,
    Avg,
    Max,
    Sum,
    Min,
    Multiply,
}

impl ScoreMode {
    /// ScoreMode.toString lower-cased, as the explanation prints it
    fn text(self) -> &'static str {
        match self {
            ScoreMode::First => "first",
            ScoreMode::Avg => "avg",
            ScoreMode::Max => "max",
            ScoreMode::Sum => "sum",
            ScoreMode::Min => "min",
            ScoreMode::Multiply => "multiply",
        }
    }

    /// ScoreMode.fromString: valueOf of the upper-cased text
    fn from_text(text: &str) -> Result<ScoreMode, DslError> {
        let upper = text.to_uppercase();
        Ok(match upper.as_str() {
            "FIRST" => ScoreMode::First,
            "AVG" => ScoreMode::Avg,
            "MAX" => ScoreMode::Max,
            "SUM" => ScoreMode::Sum,
            "MIN" => ScoreMode::Min,
            "MULTIPLY" => ScoreMode::Multiply,
            _ => {
                return Err(err(
                    "illegal_argument_exception",
                    format!("No enum constant org.elasticsearch.common.lucene.search.function.FunctionScoreQuery.ScoreMode.{upper}"),
                ))
            }
        })
    }
}

/// CombineFunction (the boost mode)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Combine {
    Multiply,
    Replace,
    Sum,
    Avg,
    Min,
    Max,
}

impl Combine {
    /// CombineFunction.fromString
    fn from_text(text: &str) -> Result<Combine, DslError> {
        let upper = text.to_uppercase();
        Ok(match upper.as_str() {
            "MULTIPLY" => Combine::Multiply,
            "REPLACE" => Combine::Replace,
            "SUM" => Combine::Sum,
            "AVG" => Combine::Avg,
            "MIN" => Combine::Min,
            "MAX" => Combine::Max,
            _ => {
                return Err(err(
                    "illegal_argument_exception",
                    format!("No enum constant org.elasticsearch.common.lucene.search.function.CombineFunction.{upper}"),
                ))
            }
        })
    }

    /// CombineFunction.explain: the query's and the function's
    /// explanations combined, the function's capped at max_boost
    fn explain(self, query: Explanation, func: Explanation, max_boost: f32) -> Explanation {
        let (q, f) = (query.value.float_value(), func.value.float_value());
        let capped = java_min(f as f64, max_boost as f64) as f32;
        let min_of = Explanation::float(capped, "min of:", vec![func, Explanation::float(max_boost, "maxBoost", vec![])]);
        match self {
            Combine::Multiply => Explanation::float(q * capped, "function score, product of:", vec![query, min_of]),
            Combine::Replace => min_of,
            Combine::Sum => Explanation::float(capped + q, "sum of", vec![query, min_of]),
            Combine::Avg => Explanation::float(((capped + q) as f64 / 2.0) as f32, "avg of", vec![query, min_of]),
            Combine::Min => Explanation::float(java_min(capped as f64, q as f64) as f32, "min of", vec![query, min_of]),
            Combine::Max => Explanation::float(java_max(capped as f64, q as f64) as f32, "max of:", vec![query, min_of]),
        }
    }

    /// CombineFunction.combine
    fn combine(self, query_score: f64, func_score: f64, max_boost: f64) -> f32 {
        let capped = java_min(func_score, max_boost);
        (match self {
            Combine::Multiply => query_score * capped,
            Combine::Replace => capped,
            Combine::Sum => query_score + capped,
            Combine::Avg => (capped + query_score) / 2.0,
            Combine::Min => java_min(query_score, capped),
            Combine::Max => java_max(query_score, capped),
        }) as f32
    }
}

/// Math.min: NaN when either is, -0.0 below 0.0
fn java_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() { a } else { b }
    } else if a <= b {
        a
    } else {
        b
    }
}

/// Math.max: NaN when either is, 0.0 above -0.0
fn java_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() { b } else { a }
    } else if a >= b {
        a
    } else {
        b
    }
}

/// FieldValueFactorFunction.Modifier
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Modifier {
    None,
    Log,
    Log1p,
    Log2p,
    Ln,
    Ln1p,
    Ln2p,
    Square,
    Sqrt,
    Reciprocal,
}

impl Modifier {
    fn from_text(text: &str) -> Result<Modifier, DslError> {
        let upper = text.to_uppercase();
        Ok(match upper.as_str() {
            "NONE" => Modifier::None,
            "LOG" => Modifier::Log,
            "LOG1P" => Modifier::Log1p,
            "LOG2P" => Modifier::Log2p,
            "LN" => Modifier::Ln,
            "LN1P" => Modifier::Ln1p,
            "LN2P" => Modifier::Ln2p,
            "SQUARE" => Modifier::Square,
            "SQRT" => Modifier::Sqrt,
            "RECIPROCAL" => Modifier::Reciprocal,
            _ => {
                return Err(err(
                    "illegal_argument_exception",
                    format!("No enum constant org.elasticsearch.common.lucene.search.function.FieldValueFactorFunction.Modifier.{upper}"),
                ))
            }
        })
    }

    /// Modifier.toString: the name lower-cased
    fn text(self) -> &'static str {
        match self {
            Modifier::None => "none",
            Modifier::Log => "log",
            Modifier::Log1p => "log1p",
            Modifier::Log2p => "log2p",
            Modifier::Ln => "ln",
            Modifier::Ln1p => "ln1p",
            Modifier::Ln2p => "ln2p",
            Modifier::Square => "square",
            Modifier::Sqrt => "sqrt",
            Modifier::Reciprocal => "reciprocal",
        }
    }

    fn apply(self, n: f64) -> f64 {
        match self {
            Modifier::None => n,
            Modifier::Log => n.log10(),
            Modifier::Log1p => (n + 1.0).log10(),
            Modifier::Log2p => (n + 2.0).log10(),
            Modifier::Ln => n.ln(),
            Modifier::Ln1p => n.ln_1p(),
            Modifier::Ln2p => (n + 1.0).ln_1p(),
            Modifier::Square => n.powi(2),
            Modifier::Sqrt => n.sqrt(),
            Modifier::Reciprocal => 1.0 / n,
        }
    }
}

/// MultiValueMode, as a decay function picks among a document's sorted
/// distances
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MultiValueMode {
    Sum,
    Avg,
    Median,
    Min,
    Max,
}

impl MultiValueMode {
    /// MultiValueMode.name()
    fn name(self) -> &'static str {
        match self {
            MultiValueMode::Sum => "SUM",
            MultiValueMode::Avg => "AVG",
            MultiValueMode::Median => "MEDIAN",
            MultiValueMode::Min => "MIN",
            MultiValueMode::Max => "MAX",
        }
    }

    /// MultiValueMode.fromString
    pub(crate) fn from_text(text: &str) -> Result<MultiValueMode, DslError> {
        Ok(match text.to_uppercase().as_str() {
            "SUM" => MultiValueMode::Sum,
            "AVG" => MultiValueMode::Avg,
            "MEDIAN" => MultiValueMode::Median,
            "MIN" => MultiValueMode::Min,
            "MAX" => MultiValueMode::Max,
            _ => return Err(err("illegal_argument_exception", format!("Illegal sort mode: {text}"))),
        })
    }

    /// pick(SortedNumericDoubleValues) over a document's sorted values
    pub(crate) fn pick(self, values: &[f64]) -> f64 {
        let count = values.len();
        // the totals start from 0.0, as Java's do
        let total = || values.iter().fold(0.0, |t, v| t + v);
        match self {
            MultiValueMode::Sum => total(),
            MultiValueMode::Avg => total() / count as f64,
            MultiValueMode::Median => {
                let skip = (count - 1) / 2;
                if count % 2 == 0 {
                    (values[skip] + values[skip + 1]) / 2.0
                } else {
                    values[skip]
                }
            }
            MultiValueMode::Min => values[0],
            MultiValueMode::Max => values[count - 1],
        }
    }
}

/// DecayFunction: the gauss, linear and exp curves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Curve {
    Gauss,
    Linear,
    Exp,
}

impl Curve {
    /// processScale: the user's scale and decay as the curve uses them
    fn process_scale(self, scale: f64, decay: f64) -> f64 {
        match self {
            Curve::Gauss => 0.5 * scale.powf(2.0) / decay.ln(),
            Curve::Linear => scale / (1.0 - decay),
            Curve::Exp => decay.ln() / scale,
        }
    }

    fn evaluate(self, value: f64, scale: f64) -> f64 {
        match self {
            Curve::Gauss => (0.5 * value.powf(2.0) / scale).exp(),
            Curve::Linear => java_max(0.0, (scale - value) / scale),
            Curve::Exp => (scale * value).exp(),
        }
    }

    /// DecayFunction.explainFunction: the curve over the distance's text
    fn explain(self, distance_text: &str, value: f64, scale: f64) -> Explanation {
        let (scale_text, negated) = (java_double(scale), java_double(-1.0 * scale));
        let desc = match self {
            Curve::Gauss => format!("exp(-0.5*pow({distance_text},2.0)/{negated})"),
            Curve::Linear => format!("max(0.0, (({scale_text} - {distance_text})/{scale_text})"),
            Curve::Exp => format!("exp(- {distance_text} * {negated})"),
        };
        Explanation::float(self.evaluate(value, scale) as f32, desc, vec![])
    }

    fn name(self) -> &'static str {
        match self {
            Curve::Gauss => "gauss",
            Curve::Linear => "linear",
            Curve::Exp => "exp",
        }
    }
}

/// A parsed score function (a ScoreFunctionBuilder), before the shard
/// builds it.
#[derive(Debug, Clone)]
enum FunctionSpec {
    /// WeightBuilder: no function of its own
    Weight,
    Random { seed: Option<i32>, field: Option<String> },
    FieldValueFactor { field: String, factor: f32, modifier: Modifier, missing: Option<f64> },
    Decay { curve: Curve, field: String, params: serde_json::Map<String, Value>, mode: MultiValueMode },
    /// ScriptScoreFunctionBuilder
    Script(crate::script::Script),
}

impl FunctionSpec {
    /// ScoreFunctionBuilder.getName
    fn name(&self) -> &'static str {
        match self {
            FunctionSpec::Weight => "weight",
            FunctionSpec::Random { .. } => "random_score",
            FunctionSpec::FieldValueFactor { .. } => "field_value_factor",
            FunctionSpec::Decay { curve, .. } => curve.name(),
            FunctionSpec::Script(_) => "script_score",
        }
    }
}

/// FilterFunctionBuilder: a function, its filter (None: match_all) and
/// name, and its weight.
struct FilterFunction {
    filter: Option<Query>,
    /// the filter is a match_all query (MatchAllQueryBuilder.NAME)
    match_all_filter: bool,
    /// the name the filter is known by: the entry's `_name`, else the
    /// filter's own
    name: Option<String>,
    function: FunctionSpec,
    weight: Option<f32>,
}

/// The numeric values a function reads, by how the field keeps them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NumericData {
    Long,
    Double,
    Float,
    HalfFloat,
    /// a scaled_float field: the scaled long times the inverse of the
    /// scaling factor (its bits)
    Scaled(u64),
    /// a date_nanos field: its values in milliseconds
    /// (NanoSecondFieldData.getLongValues)
    NanosAsMillis,
}

impl NumericData {
    /// The field data of a field a function reads as numbers
    /// (IndexNumericFieldData), None for a type not served.
    pub(crate) fn of(kind: FieldKind, field: &str) -> Option<NumericData> {
        if field == "_seq_no" {
            return Some(NumericData::Long);
        }
        Some(match kind {
            FieldKind::Number(NumberType::Double) => NumericData::Double,
            FieldKind::Number(NumberType::Float) => NumericData::Float,
            FieldKind::Number(NumberType::HalfFloat) => NumericData::HalfFloat,
            FieldKind::Number(NumberType::ScaledFloat(bits)) => NumericData::Scaled((1.0 / f64::from_bits(bits)).to_bits()),
            FieldKind::Number(_) | FieldKind::Boolean => NumericData::Long,
            FieldKind::Date(_, es_data::date::Resolution::Milliseconds) => NumericData::Long,
            FieldKind::Date(_, es_data::date::Resolution::Nanoseconds) => NumericData::NanosAsMillis,
            _ => return None,
        })
    }

    /// Each document's values as doubles (getDoubleValues), sorted.
    pub(crate) fn doubles(self, seg: &SegmentHandle, field: &str) -> Result<Vec<Vec<f64>>, BoxErr> {
        let Some(per_doc) = seg.numeric_dv_by_doc(field)? else {
            return Ok(vec![Vec::new(); seg.max_doc as usize]);
        };
        per_doc
            .into_iter()
            .map(|values| values.into_iter().map(|v| self.double(v)).collect::<Result<Vec<f64>, BoxErr>>())
            .collect()
    }

    fn double(self, v: i64) -> Result<f64, BoxErr> {
        Ok(match self {
            NumericData::Long => v as f64,
            NumericData::Double => sortable_long_to_double(v),
            NumericData::Float => sortable_int_to_float(v as i32) as f64,
            NumericData::HalfFloat => sortable_short_to_half_float(v as i16) as f64,
            NumericData::Scaled(inverse) => v as f64 * f64::from_bits(inverse),
            NumericData::NanosAsMillis => {
                es_data::date::nanos_to_millis(v).map_err(|m| Box::new(EsException::illegal_argument(m)) as BoxErr)? as f64
            }
        })
    }

    /// FieldData.toString of the values: each as Long.toString or
    /// Double.toString, sorted as bytes.
    fn strings(self, seg: &SegmentHandle, field: &str) -> Result<Vec<Option<Vec<u8>>>, BoxErr> {
        let Some(per_doc) = seg.numeric_dv_by_doc(field)? else {
            return Ok(vec![None; seg.max_doc as usize]);
        };
        let mut out = Vec::with_capacity(per_doc.len());
        for values in per_doc {
            let mut texts = Vec::with_capacity(values.len());
            for v in values {
                texts.push(match self {
                    NumericData::Long => v.to_string(),
                    NumericData::NanosAsMillis => (self.double(v)? as i64).to_string(),
                    _ => es_data::java_fmt::java_double(self.double(v)?),
                });
            }
            texts.sort_unstable();
            out.push(texts.into_iter().next().map(String::into_bytes));
        }
        Ok(out)
    }
}

/// What random_score hashes.
#[derive(Debug, Clone, PartialEq)]
enum RandomSource {
    /// the document (its docID in the shard)
    Doc,
    /// a numeric field's values as strings
    Numeric { field: String, data: NumericData },
    /// a keyword field's terms (ordinal doc values)
    Terms { field: String },
}

/// A score function as the shard built it (ScoreFunction).
#[derive(Debug, Clone, PartialEq)]
enum Function {
    /// WeightFactorFunction's SCORE_ONE
    One,
    /// the salt is set for the shard that runs the query
    Random { seed: i32, salt: i32, source: RandomSource },
    FieldValueFactor { field: String, factor: f32, modifier: Modifier, missing: Option<f64>, data: Option<NumericData> },
    Decay { curve: Curve, field: String, origin: f64, scale: f64, offset: f64, mode: MultiValueMode, data: NumericData },
    /// ScriptScoreFunction
    Script(crate::script_score::ScoreScript),
}

/// One function of the query: what it scores, its weight
/// (WeightFactorFunction) and the index of its filter among the query's
/// filters (FilterScoreFunction).
#[derive(Debug, Clone, PartialEq)]
struct Scored {
    function: Function,
    weight: Option<f32>,
    filter: Option<usize>,
}

impl Scored {
    /// ScoreFunction.getWeight
    fn weight(&self) -> f32 {
        self.weight.unwrap_or(1.0)
    }
}

/// FunctionScoreQuery: its functions and filters, the modes, max_boost and
/// min_score.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FunctionScore {
    functions: Vec<Scored>,
    filters: Vec<Query>,
    score_mode: ScoreMode,
    combine: Combine,
    max_boost: f32,
    min_score: Option<f32>,
}

/// A leaf's view of one function's field data.
enum LeafValues<'a> {
    None,
    Doubles(Vec<Vec<f64>>),
    Strings(Vec<Option<Vec<u8>>>),
    /// a script function's instance for the leaf
    Script(crate::script_score::LeafScript<'a>),
}

impl FunctionScore {
    /// The fields whose values the functions read (field_value_factor
    /// and the decay functions).
    pub(crate) fn value_fields(&self) -> Vec<&str> {
        self.functions
            .iter()
            .filter_map(|f| match &f.function {
                Function::FieldValueFactor { field, .. } | Function::Decay { field, .. } => Some(field.as_str()),
                _ => None,
            })
            .collect()
    }

    /// One function's score of a document (LeafScoreFunction.score), its
    /// weight multiplied in.
    fn score(&self, f: &Scored, values: &LeafValues, doc: i32, sub_score: f32) -> Result<f64, BoxErr> {
        let raw = self.raw_score(f, values, doc, sub_score)?;
        Ok(match f.weight {
            Some(w) => raw * w as f64,
            None => raw,
        })
    }

    /// One function's score of a document without its weight.
    fn raw_score(&self, f: &Scored, values: &LeafValues, doc: i32, sub_score: f32) -> Result<f64, BoxErr> {
        Ok(match &f.function {
            Function::One => 1.0,
            Function::Random { salt, source, seed } => {
                let salted = core_codec_lucene::bit_mixer::mix32(*seed ^ *salt);
                let hash = match (source, values) {
                    (RandomSource::Doc, _) => core_codec_lucene::bit_mixer::mix32(doc ^ salted),
                    (_, LeafValues::Strings(per_doc)) => match per_doc.get(doc as usize).and_then(Option::as_ref) {
                        Some(bytes) => core_codec_lucene::string_helper::murmurhash3_x86_32(bytes, salted),
                        // field has no value
                        None => salted,
                    },
                    _ => salted,
                };
                ((hash & 0x00FF_FFFF) as f32 / (1 << 24) as f32) as f64
            }
            Function::FieldValueFactor { field, factor, modifier, missing, .. } => {
                let first = match values {
                    LeafValues::Doubles(per_doc) => per_doc.get(doc as usize).and_then(|v| v.first().copied()),
                    _ => None,
                };
                let value = match (first, missing) {
                    (Some(v), _) => v,
                    (None, Some(m)) => *m,
                    (None, None) => {
                        return Err(Box::new(EsException::illegal_argument(format!("Missing value for field [{field}]"))))
                    }
                };
                let result = modifier.apply(value * *factor as f64);
                if result < 0.0 {
                    let mut message = format!(
                        "field value function must not produce negative scores, but got: [{}] for field value: [{}]",
                        es_data::java_fmt::java_double(result),
                        es_data::java_fmt::java_double(value)
                    );
                    match modifier {
                        Modifier::Ln => message += "; consider using ln1p or ln2p instead of ln to avoid negative scores",
                        Modifier::Log => message += "; consider using log1p or log2p instead of log to avoid negative scores",
                        _ => {}
                    }
                    return Err(Box::new(EsException::illegal_argument(message)));
                }
                result
            }
            Function::Decay { curve, scale, .. } => curve.evaluate(decay_distance(&f.function, values, doc), *scale),
            Function::Script(_) => {
                let LeafValues::Script(script) = values else { unreachable!("a script function's leaf") };
                let result = script.execute(doc, sub_score)?;
                if result < 0.0 {
                    return Err(Box::new(EsException::illegal_argument(format!(
                        "script score function must not produce negative scores, but got: [{}]",
                        es_data::java_fmt::java_double(result)
                    ))));
                }
                result
            }
        })
    }

    /// One function's explanation of its score of a document
    /// (LeafScoreFunction.explainScore), a weight's product around it
    /// (WeightFactorFunction).
    fn explain_function(&self, f: &Scored, values: &LeafValues, doc: i32, sub: &Explanation) -> Result<Explanation, BoxErr> {
        let raw = self.raw_score(f, values, doc, sub.value.float_value())? as f32;
        let explanation = match &f.function {
            Function::One => Explanation::float(1.0, "constant score 1.0 - no function provided", vec![]),
            Function::Random { seed, source, .. } => {
                let field = match source {
                    RandomSource::Doc => "null",
                    RandomSource::Numeric { field, .. } | RandomSource::Terms { field } => field.as_str(),
                };
                Explanation::float(raw, format!("random score function (seed: {seed}, field: {field})"), vec![])
            }
            Function::FieldValueFactor { field, factor, modifier, missing, .. } => {
                let missing = missing.map(|m| format!("?:{}", java_double(m))).unwrap_or_default();
                let desc = format!(
                    "field value function: {}(doc['{field}'].value{missing} * factor={})",
                    modifier.text(),
                    es_data::java_fmt::java_float(*factor)
                );
                Explanation::float(raw, desc, vec![])
            }
            Function::Decay { curve, field, origin, scale, offset, mode, .. } => {
                // NumericFieldDataScoreFunction.getDistanceString
                let doc_values = match values {
                    LeafValues::Doubles(per_doc) => per_doc.get(doc as usize).map(Vec::as_slice).unwrap_or_default(),
                    _ => &[],
                };
                let mut text = format!("{}[", mode.name());
                if doc_values.is_empty() {
                    text.push_str("0.0");
                }
                let (origin, offset) = (java_double(*origin), java_double(*offset));
                let parts: Vec<String> = doc_values
                    .iter()
                    .map(|v| format!("Math.max(Math.abs({}(=doc value) - {origin}(=origin))) - {offset}(=offset), 0)", java_double(*v)))
                    .collect();
                text.push_str(&parts.join(", "));
                text.push(']');
                let distance = decay_distance(&f.function, values, doc);
                Explanation::float(raw, format!("Function for field {field}:"), vec![curve.explain(&text, distance, *scale)])
            }
            Function::Script(script) => {
                let desc = format!("script score function, computed with script:\"{}\"", script.display());
                Explanation::float(raw, desc, vec![Explanation::matched(sub.value, "_score: ", vec![sub.clone()])])
            }
        };
        Ok(match f.weight {
            Some(w) => Explanation::float(
                explanation.value.float_value() * w,
                "product of:",
                vec![explanation, Explanation::float(w, "weight", vec![])],
            ),
            None => explanation,
        })
    }

    /// FunctionFactorScorer.computeScore
    fn factor(&self, values: &[LeafValues], in_filter: &dyn Fn(usize, i32) -> bool, doc: i32, sub_score: f32) -> Result<f64, BoxErr> {
        let matching = |i: usize| match self.functions[i].filter {
            Some(f) => in_filter(f, doc),
            None => true,
        };
        let n = self.functions.len();
        let mut factor = 1.0f64;
        match self.score_mode {
            ScoreMode::First => {
                for i in 0..n {
                    if matching(i) {
                        factor = self.score(&self.functions[i], &values[i], doc, sub_score)?;
                        break;
                    }
                }
            }
            ScoreMode::Max => {
                let mut max = f64::NEG_INFINITY;
                for i in 0..n {
                    if matching(i) {
                        max = java_max(self.score(&self.functions[i], &values[i], doc, sub_score)?, max);
                    }
                }
                if max != f64::NEG_INFINITY {
                    factor = max;
                }
            }
            ScoreMode::Min => {
                let mut min = f64::INFINITY;
                for i in 0..n {
                    if matching(i) {
                        min = java_min(self.score(&self.functions[i], &values[i], doc, sub_score)?, min);
                    }
                }
                if min != f64::INFINITY {
                    factor = min;
                }
            }
            ScoreMode::Multiply => {
                for i in 0..n {
                    if matching(i) {
                        factor *= self.score(&self.functions[i], &values[i], doc, sub_score)?;
                    }
                }
            }
            ScoreMode::Sum | ScoreMode::Avg => {
                let mut total = 0.0f64;
                let mut weight_sum = 0.0f64;
                for i in 0..n {
                    if matching(i) {
                        total += self.score(&self.functions[i], &values[i], doc, sub_score)?;
                        weight_sum += self.functions[i].weight() as f64;
                    }
                }
                if weight_sum != 0.0 {
                    factor = total;
                    if self.score_mode == ScoreMode::Avg {
                        factor /= weight_sum;
                    }
                }
            }
        }
        Ok(factor)
    }

    fn leaf_values<'a>(&'a self, seg: &'a SegmentHandle, terms: &Rc<TermLeaf>) -> Result<Vec<LeafValues<'a>>, BoxErr> {
        self.functions
            .iter()
            .map(|f| {
                Ok(match &f.function {
                    Function::One => LeafValues::None,
                    Function::Random { source, .. } => match source {
                        RandomSource::Doc => LeafValues::None,
                        RandomSource::Numeric { field, data } => LeafValues::Strings(data.strings(seg, field)?),
                        RandomSource::Terms { field } => LeafValues::Strings(match seg.ordinal_dv_by_doc(field)? {
                            Some((ords, terms)) => ords
                                .into_iter()
                                .map(|o| o.first().map(|&ord| terms[ord as usize].clone()))
                                .collect(),
                            None => vec![None; seg.max_doc as usize],
                        }),
                    },
                    Function::FieldValueFactor { field, data, .. } => match data {
                        Some(d) => LeafValues::Doubles(d.doubles(seg, field)?),
                        // an unmapped field (FieldData.emptySortedNumericDoubles)
                        None => LeafValues::None,
                    },
                    Function::Decay { field, data, .. } => LeafValues::Doubles(data.doubles(seg, field)?),
                    // FunctionScoreQuery.createWeight gives the term
                    // statistics to the unfiltered script functions only: a
                    // filtered one (a FilterScoreFunction) that reads
                    // _termStats fails getLeafScoreFunction
                    Function::Script(script) if f.filter.is_some() && script.needs_term_stats() => {
                        let reason = "Cannot invoke \"java.util.function.BiFunction.apply(Object, Object)\" because \"this.termStatsFactory\" is null";
                        let npe = EsException { is_elasticsearch: false, ..EsException::new("null_pointer_exception", reason, 500) };
                        return Err(Box::new(npe) as BoxErr);
                    }
                    Function::Script(script) => LeafValues::Script(script.leaf_with_terms(seg, terms.clone())),
                })
            })
            .collect()
    }

    /// The function with each random_score function salted for the shard
    /// (RandomScoreFunctionBuilder.doToFunction: the index name's hash
    /// shifted left by 10, or'ed with the shard id), and each script's
    /// randomScore (ScoreScript._getIndex, _getShardId).
    fn salted(&self, salt: i32) -> FunctionScore {
        let mut out = self.clone();
        for f in &mut out.functions {
            match &mut f.function {
                Function::Random { salt: s, .. } => *s = salt,
                Function::Script(script) => *script = script.salted(salt),
                _ => {}
            }
        }
        out
    }
}

impl FunctionScore {
    /// FunctionScoreQuery.getMinScore() != null
    pub(crate) fn has_min_score(&self) -> bool {
        self.min_score.is_some()
    }
}

impl EngineFunction for FunctionScore {
    fn queries(&self) -> Vec<Query> {
        self.filters.clone()
    }

    /// FunctionScoreQuery.createWeight: the wrapped query is weighted
    /// without scores when the boost mode replaces its score and no
    /// function reads it
    /// createWeight without scores and without min_score: the wrapped
    /// query's weight
    fn unscored_is_wrapped(&self) -> bool {
        self.min_score.is_none()
    }

    fn sub_query_scores(&self) -> bool {
        self.combine != Combine::Replace
            || self.functions.iter().any(|f| matches!(&f.function, Function::Script(s) if s.needs_score()))
    }

    fn with_queries(&self, queries: Vec<Query>) -> ScoreFunctionRef {
        ScoreFunctionRef(Arc::new(FunctionScore { filters: queries, ..self.clone() }))
    }

    /// FunctionScoreQuery.createWeight: the wrapped query's terms are
    /// collected when an unfiltered script function reads _termStats
    fn needs_term_stats(&self) -> bool {
        self.functions.iter().any(|f| f.filter.is_none() && matches!(&f.function, Function::Script(s) if s.needs_term_stats()))
    }

    fn score_leaf(
        &self,
        seg: &mut SegmentHandle,
        matches: BTreeMap<i32, f32>,
        query_docs: Vec<Vec<i32>>,
        boost: f32,
    ) -> Result<BTreeMap<i32, f32>, BoxErr> {
        self.score_leaf_with_terms(seg, matches, query_docs, boost, &[])
    }

    fn score_leaf_with_terms(
        &self,
        seg: &mut SegmentHandle,
        matches: BTreeMap<i32, f32>,
        query_docs: Vec<Vec<i32>>,
        _boost: f32,
        terms: &[QueryTerm],
    ) -> Result<BTreeMap<i32, f32>, BoxErr> {
        let terms = Rc::new(TermLeaf::new(seg, terms)?);
        let seg: &SegmentHandle = seg;
        let values = self.leaf_values(seg, &terms)?;
        let in_filter = |f: usize, doc: i32| query_docs[f].binary_search(&doc).is_ok();
        let mut out = BTreeMap::new();
        for (doc, sub_score) in matches {
            let score = if self.functions.is_empty() {
                sub_score
            } else {
                let factor = self.factor(&values, &in_filter, doc, sub_score)?;
                let score = self.combine.combine(sub_score as f64, factor, self.max_boost as f64);
                if score < 0.0 || score.is_nan() {
                    return Err(Box::new(EsException::illegal_argument(format!(
                        "function score query returned an invalid score: {} for doc: {doc}; score must be a non-negative real number",
                        es_data::java_fmt::java_float(score)
                    ))));
                }
                score
            };
            // MinScoreScorer
            if self.min_score.is_none_or(|min| score >= min) {
                out.insert(doc, score);
            }
        }
        Ok(out)
    }

    /// CustomBoostFactorWeight.explain: the functions whose filters
    /// match the document, combined by the score mode (a single function
    /// without a filter alone), then with the query's score by the boost
    /// mode; below min_score, no match.
    fn explain_doc(
        &self,
        seg: &mut SegmentHandle,
        doc: i32,
        inner: Explanation,
        query_docs: Vec<Vec<i32>>,
        query_texts: Vec<String>,
        boost: f32,
    ) -> Result<Explanation, BoxErr> {
        self.explain_doc_with_terms(seg, doc, inner, query_docs, query_texts, boost, &[])
    }

    fn explain_doc_with_terms(
        &self,
        seg: &mut SegmentHandle,
        doc: i32,
        inner: Explanation,
        query_docs: Vec<Vec<i32>>,
        query_texts: Vec<String>,
        _boost: f32,
        terms: &[QueryTerm],
    ) -> Result<Explanation, BoxErr> {
        let terms = Rc::new(TermLeaf::new(seg, terms)?);
        let seg: &SegmentHandle = seg;
        let mut explanation = inner;
        if !self.functions.is_empty() {
            let values = self.leaf_values(seg, &terms)?;
            let in_filter = |f: usize, doc: i32| query_docs[f].binary_search(&doc).is_ok();
            let single = self.functions.len() == 1 && self.functions[0].filter.is_none();
            let mut explained = Vec::new();
            for (i, f) in self.functions.iter().enumerate() {
                if f.filter.is_some_and(|filter| !in_filter(filter, doc)) {
                    continue;
                }
                let e = self.explain_function(f, &values[i], doc, &explanation)?;
                // FilterScoreFunction
                explained.push(match f.filter {
                    Some(filter) => Explanation::float(
                        e.value.float_value(),
                        "function score, product of:",
                        vec![Explanation::float(1.0, format!("match filter: {}", query_texts[filter]), vec![]), e],
                    ),
                    None => e,
                });
            }
            let factor = if explained.is_empty() {
                Explanation::float(1.0, "No function matched", vec![])
            } else if single && explained.len() == 1 {
                explained.pop().expect("one explanation")
            } else {
                let score = self.factor(&values, &in_filter, doc, explanation.value.float_value())?;
                Explanation::float(score as f32, format!("function score, score mode [{}]", self.score_mode.text()), explained)
            };
            explanation = self.combine.explain(explanation, factor, self.max_boost);
        }
        if let Some(min) = self.min_score.filter(|m| *m > explanation.value.float_value()) {
            let desc = format!(
                "Score value is too low, expected at least {} but got {}",
                es_data::java_fmt::java_float(min),
                explanation.value.java_string()
            );
            explanation = Explanation::no_match(desc, vec![explanation]);
        }
        Ok(explanation)
    }

    /// FunctionScoreQuery.toString: the functions' own toString is not
    /// rendered (DIVERGENCES D-0076)
    fn query_string(&self, inner: &str) -> String {
        format!("function score ({inner}, functions: [{}])", "{}".repeat(self.functions.len()))
    }

    fn equals(&self, other: &dyn EngineFunction) -> bool {
        other.as_any().downcast_ref::<FunctionScore>().is_some_and(|o| o == self)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// A decay function's distance of a document: its values' distances to
/// the origin less the offset, picked by the mode;
/// FieldData.replaceMissing(..., 0): a document without values is at
/// distance 0.
fn decay_distance(function: &Function, values: &LeafValues, doc: i32) -> f64 {
    let Function::Decay { origin, offset, mode, .. } = function else { return 0.0 };
    match values {
        LeafValues::Doubles(per_doc) => match per_doc.get(doc as usize) {
            Some(v) if !v.is_empty() => {
                let mut distances: Vec<f64> = v.iter().map(|x| java_max(0.0, (x - origin).abs() - offset)).collect();
                distances.sort_by(f64::total_cmp);
                mode.pick(&distances)
            }
            _ => 0.0,
        },
        _ => 0.0,
    }
}

/// A query's random_score functions salted for the shard that runs it
/// (its index and shard id), wherever function_score queries sit in it.
pub(crate) fn salt_for_shard(q: &Query, index: &str, shard_id: i32) -> Query {
    salted(q, (core_codec_lucene::java_hash::string_hash_code(index) << 10) | shard_id)
}

fn salted(q: &Query, salt: i32) -> Query {
    let all = |clauses: &[Query]| clauses.iter().map(|c| salted(c, salt)).collect::<Vec<_>>();
    match q {
        Query::FunctionScore { query, function } => {
            let inner = salted(query, salt);
            let function = match function.0.as_any().downcast_ref::<FunctionScore>() {
                Some(fs) => {
                    let filters = all(&fs.filters);
                    ScoreFunctionRef(Arc::new(FunctionScore { filters, ..fs.salted(salt) }))
                }
                None => crate::script_score::salted_function(function, salt).unwrap_or_else(|| function.clone()),
            };
            Query::FunctionScore { query: Box::new(inner), function }
        }
        Query::Bool { must, should, must_not, filter, minimum_should_match } => Query::Bool {
            must: all(must),
            should: all(should),
            must_not: all(must_not),
            filter: all(filter),
            minimum_should_match: *minimum_should_match,
        },
        Query::ConstantScore(inner) => Query::ConstantScore(Box::new(salted(inner, salt))),
        Query::Boost { query, boost } => Query::Boost { query: Box::new(salted(query, salt)), boost: *boost },
        Query::DisMax { disjuncts, tie_breaker } => Query::DisMax { disjuncts: all(disjuncts), tie_breaker: *tie_breaker },
        Query::ToParentBlockJoin { child, parents, score_mode } => Query::ToParentBlockJoin {
            child: Box::new(salted(child, salt)),
            parents: parents.clone(),
            score_mode: *score_mode,
        },
        Query::ToChildBlockJoin { parent, parents } => {
            Query::ToChildBlockJoin { parent: Box::new(salted(parent, salt)), parents: parents.clone() }
        }
        other => other.clone(),
    }
}

/// Whether a query holds a random_score function or a score script
/// (salted per shard: a script's randomScore reads the shard).
pub(crate) fn has_random_score(q: &Query) -> bool {
    match q {
        Query::FunctionScore { query, function } => {
            has_random_score(query)
                || crate::script_score::salted_function(function, 0).is_some()
                || function.0.as_any().downcast_ref::<FunctionScore>().is_some_and(|fs| {
                    fs.functions.iter().any(|f| matches!(f.function, Function::Random { .. } | Function::Script(_)))
                        || fs.filters.iter().any(has_random_score)
                })
        }
        Query::Bool { must, should, must_not, filter, .. } => {
            must.iter().chain(should).chain(must_not).chain(filter).any(has_random_score)
        }
        Query::ConstantScore(inner) | Query::Boost { query: inner, .. } => has_random_score(inner),
        Query::DisMax { disjuncts, .. } => disjuncts.iter().any(has_random_score),
        Query::ToParentBlockJoin { child: inner, .. } | Query::ToChildBlockJoin { parent: inner, .. } => has_random_score(inner),
        _ => false,
    }
}

fn parsing(reason: impl Into<String>) -> DslError {
    err("parsing_exception", reason)
}

/// "failed to parse [function_score] query. [...]" of a misplaced function
fn misplaced(what: &str) -> DslError {
    parsing(format!("failed to parse [{NAME}] query. [{MISPLACED}{what}]"))
}

/// parser.text() of a value
fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(_) | Value::Bool(_) => Some(crate::json::value(v)),
        _ => None,
    }
}

fn text_of(what: &str, v: &Value) -> Result<String, DslError> {
    text(v).ok_or_else(|| unsupported(format!("[{NAME}] a [{what}] that is not a string, number or boolean is not supported yet")))
}

/// parser.floatValue()
fn float_value(what: &str, v: &Value) -> Result<f32, DslError> {
    match v {
        Value::Number(_) | Value::String(_) => crate::dsl::boost_value(what, v),
        _ => Err(unsupported(format!("[{NAME}] a [{what}] that is not a number is not supported yet"))),
    }
}

/// parser.doubleValue()
fn double_value(what: &str, v: &Value) -> Result<f64, DslError> {
    match v {
        Value::Number(n) => Ok(match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => i as f64,
            (_, Some(u)) => u as f64,
            _ => n.as_f64().unwrap_or(0.0),
        }),
        Value::String(s) => es_data::java_fmt::java_parse_double(s).map_err(crate::number_query::java_number_error),
        _ => Err(unsupported(format!("[{NAME}] a [{what}] that is not a number is not supported yet"))),
    }
}

/// ScoreFunctionBuilder.setWeight: checkWeight
fn check_weight(weight: f32) -> Result<f32, DslError> {
    if weight < 0.0 || (weight == 0.0 && weight.is_sign_negative()) {
        return Err(err("illegal_argument_exception", "[weight] cannot be negative for a filtering function"));
    }
    Ok(weight)
}

/// The XContent token name of a value (XContentParser.Token)
fn token_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "VALUE_NULL",
        Value::Bool(_) => "VALUE_BOOLEAN",
        Value::Number(_) => "VALUE_NUMBER",
        Value::String(_) => "VALUE_STRING",
        Value::Array(_) => "START_ARRAY",
        Value::Object(_) => "START_OBJECT",
    }
}

/// A filter (or the wrapped query) parsed and built; the inner hits of a
/// filter's nested queries are not the function_score's
/// (extractInnerHitBuilders reads its query only).
fn parse_filter(v: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<(Query, Option<(String, Query)>), DslError> {
    let outer_inner_hits = cx.take_inner_hits();
    let before = cx.named_len();
    let q = crate::dsl::parse_query_in(v, types, cx);
    cx.restore_inner_hits(outer_inner_hits);
    let q = q?;
    // the filter's own name: the entry its top level registered, last
    let own = cx.named_after(before).and_then(|list| list.last().filter(|(_, nq)| *nq == q).cloned());
    Ok((q, own))
}

/// parser.namedObject(ScoreFunctionBuilder.class, name, null)
fn parse_function(name: &str, v: &Value) -> Result<FunctionSpec, DslError> {
    let Value::Object(o) = v else { unreachable!("an object") };
    match name {
        // ScriptScoreFunctionBuilder.fromXContent
        "script_score" => {
            let mut script = None;
            for (k, v) in o {
                if k != "script" {
                    return Err(parsing(format!("script_score query does not support [{k}]")));
                }
                script = Some(crate::script::parse_script_json(v).map_err(|e| err(crate::script_score::leak_kind(&e.error_type), e.reason))?);
            }
            script.map(FunctionSpec::Script).ok_or_else(|| parsing("script_score requires 'script' field"))
        }
        "random_score" => {
            let mut seed = None;
            let mut field = None;
            for (k, v) in o {
                match v {
                    Value::Null => {}
                    Value::Object(_) | Value::Array(_) => {
                        return Err(unsupported(format!("[random_score] an object or array for [{k}] is not supported yet")))
                    }
                    _ if k == "seed" => {
                        seed = Some(match v {
                            Value::Number(n) => match n.as_i64() {
                                // NumberType.INT
                                Some(i) if i32::try_from(i).is_ok() => i as i32,
                                // NumberType.LONG: Long.hashCode
                                Some(l) => (l ^ ((l as u64) >> 32) as i64) as i32,
                                None => {
                                    return Err(parsing(format!(
                                        "random_score seed must be an int, long or string, not '{}'",
                                        token_name(v)
                                    )))
                                }
                            },
                            // String.hashCode
                            Value::String(s) => core_codec_lucene::java_hash::string_hash_code(s),
                            other => {
                                return Err(parsing(format!(
                                    "random_score seed must be an int/long or string, not '{}'",
                                    token_name(other)
                                )))
                            }
                        });
                    }
                    _ if k == "field" => field = text(v),
                    _ => return Err(parsing(format!("random_score query does not support [{k}]"))),
                }
            }
            Ok(FunctionSpec::Random { seed, field })
        }
        "field_value_factor" => {
            let mut field = None;
            let mut factor = 1.0f32;
            let mut modifier = Modifier::None;
            let mut missing = None;
            for (k, v) in o {
                match v {
                    Value::Null => {}
                    Value::Object(_) | Value::Array(_) if k == "factor" => {
                        return Err(parsing("[field_value_factor] field 'factor' does not support lists or objects"))
                    }
                    Value::Object(_) | Value::Array(_) => {
                        return Err(unsupported(format!("[field_value_factor] an object or array for [{k}] is not supported yet")))
                    }
                    _ => match k.as_str() {
                        "field" => field = text(v),
                        "factor" => factor = float_value("factor", v)?,
                        "modifier" => modifier = Modifier::from_text(&text_of("modifier", v)?)?,
                        "missing" => missing = Some(double_value("missing", v)?),
                        _ => return Err(parsing(format!("field_value_factor query does not support [{k}]"))),
                    },
                }
            }
            let Some(field) = field else {
                return Err(parsing("[field_value_factor] required field 'field' missing"));
            };
            Ok(FunctionSpec::FieldValueFactor { field, factor, modifier, missing })
        }
        "gauss" | "linear" | "exp" => {
            let curve = match name {
                "gauss" => Curve::Gauss,
                "linear" => Curve::Linear,
                _ => Curve::Exp,
            };
            // DecayFunctionParser.fromXContent: the last object names the
            // field
            let mut target: Option<(String, serde_json::Map<String, Value>)> = None;
            let mut mode = MultiValueMode::Min;
            for (k, v) in o {
                match v {
                    Value::Object(params) => target = Some((k.clone(), params.clone())),
                    _ if k == "multi_value_mode" => {
                        mode = MultiValueMode::from_text(&text(v).ok_or_else(|| {
                            unsupported("[function_score] a [multi_value_mode] that is not a string is not supported yet")
                        })?)?
                    }
                    _ => return Err(parsing("malformed score function score parameters.")),
                }
            }
            let Some((field, params)) = target else {
                return Err(parsing("malformed score function score parameters."));
            };
            Ok(FunctionSpec::Decay { curve, field, params, mode })
        }
        // NamedObjectNotFoundException, which parseInnerQueryBuilder
        // reports as an unknown function_score query, suggesting the
        // score functions' names like it
        _ => Err(DslError {
            caused_by: vec![("named_object_not_found_exception", format!("unknown field [{name}]"))],
            ..parsing(format!("unknown query [{NAME}]{}", crate::aliases::did_you_mean(NAME, SCORE_FUNCTIONS)))
        }),
    }
}

/// parseFiltersAndFunctions
fn parse_filters_and_functions(arr: &[Value], types: &FieldTypes, cx: &mut Cx) -> Result<Vec<FilterFunction>, DslError> {
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let Value::Object(o) = entry else {
            return Err(parsing(format!(
                "failed to parse [START_OBJECT]. malformed query, expected a [{}] while parsing functions but got a [{NAME}] instead",
                token_name(entry)
            )));
        };
        let mut filter: Option<(Query, Option<(String, Query)>)> = None;
        let mut match_all_filter = true;
        let mut function: Option<FunctionSpec> = None;
        let mut name: Option<String> = None;
        let mut weight: Option<f32> = None;
        for (k, v) in o {
            match v {
                Value::Null => {}
                Value::Object(_) if k == "filter" => {
                    match_all_filter = matches!(v, Value::Object(q) if q.len() == 1 && q.contains_key("match_all"));
                    filter = Some(parse_filter(v, types, cx)?);
                }
                Value::Object(_) => {
                    if let Some(f) = &function {
                        return Err(parsing(format!(
                            "failed to parse function_score functions. already found [{}], now encountering [{k}].",
                            f.name()
                        )));
                    }
                    function = Some(parse_function(k, v)?);
                }
                Value::Array(_) => {
                    return Err(unsupported(format!("[{NAME}] an array for [{k}] in a function is not supported yet")))
                }
                _ if k == "weight" => weight = Some(float_value("weight", v)?),
                _ if k == "_name" => name = text(v),
                _ => return Err(parsing(format!("failed to parse [{NAME}] query. field [{k}] is not supported"))),
            }
        }
        let weight = weight.map(check_weight).transpose()?;
        let function = match function {
            Some(f) => f,
            None if weight.is_some() => FunctionSpec::Weight,
            None => return Err(parsing(format!("failed to parse [{NAME}] query. an entry in functions list is missing a function."))),
        };
        let (filter, own_name) = match filter {
            Some((q, own)) => (Some(q), own),
            None => (None, None),
        };
        // FilterFunctionBuilder: the entry's name names its filter
        let name = match name {
            Some(n) => {
                if let Some((own, _)) = &own_name {
                    cx.forget_last_named(own);
                }
                Some(n)
            }
            None => own_name.map(|(n, _)| n),
        };
        out.push(FilterFunction { filter, match_all_filter, name, function, weight });
    }
    Ok(out)
}

/// FunctionScoreQueryBuilder.fromXContent, then doToQuery.
pub(crate) fn parse(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| parsing(format!("[{NAME}] query malformed, no start_object after query name")))?;
    let mut query: Option<Query> = None;
    let mut boost = 1.0f32;
    let mut query_name: Option<String> = None;
    let mut score_mode = ScoreMode::Multiply;
    let mut max_boost = f32::MAX;
    let mut min_score: Option<f32> = None;
    let mut combine: Option<Combine> = None;
    let mut functions_found = false;
    let mut single: Option<String> = None;
    let mut functions: Vec<FilterFunction> = Vec::new();
    for (k, v) in obj {
        match v {
            Value::Null => {}
            Value::Object(_) if k == "query" => query = Some(crate::dsl::parse_query_in(v, types, cx)?),
            Value::Object(_) => {
                if let Some(s) = &single {
                    return Err(parsing(format!(
                        "failed to parse [{NAME}] query. already found function [{s}], now encountering [{k}]. use [functions] array if you want to define several functions."
                    )));
                }
                if functions_found {
                    return Err(misplaced(&format!("already found [functions] array, now encountering [{k}].")));
                }
                single = Some(k.clone());
                let function = parse_function(k, v)?;
                functions.push(FilterFunction { filter: None, match_all_filter: true, name: None, function, weight: None });
            }
            Value::Array(a) if k == "functions" => {
                if let Some(s) = &single {
                    return Err(misplaced(&format!("already found [{s}], now encountering [functions].")));
                }
                functions_found = true;
                functions.extend(parse_filters_and_functions(a, types, cx)?);
            }
            Value::Array(_) => return Err(parsing(format!("failed to parse [{NAME}] query. array [{k}] is not supported"))),
            _ => match k.as_str() {
                "score_mode" => score_mode = ScoreMode::from_text(&text_of("score_mode", v)?)?,
                "boost_mode" => combine = Some(Combine::from_text(&text_of("boost_mode", v)?)?),
                "max_boost" => max_boost = float_value("max_boost", v)?,
                "boost" => boost = float_value("boost", v)?,
                "_name" => query_name = Some(crate::dsl::name_text(NAME, v)?),
                "min_score" => min_score = Some(float_value("min_score", v)?),
                _ => {
                    if let Some(s) = &single {
                        return Err(parsing(format!(
                            "failed to parse [{NAME}] query. already found function [{s}], now encountering [{k}]. use [functions] array if you want to define several functions."
                        )));
                    }
                    if functions_found {
                        return Err(misplaced(&format!("already found [functions] array, now encountering [{k}].")));
                    }
                    if k == "weight" {
                        let weight = check_weight(float_value("weight", v)?)?;
                        functions.push(FilterFunction {
                            filter: None,
                            match_all_filter: true,
                            name: None,
                            function: FunctionSpec::Weight,
                            weight: Some(weight),
                        });
                        single = Some(k.clone());
                    } else {
                        return Err(parsing(format!("failed to parse [{NAME}] query. field [{k}] is not supported")));
                    }
                }
            },
        }
    }
    crate::dsl::check_boost(NAME, body, boost)?;
    let query = query.unwrap_or(Query::MatchAll);
    let built = build(query, functions, score_mode, combine.unwrap_or(Combine::Multiply), max_boost, min_score, types, cx)?;
    crate::dsl::named(cx, NAME, query_name, Query::boosted(built, boost))
}

/// doToQuery
#[allow(clippy::too_many_arguments)]
fn build(
    query: Query,
    functions: Vec<FilterFunction>,
    score_mode: ScoreMode,
    combine: Combine,
    max_boost: f32,
    min_score: Option<f32>,
    types: &FieldTypes,
    cx: &mut Cx,
) -> Result<Query, DslError> {
    // parsed only (the field caps filter, a search body on the
    // coordinator): the functions are built on the shards
    let FieldTypes::Mapping(m) = types;
    if m.parse_only || m.coordinator {
        return Ok(query);
    }
    let mut filters: Vec<Query> = Vec::new();
    let mut scored: Vec<Scored> = Vec::new();
    for ff in functions {
        let function = to_function(&ff.function, types)?;
        let single = Scored { function: function.clone(), weight: ff.weight, filter: None };
        let filter_query = match (&ff.filter, ff.match_all_filter) {
            (Some(q), false) => Some(q.clone()),
            _ => None,
        };
        if let Some(name) = ff.name {
            // toNamedScoreQuery: the filter scored by the function alone
            let named_filter = filter_query.clone().unwrap_or(Query::MatchAll);
            let named_score = function_query(named_filter, vec![single.clone()], Vec::new(), ScoreMode::First, Combine::Replace, f32::MAX, None);
            crate::dsl::named(cx, NAME, Some(name), named_score)?;
        }
        match filter_query {
            Some(q) => {
                filters.push(q);
                scored.push(Scored { filter: Some(filters.len() - 1), ..single });
            }
            None => scored.push(single),
        }
    }
    // no function: the query's scores (MULTIPLY by nothing); one function
    // without a filter: scored alone (ScoreMode.FIRST)
    if scored.is_empty() {
        return Ok(function_query(query, Vec::new(), Vec::new(), ScoreMode::First, Combine::Multiply, max_boost, min_score));
    }
    let score_mode = if scored.len() == 1 && scored[0].filter.is_none() { ScoreMode::First } else { score_mode };
    Ok(function_query(query, scored, filters, score_mode, combine, max_boost, min_score))
}

fn function_query(
    query: Query,
    functions: Vec<Scored>,
    filters: Vec<Query>,
    score_mode: ScoreMode,
    combine: Combine,
    max_boost: f32,
    min_score: Option<f32>,
) -> Query {
    let function = FunctionScore { functions, filters, score_mode, combine, max_boost, min_score };
    Query::FunctionScore { query: Box::new(query), function: ScoreFunctionRef(Arc::new(function)) }
}

/// A failure SearchExecutionContext.toQuery wraps into a
/// query_shard_exception, keeping the Elasticsearch exception's type
fn wrapped(kind: &'static str, reason: String) -> DslError {
    DslError { to_query_cause: Some(kind), ..crate::multi_term::failed(reason) }
}

/// ScoreFunctionBuilder.toFunction against the shard's mapping.
fn to_function(spec: &FunctionSpec, types: &FieldTypes) -> Result<Function, DslError> {
    let FieldTypes::Mapping(m) = types;
    // RandomScoreFunctionBuilder.field: _seq_no is no default where the
    // index's sequence numbers are disabled
    if let FunctionSpec::Random { seed: Some(_), field: None } = spec {
        if m.seq_no_disabled {
            return Err(crate::dsl::to_query_failure(crate::dsl::err(
                "illegal_argument_exception",
                format!(
                    "random_score requires a [field] parameter when [index.disable_sequence_numbers] is [true] on index [[{}/{}]]",
                    m.index_name, m.index_uuid
                ),
            )));
        }
    }
    // UnsearchableFieldType.fielddataBuilder
    if let FunctionSpec::Random { seed: Some(_), field: Some(field) } | FunctionSpec::FieldValueFactor { field, .. } = spec {
        if let Some(e) = types.unsearchable(field) {
            return Err(crate::dsl::to_query_failure(e));
        }
    }
    Ok(match spec {
        FunctionSpec::Weight => Function::One,
        FunctionSpec::Random { seed, field } => {
            match seed {
                // DocID-based random score generation, seeded with now
                None => Function::Random { seed: now_seed(), salt: 0, source: RandomSource::Doc },
                Some(seed) => {
                    let field = field.clone().unwrap_or_else(|| "_seq_no".to_string());
                    let source = if field == "_seq_no" {
                        RandomSource::Numeric { field, data: NumericData::Long }
                    } else if !types.is_field_mapped(&field) {
                        if types.has_mappings() {
                            // context.index(): [name/uuid]
                            let crate::dsl::FieldTypes::Mapping(m) = types;
                            return Err(crate::dsl::to_query_failure(crate::dsl::err(
                                "illegal_argument_exception",
                                format!(
                                    "Field [{field}] is not mapped on [[{}/{}]] and cannot be used as a source of random numbers.",
                                    m.index_name, m.index_uuid
                                ),
                            )));
                        }
                        // no mappings: the index is empty anyway
                        RandomSource::Doc
                    } else {
                        let kind = types.kind(&field);
                        match (kind, types.mapped(&field)) {
                            (FieldKind::Keyword, Some(m)) if m.doc_values && m.binary_split.is_none() => RandomSource::Terms { field },
                            _ => match NumericData::of(kind, &field) {
                                Some(data) if types.mapped(&field).is_some_and(|m| m.doc_values) => {
                                    RandomSource::Numeric { field, data }
                                }
                                _ => {
                                    return Err(unsupported(format!(
                                        "a [random_score] field [{field}] of this type is not supported yet"
                                    )))
                                }
                            },
                        }
                    };
                    Function::Random { seed: *seed, salt: 0, source }
                }
            }
        }
        FunctionSpec::FieldValueFactor { field, factor, modifier, missing } => {
            let data = if types.is_field_mapped(field) || field == "_seq_no" {
                match NumericData::of(types.kind(field), field) {
                    Some(d) if field == "_seq_no" || types.mapped(field).is_some_and(|m| m.doc_values) => Some(d),
                    _ => {
                        return Err(unsupported(format!(
                            "a [field_value_factor] field [{field}] of this type is not supported yet"
                        )))
                    }
                }
            } else {
                if missing.is_none() {
                    return Err(wrapped(
                        "exception",
                        format!("Unable to find a field mapper for field [{field}]. No 'missing' value defined."),
                    ));
                }
                None
            };
            Function::FieldValueFactor { field: field.clone(), factor: *factor, modifier: *modifier, missing: *missing, data }
        }
        FunctionSpec::Decay { curve, field, params, mode } => decay(*curve, field, params, *mode, types)?,
        FunctionSpec::Script(script) => {
            let FieldTypes::Mapping(map) = types;
            let compiled = crate::script_score::compile(NAME, script, map, |cause| {
                let mut out = EsException::new("query_shard_exception", "script_score: the script could not be loaded", 400);
                out.caused_by = Some(Box::new(cause));
                DslError { exception: Some(Box::new(out)), ..err("query_shard_exception", "script_score: the script could not be loaded") }
            })?;
            Function::Script(compiled)
        }
    })
}

/// SearchExecutionContext.nowInMillis as a seed (Long.hashCode)
fn now_seed() -> i32 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    (now ^ ((now as u64) >> 32) as i64) as i32
}

/// DecayFunctionBuilder.parseVariable: the field's type decides how the
/// parameters parse.
fn decay(curve: Curve, field: &str, params: &serde_json::Map<String, Value>, mode: MultiValueMode, types: &FieldTypes) -> Result<Function, DslError> {
    types.require_mapped(field)?;
    // the field must exist, else we cannot read the value for the doc later
    if !types.is_field_mapped(field) {
        return Err(parsing(format!("unknown field [{field}]")));
    }
    let kind = types.kind(field);
    let not_supported = || unsupported(format!("a [{}] decay function on field [{field}] of this type is not supported yet", curve.name()));
    let (origin, scale, decay, offset, data) = match kind {
        FieldKind::Date(_, es_data::date::Resolution::Nanoseconds) => return Err(not_supported()),
        FieldKind::Date(formatter, es_data::date::Resolution::Milliseconds) => {
            let mut scale: Option<String> = None;
            let mut origin: Option<String> = None;
            let mut offset = "0d".to_string();
            let mut decay = 0.5f64;
            for (k, v) in params {
                match k.as_str() {
                    "scale" => scale = text(v),
                    "origin" => origin = text(v),
                    "decay" => decay = double_value("decay", v)?,
                    "offset" => offset = text(v).unwrap_or_default(),
                    _ => return Err(wrapped("parse_exception", format!("parameter [{k}] not supported!"))),
                }
            }
            // without an origin: the request's current time
            let origin = match origin {
                Some(origin) => crate::dsl::parse_date_in(formatter, &origin, false, es_data::date::Resolution::Milliseconds, Some(types))
                    .map_err(crate::dsl::to_query_failure)?,
                None => types.now_millis().ok_or_else(|| {
                    unsupported(format!("a [{}] decay function on a date without an origin (now) is not supported yet", curve.name()))
                })?,
            };
            let Some(scale) = scale else {
                return Err(wrapped("parse_exception", "[scale] must be set for date fields.".into()));
            };
            let time = |value: &str, what: &str| {
                es_index::settings::parse_time_value(value, &format!("DecayFunctionParser.{what}"))
                    .map_err(|e| DslError { to_query_cause: Some("illegal_argument_exception"), ..crate::multi_term::failed(e.reason) })
            };
            let scale = time(&scale, "scale")? as f64;
            let offset = time(&offset, "offset")? as f64;
            (origin as f64, scale, decay, offset, NumericData::Long)
        }
        _ => {
            let data = match NumericData::of(kind, field) {
                Some(d) if types.mapped(field).is_some_and(|m| m.doc_values) => d,
                _ => return Err(not_supported()),
            };
            let mut scale = None;
            let mut origin = None;
            let mut decay = 0.5f64;
            let mut offset = 0.0f64;
            for (k, v) in params {
                match k.as_str() {
                    "scale" => scale = Some(double_value("scale", v)?),
                    "decay" => decay = double_value("decay", v)?,
                    "origin" => origin = Some(double_value("origin", v)?),
                    "offset" => offset = double_value("offset", v)?,
                    _ => return Err(wrapped("parse_exception", format!("parameter [{k}] not supported!"))),
                }
            }
            let (Some(scale), Some(origin)) = (scale, origin) else {
                return Err(wrapped("parse_exception", "both [scale] and [origin] must be set for numeric fields.".into()));
            };
            (origin, scale, decay, offset, data)
        }
    };
    // AbstractDistanceScoreFunction
    let iae = |m: &str| DslError { to_query_cause: Some("illegal_argument_exception"), ..crate::multi_term::failed(m) };
    if scale <= 0.0 {
        return Err(iae("function_score : scale must be > 0.0."));
    }
    if decay <= 0.0 || decay >= 1.0 {
        return Err(iae("function_score : decay must be in the range [0..1]."));
    }
    let scale = curve.process_scale(scale, decay);
    if offset < 0.0 {
        return Err(iae("function_score : offset must be > 0.0"));
    }
    Ok(Function::Decay { curve, field: field.to_string(), origin, scale, offset, mode, data })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combine_explains_as_it_scores() {
        let q = || Explanation::float(2.0, "query", vec![]);
        let f = || Explanation::float(10.0, "function", vec![]);
        let e = Combine::Multiply.explain(q(), f(), 3.0);
        assert_eq!((e.value.float_value(), e.description.as_str()), (6.0, "function score, product of:"));
        assert_eq!(e.details[1].description, "min of:");
        assert_eq!(e.details[1].details[1].description, "maxBoost");
        let e = Combine::Replace.explain(q(), f(), 3.0);
        assert_eq!((e.value.float_value(), e.description.as_str()), (3.0, "min of:"));
        let e = Combine::Avg.explain(q(), f(), 3.0);
        assert_eq!((e.value.float_value(), e.description.as_str()), (2.5, "avg of"));
        let e = Combine::Max.explain(q(), f(), 3.0);
        assert_eq!((e.value.float_value(), e.description.as_str()), (3.0, "max of:"));
    }

    #[test]
    fn decay_curves_explain_their_formula() {
        let e = Curve::Linear.explain("MIN[0.0]", 0.0, 2.0);
        assert_eq!((e.value.float_value(), e.description.as_str()), (1.0, "max(0.0, ((2.0 - MIN[0.0])/2.0)"));
        let e = Curve::Exp.explain("MIN[0.0]", 0.0, -0.5);
        assert_eq!(e.description, "exp(- MIN[0.0] * 0.5)");
        let e = Curve::Gauss.explain("MAX[0.0]", 0.0, -1.5);
        assert_eq!(e.description, "exp(-0.5*pow(MAX[0.0],2.0)/1.5)");
        assert_eq!(ScoreMode::Multiply.text(), "multiply");
        assert_eq!(Modifier::Log1p.text(), "log1p");
    }

    #[test]
    fn combine_caps_the_function_score() {
        assert_eq!(Combine::Multiply.combine(2.0, 10.0, 3.0), 6.0);
        assert_eq!(Combine::Replace.combine(2.0, 10.0, f32::MAX as f64), 10.0);
        assert_eq!(Combine::Sum.combine(2.0, 1.0, f32::MAX as f64), 3.0);
        assert_eq!(Combine::Avg.combine(2.0, 1.0, f32::MAX as f64), 1.5);
        assert_eq!(Combine::Min.combine(2.0, 1.0, f32::MAX as f64), 1.0);
        assert_eq!(Combine::Max.combine(2.0, 1.0, f32::MAX as f64), 2.0);
    }

    #[test]
    fn decay_curves_meet_the_decay_at_the_scale() {
        for curve in [Curve::Gauss, Curve::Linear, Curve::Exp] {
            let scale = curve.process_scale(10.0, 0.5);
            assert!((curve.evaluate(10.0, scale) - 0.5).abs() < 1e-12, "{curve:?}");
            assert_eq!(curve.evaluate(0.0, scale), 1.0);
        }
    }

    #[test]
    fn modes_parse_as_enum_constants() {
        assert_eq!(ScoreMode::from_text("sum").unwrap(), ScoreMode::Sum);
        let e = ScoreMode::from_text("foo").unwrap_err();
        assert_eq!(e.reason, "No enum constant org.elasticsearch.common.lucene.search.function.FunctionScoreQuery.ScoreMode.FOO");
        assert_eq!(MultiValueMode::from_text("x").unwrap_err().reason, "Illegal sort mode: x");
        assert_eq!(MultiValueMode::Median.pick(&[1.0, 2.0, 4.0, 8.0]), 3.0);
    }

    #[test]
    fn ln1p_of_a_negative_value_is_nan() {
        // the yaml test's qty -1 * 1.2 through ln1p
        let v = Modifier::Ln1p.apply(-1.0 * 1.2f32 as f64);
        assert!(v.is_nan());
        assert!(!(v < 0.0));
    }

    #[test]
    fn a_nan_function_score_survives_the_max_boost_cap() {
        // Math.min(NaN, maxBoost) is NaN, which the score check rejects
        assert!(Combine::Multiply.combine(1.0, f64::NAN, f32::MAX as f64).is_nan());
        assert!(Combine::Max.combine(1.0, f64::NAN, f32::MAX as f64).is_nan());
        assert!(java_min(f64::NAN, 1.0).is_nan() && java_max(1.0, f64::NAN).is_nan());
        assert!(java_min(0.0, -0.0).is_sign_negative() && !java_max(-0.0, 0.0).is_sign_negative());
    }
}
