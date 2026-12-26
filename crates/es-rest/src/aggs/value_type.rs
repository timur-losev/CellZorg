// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/aggregations/support/:
//   ValueType.java (lenientParse, the descriptions)
//   ValuesSourceAggregationBuilder.java (declareFields: value_type)
//   ValuesSourceConfig.java (internalResolve: the user's value type hint)
//   CoreValuesSourceType.java (DATE's default formatter)
//
// The `value_type` of a values source aggregation: the user's hint of
// the values source type. On an unmapped field it is the source's type,
// which decides how a `missing` value parses, the aggregator and the
// format (a date prints with the default date formatter at UTC); on a
// mapped field it must agree with the field's own type, else the shard
// fails ("Field type [..] is incompatible with specified value_type
// [..]"). Without a `missing` value an unmapped field has no values, and
// the aggregation is the unmapped one whatever the hint.

use serde_json::Value;

use super::{field_failure, parsing, Format, KeyFormat, Source};
use crate::dsl::DslError;

/// ValueType as lenientParse makes it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueType {
    String,
    Long,
    Double,
    Date,
    Ip,
    Boolean,
}

impl ValueType {
    /// ValueType.toString: the description
    fn description(self) -> &'static str {
        match self {
            ValueType::String => "string",
            ValueType::Long => "byte|short|integer|long",
            ValueType::Double => "float|double",
            ValueType::Date => "date",
            ValueType::Ip => "ip",
            ValueType::Boolean => "boolean",
        }
    }

    /// getValuesSourceType
    fn source_type(self) -> SourceType {
        match self {
            ValueType::String => SourceType::Keyword,
            ValueType::Long | ValueType::Double => SourceType::Numeric,
            ValueType::Date => SourceType::Date,
            ValueType::Ip => SourceType::Ip,
            ValueType::Boolean => SourceType::Boolean,
        }
    }
}

/// CoreValuesSourceType, as far as a resolved source tells it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceType {
    Keyword,
    Numeric,
    Date,
    Ip,
    Boolean,
    GeoPoint,
    /// another type (_tsid's, _ts_routing_hash's)
    Other,
}

fn source_type(source: Source) -> SourceType {
    match source {
        Source::Bytes(KeyFormat::Ip) => SourceType::Ip,
        Source::Bytes(KeyFormat::Raw) => SourceType::Keyword,
        Source::Bytes(_) => SourceType::Other,
        Source::Long { format: Format::Raw | Format::Decimal(_), .. } | Source::Double(_) => SourceType::Numeric,
        Source::Long { format: Format::Date(_), .. } => SourceType::Date,
        Source::Long { format: Format::Boolean, .. } => SourceType::Boolean,
        Source::GeoPoint => SourceType::GeoPoint,
        Source::Unmapped | Source::Range(..) => SourceType::Other,
    }
}

/// The value_type field (ObjectParser.ValueType.STRING) through
/// ValueType.lenientParse, an unknown type refused
pub(super) fn parse(ty: &str, v: &Value) -> Result<ValueType, DslError> {
    let text = super::histogram::string_value(ty, "value_type", v)?;
    Ok(match text {
        "string" => ValueType::String,
        "double" | "float" => ValueType::Double,
        "number" | "numeric" | "long" | "integer" | "short" | "byte" => ValueType::Long,
        "date" => ValueType::Date,
        "ip" => ValueType::Ip,
        "boolean" => ValueType::Boolean,
        other => {
            return Err(field_failure(ty, "value_type", vec![("illegal_argument_exception", format!("Unknown value type [{other}]"))]))
        }
    })
}

/// ValuesSourceConfig.internalResolve with a hint: an unmapped field
/// with a `missing` value takes the hint's source type (a numeric one
/// long until a fractional missing value makes it floating point); a
/// mapped field's type must be the hint's. `type_name`: the mapped
/// field's type.
pub(super) fn apply(hint: Option<ValueType>, has_missing: bool, source: Source, type_name: &str) -> Result<Source, DslError> {
    let Some(hint) = hint else { return Ok(source) };
    if let Source::Unmapped = source {
        if !has_missing {
            // config.hasValues() is false: the unmapped aggregation
            return Ok(source);
        }
        return Ok(match hint {
            // KEYWORD's empty source, as without a hint
            ValueType::String => Source::Unmapped,
            ValueType::Long | ValueType::Double => Source::Long { format: Format::Raw, nanos: false },
            // CoreValuesSourceType.DATE.getFormatter: the default
            // formatter, at UTC
            ValueType::Date => Source::Long { format: Format::Date(es_data::date::default_formatter()), nanos: false },
            ValueType::Ip => Source::Bytes(KeyFormat::Ip),
            ValueType::Boolean => Source::Long { format: Format::Boolean, nanos: false },
        });
    }
    if source_type(source) != hint.source_type() {
        return Err(DslError {
            kind: "illegal_argument_exception",
            ..parsing(format!("Field type [{type_name}] is incompatible with specified value_type [{}]", hint.description()))
        });
    }
    Ok(source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_leniently() {
        assert_eq!(parse("terms", &json!("integer")).unwrap(), ValueType::Long);
        assert_eq!(parse("terms", &json!("float")).unwrap(), ValueType::Double);
        let e = parse("terms", &json!("geo_point")).unwrap_err();
        assert_eq!(e.caused_by, vec![("illegal_argument_exception", "Unknown value type [geo_point]".to_string())]);
    }

    #[test]
    fn hints_resolve_unmapped_fields_and_check_mapped_ones() {
        let unmapped = Source::Unmapped;
        assert!(matches!(apply(Some(ValueType::Long), false, unmapped, ""), Ok(Source::Unmapped)));
        assert!(matches!(apply(Some(ValueType::Double), true, unmapped, ""), Ok(Source::Long { format: Format::Raw, .. })));
        assert!(matches!(apply(Some(ValueType::Ip), true, unmapped, ""), Ok(Source::Bytes(KeyFormat::Ip))));
        let keyword = Source::Bytes(KeyFormat::Raw);
        assert!(apply(Some(ValueType::String), false, keyword, "keyword").is_ok());
        let e = apply(Some(ValueType::Ip), false, keyword, "keyword").unwrap_err();
        assert_eq!(e.reason, "Field type [keyword] is incompatible with specified value_type [ip]");
    }
}
