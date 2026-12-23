// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/mapper/IpFieldMapper.java
//     (IpFieldType: termQuery, termsQuery, rangeQuery, convertToDocValuesQuery, parse)
//   server/src/main/java/org/elasticsearch/lucene/queries/ScanningBinaryDocValuesQueries.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The term, terms and range queries of the `ip` field type. Each value is
// the Java object ES parsed from the body (a string as a BytesRef, read
// back as its text; a number or boolean through toString) and parsed as
// an IP string literal (InetAddresses.forString); a term holding "/" is a
// CIDR block (parseCidr) and matches the addresses of the block. The
// queries run over the 16-byte encoding InetAddressPoint indexes (IPv4 as
// ::ffff:a.b.c.d), as point range or set queries, or without points
// (index: false) as the slow range query over the field's SORTED_SET doc
// values (convertToDocValuesQuery); a terms query with a CIDR block, or
// without points, is MappedFieldType.termsQuery: a disjunction of the
// term queries of the distinct values. An exclusive range bound steps to
// the neighbouring address (InetAddressPoint.nextUp / nextDown); past the
// largest or below the smallest address the range is empty.
//
// JVM artifact: IndexOrDocValuesQuery (points or doc values, whichever is
// cheaper) is one query here, the point query. Not reachable here: the
// binary doc values of a high-cardinality field (`doc_values` with a
// `cardinality`), which only columnar index modes accept.

use core_codec_lucene::numeric_points::{inet_next_down, inet_next_up};
use core_codec_lucene::search::{DvMatcher, Query};
use es_data::inet;
use serde_json::Value;

use crate::dsl::{default_terms_query, DslError};
use crate::multi_term::Lookup;
use crate::number_query::object_string;

/// A range bound: the value and whether it is inclusive.
pub type Bound<'a> = Option<(&'a Value, bool)>;

fn illegal_argument(reason: String) -> DslError {
    DslError { kind: "illegal_argument_exception", reason, to_query_cause: None, caused_by: Vec::new(), exception: None }
}

/// IpFieldType.parse: the 16-byte encoding of a value's address.
pub(crate) fn parse(v: &Value) -> Result<[u8; 16], DslError> {
    inet::for_string(&object_string(v)?).map(inet::Addr::encode).map_err(illegal_argument)
}

/// InetAddressPoint.newRangeQuery over [lower, upper] on points, else
/// convertToDocValuesQuery: the slow range query over the doc values.
fn range(field: &str, lower: [u8; 16], upper: [u8; 16], lookup: Lookup) -> Query {
    let (lower, upper) = (lower.to_vec(), upper.to_vec());
    match lookup {
        Lookup::Terms => Query::PointRange { field: field.into(), lower, upper },
        // binary doc values: the scanning queries of BinaryDocValuesQueries
        Lookup::DocValues(split) => crate::multi_term::doc_values_query(field, DvMatcher::Range { lower, upper }, split),
    }
}

/// IpFieldType.termQuery: the address (newExactQuery), or the addresses
/// of a CIDR block (newPrefixQuery).
pub(crate) fn term_query(field: &str, value: &Value, lookup: Lookup) -> Result<Query, DslError> {
    let term = object_string(value)?;
    let (lower, upper) = if term.contains('/') {
        cidr_bounds(&term)?
    } else {
        let address = inet::for_string(&term).map_err(illegal_argument)?.encode();
        (address, address)
    };
    Ok(range(field, lower, upper, lookup))
}

/// The first and last addresses of a CIDR block, encoded.
pub(crate) fn cidr_bounds(term: &str) -> Result<([u8; 16], [u8; 16]), DslError> {
    let (first, last) = inet::ip_range_from_cidr(term)
        .map_err(|(kind, reason)| DslError { kind, reason, to_query_cause: None, caused_by: Vec::new(), exception: None })?;
    Ok((first.encode(), last.encode()))
}

/// IpFieldType.termsQuery: a point set query over the addresses; the
/// default disjunction of term queries without points or once a value
/// is a CIDR block (the values before it are parsed first, as the set
/// query reads them).
pub(crate) fn terms_query(field: &str, values: &[Value], lookup: Lookup) -> Result<Query, DslError> {
    if lookup != Lookup::Terms {
        return default_terms_query(values, |v| term_query(field, v, lookup));
    }
    let mut addresses = Vec::with_capacity(values.len());
    for v in values {
        if object_string(v)?.contains('/') {
            return default_terms_query(values, |v| term_query(field, v, lookup));
        }
        addresses.push(parse(v)?.to_vec());
    }
    Ok(Query::PointSet { field: field.into(), points: addresses })
}

/// IpFieldType.rangeQuery: the bounds parsed lower first, an exclusive one
/// stepped inwards; an open side is the smallest or largest address.
pub(crate) fn range_query(field: &str, from: Bound, to: Bound, lookup: Lookup) -> Result<Query, DslError> {
    Ok(match range_bounds(from, to)? {
        Some((lower, upper)) => range(field, lower, upper, lookup),
        None => Query::MatchNone,
    })
}

/// IpFieldType.rangeQuery's bounds: None where an exclusive bound leaves
/// nothing.
pub(crate) fn range_bounds(from: Bound, to: Bound) -> Result<Option<([u8; 16], [u8; 16])>, DslError> {
    let lower = match from {
        None => [0u8; 16],
        Some((v, inclusive)) => {
            let lower = parse(v)?;
            if inclusive {
                lower
            } else {
                match inet_next_up(&lower) {
                    Some(next) => next,
                    None => return Ok(None),
                }
            }
        }
    };
    let upper = match to {
        None => [0xffu8; 16],
        Some((v, inclusive)) => {
            let upper = parse(v)?;
            if inclusive {
                upper
            } else {
                match inet_next_down(&upper) {
                    Some(next) => next,
                    None => return Ok(None),
                }
            }
        }
    };
    Ok(Some((lower, upper)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn v4(a: [u8; 4]) -> Vec<u8> {
        inet::Addr::V4(a).encode().to_vec()
    }

    fn point(lower: Vec<u8>, upper: Vec<u8>) -> Query {
        Query::PointRange { field: "ip".into(), lower, upper }
    }

    #[test]
    fn terms_parse_addresses_and_blocks() {
        let one = v4([10, 1, 2, 3]);
        assert_eq!(term_query("ip", &json!("10.1.2.3"), Lookup::Terms).unwrap(), point(one.clone(), one.clone()));
        assert_eq!(term_query("ip", &json!("10.1.2.3/16"), Lookup::Terms).unwrap(), point(v4([10, 1, 0, 0]), v4([10, 1, 255, 255])));
        assert_eq!(
            term_query("ip", &json!("::ffff:10.1.2.3"), Lookup::DocValues(None)).unwrap(),
            Query::DocValues { field: "ip".into(), matcher: DvMatcher::Range { lower: one.clone(), upper: one } }
        );
        let e = term_query("ip", &json!(5), Lookup::Terms).unwrap_err();
        assert_eq!((e.kind, e.reason.as_str()), ("illegal_argument_exception", "'5' is not an IP string literal."));
        let e = term_query("ip", &json!("10.0.0.0/x"), Lookup::Terms).unwrap_err();
        assert_eq!((e.kind, e.reason.as_str()), ("number_format_exception", "For input string: \"x\""));
        assert_eq!(term_query("ip", &json!("1.2.3.4/33"), Lookup::Terms).unwrap_err().kind, "illegal_argument_exception");
    }

    #[test]
    fn terms_queries_fall_back_on_blocks() {
        let set = terms_query("ip", &[json!("10.0.0.1"), json!("::1")], Lookup::Terms).unwrap();
        assert!(matches!(set, Query::PointSet { ref points, .. } if points.len() == 2));
        let mixed = terms_query("ip", &[json!("10.0.0.1"), json!("10.0.0.0/8"), json!("10.0.0.1")], Lookup::Terms).unwrap();
        let Query::ConstantScore(inner) = mixed else { panic!("{mixed:?}") };
        assert!(matches!(*inner, Query::Bool { ref should, .. } if should.len() == 2));
        // a bad value before the block is parsed first
        assert_eq!(terms_query("ip", &[json!("x"), json!("10.0.0.0/8")], Lookup::Terms).unwrap_err().kind, "illegal_argument_exception");
        assert_eq!(terms_query("ip", &[], Lookup::DocValues(None)).unwrap(), Query::MatchNone);
    }

    #[test]
    fn exclusive_bounds_step_inwards() {
        let q = range_query("ip", Some((&json!("10.0.0.255"), false)), Some((&json!("10.0.1.0"), false)), Lookup::Terms).unwrap();
        assert_eq!(q, point(v4([10, 0, 1, 0]), v4([10, 0, 0, 255])));
        let max = json!("ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff");
        assert_eq!(range_query("ip", Some((&max, false)), Some((&json!("bad"), true)), Lookup::Terms).unwrap(), Query::MatchNone);
        assert_eq!(range_query("ip", None, Some((&json!("::"), false)), Lookup::Terms).unwrap(), Query::MatchNone);
        assert_eq!(range_query("ip", None, None, Lookup::Terms).unwrap(), point(vec![0; 16], vec![0xff; 16]));
        assert_eq!(range_query("ip", Some((&json!("bad"), true)), Some((&json!("worse"), true)), Lookup::Terms).unwrap_err().reason, "'bad' is not an IP string literal.");
    }
}
