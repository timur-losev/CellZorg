// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/RankFeatureFieldMapper.java
//     (Builder: positive_score_impact, null_value and its validator, meta; objectToFloat)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/RankFeaturesFieldMapper.java
//     (Builder: positive_score_impact, meta; PARSER: notInMultiFields)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java (Parameter.boolParam,
//     Parameter.parse: "Error parsing [..] on field [..]", Builder.validate)
//
// The parameters of the `rank_feature` and `rank_features` field mappers:
// `positive_score_impact` (true by default; not updateable), `meta`, and a
// rank_feature's `null_value` (a float, which must be a positive normal
// float). Neither type has doc values or stored values; a rank_features
// field cannot be a multi-field.

use serde_json::{Map, Value};

use super::{bool_param, builder_param, mpe, parse_meta, Echo, FieldMapping, LeafKind, MappingError, Pending};
use crate::java_fmt::java_float;

pub const RANK_FEATURE: &str = "rank_feature";
pub const RANK_FEATURES: &str = "rank_features";

/// The `rank_feature` meta field the values of rank_feature fields are
/// indexed under (RankFeatureMetaFieldMapper.NAME), each as a feature named
/// after its field.
pub const FEATURE_FIELD: &str = "_feature";

/// RankFeatureFieldMapper.objectToFloat on a null_value: a number's float
/// value, else Float.parseFloat of its text.
fn null_value(name: &str, v: &Value, pending: &mut Pending) -> Option<f32> {
    let text = match v {
        Value::Number(n) => return Some(n.as_f64().expect("a JSON number") as f32),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        _ => {
            pending.unsupported(format!("a [null_value] of this kind on the [rank_feature] field [{name}] is not supported yet"));
            return None;
        }
    };
    match crate::java_fmt::java_parse_float(&text) {
        Ok(f) => Some(f),
        // objectToFloat's NumberFormatException, which MapperService wraps
        // as it comes (probed on 9.6.0)
        Err(crate::java_fmt::JavaNumberError::Format(m)) => {
            pending.build(MappingError::with_cause(crate::mapping::ErrorCause {
                error_type: "number_format_exception".to_string(),
                reason: Some(m),
                is_elasticsearch: false,
                own_xcontent: None,
                caused_by: None,
            }));
            None
        }
        Err(crate::java_fmt::JavaNumberError::Unsupported(m)) => {
            pending.unsupported(format!("a [null_value] given as a {m} on the [rank_feature] field [{name}] is not supported yet"));
            None
        }
    }
}

/// FieldMapper.Builder.parse with either builder's parameters, for a field
/// named `name` at `full`.
pub(super) fn parse(
    full: &str,
    name: &str,
    ty: &str,
    obj: &Map<String, Value>,
    in_multi_field: bool,
    pending: &mut Pending,
) -> Result<FieldMapping, MappingError> {
    let single = ty == RANK_FEATURE;
    let params: &[&str] = if single { &["positive_score_impact", "null_value", "meta"] } else { &["positive_score_impact", "meta"] };
    let seq = pending.next_seq();
    let mut multi_fields = Vec::new();
    let mut source_keep = None;
    let mut copy_to = Vec::new();
    let (mut positive, mut positive_given) = (true, None);
    let (mut null, mut null_text) = (None, None);
    let mut meta = None;
    for (k, v) in obj {
        if builder_param(k, v, full, name, in_multi_field, &mut multi_fields, &mut source_keep, &mut copy_to, pending)? {
            continue;
        }
        let k = k.as_str();
        if !params.contains(&k) {
            return Err(mpe(format!("unknown parameter [{k}] on mapper [{name}] of type [{ty}]")));
        }
        // null_value accepts null (none)
        if v.is_null() && k != "null_value" {
            return Err(mpe(format!("[{k}] on mapper [{name}] of type [{ty}] must not have a [null] value")));
        }
        match k {
            "positive_score_impact" => {
                positive = bool_param(v, k)?;
                positive_given = Some(positive);
            }
            "null_value" => {
                null = if v.is_null() { None } else { null_value(name, v, pending) };
                null_text = (!v.is_null()).then(|| v.clone());
            }
            _ => meta = parse_meta(name, v)?,
        }
    }
    // the null_value validator (Builder.validate)
    if let Some(n) = null.filter(|n| *n < f32::MIN_POSITIVE) {
        let m = format!(
            "[null_value] must be a positive normal float for field of type [rank_feature], got {} which is less than the minimum positive normal float: {}",
            java_float(n),
            java_float(f32::MIN_POSITIVE)
        );
        pending.build(MappingError { nested: vec![("illegal_argument_exception", m.clone())], ..MappingError::parse_iae(format!("Failed to parse mapping: {m}")) });
    }
    multi_fields.sort_by(|a: &FieldMapping, b: &FieldMapping| a.full_path.encode_utf16().cmp(b.full_path.encode_utf16()));
    let kind = if single {
        LeafKind::RankFeature(Box::new(RankFeature { positive_score_impact: positive, positive_given, null_value: null, null_value_given: null_text }))
    } else {
        LeafKind::RankFeatures { positive_score_impact: positive, positive_given }
    };
    Ok(FieldMapping {
        full_path: full.to_string(),
        kind,
        index: true,
        doc_values: false,
        store: false,
        time_series_dimension: false,
        time_series_metric: None,
        multi_fields,
        echo: Echo { meta, ..Echo::default() },
        source_keep,
        copy_to,
        seq,
        script: None,
    })
}

/// RankFeatureFieldMapper's own parameters.
#[derive(Clone, Debug, PartialEq)]
pub struct RankFeature {
    pub positive_score_impact: bool,
    /// positive_score_impact as given (serialized when given)
    pub positive_given: Option<bool>,
    pub null_value: Option<f32>,
    /// null_value as given (serialized as given)
    pub null_value_given: Option<Value>,
}

/// RankFeaturesFieldMapper.PARSER: notInMultiFields
pub(super) fn not_in_multi_fields(sub: &str) -> MappingError {
    mpe(format!("Field [{sub}] of type [{RANK_FEATURES}] can't be used in multifields"))
}

#[cfg(test)]
mod tests {
    use crate::mapping::{LeafKind, Mapper, Mapping, MappingError};
    use serde_json::{json, Value};

    fn parse(def: Value) -> Result<Mapping, MappingError> {
        let mut m = Mapping::parse(&json!({"properties": {"a": def}}))?;
        m.apply_index_defaults();
        Ok(m)
    }

    fn kind(m: &Mapping) -> LeafKind {
        match m.lookup("a") {
            Some(f) => f.kind.clone(),
            None => panic!("no field a"),
        }
    }

    #[test]
    fn parses_both_mappers() {
        let m = parse(json!({"type": "rank_feature", "positive_score_impact": false, "null_value": 2.5})).unwrap();
        let LeafKind::RankFeature(rf) = kind(&m) else { panic!("a rank_feature") };
        assert!(!rf.positive_score_impact);
        assert_eq!(rf.null_value, Some(2.5));
        let m = parse(json!({"type": "rank_features"})).unwrap();
        assert!(matches!(kind(&m), LeafKind::RankFeatures { positive_score_impact: true, .. }));
        let _ = Mapper::Leaf;

        let e = parse(json!({"type": "rank_features", "null_value": 1})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: unknown parameter [null_value] on mapper [a] of type [rank_features]");
        let e = parse(json!({"type": "rank_feature", "null_value": 0})).unwrap_err();
        assert!(e.reason.contains("[null_value] must be a positive normal float for field of type [rank_feature], got 0.0"), "{}", e.reason);
    }
}
