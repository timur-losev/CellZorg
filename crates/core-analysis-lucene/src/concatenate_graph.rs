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
// separators are not kept.
//
// A token graph (stacked or multi-position tokens, such as synonyms make)
// goes the filter's whole way: TokenStreamToAutomaton's automaton of the
// positions, replaceSep, determinize (its work limited to the graph
// expansions, 10000), then the automaton's finite strings in
// FiniteStringsIterator's order, at most 10000 of them; the filter emits
// each, the first at the next position and the others stacked on it. The
// query side of a completion suggestion (one analyzed form) still refuses
// a graph. JVM artifact: RollingBuffer's recycling of the positions it
// frees (a vector of all positions here).

use core_codec_lucene::automaton::{self, Automaton, FiniteStrings};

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

/// ConcatenateGraphFilter.DEFAULT_MAX_GRAPH_EXPANSIONS (the completion
/// analyzer's)
pub const MAX_GRAPH_EXPANSIONS: i32 = 10_000;

/// Whether the stream is a single path: no token stacked, none longer
/// than one position.
fn is_linear(analyzed: &Analyzed) -> bool {
    analyzed.tokens.iter().all(|t| t.position_increment > 0 && t.position_length == 1)
}

/// The strings ConcatenateGraphFilter emits for `analyzed`, in its order.
pub fn concatenate_all(analyzed: &Analyzed, preserve_sep: bool, preserve_position_increments: bool) -> Result<Vec<Vec<u8>>, String> {
    if is_linear(analyzed) {
        return Ok(concatenate(analyzed, preserve_sep, preserve_position_increments)?.into_iter().collect());
    }
    graph_strings(analyzed, preserve_sep, preserve_position_increments)
}

/// ConcatenateGraphFilter.toAutomaton, then LimitedFiniteStringsIterator
fn graph_strings(analyzed: &Analyzed, preserve_sep: bool, preserve_position_increments: bool) -> Result<Vec<Vec<u8>>, String> {
    let a = token_stream_to_automaton(analyzed, preserve_sep, preserve_position_increments)?;
    let a = replace_sep(&a, preserve_sep.then_some(SEP_LABEL)).map_err(|e| e.message())?;
    let a = automaton::determinize(a, MAX_GRAPH_EXPANSIONS).map_err(|e| e.message())?;
    let mut strings = FiniteStrings::new(&a, MAX_GRAPH_EXPANSIONS).map_err(|e| e.message())?;
    let mut out = Vec::new();
    while let Some(labels) = strings.next().map_err(|e| e.message())? {
        out.push(labels.into_iter().map(|l| l as u8).collect());
    }
    Ok(out)
}

/// TokenStreamToAutomaton's Position: the states tokens arrive at and
/// leave from
#[derive(Clone, Copy)]
struct Position {
    arriving: i32,
    leaving: i32,
}

fn position(positions: &mut Vec<Position>, pos: usize) -> &mut Position {
    if positions.len() <= pos {
        positions.resize(pos + 1, Position { arriving: -1, leaving: -1 });
    }
    &mut positions[pos]
}

/// TokenStreamToAutomaton.toAutomaton (EscapingTokenStreamToAutomaton
/// when separators are kept: a separator byte in a term doubled), byte
/// arcs, no final offset gap as a hole.
fn token_stream_to_automaton(analyzed: &Analyzed, preserve_sep: bool, preserve_position_increments: bool) -> Result<Automaton, String> {
    let sep = HOLE as i32 + 1; // POS_SEP
    let hole = HOLE as i32;
    let mut b = automaton::Builder::new();
    b.create_state();
    let mut positions: Vec<Position> = Vec::new();
    let mut pos: i64 = -1;
    for token in &analyzed.tokens {
        let mut inc = token.position_increment;
        if !preserve_position_increments && inc > 1 {
            inc = 1;
        }
        if pos < 0 && inc == 0 {
            return Err("a token stream whose first token has a position increment of 0".into());
        }
        if inc > 0 {
            pos += i64::from(inc);
            let p = pos as usize;
            let arriving = position(&mut positions, p).arriving;
            if arriving == -1 {
                if p == 0 {
                    positions[p].leaving = 0;
                } else {
                    positions[p].leaving = b.create_state();
                    add_holes(&mut b, &mut positions, p);
                }
            } else {
                let leaving = b.create_state();
                positions[p].leaving = leaving;
                b.add_transition(arriving, leaving, sep, sep);
                if inc > 1 {
                    add_holes(&mut b, &mut positions, p);
                }
            }
        }
        let p = pos as usize;
        let end_pos = p + token.position_length as usize;
        let mut term = Vec::with_capacity(token.term.len());
        for &byte in token.term.as_bytes() {
            if preserve_sep && byte == SEP_LABEL {
                term.push(SEP_LABEL);
            }
            term.push(byte);
        }
        if position(&mut positions, end_pos).arriving == -1 {
            positions[end_pos].arriving = b.create_state();
        }
        let mut state = positions[p].leaving;
        for (i, &byte) in term.iter().enumerate() {
            let next = if i == term.len() - 1 { positions[end_pos].arriving } else { b.create_state() };
            b.add_transition(state, next, i32::from(byte), i32::from(byte));
            state = next;
        }
    }
    let mut end_inc = analyzed.final_position_increment;
    if end_inc > 0 && !preserve_position_increments {
        end_inc = 0;
    }
    let end_state = if end_inc > 0 {
        // the holes after the last token
        let end_state = b.create_state();
        let mut last = end_state;
        loop {
            let s1 = b.create_state();
            b.add_transition(last, s1, hole, hole);
            end_inc -= 1;
            if end_inc == 0 {
                b.set_accept(s1, true);
                break;
            }
            let s2 = b.create_state();
            b.add_transition(s1, s2, sep, sep);
            last = s2;
        }
        Some(end_state)
    } else {
        None
    };
    let mut next = (pos + 1) as usize;
    while next < positions.len() {
        let arriving = positions[next].arriving;
        if arriving != -1 {
            match end_state {
                Some(end) => b.add_transition(arriving, end, sep, sep),
                None => b.set_accept(arriving, true),
            }
        }
        next += 1;
    }
    Ok(b.finish())
}

/// TokenStreamToAutomaton.addHoles: hole arcs back from `pos` until a
/// position tokens arrive at and leave from
fn add_holes(b: &mut automaton::Builder, positions: &mut Vec<Position>, mut pos: usize) {
    let sep = HOLE as i32 + 1;
    let hole = HOLE as i32;
    while positions[pos].arriving == -1 || position(positions, pos - 1).leaving == -1 {
        if positions[pos].arriving == -1 {
            let arriving = b.create_state();
            positions[pos].arriving = arriving;
            b.add_transition(arriving, positions[pos].leaving, sep, sep);
        }
        if positions[pos - 1].leaving == -1 {
            let leaving = if pos == 1 { 0 } else { b.create_state() };
            positions[pos - 1].leaving = leaving;
            if positions[pos - 1].arriving != -1 {
                b.add_transition(positions[pos - 1].arriving, leaving, sep, sep);
            }
        }
        b.add_transition(positions[pos - 1].leaving, positions[pos].arriving, hole, hole);
        pos -= 1;
        if pos == 0 {
            break;
        }
    }
}

/// ConcatenateGraphFilter.replaceSep: separator arcs become the separator
/// (or epsilons when none is kept), hole arcs epsilons, the states taken
/// in reverse topological order so an epsilon copies finished states.
fn replace_sep(a: &Automaton, token_separator: Option<u8>) -> Result<Automaton, automaton::AutomatonError> {
    let sep = HOLE as i32 + 1;
    let hole = HOLE as i32;
    let mut result = Automaton::new();
    for s in 0..a.num_states() as i32 {
        result.create_state();
        result.set_accept(s, a.is_accept(s));
    }
    let topo = automaton::topo_sort_states(a)?;
    for &state in topo.iter().rev() {
        for t in a.transitions(state).collect::<Vec<_>>() {
            if t.min == sep {
                match token_separator {
                    Some(c) => result.add_transition(state, t.dest, i32::from(c), i32::from(c)),
                    None => result.add_epsilon(state, t.dest),
                }
            } else if t.min == hole {
                result.add_epsilon(state, t.dest);
            } else {
                result.add_transition(state, t.dest, t.min, t.max);
            }
        }
    }
    result.finish_state();
    Ok(result)
}

/// ContextSuggestField.CONTEXT_SEPARATOR
pub const CONTEXT_SEPARATOR: char = '\u{1d}';

/// PrefixTokenFilter's token of a context: the context and the separator
fn context_token(context: &str, position_increment: u32) -> crate::standard::Token {
    crate::standard::Token {
        term: format!("{context}{CONTEXT_SEPARATOR}"),
        start_offset: 0,
        end_offset: 0,
        position_increment,
        position_length: 1,
        token_type: crate::standard::TokenType::Alphanum,
        keyword: false,
        payload: None,
        morph: None,
    }
}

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
    let contexts: Vec<&str> = contexts.into_iter().collect();
    if contexts.is_empty() {
        return Ok(Vec::new());
    }
    if !is_linear(analyzed) {
        // the context tokens stacked at the first position, the input's
        // graph after them
        let mut stream = analyzed.clone();
        let stacked = contexts.iter().enumerate().map(|(i, c)| context_token(c, if i == 0 { 1 } else { 0 }));
        stream.tokens.splice(0..0, stacked);
        return graph_strings(&stream, preserve_sep, preserve_position_increments);
    }
    let mut out = Vec::new();
    for context in contexts {
        let mut stream = analyzed.clone();
        stream.tokens.insert(0, context_token(context, 1));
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
                    morph: None,
                })
                .collect(),
            final_offset: 0,
            final_position_increment: final_inc,
            exhausted: None,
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
    fn stacked_tokens_are_refused_by_the_single_form() {
        assert!(concatenate(&analyzed(&[("a", 1), ("b", 0)], 0), true, true).is_err());
    }

    #[test]
    fn the_graph_path_agrees_with_the_single_path() {
        for (tokens, final_inc) in [
            (vec![("the", 1), ("fox", 2)], 0),
            (vec![("fox", 3)], 1),
            (vec![("a\u{1f}b", 1), ("c\u{1e}", 1)], 2),
            (vec![], 1),
        ] {
            let a = analyzed(&tokens, final_inc);
            for (sep, inc) in [(true, true), (true, false), (false, true), (false, false)] {
                let single: Vec<Vec<u8>> = concatenate(&a, sep, inc).unwrap().into_iter().collect();
                assert_eq!(graph_strings(&a, sep, inc).unwrap(), single, "{tokens:?} {sep} {inc}");
            }
        }
    }

    #[test]
    fn contexts_over_a_graph() {
        let a = analyzed(&[("foo", 1), ("renamed", 0)], 0);
        let got = concatenate_with_contexts(["x", "c"], &a, true, true).unwrap();
        assert_eq!(got, vec![b"c\x1d\x1ffoo".to_vec(), b"c\x1d\x1frenamed".to_vec(), b"x\x1d\x1ffoo".to_vec(), b"x\x1d\x1frenamed".to_vec()]);
    }

    #[test]
    fn synonyms_give_one_string_per_path() {
        // foo|renamed fighters: the strings in label order
        let a = analyzed(&[("foo", 1), ("renamed", 0), ("fighters", 1)], 0);
        assert_eq!(concatenate_all(&a, true, true).unwrap(), vec![b"foo\x1ffighters".to_vec(), b"renamed\x1ffighters".to_vec()]);
        // a multi-position token: "ny" spanning "new york"
        let mut g = analyzed(&[("ny", 1), ("new", 0), ("york", 1)], 0);
        g.tokens[0].position_length = 2;
        assert_eq!(concatenate_all(&g, true, true).unwrap(), vec![b"new\x1fyork".to_vec(), b"ny".to_vec()]);
        assert_eq!(concatenate_all(&g, false, true).unwrap(), vec![b"newyork".to_vec(), b"ny".to_vec()]);
    }
}
