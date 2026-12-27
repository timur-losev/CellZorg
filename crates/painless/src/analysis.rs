// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/:
//   analysis-common/src/main/java/org/elasticsearch/analysis/common/AnalysisPredicateScript.java
//     (Token, execute(Token), PARAMETERS, the "analysis" CONTEXT)
//   analysis-common/src/main/resources/org/elasticsearch/analysis/common/painless_whitelist.txt
//   lang-painless/src/main/resources/org/elasticsearch/painless/java.lang.txt (CharSequence, Object)
//   lang-painless/src/main/java/org/elasticsearch/painless/lookup/PainlessLookupBuilder.java
//     (a nested class's imported name: AnalysisPredicateScript.Token)
//
// The `analysis` script context: AnalysisPredicateScript, which the
// `condition` and `predicate_token_filter` token filters compile their
// scripts in. A script returns a boolean and reads one variable, `token`
// (AnalysisPredicateScript.Token: the term, position, position increment
// and length, offsets, type and keyword flag of the current token). The
// context has no `params`: execute(Token) is all the script is given.
//
// token.term is the chain's term attribute, a CharSequence that is not a
// String: `token.term == 'abc'` is false (it equals only itself), and
// `token.term.toString() == 'abc'` is true. It serves CharSequence's
// methods as the JDK specifies them, its index checks failing with an
// IndexOutOfBoundsException as Objects.checkIndex and checkFromToIndex
// word it. A string concatenation, a regex and the String methods taking
// a CharSequence read it through toString / its UTF-16 units.

use std::rc::Rc;
use std::sync::OnceLock;

use crate::compile::Context;
use crate::error::{Cause, ScriptException};
use crate::lookup::Sig;
use crate::types::{Prim, Ty, OBJECT, STRING};
use crate::value::{HostObject, Value};
use crate::{Bindings, Script};

/// AnalysisPredicateScript.Token, by its canonical name
pub const TOKEN: &str = "org.elasticsearch.analysis.common.AnalysisPredicateScript.Token";

/// The term's runtime class in an Elasticsearch analysis chain: the
/// CharTermAttribute of the default attribute factory. A contract
/// string: it is the class name a runtime error names (a failed cast, a
/// missing dynamic method).
pub const TERM: &str = "org.apache.lucene.analysis.tokenattributes.PackedTokenAttributeImpl";

const CHAR_SEQUENCE: &str = "java.lang.CharSequence";

/// Token's binary name, which Object.toString prints
const TOKEN_BINARY: &str = "org.elasticsearch.analysis.common.AnalysisPredicateScript$Token";

const TOKEN_HANDLE: u64 = 0;
const TERM_HANDLE: u64 = 1;

/// One token as AnalysisPredicateScript.Token shows it: `position` is the
/// Token's running position (0-based, the sum of the increments less
/// one), the others the current attributes' values
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TokenView {
    pub term: String,
    pub position: i32,
    pub position_increment: i32,
    pub position_length: i32,
    pub start_offset: i32,
    pub end_offset: i32,
    /// TypeAttribute.type(), e.g. "<ALPHANUM>" or "word"
    pub token_type: String,
    pub keyword: bool,
}

/// AnalysisPredicateScript.CONTEXT ("analysis"): execute(Token token),
/// a boolean
pub fn analysis_context() -> &'static Context {
    static CONTEXT: OnceLock<Context> = OnceLock::new();
    CONTEXT.get_or_init(|| Context {
        return_type: Some(Ty::Prim(Prim::Boolean)),
        compile_time: Vec::new(),
        globals: vec![("token".into(), Ty::class(TOKEN))],
        bindings: Vec::new(),
        classes: Vec::new(),
    })
}

/// AnalysisPredicateScript.execute(token) of a script compiled in
/// analysis_context(): whether the token matches
pub fn execute_predicate(script: &Script, token: &TokenView) -> Result<bool, ScriptException> {
    let term = Rc::new(Term { units: token.term.encode_utf16().collect(), text: token.term.clone() });
    let handle = Rc::new(TokenHandle);
    let bindings = TokenBindings { view: token, token: handle.clone(), term };
    let result = script.execute(&[Value::Host(handle)], &bindings)?;
    Ok(matches!(result, Value::Bool(true)))
}

/// The imported and canonical names of Token
pub(crate) fn resolve_class(name: &str) -> Option<&'static str> {
    match name {
        "AnalysisPredicateScript.Token" | TOKEN => Some(TOKEN),
        _ => None,
    }
}

/// Token's supertypes, and the term's whitelisted ones (CharSequence)
pub(crate) fn supertypes(class: &str) -> Option<&'static [&'static str]> {
    match class {
        TOKEN => Some(&[TOKEN, OBJECT]),
        TERM => Some(&[TERM, CHAR_SEQUENCE, OBJECT]),
        _ => None,
    }
}

/// The methods painless_whitelist.txt lists for Token, and Object's
/// hashCode, which the whitelist gives every class
pub(crate) fn declared(class: &str, name: &str, arity: usize) -> Option<Sig> {
    if class != TOKEN {
        return None;
    }
    let s = |ret: Ty| Some(Sig { params: Vec::new(), ret });
    match (name, arity) {
        ("getTerm", 0) => s(Ty::class(CHAR_SEQUENCE)),
        ("getPosition" | "getPositionIncrement" | "getPositionLength" | "getStartOffset" | "getEndOffset" | "hashCode", 0) => {
            s(Ty::Prim(Prim::Int))
        }
        ("getType", 0) => s(Ty::class(STRING)),
        ("isKeyword", 0) => s(Ty::Prim(Prim::Boolean)),
        _ => None,
    }
}

/// The UTF-16 units of a value that is a token's term (the CharSequence
/// a regex or a String method reads); None for another value
pub(crate) fn term_units(v: &Value) -> Option<Vec<u16>> {
    match v {
        Value::Host(h) if h.class_name() == TERM => Some(h.to_java_string().encode_utf16().collect()),
        _ => None,
    }
}

/// The Token a script is given (its values are the bindings')
struct TokenHandle;

/// Object.hashCode of the Token: an identity hash (the JVM's is
/// arbitrary), here from the instance's address
fn identity(token: *const TokenHandle) -> i32 {
    ((token as usize) >> 4) as u32 as i32
}

impl HostObject for TokenHandle {
    fn class_name(&self) -> String {
        TOKEN.to_string()
    }
    fn supertypes(&self) -> Vec<String> {
        vec![TOKEN.to_string(), OBJECT.to_string()]
    }
    fn handle(&self) -> u64 {
        TOKEN_HANDLE
    }
    /// Object.toString: the binary name and the identity hash in hex
    fn to_java_string(&self) -> String {
        format!("{TOKEN_BINARY}@{:x}", identity(self))
    }
}

/// The token's term, in UTF-16 units (the units every index counts)
struct Term {
    text: String,
    units: Vec<u16>,
}

impl HostObject for Term {
    fn class_name(&self) -> String {
        TERM.to_string()
    }
    fn supertypes(&self) -> Vec<String> {
        vec![TERM.to_string(), CHAR_SEQUENCE.to_string(), OBJECT.to_string()]
    }
    fn handle(&self) -> u64 {
        TERM_HANDLE
    }
    /// toString: the term
    fn to_java_string(&self) -> String {
        self.text.clone()
    }
}

fn out_of_bounds(reason: String) -> Cause {
    Cause::new("index_out_of_bounds_exception", reason)
}

fn not_supported(name: &str, arity: usize) -> Cause {
    Cause::new("unsupported_operation_exception", format!("method [{TERM}, {name}/{arity}] is not supported yet"))
}

impl Term {
    /// CharSequence's methods and Object's
    fn call(&self, name: &str, args: &[Value]) -> Option<Result<Value, Cause>> {
        let int = |i: usize| args[i].as_i32().unwrap_or(0);
        let len = self.units.len();
        Some(Ok(match (name, args.len()) {
            ("length", 0) => Value::Int(len as i32),
            // Objects.checkIndex
            ("charAt", 1) => {
                let i = int(0);
                if i < 0 || i as usize >= len {
                    // CharTermAttributeImpl.charAt: Objects.checkIndex
                    let mut c = out_of_bounds(format!("Index {i} out of bounds for length {len}"));
                    c.frames = [
                        "jdk.internal.util.Preconditions.outOfBounds(Preconditions.java:100)",
                        "jdk.internal.util.Preconditions.outOfBoundsCheckIndex(Preconditions.java:106)",
                        "jdk.internal.util.Preconditions.checkIndex(Preconditions.java:302)",
                        "java.util.Objects.checkIndex(Objects.java:365)",
                    ]
                    .iter()
                    .map(|f| format!("java.base/{f}"))
                    .collect();
                    c.frames.push(
                        "org.apache.lucene.core@10.5.2/org.apache.lucene.analysis.tokenattributes.CharTermAttributeImpl.charAt(CharTermAttributeImpl.java:105)"
                            .to_string(),
                    );
                    return Some(Err(c));
                }
                Value::Char(self.units[i as usize])
            }
            // Objects.checkFromToIndex, then a new String of the units
            ("subSequence", 2) => {
                let (start, end) = (int(0), int(1));
                if start < 0 || start > end || end as i64 > len as i64 {
                    return Some(Err(out_of_bounds(format!("Range [{start}, {end}) out of bounds for length {len}"))));
                }
                Value::str(&String::from_utf16_lossy(&self.units[start as usize..end as usize]))
            }
            ("toString", 0) => Value::str(&self.text),
            // equal only to itself: never to a String
            ("equals", 1) => Value::Bool(matches!(&args[0], Value::Host(h) if h.class_name() == TERM && h.handle() == TERM_HANDLE)),
            // the class's hashCode packs the term with the token's other
            // attributes; it is not reproduced here
            ("hashCode", 0) => return Some(Err(not_supported(name, 0))),
            // CharSequence's chars() and codePoints(): their IntStream
            // over this class is not served
            ("chars" | "codePoints", 0) => return Some(Err(not_supported(name, 0))),
            _ => return None,
        }))
    }
}

/// Token's getters over the view, and the term's methods
struct TokenBindings<'a> {
    view: &'a TokenView,
    token: Rc<TokenHandle>,
    term: Rc<Term>,
}

impl Bindings for TokenBindings<'_> {
    fn call(&self, _: usize, _: &[Value]) -> Result<Value, Cause> {
        unreachable!("the analysis context binds no functions")
    }

    fn host_call(&self, handle: u64, name: &str, args: &[Value]) -> Option<Result<Value, Cause>> {
        if handle == TERM_HANDLE {
            return self.term.call(name, args);
        }
        if handle != TOKEN_HANDLE {
            return None;
        }
        let v = self.view;
        Some(Ok(match (name, args.len()) {
            // the same term object on every call, as Token's own field
            ("getTerm", 0) => Value::Host(self.term.clone()),
            ("getPosition", 0) => Value::Int(v.position),
            ("getPositionIncrement", 0) => Value::Int(v.position_increment),
            ("getPositionLength", 0) => Value::Int(v.position_length),
            ("getStartOffset", 0) => Value::Int(v.start_offset),
            ("getEndOffset", 0) => Value::Int(v.end_offset),
            ("getType", 0) => Value::str(&v.token_type),
            ("isKeyword", 0) => Value::Bool(v.keyword),
            ("hashCode", 0) => Value::Int(identity(Rc::as_ptr(&self.token))),
            ("toString", 0) => Value::str(&self.token.to_java_string()),
            ("equals", 1) => Value::Bool(matches!(&args[0], Value::Host(h) if h.class_name() == TOKEN)),
            _ => return None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(term: &str) -> TokenView {
        TokenView {
            term: term.to_string(),
            position: 1,
            position_increment: 1,
            position_length: 1,
            start_offset: 4,
            end_offset: 4 + term.len() as i32,
            token_type: "<ALPHANUM>".to_string(),
            keyword: false,
        }
    }

    fn compile(source: &str) -> Script {
        crate::compile(source, analysis_context()).unwrap_or_else(|e| panic!("{source}: {e:?}"))
    }

    fn run(source: &str, token: &TokenView) -> Result<bool, ScriptException> {
        execute_predicate(&compile(source), token)
    }

    fn test(source: &str, token: &TokenView) -> bool {
        run(source, token).unwrap_or_else(|e| panic!("{source}: {e:?}"))
    }

    fn failure(source: &str, token: &TokenView) -> (String, String) {
        match run(source, token) {
            Err(e) => (e.cause.kind, e.cause.reason.unwrap_or_default()),
            Ok(b) => panic!("{source}: returned {b}"),
        }
    }

    fn compile_failure(source: &str) -> ScriptException {
        match crate::compile(source, analysis_context()) {
            Err(e) => e,
            Ok(_) => panic!("{source}: compiled"),
        }
    }

    #[test]
    fn the_term_length_decides() {
        assert!(test("token.term.length() > 5", &view("analysis")));
        assert!(!test("token.term.length() > 5", &view("abc")));
    }

    #[test]
    fn getter_shortcuts_read_the_token() {
        let source = "token.position >= 1 && token.positionIncrement > 0 && token.startOffset > 0 && token.endOffset > 0 \
                      && (token.positionLength == 1 || token.type == 'a' || token.keyword)";
        assert!(test(source, &view("abc")));
        let mut t = view("abc");
        t.position_length = 2;
        assert!(!test(source, &t));
        t.token_type = "a".to_string();
        assert!(test(source, &t));
        t.token_type = "b".to_string();
        t.keyword = true;
        assert!(test(source, &t));
        t.start_offset = 0;
        assert!(!test(source, &t));
    }

    #[test]
    fn the_methods_are_callable_by_name() {
        assert!(test("token.getTerm().toString() == 'abc'", &view("abc")));
        assert!(!test("token.isKeyword()", &view("abc")));
        let mut t = view("abc");
        t.keyword = true;
        assert!(test("token.isKeyword()", &t));
        assert!(test("token.getType() == '<ALPHANUM>' && token.getPosition() == 1 && token.getPositionIncrement() == 1", &t));
        assert!(test("token.getPositionLength() == 1 && token.getStartOffset() == 4 && token.getEndOffset() == 7", &t));
        assert!(test("AnalysisPredicateScript.Token t = token; return t.term.length() == 3", &t));
    }

    #[test]
    fn the_term_is_not_a_string() {
        assert!(!test("token.term == 'abc'", &view("abc")));
        assert!(!test("'abc' == token.term", &view("abc")));
        assert!(!test("token.term.equals('abc')", &view("abc")));
        assert!(test("token.term.toString() == 'abc'", &view("abc")));
        assert!(test("token.term == token.term && token.term.equals(token.getTerm())", &view("abc")));
        assert!(test("def t = token.term; return t == token.term", &view("abc")));
        assert!(test("token.term instanceof CharSequence && !(token.term instanceof String)", &view("abc")));
        // concatenation goes through toString
        assert!(test("('<' + token.term + '>') == '<abc>'", &view("abc")));
        assert!(test("String.valueOf(token.term) == 'abc'", &view("abc")));
        assert!(test("'xabcx'.contains(token.term)", &view("abc")));
        assert!(test("new StringBuilder(token.term).reverse().toString() == 'cba'", &view("abc")));
    }

    #[test]
    fn char_sequence_methods() {
        assert!(test("token.term.charAt(1) == (char)'b'", &view("abc")));
        assert!(test("token.term.subSequence(1, 3).toString() == 'bc'", &view("abc")));
        // subSequence is a new String
        assert!(test("token.term.subSequence(0, 3) == 'abc'", &view("abc")));
        // CharSequence.subSequence now declared: a String's is substring
        assert!(test("'xbcx'.subSequence(1, 3) == 'bc' && token.term.toString().subSequence(0, 1) == 'a'", &view("abc")));
        assert!(test("def t = token.term; return t.length() == 3 && t.charAt(0) == (char)'a'", &view("abc")));
        // UTF-16 units: an astral character counts two
        assert!(test("token.term.length() == 3", &view("a\u{1F600}")));
    }

    #[test]
    fn index_checks_throw_index_out_of_bounds() {
        let expected = |r: &str| ("index_out_of_bounds_exception".to_string(), r.to_string());
        assert_eq!(failure("token.term.charAt(10) == (char)'a'", &view("hello")), expected("Index 10 out of bounds for length 5"));
        assert_eq!(failure("token.term.charAt(-1) == (char)'a'", &view("hello")), expected("Index -1 out of bounds for length 5"));
        assert_eq!(failure("token.term.subSequence(3, 2) == ''", &view("hello")), expected("Range [3, 2) out of bounds for length 5"));
        assert_eq!(failure("token.term.subSequence(0, 6) == ''", &view("hello")), expected("Range [0, 6) out of bounds for length 5"));
        let e = run("token.term.charAt(10) == (char)'a'", &view("hello")).unwrap_err();
        assert_eq!(e.reason, "runtime error");
    }

    #[test]
    fn regexes_read_the_term() {
        // =~ and ==~ take a String (the operand is cast to one): a
        // CharSequence does not compile, its toString does
        let e = compile_failure("token.term ==~ /a.c/");
        assert_eq!(e.cause.reason.as_deref(), Some("Cannot cast from [java.lang.CharSequence] to [java.lang.String]."));
        assert!(test("token.term.toString() ==~ /a.c/", &view("abc")));
        assert!(!test("token.term.toString() ==~ /a.c/", &view("abcd")));
        assert!(test("token.term.toString() =~ /bc/", &view("abcd")));
        assert!(test("/b/.matcher(token.term).find()", &view("abc")));
        assert!(test("token.term.replaceAll(/b/, m -> 'x') == 'axc'", &view("abc")));
    }

    #[test]
    fn unserved_methods_are_not_supported_yet() {
        let (kind, reason) = failure("token.term.chars().count() > 0", &view("abc"));
        assert_eq!(kind, "unsupported_operation_exception");
        assert!(reason.contains("chars/0] is not supported yet"), "{reason}");
        let (kind, _) = failure("token.term.hashCode() != 0", &view("abc"));
        assert_eq!(kind, "unsupported_operation_exception");
    }

    #[test]
    fn the_token_is_an_object() {
        assert!(test(
            "token.toString().startsWith('org.elasticsearch.analysis.common.AnalysisPredicateScript$Token@')",
            &view("abc")
        ));
        assert!(test("token.equals(token) && token.hashCode() == token.hashCode()", &view("abc")));
    }

    #[test]
    fn compile_errors() {
        // the result is a boolean
        let e = compile_failure("return 1");
        assert_eq!(e.reason, "compile error");
        assert_eq!(e.cause.kind, "class_cast_exception");
        // no params in this context
        assert_eq!(compile_failure("params.x == 1").cause.kind, "illegal_argument_exception");
        // the whitelist holds Token and CharSequence whole
        let e = compile_failure("token.getFoo() == 1");
        assert_eq!(e.cause.reason.as_deref(), Some(format!("member method [{TOKEN}, getFoo/0] not found").as_str()));
        let e = compile_failure("token.term.isEmpty()");
        assert_eq!(e.cause.reason.as_deref(), Some("member method [java.lang.CharSequence, isEmpty/0] not found"));
        let e = compile_failure("token.foo");
        assert_eq!(e.cause.kind, "illegal_argument_exception");
    }
}
