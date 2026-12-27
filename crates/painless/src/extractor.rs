// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/:
//   runtime-fields-common/src/main/java/org/elasticsearch/runtimefields/NamedGroupExtractor.java
//   runtime-fields-common/src/main/resources/org/elasticsearch/runtimefields/common_whitelist.txt
//     (the class, @no_import, and its extract(String))
//   lang-painless/src/main/java/org/elasticsearch/painless/phase/DefaultConstantFoldingOptimizationPhase.java
//     (replaceCallWithConstant: a @compile_time_only call run while the
//     script compiles)
//
// Functions a context imports that run while the script compiles
// (@compile_time_only): each argument must be a constant, and the call is
// replaced by the constant it returns. The runtime fields contexts import
// two, grok(String) and dissect(String[, String]), returning a
// NamedGroupExtractor: an object whose extract(String) gives the named
// groups of a text as a Map, or null when the text does not match.
// What grok and dissect compile is the host's (es-rest); the script holds
// the compiled extractor as a constant.

use std::sync::Arc;

use crate::error::Cause;
use crate::lookup::Sig;
use crate::types::{Ty, OBJECT, STRING};
use crate::value::Value;

/// NamedGroupExtractor's canonical name. The class is @no_import: a
/// script names it only this way.
pub const NAMED_GROUP_EXTRACTOR: &str = "org.elasticsearch.runtimefields.NamedGroupExtractor";

/// A compiled grok or dissect pattern.
pub trait NamedGroupExtractor: Send + Sync {
    /// extract(in): the named groups of `input` as a HashMap, or null
    /// when it does not match
    fn extract(&self, input: &str) -> Result<Value, Cause>;
    /// the runtime class Object.toString names (an anonymous class)
    fn binary_name(&self) -> &'static str;
}

/// A compiled extractor, a constant of the script: equal when the same
#[derive(Clone)]
pub struct Extractor(pub Arc<dyn NamedGroupExtractor>);

impl std::fmt::Debug for Extractor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Extractor({})", self.0.binary_name())
    }
}

impl PartialEq for Extractor {
    fn eq(&self, other: &Extractor) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// A @compile_time_only function of a context: its name and signature,
/// and what it computes from its constant arguments.
#[derive(Clone, Debug)]
pub struct CompileTimeBinding {
    pub name: &'static str,
    pub sig: Sig,
    pub run: fn(&[crate::compile::Const]) -> Result<crate::compile::Const, Cause>,
}

pub fn resolve_class(name: &str) -> Option<&'static str> {
    (name == NAMED_GROUP_EXTRACTOR).then_some(NAMED_GROUP_EXTRACTOR)
}

pub fn supertypes(class: &str) -> Option<&'static [&'static str]> {
    (class == NAMED_GROUP_EXTRACTOR).then_some(&[NAMED_GROUP_EXTRACTOR, OBJECT])
}

/// The whitelist holds the class whole: extract(String) only
pub fn complete_class(class: &str) -> bool {
    class == NAMED_GROUP_EXTRACTOR
}

pub fn declared(class: &str, name: &str, arity: usize) -> Option<Sig> {
    match (class, name, arity) {
        (NAMED_GROUP_EXTRACTOR, "extract", 1) => Some(Sig { params: vec![Ty::class(STRING)], ret: Ty::class("java.util.Map") }),
        _ => None,
    }
}

/// extract(in) on a compiled extractor
pub fn call(e: &Arc<dyn NamedGroupExtractor>, name: &str, args: &[Value]) -> Result<Value, Cause> {
    match (name, args) {
        ("extract", [Value::Null]) => Err(Cause::new("null_pointer_exception", "Cannot invoke \"String.length()\" because \"input\" is null")),
        ("extract", [input]) => e.extract(&input.to_java_string()),
        (n, a) => Err(Cause::new(
            "illegal_argument_exception",
            format!("dynamic method [{NAMED_GROUP_EXTRACTOR}, {n}/{}] not found", a.len()),
        )),
    }
}

/// The IllegalArgumentException replaceCallWithConstant throws when the
/// call fails: its node's Object.toString (an identity hash, which
/// differs from run to run), caused by what the function threw.
pub fn invoke_failure(cause: Cause) -> Cause {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0x2c37_7b8);
    let hash = NEXT.fetch_add(0x9e37, Ordering::Relaxed);
    let mut failure = Cause::new(
        "illegal_argument_exception",
        format!("error invoking [org.elasticsearch.painless.ir.InvokeCallMemberNode@{hash:x}] at compile time"),
    );
    failure.caused_by = Some(Box::new(cause));
    failure
}
