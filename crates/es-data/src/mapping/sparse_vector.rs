// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/SparseVectorFieldMapper.java (Builder,
//     getParameters, build, PARSER, parseIndexOptions, indexOptionsSerializerCheck,
//     SparseVectorIndexOptions: the constructor's check, isDefaultOptions, getDefaultIndexOptions,
//     toXContentFragment, equals)
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/TokenPruningConfig.java (the
//     constructor's checks, toXContent, equals, PARSER)
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/{ObjectParser,ConstructingObjectParser}.java
//     (the failures of the index options' parsers: unknown fields, unsupported value types,
//     buildTarget)
//   server/src/main/java/org/elasticsearch/common/xcontent/support/XContentMapValues.java (nodeMapValue)
//
// The `sparse_vector` field mapper's parameters: `store` (whether each
// feature keeps a term vector; by default index.mapping.exclude_source_vectors,
// and then a stored _source leaves the field's values out), `meta`, and the
// `index_options` the queries' token pruning starts from (prune, with the
// default pruning configuration, unless given). A sparse_vector field
// cannot be a multi-field.

use serde_json::{Map, Value};

use super::dense_vector::float_value;
use super::{bool_param, builder_param, mpe, parse_meta, Echo, FieldMapping, LeafKind, MappingError, Pending};
use crate::java_fmt::java_float;

/// Builder.getParameters() order
const PARAMS: [&str; 3] = ["store", "meta", "index_options"];

/// TokenPruningConfig's defaults and bound
pub const DEFAULT_TOKENS_FREQ_RATIO_THRESHOLD: f32 = 5.0;
pub const MAX_TOKENS_FREQ_RATIO_THRESHOLD: f32 = 100.0;
pub const DEFAULT_TOKENS_WEIGHT_THRESHOLD: f32 = 0.4;

/// The token pruning of a sparse vector query (TokenPruningConfig).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TokenPruningConfig {
    pub tokens_freq_ratio_threshold: f32,
    pub tokens_weight_threshold: f32,
    pub only_score_pruned_tokens: bool,
}

impl Default for TokenPruningConfig {
    fn default() -> Self {
        TokenPruningConfig {
            tokens_freq_ratio_threshold: DEFAULT_TOKENS_FREQ_RATIO_THRESHOLD,
            tokens_weight_threshold: DEFAULT_TOKENS_WEIGHT_THRESHOLD,
            only_score_pruned_tokens: false,
        }
    }
}

impl TokenPruningConfig {
    /// The constructor's checks.
    pub fn new(ratio: f32, weight: f32, only_score_pruned_tokens: bool) -> Result<TokenPruningConfig, String> {
        if !(1.0..=MAX_TOKENS_FREQ_RATIO_THRESHOLD).contains(&ratio) {
            return Err(format!(
                "[tokens_freq_ratio_threshold] must be between [1] and [{}], got {}",
                MAX_TOKENS_FREQ_RATIO_THRESHOLD as i32,
                java_float(ratio)
            ));
        }
        if !(0.0..=1.0).contains(&weight) {
            return Err("[tokens_weight_threshold] must be between 0 and 1".to_string());
        }
        Ok(TokenPruningConfig { tokens_freq_ratio_threshold: ratio, tokens_weight_threshold: weight, only_score_pruned_tokens })
    }

    /// toXContent: both thresholds, the flag when set.
    fn to_json(self) -> Value {
        let mut o = Map::new();
        o.insert("tokens_freq_ratio_threshold".into(), float_value(self.tokens_freq_ratio_threshold));
        o.insert("tokens_weight_threshold".into(), float_value(self.tokens_weight_threshold));
        if self.only_score_pruned_tokens {
            o.insert("only_score_pruned_tokens".into(), true.into());
        }
        Value::Object(o)
    }
}

/// SparseVectorIndexOptions: whether queries prune their tokens, and how.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SparseVectorIndexOptions {
    pub prune: Option<bool>,
    pub pruning_config: Option<TokenPruningConfig>,
}

impl SparseVectorIndexOptions {
    /// DEFAULT_PRUNING_INDEX_OPTIONS, the default of indices of this
    /// version (getDefaultIndexOptions)
    pub fn default_options() -> SparseVectorIndexOptions {
        SparseVectorIndexOptions { prune: Some(true), pruning_config: Some(TokenPruningConfig::default()) }
    }

    /// The constructor's check.
    fn new(prune: Option<bool>, pruning_config: Option<TokenPruningConfig>) -> Result<SparseVectorIndexOptions, String> {
        if pruning_config.is_some() && prune != Some(true) {
            return Err("[index_options] field [pruning_config] should only be set if [prune] is set to true".to_string());
        }
        Ok(SparseVectorIndexOptions { prune, pruning_config })
    }

    /// IndexOptions.toXContent: the object of toXContentFragment's fields.
    fn to_json(self) -> Value {
        let mut o = Map::new();
        if let Some(p) = self.prune {
            o.insert("prune".into(), p.into());
        }
        if let Some(c) = self.pruning_config {
            o.insert("pruning_config".into(), c.to_json());
        }
        Value::Object(o)
    }
}

/// The parameters of a sparse_vector field beyond FieldMapping's `store`.
#[derive(Clone, Debug, PartialEq)]
pub struct SparseVector {
    /// the effective index options (the default when not given or null)
    pub index_options: SparseVectorIndexOptions,
    /// `store` as the mapping gives it; when not given, FieldMapping's
    /// store takes index.mapping.exclude_source_vectors
    /// (Mapping::apply_index_defaults)
    pub store_given: Option<bool>,
}

impl SparseVector {
    /// FieldMapper.Builder.toXContent in getParameters order after `store`
    /// and `meta`, which the caller writes: `index_options` when not the
    /// default (indexOptionsSerializerCheck).
    pub fn write_params(&self, include_defaults: bool, put: &mut impl FnMut(&str, Value)) {
        // Builder.indexOptionsSerializerCheck
        if include_defaults || self.index_options != SparseVectorIndexOptions::default_options() {
            put("index_options", self.index_options.to_json());
        }
    }
}

/// PARSER's context validator (notInMultiFields).
pub(super) fn not_in_multi_fields(name: &str) -> MappingError {
    mpe(format!("Field [{name}] of type [sparse_vector] can't be used in multifields"))
}

/// A value INDEX_OPTIONS_PARSER and TokenPruningConfig.PARSER read with
/// declareBoolean / declareFloat (a number, or a string they parse).
/// The causes of a parser failure, outermost first (type, message).
type Chain = Vec<(&'static str, String)>;

const XCONTENT: &str = "x_content_parse_exception";

/// The XContentParseException of a value of a type the field does not
/// take (FieldParser.assertSupports), at the map parser's location.
fn unsupported_token(parser: &str, key: &str, v: &Value) -> Chain {
    let token = match v {
        Value::Null => "VALUE_NULL",
        Value::Bool(_) => "VALUE_BOOLEAN",
        Value::Number(_) => "VALUE_NUMBER",
        Value::String(_) => "VALUE_STRING",
        Value::Array(_) => "START_ARRAY",
        Value::Object(_) => "START_OBJECT",
    };
    vec![(XCONTENT, format!("[0:0] [{parser}] {key} doesn't support values of type: {token}"))]
}

/// A field parser's failure, as ObjectParser wraps it.
fn field_failure(parser: &str, key: &str, mut cause: Chain) -> Chain {
    cause.insert(0, (XCONTENT, format!("[0:0] [{parser}] failed to parse field [{key}]")));
    cause
}

/// ConstructingObjectParser.buildTarget's failure.
fn build_failure(parser: &str, message: String) -> Chain {
    vec![
        (XCONTENT, format!("Failed to build [{parser}] after last required field arrived")),
        ("illegal_argument_exception", message),
    ]
}

/// declareBoolean: a boolean, or the text of one (Booleans.parseBoolean).
fn boolean_field(parser: &str, key: &str, v: &Value) -> Result<bool, Chain> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::String(s) if s == "true" || s == "false" => Ok(s == "true"),
        Value::String(s) => Err(field_failure(
            parser,
            key,
            vec![(
                "illegal_argument_exception",
                format!("Failed to parse value [{s}] as only [true] or [false] are allowed."),
            )],
        )),
        other => Err(unsupported_token(parser, key, other)),
    }
}

/// declareFloat: a number, or text Float.parseFloat reads.
fn float_field(parser: &str, key: &str, v: &Value) -> Result<f32, Chain> {
    match v {
        Value::Number(n) => Ok(n.as_f64().unwrap_or(f64::NAN) as f32),
        Value::String(s) => crate::java_fmt::java_parse_float(s).map_err(|e| {
            let message = match e {
                crate::java_fmt::JavaNumberError::Format(m) | crate::java_fmt::JavaNumberError::Unsupported(m) => m,
            };
            field_failure(parser, key, vec![("number_format_exception", message)])
        }),
        other => Err(unsupported_token(parser, key, other)),
    }
}

/// TokenPruningConfig.PARSER (a ConstructingObjectParser of three
/// optional arguments: built when the last of them arrives, else once
/// the object ends).
fn parse_pruning_config(map: &Map<String, Value>) -> Result<TokenPruningConfig, Chain> {
    const NAME: &str = "pruning_config";
    let mut args: [Option<Value>; 3] = [None, None, None];
    let mut ratio = None;
    let mut weight = None;
    let mut only = None;
    let build = |ratio: Option<f32>, weight: Option<f32>, only: Option<bool>| {
        TokenPruningConfig::new(
            ratio.unwrap_or(DEFAULT_TOKENS_FREQ_RATIO_THRESHOLD),
            weight.unwrap_or(DEFAULT_TOKENS_WEIGHT_THRESHOLD),
            only.unwrap_or(false),
        )
        .map_err(|m| build_failure(NAME, m))
    };
    let mut built = None;
    for (k, v) in map {
        let slot = match k.as_str() {
            "tokens_freq_ratio_threshold" => {
                ratio = Some(float_field(NAME, k, v)?);
                0
            }
            "tokens_weight_threshold" => {
                weight = Some(float_field(NAME, k, v)?);
                1
            }
            "only_score_pruned_tokens" => {
                only = Some(boolean_field(NAME, k, v)?);
                2
            }
            _ => return Err(vec![(XCONTENT, format!("[0:0] [{NAME}] unknown field [{k}]"))]),
        };
        args[slot] = Some(v.clone());
        if built.is_none() && args.iter().all(Option::is_some) {
            built = Some(build(ratio, weight, only).map_err(|c| field_failure(NAME, k, c))?);
        }
    }
    match built {
        Some(c) => Ok(c),
        None => build(ratio, weight, only),
    }
}

/// parseIndexOptions: XContentMapValues.nodeMapValue, then
/// INDEX_OPTIONS_PARSER over the map (a ConstructingObjectParser of two
/// optional arguments, at the map parser's location [0:0]); its failures
/// as MapperService wraps them.
fn parse_index_options(v: &Value) -> Result<SparseVectorIndexOptions, MappingError> {
    const NAME: &str = "index_options";
    let wrap = |chain: Chain| {
        let (cause_type, message) = chain[0].clone();
        MappingError {
            error_type: "mapper_parsing_exception",
            reason: format!("Failed to parse mapping: {message}"),
            cause_type,
            nested: chain[1..].to_vec(),
            detail: None,
        }
    };
    let Value::Object(map) = v else {
        return Err(wrap(vec![(
            "parse_exception",
            format!("{NAME} should be a map but was of type: class {}", super::java_class_name(v)),
        )]));
    };
    let mut prune = None;
    let mut config = None;
    let mut seen = [false, false];
    let mut built = None;
    for (k, v) in map {
        match k.as_str() {
            "prune" => {
                prune = Some(boolean_field(NAME, k, v).map_err(wrap)?);
                seen[0] = true;
            }
            "pruning_config" => {
                let Value::Object(c) = v else {
                    return Err(wrap(unsupported_token(NAME, k, v)));
                };
                config = Some(parse_pruning_config(c).map_err(|chain| wrap(field_failure(NAME, k, chain)))?);
                seen[1] = true;
            }
            _ => return Err(wrap(vec![(XCONTENT, format!("[0:0] [{NAME}] unknown field [{k}]"))])),
        }
        if built.is_none() && seen.iter().all(|s| *s) {
            built = Some(
                SparseVectorIndexOptions::new(prune, config)
                    .map_err(|m| wrap(field_failure(NAME, k, build_failure(NAME, m))))?,
            );
        }
    }
    match built {
        Some(o) => Ok(o),
        None => SparseVectorIndexOptions::new(prune, config).map_err(|m| wrap(build_failure(NAME, m))),
    }
}

/// FieldMapper.Builder.parse with the sparse_vector builder's parameters
/// for a field named `name` at `full`.
pub(super) fn parse(full: &str, name: &str, obj: &Map<String, Value>, pending: &mut Pending) -> Result<FieldMapping, MappingError> {
    let seq = pending.next_seq();
    let mut multi_fields = Vec::new();
    let mut source_keep = None;
    let mut copy_to = Vec::new();
    // the store parameter's default: index.mapping.exclude_source_vectors
    // (true on indices of this version)
    let mut store = true;
    let mut store_given = None;
    let mut index_options = None;
    let mut meta = None;
    for (k, v) in obj {
        if builder_param(k, v, full, name, false, &mut multi_fields, &mut source_keep, &mut copy_to, pending)? {
            continue;
        }
        let k = k.as_str();
        if !PARAMS.contains(&k) {
            return Err(mpe(format!("unknown parameter [{k}] on mapper [{name}] of type [sparse_vector]")));
        }
        // index_options accepts null (the default)
        if v.is_null() && k != "index_options" {
            return Err(mpe(format!("[{k}] on mapper [{name}] of type [sparse_vector] must not have a [null] value")));
        }
        match k {
            "store" => {
                store = bool_param(v, k)?;
                store_given = Some(store);
            }
            "index_options" => {
                index_options = match v {
                    Value::Null => None,
                    other => Some(parse_index_options(other)?),
                }
            }
            _ => meta = parse_meta(name, v)?,
        }
    }
    multi_fields.sort_by(|a: &FieldMapping, b: &FieldMapping| a.full_path.encode_utf16().cmp(b.full_path.encode_utf16()));
    Ok(FieldMapping {
        full_path: full.to_string(),
        kind: LeafKind::SparseVector(Box::new(SparseVector {
            index_options: index_options.unwrap_or_else(SparseVectorIndexOptions::default_options),
            store_given,
        })),
        index: true,
        doc_values: false,
        store,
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

#[cfg(test)]
mod tests {
    use crate::mapping::{Mapper, Mapping, MappingError};
    use crate::mapping_source::mapping_source;
    use serde_json::{json, Value};

    fn parse(def: Value) -> Result<Mapping, MappingError> {
        let mut m = Mapping::parse(&json!({"properties": {"a": def}}))?;
        m.apply_index_defaults();
        Ok(m)
    }

    fn serialized(def: Value) -> Value {
        mapping_source(&parse(def).unwrap())["_doc"]["properties"]["a"].clone()
    }

    fn chain(def: Value) -> Vec<String> {
        let e = parse(def).unwrap_err();
        let mut out = vec![e.reason, e.cause_type.to_string()];
        out.extend(e.nested.into_iter().map(|(t, m)| format!("{t}: {m}")));
        out
    }

    #[test]
    fn store_defaults_to_the_exclude_source_vectors_setting() {
        let m = parse(json!({"type": "sparse_vector"})).unwrap();
        let Some(Mapper::Leaf(f)) = m.root.properties.get("a") else { panic!("not a field") };
        assert!(f.store && f.index && !f.doc_values);
        assert_eq!(m.synthetic_vector_field_list(), vec!["a".to_string()]);
        assert_eq!(serialized(json!({"type": "sparse_vector"})), json!({"type": "sparse_vector"}));
        assert_eq!(
            serialized(json!({"type": "sparse_vector", "store": false})),
            json!({"type": "sparse_vector", "store": false})
        );
        // a field that is not stored stays in the stored source
        assert!(parse(json!({"type": "sparse_vector", "store": false})).unwrap().synthetic_vector_field_list().is_empty());
        // index.mapping.exclude_source_vectors false: neither stored nor
        // left out, and `store: true` is written
        for (def, stored, echo) in [
            (json!({"type": "sparse_vector"}), false, json!({"type": "sparse_vector"})),
            (json!({"type": "sparse_vector", "store": true}), true, json!({"type": "sparse_vector", "store": true})),
        ] {
            let mut m = Mapping::parse(&json!({"properties": {"a": def}})).unwrap();
            m.param_defaults.exclude_source_vectors = false;
            m.apply_index_defaults();
            assert_eq!(m.lookup("a").unwrap().store, stored);
            assert!(m.synthetic_vector_field_list().is_empty());
            assert_eq!(mapping_source(&m)["_doc"]["properties"]["a"], echo);
        }
        // index options other than the default are written
        assert_eq!(
            serialized(json!({"type": "sparse_vector", "index_options": {"prune": false}})),
            json!({"type": "sparse_vector", "index_options": {"prune": false}})
        );
        assert_eq!(
            serialized(json!({"type": "sparse_vector", "index_options": {"prune": true, "pruning_config": {"tokens_weight_threshold": "0.5"}}})),
            json!({"type": "sparse_vector", "index_options": {"prune": true, "pruning_config": {"tokens_freq_ratio_threshold": 5.0, "tokens_weight_threshold": 0.5}}})
        );
    }

    #[test]
    fn index_options_fail_as_their_parsers_do() {
        assert_eq!(
            chain(json!({"type": "sparse_vector", "index_options": {"prune": false, "pruning_config": {}}})),
            vec![
                "Failed to parse mapping: [0:0] [index_options] failed to parse field [pruning_config]",
                "x_content_parse_exception",
                "x_content_parse_exception: Failed to build [index_options] after last required field arrived",
                "illegal_argument_exception: [index_options] field [pruning_config] should only be set if [prune] is set to true",
            ]
        );
        assert_eq!(
            chain(json!({"type": "sparse_vector", "index_options": {"pruning_config": {"tokens_weight_threshold": 0.5}}})),
            vec![
                "Failed to parse mapping: Failed to build [index_options] after last required field arrived",
                "x_content_parse_exception",
                "illegal_argument_exception: [index_options] field [pruning_config] should only be set if [prune] is set to true",
            ]
        );
        assert_eq!(
            chain(json!({"type": "sparse_vector", "index_options": {"prune": true, "pruning_config": {"tokens_freq_ratio_threshold": 500}}})),
            vec![
                "Failed to parse mapping: [0:0] [index_options] failed to parse field [pruning_config]",
                "x_content_parse_exception",
                "x_content_parse_exception: Failed to build [pruning_config] after last required field arrived",
                "illegal_argument_exception: [tokens_freq_ratio_threshold] must be between [1] and [100], got 500.0",
            ]
        );
        assert_eq!(
            chain(json!({"type": "sparse_vector", "index_options": {"prune": true, "pruning_config": {"tokens_weight_threshold": "abc"}}})),
            vec![
                "Failed to parse mapping: [0:0] [index_options] failed to parse field [pruning_config]",
                "x_content_parse_exception",
                "x_content_parse_exception: [0:0] [pruning_config] failed to parse field [tokens_weight_threshold]",
                "number_format_exception: For input string: \"abc\"",
            ]
        );
        assert_eq!(
            chain(json!({"type": "sparse_vector", "index_options": {"foo": 1}})),
            vec!["Failed to parse mapping: [0:0] [index_options] unknown field [foo]", "x_content_parse_exception"]
        );
        assert_eq!(
            chain(json!({"type": "sparse_vector", "index_options": {"prune": null}})),
            vec![
                "Failed to parse mapping: [0:0] [index_options] prune doesn't support values of type: VALUE_NULL",
                "x_content_parse_exception"
            ]
        );
        assert_eq!(
            chain(json!({"type": "sparse_vector", "index_options": {"prune": "maybe"}})),
            vec![
                "Failed to parse mapping: [0:0] [index_options] failed to parse field [prune]",
                "x_content_parse_exception",
                "illegal_argument_exception: Failed to parse value [maybe] as only [true] or [false] are allowed.",
            ]
        );
        assert_eq!(
            chain(json!({"type": "sparse_vector", "index_options": 5})),
            vec![
                "Failed to parse mapping: index_options should be a map but was of type: class java.lang.Integer",
                "parse_exception"
            ]
        );
        assert_eq!(
            parse(json!({"type": "keyword", "fields": {"s": {"type": "sparse_vector"}}})).unwrap_err().reason,
            "Failed to parse mapping: Field [s] of type [sparse_vector] can't be used in multifields"
        );
    }
}
