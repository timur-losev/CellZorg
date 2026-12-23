// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/:
//   aggregations/bucket/terms/IncludeExclude.java
//   aggregations/bucket/terms/TermsAggregationBuilder.java (the include and exclude setters)
//   aggregations/bucket/terms/TermsAggregatorFactory.java (the suppliers' regex checks)
//   DocValueFormat.java (RAW.parseLong, DateTime.parseLong, IP.parseBytesRef)
// and libs/x-content/src/main/java/org/elasticsearch/xcontent/ObjectParser.java
//   (the field failures)
//
// The terms aggregation's `include` and `exclude`: a regular expression
// (Lucene's syntax, every flag), an array of values, or for `include` a
// partition of the terms by hash. A bytes source tests each term (the
// global ordinals mode marks the accepted ordinals of the same terms, the
// map mode tests each value it collects: both accept the same terms); a
// numeric source tests each long (a double as its sortable long bits).
//
// JVM artifacts replaced: SetBackedLongFilter's reused mutable Long (a
// HashSet<i64> here) and the LongBitSet of accepted global ordinals (each
// term's acceptance computed from the term). Contract kept: an empty value
// array accepts no term of a bytes source but every value of a numeric one,
// as SetBackedLongFilter builds no set for an empty array.

use std::collections::HashSet;

use core_codec_lucene::automaton::{self as ops, Automaton, AutomatonError, DEFAULT_DETERMINIZE_WORK_LIMIT};
use core_codec_lucene::bit_mixer::mix64;
use core_codec_lucene::regexp::{self, RegExp};
use core_codec_lucene::string_helper::murmurhash3_x86_32;
use es_data::date::Resolution;
use es_data::java_fmt::{java_parse_double, JavaNumberError};
use serde_json::Value;

use super::histogram::{setter_failure, type_failure};
use super::{double_to_sortable_long, field_failure, int_value, unsupported, Format, KeyFormat};
use crate::dsl::DslError;

/// IncludeExclude.HASH_PARTITIONING_SEED
const HASH_PARTITIONING_SEED: i32 = 31;

/// An element of an include or exclude array, as XContentParser.text
/// gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Text {
    /// a string, an integer or a boolean, as written
    Exact(String),
    /// a number with a fraction or an exponent: Jackson gives the text as
    /// written, which the parsed JSON no longer holds (this is its
    /// shortest form, the same number)
    Fraction(String),
}

impl Text {
    fn as_str(&self) -> &str {
        match self {
            Text::Exact(s) | Text::Fraction(s) => s,
        }
    }
}

/// IncludeExclude as the builder's setters leave it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IncludeExclude {
    include: Option<String>,
    exclude: Option<String>,
    include_values: Option<Vec<Text>>,
    exclude_values: Option<Vec<Text>>,
    /// (zero-based partition, number of partitions)
    partition: Option<(i32, i32)>,
}

/// The include setter: IncludeExclude.merge(the parsed include, the
/// builder's current value).
pub(super) fn set_include(current: Option<IncludeExclude>, v: &Value) -> Result<IncludeExclude, DslError> {
    let include = parse_include(v)?;
    merge(Some(include), current, "include")
}

/// The exclude setter: IncludeExclude.merge(the builder's current value,
/// the parsed exclude).
pub(super) fn set_exclude(current: Option<IncludeExclude>, v: &Value) -> Result<IncludeExclude, DslError> {
    let exclude = parse_exclude(v)?;
    merge(current, Some(exclude), "exclude")
}

/// IncludeExclude.merge: the include side of one and the exclude side of
/// the other; a partition takes no exclude.
fn merge(include: Option<IncludeExclude>, exclude: Option<IncludeExclude>, field: &str) -> Result<IncludeExclude, DslError> {
    match (include, exclude) {
        (None, Some(e)) => Ok(e),
        (Some(i), None) => Ok(i),
        (Some(i), Some(e)) => {
            if i.partition.is_some() {
                return Err(setter_failure("terms", field, "Cannot specify any excludes when using a partition-based include"));
            }
            Ok(IncludeExclude {
                include: i.include,
                exclude: e.exclude,
                include_values: i.include_values,
                exclude_values: e.exclude_values,
                partition: None,
            })
        }
        (None, None) => unreachable!("a parsed side"),
    }
}

/// IncludeExclude.parseInclude behind ObjectParser's
/// OBJECT_ARRAY_OR_STRING check.
fn parse_include(v: &Value) -> Result<IncludeExclude, DslError> {
    match v {
        Value::String(s) => {
            regexp_of("include", s)?;
            Ok(IncludeExclude { include: Some(s.clone()), ..Default::default() })
        }
        Value::Array(a) => Ok(IncludeExclude { include_values: Some(array_values("include", a)?), ..Default::default() }),
        Value::Object(o) => {
            let (mut partition, mut num_partitions) = (None, None);
            for (k, v) in o {
                match k.as_str() {
                    "num_partitions" => num_partitions = Some(int_value("terms", "include", v)?),
                    "partition" => partition = Some(int_value("terms", "include", v)?),
                    other => {
                        return Err(field_failure(
                            "terms",
                            "include",
                            vec![("parse_exception", format!("Unknown parameter in Include/Exclude clause: {other}"))],
                        ))
                    }
                }
            }
            let partition = partition
                .ok_or_else(|| setter_failure("terms", "include", "Missing [partition] parameter for partition-based include"))?;
            let num_partitions = num_partitions.ok_or_else(|| {
                setter_failure("terms", "include", "Missing [num_partitions] parameter for partition-based include")
            })?;
            if partition < 0 || partition >= num_partitions {
                return Err(setter_failure(
                    "terms",
                    "include",
                    format!("Partition must be >=0 and < numPartition which is {num_partitions}"),
                ));
            }
            Ok(IncludeExclude { partition: Some((partition, num_partitions)), ..Default::default() })
        }
        other => Err(type_failure("terms", "include", other)),
    }
}

/// IncludeExclude.parseExclude behind ObjectParser's STRING_ARRAY check.
fn parse_exclude(v: &Value) -> Result<IncludeExclude, DslError> {
    match v {
        Value::String(s) => {
            regexp_of("exclude", s)?;
            Ok(IncludeExclude { exclude: Some(s.clone()), ..Default::default() })
        }
        Value::Array(a) => Ok(IncludeExclude { exclude_values: Some(array_values("exclude", a)?), ..Default::default() }),
        other => Err(type_failure("terms", "exclude", other)),
    }
}

/// new RegExp(s, RegExp.ALL | RegExp.DEPRECATED_COMPLEMENT): its parse
/// failure under the field failure.
fn regexp_of(field: &str, s: &str) -> Result<RegExp, DslError> {
    RegExp::parse(s, regexp::ALL | regexp::DEPRECATED_COMPLEMENT, 0).map_err(|e| match e {
        AutomatonError::Unsupported(m) => unsupported(m),
        e => field_failure("terms", field, vec![(e.java_type(), e.message())]),
    })
}

/// IncludeExclude.parseArrayToSet: each element's text; an element that
/// is not a value (an object, an array, null) refused.
fn array_values(field: &str, a: &[Value]) -> Result<Vec<Text>, DslError> {
    a.iter()
        .map(|v| match v {
            Value::String(s) => Ok(Text::Exact(s.clone())),
            Value::Bool(b) => Ok(Text::Exact(b.to_string())),
            Value::Number(n) if n.is_i64() || n.is_u64() => Ok(Text::Exact(n.to_string())),
            Value::Number(n) => Ok(Text::Fraction(n.to_string())),
            _ => Err(field_failure(
                "terms",
                field,
                vec![("parse_exception", "Array elements in include/exclude clauses should be string values".into())],
            )),
        })
        .collect()
}

fn automaton_error(e: AutomatonError) -> DslError {
    match e {
        AutomatonError::Unsupported(m) => unsupported(m),
        e => DslError { kind: e.java_type(), reason: e.message(), to_query_cause: None, caused_by: Vec::new(), exception: None },
    }
}

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", reason: reason.into(), to_query_cause: None, caused_by: Vec::new(), exception: None }
}

/// How a bytes source's terms are tested (StringFilter and
/// OrdinalsFilter, which accept the same terms).
pub(super) enum BytesFilter {
    Partition { partition: i32, num_partitions: i32 },
    Set {
        valids: Option<HashSet<Vec<u8>>>,
        automaton: Option<Automaton>,
        invalids: Option<HashSet<Vec<u8>>>,
    },
}

impl BytesFilter {
    pub(super) fn accept(&self, term: &[u8]) -> bool {
        match self {
            BytesFilter::Partition { partition, num_partitions } => {
                murmurhash3_x86_32(term, HASH_PARTITIONING_SEED).rem_euclid(*num_partitions) == *partition
            }
            BytesFilter::Set { valids, automaton, invalids } => {
                valids.as_ref().is_none_or(|v| v.contains(term))
                    && automaton.as_ref().is_none_or(|a| a.accepts_term(term, false))
                    && invalids.as_ref().is_none_or(|v| !v.contains(term))
            }
        }
    }
}

/// How a numeric source's values are tested (LongFilter).
pub(super) enum LongFilter {
    Partition { partition: i32, num_partitions: i32 },
    Set { valids: Option<HashSet<i64>>, invalids: Option<HashSet<i64>> },
}

impl LongFilter {
    pub(super) fn accept(&self, value: i64) -> bool {
        match self {
            // PartitionedLongFilter: the value's hash spreads the values
            LongFilter::Partition { partition, num_partitions } => {
                mix64(value).rem_euclid(*num_partitions as i64) == *partition as i64
            }
            LongFilter::Set { valids, invalids } => {
                valids.as_ref().is_none_or(|v| v.contains(&value)) && invalids.as_ref().is_none_or(|v| !v.contains(&value))
            }
        }
    }
}

/// The bytes supplier of TermsAggregatorFactory (a regular expression
/// only over the RAW format), then convertToOrdinalsFilter /
/// convertToStringFilter: the values parsed by the format
/// (parseForDocValues), the include automaton (any string without one)
/// minus the exclude automaton, determinized.
pub(super) fn bytes_filter(ie: &IncludeExclude, name: &str, format: KeyFormat) -> Result<BytesFilter, DslError> {
    if ie.include.is_some() || ie.exclude.is_some() {
        if format != KeyFormat::Raw {
            return Err(iae(format!(
                "Aggregation [{name}] cannot support regular expression style include/exclude settings as they can only be \
                 applied to string fields. Use an array of values for include/exclude clauses"
            )));
        }
    }
    if let Some((partition, num_partitions)) = ie.partition {
        return Ok(BytesFilter::Partition { partition, num_partitions });
    }
    let automaton = match (&ie.include, &ie.exclude) {
        (None, None) => None,
        (include, exclude) => {
            let a = match include {
                Some(s) => regexp_of("include", s)?.to_automaton().map_err(automaton_error)?,
                None => ops::make_any_string(),
            };
            let a = match exclude {
                Some(s) => {
                    let e = regexp_of("exclude", s)?.to_automaton().map_err(automaton_error)?;
                    ops::minus(a, e, DEFAULT_DETERMINIZE_WORK_LIMIT).map_err(automaton_error)?
                }
                None => a,
            };
            Some(ops::determinize(a, DEFAULT_DETERMINIZE_WORK_LIMIT).map_err(automaton_error)?)
        }
    };
    let parse = |values: &Option<Vec<Text>>| -> Result<Option<HashSet<Vec<u8>>>, DslError> {
        values.as_ref().map(|vs| vs.iter().map(|t| term_bytes(format, t)).collect()).transpose()
    };
    Ok(BytesFilter::Set { valids: parse(&ie.include_values)?, automaton, invalids: parse(&ie.exclude_values)? })
}

/// DocValueFormat.parseBytesRef of a value: RAW its UTF-8 bytes, IP the
/// address's 16-byte encoding.
fn term_bytes(format: KeyFormat, t: &Text) -> Result<Vec<u8>, DslError> {
    match (format, t) {
        (_, Text::Fraction(s)) => Err(unsupported(format!(
            "an include/exclude value [{s}] given as a JSON number with a fraction or an exponent is not supported yet \
             on a string field"
        ))),
        (KeyFormat::Raw, Text::Exact(s)) => Ok(s.as_bytes().to_vec()),
        (KeyFormat::Ip, Text::Exact(s)) => es_data::inet::encode_as_ipv6(s).map(|b| b.to_vec()).map_err(iae),
        (_, Text::Exact(s)) => Err(unsupported(format!("an include/exclude value [{s}] on this field is not supported yet"))),
    }
}

/// The numeric supplier of TermsAggregatorFactory (no regular
/// expression), then convertToLongFilter / convertToDoubleFilter: each
/// value parsed by `parse` (the long the aggregator collects).
pub(super) fn long_filter(
    ie: &IncludeExclude,
    name: &str,
    parse: impl Fn(&str) -> Result<i64, DslError>,
) -> Result<LongFilter, DslError> {
    if ie.include.is_some() || ie.exclude.is_some() {
        return Err(iae(format!(
            "Aggregation [{name}] cannot support regular expression style include/exclude settings as they can only be \
             applied to string fields. Use an array of numeric values for include/exclude clauses used to filter numeric \
             fields"
        )));
    }
    if let Some((partition, num_partitions)) = ie.partition {
        return Ok(LongFilter::Partition { partition, num_partitions });
    }
    // SetBackedLongFilter: no set for an empty array
    let set = |values: &Option<Vec<Text>>| -> Result<Option<HashSet<i64>>, DslError> {
        match values {
            Some(vs) if !vs.is_empty() => Ok(Some(vs.iter().map(|t| parse(t.as_str())).collect::<Result<_, _>>()?)),
            _ => Ok(None),
        }
    };
    Ok(LongFilter::Set { valids: set(&ie.include_values)?, invalids: set(&ie.exclude_values)? })
}

/// DocValueFormat.parseLong(value, false, null) of a long, boolean or date
/// source: RAW Long.parseLong, else Double.parseDouble floored; BOOLEAN
/// true or false; a date the field's
/// date math parser in milliseconds (a date_nanos field's too: the
/// aggregation's format has the resolution of the milliseconds it
/// collects), "now" not served (Elasticsearch gives it no clock).
pub(super) fn long_value(format: Format, text: &str) -> Result<i64, DslError> {
    match format {
        Format::Date(f) => crate::dsl::parse_date_in(f, text, false, Resolution::Milliseconds, None),
        Format::Boolean => match text {
            "false" => Ok(0),
            "true" => Ok(1),
            _ => Err(iae(format!(
                "Cannot parse boolean [{}], expected either [true] or [false]",
                es_data::inet::truncate_for_error(text)
            ))),
        },
        // DocValueFormat.Decimal.parseLong: DecimalFormat.parse of a plain
        // decimal number, floored, Math.round (saturating)
        Format::Decimal(f) => match f.parse_plain(text) {
            Some(d) => Ok(d.floor() as i64),
            None => Err(super::unsupported(format!(
                "an include/exclude value [{text}] with a numeric [format] (DecimalFormat.parse) other than a plain decimal number is not supported yet"
            ))),
        },
        Format::Raw => {
            if let Some(v) = crate::rest::java_parse_long(text) {
                return Ok(v);
            }
            // Math.round(Math.floor(d)): NaN 0, saturating
            Ok(double_value_of(text)?.floor() as i64)
        }
    }
}

/// convertToDoubleFilter's Double.parseDouble, as the sortable long the
/// aggregator collects.
pub(super) fn double_value(text: &str) -> Result<i64, DslError> {
    Ok(double_to_sortable_long(double_value_of(text)?))
}

fn double_value_of(text: &str) -> Result<f64, DslError> {
    java_parse_double(text).map_err(|e| match e {
        JavaNumberError::Format(m) => {
            DslError { kind: "number_format_exception", reason: m, to_query_cause: None, caused_by: Vec::new(), exception: None }
        }
        JavaNumberError::Unsupported(m) => unsupported(format!("an include/exclude value given as a {m} is not supported yet")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn partition_and_exclude_do_not_merge() {
        let inc = set_include(None, &json!({"partition": 0, "num_partitions": 2})).unwrap();
        let e = set_exclude(Some(inc), &json!(["a"])).unwrap_err();
        assert_eq!(e.caused_by[0].1, "Cannot specify any excludes when using a partition-based include");
        let exc = set_exclude(None, &json!("a.*")).unwrap();
        let e = set_include(Some(exc), &json!({"partition": 1, "num_partitions": 2})).unwrap_err();
        assert_eq!(e.reason, "[terms] failed to parse field [include]");
        let e = set_include(None, &json!({"partition": 2, "num_partitions": 2})).unwrap_err();
        assert_eq!(e.caused_by[0].1, "Partition must be >=0 and < numPartition which is 2");
    }

    #[test]
    fn regex_minus_values() {
        let ie = set_include(None, &json!("a.*")).unwrap();
        let ie = set_exclude(Some(ie), &json!("ab")).unwrap();
        let f = bytes_filter(&ie, "t", KeyFormat::Raw).unwrap();
        assert!(f.accept(b"a") && f.accept(b"abc") && !f.accept(b"ab") && !f.accept(b"b"));
        assert!(bytes_filter(&ie, "t", KeyFormat::Ip).is_err());
        assert!(long_filter(&ie, "t", |_| Ok(0)).is_err());
    }

    #[test]
    fn empty_arrays() {
        let ie = set_include(None, &json!([])).unwrap();
        assert!(!bytes_filter(&ie, "t", KeyFormat::Raw).unwrap().accept(b"x"));
        assert!(long_filter(&ie, "t", |_| Ok(0)).unwrap().accept(7));
    }

    #[test]
    fn raw_long_values() {
        assert_eq!(long_value(Format::Raw, "12").unwrap(), 12);
        assert_eq!(long_value(Format::Raw, "-1.5").unwrap(), -2);
        assert_eq!(long_value(Format::Raw, "abc").unwrap_err().kind, "number_format_exception");
    }
}
