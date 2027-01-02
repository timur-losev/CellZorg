// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/similarity/ScriptedSimilarityProvider.java
//     (the scripts compiled when the similarity is made)
//   server/src/main/java/org/elasticsearch/script/{SimilarityScript,SimilarityWeightScript}.java
//     (the similarity and similarity_weight contexts: execute's parameters)
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/org.elasticsearch.txt
//     (ScriptedSimilarity$Query, $Field, $Term and $Doc)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The node's compiler of scripted similarities: es-data hands it a
// similarity's `script` and `weight_script` settings, and runs the
// compiled scripts as core-codec-lucene's scorer asks.
//
// A stored script is refused as not supported: Elasticsearch compiles
// one from the cluster state whenever the index's similarities are built
// (when the index is created, opened or recovered), which this node does
// not do outside a request.

use std::rc::Rc;
use std::sync::Arc;

use core_codec_lucene::reader::BoxErr;
use core_codec_lucene::scripted_similarity::{
    NegativeScore, ScriptDoc, ScriptField, ScriptQuery, ScriptTerm, ScriptedSimilarity, SimilarityScripts,
};
use es_data::analysis::{AnalysisError, ComponentSettings};
use es_index::errors::EsException;
use painless::lookup::{SIM_DOC, SIM_FIELD, SIM_QUERY, SIM_TERM};
use painless::types::{Prim, Ty};
use painless::value::Value as PValue;

use crate::analysis_scripts::{rendered, structured};
use crate::script::ScriptType;
use crate::script_score::script_exception;

/// Registers the compiler with the similarities of this node.
pub fn install() {
    es_data::similarity::set_scripted_compiler(compile, failure);
}

/// SimilarityScript.CONTEXT ("similarity"): execute(double weight, Query,
/// Field, Term, Doc), a double.
fn similarity_context() -> &'static painless::Context {
    static CONTEXT: std::sync::OnceLock<painless::Context> = std::sync::OnceLock::new();
    CONTEXT.get_or_init(|| painless::Context {
        return_type: Some(Ty::Prim(Prim::Double)),
        compile_time: Vec::new(),
        globals: vec![
            ("weight".into(), Ty::Prim(Prim::Double)),
            ("query".into(), Ty::class(SIM_QUERY)),
            ("field".into(), Ty::class(SIM_FIELD)),
            ("term".into(), Ty::class(SIM_TERM)),
            ("doc".into(), Ty::class(SIM_DOC)),
        ],
        bindings: Vec::new(),
        classes: Vec::new(),
    })
}

/// SimilarityWeightScript.CONTEXT ("similarity_weight"): execute(Query,
/// Field, Term), a double.
fn weight_context() -> &'static painless::Context {
    static CONTEXT: std::sync::OnceLock<painless::Context> = std::sync::OnceLock::new();
    CONTEXT.get_or_init(|| painless::Context {
        return_type: Some(Ty::Prim(Prim::Double)),
        compile_time: Vec::new(),
        globals: vec![
            ("query".into(), Ty::class(SIM_QUERY)),
            ("field".into(), Ty::class(SIM_FIELD)),
            ("term".into(), Ty::class(SIM_TERM)),
        ],
        bindings: Vec::new(),
        classes: Vec::new(),
    })
}

/// ScriptedSimilarityProvider.apply after discount_overlaps: the script,
/// then the weight script, each Script.parse of its settings and
/// ScriptService.compile in its context.
fn compile(
    script: &ComponentSettings,
    weight_script: Option<&ComponentSettings>,
    discount_overlaps: bool,
) -> Result<ScriptedSimilarity, AnalysisError> {
    let (script_string, scorer) = compile_one(script, "similarity", similarity_context())?;
    let (weight_string, weight) = match weight_script {
        Some(w) => {
            let (string, compiled) = compile_one(w, "similarity_weight", weight_context())?;
            (Some(string), Some(compiled))
        }
        None => (None, None),
    };
    Ok(ScriptedSimilarity {
        weight_script: weight_string,
        script: script_string,
        discount_overlaps,
        scripts: Arc::new(Scripts { scorer, weight }),
    })
}

/// One script: how it prints (Script.toString) and its compiled form.
fn compile_one(settings: &ComponentSettings, context: &str, cx: &painless::Context) -> Result<(String, painless::Script), AnalysisError> {
    let parsed = {
        let _scope = crate::script::StoredScriptsScope::enter(None);
        crate::script::parse_script_json(&structured(settings)).map_err(rendered)?
    };
    if parsed.script_type == ScriptType::Stored {
        return Err(AnalysisError::NotSupported("stored scripts in a scripted similarity are not supported yet".into()));
    }
    let lang = parsed.lang.as_deref().unwrap_or(crate::script::DEFAULT_SCRIPT_LANG);
    // the other engines of the default distribution know no similarity
    // context: ScriptService.compile wraps their refusal
    let refusal = match lang {
        "painless" => None,
        "expression" => Some(format!("expression engine does not know how to handle script context [{context}]")),
        "mustache" => Some(format!("mustache engine does not know how to handle context [{context}]")),
        other => return Err(AnalysisError::IllegalArgument(format!("script_lang not supported [{other}]"))),
    };
    if let Some(refusal) = refusal {
        return Err(rendered(
            EsException::new(
                "general_script_exception",
                format!("Failed to compile inline script [{}] using lang [{lang}]", parsed.id_or_code),
                400,
            )
            .with_cause(EsException::illegal_argument(refusal)),
        ));
    }
    let compiled = painless::compile(&parsed.id_or_code, cx).map_err(|e| rendered(script_exception(e)))?;
    Ok((parsed.to_java_string(), compiled))
}

/// A script's failure as validateSimilarity meets it (while the index's
/// similarities are built).
fn failure(e: BoxErr) -> AnalysisError {
    match e.downcast::<EsException>() {
        Ok(x) => rendered(*x),
        Err(e) => AnalysisError::IllegalArgument(e.to_string()),
    }
}

/// The failure of a similarity's scorer as the search reports it: its
/// script's exception, or NonNegativeScoresSimilarity's
/// IllegalArgumentException.
pub(crate) fn search_failure(e: &(dyn std::error::Error + Send + Sync + 'static)) -> Option<EsException> {
    e.downcast_ref::<NegativeScore>().map(|n| EsException::illegal_argument(n.0.clone()))
}

/// The compiled scripts (their factories' newInstance: they read no
/// params).
struct Scripts {
    scorer: painless::Script,
    weight: Option<painless::Script>,
}

impl std::fmt::Debug for Scripts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SimilarityScripts({})", self.scorer.source())
    }
}

/// The statistics a script reads, each a handle of its class.
struct Statistics {
    query: ScriptQuery,
    field: ScriptField,
    term: ScriptTerm,
    doc: Option<ScriptDoc>,
}

const QUERY: u64 = 1;
const FIELD: u64 = 2;
const TERM: u64 = 3;
const DOC: u64 = 4;

struct Handle {
    class: &'static str,
    id: u64,
}

impl painless::value::HostObject for Handle {
    fn class_name(&self) -> String {
        self.class.to_string()
    }
    fn supertypes(&self) -> Vec<String> {
        vec![self.class.to_string()]
    }
    fn handle(&self) -> u64 {
        self.id
    }
}

fn handle(class: &'static str, id: u64) -> PValue {
    PValue::Host(Rc::new(Handle { class, id }))
}

/// The binary name of a handle's class (Object.toString prints it).
fn binary_name(class: &str) -> String {
    match class.rsplit_once('.') {
        Some((outer, inner)) => format!("{outer}${inner}"),
        None => class.to_string(),
    }
}

impl painless::Bindings for Statistics {
    fn call(&self, _: usize, _: &[PValue]) -> Result<PValue, painless::Cause> {
        unreachable!("the similarity contexts bind no functions")
    }

    fn host_call(&self, handle: u64, name: &str, args: &[PValue]) -> Option<Result<PValue, painless::Cause>> {
        let class = match handle {
            QUERY => SIM_QUERY,
            FIELD => SIM_FIELD,
            TERM => SIM_TERM,
            DOC => SIM_DOC,
            _ => return None,
        };
        // Object's methods: one instance per scorer, its identity hash (the
        // JVM's is arbitrary) taken from this instance's address
        let identity = (((self as *const Statistics as usize) >> 4) as u32 as i32).wrapping_add(handle as i32);
        Some(Ok(match (handle, name, args.len()) {
            (QUERY, "getBoost", 0) => PValue::Float(self.query.boost),
            (FIELD, "getDocCount", 0) => PValue::Long(self.field.doc_count),
            (FIELD, "getSumDocFreq", 0) => PValue::Long(self.field.sum_doc_freq),
            (FIELD, "getSumTotalTermFreq", 0) => PValue::Long(self.field.sum_total_term_freq),
            (TERM, "getDocFreq", 0) => PValue::Long(self.term.doc_freq),
            (TERM, "getTotalTermFreq", 0) => PValue::Long(self.term.total_term_freq),
            (DOC, "getLength", 0) => PValue::Int(self.doc.map_or(0, |d| d.length())),
            (DOC, "getFreq", 0) => PValue::Float(self.doc.map_or(0.0, |d| d.freq)),
            (_, "toString", 0) => PValue::str(&format!("{}@{identity:x}", binary_name(class))),
            (_, "hashCode", 0) => PValue::Int(identity),
            (_, "equals", 1) => PValue::Bool(matches!(&args[0], PValue::Host(h) if h.handle() == handle && h.class_name() == class)),
            _ => return None,
        }))
    }
}

/// The double a script returned.
fn double(v: PValue) -> f64 {
    match v {
        PValue::Double(d) => d,
        PValue::Float(f) => f64::from(f),
        PValue::Long(l) => l as f64,
        PValue::Int(i) => f64::from(i),
        other => unreachable!("a script of a double context returned {other:?}"),
    }
}

impl SimilarityScripts for Scripts {
    fn weight(&self, query: &ScriptQuery, field: &ScriptField, term: &ScriptTerm) -> Option<Result<f64, BoxErr>> {
        let script = self.weight.as_ref()?;
        let stats = Statistics { query: *query, field: *field, term: *term, doc: None };
        let globals = [handle(SIM_QUERY, QUERY), handle(SIM_FIELD, FIELD), handle(SIM_TERM, TERM)];
        Some(script.execute(&globals, &stats).map(double).map_err(|e| Box::new(script_exception(e)) as BoxErr))
    }

    fn score(&self, weight: f64, query: &ScriptQuery, field: &ScriptField, term: &ScriptTerm, doc: &ScriptDoc) -> Result<f64, BoxErr> {
        let stats = Statistics { query: *query, field: *field, term: *term, doc: Some(*doc) };
        let globals = [
            PValue::Double(weight),
            handle(SIM_QUERY, QUERY),
            handle(SIM_FIELD, FIELD),
            handle(SIM_TERM, TERM),
            handle(SIM_DOC, DOC),
        ];
        self.scorer.execute(&globals, &stats).map(double).map_err(|e| Box::new(script_exception(e)) as BoxErr)
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;
    use es_codec::index_metadata::SettingValue;

    fn settings(pairs: &[(&str, &str)]) -> ComponentSettings {
        pairs.iter().map(|(k, v)| (k.to_string(), SettingValue::Str(v.to_string()))).collect()
    }

    /// SimilarityScriptTests: query.boost * doc.freq / doc.length, and
    /// the same over a weight script of query.boost.
    #[test]
    fn scores_with_and_without_a_weight_script() {
        let field = ScriptField { doc_count: 3, sum_doc_freq: 5, sum_total_term_freq: 6 };
        let term = core_codec_lucene::statistics::TermStats { doc_freq: 2, total_term_freq: 3 };
        let norm = core_codec_lucene::norms::length_norm(3);
        let plain = compile(&settings(&[("source", "return query.boost * doc.freq / doc.length")]), None, true).unwrap();
        let weighted = compile(
            &settings(&[("source", "return weight * doc.freq / doc.length")]),
            Some(&settings(&[("source", "return query.boost")])),
            true,
        )
        .unwrap();
        assert_eq!(weighted.weight_script.as_deref(), Some("Script{type=inline, lang='painless', idOrCode='return query.boost', options={}, params={}}"));
        for sim in [plain, weighted] {
            let scorer = core_codec_lucene::scripted_similarity::ScriptedScorer::new(&sim, 3.2, field, &[term]).unwrap();
            assert_eq!(scorer.score(2.0, norm).unwrap(), (3.2f32 as f64 * 2.0 / 3.0) as f32);
        }
    }

    #[test]
    fn failures() {
        let sim = compile(&settings(&[("source", "return 1 / (doc.freq - doc.freq) > 0 ? 1 : params.x")]), None, true);
        assert!(matches!(sim, Err(AnalysisError::Rendered { ref kind, .. }) if kind == "script_exception"), "{sim:?}");
        let sim = compile(&settings(&[("source", "throw new IllegalArgumentException('no')")]), None, true).unwrap();
        let scorer = core_codec_lucene::scripted_similarity::ScriptedScorer::new(
            &sim,
            1.0,
            ScriptField { doc_count: 1, sum_doc_freq: 1, sum_total_term_freq: 1 },
            &[core_codec_lucene::statistics::TermStats { doc_freq: 1, total_term_freq: 1 }],
        )
        .unwrap();
        let e = scorer.score(1.0, 1).unwrap_err();
        assert_eq!(e.downcast_ref::<EsException>().map(|x| x.error_type.as_str()), Some("script_exception"));
    }
}
