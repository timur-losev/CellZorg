// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/aggregations/:
//   InternalAggregations.java (topLevelReduce, reduce of one result and of
//     several), AggregatorsReducer.java, InternalAggregation.java (getReducer:
//     the leader), InternalMultiBucketAggregation.java and
//     metrics/InternalNumericMetricsAggregation.java (mustReduceOnSingleInternalAgg)
//   bucket/terms/AbstractInternalTerms.java (TermsAggregationReducer: the
//     partial reduction, reduceMergeSort, reduceLegacy, reduceBucket,
//     getDocCountError), bucket/terms/{StringTerms,LongTerms,DoubleTerms}.java
//     (Bucket.getKey: what reduceLegacy groups by)
//   bucket/terms/AbstractStringTermsAggregator.java (buildEmptyTermsAggregation),
//     bucket/terms/GlobalOrdinalsStringTermsAggregator.java (buildNoValuesResult
//     when the shard has no value), bucket/terms/NumericTermsAggregator.java
//     (buildEmptyResult)
//   bucket/terms/{GlobalOrdinalsStringTermsAggregator,MapStringTermsAggregator,
//     NumericTermsAggregator}.java (buildResult: a shard's reduce order, its
//     buckets sorted by key, no doc count error)
//   bucket/terms/{LongTerms,DoubleTerms}.java (getLeaderReducer: long terms
//     promoted to doubles), bucket/terms/UnmappedTerms.java
//   metrics/{Min,Max,Sum,InternalAvg,InternalValueCount,InternalStats}.java
//     (their reducers), metrics/MinAggregator.java (an empty Min)
//   AggregationErrors.java (reduceTypeMismatch)
//   metrics/InternalExtendedStats.java (its reducer)
//   metrics/{AbstractInternalTDigestPercentiles,InternalMedianAbsoluteDeviation}.java
//     (their reducers), metrics/{TDigestPercentilesAggregator,
//     TDigestPercentileRanksAggregator,MedianAbsoluteDeviationAggregator}.java
//     (buildAggregation), metrics/HistogramUnionState.java (EMPTY),
//     metrics/{AbstractInternalHDRPercentiles,HDRPercentilesAggregator}.java (the
//     reducer, merge, buildAggregation)
//   metrics/{InternalCardinality,CardinalityAggregator}.java (the reducer, the
//     shard's clone), metrics/AbstractHyperLogLogPlusPlus.java (clone)
//   bucket/histogram/{AbstractHistogramAggregator,DateHistogramAggregator}.java
//     (a shard's histogram: its buckets by key and its EmptyBucketInfo),
//     bucket/histogram/DateHistogramAggregationBuilder.java (innerBuild: the
//     rounding), bucket/histogram/DateIntervalWrapper.java (createRounding),
//     bucket/histogram/DoubleBounds.java (getEffectiveMin, getEffectiveMax)
//   bucket/histogram/{InternalHistogram,InternalDateHistogram}.java (their
//     leader reducers: buckets merged by key, kept whatever their counts in a
//     partial reduction)
//   bucket/range/RangeAggregator.java (buildAggregations: each range's key
//     and original bounds), bucket/range/InternalRange.java (its reducer)
//   bucket/InternalSingleBucketAggregation.java, bucket/filter/InternalFilters.java,
//     bucket/filter/FiltersAggregator.java (the buckets' keys),
//     bucket/BucketReducer.java, bucket/FixedMultiBucketAggregatorsReducer.java
//   metrics/TopHitsAggregator.java (buildAggregation, buildEmptyAggregation),
//     metrics/InternalTopHits.java (its reducer, extractSearchHits,
//     buildFormattedSortValues)
//   bucket/composite/InternalComposite.java (getLeaderReducer,
//     InternalBucket.compareKey, formatsForBuckets),
//     bucket/composite/MissingOrder.java (compareAnyValueToMissing),
//     bucket/composite/CompositeAggregator.java (buildAggregations)
//   bucket/range/InternalBinaryRange.java, bucket/range/InternalGeoDistance.java
//     (RAW whatever the config's format), bucket/prefix/InternalIpPrefix.java,
//     bucket/geogrid/InternalGeoGrid.java (their reducers),
//     bucket/prefix/IpPrefixAggregator.java, bucket/geogrid/GeoGridAggregator.java
//     (buildAggregations), metrics/{InternalGeoBounds,InternalCentroid}.java
//     (their reducers)
//   bucket/terms/InternalSignificantTerms.java (getLeaderReducer: the partial
//     reduction keeps every bucket), bucket/terms/{MapStringTermsAggregator,
//     NumericTermsAggregator}.java (SignificantTermsResults: buildResult,
//     buildEmptyResult, the shard's scores)
//   bucket/terms/{StringRareTermsAggregator,LongRareTermsAggregator}.java
//     (buildAggregations, buildEmptyAggregation),
//     bucket/terms/AbstractRareTermsAggregator.java (ORDER, newFilter),
//     bucket/terms/InternalMappedRareTerms.java (getLeaderReducer),
//     ../../common/util/SetBackedScalingCuckooFilter.java (the set mode: add,
//     merge, FILTER_CAPACITY), ../../common/util/set/Sets.java
//     (newHashSetWithExpectedSize)
// and modules/aggregations/src/main/java/org/elasticsearch/aggregations/metric/
//   MatrixStatsAggregator.java (buildAggregation, buildEmptyAggregation),
//   InternalMatrixStats.java (getLeaderReducer, mustReduceOnSingleInternalAgg)
// and modules/aggregations/src/main/java/org/elasticsearch/aggregations/bucket/
//   histogram/AutoDateHistogramAggregator.java (buildAggregations,
//   buildEmptyAggregation), AutoDateHistogramAggregationBuilder.java
//   (buildRoundings, createRounding), InternalAutoDateHistogram.java
//   (getLeaderReducer: reduceBuckets and mergeBucketsIfNeeded, mergeBuckets)
// and server/src/main/java/org/elasticsearch/search/aggregations/bucket/
//   histogram/VariableWidthHistogramAggregator.java (buildAggregations,
//   buildEmptyAggregation), InternalVariableWidthHistogram.java
//   (getLeaderReducer: reduceBuckets, reduceBucket, mergeBucketsIfNeeded,
//   mergeBucketsWithPlan)
// and server/src/main/java/org/elasticsearch/search/aggregations/bucket/
//   sampler/random/RandomSamplerAggregator.java (buildAggregations,
//   buildEmptyAggregation), InternalRandomSampler.java (getLeaderReducer)
// and server/src/main/java/org/elasticsearch/search/aggregations/metrics/
//   ScriptedMetricAggregator.java (buildAggregation, buildEmptyAggregation),
//   InternalScriptedMetric.java (getLeaderReducer, mustReduceOnSingleInternalAgg),
//   ScriptedMetricAggregatorFactory.java (deepCopyScript, mergeParams)
// and modules/aggregations/src/main/java/org/elasticsearch/aggregations/bucket/
//   timeseries/TimeSeriesAggregator.java (buildAggregations,
//   buildEmptyAggregation), InternalTimeSeries.java (getLeaderReducer)
// and modules/parent-join/src/main/java/org/elasticsearch/join/aggregations/
//   ParentJoinAggregator.java, ChildrenAggregatorFactory.java,
//   ParentAggregatorFactory.java (createUnmapped)
// and server/src/main/java/org/elasticsearch/common/Rounding.java (DateTimeUnit ids)
// and server/src/main/java/org/elasticsearch/search/DocValueFormat.java
//   (formatSortValue), server/src/main/java/org/elasticsearch/search/SearchSortValues.java
// and server/src/main/java/org/elasticsearch/index/mapper/DateFieldMapper.java
//   (DateFieldType.docValueFormat: an aggregation's dates in milliseconds)
// and server/src/main/java/org/elasticsearch/action/search/QueryPhaseResultConsumer.java
//   (partialReduce: the data node's reduction of its shards' results, in
//   shard order, as a partial reduction)
//
// The aggregations a joined node's batched query phase sends back: each
// shard's results (ShardAgg) as the InternalAggregation Elasticsearch's
// aggregators build, then the data node's partial reduction of its shards'
// results, which the coordinating node reduces again with the other
// nodes'. A partial reduction keeps every terms bucket (in key order, a
// key order's top `size` only) and gives the terms their doc count
// errors; the metrics merge as their reducers do.

use std::cmp::Ordering;

use core_codec_lucene::java_hash::{compute_if_absent_hash_order, string_hash_code, JavaHashSet};
use core_codec_lucene::priority_queue::PriorityQueue;
use core_codec_lucene::segment_writer::sortable_long_to_double;
use es_codec::stream::Generic;
use es_index::errors::EsException;
use es_data::rounding::DateTimeUnit;
use es_transport::aggregations::{
    AggregationBuilder, AggregationTree, BucketOrder, BuilderKind, CardinalityCounts, CardinalitySketch, DateHistogramBucket, DigestState, DigestType,
    HdrState, PercentilesConfig, DateHistogramBuilder, DateHistogramEmpty,
    FiltersBucket, HistogramBucket, RangeBucket, HistogramBuilder, HistogramEmpty, InternalAggregation, InternalBody, InternalDateHistogram,
    InternalHistogram, InternalTerms, IntervalType, LongBounds, MappedTerms, MetricType, Rounding, SingleKind, TermKey, TermsBucket,
    TermsBuilder, TermsKind, TopHitsBuilder, TopHitsDoc, TopHitsDocs, TopHitsResult, ValuesSource, CompositeBucket,
    InternalComposite, IpPrefixBucket, IpRangeBucket, GeoGridBucket, BucketCountThresholds, InternalSignificant, SignificanceHeuristic,
    SignificantBucket, SignificantKey, SignificantTerms, InternalRare, RareBucket, RareFilter, RareTerms as WireRare, RareTermsBuilder, MatrixResults,
    AutoDateHistogramBuilder, AutoRoundingInfo, InternalAutoDateHistogram, InternalVariableWidthHistogram, VariableWidthBucket,
    TimeSeriesBucket,
};
use es_transport::search::{SearchHits, ShardTarget};
use es_transport::search_phases::{DocValueFormat, SortFieldValue};

use super::reduced::java_double_compare;
use super::histogram::HistFormat;
use super::rare_terms::{hash_bytes, hash_long, RareKeys, ShardRare};
use super::significant::{insert_with_overflow, Heuristic, Keys, PagedMap, ShardSig, SigKey};
use super::{java_max, java_min, Bucket, Format, KeyFormat, Kahan, ShardAgg, TermBuckets};

fn not_supported(what: &str) -> EsException {
    EsException::not_supported(format!("{what} over the transport protocol is not supported yet"))
}

/// One shard's results of the request's aggregations (in request order),
/// as InternalAggregations
/// as InternalAggregations; `target` the shard the top hits come from
pub(crate) fn shard_results(tree: &AggregationTree, aggs: &[ShardAgg], target: &ShardTarget) -> Result<Vec<InternalAggregation>, EsException> {
    let mut results = results_of(tree, aggs, false)?;
    set_targets(&mut results, target);
    Ok(results)
}

/// SearchHit.shard on each hit of the results' top_hits, at any depth
fn set_targets(aggs: &mut [InternalAggregation], target: &ShardTarget) {
    for a in aggs {
        match &mut a.body {
            InternalBody::TopHits(t) => t.hits.hits.iter_mut().for_each(|h| h.shard = Some(target.clone())),
            InternalBody::Terms(t) => {
                if let Some(m) = &mut t.mapped {
                    m.buckets.iter_mut().for_each(|b| set_targets(&mut b.aggs, target));
                }
            }
            InternalBody::Histogram(h) => {
                h.buckets.iter_mut().for_each(|b| set_targets(&mut b.aggs, target));
                if let Some(e) = &mut h.empty {
                    set_targets(&mut e.aggs, target);
                }
            }
            InternalBody::DateHistogram(h) => {
                h.buckets.iter_mut().for_each(|b| set_targets(&mut b.aggs, target));
                if let Some(e) = &mut h.empty {
                    set_targets(&mut e.aggs, target);
                }
            }
            InternalBody::AutoDateHistogram(h) => {
                h.buckets.iter_mut().for_each(|b| set_targets(&mut b.aggs, target));
                set_targets(&mut h.empty_aggs, target);
            }
            InternalBody::VariableWidthHistogram(h) => {
                h.buckets.iter_mut().for_each(|b| set_targets(&mut b.aggs, target));
                set_targets(&mut h.empty_aggs, target);
            }
            InternalBody::Single { aggs, .. } | InternalBody::RandomSampler { aggs, .. } => set_targets(aggs, target),
            InternalBody::TimeSeries { buckets, .. } => buckets.iter_mut().for_each(|b| set_targets(&mut b.aggs, target)),
            InternalBody::Filters { buckets, .. } | InternalBody::Adjacency(buckets) => {
                buckets.iter_mut().for_each(|b| set_targets(&mut b.aggs, target))
            }
            InternalBody::Composite(c) => c.buckets.iter_mut().for_each(|b| set_targets(&mut b.aggs, target)),
            InternalBody::Range { buckets, .. } => buckets.iter_mut().for_each(|b| set_targets(&mut b.aggs, target)),
            InternalBody::IpRange { buckets, .. } => buckets.iter_mut().for_each(|b| set_targets(&mut b.aggs, target)),
            InternalBody::IpPrefix { buckets, .. } => buckets.iter_mut().for_each(|b| set_targets(&mut b.aggs, target)),
            InternalBody::GeoGrid { buckets, .. } => buckets.iter_mut().for_each(|b| set_targets(&mut b.aggs, target)),
            InternalBody::GeoDistance { buckets, .. } => buckets.iter_mut().for_each(|b| set_targets(&mut b.aggs, target)),
            InternalBody::RareTerms(rare) => {
                if let Some(m) = &mut rare.mapped {
                    m.buckets.iter_mut().for_each(|b| set_targets(&mut b.aggs, target));
                }
            }
            InternalBody::Significant(sig) => {
                if let Some(m) = &mut sig.mapped {
                    m.buckets.iter_mut().for_each(|b| set_targets(&mut b.aggs, target));
                }
            }
            _ => {}
        }
    }
}

/// The results of a level, collected or (`empty`) built as
/// buildEmptySubAggregations builds them: Aggregator.buildEmptyAggregation
/// at every depth below
fn results_of(tree: &AggregationTree, aggs: &[ShardAgg], empty: bool) -> Result<Vec<InternalAggregation>, EsException> {
    if tree.aggs.len() != aggs.len() {
        return Err(EsException::internal(format!("{} aggregation results for {} aggregations", aggs.len(), tree.aggs.len())));
    }
    tree.aggs.iter().zip(aggs).map(|(b, a)| shard_result(b, a, empty)).collect()
}

fn shard_result(b: &AggregationBuilder, a: &ShardAgg, empty: bool) -> Result<InternalAggregation, EsException> {
    let body = match (&b.kind, a) {
        // buildEmptyResult: the order as the reduce order, no buckets, a
        // doc count error of 0
        // (and buildNoValuesResult: global ordinals with no value on the
        // shard)
        (BuilderKind::Terms(t), ShardAgg::Terms { buckets, shard_size, no_values, .. }) if empty || *no_values => {
            InternalBody::Terms(Box::new(empty_terms(t, buckets, *shard_size)?))
        }
        (BuilderKind::Terms(t), ShardAgg::Terms { buckets, other, shard_size, .. }) => {
            InternalBody::Terms(Box::new(shard_terms(b, t, buckets, *other, *shard_size)?))
        }
        (BuilderKind::SignificantTerms(st), ShardAgg::Significant(x)) => {
            shard_significant(b, x, st.thresholds, st.heuristic, st.source.format.as_deref(), empty)?
        }
        (BuilderKind::SignificantText(st), ShardAgg::Significant(x)) => shard_significant(b, x, st.thresholds, st.heuristic, None, empty)?,
        (BuilderKind::RareTerms(rt), ShardAgg::RareTerms(x)) => shard_rare(b, rt, x, empty)?,
        // MatrixStatsAggregator.buildAggregation: the bucket's running
        // stats, no results (buildEmptyAggregation: no stats either)
        (BuilderKind::MatrixStats(_), ShardAgg::MatrixStats(stats)) => InternalBody::MatrixStats {
            stats: if empty { None } else { stats.as_ref().map(|r| Box::new(r.to_wire())) },
            results: None,
        },
        (BuilderKind::Metric { ty, source }, ShardAgg::Metric { format, count, min, max, sum, .. }) => {
            let format = wire_format(*format, source.format.as_deref())?;
            let count = *count as i64;
            match ty {
                // MinAggregator: an empty Min (no value collected) cannot
                // lead a reduction
                MetricType::Min => InternalBody::Min { format, value: *min, non_empty: count > 0 },
                MetricType::Max => InternalBody::Max { format, value: *max, non_empty: count > 0 },
                MetricType::Sum => InternalBody::Sum { format, value: *sum },
                MetricType::Avg => InternalBody::Avg { format, sum: *sum, count },
                MetricType::ValueCount => InternalBody::ValueCount(count),
                MetricType::Stats => InternalBody::Stats { format, count, min: *min, max: *max, sum: *sum },
            }
        }
        (BuilderKind::ExtendedStats { source, sigma }, ShardAgg::Metric { format, count, min, max, sum, sum_of_squares, .. }) => {
            InternalBody::ExtendedStats {
                format: wire_format(*format, source.format.as_deref())?,
                count: *count as i64,
                min: *min,
                max: *max,
                sum: *sum,
                sum_of_squares: *sum_of_squares,
                sigma: *sigma,
            }
        }
        (BuilderKind::Histogram(h), ShardAgg::Histogram { format, buckets, empty: empty_aggs, .. }) => {
            InternalBody::Histogram(Box::new(shard_histogram(b, h, *format, buckets, empty_aggs.as_deref(), empty)?))
        }
        // ScriptedMetricAggregator.buildAggregation: the combined result
        // alone (buildEmptyAggregation: a list of one null), the reduce
        // script
        (BuilderKind::ScriptedMetric(m), ShardAgg::ScriptedMetric(c)) => InternalBody::ScriptedMetric {
            reduce: m.reduce.as_ref().map(|r| with_agg_params(r, m.params.as_ref())),
            aggregations: vec![if empty { Generic::Null } else { super::scripted_metric::to_generic(c) }],
        },
        // RandomSamplerAggregator.buildAggregations (and
        // buildEmptyAggregation): the sampled docs' count and results, the
        // request's seed, probability and shard seed
        (BuilderKind::RandomSampler { probability, seed, shard_seed }, ShardAgg::Single { doc_count, aggs }) => InternalBody::RandomSampler {
            doc_count: if empty { 0 } else { *doc_count as i64 },
            aggs: results_of(&b.subs, aggs, empty)?,
            seed: *seed,
            probability: *probability,
            shard_seed: *shard_seed,
        },
        // VariableWidthHistogramAggregator.buildAggregations (and
        // buildEmptyAggregation, `empty`: no bucket): the clusters by
        // centroid, the sub-aggregations' empty results, the target
        (BuilderKind::VariableWidthHistogram { source, num_buckets }, ShardAgg::VariableWidthHistogram { format, buckets, empty: empty_aggs }) => {
            let buckets = if empty {
                Vec::new()
            } else {
                buckets
                    .iter()
                    .map(|x| {
                        let [centroid, min, max] = x.key;
                        Ok(VariableWidthBucket { centroid, doc_count: x.count as i64, min, max, aggs: results_of(&b.subs, &x.subs, false)? })
                    })
                    .collect::<Result<Vec<_>, EsException>>()?
            };
            InternalBody::VariableWidthHistogram(Box::new(InternalVariableWidthHistogram {
                empty_aggs: results_of(&b.subs, empty_aggs, true)?,
                format: hist_format(*format, source)?,
                buckets,
                target_buckets: *num_buckets,
            }))
        }
        (BuilderKind::AutoDateHistogram(ad), ShardAgg::AutoDateHistogram { format, buckets, idx, empty: empty_aggs }) => {
            InternalBody::AutoDateHistogram(Box::new(shard_auto_date_histogram(b, ad, *format, buckets, *idx, empty_aggs, empty)?))
        }
        (BuilderKind::DateHistogram(d), ShardAgg::Histogram { format, buckets, empty: empty_aggs, bounds }) => {
            InternalBody::DateHistogram(Box::new(shard_date_histogram(b, d, *format, buckets, empty_aggs.as_deref(), *bounds, empty)?))
        }
        (BuilderKind::Filter(_), ShardAgg::Single { doc_count, aggs }) => single(b, SingleKind::Filter, *doc_count, aggs, empty)?,
        (BuilderKind::Missing(_), ShardAgg::Single { doc_count, aggs }) => single(b, SingleKind::Missing, *doc_count, aggs, empty)?,
        // ParentJoinAggregator.buildAggregations (createUnmapped and
        // buildEmptyAggregation: no document)
        (BuilderKind::Join { children, .. }, ShardAgg::Single { doc_count, aggs }) => {
            single(b, if *children { SingleKind::Children } else { SingleKind::Parent }, *doc_count, aggs, empty)?
        }
        // TimeSeriesAggregator.buildAggregations: the series in key order
        // (buildEmptyAggregation: not keyed, no series)
        (BuilderKind::TimeSeries { size, .. }, ShardAgg::TimeSeries(t)) => InternalBody::TimeSeries {
            keyed: t.keyed && !empty,
            buckets: if empty {
                Vec::new()
            } else {
                t.buckets
                    .iter()
                    .map(|(key, doc_count, subs)| {
                        Ok(TimeSeriesBucket { key: key.clone(), doc_count: *doc_count as i64, aggs: results_of(&b.subs, subs, false)? })
                    })
                    .collect::<Result<_, EsException>>()?
            },
            size: *size,
        },
        (BuilderKind::Global, ShardAgg::Single { doc_count, aggs }) => single(b, SingleKind::Global, *doc_count, aggs, empty)?,
        (BuilderKind::WeightedAvg { format: requested, .. }, ShardAgg::WeightedAvg { sum, weight, format }) => {
            InternalBody::WeightedAvg { format: wire_format(*format, requested.as_deref())?, sum: *sum, weight: *weight }
        }
        // AdjacencyMatrixAggregator.buildAggregations: the non-empty
        // filters' and intersections' buckets
        (BuilderKind::Adjacency { .. }, ShardAgg::Adjacency(list)) => InternalBody::Adjacency(
            list.iter()
                .map(|(key, count, subs)| {
                    Ok(FiltersBucket { key: Some(key.clone()), doc_count: *count as i64, aggs: results_of(&b.subs, subs, empty)? })
                })
                .collect::<Result<Vec<_>, EsException>>()?,
        ),
        (BuilderKind::Composite(c), ShardAgg::Composite(s)) => InternalBody::Composite(Box::new(shard_composite(b, c, s, empty)?)),
        (BuilderKind::Nested(_), ShardAgg::Single { doc_count, aggs }) => single(b, SingleKind::Nested, *doc_count, aggs, empty)?,
        (BuilderKind::ReverseNested(_), ShardAgg::Single { doc_count, aggs }) => {
            single(b, SingleKind::ReverseNested, *doc_count, aggs, empty)?
        }
        (BuilderKind::Sampler(_), ShardAgg::Single { doc_count, aggs }) => single(b, SingleKind::Sampler, *doc_count, aggs, empty)?,
        (BuilderKind::Diversified { .. }, ShardAgg::Single { doc_count, aggs }) => {
            // DiversifiedAggregatorFactory.createUnmapped: an UnmappedSampler,
            // without sub-aggregations; the shard result here holds none
            // either, so a diversified sampler without sub-aggregations
            // cannot tell an unmapped field from a mapped one on a shard
            // without documents
            if b.subs.aggs.is_empty() {
                return Err(not_supported(&format!("the diversified_sampler [{}] without sub-aggregations", b.name)));
            }
            if aggs.is_empty() {
                InternalBody::Single { kind: SingleKind::UnmappedSampler, doc_count: *doc_count as i64, aggs: Vec::new() }
            } else {
                single(b, SingleKind::Sampler, *doc_count, aggs, empty)?
            }
        }
        (BuilderKind::Filters(f), ShardAgg::Filters(list)) => {
            // FiltersAggregator.buildAggregations: the filters' buckets in
            // order, then the other bucket's
            let keys: Vec<&str> =
                f.filters.iter().map(|(k, _)| k.as_str()).chain(f.other_bucket.then_some(f.other_bucket_key.as_str())).collect();
            if keys.len() != list.len() {
                return Err(EsException::internal(format!("{} buckets for the {} of filters [{}]", list.len(), keys.len(), b.name)));
            }
            let buckets = keys
                .into_iter()
                .zip(list)
                .map(|(key, (count, subs))| {
                    Ok(FiltersBucket { key: Some(key.to_string()), doc_count: *count as i64, aggs: results_of(&b.subs, subs, empty)? })
                })
                .collect::<Result<Vec<_>, EsException>>()?;
            InternalBody::Filters { keyed: f.keyed, keyed_bucket: f.keyed_bucket, buckets }
        }
        (BuilderKind::Range(r), ShardAgg::Range(sr)) => {
            let format = match sr.format {
                super::range::RangeFormat::Numeric(f) => hist_format(f, &r.source)?,
                super::range::RangeFormat::Boolean => DocValueFormat::Bool,
            };
            if sr.ranges.len() != sr.buckets.len() {
                return Err(EsException::internal(format!("{} buckets for the {} ranges of [{}]", sr.buckets.len(), sr.ranges.len(), b.name)));
            }
            let buckets = sr
                .ranges
                .iter()
                .zip(&sr.buckets)
                .map(|(range, (count, subs))| {
                    Ok(RangeBucket {
                        key: range.key.clone(),
                        from: range.original_from,
                        to: range.original_to,
                        doc_count: *count as i64,
                        aggs: results_of(&b.subs, subs, empty)?,
                    })
                })
                .collect::<Result<Vec<_>, EsException>>()?;
            InternalBody::Range { date: r.date, format, keyed: r.keyed, buckets }
        }
        // BinaryRangeAggregator.buildAggregations: each range's bucket, with
        // its key and encoded bounds, in the ranges' sorted order
        (BuilderKind::IpRange { keyed, .. }, ShardAgg::IpRange(s)) => {
            if s.ranges.len() != s.buckets.len() {
                return Err(EsException::internal(format!("{} buckets for the {} ranges of [{}]", s.buckets.len(), s.ranges.len(), b.name)));
            }
            let buckets = s
                .ranges
                .iter()
                .zip(&s.buckets)
                .map(|(range, (count, subs))| {
                    let (key, from, to) = range.parts();
                    Ok(IpRangeBucket {
                        key: key.map(str::to_string),
                        from: from.map(|f| f.to_vec()),
                        to: to.map(|t| t.to_vec()),
                        doc_count: *count as i64,
                        aggs: results_of(&b.subs, subs, empty)?,
                    })
                })
                .collect::<Result<Vec<_>, EsException>>()?;
            InternalBody::IpRange { format: DocValueFormat::Ip, keyed: *keyed, buckets }
        }
        // GeoBoundsAggregator.buildAggregation
        (BuilderKind::GeoBounds { wrap_longitude, .. }, ShardAgg::GeoBounds { top, bottom, pos_left, pos_right, neg_left, neg_right }) => {
            InternalBody::GeoBounds {
                top: *top,
                bottom: *bottom,
                pos_left: *pos_left,
                pos_right: *pos_right,
                neg_left: *neg_left,
                neg_right: *neg_right,
                wrap_longitude: *wrap_longitude,
            }
        }
        // GeoCentroidAggregator.buildAggregation: the mean of the points
        (BuilderKind::GeoCentroid(_), ShardAgg::GeoCentroid { centroid, count }) => {
            InternalBody::GeoCentroid { centroid: *centroid, count: *count as i64 }
        }
        // GeoGridAggregator.buildAggregations: the shard's top cells through
        // a BucketPriorityQueue, by doc count then cell id, descending
        (BuilderKind::GeoGrid(g), ShardAgg::GeoGrid { buckets }) => {
            let mut buckets = buckets
                .iter()
                .map(|bk| Ok(GeoGridBucket { hash: bk.key, doc_count: bk.count as i64, aggs: results_of(&b.subs, &bk.subs, empty)? }))
                .collect::<Result<Vec<_>, EsException>>()?;
            buckets.sort_by(|x, y| y.doc_count.cmp(&x.doc_count).then(y.hash.cmp(&x.hash)));
            InternalBody::GeoGrid { tile: g.tile, required_size: g.size, buckets }
        }
        // RangeAggregator.buildAggregations over the distances, as
        // InternalGeoDistance
        (BuilderKind::GeoDistance(d), ShardAgg::Range(sr)) => {
            if sr.ranges.len() != sr.buckets.len() {
                return Err(EsException::internal(format!("{} buckets for the {} ranges of [{}]", sr.buckets.len(), sr.ranges.len(), b.name)));
            }
            let buckets = sr
                .ranges
                .iter()
                .zip(&sr.buckets)
                .map(|(range, (count, subs))| {
                    Ok(RangeBucket {
                        key: range.key.clone(),
                        from: range.original_from,
                        to: range.original_to,
                        doc_count: *count as i64,
                        aggs: results_of(&b.subs, subs, empty)?,
                    })
                })
                .collect::<Result<Vec<_>, EsException>>()?;
            // InternalGeoDistance's buckets and result are RAW whatever the
            // config's format (an unmapped field's would be GEOHASH)
            InternalBody::GeoDistance { format: DocValueFormat::Raw, keyed: d.keyed, buckets }
        }
        // IpPrefixAggregator.buildAggregations: the subnets in key order,
        // each with the prefix's family, length and key form
        (BuilderKind::IpPrefix(p), ShardAgg::IpPrefix(s)) => {
            let buckets = s
                .buckets
                .iter()
                .map(|(key, count, subs)| {
                    Ok(IpPrefixBucket {
                        key: key.clone(),
                        is_ipv6: p.is_ipv6,
                        prefix_length: p.prefix_length,
                        append_prefix_length: p.append_prefix_length,
                        doc_count: *count as i64,
                        aggs: results_of(&b.subs, subs, empty)?,
                    })
                })
                .collect::<Result<Vec<_>, EsException>>()?;
            InternalBody::IpPrefix { format: DocValueFormat::Ip, keyed: p.keyed, min_doc_count: p.min_doc_count, buckets }
        }
        // CardinalityAggregator.buildAggregation: a clone of the bucket's
        // sketch, none when it counted nothing (and buildEmptyAggregation)
        (BuilderKind::Cardinality { .. }, ShardAgg::Cardinality(counts)) => InternalBody::Cardinality {
            format: DocValueFormat::Raw,
            counts: counts.as_deref().filter(|_| !empty).map(wire_counts),
        },
        // TDigestPercentilesAggregator.buildAggregation (and
        // TDigestPercentileRanksAggregator's): the shard's state, compressed
        // by the result's constructor, none when it collected nothing
        (BuilderKind::Percentiles(p), ShardAgg::Digest { format, digest }) => {
            let (compression, hint) = match &p.config {
                None => (DEFAULT_COMPRESSION, None),
                Some(PercentilesConfig::TDigest { compression, hint }) => (*compression, *hint),
                Some(PercentilesConfig::Hdr { .. }) => {
                    return Err(EsException::internal(format!("an hdr aggregation [{}] gave a t-digest", b.name)));
                }
            };
            let state = digest
                .as_deref()
                .filter(|_| !empty)
                .map(|d| DigestState { kind: digest_type(hint), compression, digest: d.clone() });
            InternalBody::Percentiles {
                ranks: p.ranks,
                format: wire_format(*format, p.source.format.as_deref())?,
                keys: p.values.clone(),
                state,
                keyed: p.keyed,
            }
        }
        // HDRPercentilesAggregator.buildAggregation (and
        // HDRPercentileRanksAggregator's): the shard's histogram, none when
        // it recorded nothing
        (BuilderKind::Percentiles(p), ShardAgg::Hdr { format, histogram }) => InternalBody::Hdr {
            ranks: p.ranks,
            format: wire_format(*format, p.source.format.as_deref())?,
            keys: p.values.clone(),
            state: histogram.as_deref().filter(|_| !empty).map(|h| HdrState(h.clone())),
            keyed: p.keyed,
        },
        // MedianAbsoluteDeviationAggregator.buildAggregation: the shard's
        // sketch, or buildEmptyAggregation's fresh one, and its deviation
        (BuilderKind::Mad { source, compression, hint }, ShardAgg::Digest { format, digest }) => {
            let kind = digest_type(*hint);
            let mut sketch = match digest.as_deref().filter(|_| !empty) {
                Some(d) => DigestState { kind, compression: *compression, digest: d.clone() },
                None => DigestState { kind, compression: *compression, digest: fresh_digest(kind, *compression) },
            };
            let value = mad_value(&mut sketch)?;
            InternalBody::Mad { format: wire_format(*format, source.format.as_deref())?, sketch, value }
        }
        (BuilderKind::TopHits(t), ShardAgg::TopHits(shard)) => InternalBody::TopHits(Box::new(shard_top_hits(t, shard, empty)?)),
        _ => return Err(EsException::internal(format!("the aggregation [{}] gave a result of another kind", b.name))),
    };
    Ok(InternalAggregation { name: b.name.clone(), metadata: b.metadata.clone(), body })
}

/// TopHitsAggregator.buildAggregation: a bucket's top docs (FieldDocs
/// under a sort, by the shard's merged sort fields), its max score and
/// its fetched hits, each with its score and, sorted, its sort values; a
/// bucket that collected nothing builds buildEmptyAggregation's result
/// (no docs, a total of 0, the sort fields kept, hits with a max score of
/// 0). The hits' shard is set
/// once the shard's results are built (`set_targets`).
fn shard_top_hits(t: &TopHitsBuilder, shard: &super::top_hits::ShardTopHits, empty: bool) -> Result<TopHitsResult, EsException> {
    let sort_fields = shard.sort.as_ref().map(|s| s.merge_sort_fields()).transpose()?;
    // (the fetch has let the collected docs go; their count stays)
    if empty || shard.total == 0 {
        return Ok(TopHitsResult {
            from: t.from,
            size: t.size,
            top_docs: TopHitsDocs { total: 0, lower_bound: false, max_score: f32::NAN, sort_fields, docs: Vec::new() },
            // SearchHits.EMPTY_WITH_TOTAL_HITS: a max score of 0
            hits: SearchHits { total: Some((0, false)), max_score: 0.0, hits: Vec::new() },
        });
    }
    let sorted = sort_fields.is_some();
    let mut docs = Vec::with_capacity(shard.hits.len());
    let mut hits = Vec::with_capacity(shard.hits.len());
    for h in &shard.hits {
        let raw: Vec<SortFieldValue> = if sorted { h.values.iter().map(crate::sort::SortValue::wire).collect() } else { Vec::new() };
        let mut hit = crate::remote_search::top_hit(&format!("{}{}", h.head, h.tail))?;
        hit.score = h.score;
        if sorted {
            hit.sort_formatted = h.values.iter().zip(&h.formatted).map(|(v, f)| formatted_sort_value(v, f)).collect::<Result<_, _>>()?;
            hit.sort_raw = raw.clone();
        }
        docs.push(TopHitsDoc { doc: h.doc, score: h.score, fields: raw });
        hits.push(hit);
    }
    let total = shard.total as i64;
    Ok(TopHitsResult {
        from: t.from,
        size: t.size,
        top_docs: TopHitsDocs { total, lower_bound: false, max_score: shard.max_score, sort_fields, docs },
        hits: SearchHits { total: Some((total, false)), max_score: shard.max_score, hits },
    })
}

/// DocValueFormat.formatSortValue's object for a raw sort value, from
/// what this node printed of it: a String (a BytesRef formatted, a date
/// with a requested format), null (a missing value, a date's missing
/// marker), a number as the raw value is unless the format changed it
/// (an unsigned long's: a Long, or a BigInteger past Long.MAX_VALUE)
fn formatted_sort_value(raw: &crate::sort::SortValue, printed: &str) -> Result<SortFieldValue, EsException> {
    use crate::sort::SortValue;
    let value: serde_json::Value =
        serde_json::from_str(printed).map_err(|e| EsException::internal(format!("a printed sort value [{printed}]: {e}")))?;
    Ok(match value {
        serde_json::Value::String(s) => SortFieldValue::String(s),
        serde_json::Value::Null => SortFieldValue::Null,
        serde_json::Value::Bool(b) => SortFieldValue::Bool(b),
        serde_json::Value::Number(_) => match raw {
            SortValue::Long(l) if printed != l.to_string() => match printed.parse::<i64>() {
                Ok(l) => SortFieldValue::Long(l),
                Err(_) => SortFieldValue::BigInteger(printed.to_string()),
            },
            other => other.wire(),
        },
        other => return Err(not_supported(&format!("a sort value formatted as {other}"))),
    })
}

/// PercentilesConfig.TDigest.DEFAULT_COMPRESSION
const DEFAULT_COMPRESSION: f64 = 100.0;

/// TDigestState.create(compression, hint): HYBRID, AVL_TREE for
/// high_accuracy (id 1); no hint reads the unregistered
/// search.aggs.tdigest_execution_hint setting's default
fn digest_type(hint: Option<i32>) -> DigestType {
    if hint == Some(1) {
        DigestType::AvlTree
    } else {
        DigestType::Hybrid
    }
}

/// TDigestState's constructor: the digest of its type
fn fresh_digest(kind: DigestType, compression: f64) -> core_codec_lucene::tdigest::TDigest {
    use core_codec_lucene::tdigest::TDigest;
    match kind {
        DigestType::Hybrid => TDigest::hybrid(compression),
        DigestType::AvlTree => TDigest::avl_tree(compression),
        DigestType::Merging => TDigest::merging(compression),
        DigestType::Sorting => TDigest::sorting(),
    }
}

/// InternalMedianAbsoluteDeviation's constructor: the deviation (NaN for
/// an empty sketch), which merges what the sketch buffered
fn mad_value(sketch: &mut DigestState) -> Result<f64, EsException> {
    Ok(super::percentiles::mad_of(&mut sketch.digest).map_err(|e| EsException::internal(e.reason))?.unwrap_or(f64::NAN))
}

/// AbstractHyperLogLogPlusPlus.writeTo's state of a sketch
fn wire_counts(h: &super::cardinality::Hll) -> CardinalityCounts {
    let sketch = match h.sketch() {
        super::cardinality::Sketch::Linear(hashes) => CardinalitySketch::Linear(hashes),
        super::cardinality::Sketch::Registers(r) => CardinalitySketch::Registers(r.to_vec()),
    };
    CardinalityCounts { precision: h.precision(), sketch }
}

/// The DocValueFormat of a values source's format (a Decimal's pattern is
/// the requested format)
fn wire_format(f: Format, requested: Option<&str>) -> Result<DocValueFormat, EsException> {
    Ok(match f {
        Format::Raw => DocValueFormat::Raw,
        Format::Boolean => DocValueFormat::Bool,
        // DateFieldType.docValueFormat: in UTC, always in milliseconds
        Format::Date(df) => DocValueFormat::DateTime {
            pattern: df.pattern().to_string(),
            locale: es_data::date::locale_string(df.locale()).to_string(),
            zone: "Z".to_string(),
            nanos: false,
            format_sort_values: false,
        },
        Format::Decimal(_) => match requested {
            Some(p) => DocValueFormat::Decimal(p.to_string()),
            None => return Err(EsException::internal("a decimal format without its pattern")),
        },
    })
}

/// CompositeAggregator.buildAggregations: the shard's buckets in key
/// order with the sources' formats, the last bucket's key the after key,
/// whether the collection ended early (composite::sorted_docs).
fn shard_composite(
    b: &AggregationBuilder,
    c: &es_transport::aggregations::CompositeBuilder,
    s: &super::composite::ShardComposite,
    empty: bool,
) -> Result<InternalComposite, EsException> {
    use super::composite::{Part, PartFormat};
    use es_transport::aggregations::CompositeSourceKind;
    let (formats, buckets) = s.parts();
    if formats.len() != c.sources.len() {
        return Err(EsException::internal(format!("{} formats for the {} sources of [{}]", formats.len(), c.sources.len(), b.name)));
    }
    let formats = formats
        .iter()
        .zip(&c.sources)
        .map(|(f, source)| {
            Ok(match f {
                PartFormat::Raw => DocValueFormat::Raw,
                PartFormat::Boolean => DocValueFormat::Bool,
                PartFormat::Ip => DocValueFormat::Ip,
                PartFormat::Tsid => DocValueFormat::Tsid,
                // DateHistogramValuesSourceBuilder: the source's time zone
                PartFormat::Date { f, nanos, .. } => DocValueFormat::DateTime {
                    pattern: f.pattern().to_string(),
                    locale: es_data::date::locale_string(f.locale()).to_string(),
                    zone: match &source.kind {
                        CompositeSourceKind::DateHistogram { time_zone: Some(z), .. } => z.clone(),
                        _ => "Z".to_string(),
                    },
                    nanos: *nanos,
                    format_sort_values: false,
                },
                PartFormat::RoutingHash | PartFormat::GeoTile => {
                    return Err(not_supported(&format!("the keys of the [{}] source of the composite [{}]", source.name, b.name)))
                }
            })
        })
        .collect::<Result<Vec<_>, EsException>>()?;
    let key = |k: &[Part]| -> Vec<Generic> {
        k.iter()
            .map(|p| match p {
                Part::Missing => Generic::Null,
                Part::Long(v) => Generic::Long(*v),
                Part::Double(v) => Generic::Double(sortable_long_to_double(*v)),
                Part::Bytes(bytes) => Generic::BytesRef(bytes.clone()),
            })
            .collect()
    };
    let buckets = buckets
        .iter()
        .map(|bk| {
            Ok(CompositeBucket {
                key: key(&bk.key),
                formats: formats.clone(),
                doc_count: bk.count as i64,
                aggs: results_of(&b.subs, &bk.subs, empty)?,
            })
        })
        .collect::<Result<Vec<_>, EsException>>()?;
    Ok(InternalComposite {
        size: c.size,
        source_names: c.sources.iter().map(|s| s.name.clone()).collect(),
        reverse_muls: c.sources.iter().map(|s| if s.order == 1 { -1 } else { 1 }).collect(),
        missing_orders: c.sources.iter().map(|s| s.missing_order).collect(),
        after_key: buckets.last().map(|b| b.key.clone()),
        formats,
        buckets,
        early_terminated: s.early_terminated(),
    })
}

/// InternalBucket.compareKey: by each part, a null one placed by its
/// missing order, the others by compareTo times the reverse mul. Parts of
/// different classes (one source over fields of different types in the
/// indices searched) fail as the cast in `a`'s compareTo does.
fn composite_key_cmp(a: &[Generic], b: &[Generic], reverse_muls: &[i32], missing_orders: &[usize]) -> Result<Ordering, EsException> {
    // the class and, for the message, its module and loader
    fn class(g: &Generic) -> (&'static str, &'static str) {
        match g {
            Generic::Long(_) => ("java.lang.Long", "java.base of loader 'bootstrap'"),
            Generic::Double(_) => ("java.lang.Double", "java.base of loader 'bootstrap'"),
            _ => ("org.apache.lucene.util.BytesRef", "org.apache.lucene.core@10.5.2 of loader 'app'"),
        }
    }
    // MissingOrder.compareAnyValueToMissing: DEFAULT the reverse mul,
    // FIRST 1, LAST -1
    let any_to_missing = |i: usize| match missing_orders[i] {
        1 => 1,
        2 => -1,
        _ => reverse_muls[i],
    };
    for i in 0..a.len() {
        let c = match (&a[i], &b[i]) {
            (Generic::Null, Generic::Null) => 0,
            (Generic::Null, _) => -any_to_missing(i),
            (_, Generic::Null) => any_to_missing(i),
            (Generic::Long(x), Generic::Long(y)) => x.cmp(y) as i32 * reverse_muls[i],
            (Generic::Double(x), Generic::Double(y)) => java_double_compare(*x, *y) as i32 * reverse_muls[i],
            (Generic::BytesRef(x), Generic::BytesRef(y)) => x.cmp(y) as i32 * reverse_muls[i],
            // Comparable.compareTo casts its argument to the receiver's class
            (x, y) => {
                let ((target, target_module), (other, other_module)) = (class(x), class(y));
                let modules = if target_module == other_module {
                    format!("{other} and {target} are in module {target_module}")
                } else {
                    format!("{other} is in module {other_module}; {target} is in module {target_module}")
                };
                return Err(EsException {
                    status: 500,
                    ..EsException::java("class_cast_exception", format!("class {other} cannot be cast to class {target} ({modules})"))
                });
            }
        };
        if c != 0 {
            return Ok(c.cmp(&0));
        }
    }
    Ok(Ordering::Equal)
}

/// InternalComposite.formatsForBuckets: for each source, the format of the
/// last bucket with a key for it (a null key is never formatted)
fn formats_for_buckets(buckets: &[CompositeBucket], default: &[DocValueFormat]) -> Vec<DocValueFormat> {
    let Some(last) = buckets.last() else { return default.to_vec() };
    let mut result = last.formats.clone();
    for (i, slot) in result.iter_mut().enumerate() {
        if let Some(b) = buckets.iter().rev().find(|b| !matches!(b.key[i], Generic::Null)) {
            *slot = b.formats[i].clone();
        }
    }
    result
}

/// InternalSingleBucketAggregation: the bucket's doc count and
/// sub-aggregations
fn single(b: &AggregationBuilder, kind: SingleKind, doc_count: u64, aggs: &[ShardAgg], empty: bool) -> Result<InternalBody, EsException> {
    Ok(InternalBody::Single { kind, doc_count: doc_count as i64, aggs: results_of(&b.subs, aggs, empty)? })
}

/// The zone of a values source's results: its time zone's id as the
/// coordinating node sent it (ZoneId.getId), UTC's ("Z") without one
fn zone_id(source: &ValuesSource) -> String {
    source.time_zone.clone().unwrap_or_else(|| "Z".to_string())
}

/// The DocValueFormat of a histogram's keys
fn hist_format(f: HistFormat, source: &ValuesSource) -> Result<DocValueFormat, EsException> {
    Ok(match f {
        HistFormat::Raw => DocValueFormat::Raw,
        HistFormat::Date(df, _) => DocValueFormat::DateTime {
            pattern: df.pattern().to_string(),
            locale: es_data::date::locale_string(df.locale()).to_string(),
            zone: zone_id(source),
            nanos: false,
            format_sort_values: false,
        },
        HistFormat::Decimal(_) => match &source.format {
            Some(p) => DocValueFormat::Decimal(p.clone()),
            None => return Err(EsException::internal("a decimal format without its pattern")),
        },
    })
}

/// AbstractHistogramAggregator.buildAggregations: the buckets by key
/// ascending (whatever the order) and, with min_doc_count 0, the
/// EmptyBucketInfo of the interval, offset, extended bounds (open bounds
/// infinite, inverted) and the sub-aggregations' empty results
fn shard_histogram(
    b: &AggregationBuilder,
    h: &HistogramBuilder,
    format: HistFormat,
    buckets: &[Bucket<i64>],
    empty_aggs: Option<&[ShardAgg]>,
    empty: bool,
) -> Result<InternalHistogram, EsException> {
    let empty_info = match (h.min_doc_count, empty_aggs) {
        (0, Some(aggs)) => Some(HistogramEmpty {
            interval: h.interval,
            offset: h.offset,
            min_bound: h.extended_bounds.and_then(|e| e.min).unwrap_or(f64::INFINITY),
            max_bound: h.extended_bounds.and_then(|e| e.max).unwrap_or(f64::NEG_INFINITY),
            aggs: results_of(&b.subs, aggs, true)?,
        }),
        (0, None) => return Err(EsException::internal(format!("the histogram [{}] without its empty bucket info", b.name))),
        _ => None,
    };
    let buckets = buckets
        .iter()
        .map(|x| {
            Ok(HistogramBucket {
                key: sortable_long_to_double(x.key),
                doc_count: x.count as i64,
                aggs: results_of(&b.subs, &x.subs, empty)?,
            })
        })
        .collect::<Result<Vec<_>, EsException>>()?;
    Ok(InternalHistogram {
        order: h.order.clone(),
        min_doc_count: h.min_doc_count,
        empty: empty_info,
        format: hist_format(format, &h.source)?,
        keyed: h.keyed,
        buckets,
    })
}

/// DateTimeUnit's ids
fn unit_id(unit: DateTimeUnit) -> u8 {
    match unit {
        DateTimeUnit::WeekOfWeekyear => 1,
        DateTimeUnit::YearOfCentury => 2,
        DateTimeUnit::QuarterOfYear => 3,
        DateTimeUnit::MonthOfYear => 4,
        DateTimeUnit::DayOfMonth => 5,
        DateTimeUnit::HourOfDay => 6,
        DateTimeUnit::MinuteOfHour => 7,
        DateTimeUnit::SecondOfMinute => 8,
        DateTimeUnit::YearsOfCentury => 9,
        DateTimeUnit::MonthsOfYear => 10,
    }
}

/// DateIntervalWrapper.createRounding, without its offset: a calendar
/// interval's TimeUnitRounding, a fixed interval's TimeIntervalRounding,
/// in the time zone
fn date_rounding(d: &DateHistogramBuilder) -> Result<Rounding, EsException> {
    let expr = d.interval.as_deref().unwrap_or_default();
    let zone = zone_id(&d.source);
    match d.interval_type {
        IntervalType::Calendar => DateTimeUnit::of_calendar_interval(expr)
            .map(|u| Rounding::TimeUnit { unit: unit_id(u), zone })
            .ok_or_else(|| EsException::internal(format!("the calendar interval [{expr}]"))),
        IntervalType::Fixed => es_index::settings::parse_time_value(expr, "date_histogram.fixedInterval")
            .map(|interval| Rounding::TimeInterval { interval, zone }),
        IntervalType::None => Err(EsException::internal(format!("the date histogram interval [{expr}]"))),
    }
}

/// DateHistogramAggregator.buildAggregations: the buckets by key
/// ascending, the rounding's offset and, with min_doc_count 0, the
/// EmptyBucketInfo of the rounding without its offset, the
/// sub-aggregations' empty results and the parsed, rounded extended
/// bounds. (downsampledResultsOffset: the time zone offsets over
/// downsampled indices are not applied here.)
fn shard_date_histogram(
    b: &AggregationBuilder,
    d: &DateHistogramBuilder,
    format: HistFormat,
    buckets: &[Bucket<i64>],
    empty_aggs: Option<&[ShardAgg]>,
    bounds: Option<(Option<i64>, Option<i64>)>,
    empty: bool,
) -> Result<InternalDateHistogram, EsException> {
    let empty_info = match (d.min_doc_count, empty_aggs) {
        (0, Some(aggs)) => Some(DateHistogramEmpty {
            rounding: date_rounding(d)?,
            aggs: results_of(&b.subs, aggs, true)?,
            bounds: bounds.map(|(min, max)| LongBounds { min, max, min_text: None, max_text: None }),
        }),
        (0, None) => return Err(EsException::internal(format!("the date histogram [{}] without its empty bucket info", b.name))),
        _ => None,
    };
    let buckets = buckets
        .iter()
        .map(|x| Ok(DateHistogramBucket { key: x.key, doc_count: x.count as i64, aggs: results_of(&b.subs, &x.subs, empty)? }))
        .collect::<Result<Vec<_>, EsException>>()?;
    Ok(InternalDateHistogram {
        order: d.order.clone(),
        min_doc_count: d.min_doc_count,
        empty: empty_info,
        offset: d.offset,
        format: hist_format(format, &d.source)?,
        keyed: d.keyed,
        downsampled_results_offset: false,
        buckets,
    })
}

/// AutoDateHistogramAggregator.buildAggregations (and
/// buildEmptyAggregation, `empty`: no bucket, the first rounding): the
/// roundings buildRoundings gives from the minimum interval, each a
/// TimeUnitRounding in the values source's time zone, the rounding the
/// shard reached, the buckets by key ascending, the sub-aggregations'
/// empty results and an inner interval of 1
fn shard_auto_date_histogram(
    b: &AggregationBuilder,
    ad: &AutoDateHistogramBuilder,
    format: HistFormat,
    buckets: &[Bucket<i64>],
    idx: usize,
    empty_aggs: &[ShardAgg],
    empty: bool,
) -> Result<InternalAutoDateHistogram, EsException> {
    use super::auto_date_histogram::ROUNDINGS;
    // buildRoundings: sliced from the rounding the minimum interval names
    let first = ad.minimum_interval.as_deref().and_then(|m| ROUNDINGS.iter().position(|i| i.name == m)).unwrap_or(0);
    let zone = zone_id(&ad.source);
    let roundings = ROUNDINGS[first..]
        .iter()
        .map(|i| AutoRoundingInfo {
            rounding: Rounding::TimeUnit { unit: unit_id(i.unit), zone: zone.clone() },
            rough_estimate_millis: i.rough,
            inner_intervals: i.inner.to_vec(),
            abbreviation: i.abbreviation.to_string(),
            unit: i.name.to_string(),
        })
        .collect();
    let buckets = if empty {
        Vec::new()
    } else {
        buckets
            .iter()
            .map(|x| Ok(DateHistogramBucket { key: x.key, doc_count: x.count as i64, aggs: results_of(&b.subs, &x.subs, false)? }))
            .collect::<Result<Vec<_>, EsException>>()?
    };
    Ok(InternalAutoDateHistogram {
        roundings,
        rounding_idx: if empty { 0 } else { idx as i32 },
        empty_aggs: results_of(&b.subs, empty_aggs, true)?,
        format: hist_format(format, &ad.source)?,
        buckets,
        target_buckets: ad.num_buckets,
        inner_interval: 1,
    })
}

/// The significant terms aggregators' buildAggregations (and
/// buildEmptyAggregation, `empty`: no subset and no bucket): the shard's
/// queue best first, each bucket scored with the shard's sizes; an
/// unmapped field's UnmappedSignificantTerms
fn shard_significant(
    b: &AggregationBuilder,
    x: &ShardSig,
    thresholds: BucketCountThresholds,
    heuristic: SignificanceHeuristic,
    requested: Option<&str>,
    empty: bool,
) -> Result<InternalBody, EsException> {
    let mapped = match x.keys {
        None => None,
        Some(keys) => {
            let scorer = heuristic_of(heuristic);
            let (long, format) = match keys {
                Keys::Bytes(f) => (false, key_format(f)?),
                Keys::Long(f) => (true, wire_format(f, requested)?),
            };
            let buckets = if empty {
                Vec::new()
            } else {
                x.buckets
                    .iter()
                    .map(|bk| {
                        let score =
                            scorer.score(bk.subset_df, x.subset_size, bk.superset_df, x.superset_size).map_err(crate::action::dsl_exception)?;
                        Ok(SignificantBucket {
                            key: match &bk.key {
                                SigKey::Bytes(t) => SignificantKey::Bytes(t.clone()),
                                SigKey::Long(v) => SignificantKey::Long(*v),
                            },
                            key_text: bk.key_text.clone(),
                            subset_df: bk.subset_df,
                            superset_df: bk.superset_df,
                            score,
                            aggs: results_of(&b.subs, &bk.subs, false)?,
                        })
                    })
                    .collect::<Result<Vec<_>, EsException>>()?
            };
            Some(SignificantTerms {
                long,
                format,
                subset_size: if empty { 0 } else { x.subset_size },
                superset_size: x.superset_size,
                heuristic,
                buckets,
            })
        }
    };
    Ok(InternalBody::Significant(Box::new(InternalSignificant {
        required_size: thresholds.required_size,
        min_doc_count: thresholds.min_doc_count,
        mapped,
    })))
}

/// AbstractRareTermsAggregator.ORDER: count ascending, then key ascending
fn rare_order() -> BucketOrder {
    BucketOrder::Compound(vec![BucketOrder::CountAsc, BucketOrder::KeyAsc])
}

/// AbstractRareTermsAggregator.newFilter: a SetBackedScalingCuckooFilter
/// of threshold 10000, its cuckoo filters' capacity
/// (SetBackedScalingCuckooFilter.FILTER_CAPACITY) and the builder's
/// precision, which a data node has at its default (the request does not
/// carry it); the hashes as its HashSet iterates them
fn rare_filter(hashes: impl IntoIterator<Item = i64>) -> RareFilter {
    RareFilter { threshold: 10_000, capacity: 1_000_000, fpp: 0.001, hashes: java_long_set(hashes) }
}

/// The iteration order of a `Sets.newHashSetWithExpectedSize(10000)` of
/// Longs given its insertions: 16384 slots, which a set of at most 10,000
/// hashes never outgrows (past that the filter turns into cuckoo filters,
/// DIVERGENCES D-0093), each value appended to its slot's chain (a chain
/// of 9 would turn into a tree, which a set this sparse does not reach in
/// practice), a value already held left in place
fn java_long_set(values: impl IntoIterator<Item = i64>) -> Vec<i64> {
    let mut seen = std::collections::HashSet::new();
    let mut set: Vec<i64> = values.into_iter().filter(|v| seen.insert(*v)).collect();
    let slot = |v: i64| {
        // Long.hashCode, then HashMap.hash and the slot
        let h = (v ^ ((v as u64) >> 32) as i64) as i32 as u32;
        (h ^ (h >> 16)) & 16383
    };
    set.sort_by_key(|v| slot(*v));
    set
}

/// The rare terms aggregators' buildAggregations: the shard's rare buckets
/// (in ORDER) and its filter of the frequent terms; buildEmptyAggregation
/// (`empty`): no bucket, an empty filter and a max_doc_count of 0, as it
/// passes; an unmapped field's UnmappedRareTerms (its max_doc_count 0)
fn shard_rare(b: &AggregationBuilder, rt: &RareTermsBuilder, x: &ShardRare, empty: bool) -> Result<InternalBody, EsException> {
    let rare = |mapped: Option<WireRare>, max_doc_count: i64| {
        InternalBody::RareTerms(Box::new(InternalRare { order: rare_order(), max_doc_count, mapped }))
    };
    let (long, format, buckets) = match &x.keys {
        // RareTermsAggregatorFactory.createUnmapped: new
        // UnmappedRareTerms(name, metadata), a max_doc_count of 0
        RareKeys::Unmapped => return Ok(rare(None, 0)),
        RareKeys::Bytes(f, buckets) => {
            let buckets = buckets
                .iter()
                .map(|bk| {
                    Ok(RareBucket {
                        doc_count: bk.count as i64,
                        aggs: results_of(&b.subs, &bk.subs, false)?,
                        key: SignificantKey::Bytes(bk.key.clone()),
                        key_text: f.format(&bk.key).map_err(crate::action::dsl_exception)?,
                    })
                })
                .collect::<Result<Vec<_>, EsException>>()?;
            (false, key_format(*f)?, buckets)
        }
        RareKeys::Long(f, buckets) => {
            let buckets = buckets
                .iter()
                .map(|bk| {
                    Ok(RareBucket {
                        doc_count: bk.count as i64,
                        aggs: results_of(&b.subs, &bk.subs, false)?,
                        key: SignificantKey::Long(bk.key),
                        key_text: String::new(),
                    })
                })
                .collect::<Result<Vec<_>, EsException>>()?;
            (true, wire_format(*f, rt.source.format.as_deref())?, buckets)
        }
    };
    if empty {
        return Ok(rare(Some(WireRare { long, format, buckets: Vec::new(), filter: rare_filter([]) }), 0));
    }
    let filter = rare_filter(x.frequent.iter().map(|h| *h as i64));
    Ok(rare(Some(WireRare { long, format, buckets, filter }), x.max_doc_count))
}

/// InternalMappedRareTerms' leader reducer: the results that can lead
/// (mapped) of the leader's class, their buckets grouped by getKey() (a
/// string term's text, a long term's value) in a `new HashMap<>()` filled
/// by computeIfAbsent, their filters merged into a new one in result
/// order; then in the map's order each group's bucket reduced and kept
/// when it stays at most max_doc_count and the filter does not hold its
/// term, or its term added to the filter when it went over; the kept
/// buckets sorted by ORDER
fn reduce_rare(aggs: Vec<InternalAggregation>) -> Result<InternalAggregation, EsException> {
    #[derive(PartialEq)]
    enum Key {
        Text(String),
        Long(i64),
    }
    let name = aggs[0].name.clone();
    let metadata = aggs[0].metadata.clone();
    let InternalBody::RareTerms(this) = &aggs[0].body else { unreachable!("rare terms") };
    let (order, max_doc_count) = (this.order.clone(), this.max_doc_count);
    let lead = this.mapped.as_ref().expect("a leading result is mapped");
    let (long, format) = (lead.long, lead.format.clone());
    let mut groups: Vec<(Key, Vec<RareBucket>)> = Vec::new();
    let mut added: Vec<i64> = Vec::new();
    for a in aggs {
        let InternalBody::RareTerms(rare) = a.body else { unreachable!("rare terms") };
        // canLeadReduction: an unmapped result takes no part
        let Some(m) = rare.mapped else { continue };
        if m.long != long {
            return Err(EsException::illegal_argument(format!(
                "Merging/Reducing the aggregations failed when computing the aggregation [{name}] because the field you gave in \
                 the aggregation query existed as two different types in two different indices"
            )));
        }
        for bk in m.buckets {
            let key = match &bk.key {
                SignificantKey::Long(v) => Key::Long(*v),
                SignificantKey::Bytes(_) => Key::Text(bk.key_text.clone()),
            };
            match groups.iter_mut().find(|(k, _)| *k == key) {
                Some((_, g)) => g.push(bk),
                None => groups.push((key, vec![bk])),
            }
        }
        added.extend(m.filter.hashes);
    }
    let hashes: Vec<i32> = groups
        .iter()
        .map(|(k, _)| match k {
            Key::Text(t) => string_hash_code(t),
            Key::Long(v) => (*v ^ ((*v as u64) >> 32) as i64) as i32,
        })
        .collect();
    let mut slots: Vec<Option<Vec<RareBucket>>> = groups.into_iter().map(|(_, g)| Some(g)).collect();
    let mut filter: std::collections::HashSet<i64> = added.iter().copied().collect();
    let mut rare = Vec::new();
    for i in compute_if_absent_hash_order(&hashes) {
        let group = slots[i].take().expect("each group once");
        let doc_count: i64 = group.iter().map(|b| b.doc_count).sum();
        let first = &group[0];
        let (key, key_text) = (first.key.clone(), first.key_text.clone());
        let hash = match &key {
            SignificantKey::Bytes(t) => hash_bytes(t) as i64,
            SignificantKey::Long(v) => hash_long(*v) as i64,
        };
        let lists: Vec<Vec<InternalAggregation>> = group.into_iter().map(|b| b.aggs).collect();
        let aggs = reduce_list(lists)?;
        if doc_count <= max_doc_count && !filter.contains(&hash) {
            rare.push(RareBucket { doc_count, aggs, key, key_text });
        } else if doc_count > max_doc_count {
            filter.insert(hash);
            added.push(hash);
        }
    }
    rare.sort_by(|a, b| {
        a.doc_count.cmp(&b.doc_count).then_with(|| match (&a.key, &b.key) {
            (SignificantKey::Bytes(x), SignificantKey::Bytes(y)) => x.cmp(y),
            (SignificantKey::Long(x), SignificantKey::Long(y)) => x.cmp(y),
            _ => Ordering::Equal,
        })
    });
    Ok(InternalAggregation {
        name,
        metadata,
        body: InternalBody::RareTerms(Box::new(InternalRare {
            order,
            max_doc_count,
            mapped: Some(WireRare { long, format, buckets: rare, filter: rare_filter(added) }),
        })),
    })
}

/// InternalMatrixStats' leader reducer in a partial reduction: each
/// result's running stats merged into a new RunningStats (all fields in
/// every result, else the reduction fails), no results computed; with no
/// stats at all, an empty MatrixStatsResults
fn reduce_matrix_stats(aggs: Vec<InternalAggregation>) -> Result<InternalAggregation, EsException> {
    let name = aggs[0].name.clone();
    let metadata = aggs[0].metadata.clone();
    let mut running: Option<super::matrix_stats::RunningStats> = None;
    for a in aggs {
        let InternalBody::MatrixStats { stats: Some(stats), .. } = a.body else { continue };
        let stats = super::matrix_stats::RunningStats::from_wire(&stats);
        let r = running.get_or_insert_with(Default::default);
        let missing = r.missing_field_names(&stats);
        if !missing.is_empty() {
            return Err(EsException::illegal_argument(format!(
                "Aggregation [{name}] all fields must exist in all indices, but some indices are missing these fields [{}]",
                missing.join(", ")
            )));
        }
        r.merge(&stats);
    }
    let body = match running {
        None => InternalBody::MatrixStats { stats: None, results: Some(Box::new(MatrixResults::default())) },
        Some(r) => InternalBody::MatrixStats { stats: Some(Box::new(r.to_wire())), results: None },
    };
    Ok(InternalAggregation { name, metadata, body })
}

/// The heuristic a significant terms result names, as this node scores
fn heuristic_of(h: SignificanceHeuristic) -> Heuristic {
    match h {
        SignificanceHeuristic::Jlh => Heuristic::Jlh,
        SignificanceHeuristic::Percentage => Heuristic::Percentage,
        SignificanceHeuristic::ChiSquare { include_negatives, background_is_superset } => {
            Heuristic::ChiSquare { include_negatives, background_is_superset }
        }
        SignificanceHeuristic::MutualInformation { include_negatives, background_is_superset } => {
            Heuristic::MutualInformation { include_negatives, background_is_superset }
        }
        SignificanceHeuristic::Gnd { background_is_superset } => Heuristic::Gnd { background_is_superset },
    }
}

/// InternalSignificantTerms' leader reducer in a partial reduction: the
/// results that can lead (mapped) of the leader's class, their sizes
/// summed, each bucket merged by its key as a string in the paged hash
/// map, then every merged bucket (none dropped before the final
/// reduction) scored with the summed sizes and given in the queue's
/// order, best first
fn reduce_significant(aggs: Vec<InternalAggregation>) -> Result<InternalAggregation, EsException> {
    struct Merged {
        key: SignificantKey,
        key_text: String,
        subset_df: i64,
        superset_df: i64,
        lists: Vec<Vec<InternalAggregation>>,
    }
    let name = aggs[0].name.clone();
    let metadata = aggs[0].metadata.clone();
    let InternalBody::Significant(this) = &aggs[0].body else { unreachable!("significant terms") };
    let (required_size, min_doc_count) = (this.required_size, this.min_doc_count);
    let lead = this.mapped.as_ref().expect("a leading result is mapped");
    let (long, format, heuristic) = (lead.long, lead.format.clone(), lead.heuristic);
    let mut map = PagedMap::new(lead.buckets.len() as i64);
    let mut merged: Vec<Merged> = Vec::new();
    let (mut subset_size, mut superset_size) = (0i64, 0i64);
    for a in aggs {
        let InternalBody::Significant(sig) = a.body else { unreachable!("significant terms") };
        // canLeadReduction: an unmapped result takes no part
        let Some(m) = sig.mapped else { continue };
        if m.long != long {
            return Err(EsException::illegal_argument(format!(
                "Merging/Reducing the aggregations failed when computing the aggregation [{name}] because the field you gave in \
                 the aggregation query existed as two different types in two different indices"
            )));
        }
        subset_size += m.subset_size;
        superset_size += m.superset_size;
        for bk in m.buckets {
            let at = match map.get(&bk.key_text) {
                Some(at) => at,
                None => {
                    merged.push(Merged { key: bk.key, key_text: bk.key_text.clone(), subset_df: 0, superset_df: 0, lists: Vec::new() });
                    map.put(bk.key_text, merged.len() - 1);
                    merged.len() - 1
                }
            };
            let m = &mut merged[at];
            m.subset_df += bk.subset_df;
            m.superset_df += bk.superset_df;
            m.lists.push(bk.aggs);
        }
    }
    let scorer = heuristic_of(heuristic);
    let less = |a: &(f64, usize), b: &(f64, usize)| a.0 < b.0;
    let mut pq = PriorityQueue::new(less);
    let size = merged.len();
    for at in map.values() {
        let m = &merged[at];
        let score = scorer.score(m.subset_df, subset_size, m.superset_df, superset_size).map_err(crate::action::dsl_exception)?;
        insert_with_overflow(&mut pq, size, (score, at), &less);
    }
    let mut top = vec![(0.0, 0usize); pq.len()];
    for slot in top.iter_mut().rev() {
        *slot = pq.pop().expect("a bucket");
    }
    let mut buckets = Vec::with_capacity(top.len());
    for (score, at) in top {
        let m = &mut merged[at];
        buckets.push(SignificantBucket {
            key: m.key.clone(),
            key_text: std::mem::take(&mut m.key_text),
            subset_df: m.subset_df,
            superset_df: m.superset_df,
            score,
            aggs: reduce_list(std::mem::take(&mut m.lists))?,
        });
    }
    Ok(InternalAggregation {
        name,
        metadata,
        body: InternalBody::Significant(Box::new(InternalSignificant {
            required_size,
            min_doc_count,
            mapped: Some(SignificantTerms { long, format, subset_size, superset_size, heuristic, buckets }),
        })),
    })
}

fn key_format(f: KeyFormat) -> Result<DocValueFormat, EsException> {
    Ok(match f {
        KeyFormat::Raw => DocValueFormat::Raw,
        KeyFormat::Tsid => DocValueFormat::Tsid,
        KeyFormat::Ip => DocValueFormat::Ip,
        KeyFormat::RoutingHash => return Err(not_supported("a terms aggregation on [_ts_routing_hash]")),
    })
}

/// buildEmptyTermsAggregation (and the numeric terms' buildEmptyResult):
/// the order as the reduce order, no buckets and nothing other, a doc
/// count error of 0; an unmapped field's UnmappedTerms
fn empty_terms(t: &TermsBuilder, buckets: &TermBuckets, shard_size: usize) -> Result<InternalTerms, EsException> {
    let (kind, format) = match buckets {
        TermBuckets::Unmapped => (None, DocValueFormat::Raw),
        TermBuckets::Bytes(kf, _) => (Some(TermsKind::String), key_format(*kf)?),
        TermBuckets::Long(f, _) => (Some(TermsKind::Long), wire_format(*f, t.source.format.as_deref())?),
        TermBuckets::Double(f, _) => (Some(TermsKind::Double), wire_format(*f, t.source.format.as_deref())?),
    };
    Ok(InternalTerms {
        reduce_order: t.order.clone(),
        order: t.order.clone(),
        required_size: t.required_size,
        min_doc_count: t.min_doc_count,
        mapped: kind.map(|kind| MappedTerms {
            kind,
            doc_count_error: Some(0),
            format,
            shard_size: shard_size.min(i32::MAX as usize) as i32,
            show_term_doc_count_error: t.show_term_doc_count_error,
            other_doc_count: 0,
            buckets: Vec::new(),
        }),
    })
}

/// buildResult: the shard's top buckets sorted by key (ascending unless
/// the order is by key, whose own direction they then keep, as the reduce
/// order says), without a doc count error; an unmapped field's
/// UnmappedTerms
fn shard_terms(
    b: &AggregationBuilder,
    t: &TermsBuilder,
    buckets: &TermBuckets,
    other: u64,
    shard_size: usize,
) -> Result<InternalTerms, EsException> {
    if t.exclude_deleted_docs {
        return Err(not_supported("a terms aggregation that excludes deleted documents"));
    }
    let key_order = t.order.is_key_order();
    let reduce_order = if key_order { t.order.clone() } else { BucketOrder::KeyAsc };
    let bucket = |key: TermKey, count: u64, subs: &[ShardAgg]| -> Result<TermsBucket, EsException> {
        Ok(TermsBucket { doc_count: count as i64, doc_count_error: 0, aggs: results_of(&b.subs, subs, false)?, key })
    };
    let (kind, format, mut list) = match buckets {
        TermBuckets::Unmapped => {
            return Ok(InternalTerms {
                reduce_order: t.order.clone(),
                order: t.order.clone(),
                required_size: t.required_size,
                min_doc_count: t.min_doc_count,
                mapped: None,
            })
        }
        TermBuckets::Bytes(kf, bs) => (
            TermsKind::String,
            key_format(*kf)?,
            bs.iter().map(|x| bucket(TermKey::Bytes(x.key.clone()), x.count, &x.subs)).collect::<Result<Vec<_>, _>>()?,
        ),
        TermBuckets::Long(f, bs) => (
            TermsKind::Long,
            wire_format(*f, t.source.format.as_deref())?,
            bs.iter().map(|x| bucket(TermKey::Long(x.key), x.count, &x.subs)).collect::<Result<Vec<_>, _>>()?,
        ),
        TermBuckets::Double(f, bs) => (
            TermsKind::Double,
            wire_format(*f, t.source.format.as_deref())?,
            bs.iter()
                .map(|x| bucket(TermKey::Double(sortable_long_to_double(x.key)), x.count, &x.subs))
                .collect::<Result<Vec<_>, _>>()?,
        ),
    };
    list.sort_by(|a, b| key_cmp(&a.key, &b.key));
    if key_order && !t.order.is_key_asc() {
        list.reverse();
    }
    Ok(InternalTerms {
        reduce_order,
        order: t.order.clone(),
        required_size: t.required_size,
        min_doc_count: t.min_doc_count,
        mapped: Some(MappedTerms {
            kind,
            doc_count_error: None,
            format,
            shard_size: shard_size.min(i32::MAX as usize) as i32,
            show_term_doc_count_error: t.show_term_doc_count_error,
            other_doc_count: other as i64,
            buckets: list,
        }),
    })
}

/// A key order's comparison of two keys: BytesRef.compareTo, Long.compare
/// and Double.compare
fn key_cmp(a: &TermKey, b: &TermKey) -> Ordering {
    match (a, b) {
        (TermKey::Bytes(x), TermKey::Bytes(y)) => x.cmp(y),
        (TermKey::Long(x), TermKey::Long(y)) => x.cmp(y),
        (TermKey::Double(x), TermKey::Double(y)) => java_double_compare(*x, *y),
        // the kinds are made one before buckets merge
        _ => Ordering::Equal,
    }
}

/// The data node's partial reduction of its shards' results, each in
/// request order, given in shard order (InternalAggregations.topLevelReduce
/// with a partial reduce context): none without results
pub(crate) fn partial_reduce(results: Vec<Vec<InternalAggregation>>) -> Result<Option<Vec<InternalAggregation>>, EsException> {
    let count = results.len();
    match count {
        0 => Ok(None),
        1 => reduce_one(results.into_iter().next().expect("one result")).map(Some),
        _ => reduce_several(results, count).map(Some),
    }
}

/// InternalAggregations.reduce(List): one result reduced alone, several
/// through an AggregatorsReducer
fn reduce_list(lists: Vec<Vec<InternalAggregation>>) -> Result<Vec<InternalAggregation>, EsException> {
    if lists.len() == 1 {
        return reduce_one(lists.into_iter().next().expect("one result"));
    }
    let n = lists.len();
    reduce_several(lists, n)
}

/// InternalAggregations.reduce of a single result: in its order, each
/// aggregation that must reduce alone (a multi-bucket one) reduced, the
/// metrics as they are
fn reduce_one(aggs: Vec<InternalAggregation>) -> Result<Vec<InternalAggregation>, EsException> {
    aggs.into_iter()
        .map(|a| match a.body {
            // mustReduceOnSingleInternalAgg: the bucket aggregations
            InternalBody::Terms(_)
            | InternalBody::Histogram(_)
            | InternalBody::DateHistogram(_)
            | InternalBody::AutoDateHistogram(_)
            | InternalBody::VariableWidthHistogram(_)
            | InternalBody::Single { .. }
            | InternalBody::RandomSampler { .. }
            | InternalBody::TimeSeries { .. }
            // InternalScriptedMetric.mustReduceOnSingleInternalAgg
            | InternalBody::ScriptedMetric { .. }
            | InternalBody::Filters { .. }
            | InternalBody::Adjacency(_)
            | InternalBody::Composite(_)
            | InternalBody::IpRange { .. }
            | InternalBody::IpPrefix { .. }
            | InternalBody::GeoGrid { .. }
            | InternalBody::GeoDistance { .. }
            | InternalBody::Significant(_)
            | InternalBody::RareTerms(_)
            // InternalMatrixStats.mustReduceOnSingleInternalAgg
            | InternalBody::MatrixStats { .. }
            | InternalBody::Range { .. } => reduce_group(vec![a], 1),
            _ => Ok(a),
        })
        .collect()
}

/// AggregatorsReducer: each name's results reduced together, `size` the
/// number of results; the names in the order of its HashMap (sized by the
/// first result's count, filled by computeIfAbsent)
fn reduce_several(lists: Vec<Vec<InternalAggregation>>, size: usize) -> Result<Vec<InternalAggregation>, EsException> {
    let mut names = JavaHashSet::with_capacity(lists.first().map_or(0, Vec::len));
    let mut groups: Vec<(String, Vec<InternalAggregation>)> = Vec::new();
    for list in lists {
        for a in list {
            names.compute_if_absent(&a.name);
            match groups.iter_mut().find(|(n, _)| *n == a.name) {
                Some((_, g)) => g.push(a),
                None => groups.push((a.name.clone(), vec![a])),
            }
        }
    }
    let order: Vec<String> = names.iter().map(str::to_string).collect();
    let mut out = Vec::with_capacity(order.len());
    for name in order {
        let i = groups.iter().position(|(n, _)| *n == name).expect("inserted");
        let (_, group) = groups.swap_remove(i);
        out.push(reduce_group(group, size)?);
    }
    Ok(out)
}

/// InternalAggregation.canLeadReduction
fn can_lead(a: &InternalAggregation) -> bool {
    match &a.body {
        InternalBody::Terms(t) => t.mapped.is_some(),
        InternalBody::Significant(sig) => sig.mapped.is_some(),
        InternalBody::RareTerms(rare) => rare.mapped.is_some(),
        InternalBody::Min { non_empty, .. } | InternalBody::Max { non_empty, .. } => *non_empty,
        _ => true,
    }
}

/// getReducer: the first result that can lead reduces it and the results
/// after it; with none, the first result stands
fn reduce_group(mut aggs: Vec<InternalAggregation>, size: usize) -> Result<InternalAggregation, EsException> {
    let Some(from) = aggs.iter().position(can_lead) else {
        return Ok(aggs.swap_remove(0));
    };
    let aggs: Vec<InternalAggregation> = aggs.into_iter().skip(from).collect();
    let leader = &aggs[0];
    let (name, metadata) = (leader.name.clone(), leader.metadata.clone());
    let body = match &leader.body {
        InternalBody::Terms(_) => return reduce_terms(aggs, size),
        InternalBody::Significant(_) => return reduce_significant(aggs),
        InternalBody::RareTerms(_) => return reduce_rare(aggs),
        InternalBody::MatrixStats { .. } => return reduce_matrix_stats(aggs),
        InternalBody::Min { format, .. } => {
            let format = format.clone();
            let mut min = f64::INFINITY;
            for a in &aggs {
                if let InternalBody::Min { value, .. } = a.body {
                    min = java_min(min, value);
                }
            }
            InternalBody::Min { format, value: min, non_empty: true }
        }
        InternalBody::Max { format, .. } => {
            let format = format.clone();
            let mut max = f64::NEG_INFINITY;
            for a in &aggs {
                if let InternalBody::Max { value, .. } = a.body {
                    max = java_max(max, value);
                }
            }
            InternalBody::Max { format, value: max, non_empty: true }
        }
        InternalBody::Sum { format, .. } => {
            let format = format.clone();
            let mut sum = Kahan::new();
            for a in &aggs {
                if let InternalBody::Sum { value, .. } = a.body {
                    sum.add(value);
                }
            }
            InternalBody::Sum { format, value: sum.value }
        }
        InternalBody::Avg { format, .. } => {
            let format = format.clone();
            let (mut sum, mut count) = (Kahan::new(), 0i64);
            for a in &aggs {
                if let InternalBody::Avg { sum: s, count: c, .. } = a.body {
                    count += c;
                    sum.add(s);
                }
            }
            InternalBody::Avg { format, sum: sum.value, count }
        }
        // InternalGeoBounds.getLeaderReducer: each side's extreme, with the
        // leader's wrap_longitude
        InternalBody::GeoBounds { wrap_longitude, .. } => {
            let wrap_longitude = *wrap_longitude;
            let (mut top, mut bottom) = (f64::NEG_INFINITY, f64::INFINITY);
            let (mut pos_left, mut pos_right, mut neg_left, mut neg_right) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
            for a in &aggs {
                if let InternalBody::GeoBounds { top: t, bottom: bo, pos_left: pl, pos_right: pr, neg_left: nl, neg_right: nr, .. } = a.body {
                    if t > top {
                        top = t;
                    }
                    if bo < bottom {
                        bottom = bo;
                    }
                    if pl < pos_left {
                        pos_left = pl;
                    }
                    if pr > pos_right {
                        pos_right = pr;
                    }
                    if nl < neg_left {
                        neg_left = nl;
                    }
                    if nr > neg_right {
                        neg_right = nr;
                    }
                }
            }
            InternalBody::GeoBounds { top, bottom, pos_left, pos_right, neg_left, neg_right, wrap_longitude }
        }
        // InternalCentroid.getLeaderReducer: the centroids weighted by their
        // counts (sums started from the first), divided by the total
        InternalBody::GeoCentroid { .. } => {
            let (mut first, mut second, mut total) = (f64::NAN, f64::NAN, 0i64);
            for a in &aggs {
                if let InternalBody::GeoCentroid { centroid: Some((lat, lon)), count } = a.body {
                    if count > 0 {
                        total += count;
                        if first.is_nan() {
                            first = count as f64 * lat;
                            second = count as f64 * lon;
                        } else {
                            first += count as f64 * lat;
                            second += count as f64 * lon;
                        }
                    }
                }
            }
            let centroid = if first.is_nan() { None } else { Some((first / total as f64, second / total as f64)) };
            InternalBody::GeoCentroid { centroid, count: total }
        }
        // InternalGeoGrid.getLeaderReducer: each cell's buckets reduced, all
        // of them in a partial reduction, by doc count then cell id,
        // descending
        InternalBody::GeoGrid { tile, required_size, .. } => {
            let (tile, required_size) = (*tile, *required_size);
            let mut cells: Vec<(i64, i64, Vec<Vec<InternalAggregation>>)> = Vec::new();
            let mut at: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
            for a in aggs {
                let InternalBody::GeoGrid { buckets, .. } = a.body else { continue };
                for bk in buckets {
                    let i = *at.entry(bk.hash).or_insert_with(|| {
                        cells.push((bk.hash, 0, Vec::new()));
                        cells.len() - 1
                    });
                    cells[i].1 += bk.doc_count;
                    cells[i].2.push(bk.aggs);
                }
            }
            let mut buckets = cells
                .into_iter()
                .map(|(hash, doc_count, lists)| Ok(GeoGridBucket { hash, doc_count, aggs: reduce_several(lists, size)? }))
                .collect::<Result<Vec<_>, EsException>>()?;
            buckets.sort_by(|x, y| y.doc_count.cmp(&x.doc_count).then(y.hash.cmp(&x.hash)));
            InternalBody::GeoGrid { tile, required_size, buckets }
        }
        // InternalRange's reducer for InternalGeoDistance: each position's
        // buckets, with the leader's keys and bounds
        InternalBody::GeoDistance { format, keyed, buckets } => {
            let (format, keyed) = (format.clone(), *keyed);
            let protos: Vec<(Option<String>, f64, f64)> = buckets.iter().map(|b| (b.key.clone(), b.from, b.to)).collect();
            let mut counts = vec![0i64; protos.len()];
            let mut lists: Vec<Vec<Vec<InternalAggregation>>> = protos.iter().map(|_| Vec::with_capacity(aggs.len())).collect();
            for a in aggs {
                let InternalBody::GeoDistance { buckets, .. } = a.body else { continue };
                if buckets.len() != protos.len() {
                    return Err(EsException::internal(format!("geo_distance results of {} and {} buckets", buckets.len(), protos.len())));
                }
                for (i, b) in buckets.into_iter().enumerate() {
                    counts[i] += b.doc_count;
                    lists[i].push(b.aggs);
                }
            }
            let buckets = protos
                .into_iter()
                .zip(counts)
                .zip(lists)
                .map(|(((key, from, to), doc_count), lists)| Ok(RangeBucket { key, from, to, doc_count, aggs: reduce_several(lists, size)? }))
                .collect::<Result<Vec<_>, EsException>>()?;
            InternalBody::GeoDistance { format, keyed, buckets }
        }
        // InternalWeightedAvg.getLeaderReducer: compensated sums of both
        InternalBody::WeightedAvg { format, .. } => {
            let format = format.clone();
            let (mut sum, mut weight) = (Kahan::new(), Kahan::new());
            for a in &aggs {
                if let InternalBody::WeightedAvg { sum: s, weight: w, .. } = a.body {
                    weight.add(w);
                    sum.add(s);
                }
            }
            InternalBody::WeightedAvg { format, sum: sum.value, weight: weight.value }
        }
        InternalBody::ValueCount(_) => {
            InternalBody::ValueCount(aggs.iter().map(|a| if let InternalBody::ValueCount(v) = a.body { v } else { 0 }).sum())
        }
        InternalBody::Stats { format, .. } => {
            let format = format.clone();
            let (mut count, mut min, mut max, mut sum) = (0i64, f64::INFINITY, f64::NEG_INFINITY, Kahan::new());
            for a in &aggs {
                if let InternalBody::Stats { count: c, min: lo, max: hi, sum: s, .. } = a.body {
                    count += c;
                    min = java_min(min, lo);
                    max = java_max(max, hi);
                    sum.add(s);
                }
            }
            InternalBody::Stats { format, count, min, max, sum: sum.value }
        }
        InternalBody::ExtendedStats { format, sigma, .. } => {
            let (format, sigma) = (format.clone(), *sigma);
            let (mut count, mut min, mut max, mut sum, mut squares) = (0i64, f64::INFINITY, f64::NEG_INFINITY, Kahan::new(), Kahan::new());
            for a in &aggs {
                if let InternalBody::ExtendedStats { count: c, min: lo, max: hi, sum: s, sum_of_squares: q, .. } = a.body {
                    count += c;
                    min = java_min(min, lo);
                    max = java_max(max, hi);
                    sum.add(s);
                    squares.add(q);
                }
            }
            InternalBody::ExtendedStats { format, count, min, max, sum: sum.value, sum_of_squares: squares.value, sigma }
        }
        InternalBody::Single { kind, .. } => {
            // the leader's sub-aggregations size the reducer of them all
            let kind = *kind;
            let mut doc_count = 0i64;
            let mut lists = Vec::with_capacity(aggs.len());
            for a in aggs {
                if let InternalBody::Single { doc_count: c, aggs, .. } = a.body {
                    doc_count += c;
                    lists.push(aggs);
                }
            }
            InternalBody::Single { kind, doc_count, aggs: reduce_several(lists, size)? }
        }
        // InternalScriptedMetric's leader reducer, partially: every
        // result's objects, in order (the reduce script runs at the final
        // reduce only); the leader's reduce script
        InternalBody::ScriptedMetric { reduce, .. } => {
            let reduce = reduce.clone();
            let mut aggregations = Vec::new();
            for a in aggs {
                if let InternalBody::ScriptedMetric { aggregations: objects, .. } = a.body {
                    aggregations.extend(objects);
                }
            }
            InternalBody::ScriptedMetric { reduce, aggregations }
        }
        // InternalRandomSampler's leader reducer, partially: the doc counts
        // summed, the sub-aggregations reduced (finalizeSampling only at
        // the final reduce); the leader's seed, probability and shard seed
        // InternalTimeSeries' leader reducer: the series merged in key order
        // (unsigned bytes), those of one key summed and their
        // sub-aggregations reduced together (a lone one's reduced alone), up
        // to the builder's size; keyed is the first result's
        InternalBody::TimeSeries { keyed, size: limit, .. } => {
            let (keyed, limit) = (*keyed, *limit);
            let mut by_key: std::collections::BTreeMap<Vec<u8>, (i64, Vec<Vec<InternalAggregation>>)> = std::collections::BTreeMap::new();
            for a in aggs {
                if let InternalBody::TimeSeries { buckets, .. } = a.body {
                    for bucket in buckets {
                        let entry = by_key.entry(bucket.key).or_default();
                        entry.0 += bucket.doc_count;
                        entry.1.push(bucket.aggs);
                    }
                }
            }
            let mut buckets = Vec::new();
            for (key, (doc_count, mut lists)) in by_key {
                // a lone bucket's sub-aggregations reduced each alone, in
                // their order (InternalAggregations.reduce of one), several
                // buckets' together (reduceBucket: by the AggregatorsReducer)
                let aggs = if lists.len() == 1 { reduce_one(lists.remove(0))? } else { reduce_several(lists, size)? };
                buckets.push(TimeSeriesBucket { key, doc_count, aggs });
                if buckets.len() as i64 >= i64::from(limit) {
                    break;
                }
            }
            InternalBody::TimeSeries { keyed, buckets, size: limit }
        }
        InternalBody::RandomSampler { seed, probability, shard_seed, .. } => {
            let (seed, probability, shard_seed) = (*seed, *probability, *shard_seed);
            let mut doc_count = 0i64;
            let mut lists = Vec::with_capacity(aggs.len());
            for a in aggs {
                if let InternalBody::RandomSampler { doc_count: c, aggs, .. } = a.body {
                    doc_count += c;
                    lists.push(aggs);
                }
            }
            InternalBody::RandomSampler { doc_count, aggs: reduce_several(lists, size)?, seed, probability, shard_seed }
        }
        InternalBody::Filters { keyed, keyed_bucket, buckets } => {
            // FixedMultiBucketAggregatorsReducer: each position's buckets,
            // keyed as the leader's
            let (keyed, keyed_bucket) = (*keyed, *keyed_bucket);
            let keys: Vec<Option<String>> = buckets.iter().map(|b| b.key.clone()).collect();
            let mut counts = vec![0i64; keys.len()];
            let mut lists: Vec<Vec<Vec<InternalAggregation>>> = keys.iter().map(|_| Vec::with_capacity(aggs.len())).collect();
            for a in aggs {
                let InternalBody::Filters { buckets, .. } = a.body else { continue };
                if buckets.len() != keys.len() {
                    return Err(EsException::internal(format!("filters results of {} and {} buckets", buckets.len(), keys.len())));
                }
                for (i, b) in buckets.into_iter().enumerate() {
                    counts[i] += b.doc_count;
                    lists[i].push(b.aggs);
                }
            }
            let buckets = keys
                .into_iter()
                .zip(counts)
                .zip(lists)
                .map(|((key, doc_count), lists)| Ok(FiltersBucket { key, doc_count, aggs: reduce_several(lists, size)? }))
                .collect::<Result<Vec<_>, EsException>>()?;
            InternalBody::Filters { keyed, keyed_bucket, buckets }
        }
        // InternalComposite.getLeaderReducer: the shards' sorted buckets
        // merged through a priority queue, each key's buckets reduced with
        // the first one's key and formats, the first `size` kept
        InternalBody::Composite(first) => {
            let (size_limit, names, formats, reverse_muls, missing_orders) = (
                first.size,
                first.source_names.clone(),
                first.formats.clone(),
                first.reverse_muls.clone(),
                first.missing_orders.clone(),
            );
            let mut early_terminated = false;
            let mut lists = Vec::new();
            for a in aggs {
                let InternalBody::Composite(c) = a.body else { continue };
                early_terminated |= c.early_terminated;
                if !c.buckets.is_empty() {
                    lists.push(c.buckets);
                }
            }
            // the first comparison that fails fails the reduction, as its
            // exception does
            let (rm, mo) = (&reverse_muls, &missing_orders);
            let failure: std::cell::RefCell<Option<EsException>> = std::cell::RefCell::new(None);
            let cmp = |x: &CompositeBucket, y: &CompositeBucket| {
                if failure.borrow().is_some() {
                    return Ordering::Equal;
                }
                composite_key_cmp(&x.key, &y.key, rm, mo).unwrap_or_else(|e| {
                    *failure.borrow_mut() = Some(e);
                    Ordering::Equal
                })
            };
            let groups = merge_groups(lists, |x, y| cmp(x, y) == Ordering::Less, |x, y| cmp(x, y) == Ordering::Equal);
            if let Some(e) = failure.into_inner() {
                return Err(e);
            }
            let mut buckets = Vec::new();
            for group in groups.into_iter().take(size_limit.max(0) as usize) {
                let mut group = group.into_iter();
                let proto = group.next().expect("a group holds a bucket");
                let (key, bucket_formats) = (proto.key, proto.formats);
                let mut doc_count = proto.doc_count;
                let mut lists = vec![proto.aggs];
                for b in group {
                    doc_count += b.doc_count;
                    lists.push(b.aggs);
                }
                buckets.push(CompositeBucket { key, formats: bucket_formats, doc_count, aggs: reduce_several(lists, size)? });
            }
            let reduced_formats = formats_for_buckets(&buckets, &formats);
            InternalBody::Composite(Box::new(InternalComposite {
                size: size_limit,
                source_names: names,
                formats: reduced_formats,
                reverse_muls,
                missing_orders,
                after_key: buckets.last().map(|b| b.key.clone()),
                buckets,
                early_terminated,
            }))
        }
        // InternalAdjacencyMatrix.getLeaderReducer: the buckets of each key
        // reduced together, the non-empty ones sorted by key
        InternalBody::Adjacency(_) => {
            let mut keys: Vec<Option<String>> = Vec::new();
            let mut merged: Vec<(i64, Vec<Vec<InternalAggregation>>)> = Vec::new();
            for a in aggs {
                let InternalBody::Adjacency(buckets) = a.body else { continue };
                for b in buckets {
                    let i = match keys.iter().position(|k| *k == b.key) {
                        Some(i) => i,
                        None => {
                            keys.push(b.key.clone());
                            merged.push((0, Vec::new()));
                            keys.len() - 1
                        }
                    };
                    merged[i].0 += b.doc_count;
                    merged[i].1.push(b.aggs);
                }
            }
            let mut buckets = keys
                .into_iter()
                .zip(merged)
                .filter(|(_, (doc_count, _))| *doc_count >= 1)
                .map(|(key, (doc_count, lists))| Ok(FiltersBucket { key, doc_count, aggs: reduce_several(lists, size)? }))
                .collect::<Result<Vec<_>, EsException>>()?;
            // Comparator.comparing(InternalBucket::getKey): String.compareTo
            buckets.sort_by(|x, y| {
                let k = |b: &FiltersBucket| b.key.as_deref().unwrap_or("").encode_utf16().collect::<Vec<u16>>();
                k(x).cmp(&k(y))
            });
            InternalBody::Adjacency(buckets)
        }
        InternalBody::Range { date, format, keyed, buckets } => {
            // FixedMultiBucketAggregatorsReducer: each position's buckets,
            // with the leader's keys and bounds
            let (date, format, keyed) = (*date, format.clone(), *keyed);
            let protos: Vec<(Option<String>, f64, f64)> = buckets.iter().map(|b| (b.key.clone(), b.from, b.to)).collect();
            let mut counts = vec![0i64; protos.len()];
            let mut lists: Vec<Vec<Vec<InternalAggregation>>> = protos.iter().map(|_| Vec::with_capacity(aggs.len())).collect();
            for a in aggs {
                let InternalBody::Range { buckets, .. } = a.body else { continue };
                if buckets.len() != protos.len() {
                    return Err(EsException::internal(format!("range results of {} and {} buckets", buckets.len(), protos.len())));
                }
                for (i, b) in buckets.into_iter().enumerate() {
                    counts[i] += b.doc_count;
                    lists[i].push(b.aggs);
                }
            }
            let buckets = protos
                .into_iter()
                .zip(counts)
                .zip(lists)
                .map(|(((key, from, to), doc_count), lists)| Ok(RangeBucket { key, from, to, doc_count, aggs: reduce_several(lists, size)? }))
                .collect::<Result<Vec<_>, EsException>>()?;
            InternalBody::Range { date, format, keyed, buckets }
        }
        // InternalBinaryRange's reducer (FixedMultiBucketAggregatorsReducer):
        // each position's buckets, with the leader's key and bounds
        InternalBody::IpRange { format, keyed, buckets } => {
            let (format, keyed) = (format.clone(), *keyed);
            let protos: Vec<_> = buckets.iter().map(|b| (b.key.clone(), b.from.clone(), b.to.clone())).collect();
            let mut counts = vec![0i64; protos.len()];
            let mut lists: Vec<Vec<Vec<InternalAggregation>>> = protos.iter().map(|_| Vec::with_capacity(aggs.len())).collect();
            for a in aggs {
                let InternalBody::IpRange { buckets, .. } = a.body else { continue };
                if buckets.len() != protos.len() {
                    return Err(EsException::internal(format!("ip_range results of {} and {} buckets", buckets.len(), protos.len())));
                }
                for (i, b) in buckets.into_iter().enumerate() {
                    counts[i] += b.doc_count;
                    lists[i].push(b.aggs);
                }
            }
            let buckets = protos
                .into_iter()
                .zip(counts)
                .zip(lists)
                .map(|(((key, from, to), doc_count), lists)| {
                    Ok(IpRangeBucket { key, from, to, doc_count, aggs: reduce_several(lists, size)? })
                })
                .collect::<Result<Vec<_>, EsException>>()?;
            InternalBody::IpRange { format, keyed, buckets }
        }
        // InternalIpPrefix.getLeaderReducer: the shards' buckets merged by
        // key through a priority queue, each key's reduced with the first
        // one's prefix; a partial reduction keeps them whatever their counts
        InternalBody::IpPrefix { format, keyed, min_doc_count, .. } => {
            let (format, keyed, min_doc_count) = (format.clone(), *keyed, *min_doc_count);
            let lists: Vec<Vec<IpPrefixBucket>> = aggs
                .into_iter()
                .filter_map(|a| match a.body {
                    InternalBody::IpPrefix { buckets, .. } if !buckets.is_empty() => Some(buckets),
                    _ => None,
                })
                .collect();
            let groups = merge_groups(lists, |x: &IpPrefixBucket, y: &IpPrefixBucket| x.key < y.key, |x, y| x.key == y.key);
            let mut buckets = Vec::with_capacity(groups.len());
            for group in groups {
                let mut group = group.into_iter();
                let proto = group.next().expect("a group holds a bucket");
                let mut doc_count = proto.doc_count;
                let mut lists = vec![proto.aggs];
                for b in group {
                    doc_count += b.doc_count;
                    lists.push(b.aggs);
                }
                buckets.push(IpPrefixBucket {
                    key: proto.key,
                    is_ipv6: proto.is_ipv6,
                    prefix_length: proto.prefix_length,
                    append_prefix_length: proto.append_prefix_length,
                    doc_count,
                    aggs: reduce_several(lists, size)?,
                });
            }
            InternalBody::IpPrefix { format, keyed, min_doc_count, buckets }
        }
        InternalBody::Histogram(_) => return reduce_histogram(aggs),
        InternalBody::DateHistogram(_) => return reduce_date_histogram(aggs),
        InternalBody::AutoDateHistogram(_) => return reduce_auto_date_histogram(aggs),
        InternalBody::VariableWidthHistogram(_) => return reduce_variable_width_histogram(aggs),
        // InternalCardinality's reducer: the sketches merged, in order, into
        // one of the first's precision (at bucket 0: a full size cell); its
        // clone keeps the cell's slot order
        InternalBody::Cardinality { format, .. } => {
            let format = format.clone();
            let mut reduced: Option<super::cardinality::Hll> = None;
            for a in &aggs {
                let InternalBody::Cardinality { counts: Some(c), .. } = &a.body else { continue };
                let h = reduced.get_or_insert_with(|| super::cardinality::Hll::new(c.precision));
                if h.precision() != c.precision {
                    return Err(EsException::internal("cardinality sketches of different precisions".to_string()));
                }
                match &c.sketch {
                    CardinalitySketch::Linear(hashes) => h.merge_encodings(hashes.iter().copied()),
                    CardinalitySketch::Registers(r) => h.merge_registers(r),
                }
            }
            InternalBody::Cardinality { format, counts: reduced.as_ref().map(wire_counts) }
        }
        // AbstractInternalTDigestPercentiles' reducer: the states added, in
        // order, to one made with the parameters of the first (made again
        // from one of a higher compression, the states so far added to
        // it); compressed by the result's constructor; with no state, the
        // EMPTY one (an empty sorting digest of compression 1)
        InternalBody::Percentiles { ranks, format, keys, keyed, .. } => {
            let (ranks, format, keys, keyed) = (*ranks, format.clone(), keys.clone(), *keyed);
            let mut merged: Option<DigestState> = None;
            for a in aggs {
                let InternalBody::Percentiles { state: Some(mut s), .. } = a.body else { continue };
                if merged.as_ref().is_none_or(|m| s.compression > m.compression) {
                    let mut seeded = DigestState { kind: s.kind, compression: s.compression, digest: fresh_digest(s.kind, s.compression) };
                    if let Some(mut previous) = merged.take() {
                        seeded.digest.add_digest(&mut previous.digest).map_err(EsException::internal)?;
                    }
                    merged = Some(seeded);
                }
                let m = merged.as_mut().expect("seeded");
                m.digest.add_digest(&mut s.digest).map_err(EsException::internal)?;
            }
            let state = match merged {
                Some(mut m) => {
                    m.digest.compress().map_err(EsException::internal)?;
                    m
                }
                None => DigestState { kind: DigestType::Sorting, compression: 1.0, digest: fresh_digest(DigestType::Sorting, 1.0) },
            };
            InternalBody::Percentiles { ranks, format, keys, state: Some(state), keyed }
        }
        // AbstractInternalHDRPercentiles' reducer: the histograms merged into
        // a copy of the first's shape (auto-resizing), the one of fewer
        // digits added to the one of more; with none, an empty histogram of
        // 0 digits (EMPTY_HISTOGRAM_ZERO_DIGITS)
        InternalBody::Hdr { ranks, format, keys, keyed, .. } => {
            use core_codec_lucene::hdr_histogram::DoubleHistogram;
            let hdr = |e: core_codec_lucene::hdr_histogram::HdrError| EsException::internal(e.to_string());
            let (ranks, format, keys, keyed) = (*ranks, format.clone(), keys.clone(), *keyed);
            let mut merged: Option<DoubleHistogram> = None;
            for a in aggs {
                let InternalBody::Hdr { state: Some(HdrState(mut h)), .. } = a.body else { continue };
                let mut m = match merged.take() {
                    Some(m) => m,
                    None => {
                        let mut m = DoubleHistogram::with_shape_of(&h).map_err(hdr)?;
                        m.set_auto_resize(true);
                        m
                    }
                };
                if h.number_of_significant_value_digits() > m.number_of_significant_value_digits() {
                    h.add(&m).map_err(hdr)?;
                    m = h;
                } else {
                    m.add(&h).map_err(hdr)?;
                }
                merged = Some(m);
            }
            let state = match merged {
                Some(m) => m,
                None => {
                    let mut empty = DoubleHistogram::new(0).map_err(hdr)?;
                    empty.set_auto_resize(false);
                    empty
                }
            };
            InternalBody::Hdr { ranks, format, keys, state: Some(HdrState(state)), keyed }
        }
        // InternalMedianAbsoluteDeviation's reducer: the sketches added to
        // one made with the leader's parameters
        InternalBody::Mad { format, sketch, .. } => {
            let format = format.clone();
            let (kind, compression) = (sketch.kind, sketch.compression);
            let mut merged = DigestState { kind, compression, digest: fresh_digest(kind, compression) };
            for a in aggs {
                let InternalBody::Mad { mut sketch, .. } = a.body else { continue };
                merged.digest.add_digest(&mut sketch.digest).map_err(EsException::internal)?;
            }
            let value = mad_value(&mut merged)?;
            InternalBody::Mad { format, sketch: merged, value }
        }
        InternalBody::TopHits(_) => InternalBody::TopHits(Box::new(reduce_top_hits(&aggs)?)),
    };
    Ok(InternalAggregation { name, metadata, body })
}

/// InternalTopHits' reducer, partially: every hit of the window from 0
/// to the leader's from + size kept (TopDocs.merge: by the sort, its
/// types checked across shards and rewritten by SortFieldValidation, or
/// by score; ties by shard and doc), the total hits summed, the highest
/// max score; each merged hit's sort values its doc's, formatted RAW
/// except a BytesRef's (the shard's formatting kept)
fn reduce_top_hits(aggs: &[InternalAggregation]) -> Result<TopHitsResult, EsException> {
    let results: Vec<&TopHitsResult> = aggs
        .iter()
        .map(|a| match &a.body {
            InternalBody::TopHits(t) => Ok(t.as_ref()),
            _ => Err(EsException::internal(format!("[{}] of another kind than top_hits", a.name))),
        })
        .collect::<Result<_, _>>()?;
    let leader = results[0];
    let size = (leader.from + leader.size).max(0) as usize;
    let mut max_score = f32::NAN;
    for r in &results {
        let m = r.top_docs.max_score;
        if !m.is_nan() {
            max_score = if max_score.is_nan() { m } else { m.max(max_score) };
        }
    }
    let total: i64 = results.iter().map(|r| r.top_docs.total).sum();
    if results.iter().any(|r| r.top_docs.lower_bound) {
        return Err(EsException::internal("top hits with a lower bound of their total"));
    }
    // (shard, position, values) of each merged doc
    let (sort_fields, picked): (Option<Vec<_>>, Vec<(usize, usize, Vec<SortFieldValue>)>) = match &leader.top_docs.sort_fields {
        Some(leader_fields) => {
            let mut shard_fields = Vec::with_capacity(results.len());
            let mut lists = Vec::with_capacity(results.len());
            for r in &results {
                shard_fields.push(r.top_docs.sort_fields.clone().unwrap_or_else(|| leader_fields.clone()));
                let list = r
                    .top_docs
                    .docs
                    .iter()
                    .map(|d| {
                        let values = d.fields.iter().map(crate::sort::SortValue::from_wire).collect::<Result<_, _>>()?;
                        Ok(crate::sort::SortedHit { doc: d.doc, score: d.score, values })
                    })
                    .collect::<Result<Vec<_>, EsException>>()?;
                lists.push(list);
            }
            let (fields, merged) = crate::sort::merge_wire(&shard_fields, lists, 0, size)?;
            let picked = merged
                .into_iter()
                .map(|(s, h)| {
                    let p = results[s].top_docs.docs.iter().position(|d| d.doc == h.doc).expect("a shard doc");
                    (s, p, h.values.iter().map(crate::sort::SortValue::wire).collect())
                })
                .collect();
            (Some(fields), picked)
        }
        None => {
            let mut all: Vec<(f32, usize, i32, usize)> = Vec::new();
            for (s, r) in results.iter().enumerate() {
                all.extend(r.top_docs.docs.iter().enumerate().map(|(p, d)| (d.score, s, d.doc, p)));
            }
            all.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
            (None, all.into_iter().take(size).map(|(_, s, _, p)| (s, p, Vec::new())).collect())
        }
    };
    let mut docs = Vec::with_capacity(picked.len());
    let mut hits = Vec::with_capacity(picked.len());
    for (s, p, fields) in picked {
        let doc = &results[s].top_docs.docs[p];
        let mut hit = results[s].hits.hits.get(p).cloned().ok_or_else(|| EsException::internal("a top doc without its hit"))?;
        if !fields.is_empty() {
            let bytes = fields.iter().any(|f| matches!(f, SortFieldValue::BytesRef(_)));
            hit.sort_formatted = if bytes && hit.sort_formatted.len() == fields.len() {
                fields
                    .iter()
                    .zip(&hit.sort_formatted)
                    .map(|(raw, shard)| if matches!(raw, SortFieldValue::BytesRef(_)) { shard.clone() } else { raw.clone() })
                    .collect()
            } else {
                fields.clone()
            };
            hit.sort_raw = fields.clone();
        }
        docs.push(TopHitsDoc { doc: doc.doc, score: doc.score, fields });
        hits.push(hit);
    }
    Ok(TopHitsResult {
        from: leader.from,
        size: leader.size,
        top_docs: TopHitsDocs { total, lower_bound: false, max_score, sort_fields, docs },
        hits: SearchHits { total: Some((total, false)), max_score, hits },
    })
}

/// InternalHistogram's leader reducer, partially: the buckets merged by
/// key (Double.compare), each key's reduced (BucketReducer: the counts
/// summed, the sub-aggregations through an AggregatorsReducer), every one
/// kept; the leader's order, min_doc_count, empty bucket info, format
fn reduce_histogram(aggs: Vec<InternalAggregation>) -> Result<InternalAggregation, EsException> {
    let mut leader: Option<(String, es_codec::stream::Generic, InternalHistogram)> = None;
    let mut lists = Vec::with_capacity(aggs.len());
    for a in aggs {
        let InternalBody::Histogram(mut h) = a.body else { continue };
        let buckets = std::mem::take(&mut h.buckets);
        if !buckets.is_empty() {
            lists.push(buckets);
        }
        leader.get_or_insert((a.name, a.metadata, *h));
    }
    let (name, metadata, mut h) = leader.expect("a leading histogram");
    let groups = merge_groups(
        lists,
        |a: &HistogramBucket, b: &HistogramBucket| java_double_compare(a.key, b.key) == Ordering::Less,
        |a, b| java_double_compare(a.key, b.key) == Ordering::Equal,
    );
    h.buckets = groups
        .into_iter()
        .map(|g| {
            let (key, n) = (g[0].key, g.len());
            let doc_count = g.iter().map(|b| b.doc_count).sum();
            let aggs = reduce_several(g.into_iter().map(|b| b.aggs).collect(), n)?;
            Ok(HistogramBucket { key, doc_count, aggs })
        })
        .collect::<Result<Vec<_>, EsException>>()?;
    Ok(InternalAggregation { name, metadata, body: InternalBody::Histogram(Box::new(h)) })
}

/// InternalDateHistogram's leader reducer, partially, as a histogram's;
/// its keys compared as doubles (reduceBuckets holds the current key in
/// a double)
fn reduce_date_histogram(aggs: Vec<InternalAggregation>) -> Result<InternalAggregation, EsException> {
    let mut leader: Option<(String, es_codec::stream::Generic, InternalDateHistogram)> = None;
    let mut lists = Vec::with_capacity(aggs.len());
    for a in aggs {
        let InternalBody::DateHistogram(mut h) = a.body else { continue };
        let buckets = std::mem::take(&mut h.buckets);
        if !buckets.is_empty() {
            lists.push(buckets);
        }
        leader.get_or_insert((a.name, a.metadata, *h));
    }
    let (name, metadata, mut h) = leader.expect("a leading date histogram");
    let groups = merge_groups(
        lists,
        |a: &DateHistogramBucket, b: &DateHistogramBucket| a.key < b.key,
        |a, b| a.key as f64 == b.key as f64,
    );
    h.buckets = groups
        .into_iter()
        .map(|g| {
            let (key, n) = (g[0].key, g.len());
            let doc_count = g.iter().map(|b| b.doc_count).sum();
            let aggs = reduce_several(g.into_iter().map(|b| b.aggs).collect(), n)?;
            Ok(DateHistogramBucket { key, doc_count, aggs })
        })
        .collect::<Result<Vec<_>, EsException>>()?;
    Ok(InternalAggregation { name, metadata, body: InternalBody::DateHistogram(Box::new(h)) })
}

/// The roundings of an auto date histogram's result: the last of
/// buildRoundings, in the time zone of the first
fn auto_roundings(infos: &[AutoRoundingInfo]) -> Result<super::auto_date_histogram::Roundings, EsException> {
    let all = super::auto_date_histogram::ROUNDINGS.len();
    let zone = match infos.first().map(|i| &i.rounding) {
        Some(Rounding::TimeUnit { zone, .. }) if infos.len() <= all => es_data::java_time::TimeZone::of(zone),
        _ => None,
    };
    let zone = zone.ok_or_else(|| EsException::internal("the roundings of an auto date histogram"))?;
    Ok(super::auto_date_histogram::Roundings::at(all - infos.len(), zone))
}

/// reduceBucket: the doc counts summed, the sub-aggregations reduced (a
/// BucketReducer), the key given
fn reduce_date_buckets(key: i64, buckets: Vec<DateHistogramBucket>) -> Result<DateHistogramBucket, EsException> {
    let n = buckets.len();
    let doc_count = buckets.iter().map(|b| b.doc_count).sum();
    let aggs = reduce_several(buckets.into_iter().map(|b| b.aggs).collect(), n)?;
    Ok(DateHistogramBucket { key, doc_count, aggs })
}

/// InternalAutoDateHistogram's leader reducer, partially: reduceBuckets
/// (the buckets merged by key through a priority queue, each run of keys
/// that round alike at the coarsest rounding a result reached reduced
/// into one bucket keyed by the run's first) and mergeBucketsIfNeeded
/// (while there are more buckets than the target times the rounding's
/// largest inner interval, the next rounding, mergeBuckets keying each
/// run by its rounded key); the leader's roundings, empty results, format
/// and target, an inner interval of 1
fn reduce_auto_date_histogram(aggs: Vec<InternalAggregation>) -> Result<InternalAggregation, EsException> {
    let mut leader: Option<(String, es_codec::stream::Generic, InternalAutoDateHistogram)> = None;
    let mut idx = 0usize;
    let mut lists = Vec::with_capacity(aggs.len());
    for a in aggs {
        let InternalBody::AutoDateHistogram(mut h) = a.body else { continue };
        idx = idx.max(h.rounding_idx.max(0) as usize);
        let buckets = std::mem::take(&mut h.buckets);
        if !buckets.is_empty() {
            lists.push(buckets);
        }
        leader.get_or_insert((a.name, a.metadata, *h));
    }
    let (name, metadata, mut h) = leader.expect("a leading auto date histogram");
    let roundings = auto_roundings(&h.roundings)?;
    let dsl = crate::action::dsl_exception;
    let mut rounded = Vec::with_capacity(lists.len());
    for list in lists {
        let keyed = list.into_iter().map(|b| Ok((roundings.round(idx, b.key).map_err(dsl)?, b))).collect::<Result<Vec<_>, EsException>>()?;
        rounded.push(keyed);
    }
    let groups = merge_groups(rounded, |a: &(i64, DateHistogramBucket), b| a.1.key < b.1.key, |a, b| a.0 == b.0);
    let mut buckets = Vec::with_capacity(groups.len());
    for g in groups {
        let key = g[0].1.key;
        buckets.push(reduce_date_buckets(key, g.into_iter().map(|(_, b)| b).collect())?);
    }
    let target = i64::from(h.target_buckets);
    while buckets.len() as i64 > target * roundings.infos[idx].max_inner() && idx < roundings.len() - 1 {
        idx += 1;
        // mergeBuckets: each run of equal rounded keys reduced
        let mut merged = Vec::new();
        let mut run: Vec<DateHistogramBucket> = Vec::new();
        let mut current = None;
        for mut b in buckets {
            let key = roundings.round(idx, b.key).map_err(dsl)?;
            if let Some(k) = current.filter(|&k| k != key) {
                merged.push(reduce_date_buckets(k, std::mem::take(&mut run))?);
            }
            current = Some(key);
            b.key = key;
            run.push(b);
        }
        if let Some(k) = current {
            merged.push(reduce_date_buckets(k, run)?);
        }
        buckets = merged;
    }
    h.buckets = buckets;
    h.rounding_idx = idx as i32;
    h.inner_interval = 1;
    Ok(InternalAggregation { name, metadata, body: InternalBody::AutoDateHistogram(Box::new(h)) })
}

/// InternalVariableWidthHistogram.reduceBucket: the bounds' union, the
/// centroid the doc-count-weighted mean of the centroids (summed in the
/// list's order), the sub-aggregations reduced with the first bucket's
fn reduce_width_bucket(buckets: Vec<VariableWidthBucket>) -> Result<VariableWidthBucket, EsException> {
    let n = buckets.len();
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut sum = 0.0;
    let mut doc_count = 0i64;
    let mut lists = Vec::with_capacity(n);
    for b in buckets {
        min = java_min(min, b.min);
        max = java_max(max, b.max);
        sum += b.doc_count as f64 * b.centroid;
        doc_count += b.doc_count;
        lists.push(b.aggs);
    }
    let aggs = reduce_several(lists, n)?;
    Ok(VariableWidthBucket { centroid: sum / doc_count as f64, doc_count, min, max, aggs })
}

/// InternalVariableWidthHistogram's leader reducer, partially
/// (reduceBuckets): the buckets merged by centroid (Double.compare)
/// through a priority queue, those of one centroid reduced together, then
/// mergeBucketsIfNeeded: the two closest centroids of the plan merged
/// until the target number of buckets remains, and each planned range of
/// more than one bucket reduced from the last range back, the range's
/// buckets from its end down to its start; the leader's empty results,
/// format and target
fn reduce_variable_width_histogram(aggs: Vec<InternalAggregation>) -> Result<InternalAggregation, EsException> {
    let mut leader: Option<(String, es_codec::stream::Generic, InternalVariableWidthHistogram)> = None;
    let mut lists = Vec::with_capacity(aggs.len());
    for a in aggs {
        let InternalBody::VariableWidthHistogram(mut h) = a.body else { continue };
        let buckets = std::mem::take(&mut h.buckets);
        if !buckets.is_empty() {
            lists.push(buckets);
        }
        leader.get_or_insert((a.name, a.metadata, *h));
    }
    let (name, metadata, mut h) = leader.expect("a leading variable width histogram");
    let groups = merge_groups(
        lists,
        |a: &VariableWidthBucket, b: &VariableWidthBucket| java_double_compare(a.centroid, b.centroid) == Ordering::Less,
        |a, b| java_double_compare(a.centroid, b.centroid) == Ordering::Equal,
    );
    let buckets = groups.into_iter().map(reduce_width_bucket).collect::<Result<Vec<_>, EsException>>()?;
    // mergeBucketsIfNeeded: the plan (BucketRange: start, end, centroid,
    // doc count)
    let mut ranges: Vec<(usize, usize, f64, i64)> = buckets.iter().enumerate().map(|(i, b)| (i, i, b.centroid, b.doc_count)).collect();
    while ranges.len() > h.target_buckets.max(0) as usize {
        let mut closest = 0;
        let mut smallest = f64::INFINITY;
        for i in 0..ranges.len() - 1 {
            let d = ranges[i + 1].2 - ranges[i].2;
            if d < smallest {
                closest = i;
                smallest = d;
            }
        }
        let next = ranges.remove(closest + 1);
        // BucketRange.mergeWith
        let r = &mut ranges[closest];
        r.0 = r.0.min(next.0);
        r.1 = r.1.max(next.1);
        if r.3 + next.3 > 0 {
            r.2 = ((r.2 * r.3 as f64) + (next.2 * next.3 as f64)) / (r.3 + next.3) as f64;
            r.3 += next.3;
        }
    }
    // mergeBucketsWithPlan
    let mut slots: Vec<Option<VariableWidthBucket>> = buckets.into_iter().map(Some).collect();
    for &(start, end, _, _) in ranges.iter().rev() {
        if start == end {
            continue;
        }
        let to_merge: Vec<VariableWidthBucket> = (start..=end).rev().map(|i| slots[i].take().expect("a bucket")).collect();
        slots[start] = Some(reduce_width_bucket(to_merge)?);
    }
    h.buckets = slots.into_iter().flatten().collect();
    Ok(InternalAggregation { name, metadata, body: InternalBody::VariableWidthHistogram(Box::new(h)) })
}

fn terms_of(a: &InternalAggregation) -> &InternalTerms {
    match &a.body {
        InternalBody::Terms(t) => t,
        _ => unreachable!("a terms aggregation's results are terms"),
    }
}

/// LongTerms.convertLongTermsToDouble: the keys as doubles, the rest kept
fn long_to_double(mut a: InternalAggregation) -> InternalAggregation {
    if let InternalBody::Terms(t) = &mut a.body {
        if let Some(m) = &mut t.mapped {
            if m.kind == TermsKind::Long {
                m.kind = TermsKind::Double;
                for b in &mut m.buckets {
                    if let TermKey::Long(v) = b.key {
                        b.key = TermKey::Double(v as f64);
                    }
                    if !m.show_term_doc_count_error {
                        b.doc_count_error = 0;
                    }
                }
            }
        }
    }
    a
}

fn kind_of(a: &InternalAggregation) -> Option<TermsKind> {
    terms_of(a).mapped.as_ref().map(|m| m.kind)
}

/// The terms reduction of the leader (the first result) and the results
/// after it: LongTerms' and DoubleTerms' leader reducers first make long
/// terms doubles when a double terms takes part (a long leader keeps only
/// the long and double terms), then TermsAggregationReducer
fn reduce_terms(aggs: Vec<InternalAggregation>, size: usize) -> Result<InternalAggregation, EsException> {
    let aggs = match kind_of(&aggs[0]) {
        Some(TermsKind::Long) => {
            let kept: Vec<InternalAggregation> =
                aggs.into_iter().filter(|a| matches!(kind_of(a), Some(TermsKind::Long | TermsKind::Double))).collect();
            if kept.iter().any(|a| kind_of(a) == Some(TermsKind::Double)) {
                kept.into_iter().map(long_to_double).collect()
            } else {
                kept
            }
        }
        Some(TermsKind::Double) => aggs.into_iter().map(long_to_double).collect(),
        _ => aggs,
    };
    let name = aggs[0].name.clone();
    let metadata = aggs[0].metadata.clone();
    let this = terms_of(&aggs[0]).clone();
    let this_mapped = this.mapped.as_ref().expect("a leading terms is mapped");
    let (kind, show) = (this_mapped.kind, this_mapped.show_term_doc_count_error);
    let mut lists: Vec<Vec<TermsBucket>> = Vec::new();
    let mut this_reduce_order: Option<BucketOrder> = None;
    let mut other = 0i64;
    let mut sum_error = 0i64;
    for a in aggs {
        let InternalBody::Terms(t) = a.body else { unreachable!("terms") };
        let InternalTerms { reduce_order, order, mapped, .. } = *t;
        // canLeadReduction: UnmappedTerms take no part
        let Some(mut m) = mapped else { continue };
        if m.kind != kind {
            return Err(EsException::illegal_argument(format!(
                "Merging/Reducing the aggregations failed when computing the aggregation [{name}] because the field you gave in \
                 the aggregation query existed as two different types in two different indices"
            )));
        }
        this_reduce_order = match this_reduce_order {
            None => Some(reduce_order),
            Some(o) if o != this.order && o != reduce_order => Some(this.order.clone()),
            keep => keep,
        };
        other += m.other_doc_count;
        let error = doc_count_error(&order, &m);
        if sum_error != -1 {
            sum_error = if error == -1 { -1 } else { sum_error + error };
        }
        if show {
            m.buckets.iter_mut().for_each(|b| b.doc_count_error -= error);
        }
        if !m.buckets.is_empty() {
            lists.push(m.buckets);
        }
    }
    let reduce_order = this_reduce_order.unwrap_or_else(|| this.order.clone());
    // reduceBuckets: results in key order merge sorted; otherwise (an empty
    // result's reduce order is its order) grouped through a HashMap
    let key_order = reduce_order.is_key_order();
    let asc = reduce_order.is_key_asc();
    let groups = if key_order { merge_by_key(lists, asc) } else { legacy_groups(lists, &this_mapped.format)? };
    let mut result = Vec::new();
    if this.order.is_key_order() && this.min_doc_count <= 1 {
        for g in groups {
            if result.len() < this.required_size.max(0) as usize {
                result.push(reduce_bucket(g, show)?);
            } else {
                other += g.iter().map(|b| b.doc_count).sum::<i64>();
            }
        }
    } else {
        for g in groups {
            result.push(reduce_bucket(g, show)?);
        }
    }
    if show {
        for r in &mut result {
            if sum_error == -1 {
                r.doc_count_error = -1;
            } else {
                r.doc_count_error += sum_error;
            }
        }
    }
    // one result reduced alone has no error (a data node has no batched
    // results)
    let doc_count_error = if sum_error == -1 { -1 } else if size == 1 { 0 } else { sum_error };
    Ok(InternalAggregation {
        name,
        metadata,
        body: InternalBody::Terms(Box::new(InternalTerms {
            reduce_order: match (key_order, asc) {
                (true, true) => BucketOrder::KeyAsc,
                (true, false) => BucketOrder::KeyDesc,
                (false, _) => reduce_order,
            },
            order: this.order.clone(),
            required_size: this.required_size,
            min_doc_count: this.min_doc_count,
            mapped: Some(MappedTerms {
                kind,
                doc_count_error: Some(doc_count_error),
                format: this_mapped.format.clone(),
                shard_size: this_mapped.shard_size,
                show_term_doc_count_error: show,
                other_doc_count: other,
                buckets: result,
            }),
        })),
    })
}

/// getDocCountError: none for a result short of its shard size or in key
/// order; by count descending, its own error or its smallest count;
/// otherwise unbounded (-1)
fn doc_count_error(order: &BucketOrder, m: &MappedTerms) -> i64 {
    let n = m.buckets.len();
    if n == 0 || (n as i64) < m.shard_size as i64 || order.is_key_order() {
        0
    } else if order.is_count_desc() {
        m.doc_count_error.unwrap_or_else(|| m.buckets.iter().map(|b| b.doc_count).min().unwrap_or(0))
    } else {
        -1
    }
}

/// reduceLegacy: the buckets grouped by their getKey() in a `new
/// HashMap<>()` filled by computeIfAbsent, the groups in its iteration
/// order, each group's buckets in the order they came
fn legacy_groups(lists: Vec<Vec<TermsBucket>>, format: &DocValueFormat) -> Result<Vec<Vec<TermsBucket>>, EsException> {
    #[derive(PartialEq)]
    enum Key {
        Text(String),
        Long(i64),
        /// Double.equals: by doubleToLongBits
        Bits(i64),
    }
    let mut keys: Vec<Key> = Vec::new();
    let mut hashes: Vec<i32> = Vec::new();
    let mut groups: Vec<Vec<TermsBucket>> = Vec::new();
    for b in lists.into_iter().flatten() {
        let key = match &b.key {
            // StringTerms.Bucket.getKey: the key as its format prints it
            TermKey::Bytes(t) => Key::Text(match format {
                DocValueFormat::Raw => String::from_utf8_lossy(t).into_owned(),
                DocValueFormat::Ip => match <&[u8; 16]>::try_from(t.as_slice()) {
                    Ok(b) => es_data::inet::to_addr_string(es_data::inet::Addr::decode(b)),
                    Err(_) => return Err(EsException::internal("an ip term that is not 16 bytes")),
                },
                other => return Err(not_supported(&format!("reducing terms of the format {other:?} out of key order"))),
            }),
            TermKey::Long(v) => Key::Long(*v),
            TermKey::Double(v) => Key::Bits(if v.is_nan() { 0x7ff8_0000_0000_0000 } else { v.to_bits() as i64 }),
        };
        match keys.iter().position(|k| *k == key) {
            Some(i) => groups[i].push(b),
            None => {
                hashes.push(match &key {
                    Key::Text(s) => string_hash_code(s),
                    // Long.hashCode and Double.hashCode
                    Key::Long(v) | Key::Bits(v) => (v ^ ((*v as u64) >> 32) as i64) as i32,
                });
                keys.push(key);
                groups.push(vec![b]);
            }
        }
    }
    let mut slots: Vec<Option<Vec<TermsBucket>>> = groups.into_iter().map(Some).collect();
    Ok(compute_if_absent_hash_order(&hashes).into_iter().map(|i| slots[i].take().expect("each group once")).collect())
}

/// reduceMergeSort: the lists' buckets merged by key through a Lucene
/// PriorityQueue, each key's buckets in the order the queue gives them
fn merge_by_key(lists: Vec<Vec<TermsBucket>>, asc: bool) -> Vec<Vec<TermsBucket>> {
    let cmp = move |a: &TermKey, b: &TermKey| if asc { key_cmp(a, b) } else { key_cmp(b, a) };
    merge_groups(lists, |a, b| cmp(&a.key, &b.key) == Ordering::Less, |a, b| cmp(&a.key, &b.key) == Ordering::Equal)
}

/// Sorted lists merged through a Lucene PriorityQueue of their heads
/// (`less` its lessThan), the items `same` as the one before them grouped
/// with it, each group's items in the order the queue gives them
fn merge_groups<T>(lists: Vec<Vec<T>>, less: impl Fn(&T, &T) -> bool, same: impl Fn(&T, &T) -> bool) -> Vec<Vec<T>> {
    // first the places, in order, then the items moved out
    let mut places: Vec<Vec<(usize, usize)>> = Vec::new();
    {
        let lists = &lists;
        let mut pq = PriorityQueue::new(|a: &(usize, usize), b: &(usize, usize)| less(&lists[a.0][a.1], &lists[b.0][b.1]));
        for (i, l) in lists.iter().enumerate() {
            if !l.is_empty() {
                pq.add((i, 0));
            }
        }
        let mut group: Vec<(usize, usize)> = Vec::new();
        let mut last: Option<(usize, usize)> = None;
        while let Some(&top) = pq.top() {
            if let Some(l) = last {
                if !same(&lists[top.0][top.1], &lists[l.0][l.1]) {
                    places.push(std::mem::take(&mut group));
                }
            }
            last = Some(top);
            group.push(top);
            if top.1 + 1 < lists[top.0].len() {
                pq.top_mut().expect("a top").1 += 1;
                pq.update_top();
            } else {
                pq.pop();
            }
        }
        if !group.is_empty() {
            places.push(group);
        }
    }
    let mut slots: Vec<Vec<Option<T>>> = lists.into_iter().map(|l| l.into_iter().map(Some).collect()).collect();
    places.into_iter().map(|g| g.into_iter().map(|(l, p)| slots[l][p].take().expect("each item once")).collect()).collect()
}

/// reduceBucket: the doc counts summed, the doc count errors summed
/// (unbounded when a bucket's is or without show_term_doc_count_error),
/// the sub-aggregations reduced, the first bucket's key
fn reduce_bucket(buckets: Vec<TermsBucket>, show: bool) -> Result<TermsBucket, EsException> {
    let mut doc_count = 0i64;
    let mut error = 0i64;
    let mut lists = Vec::with_capacity(buckets.len());
    let mut key = None;
    for b in buckets {
        doc_count += b.doc_count;
        if error != -1 {
            error = if !show || b.doc_count_error == -1 { -1 } else { error + b.doc_count_error };
        }
        key.get_or_insert(b.key);
        lists.push(b.aggs);
    }
    let aggs = reduce_list(lists)?;
    Ok(TermsBucket { doc_count, doc_count_error: error, aggs, key: key.expect("a bucket") })
}

/// ScriptedMetricAggregatorFactory.deepCopyScript: the reduce script with
/// the aggregation's params merged into its own (mergeParams: a clash
/// was refused when the aggregation was built), which Script.writeTo
/// writes in key order (writeMapWithConsistentOrder)
fn with_agg_params(script: &es_transport::update::Script, agg: Option<&Generic>) -> es_transport::update::Script {
    let entries = |g: Option<&Generic>| match g {
        Some(Generic::Map { entries, .. }) => entries.clone(),
        _ => Vec::new(),
    };
    let mut params = entries(Some(&script.params));
    for (k, v) in entries(agg) {
        if !params.iter().any(|(p, _)| *p == k) {
            params.push((k, v));
        }
    }
    let key = |g: &Generic| match g {
        Generic::String(s) => s.encode_utf16().collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    params.sort_by_key(|(k, _)| key(k));
    es_transport::update::Script { params: Generic::Map { linked: false, entries: params }, ..script.clone() }
}

/// The coordinator's reading of a shard's results, each in request order
/// (`specs`): each wire result as the shard result this node's own shards
/// give (the inverse of shard_result), for the final reduce. The result
/// types read: terms, the numeric metrics, cardinality, the single bucket
/// aggregations, filters, histograms and ranges; the others are not
/// supported.
pub(crate) fn shard_aggs_of(
    specs: &[super::AggSpec],
    aggs: Vec<InternalAggregation>,
    params: &crate::search_params::SearchParams,
) -> Result<Vec<ShardAgg>, EsException> {
    if specs.len() != aggs.len() {
        return Err(EsException::internal(format!("{} aggregation results for {} aggregations", aggs.len(), specs.len())));
    }
    specs.iter().zip(aggs).map(|(s, a)| shard_agg_of(s, a, params)).collect()
}

/// A sort value as SearchSortValues.toXContent renders it
fn sort_value_json(v: &SortFieldValue) -> String {
    let string = |s: &str| serde_json::Value::String(s.to_string()).to_string();
    match v {
        SortFieldValue::Null => "null".to_string(),
        SortFieldValue::String(s) => string(s),
        SortFieldValue::Int(i) => i.to_string(),
        SortFieldValue::Long(l) => l.to_string(),
        SortFieldValue::Float(f) => es_data::java_fmt::json_float(*f),
        SortFieldValue::Double(d) => crate::sort::json_double(*d),
        SortFieldValue::Bool(b) => b.to_string(),
        SortFieldValue::BytesRef(bytes) => string(&String::from_utf8_lossy(bytes)),
        SortFieldValue::BigInteger(digits) => digits.clone(),
    }
}

/// A shard's InternalTopHits as another node sent it: its top docs (each
/// with its sort values) and their fetched hits, rendered as this node
/// renders its own (the sort values' place kept for the reduce)
fn shard_top_hits_of(t: TopHitsResult, params: &crate::search_params::SearchParams) -> Result<super::top_hits::ShardTopHits, EsException> {
    use super::top_hits::{TopHit, SORT_MARK};
    if t.top_docs.docs.len() != t.hits.hits.len() {
        return Err(EsException::internal(format!("a top_hits result of {} docs and {} hits", t.top_docs.docs.len(), t.hits.hits.len())));
    }
    let sorted = t.top_docs.sort_fields.is_some();
    let mut hits = Vec::with_capacity(t.hits.hits.len());
    for (d, h) in t.top_docs.docs.iter().zip(&t.hits.hits) {
        if h.explanation.is_some() || !h.highlight_fields.is_empty() {
            return Err(not_supported("a top hit's explanation or highlighting from another node"));
        }
        let mut json = String::new();
        crate::ccs::hit_json_sorted(h, params, false, sorted.then_some(SORT_MARK), &mut json)?;
        let (head, tail) = match json.split_once(&format!(",\"sort\":{SORT_MARK}")) {
            Some((head, tail)) => (head.to_string(), tail.to_string()),
            None => (json, String::new()),
        };
        hits.push(TopHit {
            doc: d.doc,
            score: d.score,
            values: d.fields.iter().map(crate::sort::SortValue::from_wire).collect::<Result<Vec<_>, _>>()?,
            formatted: h.sort_formatted.iter().map(sort_value_json).collect(),
            head,
            tail,
        });
    }
    Ok(super::top_hits::ShardTopHits {
        total: t.top_docs.total.max(0) as u64,
        max_score: t.top_docs.max_score,
        wire_sort: t.top_docs.sort_fields,
        hits,
        total_as_int: params.total_hits_as_int,
        ..Default::default()
    })
}

/// The Format of a DocValueFormat a shard result carries
fn format_of(f: &DocValueFormat) -> Result<Format, EsException> {
    Ok(match f {
        DocValueFormat::Raw => Format::Raw,
        DocValueFormat::Bool => Format::Boolean,
        DocValueFormat::DateTime { pattern, locale, zone, nanos: false, .. } if zone == "Z" || zone == "UTC" => {
            let locale = es_data::date::parse_locale(locale).ok_or_else(|| EsException::internal(format!("an unknown locale [{locale}]")))?;
            Format::Date(
                es_data::date::mapped_formatter(pattern, locale)
                    .map_err(|e| EsException::internal(format!("the date format [{pattern}] of a shard result: {e:?}")))?,
            )
        }
        DocValueFormat::Decimal(pattern) => super::decimal_format(pattern).map_err(crate::action::dsl_exception)?,
        other => return Err(not_supported(&format!("an aggregation result in the format {other:?} from another node"))),
    })
}

/// The HistFormat of a histogram's or a range's DocValueFormat
fn hist_format_of(f: &DocValueFormat) -> Result<HistFormat, EsException> {
    Ok(match f {
        DocValueFormat::Raw => HistFormat::Raw,
        DocValueFormat::DateTime { pattern, locale, zone, nanos: false, .. } => {
            let locale = es_data::date::parse_locale(locale).ok_or_else(|| EsException::internal(format!("an unknown locale [{locale}]")))?;
            let formatter = es_data::date::mapped_formatter(pattern, locale)
                .map_err(|e| EsException::internal(format!("the date format [{pattern}] of a shard result: {e:?}")))?;
            let zone = es_data::java_time::TimeZone::of(zone).ok_or_else(|| EsException::internal(format!("an unknown time zone [{zone}]")))?;
            HistFormat::Date(formatter, zone)
        }
        DocValueFormat::Decimal(pattern) => HistFormat::Decimal(
            es_data::java_text::interned(pattern).map_err(|e| EsException::internal(format!("the decimal format [{pattern}]: {e:?}")))?,
        ),
        other => return Err(not_supported(&format!("a histogram or range in the format {other:?} from another node"))),
    })
}

fn key_format_of(f: &DocValueFormat) -> Result<KeyFormat, EsException> {
    Ok(match f {
        DocValueFormat::Raw => KeyFormat::Raw,
        DocValueFormat::Tsid => KeyFormat::Tsid,
        DocValueFormat::Ip => KeyFormat::Ip,
        other => return Err(not_supported(&format!("a terms key in the format {other:?} from another node"))),
    })
}

/// The result classes (by writeable name) an aggregation's shards answer
/// with: its own name, or those of its mapped and unmapped variants
fn result_fits(ty: &str, result: &str) -> bool {
    ty == result
        || match ty {
            "terms" => matches!(result, "sterms" | "lterms" | "dterms" | "umterms"),
            "percentiles" => matches!(result, "tdigest_percentiles" | "hdr_percentiles"),
            "percentile_ranks" => matches!(result, "tdigest_percentile_ranks" | "hdr_percentile_ranks"),
            "sampler" | "diversified_sampler" => matches!(result, "mapped_sampler" | "unmapped_sampler"),
            "random_sampler" => result == "mapped_random_sampler",
            "significant_terms" | "significant_text" => matches!(result, "sigsterms" | "siglterms" | "umsigterms"),
            "rare_terms" => matches!(result, "srareterms" | "lrareterms" | "umrareterms"),
            _ => false,
        }
}

fn shard_agg_of(spec: &super::AggSpec, a: InternalAggregation, params: &crate::search_params::SearchParams) -> Result<ShardAgg, EsException> {
    if a.name != spec.name {
        return Err(EsException::internal(format!("the result [{}] for the aggregation [{}]", a.name, spec.name)));
    }
    // the reduction casts each result to its builder's result class (a
    // ClassCastException in Elasticsearch): another class is an error
    let (ty, result) = (spec.kind.name(), a.writeable_name());
    if !result_fits(ty, result) {
        return Err(EsException::internal(format!("a [{result}] result for the [{ty}] aggregation [{}]", spec.name)));
    }
    let subs = |aggs: Vec<InternalAggregation>| shard_aggs_of(&spec.subs, aggs, params);
    let metric = |format: &DocValueFormat, mapped: bool, count: i64, min: f64, max: f64, sum: f64, sum_of_squares: f64| {
        Ok::<_, EsException>(ShardAgg::Metric { format: format_of(format)?, mapped, count: count.max(0) as u64, min, max, sum, sum_of_squares })
    };
    Ok(match a.body {
        // Min and Max: an empty one (nonEmpty false) cannot lead
        InternalBody::Min { format, value, non_empty } => metric(&format, non_empty, 0, value, f64::NEG_INFINITY, 0.0, 0.0)?,
        InternalBody::Max { format, value, non_empty } => metric(&format, non_empty, 0, f64::INFINITY, value, 0.0, 0.0)?,
        InternalBody::Sum { format, value } => metric(&format, true, 0, f64::INFINITY, f64::NEG_INFINITY, value, 0.0)?,
        InternalBody::Avg { format, sum, count } => metric(&format, true, count, f64::INFINITY, f64::NEG_INFINITY, sum, 0.0)?,
        InternalBody::ValueCount(count) => metric(&DocValueFormat::Raw, true, count, f64::INFINITY, f64::NEG_INFINITY, 0.0, 0.0)?,
        InternalBody::Stats { format, count, min, max, sum } => metric(&format, true, count, min, max, sum, 0.0)?,
        InternalBody::ExtendedStats { format, count, min, max, sum, sum_of_squares, .. } => {
            metric(&format, true, count, min, max, sum, sum_of_squares)?
        }
        InternalBody::Cardinality { counts, .. } => ShardAgg::Cardinality(
            counts
                .map(|c| {
                    let mut h = super::cardinality::Hll::new(c.precision);
                    match &c.sketch {
                        CardinalitySketch::Linear(hashes) => h.merge_encodings(hashes.iter().copied()),
                        CardinalitySketch::Registers(r) => h.merge_registers(r),
                    }
                    Box::new(h)
                }),
        ),
        InternalBody::WeightedAvg { format, sum, weight } => ShardAgg::WeightedAvg { sum, weight, format: format_of(&format)? },
        // a shard's composite: one format a source for all its buckets
        InternalBody::Composite(c) => {
            use super::composite::{Part, PartFormat};
            let formats = c
                .formats
                .iter()
                .map(|f| {
                    Ok(match f {
                        DocValueFormat::Raw => PartFormat::Raw,
                        DocValueFormat::Bool => PartFormat::Boolean,
                        DocValueFormat::Ip => PartFormat::Ip,
                        DocValueFormat::Tsid => PartFormat::Tsid,
                        DocValueFormat::DateTime { pattern, locale, zone, nanos, .. } => {
                            let locale =
                                es_data::date::parse_locale(locale).ok_or_else(|| EsException::internal(format!("an unknown locale [{locale}]")))?;
                            let f = es_data::date::mapped_formatter(pattern, locale)
                                .map_err(|e| EsException::internal(format!("the date format [{pattern}] of a shard result: {e:?}")))?;
                            let zone = es_data::java_time::TimeZone::of(zone)
                                .ok_or_else(|| EsException::internal(format!("an unknown time zone [{zone}]")))?;
                            PartFormat::Date { f, zone, nanos: *nanos }
                        }
                        other => return Err(not_supported(&format!("a composite key in the format {other:?} from another node"))),
                    })
                })
                .collect::<Result<Vec<_>, EsException>>()?;
            let mut buckets = Vec::with_capacity(c.buckets.len());
            for bk in c.buckets {
                if bk.formats != c.formats {
                    return Err(not_supported("a composite whose buckets have their own formats from another node"));
                }
                let key = bk
                    .key
                    .into_iter()
                    .map(|g| {
                        Ok(match g {
                            Generic::Null => Part::Missing,
                            Generic::Long(v) => Part::Long(v),
                            Generic::Int(v) => Part::Long(v.into()),
                            Generic::Double(v) => Part::Double(core_codec_lucene::segment_writer::double_to_sortable_long(v)),
                            Generic::BytesRef(bytes) => Part::Bytes(bytes),
                            other => return Err(EsException::internal(format!("a composite key part {other:?}"))),
                        })
                    })
                    .collect::<Result<Vec<_>, EsException>>()?;
                buckets.push(super::Bucket { key, count: bk.doc_count.max(0) as u64, subs: subs(bk.aggs)? });
            }
            ShardAgg::Composite(Box::new(super::composite::ShardComposite::of_parts(formats, buckets, c.early_terminated)))
        }
        // the t-digest percentiles and ranks: the state a shard sent, none
        // when it collected nothing
        InternalBody::Percentiles { format, state, .. } => {
            ShardAgg::Digest { format: format_of(&format)?, digest: state.map(|s| Box::new(s.digest)) }
        }
        // median_absolute_deviation: a shard's sketch, the empty one of a
        // shard that collected nothing as none
        InternalBody::Mad { format, sketch, .. } => ShardAgg::Digest {
            format: format_of(&format)?,
            digest: Some(sketch.digest).filter(|d| d.size() > 0).map(Box::new),
        },
        InternalBody::Hdr { format, state, .. } => ShardAgg::Hdr { format: format_of(&format)?, histogram: state.map(|s| Box::new(s.0)) },
        InternalBody::Significant(s) => {
            use super::significant::{Keys, ShardSig, SigKey};
            let sig = match s.mapped {
                None => ShardSig::of_wire(None, 0, 0, Vec::new()),
                Some(m) => {
                    let keys = if m.long { Keys::Long(format_of(&m.format)?) } else { Keys::Bytes(key_format_of(&m.format)?) };
                    let buckets = m
                        .buckets
                        .into_iter()
                        .map(|b| {
                            let key = match b.key {
                                SignificantKey::Bytes(t) => SigKey::Bytes(t),
                                SignificantKey::Long(v) => SigKey::Long(v),
                            };
                            Ok((key, b.subset_df, b.superset_df, subs(b.aggs)?))
                        })
                        .collect::<Result<Vec<_>, EsException>>()?;
                    ShardSig::of_wire(Some(keys), m.subset_size, m.superset_size, buckets)
                }
            }
            .map_err(crate::action::dsl_exception)?;
            ShardAgg::Significant(Box::new(sig))
        }
        InternalBody::RareTerms(r) => {
            use super::rare_terms::{RareKeys, ShardRare};
            let (keys, frequent) = match r.mapped {
                None => (RareKeys::Unmapped, Vec::new()),
                Some(m) => {
                    let frequent = m.filter.hashes.iter().map(|h| *h as u64).collect();
                    let keys = if m.long {
                        let buckets = m
                            .buckets
                            .into_iter()
                            .map(|b| match b.key {
                                SignificantKey::Long(v) => Ok(super::Bucket { key: v, count: b.doc_count.max(0) as u64, subs: subs(b.aggs)? }),
                                SignificantKey::Bytes(_) => Err(EsException::internal("a long rare term of bytes".to_string())),
                            })
                            .collect::<Result<Vec<_>, EsException>>()?;
                        RareKeys::Long(format_of(&m.format)?, buckets)
                    } else {
                        let buckets = m
                            .buckets
                            .into_iter()
                            .map(|b| match b.key {
                                SignificantKey::Bytes(t) => Ok(super::Bucket { key: t, count: b.doc_count.max(0) as u64, subs: subs(b.aggs)? }),
                                SignificantKey::Long(_) => Err(EsException::internal("a string rare term of a long".to_string())),
                            })
                            .collect::<Result<Vec<_>, EsException>>()?;
                        RareKeys::Bytes(key_format_of(&m.format)?, buckets)
                    };
                    (keys, frequent)
                }
            };
            ShardAgg::RareTerms(Box::new(ShardRare { keys, frequent, max_doc_count: r.max_doc_count }))
        }
        // an UnmappedSampler carries no sub-aggregations
        InternalBody::Single { kind: SingleKind::UnmappedSampler, doc_count, aggs } if aggs.is_empty() => {
            ShardAgg::Single { doc_count: doc_count.max(0) as u64, aggs: Vec::new() }
        }
        InternalBody::Single { doc_count, aggs, .. } => ShardAgg::Single { doc_count: doc_count.max(0) as u64, aggs: subs(aggs)? },
        // a random sampler's shard result is its sampled doc count and
        // sub-aggregations (the seeds and probability are the request's)
        InternalBody::RandomSampler { doc_count, aggs, .. } => ShardAgg::Single { doc_count: doc_count.max(0) as u64, aggs: subs(aggs)? },
        InternalBody::TimeSeries { keyed, buckets, .. } => ShardAgg::TimeSeries(Box::new(super::time_series::ShardTimeSeries {
            keyed,
            buckets: buckets
                .into_iter()
                .map(|x| Ok((x.key, x.doc_count.max(0) as u64, subs(x.aggs)?)))
                .collect::<Result<Vec<_>, EsException>>()?,
        })),
        InternalBody::TopHits(t) => ShardAgg::TopHits(Box::new(shard_top_hits_of(*t, params)?)),
        // a shard's one combined value (a list of one null when the
        // shard's bucket was empty)
        InternalBody::ScriptedMetric { aggregations, .. } => {
            let [value]: [Generic; 1] = aggregations
                .try_into()
                .map_err(|a: Vec<Generic>| EsException::internal(format!("a scripted_metric shard result of {} values", a.len())))?;
            let combined = super::scripted_metric::from_generic(value)
                .map_err(|t| not_supported(&format!("a scripted_metric value of type {t} from another node")))?;
            ShardAgg::ScriptedMetric(Box::new(combined))
        }
        InternalBody::MatrixStats { stats, .. } => {
            ShardAgg::MatrixStats(stats.map(|s| Box::new(super::matrix_stats::RunningStats::from_wire(&s))))
        }
        // the rounding index is into the roundings the builder's minimum
        // interval starts, as this node's own
        InternalBody::AutoDateHistogram(h) => {
            let mut buckets = h
                .buckets
                .into_iter()
                .map(|x| Ok(Bucket { key: x.key, count: x.doc_count.max(0) as u64, subs: subs(x.aggs)? }))
                .collect::<Result<Vec<_>, EsException>>()?;
            buckets.sort_by_key(|x| x.key);
            ShardAgg::AutoDateHistogram {
                format: hist_format_of(&h.format)?,
                buckets,
                idx: h.rounding_idx.max(0) as usize,
                empty: subs(h.empty_aggs)?,
            }
        }
        InternalBody::VariableWidthHistogram(h) => {
            let mut buckets = h
                .buckets
                .into_iter()
                .map(|x| Ok(Bucket { key: [x.centroid, x.min, x.max], count: x.doc_count.max(0) as u64, subs: subs(x.aggs)? }))
                .collect::<Result<Vec<_>, EsException>>()?;
            buckets.sort_by(|x, y| x.key[0].total_cmp(&y.key[0]));
            ShardAgg::VariableWidthHistogram { format: hist_format_of(&h.format)?, buckets, empty: subs(h.empty_aggs)? }
        }
        InternalBody::Adjacency(buckets) => ShardAgg::Adjacency(
            buckets
                .into_iter()
                .map(|b| Ok((b.key.unwrap_or_default(), b.doc_count.max(0) as u64, subs(b.aggs)?)))
                .collect::<Result<Vec<_>, EsException>>()?,
        ),
        InternalBody::IpRange { buckets, .. } => {
            let bound = |b: Option<Vec<u8>>| -> Result<Option<[u8; 16]>, EsException> {
                b.map(|v| <[u8; 16]>::try_from(v.as_slice()).map_err(|_| EsException::internal(format!("an ip range bound of {} bytes", v.len()))))
                    .transpose()
            };
            let mut ranges = Vec::new();
            let mut counts = Vec::new();
            for x in buckets {
                ranges.push(super::ip_range::BinaryRange::of_parts(x.key, bound(x.from)?, bound(x.to)?));
                counts.push((x.doc_count.max(0) as u64, subs(x.aggs)?));
            }
            ShardAgg::IpRange(Box::new(super::ip_range::ShardIpRange { ranges, buckets: counts }))
        }
        InternalBody::IpPrefix { buckets, .. } => ShardAgg::IpPrefix(Box::new(super::ip_prefix::ShardIpPrefix {
            buckets: buckets
                .into_iter()
                .map(|b| Ok((b.key, b.doc_count.max(0) as u64, subs(b.aggs)?)))
                .collect::<Result<Vec<_>, EsException>>()?,
        })),
        InternalBody::GeoBounds { top, bottom, pos_left, pos_right, neg_left, neg_right, .. } => {
            ShardAgg::GeoBounds { top, bottom, pos_left, pos_right, neg_left, neg_right }
        }
        InternalBody::GeoCentroid { centroid, count } => ShardAgg::GeoCentroid { centroid, count: count.max(0) as u64 },
        // the cells by id, as this node's shards keep them
        InternalBody::GeoGrid { buckets, .. } => {
            let mut buckets = buckets
                .into_iter()
                .map(|b| Ok(super::Bucket { key: b.hash, count: b.doc_count.max(0) as u64, subs: subs(b.aggs)? }))
                .collect::<Result<Vec<_>, EsException>>()?;
            buckets.sort_by_key(|b| b.key);
            ShardAgg::GeoGrid { buckets }
        }
        InternalBody::GeoDistance { buckets, .. } => {
            let mut ranges = Vec::new();
            let mut counts = Vec::new();
            for x in buckets {
                ranges.push(super::range::Built { key: x.key, from: x.from, to: x.to, original_from: x.from, original_to: x.to });
                counts.push((x.doc_count.max(0) as u64, subs(x.aggs)?));
            }
            ShardAgg::Range(Box::new(super::range::ShardRange { format: super::range::RangeFormat::Numeric(HistFormat::Raw), ranges, buckets: counts }))
        }
        // a histogram's buckets by key ascending, each double key as a
        // sortable long; with min_doc_count 0, the sub-aggregations' empty
        // results
        InternalBody::Histogram(h) => {
            let mut buckets = h
                .buckets
                .into_iter()
                .map(|x| {
                    Ok(Bucket {
                        key: core_codec_lucene::segment_writer::double_to_sortable_long(x.key),
                        count: x.doc_count.max(0) as u64,
                        subs: subs(x.aggs)?,
                    })
                })
                .collect::<Result<Vec<_>, EsException>>()?;
            buckets.sort_by_key(|x| x.key);
            ShardAgg::Histogram {
                format: hist_format_of(&h.format)?,
                buckets,
                empty: h.empty.map(|e| subs(e.aggs)).transpose()?,
                bounds: None,
            }
        }
        // a date histogram's, with the shard's parsed, rounded extended
        // bounds
        InternalBody::DateHistogram(h) => {
            if h.downsampled_results_offset {
                return Err(not_supported("a date histogram over downsampled indices"));
            }
            let mut buckets = h
                .buckets
                .into_iter()
                .map(|x| Ok(Bucket { key: x.key, count: x.doc_count.max(0) as u64, subs: subs(x.aggs)? }))
                .collect::<Result<Vec<_>, EsException>>()?;
            buckets.sort_by_key(|x| x.key);
            let (empty, bounds) = match h.empty {
                Some(e) => (Some(subs(e.aggs)?), e.bounds.map(|b| (b.min, b.max))),
                None => (None, None),
            };
            ShardAgg::Histogram { format: hist_format_of(&h.format)?, buckets, empty, bounds }
        }
        // each range's bucket, its bounds the original ones
        InternalBody::Range { format, buckets, .. } => {
            let format = match format {
                DocValueFormat::Bool => super::range::RangeFormat::Boolean,
                other => super::range::RangeFormat::Numeric(hist_format_of(&other)?),
            };
            let mut ranges = Vec::new();
            let mut counts = Vec::new();
            for x in buckets {
                ranges.push(super::range::Built { key: x.key, from: x.from, to: x.to, original_from: x.from, original_to: x.to });
                counts.push((x.doc_count.max(0) as u64, subs(x.aggs)?));
            }
            ShardAgg::Range(Box::new(super::range::ShardRange { format, ranges, buckets: counts }))
        }
        InternalBody::Filters { buckets, .. } => ShardAgg::Filters(
            buckets.into_iter().map(|b| Ok((b.doc_count.max(0) as u64, subs(b.aggs)?))).collect::<Result<Vec<_>, EsException>>()?,
        ),
        InternalBody::Terms(t) => {
            let InternalTerms { mapped, .. } = *t;
            let Some(m) = mapped else {
                return Ok(ShardAgg::Terms { buckets: TermBuckets::Unmapped, other: 0, shard_size: 0, no_values: false });
            };
            let shard_size = if m.shard_size < 0 { 0 } else { m.shard_size as usize };
            let other = m.other_doc_count.max(0) as u64;
            // the buckets by key ascending, as this node's shards keep them
            let buckets = match m.kind {
                TermsKind::String => {
                    let mut list = Vec::new();
                    for b in m.buckets {
                        let TermKey::Bytes(key) = b.key else { return Err(EsException::internal("a string terms bucket without bytes")) };
                        list.push(Bucket { key, count: b.doc_count.max(0) as u64, subs: subs(b.aggs)? });
                    }
                    list.sort_by(|x, y| x.key.cmp(&y.key));
                    TermBuckets::Bytes(key_format_of(&m.format)?, list)
                }
                TermsKind::Long | TermsKind::Double => {
                    let mut list = Vec::new();
                    for b in m.buckets {
                        let key = match b.key {
                            TermKey::Long(v) => v,
                            TermKey::Double(d) => core_codec_lucene::segment_writer::double_to_sortable_long(d),
                            TermKey::Bytes(_) => return Err(EsException::internal("a numeric terms bucket with bytes")),
                        };
                        list.push(Bucket { key, count: b.doc_count.max(0) as u64, subs: subs(b.aggs)? });
                    }
                    list.sort_by_key(|x| x.key);
                    if m.kind == TermsKind::Long {
                        TermBuckets::Long(format_of(&m.format)?, list)
                    } else {
                        TermBuckets::Double(format_of(&m.format)?, list)
                    }
                }
            };
            ShardAgg::Terms { buckets, other, shard_size, no_values: false }
        }
    })
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;
    use es_codec::stream::Generic;
    use es_transport::search_phases::{LuceneSortType, MergeSortField, SortMissing};

    #[test]
    fn shard_results_from_another_node_reduce_as_this_nodes_own() {
        let request = crate::aggs::parse_aggs(&serde_json::json!({
            "t": {"terms": {"field": "k", "size": 2}, "aggs": {"m": {"max": {"field": "n"}}}},
            "s": {"stats": {"field": "n"}}
        }))
        .unwrap();
        let agg = |name: &str, body: InternalBody| InternalAggregation { name: name.into(), metadata: Generic::Null, body };
        let max = |v: f64| vec![agg("m", InternalBody::Max { format: DocValueFormat::Raw, value: v, non_empty: true })];
        let terms = |buckets: Vec<(&str, i64, f64)>| {
            agg(
                "t",
                InternalBody::Terms(Box::new(InternalTerms {
                    reduce_order: BucketOrder::KeyAsc,
                    order: BucketOrder::Compound(vec![BucketOrder::CountDesc, BucketOrder::KeyAsc]),
                    required_size: 2,
                    min_doc_count: 1,
                    mapped: Some(MappedTerms {
                        kind: TermsKind::String,
                        doc_count_error: None,
                        format: DocValueFormat::Raw,
                        shard_size: 25,
                        show_term_doc_count_error: false,
                        other_doc_count: 0,
                        buckets: buckets
                            .into_iter()
                            .map(|(k, c, m)| TermsBucket { doc_count: c, doc_count_error: 0, aggs: max(m), key: TermKey::Bytes(k.as_bytes().to_vec()) })
                            .collect(),
                    }),
                })),
            )
        };
        let stats = |count: i64, min: f64, max: f64, sum: f64| agg("s", InternalBody::Stats { format: DocValueFormat::Raw, count, min, max, sum });
        let shards = vec![
            shard_aggs_of(&request.aggs, vec![terms(vec![("a", 2, 5.0), ("b", 1, 1.0)]), stats(3, 1.0, 5.0, 9.0)], &Default::default()).unwrap(),
            shard_aggs_of(&request.aggs, vec![terms(vec![("b", 3, 7.0)]), stats(3, 2.0, 7.0, 12.0)], &Default::default()).unwrap(),
        ];
        let json = crate::aggs::reduce(&request.aggs, &request.pipes, &shards, false).unwrap();
        assert_eq!(
            json,
            concat!(
                r#"{"t":{"doc_count_error_upper_bound":0,"sum_other_doc_count":0,"buckets":["#,
                r#"{"key":"b","doc_count":4,"m":{"value":7.0}},{"key":"a","doc_count":2,"m":{"value":5.0}}]},"#,
                r#""s":{"count":6,"min":1.0,"max":7.0,"avg":3.5,"sum":21.0}}"#
            )
        );
        // a result in the wrong place, and a type not read
        assert!(shard_aggs_of(&request.aggs, vec![stats(1, 1.0, 1.0, 1.0), terms(Vec::new())], &Default::default()).is_err());
        let matrix = agg("t", InternalBody::MatrixStats { stats: None, results: None });
        let e = shard_aggs_of(&request.aggs, vec![matrix, stats(1, 1.0, 1.0, 1.0)], &Default::default()).unwrap_err();
        assert!(e.reason.contains("a [matrix_stats] result for the [terms] aggregation [t]"), "{}", e.reason);
    }

    #[test]
    fn top_hits_from_another_node_keep_their_place_for_the_sort_values() {
        use es_transport::version::TransportVersion;
        let read = |bytes: &[u8]| {
            let mut aggs = es_transport::aggregations::read_aggregations(&mut es_codec::stream::StreamIn::new(bytes), TransportVersion::current()).unwrap();
            let InternalBody::TopHits(t) = aggs.remove(0).body else { panic!("top_hits") };
            *t
        };
        for (bytes, sorted) in [
            (&include_bytes!("../../../es-transport/testdata/aggregations_top_hits.bin")[..], false),
            (include_bytes!("../../../es-transport/testdata/aggregations_top_hits_sorted.bin"), true),
        ] {
            let t = read(bytes);
            let n = t.hits.hits.len();
            let shard = shard_top_hits_of(t, &Default::default()).unwrap();
            assert_eq!((shard.hits.len(), shard.wire_sort.is_some()), (n, sorted));
            assert!(n > 0);
            for h in &shard.hits {
                assert_eq!(h.values.len(), h.formatted.len());
                assert_eq!(h.values.is_empty(), !sorted);
                // the hit whole again, with its sort values where they were
                let sort = if sorted { format!(",{}", crate::sort::render_formatted(&h.formatted)) } else { String::new() };
                let json: serde_json::Value = serde_json::from_str(&format!("{}{sort}{}", h.head, h.tail)).unwrap();
                assert_eq!(json.get("sort").is_some(), sorted);
            }
        }
    }

    #[test]
    fn a_rare_terms_filter_iterates_as_its_hash_set_does() {
        // the frequent terms' hashes of "rare_terms":{"field":"n",
        // "max_doc_count":1} over zz-g, as Elasticsearch's data node wrote
        // its filter's HashSet (testdata aggregations_rare_terms_long.bin)
        let es: Vec<i64> = vec![
            0,
            -2996345967259921035,
            -1169037589280886076,
            -7989216276860571179,
            -8577902394587172811,
            -1678519184964958861,
            815575690806614222,
            5092388815191131783,
            7233188113542599437,
            8360697188923789789,
            5156626420896634997,
            4233148493373801447,
            -5451962507482445012,
        ];
        let mut added = es.clone();
        added.sort();
        added.push(es[3]);
        assert_eq!(java_long_set(added), es);
    }

    #[test]
    fn a_reduce_script_carries_the_aggregations_params_in_key_order() {
        let string = |s: &str| Generic::String(s.into());
        let script = es_transport::update::Script {
            script_type: 0,
            lang: Some("painless".into()),
            id_or_code: "return params.a.size() + params.y".into(),
            options: Generic::Map { linked: false, entries: Vec::new() },
            params: Generic::Map { linked: false, entries: vec![(string("y"), Generic::Int(5))] },
        };
        let agg = Generic::Map {
            linked: false,
            entries: vec![(string("z"), Generic::Int(1)), (string("a"), Generic::List(vec![Generic::Int(1), Generic::Int(2)]))],
        };
        let merged = with_agg_params(&script, Some(&agg));
        let Generic::Map { linked: false, entries } = &merged.params else { panic!("{:?}", merged.params) };
        let keys: Vec<&Generic> = entries.iter().map(|(k, _)| k).collect();
        assert_eq!(keys, [&string("a"), &string("y"), &string("z")]);
        assert_eq!(merged.id_or_code, script.id_or_code);
        // without params of the aggregation's, the script's own
        assert_eq!(with_agg_params(&script, None), script);
    }

    #[test]
    fn a_partial_reduction_of_time_series_merges_series_by_key_up_to_the_size() {
        let metric = |name: &str, value: f64| InternalAggregation {
            name: name.into(),
            metadata: Generic::Null,
            body: InternalBody::Sum { format: DocValueFormat::Raw, value },
        };
        let series = |keyed, buckets: Vec<(&[u8], i64)>, size| InternalAggregation {
            name: "ts".into(),
            metadata: Generic::Null,
            body: InternalBody::TimeSeries {
                keyed,
                buckets: buckets
                    .into_iter()
                    .map(|(key, doc_count)| TimeSeriesBucket {
                        key: key.to_vec(),
                        doc_count,
                        aggs: vec![metric("a", doc_count as f64), metric("l", 1.0)],
                    })
                    .collect(),
                size,
            },
        };
        let shown = |a: &InternalAggregation| {
            let InternalBody::TimeSeries { keyed, buckets, .. } = &a.body else { panic!() };
            let buckets: Vec<(Vec<u8>, i64, Vec<String>)> =
                buckets.iter().map(|b| (b.key.clone(), b.doc_count, b.aggs.iter().map(|a| a.name.clone()).collect())).collect();
            (*keyed, buckets)
        };
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // keys in unsigned byte order; a key of both results summed, its
        // sub-aggregations by the AggregatorsReducer (a table of 2: "l"
        // before "a"), a lone one's kept in their order; keyed is the first's
        let first = series(false, vec![(b"b", 1), (b"\xff", 2)], 10);
        let second = series(true, vec![(b"a", 3), (b"b", 4)], 10);
        let reduced = reduce_group(vec![first, second], 2).unwrap();
        assert_eq!(
            shown(&reduced),
            (false, vec![(b"a".to_vec(), 3, names(&["a", "l"])), (b"b".to_vec(), 5, names(&["l", "a"])), (b"\xff".to_vec(), 2, names(&["a", "l"]))])
        );
        // no more series than the builder's size
        let first = series(true, vec![(b"a", 1), (b"c", 1)], 2);
        let second = series(true, vec![(b"b", 1)], 2);
        let (_, buckets) = shown(&reduce_group(vec![first, second], 2).unwrap());
        assert_eq!(buckets.iter().map(|b| b.0.clone()).collect::<Vec<_>>(), vec![b"a".to_vec(), b"b".to_vec()]);
    }

    #[test]
    fn a_partial_reduction_of_variable_width_histograms_merges_the_closest_centroids() {
        let width = |buckets: Vec<(f64, i64, f64, f64)>, target_buckets| InternalAggregation {
            name: "v".into(),
            metadata: Generic::Null,
            body: InternalBody::VariableWidthHistogram(Box::new(InternalVariableWidthHistogram {
                empty_aggs: Vec::new(),
                format: DocValueFormat::Raw,
                buckets: buckets
                    .into_iter()
                    .map(|(centroid, doc_count, min, max)| VariableWidthBucket { centroid, doc_count, min, max, aggs: Vec::new() })
                    .collect(),
                target_buckets,
            })),
        };
        let shown = |a: InternalAggregation| {
            let InternalBody::VariableWidthHistogram(h) = a.body else { panic!() };
            h.buckets.into_iter().map(|b| (b.centroid, b.doc_count, b.min, b.max)).collect::<Vec<_>>()
        };
        // equal centroids reduced together: the bounds' union, the weighted
        // mean of the centroids
        let a = width(vec![(1.0, 2, 0.0, 2.0), (5.0, 1, 5.0, 5.0)], 10);
        let b = width(vec![(1.0, 2, 1.0, 3.0), (9.0, 3, 8.0, 10.0)], 10);
        let reduced = reduce_variable_width_histogram(vec![a, b]).unwrap();
        assert_eq!(shown(reduced), vec![(1.0, 4, 0.0, 3.0), (5.0, 1, 5.0, 5.0), (9.0, 3, 8.0, 10.0)]);
        // over the target: the two closest centroids (1 and 2) merge first,
        // then the merged range (1.5) and 5
        let a = width(vec![(1.0, 1, 1.0, 1.0), (2.0, 1, 2.0, 2.0), (5.0, 2, 4.0, 6.0), (20.0, 1, 20.0, 20.0)], 2);
        let reduced = reduce_variable_width_histogram(vec![a]).unwrap();
        assert_eq!(shown(reduced), vec![(3.25, 4, 1.0, 6.0), (20.0, 1, 20.0, 20.0)]);
    }

    #[test]
    fn a_partial_reduction_of_auto_date_histograms_moves_to_a_coarser_rounding() {
        use super::super::auto_date_histogram::ROUNDINGS;
        let roundings: Vec<AutoRoundingInfo> = ROUNDINGS
            .iter()
            .map(|i| AutoRoundingInfo {
                rounding: Rounding::TimeUnit { unit: unit_id(i.unit), zone: "Z".into() },
                rough_estimate_millis: i.rough,
                inner_intervals: i.inner.to_vec(),
                abbreviation: i.abbreviation.into(),
                unit: i.name.into(),
            })
            .collect();
        let day = 1_577_836_800_000i64;
        let hour = 3_600_000i64;
        let auto = |idx: i32, keys: Vec<i64>| InternalAggregation {
            name: "a".into(),
            metadata: Generic::Null,
            body: InternalBody::AutoDateHistogram(Box::new(InternalAutoDateHistogram {
                roundings: roundings.clone(),
                rounding_idx: idx,
                empty_aggs: Vec::new(),
                format: DocValueFormat::Raw,
                buckets: keys.into_iter().map(|key| DateHistogramBucket { key, doc_count: 1, aggs: Vec::new() }).collect(),
                target_buckets: 1,
                inner_interval: 1,
            })),
        };
        // 13 hours: more than a target of 1 times the hour's largest inner
        // interval (12), so the reduction goes on to days; an empty result
        // at the first rounding does not lower the reduce rounding
        let hours: Vec<i64> = (0..13).map(|h| day + h * hour).collect();
        let reduced = reduce_auto_date_histogram(vec![auto(0, Vec::new()), auto(2, hours)]).unwrap();
        let InternalBody::AutoDateHistogram(h) = reduced.body else { panic!() };
        assert_eq!(h.rounding_idx, 3);
        assert_eq!(h.buckets, vec![DateHistogramBucket { key: day, doc_count: 13, aggs: Vec::new() }]);
        // runs of keys that round alike at the coarsest rounding (a day)
        // reduced into one bucket keyed by the run's first
        let reduced = reduce_auto_date_histogram(vec![auto(2, vec![day + hour, day + 25 * hour]), auto(3, vec![day])]).unwrap();
        let InternalBody::AutoDateHistogram(h) = reduced.body else { panic!() };
        assert_eq!(h.rounding_idx, 3);
        let keys: Vec<(i64, i64)> = h.buckets.iter().map(|b| (b.key, b.doc_count)).collect();
        assert_eq!(keys, vec![(day, 2), (day + 25 * hour, 1)]);
    }

    #[test]
    fn a_partial_reduction_of_matrix_stats_merges_as_running_stats_do() {
        use es_transport::aggregations::MatrixRunningStats;
        // a data node's reduction of zz-g's three shards for
        // "matrix_stats":{"fields":["n","d"]} (testdata
        // aggregations_matrix_stats.bin): merged once more on its own, it
        // comes back unchanged
        let s = |pairs: &[(&str, f64)]| pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect::<Vec<_>>();
        let two = MatrixRunningStats {
            doc_count: 43,
            field_sum: s(&[("d", 17.75), ("n", 236.0)]),
            counts: vec![("d".into(), 43), ("n".into(), 43)],
            means: s(&[("d", 0.41279069767441867), ("n", 5.488372093023256)]),
            variances: s(&[("d", 132.48546511627904), ("n", 532.7441860465116)]),
            skewness: s(&[("d", 17.112290427257964), ("n", 267.4591671173609)]),
            kurtosis: s(&[("d", 705.4876432853397), ("n", 12431.695272114408)]),
            covariances: vec![("d".into(), s(&[("n", -11.91860465116279)]))],
        };
        let matrix = |stats: Option<MatrixRunningStats>| InternalAggregation {
            name: "m".into(),
            metadata: Generic::Null,
            body: InternalBody::MatrixStats { stats: stats.map(Box::new), results: None },
        };
        let reduced = reduce_matrix_stats(vec![matrix(None), matrix(Some(two.clone())), matrix(None)]).unwrap();
        assert_eq!(reduced.body, InternalBody::MatrixStats { stats: Some(Box::new(two.clone())), results: None });
        // shards without a matching document: empty results
        let reduced = reduce_matrix_stats(vec![matrix(None), matrix(None)]).unwrap();
        let empty = InternalBody::MatrixStats { stats: None, results: Some(Box::default()) };
        assert_eq!(reduced.body, empty);
        // an index without the field d
        let one = MatrixRunningStats {
            doc_count: 5,
            field_sum: s(&[("n", 20.0)]),
            counts: vec![("n".into(), 5)],
            means: s(&[("n", 4.0)]),
            variances: s(&[("n", 10.0)]),
            skewness: s(&[("n", 0.0)]),
            kurtosis: s(&[("n", 34.0)]),
            covariances: Vec::new(),
        };
        let e = reduce_matrix_stats(vec![matrix(Some(two)), matrix(Some(one))]).unwrap_err();
        assert_eq!(e.error_type, "illegal_argument_exception");
        assert_eq!(e.reason, "Aggregation [m] all fields must exist in all indices, but some indices are missing these fields [d]");
    }

    fn terms(name: &str, order: BucketOrder, shard_size: i32, buckets: Vec<(&str, i64)>) -> InternalAggregation {
        let key_order = order.is_key_order();
        InternalAggregation {
            name: name.into(),
            metadata: Generic::Null,
            body: InternalBody::Terms(Box::new(InternalTerms {
                reduce_order: if key_order { order.clone() } else { BucketOrder::KeyAsc },
                order,
                required_size: 2,
                min_doc_count: 1,
                mapped: Some(MappedTerms {
                    kind: TermsKind::String,
                    doc_count_error: None,
                    format: DocValueFormat::Raw,
                    shard_size,
                    show_term_doc_count_error: true,
                    other_doc_count: 1,
                    buckets: buckets
                        .into_iter()
                        .map(|(k, c)| TermsBucket { doc_count: c, doc_count_error: 0, aggs: Vec::new(), key: TermKey::Bytes(k.as_bytes().to_vec()) })
                        .collect(),
                }),
            })),
        }
    }

    fn mapped(a: &InternalAggregation) -> &MappedTerms {
        terms_of(a).mapped.as_ref().unwrap()
    }

    #[test]
    fn a_partial_reduction_keeps_every_bucket_in_key_order() {
        let count = BucketOrder::Compound(vec![BucketOrder::CountDesc, BucketOrder::KeyAsc]);
        let a = terms("t", count.clone(), 2, vec![("a", 3), ("c", 5)]);
        let b = terms("t", count, 2, vec![("b", 4), ("c", 1)]);
        let out = partial_reduce(vec![vec![a], vec![b]]).unwrap().unwrap();
        let m = mapped(&out[0]);
        let keys: Vec<(TermKey, i64, i64)> = m.buckets.iter().map(|b| (b.key.clone(), b.doc_count, b.doc_count_error)).collect();
        // each full shard's smallest count bounds the error: 3 + 1; c's
        // bucket from the second shard reads -1 once its shard's error is
        // taken off, which reduceBucket takes for unbounded, as
        // Elasticsearch does, so c ends at -1 + 4
        assert_eq!(
            keys,
            vec![
                (TermKey::Bytes(b"a".to_vec()), 3, 1),
                (TermKey::Bytes(b"b".to_vec()), 4, 3),
                (TermKey::Bytes(b"c".to_vec()), 6, 3),
            ]
        );
        assert_eq!(m.doc_count_error, Some(4));
        assert_eq!(m.other_doc_count, 2);
        assert_eq!(terms_of(&out[0]).reduce_order, BucketOrder::KeyAsc);
    }

    #[test]
    fn one_shard_reduced_alone_has_no_error_and_a_key_order_keeps_its_size() {
        let a = terms("t", BucketOrder::KeyDesc, 10, vec![("c", 1), ("b", 1), ("a", 1)]);
        let out = partial_reduce(vec![vec![a]]).unwrap().unwrap();
        let m = mapped(&out[0]);
        assert_eq!(m.buckets.len(), 2);
        assert_eq!(m.buckets[0].key, TermKey::Bytes(b"c".to_vec()));
        assert_eq!(m.other_doc_count, 2);
        assert_eq!(m.doc_count_error, Some(0));
        assert_eq!(terms_of(&out[0]).reduce_order, BucketOrder::KeyDesc);
    }

    #[test]
    fn an_empty_min_does_not_lead_and_names_come_out_in_hash_order() {
        let min = |v: f64, non_empty: bool, f: DocValueFormat| InternalAggregation {
            name: "m".into(),
            metadata: Generic::Null,
            body: InternalBody::Min { format: f, value: v, non_empty },
        };
        let sum = |v: f64| InternalAggregation { name: "s".into(), metadata: Generic::Null, body: InternalBody::Sum { format: DocValueFormat::Raw, value: v } };
        let out = partial_reduce(vec![
            vec![sum(1.0), min(f64::INFINITY, false, DocValueFormat::Raw)],
            vec![sum(2.0), min(3.0, true, DocValueFormat::Bool)],
        ])
        .unwrap()
        .unwrap();
        let names: Vec<&str> = out.iter().map(|a| a.name.as_str()).collect();
        let mut expected = JavaHashSet::with_capacity(2);
        expected.compute_if_absent("s");
        expected.compute_if_absent("m");
        assert_eq!(names, expected.iter().collect::<Vec<_>>());
        let m = out.iter().find(|a| a.name == "m").unwrap();
        assert_eq!(m.body, InternalBody::Min { format: DocValueFormat::Bool, value: 3.0, non_empty: true });
    }

    fn histogram(buckets: Vec<(f64, i64, f64)>) -> InternalAggregation {
        let sum = |v: f64| InternalAggregation { name: "s".into(), metadata: Generic::Null, body: InternalBody::Sum { format: DocValueFormat::Raw, value: v } };
        InternalAggregation {
            name: "h".into(),
            metadata: Generic::Null,
            body: InternalBody::Histogram(Box::new(InternalHistogram {
                order: BucketOrder::CountDesc,
                min_doc_count: 3,
                empty: None,
                format: DocValueFormat::Raw,
                keyed: false,
                buckets: buckets
                    .into_iter()
                    .map(|(key, doc_count, s)| HistogramBucket { key, doc_count, aggs: vec![sum(s)] })
                    .collect(),
            })),
        }
    }

    #[test]
    fn a_partial_histogram_reduction_merges_by_key_and_keeps_buckets_under_min_doc_count() {
        let a = histogram(vec![(0.0, 1, 1.0), (2.0, 4, 2.0)]);
        let b = histogram(vec![(-2.0, 2, 5.0), (2.0, 1, 0.5)]);
        let out = partial_reduce(vec![vec![a], vec![b]]).unwrap().unwrap();
        let InternalBody::Histogram(h) = &out[0].body else { panic!("a histogram") };
        let got: Vec<(f64, i64, &InternalBody)> = h.buckets.iter().map(|b| (b.key, b.doc_count, &b.aggs[0].body)).collect();
        let sum = |v: f64| InternalBody::Sum { format: DocValueFormat::Raw, value: v };
        assert_eq!(got, vec![(-2.0, 2, &sum(5.0)), (0.0, 1, &sum(1.0)), (2.0, 5, &sum(2.5))]);
        // the order is the final reduction's to apply
        assert_eq!(h.order, BucketOrder::CountDesc);
    }

    #[test]
    fn filters_reduce_by_position_and_single_buckets_sum() {
        let filters = |counts: [i64; 2]| InternalAggregation {
            name: "f".into(),
            metadata: Generic::Null,
            body: InternalBody::Filters {
                keyed: true,
                keyed_bucket: true,
                buckets: vec![
                    FiltersBucket { key: Some("a".into()), doc_count: counts[0], aggs: Vec::new() },
                    FiltersBucket { key: Some("_other_".into()), doc_count: counts[1], aggs: Vec::new() },
                ],
            },
        };
        let missing = |n: i64| InternalAggregation {
            name: "m".into(),
            metadata: Generic::Null,
            body: InternalBody::Single { kind: SingleKind::Missing, doc_count: n, aggs: Vec::new() },
        };
        let out = partial_reduce(vec![vec![filters([1, 2]), missing(3)], vec![filters([4, 0]), missing(5)]]).unwrap().unwrap();
        let f = out.iter().find(|a| a.name == "f").unwrap();
        let InternalBody::Filters { buckets, .. } = &f.body else { panic!("filters") };
        assert_eq!(buckets.iter().map(|b| (b.key.as_deref().unwrap(), b.doc_count)).collect::<Vec<_>>(), vec![("a", 5), ("_other_", 2)]);
        let m = out.iter().find(|a| a.name == "m").unwrap();
        assert_eq!(m.body, InternalBody::Single { kind: SingleKind::Missing, doc_count: 8, aggs: Vec::new() });
    }


    #[test]
    fn an_empty_result_in_count_order_sends_the_reduction_through_a_hash_map() {
        let count = BucketOrder::Compound(vec![BucketOrder::CountDesc, BucketOrder::KeyAsc]);
        let collected = terms("t", count.clone(), 25, vec![("k1", 3), ("b", 2), ("k0", 1)]);
        // buildNoValuesResult: the order as its reduce order, no buckets
        let mut empty = terms("t", count.clone(), 25, vec![]);
        if let InternalBody::Terms(t) = &mut empty.body {
            t.reduce_order = count.clone();
            t.mapped.as_mut().unwrap().doc_count_error = Some(0);
        }
        let out = partial_reduce(vec![vec![collected], vec![empty]]).unwrap().unwrap();
        let keys: Vec<&[u8]> =
            mapped(&out[0]).buckets.iter().map(|b| if let TermKey::Bytes(k) = &b.key { k.as_slice() } else { panic!("bytes") }).collect();
        // the keys in the order they were added
        let added = ["k1", "b", "k0"];
        let order = compute_if_absent_hash_order(&added.map(string_hash_code));
        let expected: Vec<&[u8]> = order.into_iter().map(|i| added[i].as_bytes()).collect();
        assert_eq!(keys, expected);
        assert_eq!(terms_of(&out[0]).reduce_order, count);
    }

    fn top_hits(shard: i32, sort: Option<LuceneSortType>, docs: Vec<(i32, f32, Option<SortFieldValue>, &str)>) -> InternalAggregation {
        use es_transport::search::{SearchHit, NO_RANK};
        let hits = docs
            .iter()
            .map(|(_, score, value, id)| SearchHit {
                score: *score,
                rank: NO_RANK,
                id: Some(id.to_string()),
                version: -1,
                seq_no: -2,
                primary_term: 0,
                source: None,
                document_fields: Vec::new(),
                meta_fields: Vec::new(),
                matched_queries: Vec::new(),
                shard: Some(ShardTarget { node_id: None, index: "i".into(), index_uuid: "u".into(), shard, cluster_alias: None }),
                sort_formatted: value
                    .iter()
                    .map(|v| match v {
                        SortFieldValue::BytesRef(b) => SortFieldValue::String(format!("formatted {}", String::from_utf8_lossy(b))),
                        other => other.clone(),
                    })
                    .collect(),
                sort_raw: value.iter().cloned().collect(),
                highlight_fields: Vec::new(),
                explanation: None,
            })
            .collect();
        let max_score = if sort.is_some() { f32::NAN } else { docs.first().map_or(f32::NAN, |d| d.1) };
        InternalAggregation {
            name: "h".into(),
            metadata: Generic::Null,
            body: InternalBody::TopHits(Box::new(TopHitsResult {
                from: 1,
                size: 2,
                top_docs: TopHitsDocs {
                    total: docs.len() as i64 * 10,
                    lower_bound: false,
                    max_score,
                    sort_fields: sort.map(|ty| vec![MergeSortField { field: Some("f".into()), ty, missing: SortMissing::Null, reverse: true }]),
                    docs: docs.iter().map(|(doc, score, value, _)| TopHitsDoc { doc: *doc, score: *score, fields: value.iter().cloned().collect() }).collect(),
                },
                hits: SearchHits { total: Some((docs.len() as i64 * 10, false)), max_score, hits },
            })),
        }
    }

    #[allow(clippy::type_complexity)]
    fn picked(a: &InternalAggregation) -> (Vec<String>, i64, f32, Vec<Vec<SortFieldValue>>, Option<Vec<MergeSortField>>) {
        let InternalBody::TopHits(t) = &a.body else { panic!("top hits") };
        (
            t.hits.hits.iter().map(|h| h.id.clone().unwrap()).collect(),
            t.top_docs.total,
            t.top_docs.max_score,
            t.hits.hits.iter().map(|h| h.sort_formatted.clone()).collect(),
            t.top_docs.sort_fields.clone(),
        )
    }

    #[test]
    fn top_hits_keep_the_window_from_zero_merged_by_score_or_by_their_sort() {
        // by score: from 0 to from + size, ties by shard then doc
        let a = top_hits(0, None, vec![(4, 2.0, None, "a4"), (1, 1.0, None, "a1")]);
        let b = top_hits(1, None, vec![(0, 2.0, None, "b0"), (9, 1.5, None, "b9")]);
        let r = reduce_group(vec![a, b], 2).unwrap();
        let (ids, total, max, ..) = picked(&r);
        assert_eq!((ids, total, max), (vec!["a4".to_string(), "b0".into(), "b9".into()], 40, 2.0));
        // an int and a long sort merge as longs (SortFieldValidation),
        // descending; the values formatted RAW
        let int = |v: i32| Some(SortFieldValue::Int(v));
        let a = top_hits(0, Some(LuceneSortType::Int), vec![(3, f32::NAN, int(7), "a3"), (5, f32::NAN, int(2), "a5")]);
        let b = top_hits(1, Some(LuceneSortType::Long), vec![(1, f32::NAN, Some(SortFieldValue::Long(9)), "b1")]);
        let r = reduce_group(vec![a, b], 2).unwrap();
        let (ids, _, max, sort, fields) = picked(&r);
        assert_eq!(ids, ["b1", "a3", "a5"]);
        assert!(max.is_nan());
        assert_eq!(sort, [[SortFieldValue::Long(9)], [SortFieldValue::Long(7)], [SortFieldValue::Long(2)]]);
        assert_eq!(fields.unwrap()[0].ty, LuceneSortType::Long);
        // a keyword's formatted values stay the shard's
        let bytes = |s: &str| Some(SortFieldValue::BytesRef(s.as_bytes().to_vec()));
        let a = top_hits(0, Some(LuceneSortType::String), vec![(0, f32::NAN, bytes("x"), "ax")]);
        let b = top_hits(1, Some(LuceneSortType::String), vec![(0, f32::NAN, bytes("y"), "by")]);
        let (ids, _, _, sort, _) = picked(&reduce_group(vec![a, b], 2).unwrap());
        assert_eq!(ids, ["by", "ax"]);
        assert_eq!(sort[0], [SortFieldValue::String("formatted y".into())]);
        // a keyword and a long cannot merge
        let a = top_hits(0, Some(LuceneSortType::String), vec![(0, f32::NAN, bytes("x"), "ax")]);
        let b = top_hits(1, Some(LuceneSortType::Long), vec![(1, f32::NAN, Some(SortFieldValue::Long(9)), "b1")]);
        let e = reduce_group(vec![a, b], 2).unwrap_err();
        assert_eq!(e.reason, "Can't sort on field [f]; the field has incompatible sort types: [STRING] and [LONG] across shards!");
    }

    fn composite(size: i32, desc: bool, missing_order: usize, keys: Vec<(Generic, i64)>) -> InternalAggregation {
        let buckets: Vec<CompositeBucket> = keys
            .into_iter()
            .map(|(k, doc_count)| CompositeBucket { key: vec![k], formats: vec![DocValueFormat::Raw], doc_count, aggs: Vec::new() })
            .collect();
        InternalAggregation {
            name: "c".into(),
            metadata: Generic::Null,
            body: InternalBody::Composite(Box::new(InternalComposite {
                size,
                source_names: vec!["k".into()],
                formats: vec![DocValueFormat::Raw],
                reverse_muls: vec![if desc { -1 } else { 1 }],
                missing_orders: vec![missing_order],
                after_key: buckets.last().map(|b| b.key.clone()),
                buckets,
                early_terminated: false,
            })),
        }
    }

    #[test]
    fn composites_merge_by_key_in_their_order_and_keep_size_buckets() {
        let b = |s: &str| Generic::BytesRef(s.as_bytes().to_vec());
        // descending, a null last by its missing order
        let x = composite(3, true, 2, vec![(b("c"), 1), (b("a"), 2), (Generic::Null, 4)]);
        let y = composite(3, true, 2, vec![(b("b"), 3), (b("a"), 5)]);
        let out = partial_reduce(vec![vec![x], vec![y]]).unwrap().unwrap();
        let InternalBody::Composite(c) = &out[0].body else { panic!("a composite") };
        let got: Vec<(&Generic, i64)> = c.buckets.iter().map(|b| (&b.key[0], b.doc_count)).collect();
        assert_eq!(got, vec![(&b("c"), 1), (&b("b"), 3), (&b("a"), 7)]);
        assert_eq!(c.after_key, Some(vec![b("a")]));
        // ascending by default, where a null comes first
        let x = composite(10, false, 0, vec![(Generic::Long(2), 1)]);
        let y = composite(10, false, 0, vec![(Generic::Null, 2), (Generic::Long(1), 1)]);
        let out = partial_reduce(vec![vec![x], vec![y]]).unwrap().unwrap();
        let InternalBody::Composite(c) = &out[0].body else { panic!("a composite") };
        assert_eq!(c.buckets.iter().map(|b| b.key[0].clone()).collect::<Vec<_>>(), [Generic::Null, Generic::Long(1), Generic::Long(2)]);
    }

    #[test]
    fn composite_keys_of_different_classes_fail_the_reduction_as_their_cast_does() {
        let x = composite(10, false, 0, vec![(Generic::Long(5), 1)]);
        let y = composite(10, false, 0, vec![(Generic::Double(5.0), 1)]);
        let e = partial_reduce(vec![vec![x], vec![y]]).unwrap_err();
        assert_eq!((e.error_type.as_str(), e.status), ("class_cast_exception", 500));
        assert!(e.reason.ends_with("(java.lang.Double and java.lang.Long are in module java.base of loader 'bootstrap')")
            || e.reason.ends_with("(java.lang.Long and java.lang.Double are in module java.base of loader 'bootstrap')"), "{}", e.reason);
        let x = composite(10, false, 0, vec![(Generic::BytesRef(b"a".to_vec()), 1)]);
        let y = composite(10, false, 0, vec![(Generic::Long(5), 1)]);
        let e = partial_reduce(vec![vec![x], vec![y]]).unwrap_err();
        assert!(e.reason.contains("org.apache.lucene.util.BytesRef is in module org.apache.lucene.core@10.5.2 of loader 'app'"), "{}", e.reason);
    }
}
