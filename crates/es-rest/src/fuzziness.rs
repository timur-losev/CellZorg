// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/common/unit/Fuzziness.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The `fuzziness` option of the fuzzy, match and intervals queries: an
// edit distance of 0, 1 or 2, or AUTO, whose distance depends on the
// length of the term it is applied to.

use serde_json::Value;

use crate::dsl::{err, unsupported, DslError};

/// org.elasticsearch.common.unit.Fuzziness: an edit distance, or AUTO
/// with its bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Fuzziness {
    Edits(i32),
    Auto { low: i32, high: i32 },
}

const DEFAULT_LOW_DISTANCE: i32 = 3;
const DEFAULT_HIGH_DISTANCE: i32 = 6;

impl Fuzziness {
    pub(crate) const AUTO: Fuzziness = Fuzziness::Auto { low: DEFAULT_LOW_DISTANCE, high: DEFAULT_HIGH_DISTANCE };

    /// Fuzziness.fromEdits
    pub(crate) fn from_edits(edits: i64) -> Result<Fuzziness, DslError> {
        match edits {
            0..=2 => Ok(Fuzziness::Edits(edits as i32)),
            _ => Err(err("illegal_argument_exception", format!("Valid edit distances are [0, 1, 2] but was [{edits}]"))),
        }
    }

    /// Fuzziness.fromString
    pub(crate) fn from_string(text: &str) -> Result<Fuzziness, DslError> {
        if text.is_empty() {
            return Err(err("illegal_argument_exception", "fuzziness cannot be null or empty."));
        }
        let upper = text.to_uppercase();
        if upper == "AUTO" {
            return Ok(Fuzziness::AUTO);
        }
        if upper.starts_with("AUTO:") {
            return Self::parse_custom_auto(&upper);
        }
        match es_data::java_fmt::java_parse_float(&upper) {
            Ok(f) => {
                if f % 1.0 > 0.0 {
                    return Err(err(
                        "illegal_argument_exception",
                        format!("fuzziness needs to be one of 0.0, 1.0 or 2.0 but was {}", es_data::java_fmt::java_float(f)),
                    ));
                }
                Self::from_edits(f as i32 as i64)
            }
            Err(es_data::java_fmt::JavaNumberError::Format(m)) => Err(DslError {
                caused_by: vec![("number_format_exception", m)],
                ..err("illegal_argument_exception", format!("fuzziness cannot be [{text}]."))
            }),
            Err(es_data::java_fmt::JavaNumberError::Unsupported(m)) => Err(unsupported(m)),
        }
    }

    /// Fuzziness.parseCustomAuto (String.split drops trailing empty
    /// strings)
    fn parse_custom_auto(upper: &str) -> Result<Fuzziness, DslError> {
        let mut limits: Vec<&str> = upper["AUTO:".len()..].split(',').collect();
        while limits.last() == Some(&"") {
            limits.pop();
        }
        if limits.len() != 2 {
            return Err(err("parse_exception", "failed to find low and high distance values"));
        }
        match (limits[0].parse::<i32>(), limits[1].parse::<i32>()) {
            (Ok(low), Ok(high)) => {
                if low < 0 || high < 0 || low > high {
                    return Err(err(
                        "parse_exception",
                        format!("fuzziness wrongly configured [{upper}]. Must be 0 < lower value <= higher value."),
                    ));
                }
                Ok(Fuzziness::Auto { low, high })
            }
            _ => Err(err("parse_exception", format!("failed to parse [{upper}] as a \"auto:int,int\""))),
        }
    }

    /// Fuzziness.parse: a string, or a number as an int
    pub(crate) fn parse(query: &str, v: &Value) -> Result<Fuzziness, DslError> {
        match v {
            Value::String(s) => Self::from_string(s),
            Value::Number(n) => match n.as_i64().or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f.trunc() as i64)) {
                Some(i) => Self::from_edits(i),
                None => Err(unsupported(format!("[{query}] a [fuzziness] of [{n}] is not supported yet"))),
            },
            other => Err(err(
                "illegal_argument_exception",
                format!("Can't parse fuzziness on token: [{}]", token_name(other)),
            )),
        }
    }

    /// Fuzziness.asString: the edits, AUTO, or AUTO with its bounds when
    /// they are not the defaults
    pub(crate) fn as_string(&self) -> String {
        match *self {
            Fuzziness::Edits(e) => e.to_string(),
            Fuzziness::Auto { low: DEFAULT_LOW_DISTANCE, high: DEFAULT_HIGH_DISTANCE } => "AUTO".into(),
            Fuzziness::Auto { low, high } => format!("AUTO:{low},{high}"),
        }
    }

    /// Fuzziness.asDistance(text): AUTO by the text's code points
    pub(crate) fn as_distance(&self, text: &str) -> i32 {
        match *self {
            Fuzziness::Auto { low, high } => {
                let len = text.chars().count() as i32;
                if len < low {
                    0
                } else if len < high {
                    1
                } else {
                    2
                }
            }
            Fuzziness::Edits(e) => e.min(2),
        }
    }
}

/// The token a value starts with, as XContentParser.Token names it.
fn token_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "VALUE_NULL",
        Value::Bool(_) => "VALUE_BOOLEAN",
        Value::Number(_) => "VALUE_NUMBER",
        Value::String(_) => "VALUE_STRING",
        Value::Array(_) => "START_ARRAY",
        Value::Object(_) => "START_OBJECT",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzziness_parses_as_elasticsearch_does() {
        let p = |v: Value| Fuzziness::parse("fuzzy", &v).map_err(|e| (e.kind, e.reason));
        assert_eq!(p(Value::from("AUTO")), Ok(Fuzziness::AUTO));
        assert_eq!(p(Value::from("auto")), Ok(Fuzziness::AUTO));
        assert_eq!(p(Value::from("AUTO:3,6")), Ok(Fuzziness::AUTO));
        assert_eq!(p(Value::from("auto:2,4,")), Ok(Fuzziness::Auto { low: 2, high: 4 }));
        assert_eq!(p(Value::from("AUTO:4,2")).unwrap_err().1, "fuzziness wrongly configured [AUTO:4,2]. Must be 0 < lower value <= higher value.");
        assert_eq!(p(Value::from("AUTO:a,2")).unwrap_err().1, "failed to parse [AUTO:A,2] as a \"auto:int,int\"");
        assert_eq!(p(Value::from("AUTO:2")).unwrap_err().1, "failed to find low and high distance values");
        assert_eq!(p(Value::from("1")), Ok(Fuzziness::Edits(1)));
        assert_eq!(p(Value::from("2.0")), Ok(Fuzziness::Edits(2)));
        assert_eq!(p(Value::from(1.7)), Ok(Fuzziness::Edits(1)));
        assert_eq!(p(Value::from("1.5")).unwrap_err().1, "fuzziness needs to be one of 0.0, 1.0 or 2.0 but was 1.5");
        assert_eq!(p(Value::from("3")).unwrap_err().1, "Valid edit distances are [0, 1, 2] but was [3]");
        assert_eq!(p(Value::from("x")).unwrap_err().1, "fuzziness cannot be [x].");
        assert_eq!(p(Value::from("")).unwrap_err().1, "fuzziness cannot be null or empty.");
        assert_eq!(p(Value::Bool(true)).unwrap_err().1, "Can't parse fuzziness on token: [VALUE_BOOLEAN]");
        // AUTO by code points: below 3 exact, below 6 one edit, else two
        assert_eq!(Fuzziness::AUTO.as_distance("ab"), 0);
        assert_eq!(Fuzziness::AUTO.as_distance("cald"), 1);
        assert_eq!(Fuzziness::AUTO.as_distance("outside"), 2);
        assert_eq!(Fuzziness::Edits(2).as_distance("a"), 2);
    }
}
