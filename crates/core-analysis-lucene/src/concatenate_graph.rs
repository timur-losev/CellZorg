// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/miscellaneous/ConcatenateGraphFilter.java
//   lucene/core/src/java/org/apache/lucene/analysis/TokenStreamToAutomaton.java
//   lucene/suggest/src/java/org/apache/lucene/search/suggest/document/ContextSuggestField.java
//     (CONTEXT_SEPARATOR, PrefixTokenFilter)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// ConcatenateGraphFilter over a linear token stream (every token one
// position long, none stacked): TokenStreamToAutomaton's automaton is then
// a single path, which replaceSep and determinize keep a single string,
// the one token the filter emits. Along that path a token's bytes are its
// UTF-8 term (a separator byte escaped as two when separators are kept),
// a position increment of k > 1 between tokens is a separator and k - 1
// (hole, separator) pairs, a first token's increment k adds k - 1 (hole,
// separator) pairs before it, and end()'s increment k adds a separator
// and k - 1 (separator, hole) pairs after the last; replaceSep turns holes
// into epsilons and separators into the separator, or epsilons when
// separators are not kept. A token graph (stacked or multi-position
// tokens) is refused: its finite strings are not enumerated here.

use crate::standard::Analyzed;

/// TokenStreamToAutomaton.POS_SEP, ConcatenateGraphFilter.SEP_LABEL
pub const SEP_LABEL: u8 = 0x1f;
/// TokenStreamToAutomaton.HOLE
pub const HOLE: u8 = 0x1e;

/// The string ConcatenateGraphFilter emits for `analyzed`; None when the
/// stream has no token (the filter emits none).
pub fn concatenate(analyzed: &Analyzed, preserve_sep: bool, preserve_position_increments: bool) -> Result<Option<Vec<u8>>, String> {
    if analyzed.tokens.is_empty() {
        return Ok(None);
    }
    let normalize = |inc: u32| if !preserve_position_increments && inc > 1 { 1 } else { inc };
    let mut out = Vec::new();
    let sep = |out: &mut Vec<u8>| {
        if preserve_sep {
            out.push(SEP_LABEL);
        }
    };
    for (i, token) in analyzed.tokens.iter().enumerate() {
        if token.position_increment == 0 || token.position_length != 1 {
            return Err("a completion input analyzed into a token graph (stacked or multi-position tokens) is not supported yet".into());
        }
        let inc = normalize(token.position_increment);
        let separators = if i == 0 { inc - 1 } else { inc };
        for _ in 0..separators {
            sep(&mut out);
        }
        for &b in token.term.as_bytes() {
            match b {
                // EscapingTokenStreamToAutomaton doubles it; replaceSep
                // maps both to the separator
                SEP_LABEL if preserve_sep => out.extend_from_slice(&[SEP_LABEL, SEP_LABEL]),
                // replaceSep: an epsilon
                SEP_LABEL | HOLE => {}
                _ => out.push(b),
            }
        }
    }
    let end_inc = if preserve_position_increments { analyzed.final_position_increment } else { 0 };
    for _ in 0..end_inc {
        sep(&mut out);
    }
    Ok(Some(out))
}

/// ContextSuggestField.CONTEXT_SEPARATOR
pub const CONTEXT_SEPARATOR: char = '\u{1d}';

/// ContextSuggestField.wrapTokenStream under the ConcatenateGraphFilter:
/// PrefixTokenFilter puts each context, followed by the separator, as a
/// token stacked at the first position before the input's tokens; the
/// filter emits one string per context, the context's token followed by
/// the input's (in the order the contexts are given; each string is a
/// term of its own).
pub fn concatenate_with_contexts<'a>(
    contexts: impl IntoIterator<Item = &'a str>,
    analyzed: &Analyzed,
    preserve_sep: bool,
    preserve_position_increments: bool,
) -> Result<Vec<Vec<u8>>, String> {
    let mut out = Vec::new();
    for context in contexts {
        let mut stream = analyzed.clone();
        stream.tokens.insert(
            0,
            crate::standard::Token {
                term: format!("{context}{CONTEXT_SEPARATOR}"),
                start_offset: 0,
                end_offset: 0,
                position_increment: 1,
                position_length: 1,
                token_type: crate::standard::TokenType::Alphanum,
                keyword: false,
                payload: None,
            },
        );
        out.push(concatenate(&stream, preserve_sep, preserve_position_increments)?.expect("the context's token"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standard::{Token, TokenType};

    #[test]
    fn contexts_prefix_the_input() {
        let a = analyzed(&[("a", 1), ("b", 1)], 0);
        let got = concatenate_with_contexts(["\u{0}red", "\u{0}x"], &a, true, true).unwrap();
        assert_eq!(got, vec![b"\x00red\x1d\x1fa\x1fb".to_vec(), b"\x00x\x1d\x1fa\x1fb".to_vec()]);
        let empty = analyzed(&[], 0);
        assert_eq!(concatenate_with_contexts(["c"], &empty, true, true).unwrap(), vec![b"c\x1d".to_vec()]);
    }

    fn analyzed(tokens: &[(&str, u32)], final_inc: u32) -> Analyzed {
        Analyzed {
            tokens: tokens
                .iter()
                .map(|(t, inc)| Token {
                    term: t.to_string(),
                    start_offset: 0,
                    end_offset: 0,
                    position_increment: *inc,
                    position_length: 1,
                    token_type: TokenType::Alphanum,
                    keyword: false,
                    payload: None,
                })
                .collect(),
            final_offset: 0,
            final_position_increment: final_inc,
        }
    }

    #[test]
    fn separators_and_gaps() {
        let a = analyzed(&[("the", 1), ("fox", 2)], 0);
        assert_eq!(concatenate(&a, true, true).unwrap().unwrap(), b"the\x1f\x1ffox");
        assert_eq!(concatenate(&a, true, false).unwrap().unwrap(), b"the\x1ffox");
        assert_eq!(concatenate(&a, false, true).unwrap().unwrap(), b"thefox");
        let lead = analyzed(&[("fox", 3)], 1);
        assert_eq!(concatenate(&lead, true, true).unwrap().unwrap(), b"\x1f\x1ffox\x1f");
        assert_eq!(concatenate(&lead, true, false).unwrap().unwrap(), b"fox");
        assert_eq!(concatenate(&analyzed(&[], 1), true, true).unwrap(), None);
    }

    #[test]
    fn stacked_tokens_are_refused() {
        assert!(concatenate(&analyzed(&[("a", 1), ("b", 0)], 0), true, true).is_err());
    }
}
