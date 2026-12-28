// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/core/FlattenGraphFilter.java
//   lucene/core/src/java/org/apache/lucene/util/RollingBuffer.java (the position window)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// FlattenGraphFilter: turns a token graph (a synonym graph filter's
// output) into a flat one, where all nodes form a single chain: the input
// nodes reached by alternative paths are merged into one output node, and
// each token gets its position increment, position length and offsets
// recomputed against the output nodes. Tokens are released once no
// buffered token can still move their nodes; the emission order, the
// recomputed attributes and the hole recovery are Lucene's.
//
// JVM artifacts: the RollingBuffer's recycled InputNode/OutputNode
// instances and the captured AttributeSource states. Here the window of
// live positions is a VecDeque of plain node values keyed by absolute
// position, and a buffered token is a token value that is released with
// all its other attributes (term, type, keyword flag) as it entered.
//
// Lucene asserts (tests run with -ea) that the filter never looks up a
// position its RollingBuffer has freed, never frees backwards and never
// releases a token of position length or increment below its minimum;
// what a JVM without assertions would do then depends on the ring buffer's
// JVM-dependent sizing (or throws). For such graphs this port looks up a
// freed position as a fresh node (Rolling::get), puts freed-backwards
// positions back as fresh nodes, and clamps the released position length
// to 1 and increment to 0 (it never fails).

use std::collections::VecDeque;

use crate::standard::{Analyzed, Token};

/// RollingBuffer: a window of positions, from the first not freed to the
/// last looked up.
struct Rolling<T> {
    nodes: VecDeque<T>,
    /// next position to create (Lucene's nextPos)
    next_pos: i64,
    /// a fresh node handed out for a position outside the window
    scratch: T,
}

trait Fresh {
    fn fresh() -> Self;
}

impl<T: Fresh> Rolling<T> {
    fn new() -> Self {
        Rolling { nodes: VecDeque::new(), next_pos: 0, scratch: T::fresh() }
    }

    fn base(&self) -> i64 {
        self.next_pos - self.nodes.len() as i64
    }

    /// get(pos): positions up to `pos` are created as needed.
    fn get(&mut self, pos: i64) -> &mut T {
        while pos >= self.next_pos {
            self.nodes.push_back(T::fresh());
            self.next_pos += 1;
        }
        let base = self.base();
        if pos < base {
            // freed (see the header)
            self.scratch = T::fresh();
            return &mut self.scratch;
        }
        &mut self.nodes[(pos - base) as usize]
    }

    /// getMaxPos: the last position looked up (-1 if none)
    fn max_pos(&self) -> i64 {
        self.next_pos - 1
    }

    /// freeBefore(pos)
    fn free_before(&mut self, pos: i64) {
        let to_free = pos - self.base();
        if to_free >= 0 {
            for _ in 0..to_free.min(self.nodes.len() as i64) {
                self.nodes.pop_front();
            }
        } else {
            // backwards (see the header)
            for _ in 0..-to_free {
                self.nodes.push_front(T::fresh());
            }
        }
    }
}

/// All tokens leaving an input position.
struct InputNode {
    tokens: Vec<Token>,
    /// our input node, or -1 if not assigned yet
    node: i64,
    /// maximum "to" input node of the tokens leaving here: when the node can freeze
    max_to_node: i64,
    /// minimum "to" input node of the tokens leaving here: whether holes exist
    min_to_node: i64,
    /// where we currently map to; only increases until we are done with this position
    output_node: i64,
    /// the token (index into tokens) to output next
    next_out: usize,
}

impl Fresh for InputNode {
    fn fresh() -> Self {
        InputNode {
            tokens: Vec::new(),
            node: -1,
            max_to_node: -1,
            min_to_node: i32::MAX as i64,
            output_node: -1,
            next_out: 0,
        }
    }
}

/// The input positions merged into one output position, for the frontier
/// of nodes seen but not frozen yet.
struct OutputNode {
    input_nodes: Vec<i64>,
    /// node id, or -1 if not assigned yet
    node: i64,
    /// the input node (index into input_nodes) to output next
    next_out: usize,
    /// start offset of the tokens leaving this node
    start_offset: i64,
    /// end offset of the tokens arriving to this node
    end_offset: i64,
}

impl Fresh for OutputNode {
    fn fresh() -> Self {
        OutputNode { input_nodes: Vec::new(), node: -1, next_out: 0, start_offset: -1, end_offset: -1 }
    }
}

/// IntArrayList.removeElement: removes the first occurrence.
fn remove_element(v: &mut Vec<i64>, e: i64) {
    if let Some(i) = v.iter().position(|&x| x == e) {
        v.remove(i);
    }
}

struct Flatten {
    input_nodes: Rolling<InputNode>,
    output_nodes: Rolling<OutputNode>,
    /// the input node the last seen token leaves from
    input_from: i64,
    /// the output node whose leaving tokens are being released
    output_from: i64,
    done: bool,
    last_output_from: i64,
    last_start_offset: i64,
}

impl Flatten {
    /// The state reset() leaves.
    fn new() -> Self {
        let mut f = Flatten {
            input_nodes: Rolling::new(),
            output_nodes: Rolling::new(),
            input_from: -1,
            output_from: 0,
            done: false,
            last_output_from: -1,
            last_start_offset: 0,
        };
        let input = f.input_nodes.get(0);
        input.node = 0;
        input.output_node = 0;
        let output = f.output_nodes.get(0);
        output.node = 0;
        output.input_nodes.push(0);
        output.start_offset = 0;
        f
    }

    fn release_buffered_token(&mut self) -> Option<Token> {
        // the loop only retries on a hole (an output node no token leaves)
        while self.output_from < self.output_nodes.max_pos() {
            let output_from = self.output_from;
            let output_inputs = self.output_nodes.get(output_from).input_nodes.clone();
            if output_inputs.is_empty() {
                // no token arrived to this node: the first node after a hole
                self.output_from += 1;
                continue;
            }
            let mut max_to_node = -1;
            for &id in &output_inputs {
                max_to_node = max_to_node.max(self.input_nodes.get(id).max_to_node);
            }
            if !(max_to_node <= self.input_from || self.done) {
                return None;
            }
            // these tokens are now frozen
            let output_next_out = self.output_nodes.get(output_from).next_out;
            // Lucene asserts next_out < input_nodes.len()
            let input_id = *output_inputs.get(output_next_out)?;
            let (input_empty, input_node_id, input_next_out) = {
                let n = self.input_nodes.get(input_id);
                (n.tokens.is_empty(), n.node, n.next_out)
            };
            if self.done && input_empty && self.output_from >= self.output_nodes.max_pos() {
                return None;
            }
            if input_empty {
                // A hole's destination is never merged (always a new output
                // position, and no token arrives to push it): skip it, but
                // free no input until all are checked.
                if output_inputs.len() > 1 {
                    let output = self.output_nodes.get(output_from);
                    output.next_out += 1;
                    if output.next_out < output_inputs.len() {
                        continue;
                    }
                }
                // don't free from a hole source: later output nodes may
                // point to earlier input nodes
                self.free_before(output_from);
                continue;
            }

            let mut tok = self.input_nodes.get(input_id).tokens[input_next_out].clone();
            // correct posInc
            tok.position_increment = (output_from - self.last_output_from).max(0) as u32;
            let to_input_id = input_node_id + tok.position_length as i64;
            let to_output_node = self.input_nodes.get(to_input_id).output_node;
            // correct posLen
            tok.position_length = (to_output_node - output_from).max(1) as u32;
            self.last_output_from = output_from;
            let input_next_out = {
                let n = self.input_nodes.get(input_id);
                n.next_out += 1;
                n.next_out
            };
            let output_end_offset = self.output_nodes.get(to_output_node).end_offset;

            // correct offsets: the start never goes backwards (the
            // replacement may have more tokens than the input) ...
            let start_offset = self.last_start_offset.max(self.output_nodes.get(output_from).start_offset);
            // ... and the end is never before the start (broken input offsets)
            let end_offset = start_offset.max(output_end_offset);
            tok.start_offset = start_offset as usize;
            tok.end_offset = end_offset as usize;
            self.last_start_offset = start_offset;

            if input_next_out == self.input_nodes.get(input_id).tokens.len() {
                let output = self.output_nodes.get(output_from);
                output.next_out += 1;
                if output.next_out == output.input_nodes.len() {
                    self.free_before(output_from);
                }
            }
            return Some(tok);
        }
        None
    }

    /// freeBefore(output): everything ending at the output node is
    /// released. Input nodes are freed only before the output's minimum
    /// input node: a shingled token on an alternate path can appear later
    /// in the output than tokens of its alternate paths.
    fn free_before(&mut self, output_pos: i64) {
        let free_before = self.output_nodes.get(output_pos).input_nodes.iter().copied().min();
        self.output_from += 1;
        // Lucene: orElseThrow; never empty where it is called
        if let Some(free_before) = free_before {
            self.input_nodes.free_before(free_before);
        }
        self.output_nodes.free_before(self.output_from);
    }

    /// One input token.
    fn add(&mut self, tok: Token) {
        // the input node this token leaves from
        let position_increment = tok.position_increment as i64;
        self.input_from += position_increment;
        let input_from = self.input_from;
        let start_offset = tok.start_offset as i64;
        let end_offset = tok.end_offset as i64;
        // the input node this token goes to
        let input_to = input_from + tok.position_length as i64;

        if self.input_nodes.get(input_from).node == -1 {
            self.recover_from_hole(start_offset, position_increment);
        } else {
            let mut out_src = self.input_nodes.get(input_from).output_node;
            // A position increment above 1 from a node that does not reach
            // the current one crossed a hole: a long edge would point too far
            // back, unless a long edge already fixed it (src more than one
            // position ahead in the output).
            if position_increment > 1 {
                let (prev_output, prev_min_to) = {
                    let prev = self.input_nodes.get(input_from - position_increment);
                    (prev.output_node, prev.min_to_node)
                };
                if out_src - prev_output <= 1 && prev_min_to != input_from {
                    // a hole at the end of an alternate path: the nodes exist,
                    // but their offsets and increments are wrong; fix them
                    remove_element(&mut self.output_nodes.get(out_src).input_nodes, input_from);
                    self.input_nodes.get(input_from).output_node = -1;
                    let prev_end_offset = self.output_nodes.get(out_src).end_offset;
                    out_src = self.recover_from_hole(start_offset, position_increment);
                    self.output_nodes.get(out_src).end_offset = prev_end_offset;
                }
            }
            let out = self.output_nodes.get(out_src);
            if out.start_offset == -1 || start_offset > out.start_offset {
                // "shrink wrap" the offsets so the original tokens (with the
                // most restrictive offsets) win
                out.start_offset = start_offset.max(out.start_offset);
            }
        }

        // buffer this token
        let src_output_node = {
            let src = self.input_nodes.get(input_from);
            src.tokens.push(tok);
            src.max_to_node = src.max_to_node.max(input_to);
            src.min_to_node = src.min_to_node.min(input_to);
            src.output_node
        };

        let dest_output_node = {
            let dest = self.input_nodes.get(input_to);
            if dest.node == -1 {
                // the first token arriving to this input position
                dest.node = input_to;
            }
            dest.output_node
        };

        // output nodes are always numbered sequentially
        let output_end_node = src_output_node + 1;
        let dest_output_node = if output_end_node > dest_output_node {
            if dest_output_node != -1 {
                remove_element(&mut self.output_nodes.get(dest_output_node).input_nodes, input_to);
            }
            self.output_nodes.get(output_end_node).input_nodes.push(input_to);
            self.input_nodes.get(input_to).output_node = output_end_node;
            output_end_node
        } else {
            dest_output_node
        };

        let out_dest = self.output_nodes.get(dest_output_node);
        // "shrink wrap" the offsets so the original tokens win
        if out_dest.end_offset == -1 || end_offset < out_dest.end_offset {
            out_dest.end_offset = end_offset;
        }
    }

    /// The "from" node of this token was never a "to" node: a hole was
    /// just crossed. The output node id is forcefully jumped. Returns the
    /// output node the source maps to.
    fn recover_from_hole(&mut self, start_offset: i64, posinc: i64) -> i64 {
        let input_from = self.input_from;
        self.input_nodes.get(input_from).node = input_from;
        let previous_input_from = input_from - posinc;
        let out_index = if previous_input_from >= 0 {
            let offset_src_min_to = self.input_nodes.get(previous_input_from).min_to_node;
            if offset_src_min_to < input_from {
                // a possible path to this node: one position after it, no
                // larger gap (or the node could get disconnected)
                self.input_nodes.get(offset_src_min_to).output_node + 1
            } else {
                // nothing known about how the node was connected: the end
                self.output_nodes.max_pos()
            }
        } else {
            // the first token of the stream is after a hole
            self.output_nodes.max_pos() + 1
        };
        self.input_nodes.get(input_from).output_node = out_index;
        let out_src = self.output_nodes.get(out_index);
        // the output node may have other inputs
        if out_src.node == -1 {
            out_src.node = out_index;
            out_src.start_offset = start_offset;
        } else {
            out_src.start_offset = start_offset.max(out_src.start_offset);
        }
        out_src.input_nodes.push(input_from);
        out_index
    }
}

/// new FlattenGraphFilter(input). end() reports the input's final offset
/// and final position increment.
pub fn flatten_graph_filter(input: Analyzed) -> Analyzed {
    let mut f = Flatten::new();
    let mut tokens = Vec::with_capacity(input.tokens.len());
    let mut it = input.tokens.into_iter();
    loop {
        if let Some(t) = f.release_buffered_token() {
            tokens.push(t);
            continue;
        }
        if f.done {
            break;
        }
        match it.next() {
            Some(t) => f.add(t),
            // input.end() is read here; release the buffered tokens now
            None => f.done = true,
        }
    }
    Analyzed { tokens, final_offset: input.final_offset, final_position_increment: input.final_position_increment, exhausted: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::simple_analyze;
    use crate::standard::TokenType;

    /// TestFlattenGraphFilter.token(term, posInc, posLength, startOffset, endOffset)
    fn token(term: &str, inc: u32, len: u32, start: usize, end: usize) -> Token {
        Token {
            term: term.into(),
            start_offset: start,
            end_offset: end,
            position_increment: inc,
            position_length: len,
            token_type: TokenType::Word,
            keyword: false,
            payload: None,
            morph: None,
        }
    }

    /// CannedTokenStream(finalPosInc 0, finalOffset, tokens) through the filter
    fn flatten(final_offset: usize, tokens: Vec<Token>) -> Analyzed {
        flatten_graph_filter(Analyzed { tokens, final_offset, final_position_increment: 0, exhausted: None })
    }

    fn check(
        a: &Analyzed,
        terms: &[&str],
        starts: &[usize],
        ends: &[usize],
        incs: &[u32],
        lens: &[u32],
        final_offset: usize,
    ) {
        let got: Vec<&str> = a.tokens.iter().map(|t| t.term.as_str()).collect();
        assert_eq!(got, terms);
        let got: Vec<usize> = a.tokens.iter().map(|t| t.start_offset).collect();
        assert_eq!(got, starts, "start offsets");
        let got: Vec<usize> = a.tokens.iter().map(|t| t.end_offset).collect();
        assert_eq!(got, ends, "end offsets");
        let got: Vec<u32> = a.tokens.iter().map(|t| t.position_increment).collect();
        assert_eq!(got, incs, "position increments");
        let got: Vec<u32> = a.tokens.iter().map(|t| t.position_length).collect();
        assert_eq!(got, lens, "position lengths");
        assert_eq!(a.final_offset, final_offset, "final offset");
    }

    #[test]
    fn simple_mock() {
        let a = flatten_graph_filter(simple_analyze("wtf happened"));
        check(&a, &["wtf", "happened"], &[0, 4], &[3, 12], &[1, 1], &[1, 1], 12);
    }

    #[test]
    fn already_flatten() {
        let a = flatten(
            12,
            vec![
                token("wtf", 1, 1, 0, 3),
                token("what", 0, 1, 0, 3),
                token("wow", 0, 1, 0, 3),
                token("the", 1, 1, 0, 3),
                token("that's", 0, 1, 0, 3),
                token("fudge", 1, 1, 0, 3),
                token("funny", 0, 1, 0, 3),
                token("happened", 1, 1, 4, 12),
            ],
        );
        check(
            &a,
            &["wtf", "what", "wow", "the", "that's", "fudge", "funny", "happened"],
            &[0, 0, 0, 0, 0, 0, 0, 4],
            &[3, 3, 3, 3, 3, 3, 3, 12],
            &[1, 0, 0, 1, 0, 1, 0, 1],
            &[1, 1, 1, 1, 1, 1, 1, 1],
            12,
        );
    }

    #[test]
    fn wtf1() {
        let a = flatten(
            12,
            vec![
                token("wtf", 1, 5, 0, 3),
                token("what", 0, 1, 0, 3),
                token("wow", 0, 3, 0, 3),
                token("the", 1, 1, 0, 3),
                token("fudge", 1, 3, 0, 3),
                token("that's", 1, 1, 0, 3),
                token("funny", 1, 1, 0, 3),
                token("happened", 1, 1, 4, 12),
            ],
        );
        check(
            &a,
            &["wtf", "what", "wow", "the", "that's", "fudge", "funny", "happened"],
            &[0, 0, 0, 0, 0, 0, 0, 4],
            &[3, 3, 3, 3, 3, 3, 3, 12],
            &[1, 0, 0, 1, 0, 1, 0, 1],
            &[3, 1, 1, 1, 1, 1, 1, 1],
            12,
        );
    }

    #[test]
    fn wtf2() {
        let a = flatten(
            12,
            vec![
                token("what", 1, 1, 0, 3),
                token("wow", 0, 3, 0, 3),
                token("wtf", 0, 5, 0, 3),
                token("the", 1, 1, 0, 3),
                token("fudge", 1, 3, 0, 3),
                token("that's", 1, 1, 0, 3),
                token("funny", 1, 1, 0, 3),
                token("happened", 1, 1, 4, 12),
            ],
        );
        check(
            &a,
            &["what", "wow", "wtf", "the", "that's", "fudge", "funny", "happened"],
            &[0, 0, 0, 0, 0, 0, 0, 4],
            &[3, 3, 3, 3, 3, 3, 3, 12],
            &[1, 0, 0, 1, 0, 1, 0, 1],
            &[1, 1, 3, 1, 1, 1, 1, 1],
            12,
        );
    }

    #[test]
    fn non_greedy_synonyms() {
        let a = flatten(
            20,
            vec![
                token("wizard", 1, 1, 0, 6),
                token("wizard_of_oz", 0, 3, 0, 12),
                token("of", 1, 1, 7, 9),
                token("oz", 1, 1, 10, 12),
                token("oz_screams", 0, 2, 10, 20),
                token("screams", 1, 1, 13, 20),
            ],
        );
        check(
            &a,
            &["wizard", "wizard_of_oz", "of", "oz", "oz_screams", "screams"],
            &[0, 0, 7, 10, 10, 13],
            &[6, 12, 9, 12, 20, 20],
            &[1, 0, 1, 1, 0, 1],
            &[1, 3, 1, 1, 2, 1],
            20,
        );
    }

    #[test]
    fn non_graph() {
        let a = flatten(
            22,
            vec![
                token("hello", 1, 1, 0, 5),
                token("pseudo", 1, 1, 6, 12),
                token("world", 1, 1, 13, 18),
                token("fun", 1, 1, 19, 22),
            ],
        );
        check(
            &a,
            &["hello", "pseudo", "world", "fun"],
            &[0, 6, 13, 19],
            &[5, 12, 18, 22],
            &[1, 1, 1, 1],
            &[1, 1, 1, 1],
            22,
        );
    }

    #[test]
    fn simple_hole() {
        let a = flatten(13, vec![token("hello", 1, 1, 0, 5), token("hole", 2, 1, 6, 10), token("fun", 1, 1, 11, 13)]);
        check(&a, &["hello", "hole", "fun"], &[0, 6, 11], &[5, 10, 13], &[1, 2, 1], &[1, 1, 1], 13);
    }

    #[test]
    fn hole_under_syn() {
        // wizard of oz -> woz, then "of" becomes a hole
        let a = flatten(12, vec![token("wizard", 1, 1, 0, 6), token("woz", 0, 3, 0, 12), token("oz", 2, 1, 10, 12)]);
        check(&a, &["wizard", "woz", "oz"], &[0, 0, 10], &[6, 12, 12], &[1, 0, 2], &[1, 3, 1], 12);
    }

    #[test]
    fn strangely_numbered_nodes() {
        // uses only nodes 0, 2, 3: 1 is never used (it is not a hole)
        let a = flatten(27, vec![token("dog", 1, 3, 0, 5), token("puppy", 0, 3, 0, 5), token("flies", 3, 1, 6, 11)]);
        check(&a, &["dog", "puppy", "flies"], &[0, 0, 6], &[5, 5, 11], &[1, 0, 1], &[1, 1, 1], 27);
    }

    #[test]
    fn two_long_parallel_paths() {
        let a = flatten(
            11,
            vec![
                token("a", 1, 1, 0, 1),
                token("b", 0, 2, 0, 1),
                token("a", 1, 2, 2, 3),
                token("b", 1, 2, 2, 3),
                token("a", 1, 2, 4, 5),
                token("b", 1, 2, 4, 5),
                token("a", 1, 2, 6, 7),
                token("b", 1, 2, 6, 7),
                token("a", 1, 2, 8, 9),
                token("b", 1, 2, 8, 9),
                token("a", 1, 2, 10, 11),
                token("b", 1, 2, 10, 11),
            ],
        );
        check(
            &a,
            &["a", "b", "a", "b", "a", "b", "a", "b", "a", "b", "a", "b"],
            &[0, 0, 2, 2, 4, 4, 6, 6, 8, 8, 10, 10],
            &[1, 1, 3, 3, 5, 5, 7, 7, 9, 9, 11, 11],
            &[1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0],
            &[1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
            11,
        );
    }

    #[test]
    fn alt_path_first_step_hole() {
        let a = flatten(3, vec![token("abc", 1, 3, 0, 3), token("b", 1, 1, 1, 2), token("c", 1, 1, 2, 3)]);
        check(&a, &["abc", "b", "c"], &[0, 1, 2], &[3, 2, 3], &[1, 1, 1], &[3, 1, 1], 3);
    }

    #[test]
    fn alt_path_last_step_hole() {
        let a = flatten(
            4,
            vec![token("abc", 1, 3, 0, 3), token("a", 0, 1, 0, 1), token("b", 1, 1, 1, 2), token("d", 2, 1, 3, 4)],
        );
        check(&a, &["abc", "a", "b", "d"], &[0, 0, 1, 3], &[1, 1, 2, 4], &[1, 0, 1, 2], &[3, 1, 1, 1], 4);
    }

    #[test]
    fn long_hole() {
        let a = flatten(28, vec![token("hello", 1, 1, 0, 5), token("hole", 5, 1, 20, 24), token("fun", 1, 1, 25, 28)]);
        check(&a, &["hello", "hole", "fun"], &[0, 20, 25], &[5, 24, 28], &[1, 2, 1], &[1, 1, 1], 28);
    }

    #[test]
    fn alt_path_last_step_long_hole() {
        let a = flatten(4, vec![token("abc", 1, 3, 0, 3), token("a", 0, 1, 0, 1), token("d", 3, 1, 3, 4)]);
        check(&a, &["abc", "a", "d"], &[0, 0, 3], &[1, 1, 4], &[1, 0, 2], &[2, 1, 1], 4);
    }

    #[test]
    fn alt_path_last_step_hole_without_end_token() {
        // LUCENE-8723
        let a = flatten(2, vec![token("abc", 1, 3, 0, 3), token("a", 0, 1, 0, 1), token("b", 1, 1, 1, 2)]);
        check(&a, &["abc", "a", "b"], &[0, 0, 1], &[1, 1, 2], &[1, 0, 1], &[1, 1, 1], 2);
    }

    #[test]
    fn alt_path_last_step_hole_followed_by_hole() {
        let a = flatten(5, vec![token("abc", 1, 3, 0, 3), token("b", 1, 1, 1, 2), token("e", 3, 1, 4, 5)]);
        check(&a, &["abc", "b", "e"], &[0, 1, 4], &[3, 2, 5], &[1, 1, 2], &[1, 1, 1], 5);
    }

    #[test]
    fn shingled_gap() {
        let a = flatten(
            5,
            vec![
                token("abc", 1, 3, 0, 3),
                token("a", 0, 1, 0, 1),
                token("b", 1, 1, 1, 2),
                token("cde", 1, 3, 2, 5),
                token("d", 1, 1, 3, 4),
                token("e", 1, 1, 4, 5),
            ],
        );
        check(
            &a,
            &["abc", "a", "d", "b", "cde", "e"],
            &[0, 0, 3, 3, 4, 4],
            &[1, 1, 3, 3, 5, 5],
            &[1, 0, 1, 0, 1, 0],
            &[1, 1, 1, 1, 1, 1],
            5,
        );
    }

    #[test]
    fn shingled_gap_with_holes() {
        let a = flatten(
            5,
            vec![
                token("abc", 1, 3, 0, 3),
                token("b", 1, 1, 1, 2),
                token("cde", 1, 3, 2, 5),
                token("d", 1, 1, 3, 4),
                token("e", 1, 1, 4, 5),
            ],
        );
        check(
            &a,
            &["abc", "d", "b", "cde", "e"],
            &[0, 3, 3, 4, 4],
            &[3, 3, 3, 5, 5],
            &[1, 1, 0, 1, 0],
            &[1, 1, 1, 1, 1],
            5,
        );
    }

    #[test]
    fn first_token_hole() {
        let a = flatten(9, vec![token("start", 2, 1, 0, 5)]);
        check(&a, &["start"], &[0], &[5], &[2], &[1], 9);
    }

    #[test]
    fn shingle_from_gap() {
        let a = flatten(
            9,
            vec![
                token("a", 1, 1, 4, 8),
                token("abc", 0, 3, 4, 7),
                token("cd", 2, 2, 6, 8),
                token("d", 1, 1, 7, 8),
                token("e", 1, 1, 8, 9),
            ],
        );
        check(
            &a,
            &["a", "abc", "d", "cd", "e"],
            &[4, 4, 7, 7, 8],
            &[7, 7, 8, 8, 9],
            &[1, 0, 1, 1, 1],
            &[1, 1, 2, 1, 1],
            9,
        );
    }

    #[test]
    fn shingled_gap_alt_path() {
        let a = flatten(4, vec![token("abc", 1, 3, 0, 3), token("abcd", 0, 4, 0, 4), token("cd", 2, 2, 2, 4)]);
        check(&a, &["abc", "abcd", "cd"], &[0, 0, 2], &[3, 4, 4], &[1, 0, 1], &[1, 2, 1], 4);
    }

    #[test]
    fn heavily_connected_graph_with_gap() {
        let a = flatten(
            7,
            vec![
                token("a", 1, 1, 0, 1),
                token("ab", 0, 2, 0, 2),
                token("abcdef", 0, 6, 0, 6),
                token("abcd", 0, 4, 0, 4),
                token("bcdef", 1, 5, 1, 7),
                token("def", 2, 3, 4, 7),
                token("e", 1, 1, 5, 6),
                token("f", 1, 1, 6, 7),
            ],
        );
        check(
            &a,
            &["a", "ab", "abcdef", "abcd", "bcdef", "e", "def", "f"],
            &[0, 0, 0, 0, 5, 5, 6, 6],
            &[1, 1, 7, 1, 7, 6, 7, 7],
            &[1, 0, 0, 0, 1, 0, 1, 0],
            &[1, 1, 3, 1, 2, 1, 1, 1],
            7,
        );
    }

    #[test]
    fn shingle_with_large_leading_gap() {
        let a = flatten(6, vec![token("abcde", 1, 5, 0, 5), token("ef", 4, 2, 4, 6), token("f", 1, 1, 5, 6)]);
        check(&a, &["abcde", "f", "ef"], &[0, 5, 5], &[5, 6, 6], &[1, 1, 0], &[1, 1, 1], 6);
    }

    #[test]
    fn keeps_other_attributes() {
        // a released token keeps its term, type and keyword flag (captured state)
        let mut t = token("woz", 0, 3, 0, 12);
        t.token_type = TokenType::Synonym;
        t.keyword = true;
        let a = flatten(12, vec![token("wizard", 1, 1, 0, 6), t, token("oz", 2, 1, 10, 12)]);
        assert_eq!(a.tokens[1].token_type, TokenType::Synonym);
        assert!(a.tokens[1].keyword);
        assert!(!a.tokens[0].keyword);
    }
}
