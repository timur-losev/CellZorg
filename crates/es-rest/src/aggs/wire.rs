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
//     partial reduction, reduceMergeSort, reduceBucket, getDocCountError)
//   bucket/terms/{GlobalOrdinalsStringTermsAggregator,MapStringTermsAggregator,
//     NumericTermsAggregator}.java (buildResult: a shard's reduce order, its
//     buckets sorted by key, no doc count error)
//   bucket/terms/{LongTerms,DoubleTerms}.java (getLeaderReducer: long terms
//     promoted to doubles), bucket/terms/UnmappedTerms.java
//   metrics/{Min,Max,Sum,InternalAvg,InternalValueCount,InternalStats}.java
//     (their reducers), metrics/MinAggregator.java (an empty Min)
//   AggregationErrors.java (reduceTypeMismatch)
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

use core_codec_lucene::java_hash::JavaHashSet;
use core_codec_lucene::priority_queue::PriorityQueue;
use core_codec_lucene::segment_writer::sortable_long_to_double;
use es_index::errors::EsException;
use es_transport::aggregations::{
    AggregationBuilder, AggregationTree, BucketOrder, BuilderKind, InternalAggregation, InternalBody, InternalTerms, MappedTerms,
    MetricType, TermKey, TermsBucket, TermsBuilder, TermsKind,
};
use es_transport::search_phases::DocValueFormat;

use super::reduced::java_double_compare;
use super::{java_max, java_min, Format, KeyFormat, Kahan, ShardAgg, TermBuckets};

fn not_supported(what: &str) -> EsException {
    EsException::not_supported(format!("{what} over the transport protocol is not supported yet"))
}

/// One shard's results of the request's aggregations (in request order),
/// as InternalAggregations
pub(crate) fn shard_results(tree: &AggregationTree, aggs: &[ShardAgg]) -> Result<Vec<InternalAggregation>, EsException> {
    if tree.aggs.len() != aggs.len() {
        return Err(EsException::internal(format!("{} aggregation results for {} aggregations", aggs.len(), tree.aggs.len())));
    }
    tree.aggs.iter().zip(aggs).map(|(b, a)| shard_result(b, a)).collect()
}

fn shard_result(b: &AggregationBuilder, a: &ShardAgg) -> Result<InternalAggregation, EsException> {
    let body = match (&b.kind, a) {
        (BuilderKind::Terms(t), ShardAgg::Terms { buckets, other, shard_size }) => {
            InternalBody::Terms(Box::new(shard_terms(b, t, buckets, *other, *shard_size)?))
        }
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
        _ => return Err(EsException::internal(format!("the aggregation [{}] gave a result of another kind", b.name))),
    };
    Ok(InternalAggregation { name: b.name.clone(), metadata: b.metadata.clone(), body })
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

fn key_format(f: KeyFormat) -> Result<DocValueFormat, EsException> {
    Ok(match f {
        KeyFormat::Raw => DocValueFormat::Raw,
        KeyFormat::Tsid => DocValueFormat::Tsid,
        KeyFormat::Ip => DocValueFormat::Ip,
        KeyFormat::RoutingHash => return Err(not_supported("a terms aggregation on [_ts_routing_hash]")),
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
        Ok(TermsBucket { doc_count: count as i64, doc_count_error: 0, aggs: shard_results(&b.subs, subs)?, key })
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
            InternalBody::Terms(_) => reduce_group(vec![a], 1),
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
    };
    Ok(InternalAggregation { name, metadata, body })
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
    // shard and partial results travel in key order: a merge sort (the
    // legacy hash reduction of results in other orders is not ported)
    if !reduce_order.is_key_order() {
        return Err(not_supported("reducing terms results that are not sorted by key"));
    }
    let asc = reduce_order.is_key_asc();
    let groups = merge_by_key(lists, asc);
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
            reduce_order: if asc { BucketOrder::KeyAsc } else { BucketOrder::KeyDesc },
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

/// reduceMergeSort: the lists' buckets merged by key through a Lucene
/// PriorityQueue, each key's buckets in the order the queue gives them
fn merge_by_key(lists: Vec<Vec<TermsBucket>>, asc: bool) -> Vec<Vec<TermsBucket>> {
    let cmp = |a: &TermKey, b: &TermKey| if asc { key_cmp(a, b) } else { key_cmp(b, a) };
    // first the places, in order, then the buckets moved out
    let mut places: Vec<Vec<(usize, usize)>> = Vec::new();
    {
        let lists = &lists;
        let mut pq = PriorityQueue::new(|a: &(usize, usize), b: &(usize, usize)| {
            cmp(&lists[a.0][a.1].key, &lists[b.0][b.1].key) == Ordering::Less
        });
        for (i, l) in lists.iter().enumerate() {
            if !l.is_empty() {
                pq.add((i, 0));
            }
        }
        let mut same: Vec<(usize, usize)> = Vec::new();
        let mut last: Option<(usize, usize)> = None;
        while let Some(&top) = pq.top() {
            if let Some(l) = last {
                if cmp(&lists[top.0][top.1].key, &lists[l.0][l.1].key) != Ordering::Equal {
                    places.push(std::mem::take(&mut same));
                }
            }
            last = Some(top);
            same.push(top);
            if top.1 + 1 < lists[top.0].len() {
                pq.top_mut().expect("a top").1 += 1;
                pq.update_top();
            } else {
                pq.pop();
            }
        }
        if !same.is_empty() {
            places.push(same);
        }
    }
    let mut slots: Vec<Vec<Option<TermsBucket>>> = lists.into_iter().map(|l| l.into_iter().map(Some).collect()).collect();
    places.into_iter().map(|g| g.into_iter().map(|(l, p)| slots[l][p].take().expect("each bucket once")).collect()).collect()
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

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;
    use es_codec::stream::Generic;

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
}
