// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/lang-painless/src/main/:
//   resources/org/elasticsearch/painless/java.util.regex.txt
//   resources/org/elasticsearch/painless/java.lang.txt (CharSequence)
//   java/org/elasticsearch/painless/api/Augmentation.java (the regex
//     augmentations, wrapRegexReceiver, limitExceeded)
//   java/org/elasticsearch/painless/CompilerSettings.java (the regex settings)
//   java/org/elasticsearch/painless/phase/DefaultSemanticAnalysisPhase.java
//     (visitRegex)
// and server/src/main/java/org/elasticsearch/common/text/ReadLimitedCharSequence.java.

//! java.util.regex as Painless exposes it: regex literals, the `=~` and
//! `==~` operators, Pattern and Matcher with their whitelisted methods,
//! and CharSequence's replaceAll and replaceFirst given a function. The
//! engine is the clean-room cr-java-regex crate; this module is the
//! Painless side: the whitelist, the augmentations and the regex limit.
//!
//! The limit: an input a limited entry point (`=~`, `==~`, matcher,
//! split, splitAsStream, replaceAll and replaceFirst with a function) is
//! given may be read `factor × length` times, the reads counted per
//! wrapper (ReadLimitedCharSequence), so per Matcher over its whole life.
//! JVM artifact: the wrapper is a CharSequence counting charAt; here the
//! engine counts its own reads against a budget.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicI32, Ordering};

use cr_java_regex::{MatchError, Matcher, Pattern};

use crate::error::{Cause, CompileError};
use crate::lookup::Sig;
use crate::types::{Prim, Ty, OBJECT, STRING};
use crate::value::{npe, Value};

pub const PATTERN: &str = "java.util.regex.Pattern";
pub const MATCHER: &str = "java.util.regex.Matcher";
/// The class of Pattern.asPredicate's lambda (the JVM adds a hidden
/// class's address to it)
pub const PREDICATE_LAMBDA: &str = "java.util.regex.Pattern$$Lambda";
const CHAR_SEQUENCE: &str = "java.lang.CharSequence";
const PREDICATE: &str = "java.util.function.Predicate";
const FUNCTION: &str = "java.util.function.Function";
const STREAM: &str = "java.util.stream.Stream";

/// Augmentation.UNLIMITED_PATTERN_FACTOR and DISABLED_PATTERN_FACTOR
pub const UNLIMITED: i32 = 0;
pub const DISABLED: i32 = -1;

const ENABLED_KEY: &str = "script.painless.regex.enabled";
const LIMIT_FACTOR_KEY: &str = "script.painless.regex.limit-factor";

/// CompilerSettings.getAppliedRegexLimitFactor of the node's settings:
/// script.painless.regex.enabled `limited` (the default) applies
/// script.painless.regex.limit-factor (default 6), `true` none, `false`
/// disables regexes. Both are node settings, fixed at startup, so the
/// node holds the one value every script compiles with.
static APPLIED_FACTOR: AtomicI32 = AtomicI32::new(6);

/// The node's regex settings (PainlessScriptEngine's constructor reading
/// REGEX_ENABLED and REGEX_LIMIT_FACTOR); a value that does not parse
/// fails the node's start with Setting.get's message
pub fn configure(enabled: Option<&str>, limit_factor: Option<&str>) -> Result<(), String> {
    let factor = match limit_factor {
        None => 6,
        Some(v) => match v.parse::<i64>() {
            // Setting.intSetting(key, 6, 1): parseInt's bounds
            Ok(n) if n < 1 => return Err(format!("Failed to parse value [{v}] for setting [{LIMIT_FACTOR_KEY}] must be >= 1")),
            Ok(n) if n > i32::MAX as i64 => {
                return Err(format!("Failed to parse value [{v}] for setting [{LIMIT_FACTOR_KEY}] must be <= {}", i32::MAX))
            }
            Ok(n) => n as i32,
            Err(_) => return Err(format!("Failed to parse value [{v}] for setting [{LIMIT_FACTOR_KEY}]")),
        },
    };
    let applied = match enabled.unwrap_or("limited") {
        "true" => UNLIMITED,
        "false" => DISABLED,
        "limited" => factor,
        other => return Err(format!("Failed to parse value [{other}] for setting [{ENABLED_KEY}]")),
    };
    APPLIED_FACTOR.store(applied, Ordering::Relaxed);
    Ok(())
}

/// The limit factor scripts apply (regex_limit_factor, injected into the
/// augmentations)
pub fn applied_factor() -> i32 {
    APPLIED_FACTOR.load(Ordering::Relaxed)
}

/// A regex literal's compiled Pattern, an IR constant: equal when the
/// same Pattern
#[derive(Clone, Debug)]
pub struct Compiled(pub Pattern);

impl PartialEq for Compiled {
    fn eq(&self, other: &Compiled) -> bool {
        self.0.same(&other.0)
    }
}

/// visitRegex: a literal used as a value, with regexes enabled, its flag
/// letters mapped to Pattern's flags, compiled while the script compiles.
/// `at`: the byte offset of the literal's opening slash.
pub fn compile_literal(at: usize, pattern: &str, flags: &str) -> Result<Compiled, CompileError> {
    if applied_factor() == DISABLED {
        return Err(CompileError::at(
            at,
            "illegal_state_exception",
            "Regexes are disabled. Set [script.painless.regex.enabled] to [true] in elasticsearch.yaml to allow them. \
             Be careful though, regexes break out of Painless's protection against deep recursion and long loops.",
        ));
    }
    let mut bits = 0u32;
    for flag in flags.chars() {
        bits |= match flag {
            'c' => cr_java_regex::CANON_EQ,
            'i' => cr_java_regex::CASE_INSENSITIVE,
            'l' => cr_java_regex::LITERAL,
            'm' => cr_java_regex::MULTILINE,
            's' => cr_java_regex::DOTALL,
            'U' => cr_java_regex::UNICODE_CHARACTER_CLASS,
            'u' => cr_java_regex::UNICODE_CASE,
            'x' => cr_java_regex::COMMENTS,
            other => return Err(CompileError::iae(at, format!("invalid regular expression: unknown flag [{other}]"))),
        };
    }
    match Pattern::compile(pattern, bits) {
        Ok(p) => Ok(Compiled(p)),
        Err(cr_java_regex::CompileError::Syntax(pse)) => {
            // the error's location: the literal's offset + 1 + the
            // exception's index (UTF-16 units of the script)
            let offset = offset_after(at, pattern, flags, pse.index());
            let mut cause = Cause::new(
                "illegal_argument_exception",
                format!(
                    "invalid regular expression: could not compile regex constant [{pattern}] with flags [{flags}]: {}",
                    pse.description()
                ),
            );
            cause.caused_by = Some(Box::new(Cause::new("pattern_syntax_exception", pse.message())));
            Err(CompileError { offset, cause })
        }
        Err(cr_java_regex::CompileError::Unsupported(what)) => Err(CompileError::unsupported(at, &format!("{what} in a regex"))),
        // how Painless reports the JDK's "Pattern too complex" was not
        // probed (errors.md §2.8): the flag stays refused
        Err(cr_java_regex::CompileError::TooComplex) => Err(CompileError::unsupported(at, "the CANON_EQ flag in a regex")),
    }
}

/// The byte offset `1 + index` UTF-16 units past the literal's slash at
/// `at`: within the pattern, then over the closing slash and the flags
/// (an index past them stays at their end)
fn offset_after(at: usize, pattern: &str, flags: &str, index: i64) -> usize {
    if index < 0 {
        return at;
    }
    let mut units = 0i64;
    let mut bytes = 0usize;
    for c in pattern.chars() {
        if units >= index {
            break;
        }
        units += c.len_utf16() as i64;
        bytes += c.len_utf8();
    }
    let rest = (index - units).clamp(0, 1 + flags.len() as i64) as usize;
    at + 1 + bytes + rest
}

/// A Matcher scripts hold: the engine's matcher, and what the limit's
/// error names, fixed when the matcher was made (the pattern it was made
/// with, whatever usePattern sets later, and the factor)
#[derive(Debug)]
pub struct MatcherObj {
    m: Matcher,
    origin: Pattern,
    factor: i32,
}

/// A value of these classes
pub fn class_name(o: &crate::time::Obj) -> Option<&'static str> {
    Some(match o {
        crate::time::Obj::Pattern(_) => PATTERN,
        crate::time::Obj::Matcher(_) => MATCHER,
        crate::time::Obj::PatternPredicate(_) => PREDICATE_LAMBDA,
        _ => return None,
    })
}

pub fn resolve_class(name: &str) -> Option<&'static str> {
    match name {
        "Pattern" | "java.util.regex.Pattern" => Some(PATTERN),
        "Matcher" | "java.util.regex.Matcher" => Some(MATCHER),
        _ => None,
    }
}

pub fn supertypes(class: &str) -> Option<&'static [&'static str]> {
    match class {
        PATTERN => Some(&[PATTERN, OBJECT]),
        MATCHER => Some(&[MATCHER, OBJECT]),
        PREDICATE_LAMBDA => Some(&[PREDICATE_LAMBDA, PREDICATE, OBJECT]),
        _ => None,
    }
}

/// The whitelist holds both classes whole
pub fn complete_class(class: &str) -> bool {
    matches!(class, PATTERN | MATCHER)
}

/// The methods java.util.regex.txt lists, and CharSequence's regex
/// augmentations (java.lang.txt)
pub fn declared(class: &str, name: &str, arity: usize) -> Option<Sig> {
    let s = |params: Vec<Ty>, ret: Ty| Some(Sig { params, ret });
    let int = || Ty::Prim(Prim::Int);
    let boolean = || Ty::Prim(Prim::Boolean);
    let string = || Ty::class(STRING);
    let cs = || Ty::class(CHAR_SEQUENCE);
    let matcher = || Ty::class(MATCHER);
    match (class, name, arity) {
        (CHAR_SEQUENCE, "replaceAll" | "replaceFirst", 2) => s(vec![Ty::class(PATTERN), Ty::class(FUNCTION)], string()),
        (PATTERN, "asPredicate", 0) => s(vec![], Ty::class(PREDICATE)),
        (PATTERN, "flags", 0) => s(vec![], int()),
        (PATTERN, "matcher", 1) => s(vec![cs()], matcher()),
        (PATTERN, "pattern", 0) => s(vec![], string()),
        (PATTERN, "split", 1) => s(vec![cs()], Ty::class("java.lang.String[]")),
        (PATTERN, "split", 2) => s(vec![cs(), int()], Ty::class("java.lang.String[]")),
        (PATTERN, "splitAsStream", 1) => s(vec![cs()], Ty::class(STREAM)),
        (MATCHER, "end" | "start" | "groupCount" | "regionEnd" | "regionStart", 0) => s(vec![], int()),
        (MATCHER, "end" | "start", 1) => s(vec![int()], int()),
        (MATCHER, "find" | "hasAnchoringBounds" | "hasTransparentBounds" | "hitEnd" | "lookingAt" | "matches" | "requireEnd", 0) => {
            s(vec![], boolean())
        }
        (MATCHER, "find", 1) => s(vec![int()], boolean()),
        (MATCHER, "group", 0) => s(vec![], string()),
        (MATCHER, "group", 1) => s(vec![int()], string()),
        (MATCHER, "namedGroup", 1) => s(vec![string()], string()),
        (MATCHER, "pattern", 0) => s(vec![], Ty::class(PATTERN)),
        (MATCHER, "region", 2) => s(vec![int(), int()], matcher()),
        (MATCHER, "replaceAll" | "replaceFirst", 1) => s(vec![string()], string()),
        (MATCHER, "reset", 0) => s(vec![], matcher()),
        (MATCHER, "useAnchoringBounds" | "useTransparentBounds", 1) => s(vec![boolean()], matcher()),
        (MATCHER, "usePattern", 1) => s(vec![Ty::class(PATTERN)], matcher()),
        _ => None,
    }
}

/// Pattern.quote and Matcher.quoteReplacement
pub fn static_method(class: &str, name: &str, arity: usize) -> Option<Sig> {
    match (class, name, arity) {
        (PATTERN, "quote", 1) | (MATCHER, "quoteReplacement", 1) => Some(Sig { params: vec![Ty::class(STRING)], ret: Ty::class(STRING) }),
        _ => None,
    }
}

pub fn call_static(class: &str, name: &str, args: &[Value]) -> Option<Result<Value, Cause>> {
    Some(match (class, name, args) {
        (PATTERN, "quote", [Value::Null]) => Err(npe("String.indexOf(String)", "s")),
        (PATTERN, "quote", [s]) => Ok(Value::str(&Pattern::quote(&s.to_java_string()))),
        (MATCHER, "quoteReplacement", [Value::Null]) => Err(npe("String.indexOf(int)", "s")),
        (MATCHER, "quoteReplacement", [s]) => Ok(Value::str(&cr_java_regex::quote_replacement(&s.to_java_string()))),
        _ => return None,
    })
}

/// A CharSequence argument's UTF-16 units: a String's, a
/// StringBuilder's or an analysis token's term (None: none of them)
pub(crate) fn units(v: &Value) -> Option<Vec<u16>> {
    match v {
        Value::Str(s) => Some(s.encode_utf16().collect()),
        Value::Obj(crate::time::Obj::StringBuilder(b)) => Some(b.borrow().units().to_vec()),
        Value::Host(_) => crate::analysis::term_units(v),
        _ => None,
    }
}

/// The input a limited entry point wraps: ReadLimitedCharSequence's
/// construction reads its length (a null fails there)
fn wrapped(v: &Value) -> Result<Vec<u16>, Cause> {
    if v.is_null() {
        return Err(npe("java.lang.CharSequence.length()", "wrapped"));
    }
    units(v).ok_or_else(|| crate::augmentation::cast_failure(v, CHAR_SEQUENCE))
}

/// The budget of a wrapped input: readLimit = length × factor (an int);
/// none when unlimited
fn budget(len: usize, factor: i32) -> Option<u64> {
    (factor != UNLIMITED).then(|| read_limit(len, factor).max(0) as u64)
}

fn read_limit(len: usize, factor: i32) -> i32 {
    (len as i32).wrapping_mul(factor)
}

/// Augmentation.limitExceeded: a CircuitBreakingException (durability
/// TRANSIENT) naming the pattern, the factor, the limit and the input
fn limit_exceeded(pattern: &Pattern, factor: i32, text: &[u16]) -> Cause {
    const MAX_STRING_OUTPUT: usize = 64;
    let shown = if text.len() <= MAX_STRING_OUTPUT {
        String::from_utf16_lossy(text)
    } else {
        format!("{}...", String::from_utf16_lossy(&text[..MAX_STRING_OUTPUT - 3]))
    };
    let mut c = Cause::new(
        "circuit_breaking_exception",
        format!(
            "[scripting] Regular expression considered too many characters, pattern: [{}], limit factor: [{factor}], char limit: [{}], wrapped: [{shown}], this limit can be changed by the [{LIMIT_FACTOR_KEY}] setting",
            pattern.pattern(),
            read_limit(text.len(), factor)
        ),
    );
    c.elasticsearch = true;
    c
}

/// An error of the engine as the JDK's exception
fn match_error(e: MatchError, pattern: &Pattern, factor: i32, text: &[u16]) -> Cause {
    match e {
        MatchError::IllegalState(m) => Cause::new("illegal_state_exception", m),
        MatchError::IndexOutOfBounds(m) => Cause::new("index_out_of_bounds_exception", m),
        MatchError::IllegalArgument(m) => Cause::new("illegal_argument_exception", m),
        MatchError::LimitExceeded => limit_exceeded(pattern, factor, text),
    }
}

fn string_of(units: &[u16]) -> Value {
    Value::str(&String::from_utf16_lossy(units))
}

/// Augmentation.matcher: a Matcher over the wrapped input
fn new_matcher(p: &Pattern, input: &Value) -> Result<Rc<RefCell<MatcherObj>>, Cause> {
    let factor = applied_factor();
    let text = wrapped(input)?;
    let b = budget(text.len(), factor);
    Ok(Rc::new(RefCell::new(MatcherObj { m: p.matcher(text, b), origin: p.clone(), factor })))
}

/// `text =~ pattern` (find) and `text ==~ pattern` (matches): a fresh
/// limited Matcher's result
pub fn operator(pattern: &Value, text: &Value, find: bool) -> Result<Value, Cause> {
    // the arguments of Augmentation.matcher, the wrapper first
    let units = wrapped(text)?;
    let Value::Obj(crate::time::Obj::Pattern(p)) = pattern else {
        return Err(npe("java.util.regex.Pattern.matcher(java.lang.CharSequence)", "receiver"));
    };
    let factor = applied_factor();
    let b = budget(units.len(), factor);
    let mut m = p.matcher(units, b);
    let r = if find { m.find() } else { m.matches() };
    r.map(Value::Bool).map_err(|e| match_error(e, p, factor, m.text()))
}

fn arg_i32(args: &[Value], i: usize) -> i32 {
    args.get(i).and_then(|v| v.as_i32()).unwrap_or(0)
}

fn not_supported(class: &str, name: &str, arity: usize) -> Cause {
    Cause::new("unsupported_operation_exception", format!("the method [{class}, {name}/{arity}] is not supported yet"))
}

/// A method of a Pattern
pub fn pattern_call(p: &Pattern, name: &str, args: &[Value]) -> Result<Value, Cause> {
    match (name, args.len()) {
        ("flags", 0) => Ok(Value::Int(p.flags() as i32)),
        ("pattern" | "toString", 0) => Ok(Value::str(p.pattern())),
        ("hashCode", 0) => Ok(Value::Int(p.id() as i32)),
        ("matcher", 1) => Ok(Value::Obj(crate::time::Obj::Matcher(new_matcher(p, &args[0])?))),
        ("asPredicate", 0) => Ok(Value::Obj(crate::time::Obj::PatternPredicate(p.clone()))),
        ("splitAsStream", 1) => {
            let factor = applied_factor();
            let text = wrapped(&args[0])?;
            let parts = p.split_as_stream(&text, budget(text.len(), factor)).map_err(|e| match_error(e, p, factor, &text))?;
            let items: Vec<Value> = parts.iter().map(|s| string_of(s)).collect();
            Ok(crate::stream::of_split(items))
        }
        // Augmentation.split: the JDK's split over the wrapped input
        ("split", 1 | 2) => {
            let factor = applied_factor();
            let text = wrapped(&args[0])?;
            let limit = if args.len() == 2 { arg_i32(args, 1) } else { 0 };
            let parts = p.split(&text, limit, budget(text.len(), factor)).map_err(|e| match_error(e, p, factor, &text))?;
            let items: Vec<Value> = parts.iter().map(|s| string_of(s)).collect();
            Ok(Value::RefArray(STRING.into(), Rc::new(RefCell::new(items))))
        }
        (n, a) => Err(not_supported(PATTERN, n, a)),
    }
}

/// Pattern.asPredicate's test: `matcher(s).find()`, the JDK's own
/// matcher (no limit)
pub fn predicate_test(p: &Pattern, arg: &Value) -> Result<Value, Cause> {
    if arg.is_null() {
        return Err(npe("java.lang.CharSequence.length()", "this.text"));
    }
    let text = units(arg).ok_or_else(|| crate::augmentation::cast_failure(arg, CHAR_SEQUENCE))?;
    let mut m = p.matcher(text, None);
    m.find().map(Value::Bool).map_err(|e| match_error(e, p, UNLIMITED, &[]))
}

/// Matcher.toString
pub fn matcher_string(o: &Rc<RefCell<MatcherObj>>) -> String {
    o.borrow().m.to_java_string()
}

/// A method of a Matcher
pub fn matcher_call(o: &Rc<RefCell<MatcherObj>>, name: &str, args: &[Value]) -> Result<Value, Cause> {
    let this = || Value::Obj(crate::time::Obj::Matcher(o.clone()));
    let mut guard = o.borrow_mut();
    let MatcherObj { m, origin, factor } = &mut *guard;
    let factor = *factor;
    let fail = |e: MatchError, m: &Matcher| match_error(e, origin, factor, m.text());
    let int = |i: usize| arg_i32(args, i);
    let group = |g: Result<Option<Vec<u16>>, MatchError>, m: &Matcher| -> Result<Value, Cause> {
        Ok(g.map_err(|e| fail(e, m))?.map_or(Value::Null, |u| string_of(&u)))
    };
    let flag = |i: usize| matches!(args.get(i), Some(Value::Bool(true)));
    match (name, args.len()) {
        ("find", 0) => {
            let r = m.find();
            r.map(Value::Bool).map_err(|e| fail(e, m))
        }
        ("find", 1) => {
            let r = m.find_from(int(0) as i64);
            r.map(Value::Bool).map_err(|e| fail(e, m))
        }
        ("matches", 0) => {
            let r = m.matches();
            r.map(Value::Bool).map_err(|e| fail(e, m))
        }
        ("lookingAt", 0) => {
            let r = m.looking_at();
            r.map(Value::Bool).map_err(|e| fail(e, m))
        }
        ("group", 0) => {
            let g = m.group(0);
            group(g, m)
        }
        ("group", 1) => {
            let g = m.group(int(0) as i64);
            group(g, m)
        }
        ("namedGroup", 1) => {
            // the match state is checked before the name
            m.start().map_err(|e| fail(e, m))?;
            match &args[0] {
                Value::Null => Err(Cause::new("null_pointer_exception", "Group name")),
                name => {
                    let g = m.named_group(&name.to_java_string());
                    group(g, m)
                }
            }
        }
        ("start", 0) => m.start().map(|v| Value::Int(v as i32)).map_err(|e| fail(e, m)),
        ("end", 0) => m.end().map(|v| Value::Int(v as i32)).map_err(|e| fail(e, m)),
        ("start", 1) => m.start_of(int(0) as i64).map(|v| Value::Int(v as i32)).map_err(|e| fail(e, m)),
        ("end", 1) => m.end_of(int(0) as i64).map(|v| Value::Int(v as i32)).map_err(|e| fail(e, m)),
        ("groupCount", 0) => Ok(Value::Int(m.group_count() as i32)),
        ("hasAnchoringBounds", 0) => Ok(Value::Bool(m.has_anchoring_bounds())),
        ("hasTransparentBounds", 0) => Ok(Value::Bool(m.has_transparent_bounds())),
        ("hitEnd", 0) => Ok(Value::Bool(m.hit_end())),
        ("requireEnd", 0) => Ok(Value::Bool(m.require_end())),
        ("regionStart", 0) => Ok(Value::Int(m.region_start() as i32)),
        ("regionEnd", 0) => Ok(Value::Int(m.region_end() as i32)),
        ("pattern", 0) => Ok(Value::Obj(crate::time::Obj::Pattern(m.pattern().clone()))),
        ("region", 2) => {
            if let Err(e) = m.region(int(0) as i64, int(1) as i64) {
                return Err(fail(e, m));
            }
            Ok(this())
        }
        ("reset", 0) => {
            m.reset();
            Ok(this())
        }
        ("useAnchoringBounds", 1) => {
            m.use_anchoring_bounds(flag(0));
            Ok(this())
        }
        ("useTransparentBounds", 1) => {
            m.use_transparent_bounds(flag(0));
            Ok(this())
        }
        ("usePattern", 1) => match &args[0] {
            Value::Obj(crate::time::Obj::Pattern(p)) => {
                m.use_pattern(p.clone());
                Ok(this())
            }
            Value::Null => Err(Cause::new("illegal_argument_exception", "Pattern cannot be null")),
            other => Err(crate::augmentation::cast_failure(other, PATTERN)),
        },
        ("replaceAll" | "replaceFirst", 1) => {
            let replacement = match &args[0] {
                // replaceFirst: Objects.requireNonNull(replacement, "replacement")
                Value::Null if name == "replaceFirst" => return Err(Cause::new("null_pointer_exception", "replacement")),
                Value::Null => None,
                v => Some(v.to_java_string()),
            };
            let all = name == "replaceAll";
            let r = match &replacement {
                Some(r) if all => m.replace_all(r),
                Some(r) => m.replace_first(r),
                // replaceAll's null replacement fails where a match needs it
                None => {
                    m.reset();
                    match m.find() {
                        Ok(false) => Ok(m.text().to_vec()),
                        Ok(true) => return Err(npe("String.length()", "replacement")),
                        Err(e) => Err(e),
                    }
                }
            };
            r.map(|u| string_of(&u)).map_err(|e| fail(e, m))
        }
        ("toString", 0) => Ok(Value::str(&m.to_java_string())),
        ("hashCode", 0) => Ok(Value::Int(Rc::as_ptr(o) as usize as i32)),
        (n, a) => Err(not_supported(MATCHER, n, a)),
    }
}

impl crate::interp::Interp<'_> {
    /// Augmentation.replaceAll and replaceFirst (CharSequence, Pattern,
    /// Function): the receiver unchanged without a match; else each match
    /// (the first only for replaceFirst) replaced by the function's
    /// result given the live Matcher, inserted literally
    pub(crate) fn regex_replace(&mut self, recv: &Value, all: bool, pattern: &Value, f: &Value) -> Result<Value, Cause> {
        let text = wrapped(recv)?;
        let Value::Obj(crate::time::Obj::Pattern(p)) = pattern else {
            return Err(npe("java.util.regex.Pattern.matcher(java.lang.CharSequence)", "pattern"));
        };
        let factor = applied_factor();
        let b = budget(text.len(), factor);
        let o = Rc::new(RefCell::new(MatcherObj { m: p.matcher(text, b), origin: p.clone(), factor }));
        let fail = |e: MatchError, o: &Rc<RefCell<MatcherObj>>| {
            let g = o.borrow();
            match_error(e, &g.origin, g.factor, g.m.text())
        };
        let found = o.borrow_mut().m.find();
        if !found.map_err(|e| fail(e, &o))? {
            return Ok(Value::str(&recv.to_java_string()));
        }
        let mut out: Vec<u16> = Vec::new();
        loop {
            let replacement = self.call_lambda(f, vec![Value::Obj(crate::time::Obj::Matcher(o.clone()))])?;
            // Matcher.quoteReplacement(String): the result cast to String
            let literal: Vec<u16> = match &replacement {
                Value::Str(s) => s.encode_utf16().collect(),
                Value::Null => return Err(npe("String.indexOf(int)", "s")),
                other => return Err(crate::augmentation::cast_failure(other, STRING)),
            };
            let appended = o.borrow_mut().m.append_literal(&mut out, &literal);
            appended.map_err(|e| fail(e, &o))?;
            if !all {
                break;
            }
            self.poll_element()?;
            let next = o.borrow_mut().m.find();
            if !next.map_err(|e| fail(e, &o))? {
                break;
            }
        }
        let tail = o.borrow_mut().m.append_tail(&mut out);
        tail.map_err(|e| fail(e, &o))?;
        Ok(string_of(&out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_errors_point_past_the_slash() {
        // `x =~ /*a/`: the slash at 5, the index 0
        assert_eq!(offset_after(5, "*a", "", 0), 6);
        assert_eq!(offset_after(5, "*a", "", -1), 5);
        // a supplementary character counts two units
        assert_eq!(offset_after(0, "\u{1F600}(", "", 2), 1 + 4);
        // an index past the pattern stays within the slash and flags
        assert_eq!(offset_after(0, "ab", "i", 9), 1 + 2 + 2);
        let e = compile_literal(5, "*a", "").unwrap_err();
        assert_eq!(e.offset, 6);
        assert_eq!(
            e.cause.reason.as_deref(),
            Some("invalid regular expression: could not compile regex constant [*a] with flags []: Dangling meta character '*'")
        );
        assert_eq!(e.cause.caused_by.as_ref().map(|c| c.kind.as_str()), Some("pattern_syntax_exception"));
    }

    #[test]
    fn the_limit_names_the_input() {
        let p = Pattern::compile("(a+)+b", 0).unwrap();
        let text: Vec<u16> = "a".repeat(20).encode_utf16().collect();
        let c = limit_exceeded(&p, 6, &text);
        assert_eq!(
            c.reason.as_deref(),
            Some("[scripting] Regular expression considered too many characters, pattern: [(a+)+b], limit factor: [6], char limit: [120], wrapped: [aaaaaaaaaaaaaaaaaaaa], this limit can be changed by the [script.painless.regex.limit-factor] setting")
        );
        let long: Vec<u16> = "a".repeat(65).encode_utf16().collect();
        let c = limit_exceeded(&p, 6, &long);
        assert!(c.reason.unwrap().contains(&format!("wrapped: [{}...]", "a".repeat(61))));
        let r = operator(&Value::Obj(crate::time::Obj::Pattern(p)), &Value::str(&"a".repeat(20)), true);
        assert_eq!(r.unwrap_err().kind, "circuit_breaking_exception");
    }

    #[test]
    fn operators_find_and_match() {
        let p = Value::Obj(crate::time::Obj::Pattern(Pattern::compile("b", 0).unwrap()));
        assert!(matches!(operator(&p, &Value::str("abc"), true), Ok(Value::Bool(true))));
        assert!(matches!(operator(&p, &Value::str("abc"), false), Ok(Value::Bool(false))));
        let e = operator(&p, &Value::Null, true).unwrap_err();
        assert_eq!(e.reason.as_deref(), Some("Cannot invoke \"java.lang.CharSequence.length()\" because \"wrapped\" is null"));
    }
}
