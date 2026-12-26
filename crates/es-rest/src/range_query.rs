// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/mapper/RangeType.java
//     (parseValue, rangeQuery, createRangeQuery, createQuery, DATE.rangeQuery)
//   server/src/main/java/org/elasticsearch/index/mapper/RangeFieldMapper.java
//     (RangeFieldType: termQuery, rangeQuery)
//   server/src/main/java/org/elasticsearch/index/query/RangeQueryBuilder.java (relation)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The queries of the range field types (integer_range, long_range,
// float_range, double_range, date_range, ip_range): a range query is a
// RangeFieldQuery of the request's [from, to] in the relation it names
// (intersects by default, within or contains) with the ranges of the
// documents; a term query is the intersects query of [value, value]; a
// terms query the disjunction of those. An open end is the type's
// minimum or maximum; an exclusive end steps in by one (RangeType.nextUp
// and nextDown), a range left empty matching nothing. A date bound is
// read with the query's format, else the field's, rounding up an
// exclusive lower and an inclusive upper bound.
//
// JVM artifact: IndexOrDocValuesQuery (points or the binary doc values,
// whichever is cheaper) is one query here, the point query.

use core_codec_lucene::range_field::{self as rf, RangeRelation};
use core_codec_lucene::search::Query;
use es_data::java_time::TimeZone;
use es_data::range::{Bound, RangeType};
use serde_json::Value;

use crate::dsl::{err, to_query_failure, unsupported, DslError};

/// RangeQueryBuilder.relation: ShapeRelation.getRelationByName (case
/// ignored), INTERSECTS, CONTAINS or WITHIN.
pub(crate) fn parse_relation(v: &Value) -> Result<RangeRelation, DslError> {
    let text = match v {
        Value::String(s) => s.clone(),
        Value::Number(_) | Value::Bool(_) => v.to_string(),
        // parser.text() refuses a null (DIVERGENCES D-0001: no position)
        Value::Null => return Err(err("illegal_argument_exception", "Expected text but found VALUE_NULL")),
        _ => return Err(unsupported("[range] a [relation] that is not a string is not supported yet")),
    };
    match text.to_lowercase().as_str() {
        "intersects" => Ok(RangeRelation::Intersects),
        "contains" => Ok(RangeRelation::Contains),
        "within" => Ok(RangeRelation::Within),
        "disjoint" => Err(err("illegal_argument_exception", format!("[range] query does not support relation [{text}]"))),
        _ => Err(err("illegal_argument_exception", format!("{text} is not a valid relation"))),
    }
}

/// A range query's bound: the value (None: open) and whether it is
/// included.
pub(crate) type RangeEnd<'v> = (Option<&'v Value>, bool);

/// RangeFieldType.rangeQuery: failIfNotIndexed, then RangeType.rangeQuery
/// (each failure as SearchExecutionContext.toQuery wraps it).
pub(crate) fn range_query(
    field: &str,
    ty: RangeType,
    indexed: bool,
    formatter: &es_data::date::DateFormatter,
    from: RangeEnd,
    to: RangeEnd,
    relation: RangeRelation,
    zone: TimeZone,
) -> Result<Query, DslError> {
    // SearchExecutionContext.toQuery wraps whatever the field type threw,
    // a date's parse_exception included
    build(field, ty, indexed, formatter, from, to, relation, zone).map_err(|e| match e.kind {
        "parse_exception" => DslError { to_query_cause: Some(e.kind), ..crate::multi_term::failed(e.reason) },
        _ => to_query_failure(e),
    })
}

/// RangeFieldType.termQuery: rangeQuery(value, value, true, true,
/// INTERSECTS)
pub(crate) fn term_query(
    field: &str,
    ty: RangeType,
    indexed: bool,
    formatter: &es_data::date::DateFormatter,
    value: &Value,
) -> Result<Query, DslError> {
    range_query(field, ty, indexed, formatter, (Some(value), true), (Some(value), true), RangeRelation::Intersects, TimeZone::UTC)
}

fn build(
    field: &str,
    ty: RangeType,
    indexed: bool,
    formatter: &es_data::date::DateFormatter,
    from: RangeEnd,
    to: RangeEnd,
    relation: RangeRelation,
    zone: TimeZone,
) -> Result<Query, DslError> {
    if !indexed {
        return Err(err("illegal_argument_exception", format!("Cannot search on field [{field}] since it is not indexed.")));
    }
    let (lower, include_lower) = from;
    let (upper, include_upper) = to;
    let lower = match lower {
        None => ty.min_value(),
        // DATE.rangeQuery: "gt" rounds the lower bound up
        Some(v) => parse_value(ty, v, formatter, !include_lower, zone)?,
    };
    let upper = match upper {
        None => ty.max_value(),
        // "lte" rounds the upper bound up
        Some(v) => parse_value(ty, v, formatter, include_upper, zone)?,
    };
    create_query(field, ty, lower, upper, include_lower, include_upper, relation)
}

/// RangeType.parseValue(value, coerce = false, parser): NumberType.parse,
/// a date through the date math parser (DATE.rangeQuery's own parse),
/// InetAddresses.forString of an address's text.
fn parse_value(ty: RangeType, v: &Value, formatter: &es_data::date::DateFormatter, round_up: bool, zone: TimeZone) -> Result<Bound, DslError> {
    match ty {
        RangeType::Date => {
            // lowerTerm.toString(): a number as Jackson made it
            let text = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => match (n.as_i64(), n.as_u64()) {
                    (Some(i), _) => i.to_string(),
                    (None, Some(u)) => u.to_string(),
                    _ => es_data::java_fmt::java_double(n.as_f64().unwrap_or(0.0)),
                },
                Value::Bool(b) => b.to_string(),
                other => return Err(unsupported(format!("a [date_range] query value [{other}] is not supported yet"))),
            };
            let ms = crate::dsl::parse_date_in_zone(formatter, &text, round_up, es_data::date::Resolution::Milliseconds, zone, None)?;
            Ok(Bound::Long(ms))
        }
        RangeType::Ip => {
            let text = crate::number_query::object_string(v)?;
            let addr = es_data::inet::for_string(&text).map_err(|m| err("illegal_argument_exception", m))?;
            Ok(Bound::Ip(addr.encode()))
        }
        _ => crate::number_query::range_type_bound(ty, v),
    }
}

/// RangeType.createRangeQuery / createQuery: bounds in the wrong order
/// fail; exclusive bounds step in; an empty range matches nothing.
fn create_query(
    field: &str,
    ty: RangeType,
    from: Bound,
    to: Bound,
    include_from: bool,
    include_to: bool,
    relation: RangeRelation,
) -> Result<Query, DslError> {
    if from.compare(&to).is_gt() {
        return Err(err(
            "illegal_argument_exception",
            format!("Range query `from` value ({}) is greater than `to` value ({})", from.java_string(), to.java_string()),
        ));
    }
    let step = |r: Result<Bound, es_data::range::BoundError>| r.map_err(|(t, m)| err(t, m));
    let from = if include_from { from } else { step(ty.next_up(from))? };
    let to = if include_to { to } else { step(ty.next_down(to))? };
    if from.compare(&to).is_gt() {
        return Ok(Query::MatchNone);
    }
    // LongRange / IntRange / FloatRange / DoubleRange / InetAddressRange
    // .new{Intersects,Within,Contains}Query: the query's packed range
    let encoded = match (from, to) {
        (Bound::Int(a), Bound::Int(b)) => rf::encode_int_range(a, b),
        (Bound::Long(a), Bound::Long(b)) => rf::encode_long_range(a, b),
        (Bound::Float(a), Bound::Float(b)) => rf::encode_float_range(a, b, es_data::java_fmt::java_float),
        (Bound::Double(a), Bound::Double(b)) => rf::encode_double_range(a, b, es_data::java_fmt::java_double),
        (Bound::Ip(a), Bound::Ip(b)) => rf::encode_inet_range(&a, &b),
        _ => unreachable!("bounds of one type"),
    }
    .map_err(|m| err("illegal_argument_exception", m))?;
    Ok(Query::RangeField { field: field.into(), range: encoded, relation })
}
