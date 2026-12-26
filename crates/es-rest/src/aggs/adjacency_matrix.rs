// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/aggregations/src/main/java/org/elasticsearch/aggregations/bucket/adjacency/:
//   AdjacencyMatrixAggregationBuilder.java (PARSER, checkConsistency, the
//     filters sorted by key, doBuild's limit on the number of filters)
//   AdjacencyMatrixAggregatorFactory.java, AdjacencyMatrixAggregator.java
//     (a bucket per filter, then one per pair of filters, the empty ones
//     left out)
//   InternalAdjacencyMatrix.java (reduce by key, the buckets sorted by
//     key; doXContentBody)
// and libs/x-content/src/main/java/org/elasticsearch/xcontent/ObjectParser.java
//   (declareNamedObjects without an ordered mode)

//! The `adjacency_matrix` aggregation: a bucket for the docs each named
//! filter matches and one for the docs each pair of filters both match
//! (keyed `A&B`, the keys in order). The filters' queries are translated
//! and run like a `filters` aggregation's (aggs/single_bucket.rs).

use std::collections::HashMap;

use core_codec_lucene::reader::IndexReader;
use es_index::errors::EsException;
use serde_json::{Map, Value};

use super::histogram::type_failure;
use super::reduced::{Body, Bucket, BucketKey, Multi, Reduced};
use super::single_bucket::{bucket, member_bits, restrict};
use super::{field_failure, parsing, reduce_aggs_hashed, AggKind, AggSpec, Resolved, ShardAgg};
use crate::dsl::{DslError, FieldTypes};
use crate::json::string;

pub(super) const NAME: &str = "adjacency_matrix";

/// AdjacencyMatrixAggregationBuilder: the named filters, by key, and the
/// separator of an intersection's keys.
#[derive(Clone, Debug)]
pub struct AdjacencySpec {
    pub filters: Vec<(String, Value)>,
    pub separator: String,
}

/// AdjacencyMatrixAggregationBuilder.PARSER, then checkConsistency.
pub(super) fn parse(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let mut filters: Option<Vec<(String, Value)>> = None;
    let mut separator = "&".to_string();
    for (k, v) in b {
        match k.as_str() {
            "separator" => match v {
                Value::String(s) => separator = s.clone(),
                other => return Err(type_failure(NAME, k, other)),
            },
            "filters" => match v {
                Value::Object(m) => filters = Some(m.iter().map(|(key, q)| (key.clone(), q.clone())).collect()),
                // declareNamedObjects' ordered mode callback
                Value::Array(_) => {
                    return Err(field_failure(
                        NAME,
                        k,
                        vec![(
                            "illegal_argument_exception",
                            "[filters] doesn't support arrays. Use a single object with multiple fields.".to_string(),
                        )],
                    ))
                }
                other => return Err(type_failure(NAME, k, other)),
            },
            other => {
                return Err(DslError {
                    kind: "x_content_parse_exception",
                    ..parsing(crate::aliases::unknown_field(NAME, other, &["separator", "filters"]))
                })
            }
        }
    }
    let Some(mut filters) = filters.filter(|f| !f.is_empty()) else {
        return Err(DslError {
            exception: Some(Box::new(EsException::new(
                "illegal_state_exception",
                format!("[{name}] is missing : filters parameter"),
                500,
            ))),
            ..parsing(String::new())
        });
    };
    // a fixed order of filters, whatever the request's (String.compareTo)
    filters.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    Ok((AggKind::AdjacencyMatrix(Box::new(AdjacencySpec { filters, separator })), String::new()))
}

/// doBuild: no more filters than IndexSearcher.getMaxClauseCount
fn check_filter_count(count: usize) -> Result<(), DslError> {
    let max = core_codec_lucene::intervals::max_clause_count();
    if count > max {
        return Err(DslError {
            kind: "illegal_argument_exception",
            ..parsing(format!(
                "Number of filters is too large, must be less than or equal to: [{max}] but was [{count}].  You can increase \
                 this limit by scaling up your java heap"
            ))
        });
    }
    Ok(())
}

/// AdjacencyMatrixAggregator over a bucket's docs: each filter's bucket,
/// then each pair's (in key order), the empty ones left out.
pub(super) fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    a: &AdjacencySpec,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    check_filter_count(a.filters.len())?;
    let bits: Vec<Vec<Vec<bool>>> = r.docs.iter().map(|docs| member_bits(reader, docs)).collect();
    let mut buckets = Vec::new();
    let mut push = |key: String, keep: &[Vec<bool>]| -> Result<(), DslError> {
        let docs = restrict(matching, keep);
        if docs.iter().all(Vec::is_empty) {
            return Ok(());
        }
        let ShardAgg::Single { doc_count, aggs } = bucket(reader, &docs, spec, r, types)? else { unreachable!("a bucket") };
        if doc_count > 0 {
            buckets.push((key, doc_count, aggs));
        }
        Ok(())
    };
    for (i, (key, _)) in a.filters.iter().enumerate() {
        push(key.clone(), &bits[i])?;
    }
    for i in 0..a.filters.len() {
        for j in i + 1..a.filters.len() {
            let both: Vec<Vec<bool>> =
                bits[i].iter().zip(&bits[j]).map(|(x, y)| x.iter().zip(y).map(|(x, y)| *x && *y).collect()).collect();
            push(format!("{}{}{}", a.filters[i].0, a.separator, a.filters[j].0), &both)?;
        }
    }
    Ok(ShardAgg::Adjacency(buckets))
}

/// InternalAdjacencyMatrix's reducer: the buckets of a key from every
/// shard reduced together (BucketReducer), then sorted by key.
pub(super) fn reduce(spec: &AggSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let mut order: Vec<&str> = Vec::new();
    let mut by_key: HashMap<&str, (u64, Vec<&[ShardAgg]>)> = HashMap::new();
    for agg in aggs {
        let ShardAgg::Adjacency(buckets) = agg else { unreachable!("an adjacency matrix result") };
        for (key, count, subs) in buckets {
            let entry = by_key.entry(key.as_str()).or_insert_with(|| {
                order.push(key.as_str());
                (0, Vec::new())
            });
            entry.0 += count;
            entry.1.push(subs.as_slice());
        }
    }
    order.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let mut buckets = Vec::with_capacity(order.len());
    for key in order {
        let (count, lists) = &by_key[key];
        if *count < 1 {
            continue;
        }
        // InternalAdjacencyMatrix.finalizeSampling
        let count = super::random_sampler::up(*count);
        buckets.push(Bucket {
            name: None,
            key_text: key.to_string(),
            key: BucketKey::Text(key.to_string()),
            doc_count: count,
            fields: format!(r#""key":{},"doc_count":{count}"#, string(key)),
            aggs: reduce_aggs_hashed(&spec.subs, lists)?,
        });
    }
    // InternalAdjacencyMatrix.reduce: the buckets it keeps
    super::buckets::consume(buckets.len() as i64)?;
    Ok(Reduced {
        meta: None,
        name: spec.name.clone(),
        ty: NAME,
        body: Body::Multi(Multi { class: "InternalAdjacencyMatrix", head: String::new(), tail: String::new(), keyed: false, histogram: None, buckets }),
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
    fn parses_like_the_builder() {
        let (kind, _) = parse("m", &obj(r#"{"filters":{"b":{"match_all":{}},"a":{"match_all":{}}},"separator":"|"}"#)).unwrap();
        let AggKind::AdjacencyMatrix(a) = kind else { panic!() };
        assert_eq!(a.filters.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(a.separator, "|");
        let e = parse("m", &obj(r#"{"filters":{}}"#)).err().unwrap();
        assert_eq!(e.exception.unwrap().reason, "[m] is missing : filters parameter");
        let e = parse("m", &obj(r#"{"filters":[]}"#)).err().unwrap();
        assert_eq!(e.reason, "[adjacency_matrix] failed to parse field [filters]");
        let e = parse("m", &obj(r#"{"separator":1,"filters":{"a":{}}}"#)).err().unwrap();
        assert_eq!(e.reason, "[adjacency_matrix] separator doesn't support values of type: VALUE_NUMBER");
    }
}
