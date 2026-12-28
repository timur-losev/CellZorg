// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/shingle/FixedShingleFilter.java
//   lucene/core/src/java/org/apache/lucene/analysis/GraphTokenFilter.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// FixedShingleFilter: shingles of exactly `shingleSize` positions, built
// along every route through a token graph from each base token
// (GraphTokenFilter). A gap (a position increment above one) inside a
// shingle is filled with filler tokens; a shingle running past the last
// token is filled from the stream's trailing positions when there are
// enough of them, else that route makes no shingle. Each shingle takes the
// position increments of the base tokens since the last shingle, the
// start offset of its first token and the end offset of its last real
// one; the increments of base tokens that made no shingle at the end of
// the stream go to its final position increment.
//
// JVM artifacts replaced: GraphTokenFilter's token pool, its read-ahead
// cache of AttributeSource clones and the attribute copying; here the
// input is a token list and a route is a list of indices into it. The
// limits on that cache (MAX_TOKEN_CACHE_SIZE) and on the routes from one
// base token (MAX_GRAPH_STACK_SIZE), whose IllegalStateException only
// graphs of hundreds of stacked tokens reach, are not enforced
// (DIVERGENCES D-0083): every route is walked.

use crate::standard::{Analyzed, Token, TokenType};

/// FixedShingleFilter.MAX_SHINGLE_SIZE
const MAX_SHINGLE_SIZE: usize = 4;

/// FixedShingleFilter's constructor check of its shingle size.
pub fn check_shingle_size(shingle_size: usize) -> Result<(), String> {
    if shingle_size <= 1 || shingle_size > MAX_SHINGLE_SIZE {
        return Err(format!("Shingle size must be between 2 and {MAX_SHINGLE_SIZE}, got {shingle_size}"));
    }
    Ok(())
}

/// GraphTokenFilter over a token list: the base token, the current route
/// from it (indices into the tokens) and the position along it.
struct Graph<'a> {
    tokens: &'a [Token],
    base: Option<usize>,
    route: Vec<usize>,
    depth: usize,
    pos: usize,
}

impl<'a> Graph<'a> {
    fn next_in_stream(&self, token: Option<usize>) -> Option<usize> {
        let next = token.map_or(0, |t| t + 1);
        (next < self.tokens.len()).then_some(next)
    }

    /// nextTokenInGraph: the token that follows `token`'s span
    fn next_in_graph(&self, mut token: usize) -> Option<usize> {
        let mut remaining = self.tokens[token].position_length as i64;
        loop {
            token = self.next_in_stream(Some(token))?;
            remaining -= self.tokens[token].position_increment as i64;
            if remaining <= 0 {
                return Some(token);
            }
        }
    }

    /// lastInStack: the next token is not stacked on this one
    fn last_in_stack(&self, token: usize) -> bool {
        self.next_in_stream(Some(token)).is_none_or(|n| self.tokens[n].position_increment != 0)
    }

    /// incrementBaseToken
    fn increment_base(&mut self) -> Option<usize> {
        self.depth = 0;
        self.pos = 0;
        self.base = self.next_in_stream(self.base);
        let base = self.base?;
        self.route.clear();
        self.route.push(base);
        Some(base)
    }

    /// incrementGraphToken
    fn increment_token(&mut self) -> Option<usize> {
        if self.pos < self.depth {
            self.pos += 1;
            return Some(self.route[self.pos]);
        }
        let token = self.next_in_graph(self.route[self.depth])?;
        self.depth += 1;
        self.pos += 1;
        self.route.truncate(self.depth);
        self.route.push(token);
        Some(token)
    }

    /// incrementGraph: back to the base, down the next route
    fn increment_graph(&mut self) -> Option<usize> {
        let base = self.base?;
        self.pos = 0;
        for i in (1..=self.depth).rev() {
            if !self.last_in_stack(self.route[i]) {
                self.route[i] += 1;
                self.route.truncate(i + 1);
                self.depth = i;
                return Some(base);
            }
        }
        None
    }
}

/// FixedShingleFilter(input, shingleSize, tokenSeparator, fillerToken),
/// of a size check_shingle_size accepts. The stream's trailing positions
/// are its final position increment.
pub fn fixed_shingle_filter(input: &Analyzed, shingle_size: usize, separator: &str, filler: &str) -> Analyzed {
    debug_assert!(check_shingle_size(shingle_size).is_ok());
    let tokens = &input.tokens;
    let trailing = input.final_position_increment as usize;
    let mut graph = Graph { tokens, base: None, route: Vec::new(), depth: 0, pos: 0 };
    let mut out = Vec::new();
    let mut pending_pos_inc: u32;
    loop {
        // the position increments of the base tokens since the last
        // shingle, accounted for in this one
        pending_pos_inc = 0;
        let shingle = 'outer: loop {
            let first = match graph.increment_graph() {
                Some(t) => t,
                None => match graph.increment_base() {
                    None => break 'outer None,
                    Some(t) => {
                        pending_pos_inc += tokens[t].position_increment;
                        t
                    }
                },
            };
            let (start_offset, mut end_offset) = (tokens[first].start_offset, tokens[first].end_offset);
            let mut buffer = tokens[first].term.clone();
            let mut i = 1;
            while i < shingle_size {
                let Some(t) = graph.increment_token() else {
                    // the end of the stream: filled from its trailing
                    // positions, when there are enough of them
                    if i + trailing < shingle_size {
                        continue 'outer;
                    }
                    while i < shingle_size {
                        buffer.push_str(separator);
                        buffer.push_str(filler);
                        i += 1;
                    }
                    break;
                };
                let mut pos_inc = tokens[t].position_increment as usize;
                if pos_inc > 1 {
                    // a gap: fillers, up to the shingle size but no further
                    if i + pos_inc > shingle_size {
                        while i < shingle_size {
                            buffer.push_str(separator);
                            buffer.push_str(filler);
                            i += 1;
                        }
                        break;
                    }
                    while pos_inc > 1 {
                        buffer.push_str(separator);
                        buffer.push_str(filler);
                        pos_inc -= 1;
                        i += 1;
                    }
                }
                buffer.push_str(separator);
                buffer.push_str(&tokens[t].term);
                end_offset = tokens[t].end_offset;
                i += 1;
            }
            break Some((buffer, start_offset, end_offset));
        };
        let Some((term, start_offset, end_offset)) = shingle else { break };
        // clearAttributes: a position length of 1, not a keyword
        out.push(Token {
            term,
            start_offset,
            end_offset,
            position_increment: pending_pos_inc,
            position_length: 1,
            token_type: TokenType::Shingle,
            keyword: false,
            payload: None,
            morph: None,
        });
    }
    // end(): the trailing positions, and the increments of the base
    // tokens that made no shingle
    Analyzed { tokens: out, final_offset: input.final_offset, final_position_increment: input.final_position_increment + pending_pos_inc, exhausted: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tok(term: &str, pos_inc: u32, pos_len: u32, start: usize) -> Token {
        Token {
            term: term.to_string(),
            start_offset: start,
            end_offset: start + term.len(),
            position_increment: pos_inc,
            position_length: pos_len,
            token_type: TokenType::Alphanum,
            keyword: false,
            payload: None,
            morph: None,
        }
    }

    fn shingles(tokens: Vec<Token>, trailing: u32, size: usize, filler: &str) -> (Vec<(String, u32, usize, usize)>, u32) {
        let input = Analyzed { tokens, final_offset: 99, final_position_increment: trailing, exhausted: None };
        let out = fixed_shingle_filter(&input, size, " ", filler);
        (out.tokens.into_iter().map(|t| (t.term, t.position_increment, t.start_offset, t.end_offset)).collect(), out.final_position_increment)
    }

    fn terms(out: &(Vec<(String, u32, usize, usize)>, u32)) -> Vec<&str> {
        out.0.iter().map(|t| t.0.as_str()).collect()
    }

    #[test]
    fn bigrams_and_trigrams() {
        let toks = || vec![tok("a", 1, 1, 0), tok("b", 1, 1, 2), tok("c", 1, 1, 4), tok("d", 1, 1, 6)];
        let two = shingles(toks(), 0, 2, "_");
        assert_eq!(terms(&two), ["a b", "b c", "c d"]);
        assert_eq!(two.0[1], ("b c".to_string(), 1, 2, 5));
        // the last base token made no shingle: its increment goes to end()
        assert_eq!(two.1, 1);
        let three = shingles(toks(), 0, 3, "_");
        assert_eq!(terms(&three), ["a b c", "b c d"]);
        assert_eq!(three.1, 2);
    }

    #[test]
    fn gaps_and_trailing_positions_are_filled() {
        // a stop word removed between b and c
        let toks = || vec![tok("a", 1, 1, 0), tok("b", 1, 1, 2), tok("c", 2, 1, 8)];
        assert_eq!(terms(&shingles(toks(), 0, 3, "_")), ["a b _", "b _ c"]);
        // a gap wider than the shingle: fillers up to its size
        let wide = vec![tok("a", 1, 1, 0), tok("b", 4, 1, 9)];
        assert_eq!(terms(&shingles(wide, 0, 3, "_")), ["a _ _"]);
        // trailing positions complete the shingles at the end (the
        // search_as_you_type prefix analyzer's TrailingShingleTokenFilter)
        let toks = vec![tok("a", 1, 1, 0), tok("b", 1, 1, 2)];
        let out = shingles(toks, 2, 3, "");
        assert_eq!(terms(&out), ["a b ", "b  "]);
        assert_eq!(out.1, 2);
    }

    #[test]
    fn every_route_through_a_graph() {
        // 'a b/c:2 d e': b then d, or c spanning two positions then e
        let toks = vec![tok("a", 1, 1, 0), tok("b", 1, 1, 2), tok("c", 0, 2, 2), tok("d", 1, 1, 4), tok("e", 1, 1, 6)];
        let out = shingles(toks, 0, 2, "_");
        assert_eq!(terms(&out), ["a b", "a c", "b d", "c e", "d e"]);
        // the second route from the same base adds no position
        assert_eq!(out.0.iter().map(|t| t.1).collect::<Vec<_>>(), [1, 0, 1, 0, 1]);
    }

    #[test]
    fn sizes_out_of_bounds_are_refused() {
        assert_eq!(check_shingle_size(5).unwrap_err(), "Shingle size must be between 2 and 4, got 5");
        assert_eq!(check_shingle_size(1).unwrap_err(), "Shingle size must be between 2 and 4, got 1");
        assert!(check_shingle_size(4).is_ok());
    }
}
