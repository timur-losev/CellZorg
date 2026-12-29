// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/aggregations/bucket/terms/RareTermsAggregationBuilder.java
//     (PARSER, the defaults, the setters' checks)
//   search/aggregations/bucket/terms/RareTermsAggregatorFactory.java (the
//     bytes and numeric suppliers, createUnmapped)
//   search/aggregations/bucket/terms/AbstractRareTermsAggregator.java
//     (ORDER, the nested and scoring check, the filter's threshold)
//   search/aggregations/bucket/terms/StringRareTermsAggregator.java,
//     LongRareTermsAggregator.java (buildAggregations: the rare buckets
//     kept, the frequent terms' hashes in the filter)
//   search/aggregations/bucket/BestBucketsDeferringCollector.java
//     (rewriteBuckets: the leaves kept for the replay, in the profile)
//   search/aggregations/bucket/terms/InternalRareTerms.java,
//     InternalMappedRareTerms.java, StringRareTerms.java,
//     LongRareTerms.java, UnmappedRareTerms.java (reduce, rendering, the
//     writeable names)
//   common/util/SetBackedScalingCuckooFilter.java (set mode: the hashes
//     added and looked up), common/hash/MurmurHash3.java (hash128's h1 of
//     a term's bytes, murmur64 of a long)
//
// The `rare_terms` aggregation: the terms held by at most max_doc_count
// documents, rarest first. Each shard keeps its rare buckets and records
// the hashes of its frequent terms; the reduce sums each term's counts and
// keeps a term that stays at most max_doc_count and that no shard found
// frequent.
//
// Divergence (DIVERGENCES D-0093): past 10,000 frequent terms a shard's
// filter turns into scaling cuckoo filters, whose false positives (about
// `precision`) drop some rare terms; here the filter stays an exact set of
// the hashes, so those terms are kept.

use std::collections::{HashMap, HashSet};

use core_codec_lucene::reader::IndexReader;
use es_index::errors::EsException;
use serde_json::{Map, Value};

use super::composite::reduce_failure;
use super::histogram::{double_value, long_value, setter_failure, string_value};
use super::include_exclude::{self, IncludeExclude};
use super::reduced::{Body, Bucket as ShownBucket, BucketKey, Multi, Reduced};
use super::sampler::needs_scores;
use super::value_type::{self, ValueType};
use super::{
    collect_level, date_value_string, filtered, internal, leaf_ordinals, missing, nanos_to_millis, numeric_keys, parsing,
    reduce_aggs, string, unsupported, AggKind, AggSpec, Bucket, DocCounts, Format, KeyFormat, Resolved, ShardAgg, Source,
};
use crate::dsl::{DslError, FieldTypes};

pub(super) const NAME: &str = "rare_terms";

/// StringRareTerms.NAME, LongRareTerms.NAME; UnmappedRareTerms.getType is
/// StringTerms.NAME
const STRING_TERMS: &str = "srareterms";
const LONG_TERMS: &str = "lrareterms";
const UNMAPPED_TYPE: &str = "sterms";

/// The builder's declared fields (declareFields with script and format,
/// then its own), which ObjectParser offers when a field is unknown
const FIELDS: [&str; 10] =
    ["field", "missing", "value_type", "valueType", "format", "script", "max_doc_count", "include", "exclude", "precision"];

/// RareTermsAggregationBuilder.MAX_MAX_DOC_COUNT
const MAX_MAX_DOC_COUNT: i64 = 100;

/// RareTermsAggregationBuilder as parsed
#[derive(Debug, Clone, PartialEq)]
pub struct RareSpec {
    pub max_doc_count: i64,
    /// the cuckoo filters' false positive rate (unused: D-0093)
    pub precision: f64,
    pub include_exclude: Option<IncludeExclude>,
    pub missing: Option<Value>,
    pub value_type: Option<ValueType>,
}

/// RareTermsAggregationBuilder.PARSER: ObjectParser over the body in its
/// order, each setter failing as it is called.
pub(super) fn parse(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let mut spec = RareSpec { max_doc_count: 1, precision: 0.001, include_exclude: None, missing: None, value_type: None };
    let mut field = None;
    for (k, v) in b {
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
            "max_doc_count" => {
                let n = long_value(NAME, k, v)?;
                if n <= 0 {
                    return Err(setter_failure(NAME, k, format!("[max_doc_count] must be greater than 0. Found [{n}] in [{name}]")));
                }
                // (sic)
                if n > MAX_MAX_DOC_COUNT {
                    return Err(setter_failure(
                        NAME,
                        k,
                        format!("[max_doc_count] must be smallerthan {MAX_MAX_DOC_COUNT}in [{name}]"),
                    ));
                }
                spec.max_doc_count = n;
            }
            "include" => spec.include_exclude = Some(include_exclude::set_include(spec.include_exclude.take(), v)?),
            "exclude" => spec.include_exclude = Some(include_exclude::set_exclude(spec.include_exclude.take(), v)?),
            "precision" => {
                let p = double_value(NAME, k, v)?;
                if p < 0.00001 {
                    return Err(setter_failure(NAME, k, "[precision] must be greater than 0.00001"));
                }
                spec.precision = p;
            }
            other => {
                return Err(DslError {
                    kind: "x_content_parse_exception",
                    ..parsing(crate::aliases::unknown_field(NAME, other, &FIELDS))
                })
            }
        }
    }
    let field = field.ok_or_else(|| DslError {
        kind: "illegal_argument_exception",
        ..parsing("Required one of fields [field, script], but none were specified.")
    })?;
    Ok((AggKind::RareTerms(Box::new(spec)), field))
}

/// AbstractRareTermsAggregator's constructor, run for each rare_terms
/// aggregation below the nested aggregation `nested` (not below a nested
/// one of its own sub-aggregations, which runs its own check): none of its
/// sub-aggregations may read scores (the deferred collection replays the
/// docs without them).
pub(super) fn check_below_nested(nested: &str, subs: &[AggSpec]) -> Result<(), DslError> {
    for spec in subs {
        if matches!(spec.kind, AggKind::Nested(_)) {
            continue;
        }
        if matches!(spec.kind, AggKind::RareTerms(_)) {
            if let Some(scoring) = spec.subs.iter().find(|s| needs_scores(std::slice::from_ref(*s))) {
                return Err(DslError {
                    exception: Some(Box::new(EsException::new(
                        "illegal_state_exception",
                        format!(
                            "RareTerms agg [{}] is the child of the nested agg [{nested}], and also has a scoring child agg \
                             [{}].  This combination is not supported because it requires executing in [depth_first] mode, \
                             which the RareTerms agg cannot do.",
                            spec.name, scoring.name
                        ),
                        500,
                    ))),
                    ..parsing(String::new())
                });
            }
        }
        check_below_nested(nested, &spec.subs)?;
    }
    Ok(())
}

/// One shard's rare terms (or none for an unmapped field).
#[derive(Clone, Debug)]
pub enum RareKeys {
    /// UnmappedRareTerms: cannot lead the reduction
    Unmapped,
    /// StringRareTerms, the keys in the field's DocValueFormat
    Bytes(KeyFormat, Vec<Bucket<Vec<u8>>>),
    /// LongRareTerms (long, integer, date and boolean fields)
    Long(Format, Vec<Bucket<i64>>),
}

/// InternalRareTerms: the shard's rare buckets, and its filter (the
/// hashes of the terms over max_doc_count, in the order they were added).
#[derive(Clone, Debug)]
pub struct ShardRare {
    pub keys: RareKeys,
    pub frequent: Vec<u64>,
    pub max_doc_count: i64,
}

/// MurmurHash3.hash128 of a term's bytes, seed 0: h1
pub(super) fn hash_bytes(term: &[u8]) -> u64 {
    es_data::time_series::murmur3_x64_128(term, 0).0
}

/// MurmurHash3.murmur64 (fmix64) of a long
pub(super) fn hash_long(v: i64) -> u64 {
    let mut h = v as u64;
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    h = h.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    h ^= h >> 33;
    h
}

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", ..parsing(reason) }
}

/// The aggregator's shard result over a bucket's docs: StringRareTermsAggregator
/// or LongRareTermsAggregator, then buildAggregations.
pub(super) fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    s: &RareSpec,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    let leaves = matching.len();
    let max = s.max_doc_count as u64;
    let keys = match r.source {
        Source::Range(..) => unreachable!("only the histograms resolve a range source"),
        // UnmappedRareTerms: no values, no missing value to read instead
        Source::Unmapped if s.missing.is_none() => RareKeys::Unmapped,
        Source::Bytes(_) | Source::Unmapped => {
            let unmapped = matches!(r.source, Source::Unmapped);
            let format = match r.source {
                Source::Bytes(f) => f,
                _ => KeyFormat::Raw,
            };
            let missing = match &s.missing {
                Some(v) => Some(missing::bytes(v, format)?),
                None => None,
            };
            // the bytes supplier: a regular expression only over RAW
            let filter = match &s.include_exclude {
                Some(ie) => Some(include_exclude::bytes_filter(ie, &spec.name, format)?),
                None => None,
            };
            let missing = missing.filter(|m| filter.as_ref().is_none_or(|f| f.accept(m)));
            let mut order: Vec<(Vec<u8>, u64, Vec<Vec<i32>>)> = Vec::new();
            let mut index: HashMap<Vec<u8>, usize> = HashMap::new();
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
                let ordinals = if unmapped { None } else { leaf_ordinals(i, leaf, &spec.field, types, r.text.as_ref())? };
                match ordinals {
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
            let (buckets, frequent) = split(reader, order, max, spec, r, types, |t| hash_bytes(t))?;
            return Ok(ShardAgg::RareTerms(Box::new(ShardRare {
                keys: RareKeys::Bytes(format, buckets),
                frequent,
                max_doc_count: s.max_doc_count,
            })));
        }
        Source::Long { format, nanos } => {
            // the numeric supplier: no regular expression, no floating point
            check_numeric_regex(s, &spec.name)?;
            let format = r.format.unwrap_or(format);
            let missing = match &s.missing {
                Some(v) => {
                    let m = missing::number(v, format)?;
                    if m.is_float() {
                        if format != Format::Raw {
                            return Err(unsupported(format!(
                                "a [missing] value with a fraction on the field [{}] is not supported yet",
                                spec.field
                            )));
                        }
                        return Err(iae("RareTerms aggregation does not support floating point fields."));
                    }
                    Some(m.long)
                }
                None => None,
            };
            let filter = match &s.include_exclude {
                Some(ie) => Some(include_exclude::long_filter(ie, &spec.name, |t| include_exclude::long_value(format, t))?),
                None => None,
            };
            let key = |v| if nanos { nanos_to_millis(v) } else { Ok(v) };
            let keyed = filtered(numeric_keys(reader, matching, &spec.field, None, key, missing)?, filter.as_ref());
            let mut order: Vec<(i64, u64, Vec<Vec<i32>>)> = Vec::new();
            let mut index: HashMap<i64, usize> = HashMap::new();
            for (i, pairs) in keyed.into_iter().enumerate() {
                for (d, k, n) in pairs {
                    let at = *index.entry(k).or_insert_with(|| {
                        order.push((k, 0, vec![Vec::new(); leaves]));
                        order.len() - 1
                    });
                    order[at].1 += n;
                    order[at].2[i].push(d);
                }
            }
            let (buckets, frequent) = split(reader, order, max, spec, r, types, |k| hash_long(*k))?;
            return Ok(ShardAgg::RareTerms(Box::new(ShardRare {
                keys: RareKeys::Long(format, buckets),
                frequent,
                max_doc_count: s.max_doc_count,
            })));
        }
        Source::Double(_) => {
            check_numeric_regex(s, &spec.name)?;
            return Err(iae("RareTerms aggregation does not support floating point fields."));
        }
        Source::GeoPoint => unreachable!("resolve refuses rare_terms on a geo_point field"),
    };
    Ok(ShardAgg::RareTerms(Box::new(ShardRare { keys, frequent: Vec::new(), max_doc_count: s.max_doc_count })))
}

/// buildAggregations over the shard's buckets (in bucket ord order): a
/// term in at most `max` docs keeps its bucket, whose sub-aggregations
/// then collect (deferred), the others' hashes go to the filter; the kept
/// buckets sorted by ORDER.
#[allow(clippy::type_complexity)]
fn split<K: Ord + Clone>(
    reader: &IndexReader,
    order: Vec<(K, u64, Vec<Vec<i32>>)>,
    max: u64,
    spec: &AggSpec,
    r: &Resolved,
    types: &FieldTypes,
    hash: impl Fn(&K) -> u64,
) -> Result<(Vec<Bucket<K>>, Vec<u64>), DslError> {
    let mut buckets = Vec::new();
    let mut frequent = Vec::new();
    // the profile: BestBucketsDeferringCollector.rewriteBuckets keeps the
    // leaves holding documents of the buckets kept
    let mut recorded = vec![false; reader.leaves.len()];
    for (key, count, docs) in order {
        if count <= max {
            for (r, d) in recorded.iter_mut().zip(&docs) {
                *r |= !d.is_empty();
            }
            let subs = collect_level(reader, &docs, &spec.subs, &r.subs, types, super::Top::default())?;
            buckets.push(Bucket { key, count, subs });
        } else {
            frequent.push(hash(&key));
        }
    }
    super::profile::recorded_leaves(recorded.into_iter());
    // AbstractRareTermsAggregator.ORDER: count ascending, then key ascending
    buckets.sort_by(|a, b| a.count.cmp(&b.count).then_with(|| a.key.cmp(&b.key)));
    Ok((buckets, frequent))
}

/// The key of a reduced bucket
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Key {
    Bytes(Vec<u8>),
    Long(i64),
}

/// InternalMappedRareTerms' leader reducer: the unmapped results skipped,
/// the filters merged, each term's buckets reduced; a term at most
/// max_doc_count that no filter holds is rare. The rare buckets sorted by
/// ORDER.
pub(super) fn reduce(spec: &AggSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let shards: Vec<&ShardRare> = aggs
        .iter()
        .map(|a| match a {
            ShardAgg::RareTerms(s) => s.as_ref(),
            _ => unreachable!("a rare_terms aggregation's shard results are rare terms"),
        })
        .collect();
    let Some(leader) = shards.iter().find(|s| !matches!(s.keys, RareKeys::Unmapped)) else {
        // UnmappedRareTerms everywhere: the first one is the result
        return Ok(Reduced {
            meta: None,
            name: spec.name.clone(),
            ty: UNMAPPED_TYPE,
            body: Body::Multi(Multi { class: "UnmappedRareTerms", head: String::new(), tail: String::new(), keyed: false, histogram: None, buckets: Vec::new() }),
        });
    };
    let mut groups: HashMap<Key, (u64, Vec<&[ShardAgg]>)> = HashMap::new();
    let mut frequent: HashSet<u64> = HashSet::new();
    for shard in &shards {
        match (&leader.keys, &shard.keys) {
            (_, RareKeys::Unmapped) => continue,
            (RareKeys::Bytes(a, _), RareKeys::Bytes(b, _)) if a != b => {
                return Err(unsupported(format!(
                    "[{NAME}] aggregation [{}] over fields with different formats in different indices is not supported yet",
                    spec.name
                )))
            }
            (RareKeys::Long(a, _), RareKeys::Long(b, _)) if !same_format(a, b) => {
                return Err(unsupported(format!(
                    "[{NAME}] aggregation [{}] over fields with different formats in different indices is not supported yet",
                    spec.name
                )))
            }
            (RareKeys::Bytes(..), RareKeys::Bytes(..)) | (RareKeys::Long(..), RareKeys::Long(..)) => {}
            // AggregationErrors.reduceTypeMismatch, failing the reduce
            _ => {
                return Err(reduce_failure(iae(format!(
                    "Merging/Reducing the aggregations failed when computing the aggregation [{}] because the field you \
                     gave in the aggregation query existed as two different types in two different indices",
                    spec.name
                ))))
            }
        }
        let keyed: Vec<(Key, u64, &[ShardAgg])> = match &shard.keys {
            RareKeys::Bytes(_, b) => b.iter().map(|x| (Key::Bytes(x.key.clone()), x.count, x.subs.as_slice())).collect(),
            RareKeys::Long(_, b) => b.iter().map(|x| (Key::Long(x.key), x.count, x.subs.as_slice())).collect(),
            RareKeys::Unmapped => unreachable!("skipped"),
        };
        for (key, count, subs) in keyed {
            let entry = groups.entry(key).or_insert_with(|| (0, Vec::new()));
            entry.0 += count;
            entry.1.push(subs);
        }
        frequent.extend(shard.frequent.iter().copied());
    }
    let max = leader.max_doc_count as u64;
    let mut rare: Vec<(Key, u64, Vec<&[ShardAgg]>)> = groups
        .into_iter()
        .filter(|(k, (count, _))| {
            let hash = match k {
                Key::Bytes(b) => hash_bytes(b),
                Key::Long(v) => hash_long(*v),
            };
            *count <= max && !frequent.contains(&hash)
        })
        .map(|(k, (c, lists))| (k, c, lists))
        .collect();
    rare.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    let (ty, class) = match leader.keys {
        RareKeys::Bytes(..) => (STRING_TERMS, "StringRareTerms"),
        _ => (LONG_TERMS, "LongRareTerms"),
    };
    let mut buckets = Vec::with_capacity(rare.len());
    for (k, count, lists) in rare {
        // InternalMappedRareTerms.finalizeSampling
        let count = super::random_sampler::up(count);
        // the bucket's key, doc_count, then its aggregations
        let (key_text, key, fields) = match (&k, &leader.keys) {
            (Key::Bytes(b), RareKeys::Bytes(format, _)) => {
                let text = format.format(b)?;
                let fields = format!(r#""key":{},"doc_count":{count}"#, string(&text));
                (text.clone(), BucketKey::Text(text), fields)
            }
            (Key::Long(v), RareKeys::Long(format, _)) => {
                let text = match format {
                    Format::Raw => None,
                    Format::Boolean => Some((*v != 0).to_string()),
                    Format::Date(f) => Some(date_value_string(f, *v)?),
                    Format::Decimal(f) => Some(f.format_long(*v)),
                };
                let fields = match &text {
                    Some(t) => format!(r#""key":{v},"key_as_string":{},"doc_count":{count}"#, string(t)),
                    None => format!(r#""key":{v},"doc_count":{count}"#),
                };
                (text.unwrap_or_else(|| v.to_string()), BucketKey::Long(*v), fields)
            }
            _ => unreachable!("keys of the leader's type"),
        };
        let aggs = reduce_aggs(&spec.subs, &lists)?;
        // a rare bucket kept counts against search.max_buckets
        super::buckets::consume(1)?;
        buckets.push(ShownBucket { name: None, key_text, key, doc_count: count, fields, aggs });
    }
    Ok(Reduced {
        meta: None,
        name: spec.name.clone(),
        ty,
        body: Body::Multi(Multi { class, head: String::new(), tail: String::new(), keyed: false, histogram: None, buckets }),
    })
}

/// Two long keys' formats print alike
fn same_format(a: &Format, b: &Format) -> bool {
    match (a, b) {
        (Format::Raw, Format::Raw) | (Format::Boolean, Format::Boolean) => true,
        (Format::Date(x), Format::Date(y)) => std::ptr::eq(*x, *y),
        (Format::Decimal(x), Format::Decimal(y)) => std::ptr::eq(*x, *y),
        _ => false,
    }
}

/// The numeric supplier's refusal of a regular expression (the first
/// check of convertToLongFilter's, made before the others)
fn check_numeric_regex(s: &RareSpec, name: &str) -> Result<(), DslError> {
    match &s.include_exclude {
        Some(ie) => include_exclude::long_filter(ie, name, |_| Ok(0)).map(|_| ()),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(v: serde_json::Value) -> Map<String, Value> {
        v.as_object().expect("an object").clone()
    }

    #[test]
    fn parses_like_the_builder() {
        let (kind, field) = parse("r", &body(serde_json::json!({"field": "f", "max_doc_count": 3}))).expect("parsed");
        assert_eq!(field, "f");
        let AggKind::RareTerms(s) = kind else { panic!("rare terms") };
        assert_eq!(s.max_doc_count, 3);
        let e = parse("r", &body(serde_json::json!({"field": "f", "max_doc_count": 0}))).err().expect("a failure");
        assert_eq!(e.caused_by[0].1, "[max_doc_count] must be greater than 0. Found [0] in [r]");
        let e = parse("r", &body(serde_json::json!({"field": "f", "max_doc_count": 101}))).err().expect("a failure");
        assert_eq!(e.caused_by[0].1, "[max_doc_count] must be smallerthan 100in [r]");
        let e = parse("r", &body(serde_json::json!({"field": "f", "precision": 0.0}))).err().expect("a failure");
        assert_eq!(e.caused_by[0].1, "[precision] must be greater than 0.00001");
        let e = parse("r", &body(serde_json::json!({"max_doc_count": 1}))).err().expect("a failure");
        assert_eq!(e.reason, "Required one of fields [field, script], but none were specified.");
    }

    #[test]
    fn hashes_as_murmur3() {
        // MurmurHash3.murmur64(0) is 0; fmix64 of 1
        assert_eq!(hash_long(0), 0);
        assert_eq!(hash_long(1), 0xb456bcfc34c2cb2c);
    }
}
