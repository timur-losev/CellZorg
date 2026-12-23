// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/:
//   aggregations/support/ValuesSourceAggregationBuilder.java (missing)
//   aggregations/support/CoreValuesSourceType.java (replaceMissing)
//   aggregations/support/MissingValues.java (replaceMissing of numeric sources)
//   DocValueFormat.java (parseDouble, parseBytesRef)
//
// A values source's `missing` value: the value a document without values
// reads instead. The builder keeps the parsed JSON value as it is
// (XContentParser.objectText: a string, an Integer, a Long, a BigInteger,
// a Double or a Boolean); each values source type converts it when its
// config is built: a bytes source through its format's parseBytesRef of
// the value's toString, a numeric one the number itself or a string
// through its format's parseDouble. A numeric missing value with a
// fraction turns the source floating point.

use serde_json::Value;

use super::histogram::{setter_failure, type_failure};
use super::{unsupported, Format, KeyFormat};
use crate::dsl::DslError;
use crate::json::java_double;

/// The missing setter behind ObjectParser's VALUE check: any value but
/// null, kept as given.
pub(super) fn parse(ty: &str, name: &str, v: &Value) -> Result<Value, DslError> {
    match v {
        Value::Null => Err(setter_failure(ty, "missing", format!("[missing] must not be null: [{name}]"))),
        Value::Object(_) | Value::Array(_) => Err(type_failure(ty, "missing", v)),
        _ => Ok(v.clone()),
    }
}

/// Object.toString of the parsed value.
pub(super) fn java_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) if n.is_i64() || n.is_u64() => n.to_string(),
        Value::Number(n) => java_double(n.as_f64().expect("a JSON number")),
        _ => unreachable!("parse keeps values only"),
    }
}

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", reason: reason.into(), to_query_cause: None, caused_by: Vec::new(), exception: None }
}

/// KEYWORD.replaceMissing: the format's parseBytesRef of the value's text
/// (RAW its UTF-8 bytes, IP the address's 16-byte encoding).
pub(super) fn bytes(v: &Value, format: KeyFormat) -> Result<Vec<u8>, DslError> {
    let text = java_text(v);
    match format {
        KeyFormat::Raw => Ok(text.into_bytes()),
        KeyFormat::Ip => es_data::inet::encode_as_ipv6(&text).map(|b| b.to_vec()).map_err(iae),
        KeyFormat::Tsid | KeyFormat::RoutingHash => {
            Err(unsupported(format!("a [missing] value [{text}] on this field is not supported yet")))
        }
    }
}

/// The Number a numeric source reads for a document without values: its
/// longValue and doubleValue.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Number {
    pub long: i64,
    pub double: f64,
}

impl Number {
    /// MissingValues.replaceMissing: `missing.doubleValue() % 1 != 0`
    /// makes the source floating point.
    pub(super) fn is_float(&self) -> bool {
        self.double % 1.0 != 0.0
    }
}

/// NUMERIC.replaceMissing (DATE and BOOLEAN delegate to it): a number as
/// parsed, a string through the format's parseDouble (RAW
/// Double.parseDouble, a date's date math parser in milliseconds, BOOLEAN
/// true or false).
pub(super) fn number(v: &Value, format: Format) -> Result<Number, DslError> {
    match v {
        Value::Number(n) => Ok(match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => Number { long: i, double: i as f64 },
            // a BigInteger: longValue keeps the low 64 bits
            (None, Some(u)) => Number { long: u as i64, double: u as f64 },
            // a Double: longValue truncates, saturating
            _ => {
                let d = n.as_f64().expect("a JSON number");
                Number { long: d as i64, double: d }
            }
        }),
        Value::Bool(_) | Value::String(_) => {
            let text = java_text(v);
            let d = match format {
                Format::Raw => es_data::java_fmt::java_parse_double(&text).map_err(|e| match e {
                    es_data::java_fmt::JavaNumberError::Format(m) => DslError {
                        kind: "number_format_exception",
                        reason: m,
                        to_query_cause: None,
                        caused_by: Vec::new(),
                        exception: None,
                    },
                    es_data::java_fmt::JavaNumberError::Unsupported(m) => {
                        unsupported(format!("a [missing] value given as a {m} is not supported yet"))
                    }
                })?,
                Format::Date(f) => {
                    crate::dsl::parse_date_in(f, &text, false, es_data::date::Resolution::Milliseconds, None)? as f64
                }
                // DocValueFormat.Decimal.parseDouble: DecimalFormat.parse
                // of a plain decimal number
                Format::Decimal(f) => f.parse_plain(&text).ok_or_else(|| {
                    unsupported(format!(
                        "a [missing] value [{text}] given as text with a numeric [format] (DecimalFormat.parse) other than a plain decimal number is not supported yet"
                    ))
                })?,
                Format::Boolean => match text.as_str() {
                    "false" => 0.0,
                    "true" => 1.0,
                    _ => {
                        return Err(iae(format!(
                            "Cannot parse boolean [{}], expected either [true] or [false]",
                            es_data::inet::truncate_for_error(&text)
                        )))
                    }
                },
            };
            Ok(Number { long: d as i64, double: d })
        }
        _ => unreachable!("parse keeps values only"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers() {
        assert_eq!(number(&json!(3), Format::Raw).unwrap(), Number { long: 3, double: 3.0 });
        let n = number(&json!("-1.5"), Format::Raw).unwrap();
        assert_eq!(n.long, -1);
        assert!(n.is_float());
        assert!(!number(&json!(2.0), Format::Raw).unwrap().is_float());
        assert_eq!(number(&json!("true"), Format::Boolean).unwrap().long, 1);
        assert_eq!(number(&json!(u64::MAX), Format::Raw).unwrap().long, -1);
    }

    #[test]
    fn texts() {
        assert_eq!(bytes(&json!(1.5), KeyFormat::Raw).unwrap(), b"1.5");
        assert_eq!(bytes(&json!(1e20), KeyFormat::Raw).unwrap(), b"1.0E20");
        assert_eq!(bytes(&json!(true), KeyFormat::Raw).unwrap(), b"true");
        assert!(parse("terms", "a", &json!(null)).is_err());
    }
}
