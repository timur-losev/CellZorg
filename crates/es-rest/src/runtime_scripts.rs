// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/script/ScriptModule.java
//     (RUNTIME_FIELDS_CONTEXTS)
//   server/src/main/java/org/elasticsearch/script/AbstractFieldScript.java
//     (params with _source, doc), DocBasedScript.java (field)
//   server/src/main/java/org/elasticsearch/script/{Boolean,Date,Double,
//     GeoPoint,Ip,String,Long,Composite}FieldScript.java (the contexts:
//     void execute())
//   server/src/main/java/org/elasticsearch/script/ScriptService.java
//     (compile: "script_lang not supported [...]")
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/
//     org.elasticsearch.script.{boolean,date,double,geo_point,ip,keyword,
//     long,composite}_field.txt (emit, and parse in the date context)
//   modules/runtime-fields-common/src/main/resources/org/elasticsearch/
//     runtimefields/common_whitelist.txt (grok and dissect, added to every
//     runtime field context)
//
// The compiler runtime fields compile their scripts with when a mapping is
// parsed (es-data's mapping::runtime::install_script_compiler).

use std::sync::OnceLock;

use es_data::mapping::runtime::{CompileFailure, RuntimeScript, RuntimeType};
use es_data::mapping::ErrorCause;
use es_index::errors::EsException;
use painless::{Prim, Sig, Ty};

/// The context of a runtime field type: the base whitelist, its emit
/// (and the date context's parse), params and doc, returning nothing.
pub(crate) fn context(ty: RuntimeType) -> &'static painless::Context {
    static CONTEXTS: OnceLock<Vec<painless::Context>> = OnceLock::new();
    let index = match ty {
        RuntimeType::Boolean => 0,
        RuntimeType::Date => 1,
        RuntimeType::Double => 2,
        RuntimeType::GeoPoint => 3,
        RuntimeType::Ip => 4,
        RuntimeType::Keyword => 5,
        RuntimeType::Long => 6,
        RuntimeType::Composite | RuntimeType::Lookup => 7,
    };
    &CONTEXTS.get_or_init(|| {
        let string = Ty::class("java.lang.String");
        let long = Ty::Prim(Prim::Long);
        let double = Ty::Prim(Prim::Double);
        let emit = |params: Vec<Ty>| ("emit".to_string(), Sig { params, ret: Ty::Void });
        let field = (
            "field".to_string(),
            Sig { params: vec![string.clone()], ret: Ty::class("org.elasticsearch.script.field.Field") },
        );
        let bindings: Vec<Vec<(String, Sig)>> = vec![
            vec![emit(vec![Ty::Prim(Prim::Boolean)])],
            vec![emit(vec![long.clone()]), ("parse".to_string(), Sig { params: vec![Ty::Def], ret: long.clone() })],
            vec![emit(vec![double.clone()])],
            vec![emit(vec![double.clone(), double])],
            vec![emit(vec![string.clone()])],
            vec![emit(vec![string.clone()])],
            vec![emit(vec![long])],
            vec![emit(vec![string, Ty::class("java.lang.Object")]), emit(vec![Ty::class("java.util.Map")])],
        ];
        bindings
            .into_iter()
            .map(|mut b| {
                b.push(field.clone());
                painless::Context {
                    return_type: Some(Ty::Void),
                    globals: vec![("params".into(), Ty::class("java.util.Map")), ("doc".into(), Ty::class("java.util.Map"))],
                    bindings: b,
                    classes: Vec::new(),
                }
            })
            .collect()
    })[index]
}

/// ScriptService.compile of a runtime field's script in its type's
/// context.
pub fn compile(ty: RuntimeType, script: &RuntimeScript) -> Result<(), CompileFailure> {
    match script.lang.as_str() {
        "painless" => {}
        // the other script engines of the default distribution
        "expression" | "mustache" => {
            return Err(CompileFailure::Unsupported(format!(
                "runtime field scripts in the [{}] language are not supported yet",
                script.lang
            )))
        }
        other => {
            return Err(CompileFailure::Error(ErrorCause {
                error_type: "illegal_argument_exception".into(),
                reason: Some(format!("script_lang not supported [{other}]")),
                is_elasticsearch: false,
                own_xcontent: None,
                caused_by: None,
            }))
        }
    }
    if !script.options.is_empty() {
        return Err(CompileFailure::Unsupported("script compile options are not supported yet".into()));
    }
    match painless::compile(&script.source, context(ty)) {
        Ok(_) => Ok(()),
        Err(e) => {
            if e.cause.kind == "unsupported_operation_exception" {
                return Err(CompileFailure::Unsupported(e.cause.reason.clone().unwrap_or_default()));
            }
            // grok and dissect (runtime-fields-common) are not served: a
            // script that may call them is refused rather than failed
            if script.source.contains("grok") || script.source.contains("dissect") {
                return Err(CompileFailure::Unsupported(
                    "grok and dissect in runtime field scripts are not supported yet".into(),
                ));
            }
            Err(CompileFailure::Error(error_cause(crate::script_score::script_exception(e))))
        }
    }
}

fn error_cause(e: EsException) -> ErrorCause {
    ErrorCause {
        error_type: e.error_type,
        reason: (!e.null_reason).then_some(e.reason),
        is_elasticsearch: e.is_elasticsearch,
        own_xcontent: e.own_xcontent,
        caused_by: e.caused_by.map(|c| Box::new(error_cause(*c))),
    }
}

/// Installs the compiler (at node start).
pub fn install() {
    es_data::mapping::runtime::install_script_compiler(compile);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(ty: RuntimeType, source: &str, lang: &str) -> Option<CompileFailure> {
        let script = RuntimeScript {
            source: source.into(),
            lang: lang.into(),
            options: Default::default(),
            params: Default::default(),
        };
        compile(ty, &script).err()
    }

    /// The runtime contexts' compile errors as Elasticsearch reports them
    /// (probed): the script_exception's innermost reason.
    #[test]
    fn runtime_scripts_compile_in_their_contexts() {
        for (ty, source) in [
            (RuntimeType::Keyword, "emit('a')"),
            (RuntimeType::Long, "emit(doc['n'].value + 1)"),
            (RuntimeType::Date, "emit(parse(params._source.d))"),
            (RuntimeType::GeoPoint, "emit(1.0, 2.0)"),
            (RuntimeType::Composite, "emit('a', 1); emit(['b': 2])"),
            (RuntimeType::Boolean, "if (field('x').get(false)) { emit(true) }"),
        ] {
            assert_eq!(failure(ty, source, "painless"), None, "{source}");
        }
        for (ty, source, reason) in [
            (RuntimeType::Keyword, "emit(1)", "Cannot cast from [int] to [java.lang.String]."),
            (RuntimeType::Keyword, "return 1", "Cannot cast from [int] to [void]."),
            (RuntimeType::Keyword, "def x = 1; return x", "Cannot cast from [def] to [void]."),
            (RuntimeType::Keyword, "emit('a'); params.foo", "not a statement: result of dot operator [.] not used"),
            (RuntimeType::Keyword, "", "invalid function definition: found no statements for function [execute] with [0] parameters"),
        ] {
            let Some(CompileFailure::Error(e)) = failure(ty, source, "painless") else { panic!("{source}") };
            assert_eq!((e.error_type.as_str(), e.reason.as_deref()), ("script_exception", Some("compile error")), "{source}");
            assert_eq!(e.caused_by.and_then(|c| c.reason), Some(reason.to_string()), "{source}");
        }
        let Some(CompileFailure::Error(e)) = failure(RuntimeType::Keyword, "emit('a')", "nope") else { panic!() };
        assert_eq!(e.reason.as_deref(), Some("script_lang not supported [nope]"));
        assert!(matches!(failure(RuntimeType::Keyword, "emit('a')", "expression"), Some(CompileFailure::Unsupported(_))));
        assert!(matches!(
            failure(RuntimeType::Keyword, "emit(grok('%{WORD:w}').extract('x').w)", "painless"),
            Some(CompileFailure::Unsupported(_))
        ));
    }
}
