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
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/
//     MustacheScriptEngine.java (compile: a context not a template's refused)
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/
//     org.elasticsearch.script.{boolean,date,double,geo_point,ip,keyword,
//     long,composite}_field.txt (emit, and parse in the date context)
//   modules/runtime-fields-common/src/main/resources/org/elasticsearch/
//     runtimefields/common_whitelist.txt (grok and dissect, added to every
//     runtime field context)
//   modules/runtime-fields-common/src/main/java/org/elasticsearch/
//     runtimefields/NamedGroupExtractor.java (dissect, GrokHelper.grok),
//     RuntimeFieldsPainlessExtension.java (grok, an instance binding),
//     RuntimeFieldsCommonPlugin.java (runtime_fields.grok.watchdog.*)
//   libs/grok/src/main/java/org/elasticsearch/grok/GrokCaptureExtracter.java
//     (MapExtracter: a LinkedHashMap, a name's values in a list)
//   libs/dissect/src/main/java/org/elasticsearch/dissect/DissectMatch.java
//     (getResults: a HashMap(maxResults))
//
// The compiler runtime fields compile their scripts with when a mapping is
// parsed (es-data's mapping::runtime::install_script_compiler).

use std::sync::OnceLock;

use es_data::mapping::runtime::{CompileFailure, RuntimeScript, RuntimeType};
use es_data::mapping::ErrorCause;
use es_index::errors::EsException;
use std::sync::Arc;

use painless::compile::Const;
use painless::extractor::{CompileTimeBinding, Extractor, NamedGroupExtractor};
use painless::{Cause, Prim, Sig, Ty, Value};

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
                    compile_time: named_group_extractors(),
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
        // the expression engine compiles the script, then refuses the
        // context
        crate::lang_expression::LANG => {
            let label = format!("inline script [{}]", script.source);
            let failure = crate::lang_expression::compile(&script.source, crate::script_score::ScriptContext::Runtime(ty), &label)
                .expect_err("the expression engine serves no runtime field context");
            return Err(CompileFailure::Error(error_cause(failure)));
        }
        // MustacheScriptEngine.compile refuses every context but a
        // template's, ScriptCache wraps it
        "mustache" => {
            let context = crate::script_score::ScriptContext::Runtime(ty);
            let failure = EsException::new(
                "general_script_exception",
                format!("Failed to compile inline script [{}] using lang [mustache]", script.source),
                400,
            )
            .with_cause(EsException::illegal_argument(format!(
                "mustache engine does not know how to handle context [{}]",
                context.name()
            )));
            return Err(CompileFailure::Error(error_cause(failure)));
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
            Err(CompileFailure::Error(error_cause(crate::script_score::script_exception(e))))
        }
    }
}

/// The @compile_time_only functions runtime-fields-common gives every
/// runtime field context: grok(String) (an instance binding of its
/// GrokHelper) and dissect(String[, String]) (static imports).
fn named_group_extractors() -> Vec<CompileTimeBinding> {
    let string = || Ty::class("java.lang.String");
    let ret = || Ty::class(painless::extractor::NAMED_GROUP_EXTRACTOR);
    vec![
        CompileTimeBinding { name: "grok", sig: Sig { params: vec![string()], ret: ret() }, run: grok },
        CompileTimeBinding { name: "dissect", sig: Sig { params: vec![string()], ret: ret() }, run: dissect },
        CompileTimeBinding { name: "dissect", sig: Sig { params: vec![string(), string()], ret: ret() }, run: dissect },
    ]
}

/// runtime_fields.grok.watchdog.max_execution_time: the node setting's
/// default (the plugin's node settings are not read yet)
const GROK_MAX_EXECUTION_MILLIS: i64 = 1000;

fn text_constant(c: &Const) -> Option<&str> {
    match c {
        Const::Str(s) => Some(s),
        _ => None,
    }
}

fn cause_of(e: EsException) -> Cause {
    let mut cause = if e.null_reason { Cause::null_reason(&e.error_type) } else { Cause::new(&e.error_type, e.reason) };
    cause.caused_by = e.caused_by.map(|c| Box::new(cause_of(*c)));
    cause
}

/// GrokHelper.grok: the pattern over the legacy built-in bank, refused
/// when the regex engine warns about it; any failure an
/// IllegalArgumentException "error compiling grok pattern [...]: ..."
/// caused by it.
fn grok(args: &[Const]) -> Result<Const, Cause> {
    let pattern = text_constant(&args[0]).unwrap_or("null");
    let failed = |inner: Cause| {
        let mut e = Cause::new(
            "illegal_argument_exception",
            format!("error compiling grok pattern [{pattern}]: {}", inner.reason.clone().unwrap_or_else(|| "null".into())),
        );
        e.caused_by = Some(Box::new(inner));
        e
    };
    if text_constant(&args[0]).is_none() {
        return Err(failed(Cause::null_reason("null_pointer_exception")));
    }
    match crate::grok::Grok::new(crate::grok::builtin_patterns(false), pattern, GROK_MAX_EXECUTION_MILLIS) {
        Ok(compiled) => {
            if !compiled.warnings().is_empty() {
                let inner = Cause::new("illegal_argument_exception", format!("emitted warnings: [{}]", compiled.warnings().join(", ")));
                return Err(failed(inner));
            }
            Ok(Const::Extractor(Extractor(Arc::new(GrokExtractor(compiled)))))
        }
        Err(crate::grok::GrokError::Message(m)) => Err(failed(Cause::new("illegal_argument_exception", m))),
        Err(crate::grok::GrokError::Regex(e)) => match e.exception() {
            Some(kind) => Err(failed(Cause::new(kind, e.message()))),
            None => Err(Cause::new(
                "unsupported_operation_exception",
                format!("grok patterns using {} are not supported yet", e.message()),
            )),
        },
    }
}

/// NamedGroupExtractor.dissect: a DissectParser with the append
/// separator (the default, "", for a null one)
fn dissect(args: &[Const]) -> Result<Const, Cause> {
    let Some(pattern) = text_constant(&args[0]) else {
        return Err(Cause::null_reason("null_pointer_exception"));
    };
    let separator = args.get(1).and_then(text_constant);
    match es_data::dissect::DissectParser::new(pattern, separator) {
        Ok(parser) => Ok(Const::Extractor(Extractor(Arc::new(DissectExtractor(parser))))),
        Err(e) => Err(Cause::new(e.exception_name(), e.message())),
    }
}

struct GrokExtractor(crate::grok::Grok);

impl NamedGroupExtractor for GrokExtractor {
    /// grok.captures(in): a LinkedHashMap of the captured fields, null
    /// when the text does not match
    fn extract(&self, input: &str) -> Result<Value, Cause> {
        fn value(c: crate::grok::Captured) -> Value {
            use crate::grok::Captured;
            match c {
                Captured::Str(s) => Value::str(&s),
                Captured::Int(v) => Value::Int(v),
                Captured::Long(v) => Value::Long(v),
                Captured::Float(v) => Value::Float(v),
                Captured::Double(v) => Value::Double(v),
                Captured::Bool(v) => Value::Bool(v),
                Captured::List(items) => Value::list(items.into_iter().map(value).collect()),
            }
        }
        match self.0.captures_typed(input).map_err(cause_of)? {
            None => Ok(Value::Null),
            Some(fields) => Ok(Value::linked_map(fields.into_iter().map(|(k, v)| (Value::str(&k), value(v))).collect())),
        }
    }

    fn binary_name(&self) -> &'static str {
        "org.elasticsearch.runtimefields.NamedGroupExtractor$GrokHelper$1"
    }
}

struct DissectExtractor(es_data::dissect::DissectParser);

impl NamedGroupExtractor for DissectExtractor {
    /// dissect.parse(in): the HashMap(maxResults) of the keys, null when
    /// the text does not match
    fn extract(&self, input: &str) -> Result<Value, Cause> {
        Ok(match self.0.parse(input) {
            None => Value::Null,
            Some(fields) => {
                let mut map = painless::value::JMap::hash_with_capacity(self.0.max_results());
                let entries: Vec<(Value, Value)> = fields.iter().map(|(k, v)| (Value::str(k), Value::str(v))).collect();
                map.put_all(&entries);
                Value::Map(std::rc::Rc::new(std::cell::RefCell::new(map)))
            }
        })
    }

    fn binary_name(&self) -> &'static str {
        "org.elasticsearch.runtimefields.NamedGroupExtractor$1"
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
        // the expression engine compiles, then refuses the context
        let Some(CompileFailure::Error(e)) = failure(RuntimeType::Keyword, "emit('a')", "expression") else { panic!() };
        assert_eq!(e.reason.as_deref(), Some("compile error"));
        let Some(CompileFailure::Error(e)) = failure(RuntimeType::Long, "1", "expression") else { panic!() };
        assert_eq!(e.reason.as_deref(), Some("Failed to compile inline script [1] using lang [expression]"));
        assert_eq!(
            e.caused_by.and_then(|c| c.reason),
            Some("expression engine does not know how to handle script context [long_field]".to_string())
        );
    }

    /// grok and dissect run while the script compiles; their failures as
    /// a reference node reports them (the causes under the
    /// script_exception, outermost first, the identity hash aside)
    #[test]
    fn grok_and_dissect_compile_with_the_script() {
        for source in [
            "emit(grok('%{WORD:w} %{NUMBER:n:int}').extract('ab 12').toString())",
            "emit(dissect('%{a} %{b}').extract('x y')?.a)",
            "emit(dissect('%{+a} %{+a}', '-').extract('x y')?.a)",
        ] {
            assert_eq!(failure(RuntimeType::Keyword, source, "painless"), None, "{source}");
        }
        fn chain(e: &ErrorCause) -> Vec<String> {
            let mut out = Vec::new();
            let mut c = e.caused_by.as_deref();
            while let Some(cause) = c {
                let reason = cause.reason.clone().unwrap_or_default();
                let reason = match reason.find("InvokeCallMemberNode@") {
                    Some(i) => format!("{}InvokeCallMemberNode@{}", &reason[..i], &reason[reason[i..].find(']').unwrap() + i..]),
                    None => reason,
                };
                out.push(format!("{}: {reason}", cause.error_type));
                c = cause.caused_by.as_deref();
            }
            out
        }
        for (source, expected) in [
            (
                "emit(grok(params.p).extract('x')?.a)",
                vec!["illegal_argument_exception: all arguments to [grok] must be constant but the [1] argument isn't"],
            ),
            (
                "emit(grok('(?<2134>').extract('x')?.a)",
                vec![
                    "illegal_argument_exception: error invoking [org.elasticsearch.painless.ir.InvokeCallMemberNode@] at compile time",
                    "illegal_argument_exception: error compiling grok pattern [(?<2134>]: invalid group name <2134>>",
                    "value_exception: invalid group name <2134>>",
                ],
            ),
            (
                "emit(grok('\\\\o').extract('x')?.a)",
                vec![
                    "illegal_argument_exception: error invoking [org.elasticsearch.painless.ir.InvokeCallMemberNode@] at compile time",
                    "illegal_argument_exception: error compiling grok pattern [\\o]: emitted warnings: [Unknown escape \\o is ignored]",
                    "illegal_argument_exception: emitted warnings: [Unknown escape \\o is ignored]",
                ],
            ),
            (
                "emit(dissect('%{a').extract('x')?.a)",
                vec![
                    "illegal_argument_exception: error invoking [org.elasticsearch.painless.ir.InvokeCallMemberNode@] at compile time",
                    "pattern_parse: Unable to parse pattern: %{a Reason: Unable to find any keys or delimiters.",
                ],
            ),
            ("emit(dissect('%{a} %{b}', 7).extract('x')?.a)", vec!["class_cast_exception: Cannot cast from [int] to [java.lang.String]."]),
        ] {
            let Some(CompileFailure::Error(e)) = failure(RuntimeType::Keyword, source, "painless") else { panic!("{source}") };
            assert_eq!(chain(&e), expected, "{source}");
        }
    }
}
