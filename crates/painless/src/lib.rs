// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/lang-painless/src/main/java/org/elasticsearch/painless/:
//   PainlessScriptEngine.java (compiling a source for a context, and the
//     compile error's ScriptException)
//   Compiler.java (the phases: parse, semantic analysis, code)
//   PainlessScript.java (the runtime error's ScriptException)
//
// The Painless scripting language: a source compiled for a context (its
// return type, the variables it provides and the functions it imports)
// into a script that runs with the context's values. Compile and runtime
// errors are ScriptExceptions as Painless words them.

pub mod ast;
pub mod compile;
pub mod error;
pub mod interp;
pub mod lexer;
pub mod lookup;
pub mod parser;
pub mod types;
pub mod value;

pub use compile::Context;
pub use error::{Cause, Position, ScriptException};
pub use interp::Bindings;
pub use lookup::Sig;
pub use types::{Prim, Ty};
pub use value::{HostObject, Value};

/// A compiled script; shareable between threads, run per thread
pub struct Script {
    source: String,
    program: compile::Program,
}

/// PainlessScriptEngine.compile: the source parsed, checked and typed
/// for the context
pub fn compile(source: &str, ctx: &Context) -> Result<Script, ScriptException> {
    let tree = parser::parse(source).map_err(|e| error::compile_exception(source, e))?;
    let program = compile::compile(&tree, ctx).map_err(|e| error::compile_exception(source, e))?;
    Ok(Script { source: source.to_string(), program })
}

impl Script {
    /// Whether the script reads the context's global (needs_score and
    /// the like: ScriptClassInfo's needs methods)
    pub fn reads_global(&self, index: usize) -> bool {
        self.program.reads_global.get(index).copied().unwrap_or(false)
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// Runs the script with the context's globals (in Context.globals'
    /// order) and its imported functions
    pub fn execute(&self, globals: &[Value], bindings: &dyn Bindings) -> Result<Value, ScriptException> {
        let mut interp = interp::Interp::new(&self.program, globals, bindings);
        interp.run_main().map_err(|cause| error::runtime_exception(&self.source, &self.program.statements, interp.at, cause))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoBindings;

    impl Bindings for NoBindings {
        fn call(&self, _: usize, _: &[Value]) -> Result<Value, Cause> {
            unreachable!()
        }

        fn host_call(&self, _: u64, _: &str, _: &[Value]) -> Option<Result<Value, Cause>> {
            None
        }
    }

    fn score_ctx() -> Context {
        Context {
            return_type: Some(Ty::Prim(Prim::Double)),
            globals: vec![("params".into(), Ty::class(types::MAP)), ("_score".into(), Ty::Prim(Prim::Double))],
            bindings: Vec::new(),
        }
    }

    fn run(source: &str, params: Vec<(&str, Value)>) -> Result<Value, ScriptException> {
        let script = compile(source, &score_ctx())?;
        let params = Value::map(params.into_iter().map(|(k, v)| (Value::str(k), v)).collect());
        script.execute(&[params, Value::Double(2.0)], &NoBindings)
    }

    fn double(source: &str) -> f64 {
        match run(source, vec![("m", Value::Int(3)), ("v", Value::list(vec![Value::Int(1), Value::Int(2)]))]) {
            Ok(Value::Double(d)) => d,
            other => panic!("{source}: {other:?}"),
        }
    }

    #[test]
    fn expressions_evaluate_and_return_double() {
        assert_eq!(double("3"), 3.0);
        assert_eq!(double("Math.pow(2, 3)"), 8.0);
        assert_eq!(double("_score * params.m"), 6.0);
        assert_eq!(double("params['m'] + 1"), 4.0);
        assert_eq!(double("1.0 / (1.0 + Math.pow(2, 2.0))"), 0.2);
        assert_eq!(double("double s = -2; return s < 0 ? 1 / (1 + -1 * s) : s + 1"), 1.0 / 3.0);
        assert_eq!(double("int t = 0; for (int i = 0; i < 4; ++i) { t += i; } t"), 6.0);
        assert_eq!(double("def t = 0; for (x in params.v) { t += x } return t"), 3.0);
        assert_eq!(double("params.v.size() + params.v[-1]"), 4.0);
        assert_eq!(double("int x = 7; x / 2"), 3.0);
        assert_eq!(double("long l = 5L; l << 2"), 20.0);
        assert_eq!(double("String s = 'ab' + 1; s.length()"), 3.0);
        assert_eq!(double("def m = [:]; m.a = 2; m['b'] = 3; m.a * m.b"), 6.0);
        assert_eq!(double("int f(int a) { a * 2 } f(4)"), 8.0);
        assert_eq!(double("if (params.m > 2) { return 1 } else { return 2 }"), 1.0);
        assert_eq!(double("if (false) { return 1 }"), 0.0);
    }

    fn compile_error(source: &str) -> (usize, String, String) {
        match run(source, vec![]) {
            Err(e) => {
                assert_eq!(e.reason, "compile error", "{source}");
                (e.position.expect("position").offset, e.cause.kind, e.cause.reason.unwrap_or_default())
            }
            Ok(v) => panic!("{source}: {v:?}"),
        }
    }

    fn runtime_error(source: &str, params: Vec<(&str, Value)>) -> (usize, String, String) {
        match run(source, params) {
            Err(e) => {
                assert_eq!(e.reason, "runtime error", "{source}");
                (e.position.expect("position").offset, e.cause.kind, e.cause.reason.unwrap_or_default())
            }
            Ok(v) => panic!("{source}: {v:?}"),
        }
    }

    #[test]
    fn compile_errors_match_painless() {
        assert_eq!(compile_error("int x = 1.5; x"), (8, "class_cast_exception".into(), "Cannot cast from [double] to [int].".into()));
        assert_eq!(compile_error("foo(1)"), (0, "illegal_argument_exception".into(), "Unknown call [foo] with [1] arguments.".into()));
        assert_eq!(compile_error("'a' + 1"), (0, "class_cast_exception".into(), "Cannot cast from [java.lang.String] to [double].".into()));
        assert_eq!(compile_error("1 +").2, "unexpected end of script.");
        assert_eq!(compile_error("x + 1").2, "cannot resolve symbol [x]");
        assert_eq!(compile_error("int x = 1; int x = 2; x").2, "variable [x] is already defined");
        assert_eq!(compile_error("1 + 2; 3").2, "not a statement: result not used from addition operation [+]");
        // the `$` shortcut needs a field method in the context
        assert_eq!(
            compile_error(" $('count', -1)"),
            (1, "illegal_argument_exception".into(), "invalid shortcut [$] for [field]; ensure [field] exists in this context".into())
        );
        let mut ctx = score_ctx();
        ctx.bindings.push(("field".into(), Sig { params: vec![Ty::class(types::STRING)], ret: Ty::Def }));
        let e = compile("$('count')", &ctx).err().expect("an arity error");
        assert_eq!(
            e.cause.reason.as_deref(),
            Some("invalid number of arguments for [$] shortcut for [field]; expected <field name> and <default value>")
        );
        assert!(compile("$('count', -1)", &ctx).is_ok());
    }

    #[test]
    fn runtime_errors_locate_the_failing_node() {
        assert_eq!(runtime_error("params.m / 0", vec![("m", Value::Int(1))]), (6, "arithmetic_exception".into(), "/ by zero".into()));
        let (offset, kind, reason) = runtime_error("params.v.valu", vec![("v", Value::list(vec![]))]);
        assert_eq!((offset, kind.as_str(), reason.as_str()), (8, "illegal_argument_exception", "Illegal list shortcut value [valu]."));
        let (offset, kind, reason) = runtime_error("def x = null; x.length()", vec![]);
        assert_eq!(
            (offset, kind.as_str(), reason.as_str()),
            (15, "null_pointer_exception", "cannot access method/field [length] from a null def reference")
        );
        let (_, _, reason) = runtime_error("def x = null; x.foo = 1", vec![]);
        assert_eq!(reason, "cannot access method/field [foo] from a null def reference");
        let e = run("int i = 0; while (true) { i++ }", vec![]).unwrap_err();
        assert_eq!(e.cause.reason.as_deref(), Some("The maximum number of statements that can be executed in a loop has been reached."));
    }

    #[test]
    fn reads_global_reports_score_use() {
        assert!(compile("_score * 2", &score_ctx()).unwrap().reads_global(1));
        assert!(!compile("params.m", &score_ctx()).unwrap().reads_global(1));
    }
}
