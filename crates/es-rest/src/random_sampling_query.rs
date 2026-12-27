// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/search/aggregations/bucket/sampler/
//   random/{RandomSamplingQueryBuilder,RandomSamplingQuery}.java and
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/
//   ConstructingObjectParser.java (finish, buildTarget)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The random_sampling query: the documents a seeded geometric walk lands
// on in each segment, each kept with the given probability, all scoring
// the weight's boost. Its parser is a ConstructingObjectParser whose three
// fields are constructor arguments (query required, seed and hash
// optional): the builder, whose constructor checks the probability, is
// built when the third arrives or once the object ends, and a failure
// there is wrapped as failing to build after the last required field.
// The walk is the one the random_sampler aggregation samples with
// (aggs/random_sampler.rs).

use std::any::Any;
use std::collections::BTreeMap;
use std::sync::Arc;

use core_codec_lucene::explain::Explanation;
use core_codec_lucene::reader::{BoxErr, IndexReader, SegmentHandle};
use core_codec_lucene::search::{CustomQuery, DocPredicate, LeafPredicate, PredicateQuery, Query, ReaderRewrite};
use serde_json::Value;

use crate::dsl::{err, DslError};
use crate::json::java_double;

const NAME: &str = "random_sampling";

/// RandomSamplingQueryBuilder.fromXContent, then doToQuery.
pub(crate) fn parse(body: &Value) -> Result<Query, DslError> {
    let obj = body.as_object().ok_or_else(|| err("parsing_exception", format!("[{NAME}] query malformed")))?;
    let (mut probability, mut seed, mut hash) = (None, None, None);
    let mut built = false;
    for (k, v) in obj {
        match k.as_str() {
            "query" => probability = Some(crate::aggs::object_parser_double(NAME, k, v)?),
            "seed" => seed = Some(crate::aggs::object_parser_int(NAME, k, v)?),
            "hash" => hash = Some(crate::aggs::object_parser_int(NAME, k, v)?),
            _ => return Err(err("x_content_parse_exception", crate::aliases::unknown_field(NAME, k, &["query", "seed", "hash"]))),
        }
        // constructorArg: the third constructor argument builds the
        // target, a failure under the failure to parse that field
        if let (false, Some(p), Some(_), Some(_)) = (built, probability, seed, hash) {
            check_probability(p).map_err(|e| {
                let mut field = err("x_content_parse_exception", format!("[{NAME}] failed to parse field [{k}]"));
                field.caused_by = std::iter::once((e.kind, e.reason)).chain(e.caused_by).collect();
                field
            })?;
            built = true;
        }
    }
    // finish: the required argument, then the build with what arrived
    let Some(p) = probability else {
        return Err(err("illegal_argument_exception", "Required [query]"));
    };
    if !built {
        check_probability(p)?;
    }
    // Randomness.get().nextInt() unless given
    let seed = seed.unwrap_or_else(|| i32::from_le_bytes(es_index::uuids::random_bytes::<4>()));
    let sampling = RandomSampling { p, seed, hash: hash.unwrap_or(0) };
    Ok(Query::Custom(CustomQuery(Arc::new(sampling))))
}

/// RandomSamplingQuery.checkProbabilityRange, thrown out of the builder's
/// constructor into ConstructingObjectParser.buildTarget.
fn check_probability(p: f64) -> Result<(), DslError> {
    if p <= 0.0 || p >= 1.0 {
        let mut e = err("x_content_parse_exception", format!("Failed to build [{NAME}] after last required field arrived"));
        e.caused_by = vec![(
            "illegal_argument_exception",
            format!("RandomSampling probability must be strictly between 0.0 and 1.0, was [{}]", java_double(p)),
        )];
        return Err(e);
    }
    Ok(())
}

/// RandomSamplingQuery
#[derive(Debug, Clone, PartialEq)]
struct RandomSampling {
    p: f64,
    seed: i32,
    hash: i32,
}

/// The weight wants the reader's leaves: rewritten to the test over the
/// reader's live documents (the collector skips the deleted docs the walk
/// lands on).
impl ReaderRewrite for RandomSampling {
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        let live: BTreeMap<String, Vec<bool>> =
            reader.leaves.iter().filter_map(|l| l.live.as_ref().map(|bits| (l.seg.seg_name.clone(), bits.clone()))).collect();
        Ok(Query::Predicate(PredicateQuery { predicate: Arc::new(self.clone()), live: Arc::new(live) }))
    }

    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<RandomSampling>().is_some_and(|o| o == self)
    }

    fn query_string(&self, field: &str) -> Option<String> {
        Some(DocPredicate::to_string(self, field))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The documents a leaf's walk lands on, in order.
struct LeafSample {
    docs: Vec<i32>,
}

impl LeafPredicate for LeafSample {
    fn matches(&mut self, doc: i32) -> Result<bool, BoxErr> {
        Ok(self.docs.binary_search(&doc).is_ok())
    }
}

impl DocPredicate for RandomSampling {
    /// scorerSupplier: a SplittableRandom seeded by BitMixer.mix(hash ^
    /// seed) for each leaf
    fn leaf<'a>(&'a self, seg: &'a SegmentHandle) -> Result<Box<dyn LeafPredicate + 'a>, BoxErr> {
        let docs = crate::aggs::random_sample(seg.max_doc as i32, self.p, self.seed, self.hash).collect();
        Ok(Box::new(LeafSample { docs }))
    }

    /// The weight's explain: the boost, described by the query alone (no
    /// ConstantScoreWeight `^boost`)
    fn explain_match(&self, boost: f32, _description: String) -> Explanation {
        Explanation::float(boost, self.to_string(""), vec![])
    }

    fn class_name(&self) -> &'static str {
        "RandomSamplingQuery"
    }

    /// visit: a leaf of no field
    fn field(&self) -> Option<&str> {
        None
    }

    fn to_string(&self, _: &str) -> String {
        format!("RandomSamplingQuery{{p={}, seed={}, hash={}}}", java_double(self.p), self.seed, self.hash)
    }

    fn equals(&self, other: &dyn DocPredicate) -> bool {
        other.as_any().downcast_ref::<RandomSampling>().is_some_and(|o| o == self)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn failure(body: Value) -> String {
        let e = parse(&body).unwrap_err();
        let mut s = format!("{}: {}", e.kind, e.reason);
        for (t, m) in &e.caused_by {
            s.push_str(&format!(" / {t}: {m}"));
        }
        s
    }

    #[test]
    fn parse_failures() {
        assert_eq!(failure(json!({"seed": 1})), "illegal_argument_exception: Required [query]");
        assert_eq!(
            failure(json!({"query": 1.0})),
            "x_content_parse_exception: Failed to build [random_sampling] after last required field arrived / illegal_argument_exception: RandomSampling probability must be strictly between 0.0 and 1.0, was [1.0]"
        );
        assert!(failure(json!({"query": 0.5, "boost": 1})).starts_with("x_content_parse_exception: [random_sampling] unknown field [boost]"));
        // the build at the third argument comes before a later unknown field
        assert_eq!(
            failure(json!({"query": 0, "seed": 1, "hash": 2, "x": 1})),
            "x_content_parse_exception: [random_sampling] failed to parse field [hash] / x_content_parse_exception: Failed to build [random_sampling] after last required field arrived / illegal_argument_exception: RandomSampling probability must be strictly between 0.0 and 1.0, was [0.0]"
        );
    }

    #[test]
    fn text() {
        let q = RandomSampling { p: 0.25, seed: 7, hash: 0 };
        assert_eq!(q.to_string(""), "RandomSamplingQuery{p=0.25, seed=7, hash=0}");
    }
}
