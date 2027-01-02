// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/similarity/SimilarityService.java
//   server/src/main/java/org/elasticsearch/index/similarity/SimilarityProviders.java
//   server/src/main/java/org/elasticsearch/lucene/similarity/LegacyBM25Similarity.java
//   server/src/main/java/org/elasticsearch/common/settings/IndexScopedSettings.java
//     (the index.similarity. group setting's validator)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port

//! An index's similarities (SimilarityService): the ones its
//! `index.similarity.<name>.*` settings define, BM25 and boolean, and the
//! default its fields score with.

use std::collections::BTreeMap;

use core_codec_lucene::search::{FieldSimilarity, PerFieldSimilarity};
use es_codec::index_metadata::SettingValue;

use crate::analysis::{AnalysisError, ComponentSettings};

/// IndexModule.SIMILARITY_SETTINGS_PREFIX, with its dot.
pub const SIMILARITY_SETTINGS_PREFIX: &str = "index.similarity.";

/// SimilarityService.BUILT_IN: the types a definition may name.
pub const BUILT_IN: [&str; 8] = ["BM25", "boolean", "DFR", "IB", "LMDirichlet", "LMJelinekMercer", "DFI", "scripted"];

/// SimilarityService.DEFAULT_SIMILARITY
pub const DEFAULT_SIMILARITY: &str = "BM25";

/// SimilarityProviders.DISCOUNT_OVERLAPS
const DISCOUNT_OVERLAPS: &str = "discount_overlaps";

/// The similarities of an index: those its settings define, by name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IndexSimilarities {
    custom: BTreeMap<String, FieldSimilarity>,
}

impl IndexSimilarities {
    /// The IndexScopedSettings validation of the `index.similarity.` group
    /// setting, then the SimilarityService constructor over the index's
    /// settings (every setting of the index: only `index.similarity.*` is
    /// read).
    pub fn build(settings: &BTreeMap<String, SettingValue>) -> Result<IndexSimilarities, AnalysisError> {
        let groups = groups(settings)?;
        if groups.is_empty() {
            return Ok(IndexSimilarities::default());
        }
        // the group setting's validator: no built-in name is redefined
        if let Some(key) = BUILT_IN.iter().find(|k| groups.iter().any(|(n, _)| n == *k)) {
            return Err(AnalysisError::iae(format!("illegal value for [index.similarity.{key}] cannot redefine built-in similarity")));
        }
        let mut custom = BTreeMap::new();
        for (name, s) in &groups {
            if BUILT_IN.contains(&name.as_str()) {
                return Err(AnalysisError::iae(format!("Cannot redefine built-in Similarity [{name}]")));
            }
            let Some(type_name) = crate::analysis::get(s, "type") else {
                return Err(AnalysisError::iae(format!("Similarity [{name}] must have an associated type")));
            };
            if !BUILT_IN.contains(&type_name.as_ref()) {
                return Err(AnalysisError::iae(format!("Unknown Similarity type [{type_name}] for [{name}]")));
            }
            let similarity = match type_name.as_ref() {
                "BM25" => bm25(s)?,
                "boolean" => {
                    assert_settings_subset_of("boolean", s, &[])?;
                    FieldSimilarity::Boolean
                }
                // the other built-in types (DFR, IB, LMDirichlet,
                // LMJelinekMercer, DFI, scripted) are not ported yet
                other => {
                    return Err(AnalysisError::NotSupported(format!(
                        "similarity [{name}] of type [{other}] is not supported yet"
                    )))
                }
            };
            // validateSimilarity holds for BM25 and boolean whatever their
            // parameters (scores are never negative, never decrease with
            // the frequency and never increase with the norm); only the
            // types above wrap in NonNegativeScoresSimilarity
            custom.insert(name.clone(), similarity);
        }
        Ok(IndexSimilarities { custom })
    }

    /// Whether the settings define no similarity.
    pub fn is_empty(&self) -> bool {
        self.custom.is_empty()
    }

    /// SimilarityService.getSimilarity: a similarity the settings define,
    /// else BM25 or boolean (DEFAULTS); None for another name.
    pub fn get(&self, name: &str) -> Option<FieldSimilarity> {
        match name {
            // DEFAULTS replace a definition of the same name (one the
            // validation already refuses)
            "BM25" => Some(legacy_bm25(1.2, 0.75, true)),
            "boolean" => Some(FieldSimilarity::Boolean),
            _ => self.custom.get(name).copied(),
        }
    }

    /// SimilarityService.getDefaultSimilarity: the one named `default`,
    /// else BM25.
    pub fn default_similarity(&self) -> FieldSimilarity {
        self.custom.get("default").copied().unwrap_or(legacy_bm25(1.2, 0.75, true))
    }

    /// SimilarityService.similarity with a field lookup
    /// (PerFieldSimilarity): each field's similarity, by its Lucene field
    /// name, else the default.
    pub fn per_field(&self, fields: impl IntoIterator<Item = (String, FieldSimilarity)>) -> PerFieldSimilarity {
        PerFieldSimilarity { default: self.default_similarity(), fields: fields.into_iter().collect() }
    }
}

/// LegacyBM25Similarity(k1, b, discountOverlaps): BM25Similarity's
/// scorer handed boost * (1 + k1) (float arithmetic).
fn legacy_bm25(k1: f32, b: f32, discount_overlaps: bool) -> FieldSimilarity {
    FieldSimilarity::Bm25 { k1, b, discount_overlaps, boost: 1f32 + k1 }
}

/// SimilarityProviders.createBM25Similarity, then the BM25Similarity
/// constructor's checks.
fn bm25(s: &ComponentSettings) -> Result<FieldSimilarity, AnalysisError> {
    assert_settings_subset_of("BM25", s, &["k1", "b", DISCOUNT_OVERLAPS])?;
    let k1 = get_as_float(s, "k1", 1.2)?;
    let b = get_as_float(s, "b", 0.75)?;
    let discount_overlaps = crate::analysis::get_as_boolean(s, DISCOUNT_OVERLAPS, true)?;
    if !k1.is_finite() || k1 < 0.0 {
        return Err(AnalysisError::iae(format!(
            "illegal k1 value: {}, must be a non-negative finite value",
            crate::java_fmt::java_float(k1)
        )));
    }
    if b.is_nan() || !(0.0..=1.0).contains(&b) {
        return Err(AnalysisError::iae(format!("illegal b value: {}, must be between 0 and 1", crate::java_fmt::java_float(b))));
    }
    Ok(legacy_bm25(k1, b, discount_overlaps))
}

/// SimilarityProviders.assertSettingsIsSubsetOf for an index created by
/// this version: the settings besides `type` the type does not read, as
/// a HashSet prints them.
fn assert_settings_subset_of(type_name: &str, s: &ComponentSettings, supported: &[&str]) -> Result<(), AnalysisError> {
    let unknown: Vec<&str> = s.keys().map(String::as_str).filter(|k| *k != "type" && !supported.contains(k)).collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let order = core_codec_lucene::java_hash::hash_map_order(&unknown);
    let listed: Vec<&str> = order.into_iter().map(|i| unknown[i]).collect();
    Err(AnalysisError::iae(format!("Unknown settings for similarity of type [{type_name}]: [{}]", listed.join(", "))))
}

/// Settings.getAsFloat (Float.parseFloat)
fn get_as_float(s: &ComponentSettings, key: &str, default: f32) -> Result<f32, AnalysisError> {
    let Some(v) = crate::analysis::get(s, key) else { return Ok(default) };
    crate::java_fmt::java_parse_float(&v).map_err(|_| AnalysisError::Settings {
        reason: format!("Failed to parse float setting [{key}] with value [{v}]"),
        number_format: Some(format!("For input string: \"{v}\"")),
    })
}

/// Settings.getGroups over the settings below `index.similarity.` (as the
/// group setting's validator reads them: the prefix already taken off),
/// in the order its HashMap iterates them. A key with no group is a
/// SettingsException.
fn groups(settings: &BTreeMap<String, SettingValue>) -> Result<Vec<(String, ComponentSettings)>, AnalysisError> {
    let mut groups: BTreeMap<String, ComponentSettings> = BTreeMap::new();
    for (key, value) in settings.range(SIMILARITY_SETTINGS_PREFIX.to_string()..) {
        let Some(rest) = key.strip_prefix(SIMILARITY_SETTINGS_PREFIX) else { break };
        let Some((name, sub)) = rest.split_once('.') else {
            return Err(AnalysisError::Settings {
                reason: format!("Failed to get setting group for [] setting prefix and setting [{rest}] because of a missing '.'"),
                number_format: None,
            });
        };
        groups.entry(name.to_string()).or_default().insert(sub.to_string(), value.clone());
    }
    let keys: Vec<&str> = groups.keys().map(String::as_str).collect();
    let order = core_codec_lucene::java_hash::hash_map_order(&keys);
    let mut entries: Vec<Option<(String, ComponentSettings)>> = groups.into_iter().map(Some).collect();
    Ok(order.into_iter().map(|i| entries[i].take().expect("each index once")).collect())
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    fn build(pairs: &[(&str, &str)]) -> Result<IndexSimilarities, AnalysisError> {
        let settings: BTreeMap<String, SettingValue> =
            pairs.iter().map(|(k, v)| (k.to_string(), SettingValue::Str(v.to_string()))).collect();
        IndexSimilarities::build(&settings)
    }

    fn reason(pairs: &[(&str, &str)]) -> String {
        match build(pairs).unwrap_err() {
            AnalysisError::IllegalArgument(r) | AnalysisError::NotSupported(r) => r,
            AnalysisError::Settings { reason, .. } => reason,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn definitions() {
        let s = build(&[
            ("index.similarity.my.type", "BM25"),
            ("index.similarity.my.k1", "2.0"),
            ("index.similarity.my.b", "0.5"),
            ("index.similarity.nodo.type", "BM25"),
            ("index.similarity.nodo.discount_overlaps", "false"),
            ("index.similarity.bool.type", "boolean"),
            ("index.number_of_shards", "1"),
        ])
        .unwrap();
        assert_eq!(s.get("my"), Some(FieldSimilarity::Bm25 { k1: 2.0, b: 0.5, discount_overlaps: true, boost: 3.0 }));
        assert_eq!(s.get("nodo"), Some(FieldSimilarity::Bm25 { k1: 1.2, b: 0.75, discount_overlaps: false, boost: 2.2 }));
        assert_eq!(s.get("bool"), Some(FieldSimilarity::Boolean));
        assert_eq!(s.get("boolean"), Some(FieldSimilarity::Boolean));
        assert_eq!(s.get("DFR"), None);
        assert_eq!(s.get("nope"), None);
        assert_eq!(s.default_similarity(), FieldSimilarity::bm25(2.2));
        let d = build(&[("index.similarity.default.type", "boolean")]).unwrap();
        assert_eq!(d.default_similarity(), FieldSimilarity::Boolean);
        assert!(build(&[]).unwrap().is_empty());
    }

    /// The similarity of each Lucene field, as ES2 (9.6.0) scores them:
    /// search_as_you_type shares its own with its prefix and shingle
    /// fields; multi-fields, a text field's index_phrases field and a
    /// flattened field keep the default.
    #[test]
    fn per_field() {
        use crate::analysis::IndexAnalyzers;
        use crate::mapping::Mapping;
        use serde_json::json;
        use std::sync::Arc;
        let settings: BTreeMap<String, SettingValue> = [("index.similarity.my.type", "BM25"), ("index.similarity.my.k1", "2")]
            .iter()
            .map(|(k, v)| (k.to_string(), SettingValue::Str(v.to_string())))
            .collect();
        let analysis = Arc::new(IndexAnalyzers::build(&settings, "i").unwrap());
        let mapping = Mapping::parse_with(
            &json!({"properties": {
                "t": {"type": "text", "similarity": "boolean", "index_phrases": true, "fields": {"raw": {"type": "keyword"}}},
                "s": {"type": "search_as_you_type", "similarity": "my", "max_shingle_size": 2},
                "fl": {"type": "flattened", "similarity": "boolean"},
                "k": {"type": "keyword", "similarity": "BM25"},
                "o": {"properties": {"k": {"type": "keyword", "similarity": "boolean"}}}
            }}),
            &analysis,
        )
        .unwrap();
        let per_field = mapping.similarity().unwrap();
        let my = FieldSimilarity::Bm25 { k1: 2.0, b: 0.75, discount_overlaps: true, boost: 3.0 };
        assert_eq!(per_field.get("t"), FieldSimilarity::Boolean);
        assert_eq!(per_field.get("o.k"), FieldSimilarity::Boolean);
        for f in ["s", "s._index_prefix", "s._2gram"] {
            assert_eq!(per_field.get(f), my, "{f}");
        }
        for f in ["t.raw", "t._index_phrase", "fl", "fl._keyed", "k", "s._3gram"] {
            assert_eq!(per_field.get(f), FieldSimilarity::bm25(2.2), "{f}");
        }
        // every field with the default BM25: no per-field similarity
        let plain = Mapping::parse(&json!({"properties": {"k": {"type": "keyword", "similarity": "BM25"}}})).unwrap();
        assert!(plain.similarity().is_none());
        let unknown = Mapping::parse(&json!({"properties": {"t": {"type": "text", "similarity": "my"}}})).unwrap_err();
        assert_eq!(unknown.reason, "Failed to parse mapping: Unknown Similarity type [my] for field [t]");
    }

    /// The failures ES2 (9.6.0) gives at index creation.
    #[test]
    fn failures() {
        assert_eq!(reason(&[("index.similarity.x.k1", "1")]), "Similarity [x] must have an associated type");
        assert_eq!(reason(&[("index.similarity.x.type", "foo")]), "Unknown Similarity type [foo] for [x]");
        assert_eq!(reason(&[("index.similarity.BM25.type", "BM25")]), "illegal value for [index.similarity.BM25] cannot redefine built-in similarity");
        assert_eq!(reason(&[("index.similarity.x.type", "BM25"), ("index.similarity.x.zz", "1")]), "Unknown settings for similarity of type [BM25]: [zz]");
        assert_eq!(reason(&[("index.similarity.x.type", "BM25"), ("index.similarity.x.k1", "abc")]), "Failed to parse float setting [k1] with value [abc]");
        assert_eq!(reason(&[("index.similarity.x.type", "BM25"), ("index.similarity.x.k1", "-1")]), "illegal k1 value: -1.0, must be a non-negative finite value");
        assert_eq!(reason(&[("index.similarity.x.type", "BM25"), ("index.similarity.x.b", "1.5")]), "illegal b value: 1.5, must be between 0 and 1");
        assert_eq!(reason(&[("index.similarity.x.type", "boolean"), ("index.similarity.x.k1", "1")]), "Unknown settings for similarity of type [boolean]: [k1]");
        assert_eq!(reason(&[("index.similarity.x", "BM25")]), "Failed to get setting group for [] setting prefix and setting [x] because of a missing '.'");
        assert_eq!(
            reason(&[("index.similarity.x.type", "BM25"), ("index.similarity.x.discount_overlaps", "maybe")]),
            "Failed to parse value [maybe] as only [true] or [false] are allowed."
        );
    }
}
