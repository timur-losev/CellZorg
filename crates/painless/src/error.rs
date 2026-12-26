// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/lang-painless/src/main/java/org/elasticsearch/painless/:
//   PainlessScriptEngine.java (convertToScriptException: the compile
//     error's script_stack, position and the +/- 25 characters around it)
//   PainlessScript.java (convertToScriptException: the runtime error's
//     snippet between statement boundaries)
//   Location.java (createError)
//   phase/PainlessUserTreeToIRTreePhase.java (injectSandboxExceptions: the
//     catch handler's internal location, offset 0)
//
// A script's failure: where in the source it happened and the Java
// exception (type and message) that raised it. The JVM's stack frames of
// Elasticsearch's own classes, which a runtime error's script_stack lists
// before the script's portion, are not reproduced (JVM artifact: the
// line-number table the script portion is found by is replaced by the
// offset the interpreter tracks).

/// An exception as a REST error renders it: its type (snake case), its
/// message and its cause.
#[derive(Clone, Debug, PartialEq)]
pub struct Cause {
    pub kind: String,
    pub reason: Option<String>,
    pub caused_by: Option<Box<Cause>>,
    /// the stack frames between the script and where the exception was
    /// thrown, innermost first, as StackTraceElement.toString prints
    /// them (a runtime error's script_stack lists them before the
    /// script's snippet)
    pub frames: Vec<String>,
    /// the ScriptException of another script this one's host call ran
    /// (a runtime field's script, read through doc or field), which is
    /// this cause whole
    pub script: Option<Box<ScriptException>>,
    /// an ElasticsearchException whose name a Java exception's shares
    /// (ExceptionsHelper.convertToElastic's `exception`), which a root
    /// cause can be
    pub elasticsearch: bool,
}

impl Cause {
    pub fn new(kind: &str, reason: impl Into<String>) -> Self {
        Cause { kind: kind.to_string(), reason: Some(reason.into()), caused_by: None, frames: Vec::new(), script: None, elasticsearch: false }
    }

    /// an exception thrown without a message
    pub fn null_reason(kind: &str) -> Self {
        Cause { kind: kind.to_string(), reason: None, caused_by: None, frames: Vec::new(), script: None, elasticsearch: false }
    }

    /// Another script's failure, as the cause of this one's
    pub fn of_script(e: ScriptException) -> Self {
        Cause { kind: "script_exception".to_string(), reason: Some(e.reason.to_string()), caused_by: None, frames: Vec::new(), script: Some(Box::new(e)), elasticsearch: false }
    }

    pub fn with_frames(mut self, frames: &[&str]) -> Self {
        self.frames = frames.iter().map(|f| f.to_string()).collect();
        self
    }

    pub fn with_cause(mut self, cause: Cause) -> Self {
        self.caused_by = Some(Box::new(cause));
        self
    }
}

/// A failure while compiling: Location.createError's exception, at a byte
/// offset of the source.
#[derive(Clone, Debug, PartialEq)]
pub struct CompileError {
    pub offset: usize,
    pub cause: Cause,
}

/// The offset of a CompileError that has none
const UNLOCATED: usize = usize::MAX;

impl CompileError {
    pub fn at(offset: usize, kind: &str, reason: impl Into<String>) -> Self {
        CompileError { offset, cause: Cause::new(kind, reason) }
    }

    pub fn iae(offset: usize, reason: impl Into<String>) -> Self {
        CompileError::at(offset, "illegal_argument_exception", reason)
    }

    /// An exception the compiler throws without a location (not through
    /// Location.createError): the ScriptException has no position and an
    /// empty script_stack
    pub fn unlocated(cause: Cause) -> Self {
        CompileError { offset: UNLOCATED, cause }
    }

    /// A construct this implementation does not run yet.
    pub fn unsupported(offset: usize, what: &str) -> Self {
        CompileError::at(offset, "unsupported_operation_exception", format!("{what} is not supported yet"))
    }
}

/// Something with a source offset.
pub trait Located {
    fn offset(&self) -> usize;
}

/// ScriptException.Position: UTF-16 offsets into the source
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub offset: usize,
    pub start: usize,
    pub end: usize,
}

/// A ScriptException as Painless raises it.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptException {
    /// "compile error" or "runtime error"
    pub reason: &'static str,
    pub script_stack: Vec<String>,
    pub script: String,
    pub lang: &'static str,
    pub position: Option<Position>,
    pub cause: Cause,
}

/// The source's UTF-16 length up to a byte offset (Java string indices)
pub(crate) fn utf16_at(source: &str, byte: usize) -> usize {
    source[..byte.min(source.len())].encode_utf16().count()
}

/// A substring between UTF-16 indices
fn utf16_slice(source: &str, from: usize, to: usize) -> String {
    let units: Vec<u16> = source.encode_utf16().collect();
    String::from_utf16_lossy(&units[from.min(units.len())..to.min(units.len())])
}

/// PainlessScriptEngine.convertToScriptException
pub fn compile_exception(source: &str, error: CompileError) -> ScriptException {
    if error.offset == UNLOCATED {
        return ScriptException {
            reason: "compile error",
            script_stack: Vec::new(),
            script: source.to_string(),
            lang: "painless",
            position: None,
            cause: error.cause,
        };
    }
    let len = source.encode_utf16().count();
    let offset = utf16_at(source, error.offset);
    let start = offset.saturating_sub(25);
    let end = (offset + 25).min(len);
    let mut snippet = String::new();
    if start > 0 {
        snippet.push_str("... ");
    }
    snippet.push_str(&utf16_slice(source, start, end));
    if end < len {
        snippet.push_str(" ...");
    }
    let mut pointer = String::new();
    if start > 0 {
        pointer.push_str("    ");
    }
    pointer.push_str(&" ".repeat(offset - start));
    pointer.push_str("^---- HERE");
    ScriptException {
        reason: "compile error",
        script_stack: vec![snippet, pointer],
        script: source.to_string(),
        lang: "painless",
        position: Some(Position { offset, start, end }),
        cause: error.cause,
    }
}

/// PainlessScript.convertToScriptException: the snippet runs from the
/// statement boundary at or before the offset to the next one after the
/// snippet's start (the source's end when none); `statements` are the
/// statements' byte offsets, ascending.
///
/// Another script's ScriptException passing through this one points at
/// offset 0: the Java frame convertToScriptException finds is the other
/// script's catch handler, which the generated code places at internal
/// offset 0 (PainlessUserTreeToIRTreePhase.injectSandboxExceptions).
pub fn runtime_exception(source: &str, statements: &[usize], offset: Option<usize>, cause: Cause) -> ScriptException {
    let offset = if cause.script.is_some() { Some(0) } else { offset };
    let (script_stack, position) = match offset {
        None => (vec!["<<< unknown portion of script >>>".to_string()], None),
        Some(at) => {
            let starts: Vec<usize> = statements.iter().map(|&s| utf16_at(source, s)).collect();
            let offset = utf16_at(source, at);
            let start = starts.iter().copied().filter(|&s| s <= offset).max().unwrap_or(0);
            let len = source.encode_utf16().count();
            let end = starts.iter().copied().filter(|&s| s > start).min().unwrap_or(len);
            let pointer = format!("{}^---- HERE", " ".repeat(offset.saturating_sub(start)));
            let mut stack = cause.frames.clone();
            stack.push(utf16_slice(source, start, end));
            stack.push(pointer);
            (stack, Some(Position { offset, start, end }))
        }
    };
    ScriptException { reason: "runtime error", script_stack, script: source.to_string(), lang: "painless", position, cause }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compile_snippets_take_25_characters_each_side() {
        let e = compile_exception("1 +", CompileError::iae(3, "unexpected end of script."));
        assert_eq!(e.script_stack, vec!["1 +".to_string(), "   ^---- HERE".to_string()]);
        assert_eq!(e.position, Some(Position { offset: 3, start: 0, end: 3 }));
        let long = "a".repeat(60);
        let e = compile_exception(&long, CompileError::iae(30, "x"));
        assert_eq!(e.script_stack[0], format!("... {} ...", "a".repeat(50)));
        assert_eq!(e.script_stack[1], format!("    {}^---- HERE", " ".repeat(25)));
    }

    #[test]
    fn runtime_snippets_run_between_statements() {
        let source = "int x = 1; x / 0";
        let e = runtime_exception(source, &[0, 11], Some(11), Cause::new("arithmetic_exception", "/ by zero"));
        assert_eq!(e.script_stack, vec!["x / 0".to_string(), "^---- HERE".to_string()]);
        assert_eq!(e.position, Some(Position { offset: 11, start: 11, end: 16 }));
    }

    #[test]
    fn another_scripts_failure_points_at_offset_zero() {
        let inner = runtime_exception("emit(1/0)", &[0], Some(6), Cause::new("arithmetic_exception", "/ by zero"));
        let e = runtime_exception("int x = 1; emit(doc['f'].value)", &[0, 11], Some(20), Cause::of_script(inner.clone()));
        assert_eq!(e.script_stack, vec!["int x = 1; ".to_string(), "^---- HERE".to_string()]);
        assert_eq!(e.position, Some(Position { offset: 0, start: 0, end: 11 }));
        assert_eq!(e.cause.script.as_deref(), Some(&inner));
    }
}
