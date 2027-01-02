// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/similarity/SimilarityService.java
//   server/src/main/java/org/elasticsearch/index/similarity/SimilarityProviders.java
//   server/src/main/java/org/elasticsearch/index/similarity/ScriptedSimilarityProvider.java
//   server/src/main/java/org/elasticsearch/lucene/similarity/LegacyBM25Similarity.java
//   server/src/main/java/org/elasticsearch/common/settings/IndexScopedSettings.java
//     (the index.similarity. group setting's validator)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// The Lucene constructors' parameter checks it applies (NormalizationH1, H2, H3,
// Z, LMDirichletSimilarity, LMJelinekMercerSimilarity) are ported with the
// similarities in core-codec-lucene's similarities.rs. A scripted similarity's
// scripts are compiled where the node's script service is (es-rest registers
// the compiler with set_scripted_compiler).

//! An index's similarities (SimilarityService): the ones its
//! `index.similarity.<name>.*` settings define, BM25 and boolean, and the
//! default its fields score with.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use core_codec_lucene::explain::{ExplValue, Explanation};
use core_codec_lucene::search::{FieldSimilarity, PerFieldSimilarity, SimScorer};
use core_codec_lucene::similarities::{
    AfterEffect, BaseSimilarity, BasicModel, Distribution, Independence, Lambda, Normalization,
};
use core_codec_lucene::reader::BoxErr;
use core_codec_lucene::scripted_similarity::ScriptedSimilarity;
use core_codec_lucene::statistics::{FieldStats, TermStats};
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

/// Settings.getAsSettings: the settings below `prefix.`, without it.
fn sub_settings(s: &ComponentSettings, prefix: &str) -> ComponentSettings {
    let dotted = format!("{prefix}.");
    s.iter().filter_map(|(k, v)| k.strip_prefix(&dotted).map(|k| (k.to_string(), v.clone()))).collect()
}

/// ScriptedSimilarityProvider's compilation of a scripted similarity's
/// scripts: Script.parse of its `script` settings (and of its
/// `weight_script` settings, when they hold any), then ScriptService.compile
/// in the similarity (and similarity_weight) context.
pub type ScriptedCompiler =
    fn(script: &ComponentSettings, weight_script: Option<&ComponentSettings>, discount_overlaps: bool) -> Result<ScriptedSimilarity, AnalysisError>;

/// A script's failure as the index's similarities report it.
pub type ScriptFailure = fn(BoxErr) -> AnalysisError;

static SCRIPTED: OnceLock<(ScriptedCompiler, ScriptFailure)> = OnceLock::new();

/// The node's compiler of scripted similarities (set once, when the node
/// starts).
pub fn set_scripted_compiler(compile: ScriptedCompiler, failure: ScriptFailure) {
    let _ = SCRIPTED.set((compile, failure));
}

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
                "DFR" => dfr(s)?,
                "IB" => ib(s)?,
                "DFI" => {
                    assert_settings_subset_of("DFI", s, &["independence_measure"])?;
                    FieldSimilarity::Base(BaseSimilarity::Dfi { independence: parse_independence(s)? })
                }
                "LMDirichlet" => {
                    assert_settings_subset_of("LMDirichlet", s, &["mu"])?;
                    let mu = get_as_float(s, "mu", 2000.0)?;
                    if !mu.is_finite() || mu < 0.0 {
                        return Err(AnalysisError::iae(format!(
                            "illegal mu value: {}, must be a non-negative finite value",
                            crate::java_fmt::java_float(mu)
                        )));
                    }
                    FieldSimilarity::Base(BaseSimilarity::LmDirichlet { mu })
                }
                "LMJelinekMercer" => {
                    assert_settings_subset_of("LMJelinekMercer", s, &["lambda"])?;
                    let lambda = get_as_float(s, "lambda", 0.1)?;
                    if lambda.is_nan() || lambda <= 0.0 || lambda > 1.0 {
                        return Err(AnalysisError::iae("lambda must be in the range (0 .. 1]"));
                    }
                    FieldSimilarity::Base(BaseSimilarity::LmJelinekMercer { lambda })
                }
                // ScriptedSimilarityProvider (no check of unknown settings)
                _ => {
                    let discount_overlaps = crate::analysis::get_as_boolean(s, DISCOUNT_OVERLAPS, true)?;
                    let Some((compile, _)) = SCRIPTED.get() else {
                        return Err(AnalysisError::NotSupported(format!(
                            "similarity [{name}] of type [scripted] is not supported without a script service"
                        )));
                    };
                    let script = sub_settings(s, "script");
                    let weight_script = sub_settings(s, "weight_script");
                    let weight_script = (!weight_script.is_empty()).then_some(&weight_script);
                    FieldSimilarity::Scripted(Arc::new(compile(&script, weight_script, discount_overlaps)?))
                }
            };
            // validateSimilarity; of the built-in types only the scripted
            // one wraps in NonNegativeScoresSimilarity (its scorer)
            validate_similarity(&similarity)?;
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
            _ => self.custom.get(name).cloned(),
        }
    }

    /// SimilarityService.getDefaultSimilarity: the one named `default`,
    /// else BM25.
    pub fn default_similarity(&self) -> FieldSimilarity {
        self.custom.get("default").cloned().unwrap_or(legacy_bm25(1.2, 0.75, true))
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

/// The keys of SimilarityProviders' Map.of tables as their keySet prints
/// them (a Map.of iterates in an order salted per JVM start; this is the
/// order a 9.6.0 node printed, DIVERGENCES D-0014).
const BASIC_MODELS: [&str; 4] = ["in", "g", "ine", "if"];
const AFTER_EFFECTS: [&str; 2] = ["l", "b"];
const INDEPENDENCE_MEASURES: [&str; 3] = ["standardized", "saturated", "chisquared"];

/// SimilarityProviders.createDfrSimilarity
fn dfr(s: &ComponentSettings) -> Result<FieldSimilarity, AnalysisError> {
    assert_settings_subset_of(
        "DFR",
        s,
        &["basic_model", "after_effect", "normalization", "normalization.h1.c", "normalization.h2.c", "normalization.h3.c", "normalization.z.z"],
    )?;
    // parseBasicModel: a legacy model is refused for an index of this
    // version; no model at all is a null key Map.of rejects
    let basic_model = match crate::analysis::get(s, "basic_model").as_deref() {
        None => return Err(null_key()),
        Some("g") => BasicModel::G,
        Some("if") => BasicModel::IF,
        Some("in") => BasicModel::In,
        Some("ine") => BasicModel::Ine,
        Some(legacy @ ("be" | "d" | "p")) => {
            return Err(AnalysisError::iae(format!("Basic model [{legacy}] isn't supported anymore, please use another model.")))
        }
        Some(other) => {
            return Err(AnalysisError::iae(format!("Unsupported BasicModel [{other}], expected one of [{}]", BASIC_MODELS.join(", "))))
        }
    };
    let after_effect = match crate::analysis::get(s, "after_effect").as_deref() {
        None => return Err(null_key()),
        Some("b") => AfterEffect::B,
        Some("l") => AfterEffect::L,
        Some("no") => return Err(AnalysisError::iae("After effect [no] isn't supported anymore, please use another effect.")),
        Some(other) => {
            return Err(AnalysisError::iae(format!("Unsupported AfterEffect [{other}], expected one of [{}]", AFTER_EFFECTS.join(", "))))
        }
    };
    let normalization = parse_normalization(s)?;
    Ok(FieldSimilarity::Base(BaseSimilarity::Dfr { basic_model, after_effect, normalization }))
}

/// SimilarityProviders.createIBSimilarity
fn ib(s: &ComponentSettings) -> Result<FieldSimilarity, AnalysisError> {
    assert_settings_subset_of(
        "IB",
        s,
        &["distribution", "lambda", "normalization", "normalization.h1.c", "normalization.h2.c", "normalization.h3.c", "normalization.z.z"],
    )?;
    let distribution = match crate::analysis::get(s, "distribution").as_deref() {
        None => return Err(null_key()),
        Some("ll") => Distribution::LL,
        Some("spl") => Distribution::SPL,
        Some(other) => return Err(AnalysisError::iae(format!("Unsupported Distribution [{other}]"))),
    };
    let lambda = match crate::analysis::get(s, "lambda").as_deref() {
        None => return Err(null_key()),
        Some("df") => Lambda::DF,
        Some("ttf") => Lambda::TTF,
        Some(other) => return Err(AnalysisError::iae(format!("Unsupported Lambda [{other}]"))),
    };
    let normalization = parse_normalization(s)?;
    Ok(FieldSimilarity::Base(BaseSimilarity::Ib { distribution, lambda, normalization }))
}

/// SimilarityProviders.parseIndependence
fn parse_independence(s: &ComponentSettings) -> Result<Independence, AnalysisError> {
    match crate::analysis::get(s, "independence_measure").as_deref() {
        None => Err(null_key()),
        Some("standardized") => Ok(Independence::Standardized),
        Some("saturated") => Ok(Independence::Saturated),
        Some("chisquared") => Ok(Independence::ChiSquared),
        Some(other) => Err(AnalysisError::iae(format!(
            "Unsupported IndependenceMeasure [{other}], expected one of [{}]",
            INDEPENDENCE_MEASURES.join(", ")
        ))),
    }
}

/// SimilarityProviders.parseNormalization, then the normalization's
/// constructor checks.
fn parse_normalization(s: &ComponentSettings) -> Result<Normalization, AnalysisError> {
    let non_negative = |name: &str, v: f32| -> Result<f32, AnalysisError> {
        if !v.is_finite() || v < 0.0 {
            return Err(AnalysisError::iae(format!(
                "illegal {name} value: {}, must be a non-negative finite value",
                crate::java_fmt::java_float(v)
            )));
        }
        Ok(v)
    };
    match crate::analysis::get(s, "normalization").as_deref() {
        Some("no") => Ok(Normalization::No),
        Some("h1") => Ok(Normalization::H1 { c: non_negative("c", get_as_float(s, "normalization.h1.c", 1.0)?)? }),
        Some("h2") => Ok(Normalization::H2 { c: non_negative("c", get_as_float(s, "normalization.h2.c", 1.0)?)? }),
        Some("h3") => Ok(Normalization::H3 { mu: non_negative("mu", get_as_float(s, "normalization.h3.c", 800.0)?)? }),
        Some("z") => {
            let z = get_as_float(s, "normalization.z.z", 0.30)?;
            if z.is_nan() || z <= 0.0 || z >= 0.5 {
                return Err(AnalysisError::iae(format!(
                    "illegal z value: {}, must be in the range (0 .. 0.5)",
                    crate::java_fmt::java_float(z)
                )));
            }
            Ok(Normalization::Z { z })
        }
        other => Err(AnalysisError::iae(format!("Unsupported Normalization [{}]", other.unwrap_or("null")))),
    }
}

/// Map.get(null) on a Map.of table (ImmutableCollections.MapN.probe): a
/// NullPointerException with the JDK's helpful message.
fn null_key() -> AnalysisError {
    AnalysisError::Wrapped {
        kind: "null_pointer_exception",
        reason: "Cannot invoke \"Object.hashCode()\" because \"pk\" is null".to_string(),
        cause: None,
    }
}

/// SimilarityService.validateSimilarity: over fixed statistics (1100
/// documents with the field, 3000 tokens, a term in 100 documents 130
/// times, boost 2), scores are never negative, never decrease as the
/// frequency grows (norm of a length of 20) and never increase as the
/// norm grows (frequency 1, lengths 1 to 10).
fn validate_similarity(similarity: &FieldSimilarity) -> Result<(), AnalysisError> {
    let field = FieldStats { doc_count: 1100, sum_doc_freq: 2000, sum_total_term_freq: 3000 };
    let failed = |e: BoxErr| match SCRIPTED.get() {
        Some((_, failure)) => failure(e),
        None => AnalysisError::iae(e.to_string()),
    };
    let scorer = SimScorer::for_stats(similarity.clone(), 2.0, field, &[TermStats { doc_freq: 100, total_term_freq: 130 }])
        .map_err(failed)?
        .expect("a term with documents");
    // the similarity's own scorer: a scripted one's before
    // NonNegativeScoresSimilarity wraps it
    let score = |freq: f32, norm: i64| -> Result<f32, AnalysisError> {
        match scorer.scripted() {
            Some(scripted) => scripted.unwrapped_score(freq, norm).map_err(failed),
            None => Ok(scorer.score(freq, norm)),
        }
    };
    let explain = |freq: i32, norm: i64| -> Result<String, AnalysisError> {
        let freq = Explanation::matched(ExplValue::Int(freq), "term freq", vec![]);
        Ok(match scorer.scripted() {
            Some(scripted) => scripted.unwrapped_explain(&freq, norm).map_err(failed)?,
            None => scorer.explain(freq, norm),
        }
        .to_java_string())
    };
    let state = |length: i64| core_codec_lucene::indexing_chain::InvertState { length, ..Default::default() };
    let norm_of = |length: i64| similarity.compute_norm(core_codec_lucene::indexing_chain::IndexOptions::DocsAndFreqs, &state(length));
    let norm = norm_of(20);
    for freq in 1..=10 {
        if score(freq as f32, norm)? < 0.0 {
            return Err(AnalysisError::iae(format!("Similarities should not return negative scores:\n{}", explain(freq, norm)?)));
        }
    }
    let mut previous = 0f32;
    for freq in 1..=10 {
        let score = score(freq as f32, norm)?;
        if score < previous {
            return Err(AnalysisError::iae(format!(
                "Similarity scores should not decrease when term frequency increases:\n{}\n{}",
                explain(freq - 1, norm)?,
                explain(freq, norm)?
            )));
        }
        previous = score;
    }
    let (mut previous_norm, mut previous) = (0i64, f32::MAX);
    for length in 1..=10 {
        let norm = norm_of(length);
        if (previous_norm as u64) > (norm as u64) {
            // esoteric similarity, skip this check
            break;
        }
        let score = score(1.0, norm)?;
        if score > previous {
            return Err(AnalysisError::iae(format!(
                "Similarity scores should not increase when norm increases:\n{}\n{}",
                explain(1, norm - 1)?,
                explain(1, norm)?
            )));
        }
        previous = score;
        previous_norm = norm;
    }
    Ok(())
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
            AnalysisError::Wrapped { kind, reason, .. } => format!("{kind}: {reason}"),
            other => panic!("{other:?}"),
        }
    }

    /// The failures of the SimilarityBase types ES2 (9.6.0) gives.
    #[test]
    fn base_failures() {
        let x = |pairs: &[(&str, &str)]| {
            let mut all = vec![("index.similarity.x.type", pairs[0].1)];
            all.extend(pairs[1..].iter().map(|(k, v)| (*k, *v)));
            reason(&all)
        };
        let npe = "null_pointer_exception: Cannot invoke \"Object.hashCode()\" because \"pk\" is null";
        let dfr = |m: &str, a: &str, n: &str| {
            let mut p = vec![("", "DFR")];
            if !m.is_empty() {
                p.push(("index.similarity.x.basic_model", m));
            }
            if !a.is_empty() {
                p.push(("index.similarity.x.after_effect", a));
            }
            if !n.is_empty() {
                p.push(("index.similarity.x.normalization", n));
            }
            x(&p)
        };
        assert_eq!(dfr("", "", ""), npe);
        assert_eq!(dfr("be", "b", "h1"), "Basic model [be] isn't supported anymore, please use another model.");
        assert_eq!(dfr("x", "b", "h1"), "Unsupported BasicModel [x], expected one of [in, g, ine, if]");
        assert_eq!(dfr("g", "no", "h1"), "After effect [no] isn't supported anymore, please use another effect.");
        assert_eq!(dfr("g", "x", "h1"), "Unsupported AfterEffect [x], expected one of [l, b]");
        assert_eq!(dfr("g", "b", ""), "Unsupported Normalization [null]");
        let with = |n: &str, k: &str, v: &str| {
            x(&[("", "DFR"), ("index.similarity.x.basic_model", "g"), ("index.similarity.x.after_effect", "b"), ("index.similarity.x.normalization", n), (k, v)])
        };
        assert_eq!(with("h1", "index.similarity.x.normalization.h1.c", "-1"), "illegal c value: -1.0, must be a non-negative finite value");
        assert_eq!(with("z", "index.similarity.x.normalization.z.z", "0.7"), "illegal z value: 0.7, must be in the range (0 .. 0.5)");
        assert_eq!(with("h3", "index.similarity.x.normalization.h3.c", "x"), "Failed to parse float setting [normalization.h3.c] with value [x]");
        assert_eq!(with("h1", "index.similarity.x.zz", "1"), "Unknown settings for similarity of type [DFR]: [zz]");
        let ib = |d: &str, l: &str| {
            let mut p = vec![("", "IB"), ("index.similarity.x.normalization", "h1")];
            if !d.is_empty() {
                p.push(("index.similarity.x.distribution", d));
            }
            p.push(("index.similarity.x.lambda", l));
            x(&p)
        };
        assert_eq!(ib("x", "df"), "Unsupported Distribution [x]");
        assert_eq!(ib("ll", "x"), "Unsupported Lambda [x]");
        assert_eq!(ib("", "df"), npe);
        assert_eq!(
            x(&[("", "DFI"), ("index.similarity.x.independence_measure", "x")]),
            "Unsupported IndependenceMeasure [x], expected one of [standardized, saturated, chisquared]"
        );
        assert_eq!(x(&[("", "DFI")]), npe);
        assert_eq!(x(&[("", "LMDirichlet"), ("index.similarity.x.mu", "-5")]), "illegal mu value: -5.0, must be a non-negative finite value");
        assert_eq!(x(&[("", "LMJelinekMercer"), ("index.similarity.x.lambda", "0")]), "lambda must be in the range (0 .. 1]");
        assert_eq!(x(&[("", "LMJelinekMercer"), ("index.similarity.x.lambda", "2")]), "lambda must be in the range (0 .. 1]");
        assert_eq!(x(&[("", "LMDirichlet"), ("index.similarity.x.lambda", "2")]), "Unknown settings for similarity of type [LMDirichlet]: [lambda]");
        assert_eq!(x(&[("", "scripted")]), "similarity [x] of type [scripted] is not supported without a script service");
        // accepted, as a 9.6.0 node accepts them
        for ok in [
            &[("", "DFR"), ("index.similarity.x.basic_model", "in"), ("index.similarity.x.after_effect", "l"), ("index.similarity.x.normalization", "h1"), ("index.similarity.x.normalization.h1.c", "0")][..],
            &[("", "IB"), ("index.similarity.x.distribution", "spl"), ("index.similarity.x.lambda", "ttf"), ("index.similarity.x.normalization", "no")][..],
            &[("", "DFR"), ("index.similarity.x.basic_model", "if"), ("index.similarity.x.after_effect", "b"), ("index.similarity.x.normalization", "no")][..],
        ] {
            let mut all = vec![("index.similarity.x.type", ok[0].1)];
            all.extend(ok[1..].iter().copied());
            assert!(build(&all).is_ok(), "{ok:?}");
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
