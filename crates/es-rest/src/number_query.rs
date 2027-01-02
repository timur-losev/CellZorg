// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/mapper/NumberFieldMapper.java
//     (NumberType: parse, termQuery, termsQuery, rangeQuery, hasDecimalPart, signum, objectToDouble,
//     objectToLong, doubleRangeQuery, longRangeQuery, isOutOfRange, validateFiniteValue, validateParsed,
//     encodeIndexTermOrNull; encodeIntIndexTerm, encodeLongIndexTerm; NumberFieldType termQuery,
//     termsQuery over index_terms)
//   server/src/main/java/org/elasticsearch/common/Numbers.java (toLong, newBigDecimal)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/ScaledFloatFieldMapper.java
//     (ScaledFloatFieldType: termQuery, termsQuery, rangeQuery over the scaled longs)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The term, terms and range queries of the numeric field types (byte,
// short, integer, long, half_float, float, double; scaled_float through
// the long queries of its scaled values) over their 1D points,
// as NumberFieldMapper.NumberType builds them. The query value is the Java
// object ES parsed from the body: an Integer, Long or BigInteger for an
// integral JSON number, a Double for any other number, a BytesRef for a
// string, a Boolean. Each type converts it with its own rules (a decimal
// part makes an integral term match nothing, a value beyond the type's
// range likewise; a range bound with a decimal part rounds towards the
// inside of the range; float bounds step to the neighbouring float when
// exclusive), and failures carry Java's messages, which print a string
// value as a BytesRef ("[61 62]") in some places and as text in others.
//
// A field without points (index: false) is queried through its doc values
// as each type does without them: SortedNumericDocValuesField's slow
// range query over the values its doc values hold (the sortable int of a
// float, the sortable short of a half_float, the sortable long of a
// double), and termsQuery becomes MappedFieldType.termsQuery, a
// disjunction of the term queries of the distinct values.
//
// JVM artifact: IndexOrDocValuesQuery (points or doc values, whichever is
// cheaper) is one query here, the point query, and so is the
// IndexSortSortedNumericDocValuesRangeQuery an index sorted on the field
// wraps around a range (a faster way to the same docs). An exact integer
// or long term keeps the one IntField and LongField.newExactQuery build
// on any index (index_sort_exact), which profiles and percolator
// analysis name.

use core_codec_lucene::half_float::{self, half_float_to_sortable_short};
use core_codec_lucene::numeric_points::{
    double_next_down, double_next_up, double_to_sortable_long, encode_double, encode_float, encode_int, encode_long,
    float_next_down, float_next_up, float_to_sortable_int,
};
use core_codec_lucene::search::Query;
use es_data::java_fmt::{
    bytes_ref_string, java_double, java_float, java_parse_double, java_parse_float, JavaDecimal, JavaNumberError,
};
use serde_json::Value;

use es_data::mapping::scaled_float::java_math_round;

use crate::dsl::DslError;

/// NumberFieldMapper.NumberType
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberType {
    Byte,
    Short,
    Integer,
    Long,
    HalfFloat,
    Float,
    Double,
    /// ScaledFloatFieldType (mapper-extras): the scaled values are longs
    /// (the bits of the scaling factor)
    ScaledFloat(u64),
}

impl NumberType {
    /// A scaled_float field's type with this scaling factor.
    pub fn scaled_float(scaling_factor: f64) -> NumberType {
        NumberType::ScaledFloat(scaling_factor.to_bits())
    }

    /// The type of a mapping `type` name.
    pub fn from_name(name: &str) -> Option<NumberType> {
        Some(match name {
            "byte" => NumberType::Byte,
            "short" => NumberType::Short,
            "integer" => NumberType::Integer,
            "long" => NumberType::Long,
            "half_float" => NumberType::HalfFloat,
            "float" => NumberType::Float,
            "double" => NumberType::Double,
            _ => return None,
        })
    }

    /// The whole-number types.
    pub fn is_integral(self) -> bool {
        matches!(self, NumberType::Byte | NumberType::Short | NumberType::Integer | NumberType::Long)
    }
}

/// A query value as the Java object ES holds it.
#[derive(Debug, Clone, Copy)]
enum JavaObject<'a> {
    Integer(i32),
    Long(i64),
    /// an integral JSON number beyond the long range
    BigInteger(u64),
    Double(f64),
    /// a string (BytesRef)
    Bytes(&'a str),
    Boolean(bool),
}

use JavaObject::*;

fn illegal_argument(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", reason: reason.into(), to_query_cause: None, caused_by: Vec::new(), exception: None }
}

fn number_format(reason: impl Into<String>) -> DslError {
    DslError { kind: "number_format_exception", reason: reason.into(), to_query_cause: None, caused_by: Vec::new(), exception: None }
}

pub(crate) fn java_number_error(e: JavaNumberError) -> DslError {
    match e {
        JavaNumberError::Format(m) => number_format(m),
        JavaNumberError::Unsupported(m) => crate::dsl::unsupported(format!("{m} is not supported yet")),
    }
}

/// The text of the Java object a query value becomes (a string's UTF-8,
/// else toString), as IpFieldType.parse reads it.
pub(crate) fn object_string(v: &Value) -> Result<String, DslError> {
    Ok(JavaObject::of(v)?.string_value())
}

impl<'a> JavaObject<'a> {
    /// The object Jackson and maybeConvertToBytesRef make of a value; a
    /// null, array or object is refused by the query's parser before this.
    fn of(v: &'a Value) -> Result<JavaObject<'a>, DslError> {
        Ok(match v {
            Value::Number(n) => match (n.as_i64(), n.as_u64()) {
                (Some(i), _) => i32::try_from(i).map_or(Long(i), Integer),
                (None, Some(u)) => BigInteger(u),
                _ => Double(n.as_f64().unwrap_or(f64::NAN)),
            },
            Value::String(s) => Bytes(s),
            Value::Bool(b) => Boolean(*b),
            other => return Err(crate::dsl::unsupported(format!("numeric query value [{other}] is not supported yet"))),
        })
    }

    /// Object.toString, as messages print the value ("Value [..]").
    fn display(&self) -> String {
        match self {
            Bytes(s) => bytes_ref_string(s),
            other => other.string_value(),
        }
    }

    /// The text a string conversion reads: a BytesRef's UTF-8, else
    /// toString.
    fn string_value(&self) -> String {
        match self {
            Integer(i) => i.to_string(),
            Long(l) => l.to_string(),
            BigInteger(u) => u.to_string(),
            Double(d) => java_double(*d),
            Bytes(s) => s.to_string(),
            Boolean(b) => b.to_string(),
        }
    }

    fn is_number(&self) -> bool {
        matches!(self, Integer(_) | Long(_) | BigInteger(_) | Double(_))
    }

    /// NumberType.objectToDouble
    fn to_double(&self) -> Result<f64, DslError> {
        match self {
            Integer(i) => Ok(*i as f64),
            Long(l) => Ok(*l as f64),
            BigInteger(u) => Ok(*u as f64),
            Double(d) => Ok(*d),
            other => java_parse_double(&other.string_value()).map_err(java_number_error),
        }
    }

    /// HalfFloat / Float parseToFloat: Number.floatValue, else
    /// Float.parseFloat of the text.
    fn to_float(&self) -> Result<f32, DslError> {
        match self {
            Integer(i) => Ok(*i as f32),
            Long(l) => Ok(*l as f32),
            BigInteger(u) => Ok(*u as f32),
            Double(d) => Ok(*d as f32),
            other => java_parse_float(&other.string_value()).map_err(java_number_error),
        }
    }

    /// NumberType.hasDecimalPart
    fn has_decimal_part(&self) -> Result<bool, DslError> {
        Ok(match self {
            Integer(_) | Long(_) => false,
            BigInteger(u) => (*u as f64) % 1.0 != 0.0,
            Double(d) => d % 1.0 != 0.0,
            Bytes(s) => java_parse_double(s).map_err(java_number_error)? % 1.0 != 0.0,
            Boolean(_) => false,
        })
    }

    /// NumberType.signum (Math.signum: 0 and NaN are their own sign)
    fn signum(&self) -> Result<f64, DslError> {
        let d = match self {
            other if other.is_number() => other.to_double()?,
            other => java_parse_double(&other.string_value()).map_err(java_number_error)?,
        };
        Ok(if d > 0.0 {
            1.0
        } else if d < 0.0 {
            -1.0
        } else {
            d
        })
    }

    /// NumberType.objectToLong(value, coerce = true)
    fn to_long(&self) -> Result<i64, DslError> {
        match self {
            Long(l) => return Ok(*l),
            Integer(i) => return Ok(*i as i64),
            _ => {}
        }
        let d = self.to_double()?;
        if d < i64::MIN as f64 || d > i64::MAX as f64 {
            return Err(illegal_argument(format!("Value [{}] is out of range for a long", self.display())));
        }
        numbers_to_long(&self.string_value())
    }

    /// INTEGER.parse(value, coerce = true)
    fn to_int(&self) -> Result<i32, DslError> {
        let d = self.to_double()?;
        if d < i32::MIN as f64 || d > i32::MAX as f64 {
            return Err(illegal_argument(format!("Value [{}] is out of range for an integer", self.display())));
        }
        Ok(match self {
            // Number.intValue
            Integer(i) => *i,
            Long(l) => *l as i32,
            BigInteger(u) => *u as i32,
            // (int) of a double: truncation
            _ => d as i32,
        })
    }

    /// LONG.isOutOfRange: beyond the long range as an exact decimal.
    fn long_out_of_range(&self) -> Result<bool, DslError> {
        if let Long(_) = self {
            return Ok(false);
        }
        let d = new_big_decimal(&self.string_value())?;
        Ok(d.cmp_integer(i64::MAX as i128).is_gt() || d.cmp_integer(i64::MIN as i128).is_lt())
    }
}

/// NumberType.parse(value, coerce = false) of the numeric range field
/// types (RangeType.parseValue): INTEGER, LONG, FLOAT and DOUBLE.
pub(crate) fn range_type_bound(ty: es_data::range::RangeType, v: &Value) -> Result<es_data::range::Bound, DslError> {
    use es_data::range::{Bound, RangeType};
    let o = JavaObject::of(v)?;
    let decimal = |d: f64| -> Result<(), DslError> {
        if d % 1.0 != 0.0 {
            return Err(illegal_argument(format!("Value [{}] has a decimal part", o.display())));
        }
        Ok(())
    };
    Ok(match ty {
        RangeType::Integer => {
            let d = o.to_double()?;
            if d < i32::MIN as f64 || d > i32::MAX as f64 {
                return Err(illegal_argument(format!("Value [{}] is out of range for an integer", o.display())));
            }
            decimal(d)?;
            Bound::Int(match o {
                // Number.intValue
                Integer(i) => i,
                Long(l) => l as i32,
                BigInteger(u) => u as i32,
                _ => d as i32,
            })
        }
        // objectToLong(value, false)
        RangeType::Long => Bound::Long(match o {
            Long(l) => l,
            Integer(i) => i64::from(i),
            _ => {
                let d = o.to_double()?;
                if d < i64::MIN as f64 || d > i64::MAX as f64 {
                    return Err(illegal_argument(format!("Value [{}] is out of range for a long", o.display())));
                }
                decimal(d)?;
                numbers_to_long(&o.string_value())?
            }
        }),
        RangeType::Float => {
            let f = o.to_float()?;
            if !f.is_finite() {
                return Err(illegal_argument(format!("[float] supports only finite values, but got [{}]", java_float(f))));
            }
            Bound::Float(f)
        }
        RangeType::Double => {
            let d = o.to_double()?;
            if !d.is_finite() {
                return Err(illegal_argument(format!("[double] supports only finite values, but got [{}]", java_double(d))));
            }
            Bound::Double(d)
        }
        RangeType::Date | RangeType::Ip => unreachable!("not a numeric range type"),
    })
}

/// Numbers.newBigDecimal: BigDecimal(String) of at most 1000 characters.
fn new_big_decimal(s: &str) -> Result<JavaDecimal, DslError> {
    if s.chars().count() > 1000 {
        return Err(illegal_argument(format!(
            "Numeric value length [{}] exceeds the maximum of [1000]",
            s.chars().count()
        )));
    }
    JavaDecimal::parse(s).map_err(number_format)
}

/// Numbers.toLong(stringValue, coerce = true): Long.parseLong, else the
/// decimal truncated, within the long range.
fn numbers_to_long(s: &str) -> Result<i64, DslError> {
    if let Ok(l) = s.parse::<i64>() {
        return Ok(l);
    }
    let out_of_range = || illegal_argument(format!("Value [{s}] is out of range for a long"));
    let d = match new_big_decimal(s) {
        Ok(d) => d,
        Err(e) if e.kind == "number_format_exception" => {
            return Err(illegal_argument(format!("For input string: \"{s}\"")));
        }
        Err(e) => return Err(e),
    };
    if d.cmp_integer(i64::MAX as i128 + 1).is_ge() || d.cmp_integer(i64::MIN as i128 - 1).is_le() {
        return Err(out_of_range());
    }
    d.truncated_long().ok_or_else(out_of_range)
}

fn int_point(field: &str, v: i32) -> Query {
    Query::IntRange { field: field.into(), lo: v, hi: v }
}

fn point_range(field: &str, lower: Vec<u8>, upper: Vec<u8>) -> Query {
    Query::PointRange { field: field.into(), lower, upper }
}

/// SortedNumericDocValuesField.newSlowRangeQuery
fn dv_range(field: &str, lo: i64, hi: i64) -> Query {
    Query::SortedNumericRange { field: field.into(), lo, hi }
}

/// The finite-value check of the float types' parse.
fn finite_float(ty: &str, f: f32, rounded: f32) -> Result<f32, DslError> {
    if rounded.is_finite() {
        Ok(f)
    } else {
        Err(illegal_argument(format!("[{ty}] supports only finite values, but got [{}]", java_float(f))))
    }
}

/// IntField and LongField.newExactQuery: the
/// IndexSortSortedNumericDocValuesRangeQuery around the exact query over
/// the points and doc values (an IndexOrDocValuesQuery, which the point
/// range stands for); any other query as it is.
pub(crate) fn index_sort_exact(field: &str, q: Query) -> Query {
    let (lo, hi) = match &q {
        Query::IntRange { lo, hi, .. } => (*lo as i64, *hi as i64),
        Query::LongRange { lo, hi, .. } => (*lo, *hi),
        _ => return q,
    };
    Query::IndexSortRange { field: field.into(), lo, hi, fallback: Box::new(q) }
}

/// NumberType.termQuery: over the points, or (`points` false) the doc
/// values.
pub fn term_query(ty: NumberType, field: &str, value: &Value, points: bool) -> Result<Query, DslError> {
    let v = JavaObject::of(value)?;
    match ty {
        NumberType::Byte | NumberType::Short => {
            let (min, max) = if ty == NumberType::Byte { (i8::MIN as f64, i8::MAX as f64) } else { (i16::MIN as f64, i16::MAX as f64) };
            let d = v.to_double()?;
            if d < min || d > max {
                return Ok(Query::MatchNone);
            }
            integer_term(field, v, points)
        }
        NumberType::Integer => integer_term(field, v, points),
        NumberType::Long => {
            if v.has_decimal_part()? || v.long_out_of_range()? {
                return Ok(Query::MatchNone);
            }
            let l = v.to_long()?;
            Ok(if points { Query::LongRange { field: field.into(), lo: l, hi: l } } else { dv_range(field, l, l) })
        }
        NumberType::HalfFloat => {
            let f = v.to_float()?;
            if !half_float::round_to_half_float(f).is_finite() {
                return Ok(Query::MatchNone);
            }
            if !points {
                let sv = half_float_to_sortable_short(f) as i64;
                return Ok(dv_range(field, sv, sv));
            }
            let point = half_float::encode_dimension(f).to_vec();
            Ok(point_range(field, point.clone(), point))
        }
        NumberType::Float => {
            let f = v.to_float()?;
            if !f.is_finite() {
                return Ok(Query::MatchNone);
            }
            if !points {
                let sv = float_to_sortable_int(f) as i64;
                return Ok(dv_range(field, sv, sv));
            }
            Ok(point_range(field, encode_float(f), encode_float(f)))
        }
        NumberType::Double => {
            let d = v.to_double()?;
            if !d.is_finite() {
                return Ok(Query::MatchNone);
            }
            if !points {
                let sv = double_to_sortable_long(d);
                return Ok(dv_range(field, sv, sv));
            }
            Ok(point_range(field, encode_double(d), encode_double(d)))
        }
        // ScaledFloatFieldType.termQuery: LONG.termQuery of the scaled value
        NumberType::ScaledFloat(bits) => {
            let scaled = java_math_round(scale(&v, f64::from_bits(bits))?);
            term_query(NumberType::Long, field, &Value::from(scaled), points)
        }
    }
}

/// ScaledFloatFieldType.scale: the value's double times the scaling factor
/// as BigDecimals of their printed forms.
fn scale(v: &JavaObject, factor: f64) -> Result<f64, DslError> {
    es_data::mapping::scaled_float::scale(v.to_double()?, factor).map_err(number_format)
}

/// INTEGER.termQuery
fn integer_term(field: &str, v: JavaObject, points: bool) -> Result<Query, DslError> {
    if v.has_decimal_part()? {
        return Ok(Query::MatchNone);
    }
    let d = v.to_double()?;
    if d < i32::MIN as f64 || d > i32::MAX as f64 {
        return Ok(Query::MatchNone);
    }
    let v = v.to_int()?;
    Ok(if points { int_point(field, v) } else { dv_range(field, v as i64, v as i64) })
}

/// encodeIntIndexTerm / encodeLongIndexTerm: NumericUtils
/// .intToSortableBytes / longToSortableBytes, whose unsigned byte order is
/// the numbers' order.
fn int_index_term(v: i32) -> Vec<u8> {
    ((v as u32) ^ 0x8000_0000).to_be_bytes().to_vec()
}

fn long_index_term(v: i64) -> Vec<u8> {
    ((v as u64) ^ 0x8000_0000_0000_0000).to_be_bytes().to_vec()
}

/// NumberType.encodeIndexTermOrNull of INTEGER and LONG (the types that
/// take index_terms): the term an index_terms field indexes the value as,
/// None when no value of the type equals it. An integer's Byte, Short,
/// Integer and Long values are taken as they are, any other through a
/// double; a long's other values through parse, since a double cannot hold
/// every long.
fn index_term(ty: NumberType, v: &JavaObject) -> Result<Option<Vec<u8>>, DslError> {
    Ok(match ty {
        NumberType::Integer => match *v {
            Integer(i) => Some(int_index_term(i)),
            Long(l) => i32::try_from(l).ok().map(int_index_term),
            _ => {
                let d = v.to_double()?;
                if d % 1.0 != 0.0 || d < i32::MIN as f64 || d > i32::MAX as f64 {
                    None
                } else {
                    Some(int_index_term(d as i32))
                }
            }
        },
        NumberType::Long => match *v {
            Integer(i) => Some(long_index_term(i as i64)),
            Long(l) => Some(long_index_term(l)),
            _ if v.has_decimal_part()? || v.long_out_of_range()? => None,
            _ => Some(long_index_term(v.to_long()?)),
        },
        // the mapping accepts index_terms on integer and long fields only
        other => unreachable!("index_terms on a {other:?} field"),
    })
}

/// NumberFieldType.termQuery of an index_terms field: a TermQuery of the
/// value's term, a MatchNoDocsQuery when no value of the type equals it.
pub fn index_terms_term_query(ty: NumberType, field: &str, value: &Value) -> Result<Query, DslError> {
    let v = JavaObject::of(value)?;
    Ok(match index_term(ty, &v)? {
        Some(term) => Query::Term { field: field.into(), term },
        None => Query::MatchNone,
    })
}

/// NumberFieldType.termsQuery of an index_terms field: a TermInSetQuery of
/// the values' terms (those no value of the type equals left out), a
/// MatchNoDocsQuery when none is left.
pub fn index_terms_terms_query(ty: NumberType, field: &str, values: &[Value]) -> Result<Query, DslError> {
    let mut terms = Vec::with_capacity(values.len());
    for value in values {
        if let Some(term) = index_term(ty, &JavaObject::of(value)?)? {
            terms.push(term);
        }
    }
    if terms.is_empty() {
        return Ok(Query::MatchNone);
    }
    terms.sort();
    terms.dedup();
    Ok(Query::TermSet { field: field.into(), terms })
}

/// INTEGER.rangeQuery and LONG.rangeQuery of an index_terms field: the
/// bounds the point range takes, as an inclusive TermRangeQuery of their
/// terms. (With doc values ES wraps it in an IndexOrDocValuesQuery with
/// the slow doc values range, which matches the same documents.)
pub fn index_terms_range_query(ty: NumberType, field: &str, from: Bound, to: Bound) -> Result<Query, DslError> {
    let range = |lower: Vec<u8>, upper: Vec<u8>| {
        crate::multi_term::term_range_query(field, crate::multi_term::Lookup::Terms, Some(&lower), Some(&upper), true, true)
    };
    Ok(match range_query(ty, field, from, to, true)? {
        Query::IntRange { lo, hi, .. } => range(int_index_term(lo), int_index_term(hi)),
        Query::LongRange { lo, hi, .. } => range(long_index_term(lo), long_index_term(hi)),
        other => other,
    })
}

/// MappedFieldType.termsQuery, which a field without points runs
/// (defaultTermsQuery): a constant-score disjunction of the doc-values
/// term query of each distinct value.
pub fn dv_terms_query(ty: NumberType, field: &str, values: &[Value]) -> Result<Query, DslError> {
    crate::dsl::default_terms_query(values, |v| term_query(ty, field, v, false))
}

/// NumberType.termsQuery (points: a PointInSetQuery)
pub fn terms_query(ty: NumberType, field: &str, values: &[Value]) -> Result<Query, DslError> {
    let objects = values.iter().map(JavaObject::of).collect::<Result<Vec<_>, _>>()?;
    let mut points = Vec::with_capacity(objects.len());
    match ty {
        NumberType::Byte | NumberType::Short | NumberType::Integer | NumberType::Long => {
            for v in &objects {
                if !v.has_decimal_part()? {
                    points.push(if ty == NumberType::Long { encode_long(v.to_long()?) } else { encode_int(v.to_int()?) });
                }
            }
            if points.is_empty() {
                // "All values have a decimal part"
                return Ok(Query::MatchNone);
            }
        }
        NumberType::HalfFloat => {
            for v in &objects {
                let f = v.to_float()?;
                finite_float("half_float", f, half_float::round_to_half_float(f))?;
                points.push(half_float::encode_dimension(f).to_vec());
            }
        }
        NumberType::Float => {
            for v in &objects {
                let f = v.to_float()?;
                finite_float("float", f, f)?;
                points.push(encode_float(f));
            }
        }
        NumberType::Double => {
            for v in &objects {
                let d = v.to_double()?;
                if !d.is_finite() {
                    return Err(illegal_argument(format!(
                        "[double] supports only finite values, but got [{}]",
                        java_double(d)
                    )));
                }
                points.push(encode_double(d));
            }
        }
        // ScaledFloatFieldType.termsQuery with points: LONG.termsQuery of
        // the scaled values
        NumberType::ScaledFloat(bits) => {
            for v in &objects {
                points.push(encode_long(java_math_round(scale(v, f64::from_bits(bits))?)));
            }
        }
    }
    Ok(Query::PointSet { field: field.into(), points })
}

/// A range bound: the value and whether it is inclusive.
pub type Bound<'v> = Option<(&'v Value, bool)>;

/// NumberType.rangeQuery: over the points, or (`points` false) the doc
/// values.
pub fn range_query(ty: NumberType, field: &str, from: Bound, to: Bound, points: bool) -> Result<Query, DslError> {
    let from = from.map(|(v, inclusive)| JavaObject::of(v).map(|o| (o, inclusive))).transpose()?;
    let to = to.map(|(v, inclusive)| JavaObject::of(v).map(|o| (o, inclusive))).transpose()?;
    match ty {
        // BYTE and SHORT delegate to INTEGER's range
        NumberType::Byte | NumberType::Short | NumberType::Integer => {
            let mut l = i32::MIN;
            let mut u = i32::MAX;
            if let Some((v, inclusive)) = from {
                l = v.to_int()?;
                let decimal = v.has_decimal_part()?;
                if (!decimal && !inclusive) || (decimal && v.signum()? > 0.0) {
                    if l == i32::MAX {
                        return Ok(Query::MatchNone);
                    }
                    l += 1;
                }
            }
            if let Some((v, inclusive)) = to {
                u = v.to_int()?;
                let decimal = v.has_decimal_part()?;
                if (!decimal && !inclusive) || (decimal && v.signum()? < 0.0) {
                    if u == i32::MIN {
                        return Ok(Query::MatchNone);
                    }
                    u -= 1;
                }
            }
            Ok(if points { Query::IntRange { field: field.into(), lo: l, hi: u } } else { dv_range(field, l as i64, u as i64) })
        }
        NumberType::Long => Ok(match long_bounds(from, to)? {
            None => Query::MatchNone,
            Some((l, u)) if points => Query::LongRange { field: field.into(), lo: l, hi: u },
            Some((l, u)) => dv_range(field, l, u),
        }),
        NumberType::HalfFloat => {
            let mut l = f32::NEG_INFINITY;
            let mut u = f32::INFINITY;
            if let Some((v, inclusive)) = from {
                l = v.to_float()?;
                if inclusive {
                    l = half_float::next_down(l);
                }
                l = half_float::next_up(l);
            }
            if let Some((v, inclusive)) = to {
                u = v.to_float()?;
                if inclusive {
                    u = half_float::next_up(u);
                }
                u = half_float::next_down(u);
            }
            if !points {
                return Ok(dv_range(field, half_float_to_sortable_short(l) as i64, half_float_to_sortable_short(u) as i64));
            }
            Ok(point_range(field, half_float::encode_dimension(l).to_vec(), half_float::encode_dimension(u).to_vec()))
        }
        NumberType::Float => {
            let mut l = f32::NEG_INFINITY;
            let mut u = f32::INFINITY;
            if let Some((v, inclusive)) = from {
                l = v.to_float()?;
                if inclusive {
                    l = float_next_down(l);
                }
                l = float_next_up(l);
            }
            if let Some((v, inclusive)) = to {
                u = v.to_float()?;
                if inclusive {
                    u = float_next_up(u);
                }
                u = float_next_down(u);
            }
            if !points {
                return Ok(dv_range(field, float_to_sortable_int(l) as i64, float_to_sortable_int(u) as i64));
            }
            Ok(point_range(field, encode_float(l), encode_float(u)))
        }
        NumberType::Double => {
            let (l, u) = double_bounds(from, to)?;
            if !points {
                return Ok(dv_range(field, double_to_sortable_long(l), double_to_sortable_long(u)));
            }
            Ok(point_range(field, encode_double(l), encode_double(u)))
        }
        // ScaledFloatFieldType.rangeQuery: each bound scaled, an exclusive
        // one stepped to the neighbouring double, then rounded inwards
        // (Math.ceil below, Math.floor above) to an inclusive long bound of
        // LONG.rangeQuery
        NumberType::ScaledFloat(bits) => {
            let factor = f64::from_bits(bits);
            let lo = match &from {
                Some((v, inclusive)) => {
                    let d = scale(v, factor)?;
                    let d = if *inclusive { d } else { double_next_up(d) };
                    Some(Value::from(java_math_round(d.ceil())))
                }
                None => None,
            };
            let hi = match &to {
                Some((v, inclusive)) => {
                    let d = scale(v, factor)?;
                    let d = if *inclusive { d } else { double_next_down(d) };
                    Some(Value::from(java_math_round(d.floor())))
                }
                None => None,
            };
            range_query(NumberType::Long, field, lo.as_ref().map(|v| (v, true)), hi.as_ref().map(|v| (v, true)), points)
        }
    }
}

/// NumberType.longRangeQuery's bounds: inclusive [l, u], None when the
/// range is empty (a bound past the type's end).
fn long_bounds(from: Option<(JavaObject, bool)>, to: Option<(JavaObject, bool)>) -> Result<Option<(i64, i64)>, DslError> {
    let mut l = i64::MIN;
    let mut u = i64::MAX;
    if let Some((v, inclusive)) = from {
        l = v.to_long()?;
        let decimal = v.has_decimal_part()?;
        if (!decimal && !inclusive) || (decimal && v.signum()? > 0.0) {
            if l == i64::MAX {
                return Ok(None);
            }
            l += 1;
        }
    }
    if let Some((v, inclusive)) = to {
        u = v.to_long()?;
        let decimal = v.has_decimal_part()?;
        if (!decimal && !inclusive) || (decimal && v.signum()? < 0.0) {
            if u == i64::MIN {
                return Ok(None);
            }
            u -= 1;
        }
    }
    Ok(Some((l, u)))
}

/// NumberType.doubleRangeQuery's bounds: inclusive [l, u].
fn double_bounds(from: Option<(JavaObject, bool)>, to: Option<(JavaObject, bool)>) -> Result<(f64, f64), DslError> {
    let mut l = f64::NEG_INFINITY;
    let mut u = f64::INFINITY;
    if let Some((v, inclusive)) = from {
        l = v.to_double()?;
        if !inclusive {
            l = double_next_up(l);
        }
    }
    if let Some((v, inclusive)) = to {
        u = v.to_double()?;
        if !inclusive {
            u = double_next_down(u);
        }
    }
    Ok((l, u))
}

/// longRangeQuery over request values: inclusive bounds, None for an
/// empty range.
pub(crate) fn long_range_bounds(from: Bound, to: Bound) -> Result<Option<(i64, i64)>, DslError> {
    let from = from.map(|(v, inclusive)| JavaObject::of(v).map(|o| (o, inclusive))).transpose()?;
    let to = to.map(|(v, inclusive)| JavaObject::of(v).map(|o| (o, inclusive))).transpose()?;
    long_bounds(from, to)
}

/// doubleRangeQuery over request values: inclusive bounds.
pub(crate) fn double_range_bounds(from: Bound, to: Bound) -> Result<(f64, f64), DslError> {
    let from = from.map(|(v, inclusive)| JavaObject::of(v).map(|o| (o, inclusive))).transpose()?;
    let to = to.map(|(v, inclusive)| JavaObject::of(v).map(|o| (o, inclusive))).transpose()?;
    double_bounds(from, to)
}

/// NumberType.objectToLong(value, true), after hasDecimalPart: None for
/// a value with a decimal part.
pub(crate) fn whole_long(v: &Value) -> Result<Option<i64>, DslError> {
    let o = JavaObject::of(v)?;
    if o.has_decimal_part()? {
        return Ok(None);
    }
    o.to_long().map(Some)
}

/// NumberType.objectToDouble
pub(crate) fn object_to_double(v: &Value) -> Result<f64, DslError> {
    JavaObject::of(v)?.to_double()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn err(r: Result<Query, DslError>) -> (String, String) {
        let e = r.unwrap_err();
        (e.kind.to_string(), e.reason)
    }

    #[test]
    fn integral_terms() {
        let t = |ty, v: Value| term_query(ty, "f", &v, true).unwrap();
        assert_eq!(t(NumberType::Integer, json!(1.5)), Query::MatchNone);
        assert_eq!(t(NumberType::Integer, json!("1.0")), int_point("f", 1));
        assert_eq!(t(NumberType::Byte, json!(200)), Query::MatchNone);
        assert_eq!(t(NumberType::Long, json!("9223372036854775808")), Query::MatchNone);
        assert_eq!(t(NumberType::Long, json!(1e10)), Query::LongRange { field: "f".into(), lo: 10_000_000_000, hi: 10_000_000_000 });
        assert_eq!(err(term_query(NumberType::Integer, "f", &json!("abc"), true)), ("number_format_exception".into(), "For input string: \"abc\"".into()));
        assert_eq!(err(term_query(NumberType::Integer, "f", &json!(true), true)), ("number_format_exception".into(), "For input string: \"true\"".into()));
        assert_eq!(
            err(term_query(NumberType::Long, "f", &json!(" 1"), true)),
            (
                "number_format_exception".into(),
                "Character   is neither a decimal digit number, decimal point, nor \"e\" notation exponential mark.".into()
            )
        );
    }

    #[test]
    fn integral_ranges() {
        let r = |ty, from: Option<(Value, bool)>, to: Option<(Value, bool)>| {
            range_query(ty, "f", from.as_ref().map(|(v, i)| (v, *i)), to.as_ref().map(|(v, i)| (v, *i)), true)
        };
        assert_eq!(r(NumberType::Integer, Some((json!(1.5), true)), Some((json!(-1.5), true))).unwrap(), Query::IntRange { field: "f".into(), lo: 2, hi: -2 });
        assert_eq!(r(NumberType::Integer, Some((json!(1), false)), None).unwrap(), Query::IntRange { field: "f".into(), lo: 2, hi: i32::MAX });
        assert_eq!(r(NumberType::Long, Some((json!(-1.5), true)), Some((json!(1.5), true))).unwrap(), Query::LongRange { field: "f".into(), lo: -1, hi: 1 });
        assert_eq!(
            err(r(NumberType::Byte, Some((json!("Infinity"), true)), None)),
            ("illegal_argument_exception".into(), "Value [[49 6e 66 69 6e 69 74 79]] is out of range for an integer".into())
        );
        assert_eq!(
            err(r(NumberType::Long, None, Some((json!(1e300), true)))),
            ("illegal_argument_exception".into(), "Value [1.0E300] is out of range for a long".into())
        );
        assert_eq!(r(NumberType::Integer, Some((json!(2147483647), false)), None).unwrap(), Query::MatchNone);
    }

    #[test]
    fn float_queries() {
        let one = encode_float(1.0);
        assert_eq!(term_query(NumberType::Float, "f", &json!("1"), true).unwrap(), point_range("f", one.clone(), one.clone()));
        let excl = range_query(NumberType::Float, "f", Some((&json!(1), false)), None, true).unwrap();
        assert_eq!(excl, point_range("f", encode_float(float_next_up(1.0)), encode_float(f32::INFINITY)));
        let incl = range_query(NumberType::Double, "f", Some((&json!(0.1), true)), Some((&json!(0.1), true)), true).unwrap();
        assert_eq!(incl, point_range("f", encode_double(0.1), encode_double(0.1)));
        assert_eq!(
            err(terms_query(NumberType::HalfFloat, "f", &[json!(70000), json!(1)])),
            ("illegal_argument_exception".into(), "[half_float] supports only finite values, but got [70000.0]".into())
        );
        assert_eq!(
            err(terms_query(NumberType::Double, "f", &[json!("Infinity")])),
            ("illegal_argument_exception".into(), "[double] supports only finite values, but got [Infinity]".into())
        );
        assert_eq!(terms_query(NumberType::Integer, "f", &[json!(1.5)]).unwrap(), Query::MatchNone);
        // without points: the slow doc values queries over the sortable values
        let dv = |lo, hi| Query::SortedNumericRange { field: "f".into(), lo, hi };
        assert_eq!(term_query(NumberType::Integer, "f", &json!(7), false).unwrap(), dv(7, 7));
        assert_eq!(term_query(NumberType::Integer, "f", &json!(7.5), false).unwrap(), Query::MatchNone);
        assert_eq!(term_query(NumberType::Long, "f", &json!(-3), false).unwrap(), dv(-3, -3));
        let half = half_float_to_sortable_short(1.5) as i64;
        assert_eq!(term_query(NumberType::HalfFloat, "f", &json!(1.5), false).unwrap(), dv(half, half));
        let f = float_to_sortable_int(0.25) as i64;
        assert_eq!(term_query(NumberType::Float, "f", &json!(0.25), false).unwrap(), dv(f, f));
        assert_eq!(
            range_query(NumberType::Integer, "f", Some((&json!(1), false)), Some((&json!(9.5), true)), false).unwrap(),
            dv(2, 9)
        );
        assert_eq!(
            range_query(NumberType::Double, "f", None, Some((&json!(2.0), true)), false).unwrap(),
            dv(double_to_sortable_long(f64::NEG_INFINITY), double_to_sortable_long(2.0))
        );
        // termsQuery: each distinct value's term query, in a constant-score disjunction
        let terms = dv_terms_query(NumberType::Long, "f", &[json!(1), json!(2.5), json!(1)]).unwrap();
        let should = vec![dv(1, 1), Query::MatchNone];
        assert_eq!(terms, Query::ConstantScore(Box::new(Query::Bool { must: vec![], should, must_not: vec![], filter: vec![], minimum_should_match: 0 })));
    }
}
