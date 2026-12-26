// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/aggregations/:
//   metrics/WeightedAvgAggregationBuilder.java (VALUE_FIELD, WEIGHT_FIELD)
//   metrics/WeightedAvgAggregatorFactory.java (createUnmapped, doCreateInternal)
//   metrics/WeightedAvgAggregator.java (getLeafCollector, buildAggregation)
//   metrics/InternalWeightedAvg.java (getLeaderReducer, doXContentBody)
//   support/MultiValuesSourceParseHelper.java (declareField)
//   support/MultiValuesSourceFieldConfig.java (parserBuilder, Builder.build)
//   support/MultiValuesSource.java (NumericMultiValuesSource: getField,
//     areValuesSourcesEmpty)
//   support/MultiValuesSourceAggregationBuilder.java (doBuild: each field
//     through ValuesSourceConfig.resolveUnregistered; resolveFormat)
//   support/CoreValuesSourceType.java (NUMERIC.replaceMissing)
//   (from the repository root) server/src/main/java/org/elasticsearch/index/mapper/UnsearchableFieldType.java (fielddataBuilder)
//
// The weighted_avg aggregation: the sum of each value times its doc's
// single weight over the sum of the weights. A source names a field, with
// an optional `missing`; scripts and value type hints are explicit
// errors, as are non-numeric fields (Elasticsearch would fail to cast
// their values source). A `format` is a DecimalFormat pattern
// (MultiValuesSourceAggregationBuilder.resolveFormat).

use serde_json::{Map, Value};

use core_codec_lucene::reader::IndexReader;
use es_data::java_fmt::{java_parse_double, JavaNumberError};

use super::{decode_floating, field_failure, histogram, internal, nanos_to_millis, token_name, unsupported, Format, Kahan, ShardAgg};
use crate::dsl::{DslError, FieldKind, FieldTypes, NumberType};

pub const NAME: &str = "weighted_avg";
const VALUE: &str = "value";
const WEIGHT: &str = "weight";

/// A MultiValuesSourceFieldConfig: the field and its missing value
#[derive(Clone, Debug, PartialEq)]
pub struct FieldConfig {
    pub field: String,
    /// the missing value as XContentParser.objectText gave it, parsed
    /// when the shard resolves the field
    pub missing: Option<String>,
}

/// WeightedAvgAggregationBuilder's fields map: value and weight
#[derive(Clone, Debug, PartialEq)]
pub struct WeightedAvgSpec {
    pub value: Option<FieldConfig>,
    pub weight: Option<FieldConfig>,
}

/// A numeric values source of one field (ValuesSourceConfig.resolveUnregistered)
#[derive(Clone, Copy, Debug)]
pub enum Numeric {
    /// integral numbers, booleans and dates (a date_nanos field's values
    /// in milliseconds)
    Long { nanos: bool },
    Double(NumberType),
}

/// One side's resolved source: the field's values (none for an unmapped
/// field: ValuesSource.Numeric.EMPTY) and the missing value.
#[derive(Clone, Copy, Debug)]
pub struct Side {
    values: Option<Numeric>,
    missing: Option<f64>,
}

impl Side {
    pub(super) fn new(values: Option<Numeric>, missing: Option<f64>) -> Side {
        Side { values, missing }
    }
}

/// The value and weight sources: NumericMultiValuesSource holds the sides
/// the request configures.
#[derive(Clone, Copy, Debug)]
pub struct Sources {
    value: Option<Side>,
    weight: Option<Side>,
}

fn parse_failure(reason: String) -> DslError {
    DslError { kind: "x_content_parse_exception", reason, to_query_cause: None, caused_by: Vec::new(), exception: None }
}

/// ObjectParser over the aggregation's body: the fields
/// MultiValuesSourceParseHelper.declareCommon and declareField declare.
pub fn parse(b: &Map<String, Value>) -> Result<WeightedAvgSpec, DslError> {
    let mut spec = WeightedAvgSpec { value: None, weight: None };
    for (k, v) in b {
        match k.as_str() {
            VALUE | WEIGHT => {
                let config = parse_config(k, v)?;
                if k == VALUE {
                    spec.value = Some(config);
                } else {
                    spec.weight = Some(config);
                }
            }
            // (aggs::metric_format reads it)
            "format" => {}
            "value_type" => {
                return Err(unsupported(format!("[{NAME}] option [{k}] is not supported yet")));
            }
            _ => {
                return Err(parse_failure(crate::aliases::unknown_field(NAME, k, &["value_type", "format", VALUE, WEIGHT])));
            }
        }
    }
    Ok(spec)
}

/// MultiValuesSourceFieldConfig.parserBuilder(scriptable, ...).parse, then
/// Builder.build under the declaring field.
fn parse_config(side: &str, v: &Value) -> Result<FieldConfig, DslError> {
    let Value::Object(fields) = v else {
        return Err(histogram::type_failure(NAME, side, v));
    };
    let config_failure = |reason: String| field_failure(NAME, side, vec![("x_content_parse_exception", reason)]);
    let (mut field, mut missing) = (None, None);
    for (k, v) in fields {
        match k.as_str() {
            "field" => match v {
                Value::String(s) => field = Some(s.clone()),
                other => {
                    return Err(config_failure(format!("[field_config] field doesn't support values of type: {}", token_name(other))))
                }
            },
            // ObjectParser.ValueType.VALUE, read by XContentParser.objectText
            "missing" => {
                missing = match v {
                    Value::Null => None,
                    Value::Number(n) => Some(n.to_string()),
                    Value::String(s) => Some(s.clone()),
                    Value::Bool(b) => Some(b.to_string()),
                    other => {
                        return Err(config_failure(format!(
                            "[field_config] missing doesn't support values of type: {}",
                            token_name(other)
                        )))
                    }
                };
            }
            "script" => return Err(unsupported(format!("[{NAME}] [{side}] option [script] is not supported yet"))),
            _ => return Err(config_failure(crate::aliases::unknown_field("field_config", k, &["field", "missing", "script"]))),
        }
    }
    // Builder.build: an empty field name counts as none
    let Some(field) = field.filter(|f| !f.is_empty()) else {
        return Err(field_failure(
            NAME,
            side,
            vec![(
                "illegal_argument_exception",
                "[field] and [script] cannot both be null.  Please specify one or the other.".to_string(),
            )],
        ));
    };
    Ok(FieldConfig { field, missing })
}

fn iae(reason: String) -> DslError {
    DslError { kind: "illegal_argument_exception", reason, to_query_cause: None, caused_by: Vec::new(), exception: None }
}

/// ValuesSourceConfig.resolveUnregistered of one side against the NUMERIC
/// values source type: the field's fielddata, CoreValuesSourceType.NUMERIC's
/// getField, then replaceMissing (the missing value through
/// DocValueFormat.RAW.parseDouble).
fn resolve_side(c: &FieldConfig, types: &FieldTypes, index: &str) -> Result<Side, DslError> {
    // UnsearchableFieldType.fielddataBuilder
    types.require_mapped(&c.field)?;
    if let Some(e) = types.unsearchable(&c.field) {
        return Err(e);
    }
    let kind = types.kind(&c.field);
    if let FieldKind::Runtime(_) = kind {
        return Err(crate::runtime_fields::not_supported("an aggregation", &c.field));
    }
    let mapped = types.mapped(&c.field);
    let values = match kind {
        FieldKind::Unmapped => None,
        // TextFieldType.fielddataBuilder: its doc values, or its field data
        // with fielddata=true, neither of them numeric
        FieldKind::Text => {
            let readable = mapped.is_some_and(|m| m.doc_values || m.text_fielddata.is_some());
            if !readable {
                return Err(iae(format!(
                    "Fielddata is disabled on [{field}] in [{index}]. Text fields are not optimised for operations that require per-document field data like aggregations and sorting, so these operations are disabled by default. Please use a keyword field instead. Alternatively, set fielddata=true on [{field}] in order to load field data by uninverting the inverted index. Note that this can use significant memory.",
                    field = c.field
                )));
            }
            return Err(iae(format!("Expected numeric type on field [{}], but got [text]", c.field)));
        }
        FieldKind::Number(_) | FieldKind::Date(..) | FieldKind::Boolean | FieldKind::Keyword | FieldKind::Ip => {
            let m = mapped.expect("a mapped field");
            // the fielddataBuilder's failIfNoDocValues
            if !m.doc_values {
                return Err(iae(format!(
                    "Can't load fielddata on [{}] because fielddata is unsupported on fields of type [{}]. Use doc values instead.",
                    c.field, m.type_name
                )));
            }
            Some(match kind {
                FieldKind::Number(t) if t.is_integral() => Numeric::Long { nanos: false },
                FieldKind::Number(t) => Numeric::Double(t),
                FieldKind::Boolean => Numeric::Long { nanos: false },
                FieldKind::Date(_, resolution) => Numeric::Long { nanos: resolution == es_data::date::Resolution::Nanoseconds },
                // ordinal field data is no IndexNumericFieldData
                _ => return Err(iae(format!("Expected numeric type on field [{}], but got [{}]", c.field, m.type_name))),
            })
        }
        other => {
            return Err(unsupported(format!("[{NAME}] on the field [{}] ({other:?}) is not supported yet", c.field)));
        }
    };
    let missing = match &c.missing {
        None => None,
        Some(text) => Some(java_parse_double(text).map_err(|e| match e {
            JavaNumberError::Format(m) => DslError {
                kind: "number_format_exception",
                reason: m,
                to_query_cause: None,
                caused_by: Vec::new(),
                exception: None,
            },
            JavaNumberError::Unsupported(m) => unsupported(format!("[{NAME}] missing given as a {m} is not supported yet")),
        })?),
    };
    Ok(Side { values, missing })
}

/// MultiValuesSourceAggregationBuilder.doBuild: each configured side
/// resolved in the iteration order of its fields HashMap (weight hashes
/// before value), then the factory, whose getStatsSubtype reads the value
/// side's config: a NullPointerException without one.
pub fn resolve(spec: &WeightedAvgSpec, types: &FieldTypes, index: &str) -> Result<Sources, DslError> {
    let weight = spec.weight.as_ref().map(|c| resolve_side(c, types, index)).transpose()?;
    let value = spec.value.as_ref().map(|c| resolve_side(c, types, index)).transpose()?;
    if value.is_none() {
        let reason = "Cannot invoke \"org.elasticsearch.search.aggregations.support.ValuesSourceConfig.valueSourceType()\" because the return value of \"java.util.Map.get(Object)\" is null";
        return Err(DslError {
            exception: Some(Box::new(es_index::errors::EsException {
                status: 500,
                ..es_index::errors::EsException::java("null_pointer_exception", reason)
            })),
            ..iae(String::new())
        });
    }
    Ok(Sources { value, weight })
}

/// MultiValuesSource.getField's failure for a side it does not hold
fn not_found(side: &str) -> DslError {
    DslError {
        kind: "illegal_argument_exception",
        reason: format!("Could not find field name [{side}] in multiValuesSource"),
        to_query_cause: None,
        caused_by: Vec::new(),
        exception: None,
    }
}

/// A side's values of each doc of a leaf, as doubles (the missing value
/// for a doc without any).
pub(super) fn leaf_values(
    leaf: &core_codec_lucene::reader::Leaf,
    config: &FieldConfig,
    side: Side,
    docs: &[i32],
) -> Result<Vec<Vec<f64>>, DslError> {
    let stored = match side.values {
        Some(_) => leaf.seg.numeric_dv_by_doc(&config.field).map_err(internal)?,
        None => None,
    };
    let mut out = Vec::with_capacity(docs.len());
    for d in docs {
        let raw: &[i64] = stored.as_ref().map_or(&[], |v| v[*d as usize].as_slice());
        let mut values = Vec::with_capacity(raw.len().max(1));
        for v in raw {
            values.push(match side.values.expect("stored values have a source") {
                Numeric::Long { nanos: true } => nanos_to_millis(*v)? as f64,
                Numeric::Long { nanos: false } => *v as f64,
                Numeric::Double(t) => decode_floating(t, *v),
            });
        }
        if values.is_empty() {
            if let Some(m) = side.missing {
                values.push(m);
            }
        }
        out.push(values);
    }
    Ok(out)
}

/// WeightedAvgAggregatorFactory and WeightedAvgAggregator on one shard: the
/// compensated sums of value times weight and of the weights.
pub fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &WeightedAvgSpec,
    sources: &Sources,
    format: Format,
) -> Result<ShardAgg, DslError> {
    let (mut sum, mut weights) = (Kahan::new(), Kahan::new());
    for (leaf, docs) in reader.leaves.iter().zip(matching) {
        // getLeafCollector asks the multi-values source for both sides
        let (Some(value), Some(weight)) = (sources.value, sources.weight) else {
            return Err(not_found(if sources.value.is_none() { VALUE } else { WEIGHT }));
        };
        let values = leaf_values(leaf, spec.value.as_ref().expect("a resolved side is configured"), value, docs)?;
        let doc_weights = leaf_values(leaf, spec.weight.as_ref().expect("a resolved side is configured"), weight, docs)?;
        for (vs, ws) in values.iter().zip(&doc_weights) {
            if vs.is_empty() || ws.is_empty() {
                continue;
            }
            if ws.len() > 1 {
                return Err(DslError {
                    kind: "illegal_argument_exception",
                    reason: "Encountered more than one weight for a single document. Use a script to combine multiple weights-per-doc into a single value.".into(),
                    to_query_cause: None,
                    caused_by: Vec::new(),
                    exception: None,
                });
            }
            let w = ws[0];
            for v in vs {
                sum.add(v * w);
                weights.add(w);
            }
        }
    }
    Ok(ShardAgg::WeightedAvg { sum: sum.value, weight: weights.value, format })
}

/// InternalWeightedAvg's reducer and doXContentBody (value_as_string in
/// a format other than RAW), with value(): the sums' quotient.
pub fn reduce(aggs: &[&ShardAgg]) -> (String, f64) {
    let (mut sum, mut weight) = (Kahan::new(), Kahan::new());
    let mut format = Format::Raw;
    for a in aggs {
        let ShardAgg::WeightedAvg { sum: s, weight: w, format: f } = a else {
            unreachable!("a weighted_avg's shard results are weighted averages")
        };
        weight.add(*w);
        sum.add(*s);
        format = *f;
    }
    let value = sum.value / weight.value;
    if weight.value != 0.0 {
        match format {
            Format::Decimal(f) => (
                format!(
                    r#"{{"value":{},"value_as_string":{}}}"#,
                    crate::sort::json_double(value),
                    crate::json::string(&f.format_double(value))
                ),
                value,
            ),
            _ => (format!(r#"{{"value":{}}}"#, crate::sort::json_double(value)), value),
        }
    } else {
        (r#"{"value":null}"#.to_string(), value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_json(s: &str) -> Result<WeightedAvgSpec, DslError> {
        let v: Value = serde_json::from_str(s).unwrap();
        parse(v.as_object().unwrap())
    }

    #[test]
    fn parses_like_the_object_parser() {
        let spec = parse_json(r#"{"value":{"field":"v","missing":"3.5"},"weight":{"field":"w","missing":null}}"#).unwrap();
        assert_eq!(spec.value, Some(FieldConfig { field: "v".into(), missing: Some("3.5".into()) }));
        assert_eq!(spec.weight, Some(FieldConfig { field: "w".into(), missing: None }));

        let e = parse_json(r#"{"value":{"field":""},"weight":{"field":"w"}}"#).unwrap_err();
        assert_eq!(e.reason, "[weighted_avg] failed to parse field [value]");
        assert_eq!(e.caused_by[0].1, "[field] and [script] cannot both be null.  Please specify one or the other.");

        let e = parse_json(r#"{"value":{"fiel":"v"}}"#).unwrap_err();
        assert_eq!(e.caused_by[0], ("x_content_parse_exception", "[field_config] unknown field [fiel] did you mean [field]?".to_string()));

        let e = parse_json(r#"{"valu":{}}"#).unwrap_err();
        assert_eq!((e.kind, e.reason.as_str()), ("x_content_parse_exception", "[weighted_avg] unknown field [valu] did you mean [value]?"));

        let e = parse_json(r#"{"value":"v"}"#).unwrap_err();
        assert_eq!(e.reason, "[weighted_avg] value doesn't support values of type: VALUE_STRING");
    }

    #[test]
    fn reduces_the_compensated_sums() {
        // the shards' sums of value times weight and of the weights
        let shards = [
            ShardAgg::WeightedAvg { sum: 20.0 + 44.0, weight: 4.0, format: Format::Raw },
            ShardAgg::WeightedAvg { sum: 20.0 + 28.0, weight: 2.0, format: Format::Raw },
        ];
        let refs: Vec<&ShardAgg> = shards.iter().collect();
        assert_eq!(reduce(&refs).0, r#"{"value":18.666666666666668}"#);
        assert_eq!(reduce(&[&ShardAgg::WeightedAvg { sum: 0.0, weight: 0.0, format: Format::Raw }]).0, r#"{"value":null}"#);
    }
}
