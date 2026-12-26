// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/aggregations/bucket/prefix/{IpPrefixAggregationBuilder,
//     IpPrefixAggregator,IpPrefixAggregatorFactory,InternalIpPrefix}.java
//   search/DocValueFormat.java (IP.format)
//
// The `ip_prefix` aggregation: a bucket per subnet of an ip field's
// values. A value (its 16-byte encoding) is masked by the prefix's
// netmask: 16 bytes for `is_ipv6`, else 4 bytes applied to the encoding's
// last 4 (so an IPv6 value reads as its low 32 bits). A doc's subnets are
// taken in value order and a subnet equal to the one before is skipped;
// buckets sort by key bytes and keep a min_doc_count. A bucket renders
// its key (with "/prefix_length" when `append_prefix_length`), an IPv4
// prefix's netmask, doc_count, is_ipv6 and prefix_length.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use core_codec_lucene::reader::IndexReader;
use es_data::inet::{to_addr_string, Addr};

use super::histogram::{bool_value, long_value, string_value};
use super::reduced::{Body, Bucket, BucketKey, Multi, Reduced};
use super::{
    collect_level, field_failure, int_value, internal, leaf_ordinals, reduce_aggs, unsupported, AggKind, AggSpec, DocCounts,
    KeyFormat, Resolved, ShardAgg, Source,
};
use crate::dsl::{DslError, FieldTypes};
use crate::json::string;

pub(super) const IP_PREFIX: &str = "ip_prefix";

const IPV6_MAX_PREFIX_LENGTH: i32 = 128;
const IPV4_MAX_PREFIX_LENGTH: i32 = 32;

/// IpPrefixAggregationBuilder as parsed
#[derive(Debug, Clone, PartialEq)]
pub struct IpPrefixSpec {
    pub prefix_length: i32,
    pub is_ipv6: bool,
    pub min_doc_count: i64,
    pub append_prefix_length: bool,
    pub keyed: bool,
    pub missing: Option<Value>,
}

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", ..super::parsing(reason) }
}

/// throwOnInvalidFieldValue
fn out_of_range(field: &str, min: impl std::fmt::Display, max: impl std::fmt::Display, value: impl std::fmt::Display) -> String {
    format!("[{field}] must be in range [{min}, {max}] while value is [{value}]")
}

/// The PARSER (the values source's fields without script, format or time
/// zone), its setters' checks as the fields arrive
pub(super) fn parse(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let ty = IP_PREFIX;
    let mut spec =
        IpPrefixSpec { prefix_length: -1, is_ipv6: false, min_doc_count: 1, append_prefix_length: false, keyed: false, missing: None };
    let mut field = None;
    let setter = |k: &str, reason: String| field_failure(ty, k, vec![("illegal_argument_exception", reason)]);
    for (k, v) in b {
        match k.as_str() {
            "field" => field = Some(string_value(ty, k, v)?.to_string()),
            "missing" => spec.missing = Some(super::missing::parse(ty, name, v)?),
            "prefix_length" => {
                let n = int_value(ty, k, v)?;
                // the maximum named is that of is_ipv6 as parsed so far
                if n < 0 {
                    let max = if spec.is_ipv6 { IPV6_MAX_PREFIX_LENGTH } else { IPV4_MAX_PREFIX_LENGTH };
                    return Err(setter(k, out_of_range(k, 0, max, n)));
                }
                spec.prefix_length = n;
            }
            "is_ipv6" => spec.is_ipv6 = bool_value(ty, k, v)?,
            "min_doc_count" => {
                let n = long_value(ty, k, v)?;
                if n < 1 {
                    return Err(setter(k, out_of_range(k, 1, i32::MAX, n)));
                }
                spec.min_doc_count = n;
            }
            "append_prefix_length" => spec.append_prefix_length = bool_value(ty, k, v)?,
            "keyed" => spec.keyed = bool_value(ty, k, v)?,
            "value_type" => return Err(unsupported(format!("[{ty}] option [{k}] is not supported yet"))),
            other => {
                return Err(DslError {
                    kind: "x_content_parse_exception",
                    ..super::parsing(crate::aliases::unknown_field(
                        ty,
                        other,
                        &["field", "missing", "value_type", "prefix_length", "is_ipv6", "min_doc_count", "append_prefix_length", "keyed"],
                    ))
                })
            }
        }
    }
    let field = field.ok_or_else(|| iae("Required one of fields [field, script], but none were specified."))?;
    Ok((AggKind::IpPrefix(Box::new(spec)), field))
}

/// extractNetmask: prefix_length leading one bits, 16 or 4 bytes
pub(super) fn netmask(prefix_length: i32, is_ipv6: bool) -> Result<Vec<u8>, DslError> {
    let max = if is_ipv6 { IPV6_MAX_PREFIX_LENGTH } else { IPV4_MAX_PREFIX_LENGTH };
    if !(0..=max).contains(&prefix_length) {
        return Err(iae(out_of_range("prefix_length", 0, max, prefix_length)));
    }
    let mut mask = vec![0u8; if is_ipv6 { 16 } else { 4 }];
    let (bytes, bits) = ((prefix_length / 8) as usize, prefix_length % 8);
    for b in mask.iter_mut().take(bytes) {
        *b = 0xFF;
    }
    if bits > 0 {
        mask[bytes] = (0xFF00u16 >> bits) as u8;
    }
    Ok(mask)
}

/// maskIpAddress: a 4-byte mask applies to the encoding's last 4 bytes
fn mask(value: &[u8], netmask: &[u8]) -> Vec<u8> {
    let offset = if netmask.len() == 4 { 12 } else { 0 };
    netmask.iter().enumerate().map(|(i, m)| value[i + offset] & m).collect()
}

/// DocValueFormat.IP.format of a key: InetAddressPoint.decode (4 or 16
/// bytes, an IPv4-mapped encoding as IPv4), then NetworkAddress.format
fn format_key(key: &[u8]) -> String {
    match key.len() {
        4 => to_addr_string(Addr::V4([key[0], key[1], key[2], key[3]])),
        _ => to_addr_string(Addr::decode(key.try_into().expect("a 16-byte key"))),
    }
}

/// A shard's InternalIpPrefix: buckets by key
#[derive(Debug, Clone)]
pub struct ShardIpPrefix {
    pub buckets: Vec<(Vec<u8>, u64, Vec<ShardAgg>)>,
}

/// IpPrefixAggregator: innerBuild's prefix_length check, then each
/// matching doc's subnets (with `missing`, a doc without values reads
/// that value); a doc counts in a bucket each time a subnet differing
/// from its previous value's lands there
pub(super) fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    p: &IpPrefixSpec,
    resolved: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    let netmask = netmask(p.prefix_length, p.is_ipv6)?;
    let missing = p.missing.as_ref().map(|v| super::missing::bytes(v, KeyFormat::Ip)).transpose()?;
    let n_leaves = reader.leaves.len();
    // key -> (doc count, docs per leaf)
    let mut buckets: BTreeMap<Vec<u8>, (u64, Vec<Vec<i32>>)> = BTreeMap::new();
    for (i, (leaf, docs)) in reader.leaves.iter().zip(matching).enumerate() {
        if docs.is_empty() {
            continue;
        }
        let ords = match resolved.source {
            Source::Bytes(_) => leaf_ordinals(i, leaf, &spec.field, types, None)?,
            _ => None,
        };
        let counts = DocCounts::load(leaf).map_err(internal)?;
        for &d in docs {
            let values: Vec<&[u8]> = match &ords {
                Some((ords, terms)) if !ords[d as usize].is_empty() => {
                    ords[d as usize].iter().map(|&o| terms[o as usize].as_slice()).collect()
                }
                _ => missing.iter().map(Vec::as_slice).collect(),
            };
            let mut previous: Option<Vec<u8>> = None;
            for v in values {
                let subnet = mask(v, &netmask);
                if previous.as_ref() == Some(&subnet) {
                    continue;
                }
                let entry = buckets.entry(subnet.clone()).or_insert_with(|| (0, vec![Vec::new(); n_leaves]));
                entry.0 += counts.of(d);
                // the sub-aggregations see the doc once (a doc counted
                // twice in a bucket, through non-adjacent equal subnets of
                // an IPv6 value under an IPv4 mask, is collected twice by
                // Elasticsearch's sub-aggregators: DIVERGENCES D-0080)
                if entry.1[i].last() != Some(&d) {
                    entry.1[i].push(d);
                }
                previous = Some(subnet);
            }
        }
    }
    let mut out = Vec::with_capacity(buckets.len());
    for (key, (count, docs)) in buckets {
        let subs = collect_level(reader, &docs, &spec.subs, &resolved.subs, types, super::Top::default())?;
        out.push((key, count, subs));
    }
    Ok(ShardAgg::IpPrefix(Box::new(ShardIpPrefix { buckets: out })))
}

/// InternalIpPrefix's reduce (buckets merged by key, min_doc_count on the
/// final reduce) and bucketToXContent
pub(super) fn reduce(spec: &AggSpec, p: &IpPrefixSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let mut merged: BTreeMap<&[u8], (u64, Vec<&[ShardAgg]>)> = BTreeMap::new();
    for a in aggs {
        let ShardAgg::IpPrefix(s) = a else { unreachable!("an ip_prefix result") };
        for (key, count, subs) in &s.buckets {
            let e = merged.entry(key.as_slice()).or_insert_with(|| (0, Vec::new()));
            e.0 += count;
            e.1.push(subs.as_slice());
        }
    }
    let ipv4_netmask = if p.is_ipv6 { None } else { Some(format_key(&netmask(p.prefix_length, false)?)) };
    let mut buckets = Vec::with_capacity(merged.len());
    for (key, (count, lists)) in merged {
        if (count as i64) < p.min_doc_count {
            continue;
        }
        let mut text = format_key(key);
        if p.append_prefix_length {
            text = format!("{text}/{}", p.prefix_length);
        }
        let mut fields = String::new();
        if !p.keyed {
            fields.push_str(&format!(r#""key":{},"#, string(&text)));
        }
        if let Some(m) = &ipv4_netmask {
            fields.push_str(&format!(r#""netmask":{},"#, string(m)));
        }
        fields.push_str(&format!(r#""doc_count":{count},"is_ipv6":{},"prefix_length":{}"#, p.is_ipv6, p.prefix_length));
        buckets.push(Bucket {
            name: None,
            key_text: text.clone(),
            key: BucketKey::Text(text),
            doc_count: count,
            fields,
            aggs: reduce_aggs(&spec.subs, &lists)?,
        });
    }
    // InternalIpPrefix.reduce: the buckets it keeps
    super::buckets::consume(buckets.len() as i64)?;
    Ok(Reduced {
        meta: None,
        name: spec.name.clone(),
        ty: IP_PREFIX,
        body: Body::Multi(Multi { class: "InternalIpPrefix", head: String::new(), tail: String::new(), keyed: p.keyed, histogram: None, buckets }),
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
    fn netmasks_and_masking() {
        assert_eq!(format_key(&netmask(13, false).unwrap()), "255.248.0.0");
        assert_eq!(format_key(&netmask(0, false).unwrap()), "0.0.0.0");
        assert_eq!(netmask(64, true).unwrap(), [[0xFF; 8], [0; 8]].concat());
        assert_eq!(
            netmask(44, false).err().unwrap().reason,
            "[prefix_length] must be in range [0, 32] while value is [44]"
        );
        let v6 = Addr::V6([0x20, 0x01, 0x0d, 0xb8, 0xa4, 0xf8, 0x11, 0x2a, 0, 0, 0, 0, 0, 0x12, 0, 1]).encode();
        // an IPv4 mask reads the low 32 bits
        assert_eq!(format_key(&mask(&v6, &netmask(16, false).unwrap())), "0.18.0.0");
        assert_eq!(format_key(&mask(&v6, &netmask(64, true).unwrap())), "2001:db8:a4f8:112a::");
    }

    #[test]
    fn parses_with_setter_checks() {
        let e = parse("p", &obj(r#"{"field":"ip","is_ipv6":true,"prefix_length":-1}"#)).err().unwrap();
        assert_eq!(e.caused_by[0].1, "[prefix_length] must be in range [0, 128] while value is [-1]");
        let e = parse("p", &obj(r#"{"field":"ip","min_doc_count":0}"#)).err().unwrap();
        assert_eq!(e.caused_by[0].1, "[min_doc_count] must be in range [1, 2147483647] while value is [0]");
        let (AggKind::IpPrefix(p), _) = parse("p", &obj(r#"{"field":"ip","prefix_length":24,"keyed":true}"#)).unwrap() else { panic!() };
        assert_eq!((p.prefix_length, p.keyed, p.is_ipv6), (24, true, false));
    }
}
