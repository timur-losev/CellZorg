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

pub mod analysis;
pub mod ast;
mod augmentation;
mod collections;
pub mod compile;
pub mod dense_vector;
pub mod error;
pub mod exceptions;
pub mod extractor;
pub mod interp;
pub mod lexer;
pub mod lookup;
pub mod math;
pub mod parser;
pub mod regex;
pub mod cancel;
pub mod geo;
pub mod net;
pub mod nio;
pub mod string_builder;
pub mod time;
pub mod types;
pub mod value;
pub mod iterator;
pub mod stream;
pub mod write_field;
pub mod script_metadata;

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

    /// ScriptFactory.isResultDeterministic: false when the script calls a
    /// method the whitelist marks @nondeterministic
    pub fn is_result_deterministic(&self) -> bool {
        self.program.deterministic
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
            compile_time: Vec::new(),
            globals: vec![("params".into(), Ty::class(types::MAP)), ("_score".into(), Ty::Prim(Prim::Double))],
            bindings: Vec::new(),
            classes: Vec::new(),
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
        assert_eq!(double("if (params.m < 0) { return 1 }"), 0.0);
    }

    #[test]
    fn collections_static_methods() {
        let src = "List l = [3, 1, 2]; Collections.sort(l); double r = l[0] * 100 + l[1] * 10 + l[2]; \
                   Collections.reverse(l); r += l[0] * 1000; Collections.sort(l, (a, b) -> b - a); r += l[2] * 10000; \
                   Collections.swap(l, 0, 2); r += l[0] * 100000; Collections.rotate(l, 1); r += l[0] * 1000000; \
                   return r + Collections.frequency([1, 1, 2], 1) * 10000000 + (int) Collections.max([4, 9, 2]) * 100000000 \
                   + Collections.indexOfSubList([1, 2, 3, 2, 3], [2, 3]) * 1000000000.0 + Collections.lastIndexOfSubList([1, 2, 3, 2, 3], [2, 3]) * 10000000000.0";
        // sorted 123; reversed [3,2,1] -> 3; desc [3,2,1] -> l[2]=1; swap -> [1,2,3] -> 1;
        // rotate -> [3,1,2] -> 3; frequency 2; max 9; indexOf 1; lastIndexOf 3
        assert_eq!(double(src), 31_923_113_123.0);
        assert!(run("Collections.emptyList()", vec![]).is_err());
        assert!(run("List l = [1]; Collections.swap(l, 0, 3); return 1", vec![]).is_err());
    }

    fn text(source: &str) -> String {
        let ctx = Context { return_type: None, globals: Vec::new(), bindings: Vec::new(), classes: Vec::new(), compile_time: Vec::new() };
        match compile(source, &ctx).and_then(|s| s.execute(&[], &NoBindings)) {
            Ok(v) => v.to_java_string(),
            Err(e) => format!("{}: {}", e.cause.kind, e.cause.reason.unwrap_or_default()),
        }
    }

    #[test]
    fn regexes() {
        assert_eq!(text("return 'abc' =~ /b/"), "true");
        assert_eq!(text("return 'abc' ==~ /b/"), "false");
        assert_eq!(text("return 'abc' ==~ /A.C/i"), "true");
        assert_eq!(text("def x = 'xyz'; return x =~ /y/"), "true");
        assert_eq!(text("Matcher m = /(a)(b)?/.matcher('ac'); m.find(); return m.group() + m.group(1) + m.group(2) + m.start(2) + m.groupCount()"), "aanull-12");
        assert_eq!(text("def m = /a/.matcher('b'); return m.group()"), "illegal_state_exception: No match found");
        assert_eq!(
            text("return 'banana'.replaceAll(/a(n)?/, m -> m.group(1) == null ? '<' + m.group() + '>' : m.group(1).toUpperCase())"),
            "bNN<a>"
        );
        assert_eq!(text("return 'banana'.replaceFirst(/a/, m -> m.start() + '/' + m.end())"), "b1/2nana");
        assert_eq!(text("return 'abc'.replaceAll(/x*/, m -> '[' + m.start() + ']')"), "[0]a[1]b[2]c[3]");
        assert_eq!(text("return 'banana'.replaceAll(/a/, m -> '$1')"), "b$1n$1n$1");
        assert_eq!(text("return 'banana'.replaceAll(/z/, m -> 'x')"), "banana");
        assert_eq!(text("StringBuilder sb = new StringBuilder('banana'); return sb.replaceAll(/a/, m -> 'o')"), "bonono");
        assert_eq!(text("return 'k=v;a=b'.replaceAll(/(?<k>\\w)=(?<v>\\w)/, m -> m.namedGroup('v') + '=' + m.namedGroup('k'))"), "v=k;b=a");
        assert_eq!(text("return /a+/.matcher('xaay').replaceAll('<$0>')"), "x<aa>y");
        assert_eq!(text("return Pattern.quote('a.b') + Matcher.quoteReplacement('$1')"), "\\Qa.b\\E\\$1");
        assert_eq!(text("return /b+/.asPredicate().test('abc')"), "true");
        assert_eq!(text("return /(a+)+b/.asPredicate().test('aaaaaaaaaaaaaaaa')"), "false");
        assert_eq!(text("return /,/.splitAsStream('a,b,,c,,').collect(Collectors.toList())"), "[a, b, , c]");
        assert_eq!(text("Pattern p = /a/; return p.pattern() + p.flags() + /a/im.flags()"), "a010");
        assert_eq!(
            text("return 'aaaaaaaaaaaaaaaaaaaa' =~ /(a+)+b/"),
            "circuit_breaking_exception: [scripting] Regular expression considered too many characters, pattern: [(a+)+b], limit factor: [6], char limit: [120], wrapped: [aaaaaaaaaaaaaaaaaaaa], this limit can be changed by the [script.painless.regex.limit-factor] setting"
        );
        assert_eq!(text("try { return 'aaaaaaaaaaaaaaaaaaaa' =~ /(a+)+b/ } catch (Exception e) { return 'caught' }"), "caught");
        assert_eq!(text("String s = null; return s =~ /a/"), "null_pointer_exception: Cannot invoke \"java.lang.CharSequence.length()\" because \"wrapped\" is null");
    }

    #[test]
    fn reference_arrays() {
        assert_eq!(text("String[] a = /a/.split('bab'); return a.length + a[0] + a[1]"), "2bb");
        assert_eq!(text("def a = /,/.split('x,y,,', -1); return a.length"), "4");
        assert_eq!(text("return /a/.split('bab') instanceof String[]"), "true");
        assert_eq!(text("String[] a = new String[2]; a[1] = 'z'; return a[0] + a[1]"), "nullz");
        assert_eq!(text("String[] a = new String[] {'p', 'q'}; String t = ''; for (String s : a) { t += s } return t"), "pq");
        assert_eq!(text("def a = new String[1]; a[0] = 'w'; return a[0]"), "w");
        assert_eq!(text("return 'a.b.c'.splitOnToken('.').length"), "3");
        assert_eq!(text("String[] a = 'a.b.c'.splitOnToken('.', 2); return a[1]"), "b.c");
        assert_eq!(text("return 'abc'.splitOnToken('').length"), "1");
        assert!(text("return new String[0]").starts_with("[Ljava.lang.String;@"));
        assert_eq!(text("String[] a = new String[1]; return a[1]"), "array_index_out_of_bounds_exception: Index 1 out of bounds for length 1");
    }

    #[test]
    fn regex_compile_errors() {
        let ctx = Context { return_type: None, globals: Vec::new(), bindings: Vec::new(), classes: Vec::new(), compile_time: Vec::new() };
        let e = compile("return 'abc' =~ /*a/;", &ctx).err().unwrap();
        assert_eq!(e.position.map(|p| p.offset), Some(17));
        assert_eq!(
            e.cause.reason.as_deref(),
            Some("invalid regular expression: could not compile regex constant [*a] with flags []: Dangling meta character '*'")
        );
        let e = compile("/a/; return 1;", &ctx).err().unwrap();
        assert_eq!(e.cause.reason.as_deref(), Some("not a statement: regex constant [a] with flags [] not used"));
        let e = compile("/a/i = 1;", &ctx).err().unwrap();
        assert_eq!(e.cause.reason.as_deref(), Some("invalid assignment: cannot assign a value to regex constant [a] with flags [i]"));
    }

    #[test]
    fn float_statics() {
        assert_eq!(double("Float.toString(1.5f + 2).length()"), 3.0);
        assert_eq!(double("float t = 0; t += 3.141593f; Float.toString(t + 1) == '4.141593' ? 1 : 0"), 1.0);
        assert_eq!(double("Float.compare(Float.NaN, 1f) + Float.compare(-0.0f, 0.0f)"), 0.0);
        assert_eq!(double("Float.floatToIntBits(Float.intBitsToFloat(0x7f800001)) == 0x7fc00000 ? 1 : 0"), 1.0);
        assert_eq!(double("Float.max(-0.0f, 0.0f) + Float.sum(1f, 2f) + Float.SIZE"), 35.0);
        assert_eq!(double("Float.isNaN(Float.NaN) && Float.isInfinite(Float.NEGATIVE_INFINITY) ? 1 : 0"), 1.0);
    }

    #[test]
    fn system_clock_is_nondeterministic() {
        assert_eq!(double("System.currentTimeMillis() > 0L && System.nanoTime() >= 0L ? 1 : 0"), 1.0);
        assert!(!compile("long t = System.currentTimeMillis(); 1", &score_ctx()).unwrap().is_result_deterministic());
        assert!(compile("Math.max(1, 2)", &score_ctx()).unwrap().is_result_deterministic());
    }

    #[test]
    fn an_installed_check_replaces_the_loop_counter() {
        let source = "long i = 0; while (i >= 0) { i++; } 1";
        let e = run(source, Vec::new()).unwrap_err();
        assert_eq!(e.cause.reason.as_deref(), Some("The maximum number of statements that can be executed in a loop has been reached."));
        // the poll runs the check every 1000 back-edges; past the loop
        // counter's limit the check alone ends the loop
        let polls = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = polls.clone();
        let check: cancel::Check = std::rc::Rc::new(move || {
            counted.set(counted.get() + 1);
            match counted.get() > 2_000 {
                true => Err(Cause::null_reason(cancel::TIME_EXCEEDED)),
                false => Ok(()),
            }
        });
        let e = cancel::with_check(check, || run(source, Vec::new())).unwrap_err();
        assert!(cancel::is_cancellation(&e.cause));
        assert_eq!(polls.get(), 2_001);
    }

    /// A context with a double[] global and a class-qualified binding
    struct SumBinding;

    impl Bindings for SumBinding {
        fn call(&self, _: usize, args: &[Value]) -> Result<Value, Cause> {
            let Value::PrimArray(_, items) = &args[0] else { panic!("an array") };
            Ok(Value::Double(items.borrow().iter().filter_map(Value::as_f64).sum()))
        }

        fn host_call(&self, _: u64, _: &str, _: &[Value]) -> Option<Result<Value, Cause>> {
            None
        }
    }

    /// A class binding `minus(origin, value)`: its instance keeps the
    /// origin it was made with
    #[derive(Default)]
    struct MinusBinding {
        bound: std::cell::RefCell<Vec<(usize, f64)>>,
    }

    impl Bindings for MinusBinding {
        fn call(&self, _: usize, _: &[Value]) -> Result<Value, Cause> {
            unreachable!("a class binding")
        }

        fn host_call(&self, _: u64, _: &str, _: &[Value]) -> Option<Result<Value, Cause>> {
            None
        }

        fn constructor_arity(&self, _: usize) -> usize {
            1
        }

        fn bound(&self, site: usize) -> bool {
            self.bound.borrow().iter().any(|(s, _)| *s == site)
        }

        fn construct(&self, site: usize, _: usize, args: &[Value]) -> Result<(), Cause> {
            self.bound.borrow_mut().push((site, args[0].as_f64().unwrap()));
            Ok(())
        }

        fn call_class(&self, site: usize, _: usize, args: &[Value]) -> Result<Value, Cause> {
            let origin = self.bound.borrow().iter().find(|(s, _)| *s == site).unwrap().1;
            Ok(Value::Double(args[0].as_f64().unwrap() - origin))
        }
    }

    #[test]
    fn functional_interface_methods_call_the_lambda() {
        assert_eq!(double("boolean compare(Supplier s, def v) { return s.get() == v } compare(() -> { return params.m }, 3) ? 1 : 0"), 1.0);
        assert_eq!(double("def twice(Function f, def x) { f.apply(f.apply(x)) } twice(y -> y * 2, params.m)"), 12.0);
        assert_eq!(double("boolean all(Predicate p) { p.test(1) && p.test(2) } all(x -> x > 0) ? 1 : 0"), 1.0);
        assert_eq!(double("void run(Consumer c) { c.accept(5) } run(x -> x + 1); 2"), 2.0);
    }

    #[test]
    fn class_bindings_are_made_once_per_call_site() {
        let ctx = Context {
            return_type: Some(Ty::Prim(Prim::Double)),
            compile_time: Vec::new(),
            globals: Vec::new(),
            bindings: vec![("minus".into(), Sig { params: vec![Ty::Prim(Prim::Double); 2], ret: Ty::Prim(Prim::Double) })],
            classes: Vec::new(),
        };
        let eval = |source: &str| {
            let script = compile(source, &ctx).unwrap_or_else(|e| panic!("{source}: {}", e.reason));
            script.execute(&[], &MinusBinding::default()).unwrap().as_f64().unwrap()
        };
        // the origin of the first call stays; its later arguments are not
        // evaluated (no division by zero)
        assert_eq!(eval("double t = 0; for (int i = 0; i < 3; ++i) { t += minus(i == 0 ? 1 : 1 / (i - i), 10) } t"), 27.0);
        // each call site has its own instance
        assert_eq!(eval("minus(1, 10) + minus(2, 10)"), 17.0);
    }

    #[test]
    fn arrays_index_iterate_and_bind() {
        let ctx = Context {
            return_type: Some(Ty::Prim(Prim::Double)),
            compile_time: Vec::new(),
            globals: vec![("values".into(), Ty::class("double[]"))],
            bindings: vec![("Fns.sum".into(), Sig { params: vec![Ty::class("double[]")], ret: Ty::Prim(Prim::Double) })],
            classes: Vec::new(),
        };
        let eval = |source: &str| {
            let script = compile(source, &ctx).unwrap_or_else(|e| panic!("{source}: {}", e.reason));
            match script.execute(&[Value::double_array(&[1.0, 2.0, 4.0])], &SumBinding) {
                Ok(v) => v.as_f64().unwrap(),
                Err(e) => panic!("{source}: {}", e.reason),
            }
        };
        assert_eq!(eval("values.length"), 3.0);
        assert_eq!(eval("values[1] + values[-1]"), 6.0);
        assert_eq!(eval("double t = 0; for (double v : values) { t += v } t"), 7.0);
        assert_eq!(eval("values[0] = 10; values[0]"), 10.0);
        assert_eq!(eval("Fns.sum(values)"), 7.0);
        assert_eq!(eval("if (values.length > 2) { Fns.sum(values) } else { 0 }"), 7.0);
        assert_eq!(eval("def d = values; d.length + d[0]"), 4.0);
        let script = compile("values[3]", &ctx).unwrap();
        let e = script.execute(&[Value::double_array(&[1.0])], &SumBinding).err().unwrap();
        assert_eq!(e.cause.kind, "array_index_out_of_bounds_exception");
        assert!(compile("values.size", &ctx).is_err());
    }

    #[test]
    fn literal_conditions_are_extraneous() {
        let iae = |s| compile_error(s).2;
        assert_eq!(iae("if (false) { return 1 }"), "extraneous if block");
        assert_eq!(iae("if (true) { return 1 } else { return 2 }"), "extraneous if block");
        assert_eq!(iae("while (false) { return 1 }"), "extraneous while loop");
        assert_eq!(iae("while (true);"), "no paths escape from while loop");
        assert_eq!(iae("do { return 1 } while (false)"), "extraneous do-while loop");
        assert_eq!(iae("for (;false;) { return 1 }"), "extraneous for loop");
        assert_eq!(iae("for (;true;);"), "no paths escape from for loop");
    }

    #[test]
    fn escapes_are_checked_as_the_semantic_phase_does() {
        let err = |s| {
            let (offset, _, reason) = compile_error(s);
            (offset, reason)
        };
        assert_eq!(err("int i = 0; while (i < 3) { return 1 } return 2"), (11, "extraneous while loop".into()));
        assert_eq!(err("for (int i = 0; i < 3; i++) { return i } return 9"), (0, "extraneous for loop".into()));
        assert_eq!(err("int i = 0; do { i++; continue } while (i < 3); return i"), (21, "extraneous continue statement".into()));
        assert_eq!(err("if (params.x == null) { return 1 } else { return 2 } return 3"), (0, "invalid block: unreachable statement".into()));
        assert_eq!(err("int f() { while (true) { return 1 } } f()"), (10, "extraneous while loop".into()));
        assert_eq!(err("break"), (0, "invalid break statement: not inside loop".into()));
        assert_eq!(double("int i = 0; while (true) { i++; if (i > 3) { break } } return i"), 4.0);
        assert_eq!(double("int f() { while (true) { if (params.m > 0) { return 1 } } } f()"), 1.0);
        assert_eq!(double("int t = 0; for (int i = 0; i < 4; i++) { if (i == 2) { continue } t += i } return t"), 4.0);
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
    fn primitive_arrays_are_made_by_size_or_values() {
        assert_eq!(double("float[] q = new float[3]; q[1] = 2; q[2] = 1.5f; q[0] + q[1] + q[2] + q.length"), 6.5);
        assert_eq!(double("byte[] b = new byte[] {1, -2, 3}; b[1] * b.length"), -6.0);
        assert_eq!(double("def a = new long[] {4L, 5L}; a[-1]"), 5.0);
        assert_eq!(runtime_error("int n = -1; float[] q = new float[n]; q.length", vec![]).1, "negative_array_size_exception");
        assert_eq!(compile_error("byte[] b = new byte[] {300}; b[0]").2, "Cannot cast from [int] to [byte].");
        assert_eq!(compile_error("new float[2]; 1").2, "not a statement: result not used from new array");
    }

    #[test]
    fn a_catch_takes_the_exceptions_of_its_class() {
        assert_eq!(double("int z = 0; try { return 1 / z } catch (ArithmeticException e) { return e.getMessage().length() }"), 9.0);
        assert_eq!(double("int z = 0; try { return 1 / z } catch (NullPointerException e) { return 1 } catch (RuntimeException e) { return 2 }"), 2.0);
        assert_eq!(double("try { Integer.parseInt('x') } catch (IllegalArgumentException e) { return 3 } return 4"), 3.0);
        assert_eq!(double("int r = 0; try { r = 1 } catch (Exception e) { r = 2 } r"), 1.0);
        assert_eq!(double("try { throw new IllegalStateException('s') } catch (Exception e) { return e.toString().length() }"), 34.0);
        let (_, kind, reason) = runtime_error("int z = 0; try { return 1 / z } catch (NullPointerException e) { return 1 }", vec![]);
        assert_eq!((kind.as_str(), reason.as_str()), ("arithmetic_exception", "/ by zero"));
        let (_, kind, reason) = runtime_error("throw new UnsupportedOperationException('no')", vec![]);
        assert_eq!((kind.as_str(), reason.as_str()), ("unsupported_operation_exception", "no"));
        assert_eq!(compile_error("try { return 1 } catch (String e) { return 2 }").2, "cannot cast from [java.lang.String] to [java.lang.Exception]");
        assert_eq!(compile_error("try { return 1 } catch (Exception String) { return 2 }").2, "invalid catch declaration: type [String] cannot be a name");
        assert_eq!(compile_error("try { return 1 } catch (Foo e) { return 2 }").2, "invalid catch declaration: cannot resolve type [Foo]");
        assert_eq!(compile_error("try { } catch (Exception e) { return 2 } return 3").2, "extraneous try statement");
    }

    #[test]
    fn an_int_literal_takes_a_narrow_target_type_when_it_fits() {
        assert_eq!(double("short s = -1; byte b = 127; char c = 65; s + b + c"), 191.0);
        assert_eq!(double("short s = 0x7fff; return s"), 32767.0);
        assert_eq!(compile_error("byte b = 128; b").2, "Cannot cast from [int] to [byte].");
        assert_eq!(compile_error("short s = 1L; s").2, "Cannot cast from [long] to [short].");
        assert_eq!(compile_error("short s = 1; s += 1; byte b = 0; b = -129; b").2, "Cannot cast from [int] to [byte].");
    }

    #[test]
    fn string_join_reads_an_iterable_of_char_sequences() {
        assert_eq!(double("String.join('|', ['a', null, 'b']).length()"), 8.0);
        assert_eq!(double("String.join(', ', new ArrayList()).length()"), 0.0);
        let (_, kind, reason) = runtime_error("String.join(',', params.v).length()", vec![("v", Value::list(vec![Value::Int(1)]))]);
        assert_eq!((kind.as_str(), reason.as_str()), ("class_cast_exception", "class java.lang.Integer cannot be cast to class java.lang.CharSequence"));
    }

    #[test]
    fn constants_and_string_builders_run() {
        // an enum constant is a value, not a null
        assert_eq!(double("ChronoField.ERA.toString().length()"), 3.0);
        assert_eq!(double("ChronoUnit.DAYS == ChronoUnit.DAYS ? 1 : 0"), 1.0);
        assert_eq!(double("StringBuilder b = new StringBuilder('ab'); b.append(1).insert(0, b); b.toString().length()"), 6.0);
        assert_eq!(double("new StringBuilder('a') == new StringBuilder('a') ? 1 : 0"), 0.0);
        assert_eq!(compile_error("new StringBuilder().isEmpty()").2, "member method [java.lang.StringBuilder, isEmpty/0] not found");
    }

    #[test]
    fn compile_errors_match_painless() {
        assert_eq!(compile_error("int x = 1.5; x"), (8, "class_cast_exception".into(), "Cannot cast from [double] to [int].".into()));
        assert_eq!(compile_error("foo(1)"), (0, "illegal_argument_exception".into(), "Unknown call [foo] with [1] arguments.".into()));
        assert_eq!(compile_error("'a' + 1"), (0, "class_cast_exception".into(), "Cannot cast from [java.lang.String] to [double].".into()));
        assert_eq!(compile_error("1 +").2, "unexpected end of script.");
        assert_eq!(compile_error("x + 1").2, "cannot resolve symbol [x]");
        // a partial type name, reported by the node that takes it as a value
        for (source, offset, name) in [
            ("foo.bar()", 3, "foo"),
            ("foo.bar.baz", 7, "foo.bar.baz"),
            ("1 + foo.bar.baz()", 11, "foo.bar"),
            ("foo.bar[1]", 3, "foo.bar"),
            ("foo.bar(1).baz", 3, "foo"),
            ("foo?.bar.baz", 8, "foo.bar.baz"),
            ("foo[0]", 0, "foo"),
        ] {
            let (at, kind, reason) = compile_error(source);
            assert_eq!((at, kind.as_str(), reason), (offset, "illegal_argument_exception", format!("cannot resolve symbol [{name}]")), "{source}");
        }
        assert_eq!(compile_error("int x = 1; int x = 2; x").2, "variable [x] is already defined");
        assert_eq!(compile_error("1 + 2; 3").2, "not a statement: result not used from addition operation [+]");
        // visitDot, visitBrace, visitSymbol, visitNull
        for (source, reason) in [
            ("params.m; 1", "result of dot operator [.] not used"),
            ("params['m']; 1", "result of brace operator not used"),
            ("int y = 1; y; 1", "variable [y] not used"),
            ("params; 1", "variable [params] not used"),
            ("String; 1", "static type [java.lang.String] not used"),
            ("null; 1", "null constant not used"),
        ] {
            assert_eq!(compile_error(source).2, format!("not a statement: {reason}"), "{source}");
        }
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

    /// a script returning a value of any type (Object)
    fn run_object(source: &str) -> Value {
        let ctx = Context { return_type: Some(Ty::class(types::OBJECT)), ..score_ctx() };
        let script = compile(source, &ctx).unwrap_or_else(|e| panic!("{source}: {e:?}"));
        script.execute(&[Value::map(Vec::new()), Value::Double(0.0)], &NoBindings).unwrap_or_else(|e| panic!("{source}: {e:?}"))
    }

    #[test]
    fn maps_iterate_in_their_java_order() {
        // String.hashCode buckets of a 16-bucket table: zebra 0, a 1, mid 9
        let fill = "m.put('mid', 1); m.put('a', 2); m.put('zebra', 3);";
        let s = |source: String| run_object(&source).to_java_string();
        assert_eq!(s(format!("Map m = new HashMap(); {fill} return m.keySet()")), "[zebra, a, mid]");
        assert_eq!(s(format!("Map m = new LinkedHashMap(); {fill} return m.keySet()")), "[mid, a, zebra]");
        assert_eq!(s(format!("Map m = [:]; {fill} return m")), "{zebra=3, a=2, mid=1}");
        assert_eq!(s(format!("Map m = [:]; {fill} return m.values()")), "[3, 2, 1]");
        assert_eq!(s(format!("Map m = [:]; {fill} String out = ''; for (e in m.entrySet()) {{ out += e.getKey() + e.getValue() }} return out")), "zebra3a2mid1");
        // the views write through
        assert_eq!(s(format!("Map m = [:]; {fill} m.keySet().remove('a'); return m")), "{zebra=3, mid=1}");
        assert_eq!(s(format!("Map m = [:]; {fill} for (e in m.entrySet()) {{ e.setValue(e.getValue() * 10) }} return m")), "{zebra=30, a=20, mid=10}");
        assert_eq!(s(format!("Map m = [:]; {fill} def k = m.keySet(); m.put('b', 4); return k.size() + ' ' + k.contains('b')")), "4 true");
        assert_eq!(s(format!("Map m = [:]; {fill} return m.values().contains(2) && !m.keySet().contains(2)")), "true");
        assert_eq!(s(format!("Map m = [:]; {fill} Map.Entry first = null; for (e in m.entrySet()) {{ if (first == null) {{ first = e }} }} return first")), "zebra=3");
        let e = run("Map m = [:]; m.keySet().add('x'); return 1", vec![]).unwrap_err();
        assert_eq!((e.cause.kind.as_str(), e.cause.reason.as_deref()), ("unsupported_operation_exception", None));
    }

    #[test]
    fn a_hash_map_table_grows_and_never_shrinks() {
        // Integer keys hash to themselves: 17 and 1 share bucket 1 of 16
        // buckets, then 17 moves to bucket 17 of 32 once 13 entries are in
        let mut m = value::JMap::hash(vec![(Value::Int(17), Value::Null), (Value::Int(1), Value::Null)]);
        assert_eq!(m.iteration_order(), vec![0, 1]);
        for k in 100..111 {
            m.put(Value::Int(k), Value::Null);
        }
        let order = m.iteration_order();
        let at = |i: usize| order.iter().position(|&o| o == i);
        assert!(at(1) < at(0));
        m.truncate(2);
        assert_eq!(m.iteration_order(), vec![1, 0]);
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
        // the arguments' last debug line, as Elasticsearch reports it
        let (offset, _, _) = runtime_error("def x = null; x.add(params.v.size())", vec![("v", Value::list(vec![]))]);
        assert_eq!(offset, 28);
        let (_, _, reason) = runtime_error("def x = null; x.foo = 1", vec![]);
        assert_eq!(reason, "cannot access method/field [foo] from a null def reference");
        let e = run("int i = 0; while (true) { i++ }", vec![]).unwrap_err();
        assert_eq!(e.cause.reason.as_deref(), Some("The maximum number of statements that can be executed in a loop has been reached."));
    }

    #[test]
    fn constants_fold_at_compile_time() {
        for (source, offset) in [("1/0", 0), ("return 2 + 1L % 0", 11), ("(int)2L / (byte)0", 0)] {
            let e = compile(source, &score_ctx()).err().expect("a compile error");
            assert_eq!((e.position.map(|p| p.offset), e.cause.kind.as_str(), e.cause.reason.as_deref()), (Some(offset), "arithmetic_exception", Some("/ by zero")));
        }
        assert!(compile("1.0 / 0", &score_ctx()).is_ok());
        assert!(compile("params.m / 0", &score_ctx()).is_ok());
        match run("return -(3 * 4) + (5 > 2 ? 1 : 0) + ('a' + 'b').length() + (true && !false ? 10 : 0)", vec![]) {
            Ok(Value::Double(v)) => assert_eq!(v, (-12 + 1 + 2 + 10) as f64),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn script_variables_are_writable_locals() {
        // PainlessSemanticAnalysisPhase.visitFunction declares the execute
        // arguments and getters as writable variables
        assert_eq!(double("_score = 5; return _score"), 5.0);
        assert_eq!(double("_score += 1; return _score"), 3.0);
        assert_eq!(double("params = [:]; params.x = 1.5; return params.x"), 1.5);
        // a rebinding stays within the run
        let script = compile("_score = 7; return _score", &score_ctx()).unwrap();
        let globals = [Value::map(Vec::new()), Value::Double(2.0)];
        script.execute(&globals, &NoBindings).unwrap();
        assert!(matches!(globals[1], Value::Double(d) if d == 2.0));
    }

    #[test]
    fn reads_global_reports_score_use() {
        assert!(compile("_score * 2", &score_ctx()).unwrap().reads_global(1));
        assert!(!compile("params.m", &score_ctx()).unwrap().reads_global(1));
    }

    #[test]
    fn lambdas_capture_by_value_and_run_where_they_are_given() {
        // typed: List.removeIf takes a Predicate
        assert_eq!(double("List l = [1, 2, 3, 4]; int k = 2; l.removeIf(x -> x > k); l.size()"), 2.0);
        // def: the lambda runs where the call resolves
        assert_eq!(double("def l = [1, 2, 3]; def t = [0]; l.each(x -> { t[0] += x }); t[0]"), 6.0);
        assert_eq!(double("def l = [3, 1, 2]; l.sort((a, b) -> b - a); l[0] * 100 + l[1] * 10 + l[2]"), 321.0);
        assert_eq!(double("def m = ['a': 1, 'b': 2, 'c': 3]; m.findAll((k, v) -> v > 1).size()"), 2.0);
        assert_eq!(double("def l = [1, 2, 3]; l.collect(x -> x * 2).sum(x -> x)"), 12.0);
        assert_eq!(double("def l = [7, 'ab']; def t = [0]; l.each(x -> { t[0] += x.hashCode() }); t[0]"), 7.0 + 3105.0);
        assert_eq!(double("Map m = [:]; m.computeIfAbsent('a', k -> 5); m.merge('a', 2, (o, n) -> o + n); m.a"), 7.0);
        // a lambda in a lambda captures through the one between
        assert_eq!(double("def l = [1, 2]; int k = 10; def t = [0]; l.each(x -> l.each(y -> { t[0] += x * y + k })); t[0]"), 49.0);
    }

    #[test]
    fn lambda_compile_errors() {
        assert_eq!(compile_error("List l = [1]; int k = 1; l.removeIf(x -> { k = 2; return true; }); 1").2, "Variable [k] is read-only.");
        // thrown without a location
        let e = run("List l = [1]; l.removeIf((x, y) -> true); 1", vec![]).unwrap_err();
        assert_eq!((e.position, e.script_stack.len()), (None, 0));
        assert_eq!(e.cause.reason.as_deref(), Some("Incorrect number of parameters for [test] in [java.util.function.Predicate]"));
        let e = run("List l = [1]; l.removeIf(x -> {}); 1", vec![]).unwrap_err();
        assert_eq!((e.position, e.cause.kind.as_str(), e.cause.reason), (None, "null_pointer_exception", None));
        assert_eq!(compile_error("List l = [1]; l.add(x -> 1); 1").2, "Cannot pass lambda to [def], not a functional interface");
        assert_eq!(compile_error("List l = [1]; int x = 1; l.removeIf(x -> true); 1").2, "variable [x] is already defined");
        // a lambda is only an argument
        assert_eq!(compile_error("def f = x -> 1; 1").2, "invalid sequence of tokens near ['->'].");
    }
}
