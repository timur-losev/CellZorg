// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below), and
//   apache/lucene 10.5.2 lucene/queries/src/java/org/apache/lucene/queries/
//   function/FunctionScoreQuery.java (boostByQuery, FunctionScoreWeight,
//   MultiplicativeBoostValuesSource, QueryBoostValuesSource) and
//   lucene/core/.../search/DoubleValuesSource.java (fromQuery,
//   WeightDoubleValuesSource; Apache-2.0, notice in THIRD_PARTY_LICENSES.md)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources: server/src/main/java/org/elasticsearch/index/query/
//   BoostingQueryBuilder.java (fromXContent, the negativeBoost check,
//   doToQuery)
//
// The boosting query: the documents of its positive query, scored by it,
// the score multiplied by negative_boost where the negative query matches
// the document too. Lucene's FunctionScoreQuery.boostByQuery does the
// scoring: its weight wraps the positive query's (weighted with boost 1)
// and multiplies, in double precision, the positive score by the boost
// value source (negative_boost where the negative query's weight matches,
// else 1), then by the query's own boost; without scores the weight is
// the positive query's alone.

use std::sync::Arc;

use core_codec_lucene::explain::{ExplValue, Explanation};
use core_codec_lucene::reader::{BoxErr, SegmentHandle};
use core_codec_lucene::search::{Query, ScoreFunction, ScoreFunctionRef};
use serde_json::{Map, Value};

use crate::dsl::{boost_value, err, named, parse_query_in, standard_fields, Cx, DslError, FieldTypes};
use crate::json::java_float;

const NAME: &str = "boosting";

/// FunctionScoreQuery.boostByQuery's value source over the negative query
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BoostByQuery {
    negative: Query,
    negative_boost: f32,
}

/// BoostingQueryBuilder.fromXContent, then doToQuery.
pub(crate) fn parse(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| err("parsing_exception", format!("[{NAME}] query malformed, no start_object after query name")))?;
    let mut positive = None;
    let mut negative = None;
    let mut negative_boost = -1.0f32;
    for (key, v) in obj {
        // the parser walks the tokens: an array's objects and values are
        // read as the field's own, one after another
        let items: Vec<&Value> = match v {
            Value::Array(a) => a.iter().collect(),
            v => vec![v],
        };
        for item in items {
            match item {
                Value::Object(_) => match key.as_str() {
                    "positive" => positive = Some(parse_query_in(item, types, cx)?),
                    "negative" => negative = Some(parse_query_in(item, types, cx)?),
                    _ => return Err(not_supported(key)),
                },
                Value::Array(_) => return Err(not_supported(key)),
                _ => match key.as_str() {
                    "negative_boost" => negative_boost = boost_value(NAME, item)?,
                    "_name" | "boost" => {}
                    _ => return Err(not_supported(key)),
                },
            }
        }
    }
    let Some(positive) = positive else {
        return Err(err("parsing_exception", format!("[{NAME}] query requires 'positive' query to be set'")));
    };
    let Some(negative) = negative else {
        return Err(err("parsing_exception", format!("[{NAME}] query requires 'negative' query to be set'")));
    };
    if negative_boost < 0.0 {
        return Err(err("parsing_exception", format!("[{NAME}] query requires 'negative_boost' to be set to be a positive value'")));
    }
    let (boost, name) = standard_fields(NAME, &scalar_fields(obj), body)?;
    let function = BoostByQuery { negative, negative_boost };
    let q = Query::FunctionScore { query: Box::new(positive), function: ScoreFunctionRef(Arc::new(function)) };
    named(cx, NAME, name, Query::boosted(q, boost))
}

fn not_supported(key: &str) -> DslError {
    err("parsing_exception", format!("[{NAME}] query does not support [{key}]"))
}

/// The members the standard fields are read from: a value given in an
/// array counts as given (the last one).
fn scalar_fields(obj: &Map<String, Value>) -> Map<String, Value> {
    obj.iter()
        .filter_map(|(k, v)| match v {
            Value::Array(a) => a.iter().rev().find(|x| !x.is_object() && !x.is_array()).map(|x| (k.clone(), x.clone())),
            v => Some((k.clone(), v.clone())),
        })
        .collect()
}

impl BoostByQuery {
    /// QueryBoostValuesSource: negative_boost where the negative query
    /// matches, else (DoubleValues.withDefault) 1
    fn factor(&self, negative_docs: &[i32], doc: i32) -> Option<f64> {
        negative_docs.binary_search(&doc).is_ok().then_some(self.negative_boost as f64)
    }
}

impl ScoreFunction for BoostByQuery {
    fn queries(&self) -> Vec<Query> {
        vec![self.negative.clone()]
    }

    fn with_queries(&self, queries: Vec<Query>) -> ScoreFunctionRef {
        let negative = queries.into_iter().next().expect("the negative query");
        ScoreFunctionRef(Arc::new(BoostByQuery { negative, negative_boost: self.negative_boost }))
    }

    /// FunctionScoreQuery.createWeight: the wrapped weight with boost 1,
    /// the boost applied by FunctionScoreWeight's scorer
    fn keeps_boost(&self) -> bool {
        true
    }

    /// without scores the weight is the wrapped query's
    fn unscored_is_wrapped(&self) -> bool {
        true
    }

    /// FunctionScoreWeight's scorer: (float) (score * factor * boost),
    /// 0 for a negative value or NaN
    fn score_leaf(
        &self,
        _seg: &mut SegmentHandle,
        matches: std::collections::BTreeMap<i32, f32>,
        query_docs: Vec<Vec<i32>>,
        boost: f32,
    ) -> Result<std::collections::BTreeMap<i32, f32>, BoxErr> {
        let negative_docs = query_docs.first().map(Vec::as_slice).unwrap_or(&[]);
        Ok(matches
            .into_iter()
            .map(|(doc, score)| {
                let factor = score as f64 * self.factor(negative_docs, doc).unwrap_or(1.0);
                (doc, if factor >= 0.0 { (factor * boost as f64) as f32 } else { 0.0 })
            })
            .collect())
    }

    fn explain_doc(
        &self,
        seg: &mut SegmentHandle,
        doc: i32,
        inner: Explanation,
        query_docs: Vec<Vec<i32>>,
        query_texts: Vec<String>,
        boost: f32,
    ) -> Result<Explanation, BoxErr> {
        let own = self.query_string_with("", &query_texts);
        self.explain_doc_named(seg, doc, inner, query_docs, query_texts, boost, &[], &own)
    }

    /// FunctionScoreWeight.explain over MultiplicativeBoostValuesSource
    /// and QueryBoostValuesSource
    fn explain_doc_named(
        &self,
        _seg: &mut SegmentHandle,
        doc: i32,
        inner: Explanation,
        query_docs: Vec<Vec<i32>>,
        query_texts: Vec<String>,
        boost: f32,
        _terms: &[core_codec_lucene::term_collector::QueryTerm],
        own_text: &str,
    ) -> Result<Explanation, BoxErr> {
        let negative_docs = query_docs.first().map(Vec::as_slice).unwrap_or(&[]);
        let score = inner.value.double_value();
        // MultiplicativeBoostValuesSource.explain: the score explanation
        // alone unless the boost source explains a match
        let (mut value, mut expl) = match self.factor(negative_docs, doc) {
            Some(factor) => {
                // WeightDoubleValuesSource.toString: score(<query>)
                let text = query_texts.first().map(String::as_str).unwrap_or("");
                let boost_expl =
                    Explanation::float(self.negative_boost, format!("Matched boosting query score({text})"), vec![]);
                let v = score * factor;
                (v, Explanation::matched(ExplValue::Double(v), "product of:", vec![inner, boost_expl]))
            }
            None => (score, inner),
        };
        if value < 0.0 {
            value = 0.0;
            expl = Explanation::matched(
                ExplValue::Int(0),
                "truncated score, max of:",
                vec![Explanation::float(0.0, "minimum score", vec![]), expl],
            );
        } else if value.is_nan() {
            value = 0.0;
            expl = Explanation::matched(
                ExplValue::Int(0),
                "score, computed as (score == NaN ? 0 : score) since NaN is an illegal score from:",
                vec![expl],
            );
        }
        Ok(if boost != 1.0 {
            Explanation::float(
                (value * boost as f64) as f32,
                format!("weight({own_text}), product of:"),
                vec![Explanation::float(boost, "boost", vec![]), expl],
            )
        } else {
            Explanation::matched(expl.value, format!("weight({own_text}), result of:"), vec![expl])
        })
    }

    /// FunctionScoreQuery.toString without the negative query's text
    fn query_string(&self, inner: &str) -> String {
        self.query_string_with(inner, &[])
    }

    /// FunctionScoreQuery.toString: the wrapped query, scored by
    /// MultiplicativeBoostValuesSource over QueryBoostValuesSource over
    /// QueryDoubleValuesSource
    fn query_string_with(&self, inner: &str, query_texts: &[String]) -> String {
        let negative = query_texts.first().map(String::as_str).unwrap_or("");
        format!("FunctionScoreQuery({inner}, scored by boost(queryboost(score({negative}))^{}))", java_float(self.negative_boost))
    }

    fn equals(&self, other: &dyn ScoreFunction) -> bool {
        other.as_any().downcast_ref::<BoostByQuery>().is_some_and(|o| o == self)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse_err(body: Value) -> String {
        let map = crate::dsl::FieldMap::default();
        let types = FieldTypes::Mapping(&map);
        crate::dsl::parse_query(&json!({ "boosting": body }), &types).unwrap_err().reason
    }

    #[test]
    fn parse_failures() {
        assert_eq!(parse_err(json!({"negative": {"match_all": {}}, "negative_boost": 1})), "[boosting] query requires 'positive' query to be set'");
        assert_eq!(parse_err(json!({"positive": {"match_all": {}}, "negative_boost": 1})), "[boosting] query requires 'negative' query to be set'");
        assert_eq!(
            parse_err(json!({"positive": {"match_all": {}}, "negative": {"match_all": {}}})),
            "[boosting] query requires 'negative_boost' to be set to be a positive value'"
        );
        assert_eq!(parse_err(json!({"positive": {"match_all": {}}, "x": 1})), "[boosting] query does not support [x]");
        assert_eq!(parse_err(json!({"positive": 1})), "[boosting] query does not support [positive]");
    }

    #[test]
    fn scores_and_text() {
        let f = BoostByQuery { negative: Query::MatchAll, negative_boost: 0.5 };
        let mut matches = std::collections::BTreeMap::new();
        matches.insert(1, 2.0f32);
        matches.insert(2, 3.0f32);
        let docs = vec![vec![2]];
        let factor = |doc| f.factor(&docs[0], doc).unwrap_or(1.0);
        assert_eq!((factor(1), factor(2)), (1.0, 0.5));
        assert_eq!(f.query_string_with("t:a", &["t:b".to_string()]), "FunctionScoreQuery(t:a, scored by boost(queryboost(score(t:b))^0.5))");
    }
}
