// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-regex/syntax.md, specs/jdk-regex/errors.md, specs/jdk-regex/api.md
// No Elastic source code consulted. No JDK source code consulted.

//! Regular expressions as the JDK's `java.util.regex` behaves when
//! Painless scripts use them: the pattern syntax and its compile errors,
//! the matching semantics (a backtracking engine over UTF-16 text, code
//! point by code point), and the Matcher API that Painless whitelists,
//! with the read budget of Painless's regex limit factor.
//!
//! Written clean-room from the black-box specification in specs/jdk-regex
//! (probes of a reference node); the character tables were measured the
//! same way. What the crate does not hold (character names, scripts and
//! blocks, grapheme clusters, CANON_EQ) is refused at compile time as
//! [`CompileError::Unsupported`]. Of CANON_EQ only the complexity check is
//! held ([`CompileError::TooComplex`]).

mod ast;
mod compile;
mod matcher;
pub mod onig;
mod parse;
mod tables;
mod unicode;
mod vm;

#[cfg(test)]
mod tests;

use std::sync::Arc;

pub use matcher::{check_replacement, MatchError, Matcher};

/// `Pattern.UNIX_LINES`
pub const UNIX_LINES: u32 = 1;
/// `Pattern.CASE_INSENSITIVE`
pub const CASE_INSENSITIVE: u32 = 2;
/// `Pattern.COMMENTS`
pub const COMMENTS: u32 = 4;
/// `Pattern.MULTILINE`
pub const MULTILINE: u32 = 8;
/// `Pattern.LITERAL`
pub const LITERAL: u32 = 16;
/// `Pattern.DOTALL`
pub const DOTALL: u32 = 32;
/// `Pattern.UNICODE_CASE`
pub const UNICODE_CASE: u32 = 64;
/// `Pattern.CANON_EQ`
pub const CANON_EQ: u32 = 128;
/// `Pattern.UNICODE_CHARACTER_CLASS`
pub const UNICODE_CHARACTER_CLASS: u32 = 256;

/// A `java.util.regex.PatternSyntaxException`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternSyntaxError {
    description: String,
    index: i64,
    pattern: String,
}

impl PatternSyntaxError {
    /// `getDescription()`: the error alone.
    pub fn description(&self) -> &str {
        &self.description
    }

    /// `getIndex()`, in code points of the pattern after the `\Q…\E`
    /// rewrite; -1 when there is none (errors.md §1).
    pub fn index(&self) -> i64 {
        self.index
    }

    /// `getPattern()`: the pattern as written.
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    /// `getMessage()`: the description, the index, the pattern and a caret
    /// line, separated by the platform's line separator as the JVM's
    /// `System.lineSeparator()` is (errors.md §1.1).
    pub fn message(&self) -> String {
        let sep = if cfg!(windows) { "\r\n" } else { "\n" };
        let mut m = self.description.clone();
        if self.index >= 0 {
            m.push_str(&format!(" near index {}", self.index));
        }
        m.push_str(sep);
        m.push_str(&self.pattern);
        let units: Vec<u16> = self.pattern.encode_utf16().collect();
        if self.index >= 0 && (self.index as usize) < units.len() {
            m.push_str(sep);
            for &u in &units[..self.index as usize] {
                m.push(if u == 9 { '\t' } else { ' ' });
            }
            m.push('^');
        }
        m
    }
}

/// Why a pattern does not compile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    /// the JDK rejects the pattern
    Syntax(PatternSyntaxError),
    /// the JDK accepts the pattern, but it uses something this crate does
    /// not implement (named here)
    Unsupported(String),
    /// CANON_EQ with too many orderings of the combining marks after one
    /// character: the JDK's `OutOfMemoryError("Pattern too complex")`
    /// (errors.md §2.8)
    TooComplex,
}

struct Inner {
    source: String,
    flags: u32,
    prog: compile::Program,
    names: Vec<(String, usize)>,
}

/// A compiled `java.util.regex.Pattern`. Clones share the compiled form
/// and are the same pattern ([`Pattern::same`]).
#[derive(Clone)]
pub struct Pattern {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Pattern {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pattern({:?}, {})", self.inner.source, self.inner.flags)
    }
}

impl Pattern {
    /// `Pattern.compile(pattern, flags)`.
    pub fn compile(pattern: &str, flags: u32) -> Result<Pattern, CompileError> {
        let parsed = parse::parse(pattern, flags)?;
        let prog = compile::compile(&parsed.node, parsed.groups);
        Ok(Pattern {
            inner: Arc::new(Inner { source: pattern.to_string(), flags: parsed.flags, prog, names: parsed.names }),
        })
    }

    /// `pattern()` and `toString()`: the pattern as written.
    pub fn pattern(&self) -> &str {
        &self.inner.source
    }

    /// `flags()`: the given flags and the top-level inline flags in effect
    /// at the pattern's end (syntax.md §9.3).
    pub fn flags(&self) -> u32 {
        self.inner.flags
    }

    /// The number of capturing groups.
    pub fn group_count(&self) -> usize {
        self.inner.prog.groups
    }

    /// The number of a named group.
    pub fn group_index(&self, name: &str) -> Option<usize> {
        self.inner.names.iter().find(|(n, _)| n == name).map(|&(_, g)| g)
    }

    /// Whether both are the same Pattern object.
    pub fn same(&self, other: &Pattern) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// The object's identity: the same for clones, distinct for patterns
    /// compiled apart while both live.
    pub fn id(&self) -> usize {
        Arc::as_ptr(&self.inner) as usize
    }

    pub(crate) fn prog(&self) -> &compile::Program {
        &self.inner.prog
    }

    /// A matcher over `text`; `budget`: the reads it may make, over its
    /// whole life (errors.md §5), none for no limit.
    pub fn matcher(&self, text: Vec<u16>, budget: Option<u64>) -> Matcher {
        Matcher::new(self.clone(), text, budget)
    }

    /// `split(input, limit)` (api.md §8.1).
    pub fn split(&self, text: &[u16], limit: i32, budget: Option<u64>) -> Result<Vec<Vec<u16>>, MatchError> {
        let mut m = self.matcher(text.to_vec(), budget);
        let limited = limit > 0;
        let mut index = 0;
        let mut out: Vec<Vec<u16>> = Vec::new();
        while m.find()? {
            let (start, end) = m.span().unwrap_or((0, 0));
            if !limited || out.len() < (limit - 1) as usize {
                if index == 0 && start == 0 && start == end {
                    // a zero-width match at the beginning gives no leading element
                    continue;
                }
                out.push(text[index..start].to_vec());
                index = end;
            } else if out.len() == (limit - 1) as usize {
                out.push(text[index..].to_vec());
                index = end;
                break;
            }
        }
        if index == 0 {
            return Ok(vec![text.to_vec()]);
        }
        if !limited || out.len() < limit as usize {
            out.push(text[index..].to_vec());
        }
        if limit == 0 {
            while out.last().is_some_and(|s| s.is_empty()) {
                out.pop();
            }
        }
        Ok(out)
    }

    /// `splitAsStream(input)`: the elements of `split(input, 0)`. An
    /// empty input gives one empty element, as `split` does: measured on
    /// the reference node (`/,/.splitAsStream('').count()` is 1), where
    /// api.md §8.2 reads `[""]` printed as `[]` as an empty stream.
    pub fn split_as_stream(&self, text: &[u16], budget: Option<u64>) -> Result<Vec<Vec<u16>>, MatchError> {
        self.split(text, 0, budget)
    }

    /// `Pattern.quote(s)` (api.md §7.4).
    pub fn quote(s: &str) -> String {
        let mut out = String::from("\\Q");
        let mut rest = s;
        while let Some(i) = rest.find("\\E") {
            out.push_str(&rest[..i]);
            out.push_str("\\E\\\\E\\Q");
            rest = &rest[i + 2..];
        }
        out.push_str(rest);
        out.push_str("\\E");
        out
    }
}

/// `Matcher.quoteReplacement(s)`: a backslash before every `\` and `$`.
/// `Character.getType(codePoint)`: the general category of a code point,
/// as the public constants of `java.lang.Character` number them (9 is
/// DECIMAL_DIGIT_NUMBER), from the tables measured on the reference JDK.
pub fn character_type(code_point: u32) -> u8 {
    unicode::category(code_point)
}

pub fn quote_replacement(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '\\' || c == '$' {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
