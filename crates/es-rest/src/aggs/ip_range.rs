// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/aggregations/bucket/range/{IpRangeAggregationBuilder,
//     BinaryRangeAggregator,BinaryRangeAggregatorFactory,
//     InternalBinaryRange}.java
//
// The `ip_range` aggregation: a bucket per range [from, to) of an ip
// field's values, compared as their 16-byte InetAddressPoint encodings.
// A range is given by its bounds or by a CIDR `mask` (its first address
// and the one after its last; the whole address space's ends become
// unbounded). Ranges sort by from (unbounded first), then to (unbounded
// last). A doc counts once in each range one of its values falls in.

use serde_json::{Map, Value};

use core_codec_lucene::reader::IndexReader;
use es_data::inet::{encode_as_ipv6, for_string, ip_range_from_cidr, to_addr_string, Addr};

use super::histogram::{bool_value, string_value, type_failure};
use super::reduced::{Body, Bucket, BucketKey, Multi, Reduced};
use super::{
    collect_level, field_failure, internal, leaf_ordinals, reduce_aggs, unsupported, AggKind, AggSpec, DocCounts, KeyFormat,
    Resolved, ShardAgg,
};
use crate::dsl::{DslError, FieldTypes};
use crate::json::string;

pub(super) const IP_RANGE: &str = "ip_range";

/// IpRangeAggregationBuilder.Range: the key and the bounds as text
#[derive(Debug, Clone, PartialEq)]
pub struct IpRangeDef {
    pub key: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
}

/// IpRangeAggregationBuilder as parsed
#[derive(Debug, Clone, PartialEq)]
pub struct IpRangeSpec {
    pub ranges: Vec<IpRangeDef>,
    pub keyed: bool,
    pub missing: Option<Value>,
}

/// ObjectParser's failure of a field, around what its parser threw (an
/// unsupported path stays itself)
fn wrap(ty: &str, k: &str, e: DslError) -> DslError {
    if e.kind == "unsupported_query_exception" {
        return e;
    }
    field_failure(ty, k, std::iter::once((e.kind, e.reason)).chain(e.caused_by).collect())
}

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", ..super::parsing(reason) }
}

/// The PARSER: the values source's fields (no script, format or time
/// zone), `keyed` and `ranges`
pub(super) fn parse(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let ty = IP_RANGE;
    let mut spec = IpRangeSpec { ranges: Vec::new(), keyed: false, missing: None };
    let mut field = None;
    for (k, v) in b {
        match k.as_str() {
            "field" => field = Some(string_value(ty, k, v)?.to_string()),
            "keyed" => spec.keyed = bool_value(ty, k, v)?,
            "missing" => spec.missing = Some(super::missing::parse(ty, name, v)?),
            "ranges" => {
                let items: Vec<&Value> = match v {
                    Value::Array(items) => items.iter().collect(),
                    Value::Object(_) => vec![v],
                    other => return Err(type_failure(ty, k, other)),
                };
                for item in items {
                    let range = parse_range(item).map_err(|e| wrap(ty, k, e))?;
                    spec.ranges.push(range);
                }
            }
            "value_type" => return Err(unsupported(format!("[{ty}] option [{k}] is not supported yet"))),
            other => {
                return Err(DslError {
                    kind: "x_content_parse_exception",
                    ..super::parsing(crate::aliases::unknown_field(ty, other, &["field", "missing", "value_type", "keyed", "ranges"]))
                })
            }
        }
    }
    let field = field.ok_or_else(|| iae("Required one of fields [field, script], but none were specified."))?;
    Ok((AggKind::IpRange(Box::new(spec)), field))
}

/// XContentParser.text of a scalar; textOrNull also takes null
fn text(k: &str, v: &Value, or_null: bool) -> Result<Option<String>, DslError> {
    Ok(Some(match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null if or_null => return Ok(None),
        // "Expected text at [line:col] but found ...": the location is
        // not held (DIVERGENCES D-0001)
        _ => return Err(unsupported(format!("[{IP_RANGE}] a range [{k}] that is not text is not supported yet"))),
    }))
}

/// parseRange and the Range constructors: bounds checked as ip literals,
/// a mask turned into its bounds
fn parse_range(v: &Value) -> Result<IpRangeDef, DslError> {
    let Value::Object(m) = v else {
        return Err(DslError {
            kind: "parsing_exception",
            ..super::parsing(format!("[ranges] must contain objects, but hit a {}", super::token_name(v)))
        });
    };
    let (mut key, mut from, mut to, mut mask) = (None, None, None, None);
    for (k, v) in m {
        match k.as_str() {
            "key" => key = text(k, v, false)?,
            "from" => from = text(k, v, true)?,
            "to" => to = text(k, v, true)?,
            "mask" => mask = text(k, v, false)?,
            other => {
                return Err(DslError {
                    kind: "parsing_exception",
                    ..super::parsing(format!("Unexpected ip range parameter: [{other}]"))
                })
            }
        }
    }
    if let Some(mask) = mask {
        let (lower, upper) = ip_range_from_cidr(&mask).map_err(|(kind, reason)| DslError { kind, ..super::parsing(reason) })?;
        // InetAddressPoint.MIN_VALUE and MAX_VALUE: the IPv6 ends
        let from = (lower != Addr::V6([0; 16])).then(|| to_addr_string(lower));
        let to = (upper != Addr::V6([0xff; 16])).then(|| to_addr_string(next_up(upper)));
        return Ok(IpRangeDef { key: Some(key.unwrap_or(mask)), from, to });
    }
    for bound in [&from, &to].into_iter().flatten() {
        for_string(bound).map_err(iae)?;
    }
    Ok(IpRangeDef { key, from, to })
}

/// InetAddressPoint.nextUp: the next address of the 16-byte encoding
fn next_up(addr: Addr) -> Addr {
    let mut bytes = addr.encode();
    for b in bytes.iter_mut().rev() {
        let (v, carry) = b.overflowing_add(1);
        *b = v;
        if !carry {
            break;
        }
    }
    Addr::decode(&bytes)
}

/// BinaryRangeAggregator.Range: the bounds encoded
#[derive(Debug, Clone)]
pub struct BinaryRange {
    key: Option<String>,
    from: Option<[u8; 16]>,
    to: Option<[u8; 16]>,
}

impl BinaryRange {
    /// A range as another node's result carries it
    pub(crate) fn of_parts(key: Option<String>, from: Option<[u8; 16]>, to: Option<[u8; 16]>) -> BinaryRange {
        BinaryRange { key, from, to }
    }

    /// The key and the encoded bounds (the transport form of the bucket)
    pub(crate) fn parts(&self) -> (Option<&str>, Option<&[u8; 16]>, Option<&[u8; 16]>) {
        (self.key.as_deref(), self.from.as_ref(), self.to.as_ref())
    }
}

/// innerBuild: the bounds encoded (toBytesRef), the ranges sorted
/// (RANGE_COMPARATOR: an unbounded from first, an unbounded to last)
pub(super) fn build(spec: &AggSpec, r: &IpRangeSpec) -> Result<Vec<BinaryRange>, DslError> {
    if r.ranges.is_empty() {
        return Err(iae(format!("No [ranges] specified for the [{}] aggregation", spec.name)));
    }
    let encode = |b: &Option<String>| -> Result<Option<[u8; 16]>, DslError> {
        b.as_deref().map(|t| encode_as_ipv6(t).map_err(iae)).transpose()
    };
    let mut ranges = Vec::with_capacity(r.ranges.len());
    for def in &r.ranges {
        ranges.push(BinaryRange { key: def.key.clone(), from: encode(&def.from)?, to: encode(&def.to)? });
    }
    ranges.sort_by(|a, b| {
        let from = match (&a.from, &b.from) {
            (None, None) => std::cmp::Ordering::Equal,
            (None, Some(_)) => std::cmp::Ordering::Less,
            (Some(_), None) => std::cmp::Ordering::Greater,
            (Some(x), Some(y)) => x.cmp(y),
        };
        from.then_with(|| match (&a.to, &b.to) {
            (None, None) => std::cmp::Ordering::Equal,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (Some(_), None) => std::cmp::Ordering::Less,
            (Some(x), Some(y)) => x.cmp(y),
        })
    });
    Ok(ranges)
}

/// A shard's InternalBinaryRange: the ranges and each one's doc count and
/// sub-aggregations
#[derive(Debug, Clone)]
pub struct ShardIpRange {
    pub ranges: Vec<BinaryRange>,
    pub buckets: Vec<(u64, Vec<ShardAgg>)>,
}

/// BinaryRangeAggregator's collection over the field's ordinals: per
/// range, the matching docs with a value in it (with `missing`, a doc
/// without values reads that value)
pub(super) fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    r: &IpRangeSpec,
    resolved: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    let ranges = resolved.ip_ranges.as_ref().expect("built ip ranges");
    let missing = r.missing.as_ref().map(|v| super::missing::bytes(v, KeyFormat::Ip)).transpose()?;
    let n = ranges.len();
    let mut per_range: Vec<Vec<Vec<i32>>> = vec![Vec::with_capacity(matching.len()); n];
    for (i, (leaf, docs)) in reader.leaves.iter().zip(matching).enumerate() {
        let ords = match resolved.source {
            super::Source::Bytes(_) => leaf_ordinals(i, leaf, &spec.field, types, None)?,
            _ => None,
        };
        let mut leaf_docs: Vec<Vec<i32>> = vec![Vec::new(); n];
        for &d in docs {
            let values: Vec<&[u8]> = match &ords {
                Some((ords, terms)) if !ords[d as usize].is_empty() => {
                    ords[d as usize].iter().map(|&o| terms[o as usize].as_slice()).collect()
                }
                _ => missing.iter().map(Vec::as_slice).collect(),
            };
            for (j, range) in ranges.iter().enumerate() {
                let hit = values.iter().any(|&v| {
                    range.from.as_ref().is_none_or(|f| v >= f.as_slice()) && range.to.as_ref().is_none_or(|t| v < t.as_slice())
                });
                if hit {
                    leaf_docs[j].push(d);
                }
            }
        }
        for (j, docs) in leaf_docs.into_iter().enumerate() {
            per_range[j].push(docs);
        }
    }
    let mut buckets = Vec::with_capacity(n);
    for docs in &per_range {
        let mut count = 0;
        for (leaf, docs) in reader.leaves.iter().zip(docs) {
            if !docs.is_empty() {
                let counts = DocCounts::load(leaf).map_err(internal)?;
                count += docs.iter().map(|&d| counts.of(d)).sum::<u64>();
            }
        }
        buckets.push((count, collect_level(reader, docs, &spec.subs, &resolved.subs, types, super::Top::default())?));
    }
    Ok(ShardAgg::IpRange(Box::new(ShardIpRange { ranges: ranges.clone(), buckets })))
}

/// DocValueFormat.IP.format of an encoded bound
fn format_ip(b: &[u8; 16]) -> String {
    to_addr_string(Addr::decode(b))
}

/// InternalBinaryRange's reduce and Bucket.bucketToXContent: the bounds
/// as ip strings
pub(super) fn reduce(spec: &AggSpec, r: &IpRangeSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let shards: Vec<&ShardIpRange> = aggs
        .iter()
        .map(|a| match a {
            ShardAgg::IpRange(s) => s.as_ref(),
            _ => unreachable!("an ip_range result"),
        })
        .collect();
    let lead = shards[0];
    // FixedMultiBucketAggregatorsReducer: its buckets, counted first
    super::buckets::consume(lead.ranges.len() as i64)?;
    let mut buckets = Vec::with_capacity(lead.ranges.len());
    for (i, range) in lead.ranges.iter().enumerate() {
        let count: u64 = shards.iter().map(|s| s.buckets[i].0).sum();
        let lists: Vec<&[ShardAgg]> = shards.iter().map(|s| s.buckets[i].1.as_slice()).collect();
        let key = match &range.key {
            Some(k) => k.clone(),
            // generateKey
            None => format!(
                "{}-{}",
                range.from.as_ref().map_or_else(|| "*".to_string(), format_ip),
                range.to.as_ref().map_or_else(|| "*".to_string(), format_ip)
            ),
        };
        let mut fields = String::new();
        if !r.keyed {
            fields.push_str(&format!(r#""key":{},"#, string(&key)));
        }
        for (name, bound) in [("from", &range.from), ("to", &range.to)] {
            if let Some(b) = bound {
                fields.push_str(&format!(r#""{name}":{},"#, string(&format_ip(b))));
            }
        }
        // InternalBinaryRange.finalizeSampling
        let count = super::random_sampler::up(count);
        fields.push_str(&format!(r#""doc_count":{count}"#));
        buckets.push(Bucket {
            name: None,
            key_text: key.clone(),
            key: BucketKey::Text(key),
            doc_count: count,
            fields,
            aggs: reduce_aggs(&spec.subs, &lists)?,
        });
    }
    Ok(Reduced {
        meta: None,
        name: spec.name.clone(),
        ty: IP_RANGE,
        body: Body::Multi(Multi { class: "InternalBinaryRange", head: String::new(), tail: String::new(), keyed: r.keyed, histogram: None, buckets }),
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
    fn parses_masks_and_bounds() {
        let (kind, _) = parse("r", &obj(r#"{"field":"ip","ranges":[{"mask":"::/24"},{"mask":"192.168.0.0/16","key":"k"},{"from":null,"to":"10.0.0.1"}]}"#)).unwrap();
        let AggKind::IpRange(r) = kind else { panic!() };
        assert_eq!(r.ranges[0], IpRangeDef { key: Some("::/24".into()), from: None, to: Some("0:100::".into()) });
        assert_eq!(r.ranges[1], IpRangeDef { key: Some("k".into()), from: Some("192.168.0.0".into()), to: Some("192.169.0.0".into()) });
        assert_eq!(r.ranges[2], IpRangeDef { key: None, from: None, to: Some("10.0.0.1".into()) });
        let e = parse("r", &obj(r#"{"field":"ip","ranges":[{"from":"1.2.3"}]}"#)).err().unwrap();
        assert_eq!(e.reason, "[ip_range] failed to parse field [ranges]");
        assert_eq!(e.caused_by[0].1, "'1.2.3' is not an IP string literal.");
        let e = parse("r", &obj(r#"{"field":"ip","ranges":[{"form":"1.2.3.4"}]}"#)).err().unwrap();
        assert_eq!(e.caused_by[0], ("parsing_exception", "Unexpected ip range parameter: [form]".to_string()));
    }

    #[test]
    fn next_up_carries() {
        assert_eq!(to_addr_string(next_up(Addr::V4([192, 168, 255, 255]))), "192.169.0.0");
        assert_eq!(to_addr_string(next_up(Addr::V4([255, 255, 255, 255]))), "::1:0:0:0");
    }
}
