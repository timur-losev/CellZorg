// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   plugins/mapper-annotated-text/src/main/java/org/elasticsearch/index/mapper/annotatedtext/AnnotatedTextFieldMapper.java
//   plugins/mapper-annotated-text/src/main/java/org/elasticsearch/index/mapper/annotatedtext/AnnotatedTextPlugin.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port

//! The mapper-annotated-text plugin's field type: a text field whose
//! values carry markdown-like annotations, `[text](value&value)`. The
//! markup is taken out of the text before the tokenizer sees it, and each
//! annotation value is injected as a token over the text it spans
//! (AnnotationsInjector), so queries find both.
//!
//! The field type registers only when the plugin is installed.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use core_analysis_lucene::char_filter::Filtered;
use core_analysis_lucene::{Analyzed, Analyzer, ComponentsWrapper, ComponentsWrapperRef, Token, TokenType};

use crate::analysis::NamedAnalyzer;

/// AnnotatedTextFieldMapper.CONTENT_TYPE
pub const ANNOTATED_TEXT: &str = "annotated_text";

/// AnnotatedTextHighlighter.NAME
pub const HIGHLIGHTER: &str = "annotated";

/// Builder.getParameters
pub(crate) const PARAMS: &[&str] = &[
    "store",
    "index_options",
    "norms",
    "term_vector",
    "similarity",
    "analyzer",
    "search_analyzer",
    "search_quote_analyzer",
    "position_increment_gap",
    "meta",
];

static INSTALLED: AtomicBool = AtomicBool::new(false);

/// AnnotatedTextPlugin.getMappers: the annotated_text type
pub fn install() {
    INSTALLED.store(true, Ordering::Relaxed);
}

/// Whether the plugin is installed
pub fn installed() -> bool {
    INSTALLED.load(Ordering::Relaxed)
}

/// AnnotatedText.AnnotationToken: a value over the plain text between two
/// offsets (UTF-16 units, as Java strings count)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnnotationToken {
    pub offset: usize,
    pub end_offset: usize,
    pub value: String,
}

impl AnnotationToken {
    /// AnnotationToken.intersects
    pub fn intersects(&self, start: usize, end: usize) -> bool {
        (start <= self.offset && end >= self.offset)
            || (start <= self.end_offset && end >= self.end_offset)
            || (start >= self.offset && end <= self.end_offset)
    }
}

/// AnnotatedText: a value without its markup, and its annotations
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnnotatedText {
    pub text_minus_markup: String,
    pub annotations: Vec<AnnotationToken>,
}

/// A value whose markup cannot be parsed: AnnotatedText.parse's
/// ElasticsearchParseException, or URLDecoder.decode's
/// IllegalArgumentException
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkupError {
    /// the exception's type, as Elasticsearch names it in responses
    pub error_type: &'static str,
    pub reason: String,
}

impl MarkupError {
    /// The failure as the analysis reports it: ElasticsearchParseException
    /// (a 400) or IllegalArgumentException
    pub fn into_analysis_error(self) -> crate::analysis::AnalysisError {
        match self.error_type {
            "illegal_argument_exception" => crate::analysis::AnalysisError::IllegalArgument(self.reason),
            kind => crate::analysis::AnalysisError::Rendered {
                kind: kind.to_string(),
                reason: self.reason,
                status: 400,
                own_xcontent: None,
                java: false,
                null_reason: false,
                cause: None,
            },
        }
    }
}

/// String.split of a literal one-character regex: the pieces between the
/// separators, trailing empty pieces removed; a value without the
/// separator is one piece, itself.
fn java_split(s: &str, separator: char) -> Vec<&str> {
    if !s.contains(separator) {
        return vec![s];
    }
    let mut pieces: Vec<&str> = s.split(separator).collect();
    while pieces.last().is_some_and(|p| p.is_empty()) {
        pieces.pop();
    }
    pieces
}

/// The next match of AnnotatedText.markdownPattern,
/// `\[([^]\[]*)]\(([^)(]*)\)`, at or after `from` (UTF-16 units): its
/// start, end, and the ranges of its two groups. Each group is a greedy
/// run of characters other than its delimiters, so no backtracking finds
/// a match a first attempt at a start missed.
fn find_markup(units: &[u16], from: usize) -> Option<(usize, usize, (usize, usize), (usize, usize))> {
    const OPEN_BRACKET: u16 = b'[' as u16;
    const CLOSE_BRACKET: u16 = b']' as u16;
    const OPEN_PAREN: u16 = b'(' as u16;
    const CLOSE_PAREN: u16 = b')' as u16;
    let n = units.len();
    let mut start = from;
    while start < n {
        if units[start] == OPEN_BRACKET {
            let g1 = start + 1;
            let mut i = g1;
            while i < n && units[i] != CLOSE_BRACKET && units[i] != OPEN_BRACKET {
                i += 1;
            }
            let g1_end = i;
            if i + 1 < n && units[i] == CLOSE_BRACKET && units[i + 1] == OPEN_PAREN {
                let g2 = i + 2;
                let mut j = g2;
                while j < n && units[j] != CLOSE_PAREN && units[j] != OPEN_PAREN {
                    j += 1;
                }
                if j < n && units[j] == CLOSE_PAREN {
                    return Some((start, j + 1, (g1, g1_end), (g2, j)));
                }
            }
        }
        start += 1;
    }
    None
}

/// AnnotatedText.parse: the text with each markup replaced by its first
/// group, and an annotation over that text for each value of its second
/// group (the values split on `&`; a value with `=` fails, as typed
/// annotations are not supported; values are URL-decoded). A pair that is
/// not an untyped value leaves the last decoded value to be added again,
/// as the plugin does.
pub fn parse(text_plus_markup: &str) -> Result<AnnotatedText, MarkupError> {
    let units: Vec<u16> = text_plus_markup.encode_utf16().collect();
    let mut annotations = Vec::new();
    let mut sb: Vec<u16> = Vec::with_capacity(units.len());
    let mut last_pos = 0;
    let mut from = 0;
    while let Some((start, end, (g1, g1_end), (g2, g2_end))) = find_markup(&units, from) {
        if start > last_pos {
            sb.extend_from_slice(&units[last_pos..start]);
        }
        let start_offset = sb.len();
        let end_offset = sb.len() + (g1_end - g1);
        sb.extend_from_slice(&units[g1..g1_end]);
        last_pos = end;
        from = end;
        let group2 = String::from_utf16_lossy(&units[g2..g2_end]);
        let mut value: Option<String> = None;
        for pair in java_split(&group2, '&') {
            let kv = java_split(pair, '=');
            if kv.len() == 2 {
                return Err(MarkupError {
                    error_type: "parse_exception",
                    reason: "key=value pairs are not supported in annotations".into(),
                });
            }
            // an "=" sign in the pair makes it no untyped value
            if kv.len() == 1 && kv[0].len() == pair.len() {
                value = Some(cr_java_net::url_codec::decode(kv[0]).map_err(|e| MarkupError {
                    error_type: "illegal_argument_exception",
                    reason: e.message().to_string(),
                })?);
            }
            if let Some(v) = value.as_ref().filter(|v| !v.is_empty()) {
                annotations.push(AnnotationToken { offset: start_offset, end_offset, value: v.clone() });
            }
        }
    }
    if last_pos < units.len() {
        sb.extend_from_slice(&units[last_pos..]);
    }
    Ok(AnnotatedText { text_minus_markup: String::from_utf16_lossy(&sb), annotations })
}

/// AnnotationsInjector.setType: the default annotation type
const ANNOTATION_TYPE: &str = "annotation";

/// The attributes after an exhausted stream: what clearAttributes leaves
/// (an empty term, offsets 0, one position, the default type)
fn cleared_token() -> Token {
    Token {
        term: String::new(),
        start_offset: 0,
        end_offset: 0,
        position_increment: 1,
        position_length: 1,
        token_type: TokenType::Word,
        keyword: false,
        payload: None,
        morph: None,
    }
}

/// AnnotationsInjector: the stream of a value's text with each annotation
/// injected before the first token at or after its start offset: a token
/// of the annotation's value at that token's position (and the tokens it
/// spans at the same position), spanning as many positions as the text
/// tokens it covers, with the annotation's offsets and the type
/// "annotation". Annotations at the same offset stack at one position,
/// the later ones after the first in reverse order, with the first's
/// offsets. An annotation past the last token is dropped.
///
/// JVM artifact: State capture and restore over shared attributes
/// replaced by owned tokens in a queue; the queue's order follows the
/// plugin's insertions exactly.
pub fn inject(input: Analyzed, text: &AnnotatedText) -> Analyzed {
    let Analyzed { tokens, final_offset, final_position_increment, .. } = input;
    let mut input = tokens.into_iter();
    let mut out = Vec::new();
    let mut pending: Vec<Token> = Vec::new();
    let mut pending_pos = 0;
    let mut input_exhausted = false;
    let mut next_index = 0;
    // internalNextToken
    let internal_next = |pending: &mut Vec<Token>, pending_pos: &mut usize, input: &mut std::vec::IntoIter<Token>, exhausted: bool| {
        if *pending_pos < pending.len() {
            let t = pending[*pending_pos].clone();
            *pending_pos += 1;
            if *pending_pos >= pending.len() {
                *pending_pos = 0;
                pending.clear();
            }
            return Some(t);
        }
        if exhausted {
            return None;
        }
        input.next()
    };
    loop {
        let Some(mut current) = internal_next(&mut pending, &mut pending_pos, &mut input, input_exhausted) else {
            break;
        };
        let annotation = text.annotations.get(next_index);
        let Some(annotation) = annotation.filter(|a| current.start_offset >= a.offset) else {
            out.push(current);
            continue;
        };
        let first_spanned_pos_inc = current.position_increment;
        let mut annotation_pos_len = 1;
        // the text token replays after the annotation, at its position
        current.position_increment = 0;
        pending.push(current.clone());
        // buffer the other tokens the annotation spans
        let mut last = Some(current);
        while last.as_ref().is_some_and(|t| t.end_offset <= annotation.end_offset) {
            match input.next() {
                Some(t) => {
                    if t.end_offset <= annotation.end_offset && t.start_offset < annotation.end_offset {
                        annotation_pos_len += t.position_increment;
                    }
                    pending.push(t.clone());
                    last = Some(t);
                }
                None => {
                    input_exhausted = true;
                    last = None;
                }
            }
        }
        // emitAnnotation: the current attributes (the last token read, or
        // cleared ones once the input ended) become each stacked
        // annotation's token
        let mut base = last.unwrap_or_else(cleared_token);
        base.position_length = annotation_pos_len;
        base.start_offset = annotation.offset;
        base.end_offset = annotation.end_offset;
        base.token_type = TokenType::Named(ANNOTATION_TYPE);
        let annotation_offset = annotation.offset;
        let first = next_index;
        while let Some(a) = text.annotations.get(next_index).filter(|a| a.offset == annotation_offset) {
            let mut t = base.clone();
            t.term = a.value.clone();
            if next_index == first {
                t.position_increment = first_spanned_pos_inc;
                pending.insert(0, t);
            } else {
                t.position_increment = 0;
                pending.insert(1, t);
            }
            next_index += 1;
        }
        // pop the first of the buffered tokens
        if let Some(t) = internal_next(&mut pending, &mut pending_pos, &mut input, input_exhausted) {
            out.push(t);
        }
    }
    Analyzed { tokens: out, final_offset, final_position_increment, exhausted: None }
}

/// AnnotationAnalyzerWrapper: the wrapped analyzer over a value's text
/// without its markup, annotations injected. The value comes through the
/// wrapped analyzer's char filters; the tokenizer then reads the text
/// minus markup directly, so offsets are into that text.
#[derive(Debug)]
struct AnnotationAnalyzerWrapper;

/// The wrapper's name, which also marks an analyzer already wrapped
const ANNOTATION_WRAPPER: &str = "annotation";

impl ComponentsWrapper for AnnotationAnalyzerWrapper {
    fn name(&self) -> &str {
        ANNOTATION_WRAPPER
    }

    /// A value whose markup fails to parse is analyzed as its text
    /// unchanged (DIVERGENCES D-0133); indexing checks the markup first
    /// and fails the document.
    fn analyze(&self, wrapped: &Analyzer, filtered: &Filtered) -> Analyzed {
        match parse(&filtered.text) {
            Ok(annotated) => inject(wrapped.analyze_unfiltered(&annotated.text_minus_markup), &annotated),
            Err(_) => wrapped.analyze_unfiltered(&filtered.text),
        }
    }
}

/// AnnotatedTextFieldMapper.wrapAnalyzer: the analyzer, its name and gaps
/// kept, with the annotation wrapper (once)
pub fn wrap_analyzer(named: &NamedAnalyzer) -> NamedAnalyzer {
    let mut wrapped = named.clone();
    if let Analyzer::Components(_, w) = &named.analyzer {
        if w.0.name() == ANNOTATION_WRAPPER {
            return wrapped;
        }
    }
    wrapped.analyzer =
        Analyzer::Components(Arc::new(named.analyzer.clone()), ComponentsWrapperRef(Arc::new(AnnotationAnalyzerWrapper)));
    wrapped
}

/// AnnotatedHighlighterAnalyzer: the field's (wrapped) analyzer over each
/// value's text minus markup in turn, that value's annotations injected
/// again over its stream. The highlighter reads one value after another
/// (readerNum); the text it passes is ignored for the value's own.
#[derive(Debug)]
struct AnnotatedHighlighterWrapper {
    annotations: Vec<AnnotatedText>,
    reader_num: AtomicUsize,
}

impl ComponentsWrapper for AnnotatedHighlighterWrapper {
    fn name(&self) -> &str {
        "annotated_highlighter"
    }

    fn analyze(&self, wrapped: &Analyzer, filtered: &Filtered) -> Analyzed {
        let i = self.reader_num.fetch_add(1, Ordering::Relaxed);
        let Some(at) = self.annotations.get(i) else {
            return wrapped.analyze_unfiltered(&filtered.text);
        };
        inject(wrapped.analyze_unfiltered(&at.text_minus_markup), at)
    }
}

/// The highlighter's analyzer for one hit's values (setAnnotations)
pub fn highlighter_analyzer(field_analyzer: &Analyzer, annotations: Vec<AnnotatedText>) -> Analyzer {
    Analyzer::Components(
        Arc::new(field_analyzer.clone()),
        ComponentsWrapperRef(Arc::new(AnnotatedHighlighterWrapper { annotations, reader_num: AtomicUsize::new(0) })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(a: &Analyzed) -> Vec<(String, usize, usize, u32, u32)> {
        a.tokens.iter().map(|t| (t.term.clone(), t.start_offset, t.end_offset, t.position_increment, t.position_length)).collect()
    }

    #[test]
    fn parsing() {
        let at = parse("The [quick brown fox](entity_3789) is brown.").unwrap();
        assert_eq!(at.text_minus_markup, "The quick brown fox is brown.");
        assert_eq!(at.annotations, vec![AnnotationToken { offset: 4, end_offset: 19, value: "entity_3789".into() }]);
        let at = parse("[A](~MARK0&~MARK0) [B](~MARK1)").unwrap();
        assert_eq!(at.text_minus_markup, "A B");
        assert_eq!(at.annotations.len(), 3);
        let at = parse("[Apple](Apple+Inc) launched").unwrap();
        assert_eq!(at.annotations[0].value, "Apple Inc");
        assert_eq!(parse("[a](k=v)").unwrap_err().reason, "key=value pairs are not supported in annotations");
        // a pair with "=" that is not a key=value pair repeats the last value
        let at = parse("[a](x&y=)").unwrap();
        assert_eq!(at.annotations.iter().map(|a| a.value.as_str()).collect::<Vec<_>>(), ["x", "x"]);
        // no markup, nested brackets
        assert_eq!(parse("[[a](b)](c)").unwrap().text_minus_markup, "[a](c)");
        assert_eq!(parse("plain [text] (x)").unwrap().annotations, vec![]);
        // offsets count UTF-16 units
        let at = parse("\u{1F600} [b](v)").unwrap();
        assert_eq!(at.annotations[0].offset, 3);
    }

    #[test]
    fn injecting() {
        let at = parse("The [quick brown fox](entity_3789) is brown.").unwrap();
        let a = inject(Analyzer::Standard.analyze(&at.text_minus_markup), &at);
        assert_eq!(
            tokens(&a),
            vec![
                ("the".into(), 0, 3, 1, 1),
                ("entity_3789".into(), 4, 19, 1, 3),
                ("quick".into(), 4, 9, 0, 1),
                ("brown".into(), 10, 15, 1, 1),
                ("fox".into(), 16, 19, 1, 1),
                ("is".into(), 20, 22, 1, 1),
                ("brown".into(), 23, 28, 1, 1),
            ]
        );
        assert_eq!(a.tokens[1].token_type, TokenType::Named(ANNOTATION_TYPE));
        // stacked annotations: the later ones after the first, reversed
        let at = parse("[A](x&y&z) b").unwrap();
        let a = inject(Analyzer::Whitespace.analyze(&at.text_minus_markup), &at);
        let terms: Vec<_> = a.tokens.iter().map(|t| (t.term.as_str(), t.position_increment)).collect();
        assert_eq!(terms, [("x", 1), ("z", 0), ("y", 0), ("A", 0), ("b", 1)]);
    }
}
