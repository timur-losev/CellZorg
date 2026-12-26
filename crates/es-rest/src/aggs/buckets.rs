// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/aggregations/:
//   MultiBucketConsumerService.java (MAX_BUCKET_SETTING, MultiBucketConsumer, TooManyBucketsException)
//   AggregationReduceContext.java (consumeBucketsAndMaybeBreak, ForFinal)
//   InternalMultiBucketAggregation.java (countInnerBucket, REPORT_EMPTY_EVERY)
//
// The bucket limit of a search's aggregations (search.max_buckets): the
// final reduce counts the buckets it creates, each reducer adding those it
// keeps and taking back the inner buckets of those it drops, and fails
// with a too_many_buckets_exception once the count passes the limit. Every
// 1024th call also checks the request circuit breaker (its parent included)
// with nothing added. The limit is the cluster setting's value when the
// search starts; a composite aggregation's size is checked against it on
// the shards.
//
// JVM artifact: the consumer object the reduce context carries is a
// thread-local scope here; the final reduce runs on the request's thread.
// Partial reduces (batched_reduce_size) count nothing in ES; this node
// reduces once, finally. Not ported: the reduce context's check of the
// search task's cancellation before each count (a search here cannot be
// cancelled during its final reduce).

use std::cell::RefCell;

use es_index::errors::EsException;

use super::reduced::{Body, Reduced};
use crate::dsl::DslError;

/// MultiBucketConsumerService.DEFAULT_MAX_BUCKETS
pub(crate) const DEFAULT_MAX_BUCKETS: i64 = es_index::cluster_settings::DEFAULT_MAX_BUCKETS;

/// InternalMultiBucketAggregation.REPORT_EMPTY_EVERY: how many empty
/// buckets a histogram counts at a time, as it plans them and as it
/// makes them.
pub(super) const REPORT_EMPTY_EVERY: i64 = 10_000;

/// MultiBucketConsumer: the limit, the buckets counted, the calls made.
struct Consumer {
    limit: i64,
    count: i64,
    calls: u32,
}

thread_local! {
    /// search.max_buckets as the current search read it
    static LIMIT: RefCell<i64> = const { RefCell::new(DEFAULT_MAX_BUCKETS) };
    /// the final reduce's consumer, while it runs
    static CONSUMER: RefCell<Option<Consumer>> = const { RefCell::new(None) };
}

/// Runs a search with `limit` as its bucket limit (the value of
/// search.max_buckets when it starts).
pub(crate) fn with_limit<R>(limit: i64, f: impl FnOnce() -> R) -> R {
    let previous = LIMIT.with(|l| l.replace(limit));
    let out = f();
    LIMIT.with(|l| *l.borrow_mut() = previous);
    out
}

/// MultiBucketConsumerService.getLimit: the current search's limit.
pub(super) fn limit() -> i64 {
    LIMIT.with(|l| *l.borrow())
}

/// Runs the final reduce with a fresh consumer (createForFinal).
pub(super) fn final_reduce<R>(f: impl FnOnce() -> R) -> R {
    let consumer = Consumer { limit: limit(), count: 0, calls: 0 };
    let previous = CONSUMER.with(|c| c.replace(Some(consumer)));
    let out = f();
    CONSUMER.with(|c| *c.borrow_mut() = previous);
    out
}

/// TooManyBucketsException: an AggregationExecutionException of status
/// 400 whose `max_buckets` shows in its XContent.
pub(super) fn too_many_buckets(reason: String, limit: i64) -> DslError {
    let mut e = EsException::new("too_many_buckets_exception", reason.clone(), 400);
    e.own_xcontent = Some(format!(r#""max_buckets":{limit}"#));
    DslError { kind: "too_many_buckets_exception", reason, to_query_cause: None, caused_by: Vec::new(), exception: Some(Box::new(e)) }
}

/// AggregationReduceContext.consumeBucketsAndMaybeBreak (a final reduce's
/// MultiBucketConsumer.accept): the count grows by `n` (which may be
/// negative), and passing the limit fails. Outside a final reduce nothing
/// is counted. A failure is the reduce's, which the search reports as a
/// failure of its fetch phase.
pub(super) fn consume(n: i64) -> Result<(), DslError> {
    let outcome = CONSUMER.with(|c| {
        let mut c = c.borrow_mut();
        let Some(consumer) = c.as_mut() else { return Ok(()) };
        if n != 0 {
            consumer.count += n;
            if consumer.count > consumer.limit {
                return Err(too_many_buckets(
                    format!(
                        "Trying to create too many buckets. Must be less than or equal to: [{}] but this number of buckets was exceeded. This limit can be set by changing the [search.max_buckets] cluster level setting.",
                        consumer.limit
                    ),
                    consumer.limit,
                ));
            }
        }
        // the parent circuit breaker, every 1024 calls
        consumer.calls = consumer.calls.wrapping_add(1);
        if consumer.calls & 0x3FF == 0 {
            if let Err(e) = es_index::breaker::service().add_estimate_bytes_and_maybe_break(
                es_index::breaker::REQUEST,
                0,
                "allocated_buckets",
            ) {
                return Err(DslError { exception: Some(Box::new(e)), ..crate::dsl::err("circuit_breaking_exception", "") });
            }
        }
        Ok(())
    });
    outcome.map_err(super::composite::reduce_failure)
}

/// InternalMultiBucketAggregation.countInnerBucket over a bucket's
/// aggregations: the buckets of each multi-bucket aggregation, each with
/// its own inner buckets, and those under each single-bucket one.
pub(super) fn count_inner(aggs: &[Reduced]) -> i64 {
    aggs.iter()
        .map(|agg| match &agg.body {
            Body::Multi(m) => m.buckets.iter().map(|b| 1 + count_inner(&b.aggs)).sum(),
            Body::Single(s) => count_inner(&s.aggs),
            Body::Leaf { .. } => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_against_the_limit_in_a_final_reduce_only() {
        assert!(consume(1_000_000).is_ok());
        with_limit(3, || {
            final_reduce(|| {
                assert!(consume(3).is_ok());
                assert!(consume(-1).is_ok());
                assert!(consume(1).is_ok());
                let e = consume(1).unwrap_err();
                let cause = e.exception.unwrap().caused_by.unwrap();
                assert_eq!(cause.error_type, "too_many_buckets_exception");
                assert!(cause.reason.starts_with("Trying to create too many buckets. Must be less than or equal to: [3]"));
            })
        });
        assert_eq!(limit(), DEFAULT_MAX_BUCKETS);
    }
}
