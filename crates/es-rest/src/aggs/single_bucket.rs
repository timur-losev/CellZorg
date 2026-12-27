// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/aggregations/bucket/:
//   filter/{FilterAggregationBuilder,FiltersAggregationBuilder,
//     FiltersAggregatorFactory,FiltersAggregator,InternalFilter,
//     InternalFilters}.java
//   global/{GlobalAggregationBuilder,GlobalAggregatorFactory,
//     GlobalAggregator,InternalGlobal}.java
//   missing/{MissingAggregationBuilder,MissingAggregatorFactory,
//     MissingAggregator,InternalMissing}.java
//   InternalSingleBucketAggregation.java (doXContentBody, reduce)
//   nested/{NestedAggregationBuilder,ReverseNestedAggregationBuilder}.java
//     (doBuild: the nested scope of the sub-aggregations)
//   and search/aggregations/support/AggregationContext.java (buildQuery: QueryBuilder.toQuery, unwrapped)
//
// The bucket aggregations whose buckets a query (or the lack of a value)
// defines: `filter` (one bucket, the docs its query matches), `filters`
// (a bucket per query, keyed or anonymous, and optionally the docs no
// query matches), `global` (every doc of the index the alias and slice
// filters let through, whatever the request's query) and `missing` (the
// docs without a value in a field). The queries are translated where the
// request's query is (Translated) and run on each shard before the
// collection: a query's matching docs are the bucket's, the request's
// matching docs restricted to them. A bucket's doc count sums the docs'
// `_doc_count` (BucketsAggregator.collectBucket's doc count provider).
// The filter-by-filter execution and the query caching ES uses are
// optimizations with the same buckets.

use core_codec_lucene::reader::IndexReader;
use serde_json::{Map, Value};

use super::reduced::{Body, Bucket, BucketKey, Multi, Reduced, Single};
use super::{
    collect_level, internal, leaf_ordinals, parsing, reduce_aggs, token_name, unsupported, AggKind, AggSpec, DocCounts,
    Resolved, ShardAgg, Source,
};
use crate::dsl::{DslError, FieldTypes};
use crate::json::string;

pub(super) const FILTER: &str = "filter";
pub(super) const FILTERS: &str = "filters";
pub(super) const GLOBAL: &str = "global";
pub(super) const MISSING: &str = "missing";

/// FiltersAggregationBuilder as parsed: its filters (sorted by key when
/// keyed), and its other bucket's key when it has one
#[derive(Debug, Clone, PartialEq)]
pub struct FiltersSpec {
    pub filters: Vec<(String, Value)>,
    /// the filters came as an object (named), not an array
    pub keyed: bool,
    /// the other bucket's key (FiltersAggregatorFactory: none without
    /// other_bucket)
    pub other: Option<String>,
    /// keyed buckets render as an object (`keyed`, for named filters)
    pub keyed_bucket: bool,
}

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", ..parsing(reason) }
}

/// FilterAggregationBuilder.parse: the body is the query
/// (parseTopLevelQuery, which the translation of the query runs)
pub(super) fn parse_filter(b: &Map<String, Value>) -> (AggKind, String) {
    (AggKind::Filter(Box::new(Value::Object(b.clone()))), String::new())
}

/// FiltersAggregationBuilder.parse
pub(super) fn parse_filters(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let unknown = |v: &Value, field: &str| parsing(format!("Unknown key for a {} in [{name}]: [{field}].", token_name(v)));
    let mut filters: Vec<(String, Value)> = Vec::new();
    let (mut other_key, mut other_bucket, mut keyed_bucket, mut keyed) = (None, None, None, false);
    for (field, v) in b {
        match v {
            Value::Bool(flag) => match field.as_str() {
                "other_bucket" => other_bucket = Some(*flag),
                "keyed" => keyed_bucket = Some(*flag),
                _ => return Err(unknown(v, field)),
            },
            Value::String(s) if field == "other_bucket_key" => other_key = Some(s.clone()),
            Value::Object(m) if field == FILTERS => {
                filters.extend(m.iter().map(|(k, q)| (k.clone(), q.clone())));
                keyed = true;
            }
            Value::Array(list) if field == FILTERS => {
                let start = filters.len();
                filters.extend(list.iter().enumerate().map(|(i, q)| ((start + i).to_string(), q.clone())));
            }
            _ => return Err(unknown(v, field)),
        }
    }
    if filters.is_empty() {
        return Err(iae(format!("[{FILTERS}] cannot be empty.")));
    }
    // the constructor: a fixed order of named filters, whatever the
    // request's (String.compareTo)
    if keyed {
        filters.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    }
    // a key alone turns the other bucket on
    let other_bucket = other_bucket.unwrap_or(other_key.is_some());
    let other = other_bucket.then(|| other_key.unwrap_or_else(|| "_other_".to_string()));
    let keyed_bucket = if keyed { keyed_bucket.unwrap_or(true) } else { true };
    Ok((AggKind::Filters(Box::new(FiltersSpec { filters, keyed, other, keyed_bucket })), String::new()))
}

/// GlobalAggregationBuilder.parse reads one token: in a body that is not
/// empty, the first field's name, so parseAggregators meets its value
/// where it expects the definition's next field name
pub(super) fn parse_global(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    if let Some(v) = b.values().next() {
        return Err(parsing(format!("Expected [FIELD_NAME] under a [START_OBJECT], but got a [{}] in [{name}]", token_name(v))));
    }
    Ok((AggKind::Global, String::new()))
}

/// MissingAggregationBuilder.PARSER: the values source's fields (only
/// `field` is served)
pub(super) fn parse_missing(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let (mut field, mut missing) = (None, None);
    for (k, v) in b {
        match (k.as_str(), v) {
            ("field", Value::String(s)) => field = Some(s.clone()),
            ("missing", v) => missing = Some(Box::new(super::missing::parse(MISSING, name, v)?)),
            _ => return Err(unsupported(format!("[{MISSING}] option [{k}] is not supported yet"))),
        }
    }
    let field = field.ok_or_else(|| iae("Required one of fields [field, script], but none were specified."))?;
    Ok((AggKind::Missing(missing), field))
}

/// The queries of the tree's filter and filters aggregations, depth
/// first in request order (an aggregation's before its
/// sub-aggregations'), as `translate` builds them in their nested scope:
/// a nested aggregation on a nested object makes it the level of its
/// sub-aggregations, a reverse_nested one its path or the root (an empty
/// level), as NestedAggregationBuilder and ReverseNestedAggregationBuilder
/// .doBuild do. AggregationContext.buildQuery calls QueryBuilder.toQuery
/// itself: a failure is not wrapped as SearchExecutionContext.toQuery
/// wraps it.
pub fn filter_queries<Q>(
    specs: &[AggSpec],
    types: &FieldTypes,
    translate: &mut impl FnMut(&Value, &[String]) -> Result<Q, DslError>,
) -> Result<Vec<Q>, DslError> {
    let mut out = Vec::new();
    walk(specs, types, &mut Vec::new(), translate, &mut out)?;
    Ok(out)
}

fn walk<Q>(
    specs: &[AggSpec],
    types: &FieldTypes,
    scope: &mut Vec<String>,
    translate: &mut impl FnMut(&Value, &[String]) -> Result<Q, DslError>,
    out: &mut Vec<Q>,
) -> Result<(), DslError> {
    for spec in specs {
        match &spec.kind {
            AggKind::Filter(q) => out.push(translate(q, scope).map_err(DslError::without_to_query_wrapping)?),
            AggKind::AdjacencyMatrix(a) => {
                for (_, q) in &a.filters {
                    out.push(translate(q, scope).map_err(DslError::without_to_query_wrapping)?);
                }
            }
            AggKind::Filters(f) => {
                for (_, q) in &f.filters {
                    out.push(translate(q, scope).map_err(DslError::without_to_query_wrapping)?);
                }
            }
            // SignificantTermsAggregationBuilder's background filter
            AggKind::SignificantTerms(s) => {
                if let Some(q) = s.background() {
                    out.push(translate(q, scope).map_err(DslError::without_to_query_wrapping)?);
                }
            }
            AggKind::SignificantText(t) => {
                if let Some(q) = t.sig.background() {
                    out.push(translate(q, scope).map_err(DslError::without_to_query_wrapping)?);
                }
            }
            _ => {}
        }
        // the level the sub-aggregations are built at (none for an
        // unmapped path)
        let level = match &spec.kind {
            AggKind::Nested(path) if types.nested(path).is_some() => Some(path.clone()),
            AggKind::ReverseNested(None) => Some(String::new()),
            AggKind::ReverseNested(Some(path)) if types.nested(path).is_some() => Some(path.clone()),
            _ => None,
        };
        let pushed = level.map(|l| scope.push(l)).is_some();
        let walked = walk(&spec.subs, types, scope, translate, out);
        if pushed {
            scope.pop();
        }
        walked?;
    }
    Ok(())
}

/// The number of queries an aggregation takes from filter_queries' list
pub(super) fn query_count(kind: &AggKind) -> usize {
    match kind {
        AggKind::Filter(_) => 1,
        AggKind::Filters(f) => f.filters.len(),
        AggKind::AdjacencyMatrix(a) => a.filters.len(),
        _ => 0,
    }
}

/// GlobalAggregatorFactory.createInternal: a global aggregation has no
/// parent
pub(super) fn check_global(specs: &[AggSpec], parent: Option<&str>) -> Result<(), DslError> {
    for spec in specs {
        if let (AggKind::Global, Some(parent)) = (&spec.kind, parent) {
            return Err(iae(format!(
                "Aggregation [{parent}] cannot have a global sub-aggregation [{}]. Global aggregations can only be defined as top level aggregations",
                spec.name
            )));
        }
        check_global(&spec.subs, Some(&spec.name))?;
    }
    Ok(())
}

/// Per leaf, whether each doc is in the query's matching docs
pub(super) fn member_bits(reader: &IndexReader, docs: &[Vec<i32>]) -> Vec<Vec<bool>> {
    reader
        .leaves
        .iter()
        .zip(docs)
        .map(|(leaf, docs)| {
            let mut bits = vec![false; leaf.seg.max_doc as usize];
            for &d in docs {
                bits[d as usize] = true;
            }
            bits
        })
        .collect()
}

/// The docs of `matching` the bits keep, per leaf
pub(super) fn restrict(matching: &[Vec<i32>], bits: &[Vec<bool>]) -> Vec<Vec<i32>> {
    matching.iter().zip(bits).map(|(docs, bits)| docs.iter().copied().filter(|&d| bits[d as usize]).collect()).collect()
}

/// collectBucket's doc count: each doc's `_doc_count`
pub(super) fn doc_count(reader: &IndexReader, docs: &[Vec<i32>]) -> Result<u64, DslError> {
    let mut count = 0;
    for (leaf, docs) in reader.leaves.iter().zip(docs) {
        if docs.is_empty() {
            continue;
        }
        let counts = DocCounts::load(leaf).map_err(internal)?;
        count += docs.iter().map(|&d| counts.of(d)).sum::<u64>();
    }
    Ok(count)
}

/// One bucket over its docs: its doc count and its sub-aggregations
pub(super) fn bucket(reader: &IndexReader, docs: &[Vec<i32>], spec: &AggSpec, r: &Resolved, types: &FieldTypes) -> Result<ShardAgg, DslError> {
    Ok(ShardAgg::Single {
        doc_count: doc_count(reader, docs)?,
        aggs: collect_level(reader, docs, &spec.subs, &r.subs, types, super::Top::default())?,
    })
}

/// FilterAggregator: the matching docs its query matches
pub(super) fn collect_filter(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    let docs = restrict(matching, &member_bits(reader, &r.docs[0]));
    bucket(reader, &docs, spec, r, types)
}

/// GlobalAggregator: every doc its query (match_all, filtered) matches
pub(super) fn collect_global(reader: &IndexReader, spec: &AggSpec, r: &Resolved, types: &FieldTypes) -> Result<ShardAgg, DslError> {
    bucket(reader, &r.docs[0], spec, r, types)
}

/// FiltersAggregator: a bucket per filter, then the other bucket of the
/// docs no filter matches
pub(super) fn collect_filters(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    f: &FiltersSpec,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    let mut buckets = Vec::with_capacity(f.filters.len() + 1);
    let mut matched: Vec<Vec<bool>> = reader.leaves.iter().map(|l| vec![false; l.seg.max_doc as usize]).collect();
    for docs in &r.docs {
        let bits = member_bits(reader, docs);
        for (m, b) in matched.iter_mut().zip(&bits) {
            for (m, b) in m.iter_mut().zip(b) {
                *m |= *b;
            }
        }
        let docs = restrict(matching, &bits);
        let ShardAgg::Single { doc_count, aggs } = bucket(reader, &docs, spec, r, types)? else { unreachable!("a bucket") };
        buckets.push((doc_count, aggs));
    }
    if f.other.is_some() {
        let unmatched: Vec<Vec<bool>> = matched.iter().map(|m| m.iter().map(|b| !b).collect()).collect();
        let docs = restrict(matching, &unmatched);
        let ShardAgg::Single { doc_count, aggs } = bucket(reader, &docs, spec, r, types)? else { unreachable!("a bucket") };
        buckets.push((doc_count, aggs));
    }
    Ok(ShardAgg::Filters(buckets))
}

/// MissingAggregator: the matching docs without a value (docsWithValue
/// of the field's values source; an unmapped field has none). With a
/// `missing` value every doc has one (the source's replaceMissing,
/// which converts the value to the source's type first; an unmapped
/// field's source is the builder's default, KEYWORD).
pub(super) fn collect_missing(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    missing: Option<&Value>,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    if let Some(v) = missing {
        match r.source {
            Source::Range(..) => unreachable!("only the histograms resolve a range source"),
            Source::Unmapped => {
                super::missing::bytes(v, super::KeyFormat::Raw)?;
            }
            Source::Bytes(format) => {
                super::missing::bytes(v, format)?;
            }
            Source::Long { format, .. } => {
                super::missing::number(v, format)?;
            }
            Source::Double(_) => {
                super::missing::number(v, super::Format::Raw)?;
            }
            Source::GeoPoint => return Err(unsupported(format!("[{MISSING}] a [missing] value on a geo_point field is not supported yet"))),
        }
        return bucket(reader, &vec![Vec::new(); matching.len()], spec, r, types);
    }
    let mut docs = Vec::with_capacity(matching.len());
    for (i, (leaf, leaf_docs)) in reader.leaves.iter().zip(matching).enumerate() {
        let with_value: Option<Vec<bool>> = match r.source {
            Source::Range(..) => unreachable!("only the histograms resolve a range source"),
            Source::Unmapped => None,
            Source::Bytes(_) => {
                leaf_ordinals(i, leaf, &spec.field, types, r.text.as_ref())?.map(|(ords, _)| ords.iter().map(|o| !o.is_empty()).collect())
            }
            Source::Long { .. } | Source::Double(_) | Source::GeoPoint => leaf
                .seg
                .numeric_dv_by_doc(&spec.field)
                .map_err(internal)?
                .map(|values| values.iter().map(|v| !v.is_empty()).collect()),
        };
        docs.push(match with_value {
            Some(bits) => leaf_docs.iter().copied().filter(|&d| !bits[d as usize]).collect(),
            None => leaf_docs.clone(),
        });
    }
    bucket(reader, &docs, spec, r, types)
}

/// The class and writeable name of a single-bucket aggregation's result
fn single_class(kind: &AggKind) -> (&'static str, &'static str) {
    match kind {
        AggKind::Filter(_) => ("InternalFilter", FILTER),
        AggKind::Global => ("InternalGlobal", GLOBAL),
        AggKind::Nested(_) => ("InternalNested", super::nested::NESTED),
        AggKind::ReverseNested(_) => ("InternalReverseNested", super::nested::REVERSE_NESTED),
        AggKind::Join(j) => j.internal_class(),
        AggKind::Sampler(_) => ("InternalSampler", super::sampler::SAMPLER),
        _ => ("InternalMissing", MISSING),
    }
}

/// InternalSingleBucketAggregation's reduce: the doc counts summed, the
/// sub-aggregations reduced through an AggregatorsReducer (its HashMap's
/// order, even for one shard's result, which mustReduceOnSingleInternalAgg
/// reduces too)
pub(super) fn reduce_single(spec: &AggSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let (mut count, mut lists) = (0, Vec::with_capacity(aggs.len()));
    for agg in aggs {
        let ShardAgg::Single { doc_count, aggs } = agg else { unreachable!("a single bucket result") };
        count += doc_count;
        lists.push(aggs.as_slice());
    }
    let (class, ty) = single_class(&spec.kind);
    let aggs = super::reduce_aggs_hashed(&spec.subs, &lists)?;
    // InternalFilter.finalizeSampling
    let doc_count = super::random_sampler::up(count);
    Ok(Reduced { name: spec.name.clone(), ty, meta: None, body: Body::Single(Single { class, head: String::new(), doc_count, aggs }) })
}

/// InternalFilters' reduce (FixedMultiBucketAggregatorsReducer: each
/// bucket's doc counts summed and sub-aggregations reduced) and
/// toXContent: keyed buckets as an object by key, else an array; an
/// anonymous filter's bucket has no key
pub(super) fn reduce_filters(spec: &AggSpec, f: &FiltersSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let keys = f.filters.iter().map(|(k, _)| k.as_str()).chain(f.other.as_deref());
    // FixedMultiBucketAggregatorsReducer: its buckets, counted first
    super::buckets::consume((f.filters.len() + usize::from(f.other.is_some())) as i64)?;
    let mut buckets = Vec::with_capacity(f.filters.len() + 1);
    for (i, key) in keys.enumerate() {
        let (mut count, mut lists) = (0, Vec::with_capacity(aggs.len()));
        for agg in aggs {
            let ShardAgg::Filters(shard) = agg else { unreachable!("a filters result") };
            count += shard[i].0;
            lists.push(shard[i].1.as_slice());
        }
        // InternalFilters.finalizeSampling
        let count = super::random_sampler::up(count);
        let fields = if f.keyed && !f.keyed_bucket {
            format!(r#""key":{},"doc_count":{count}"#, string(key))
        } else {
            format!(r#""doc_count":{count}"#)
        };
        buckets.push(Bucket {
            name: None,
            key_text: key.to_string(),
            key: BucketKey::Text(key.to_string()),
            doc_count: count,
            fields,
            aggs: reduce_aggs(&spec.subs, &lists)?,
        });
    }
    Ok(Reduced {
        meta: None,
        name: spec.name.clone(),
        ty: FILTERS,
        body: Body::Multi(Multi {
            class: "InternalFilters",
            head: String::new(),
            tail: String::new(),
            keyed: f.keyed && f.keyed_bucket,
            histogram: None,
            buckets,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(s: &str) -> Map<String, Value> {
        match serde_json::from_str(s).unwrap() {
            Value::Object(m) => m,
            _ => unreachable!(),
        }
    }

    #[test]
    fn parses_filters() {
        let (kind, _) = parse_filters("f", &obj(r#"{"filters":{"b":{"match_all":{}},"a":{"match_all":{}}},"other_bucket_key":"rest"}"#)).unwrap();
        let AggKind::Filters(f) = kind else { panic!() };
        assert_eq!(f.filters.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(f.other.as_deref(), Some("rest"));
        assert!(f.keyed && f.keyed_bucket);
        let (kind, _) = parse_filters("f", &obj(r#"{"filters":[{"match_all":{}},{"match_all":{}}],"keyed":false}"#)).unwrap();
        let AggKind::Filters(f) = kind else { panic!() };
        assert_eq!(f.filters.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["0", "1"]);
        assert!(!f.keyed && f.other.is_none());
        let e = parse_filters("f", &obj(r#"{"filters":[]}"#)).err().unwrap();
        assert_eq!((e.kind, e.reason.as_str()), ("illegal_argument_exception", "[filters] cannot be empty."));
        let e = parse_filters("f", &obj(r#"{"other_bucket":1,"filters":[]}"#)).err().unwrap();
        assert_eq!(e.reason, "Unknown key for a VALUE_NUMBER in [f]: [other_bucket].");
    }
}
