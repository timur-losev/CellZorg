// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/util/graph/GraphTokenStreamFiniteStrings.java
//   lucene/core/src/java/org/apache/lucene/util/automaton/FiniteStringsIterator.java
//   lucene/core/src/java/org/apache/lucene/util/automaton/Operations.java (removeDeadStates)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// A token graph (a stream whose tokens span positions, as synonym filters
// make it) as the automaton GraphTokenStreamFiniteStrings builds: a state
// per position, a transition per token, labelled with the token's index in
// the stream. Its side paths, the tokens leaving a state, its paths between
// two states and its articulation points are what the query builders read.
//
// JVM artifacts replaced: the automaton is kept as per-state transition
// lists sorted by label (what Automaton.finish leaves; ranges of labels it
// merges into one transition lead to one state and are walked label by
// label, as FiniteStringsIterator walks them). Determinizing it changes
// nothing (each label is on one transition) but its state numbers, which
// are not observable; removeDeadStates is kept: a transition into a state
// from which the accept state cannot be reached is dropped.

use crate::standard::Token;

/// GraphTokenStreamFiniteStrings.MAX_RECURSION_LEVEL
const MAX_RECURSION_LEVEL: usize = 1000;

/// GraphTokenStreamFiniteStrings
#[derive(Debug, Clone)]
pub struct TokenGraph {
    /// the stream's tokens as the paths give them: position length 1, and a
    /// stacked token with the increment of the token it is stacked on
    tokens: Vec<Token>,
    /// per state: (label = token index, destination), ascending labels
    transitions: Vec<Vec<(usize, usize)>>,
    /// the accept state (none for an empty stream)
    accept: Option<usize>,
}

impl TokenGraph {
    /// build: the automaton of a token stream, or the
    /// IllegalStateException's message for a first token with an increment
    /// below 1.
    pub fn new(stream: &[Token]) -> Result<TokenGraph, String> {
        let mut tokens = Vec::with_capacity(stream.len());
        let mut edges: Vec<(usize, usize, usize)> = Vec::new();
        let mut pos: i64 = -1;
        let mut prev_incr: u32 = 1;
        let mut state: i64 = -1;
        let mut gap: i64 = 0;
        for (id, t) in stream.iter().enumerate() {
            let current_incr = t.position_increment;
            if pos == -1 && current_incr < 1 {
                return Err("Malformed TokenStream, start token can't have increment less than 1".into());
            }
            if current_incr == 0 {
                if gap > 0 {
                    pos -= gap;
                }
            } else {
                pos += 1;
                gap = i64::from(current_incr) - 1;
            }
            let end_pos = pos + i64::from(t.position_length) + gap;
            state = state.max(end_pos);
            edges.push((pos as usize, end_pos as usize, id));
            pos += gap;
            let mut linear = t.clone();
            linear.position_length = 1;
            if current_incr == 0 {
                linear.position_increment = prev_incr;
            }
            if current_incr > 0 {
                prev_incr = current_incr;
            }
            tokens.push(linear);
        }
        let num_states = (state + 1) as usize;
        let accept = (state >= 0).then_some(state as usize);
        // removeDeadStates: the states reachable from 0 that reach accept
        let mut forward = vec![Vec::new(); num_states];
        let mut backward = vec![Vec::new(); num_states];
        for &(from, to, id) in &edges {
            forward[from].push((id, to));
            backward[to].push(from);
        }
        let reachable = mark(num_states, 0, |s| forward[s].iter().map(|&(_, to)| to).collect());
        let live = match accept {
            Some(a) => mark(num_states, a, |s| backward[s].clone()),
            None => vec![false; num_states],
        };
        let transitions = forward
            .into_iter()
            .enumerate()
            .map(|(s, mut out)| {
                if !(reachable[s] && live[s]) {
                    return Vec::new();
                }
                out.retain(|&(_, to)| reachable[to] && live[to]);
                out.sort_unstable();
                out
            })
            .collect();
        Ok(TokenGraph { tokens, transitions, accept })
    }

    fn out(&self, state: usize) -> &[(usize, usize)] {
        self.transitions.get(state).map_or(&[], Vec::as_slice)
    }

    /// hasSidePath: whether the tokens leaving a state end at different
    /// states (eg: new york, ny).
    pub fn has_side_path(&self, state: usize) -> bool {
        let out = self.out(state);
        out.len() > 1 && out.iter().any(|&(_, to)| to != out[0].1)
    }

    /// getTerms(state): the tokens leaving a state, in stream order.
    pub fn terms(&self, state: usize) -> Vec<&Token> {
        self.out(state).iter().map(|&(id, _)| &self.tokens[id]).collect()
    }

    /// getFiniteStrings(start, end): the tokens of every path from `start`
    /// to `end` (None: to the accept state), in FiniteStringsIterator's
    /// order (depth first, labels ascending).
    pub fn finite_strings(&self, start: usize, end: Option<usize>) -> Result<Vec<Vec<Token>>, String> {
        let mut paths = Vec::new();
        if self.out(start).is_empty() {
            return Ok(paths);
        }
        let mut on_path = vec![false; self.transitions.len()];
        on_path[start] = true;
        let mut labels: Vec<usize> = Vec::new();
        self.walk(start, end, &mut on_path, &mut labels, &mut paths)?;
        Ok(paths)
    }

    fn walk(
        &self,
        state: usize,
        end: Option<usize>,
        on_path: &mut [bool],
        labels: &mut Vec<usize>,
        paths: &mut Vec<Vec<Token>>,
    ) -> Result<(), String> {
        for &(id, to) in self.out(state) {
            labels.push(id);
            if !self.out(to).is_empty() && Some(to) != end {
                if on_path[to] {
                    return Err("automaton has cycles".into());
                }
                on_path[to] = true;
                self.walk(to, end, on_path, labels, paths)?;
                on_path[to] = false;
            } else if Some(to) == end || Some(to) == self.accept {
                paths.push(labels.iter().map(|&i| self.tokens[i].clone()).collect());
            }
            labels.pop();
        }
        Ok(())
    }

    /// articulationPoints: the cut vertices of the undirected graph, found
    /// depth first from state 0, in reverse order of discovery; the
    /// IllegalArgumentException's message past the recursion limit.
    pub fn articulation_points(&self) -> Result<Vec<usize>, String> {
        let n = self.transitions.len();
        if n == 0 {
            return Ok(Vec::new());
        }
        // the undirected automaton: each transition both ways, a state's
        // transitions sorted by label (the reverse one carries the
        // forward one's label)
        let mut undirected: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n];
        for (s, out) in self.transitions.iter().enumerate() {
            for &(id, to) in out {
                undirected[s].push((id, to));
                undirected[to].push((id, s));
            }
        }
        for edges in &mut undirected {
            edges.sort_unstable();
        }
        let mut dfs = Articulation {
            graph: &undirected,
            visited: vec![false; n],
            depth: vec![0; n],
            low: vec![0; n],
            parent: vec![None; n],
            points: Vec::new(),
        };
        dfs.recurse(0, 0)?;
        dfs.points.reverse();
        Ok(dfs.points)
    }
}

/// The states a walk from `from` reaches along `next`.
fn mark(n: usize, from: usize, next: impl Fn(usize) -> Vec<usize>) -> Vec<bool> {
    let mut seen = vec![false; n];
    let mut stack = vec![from];
    seen[from] = true;
    while let Some(s) = stack.pop() {
        for t in next(s) {
            if !seen[t] {
                seen[t] = true;
                stack.push(t);
            }
        }
    }
    seen
}

struct Articulation<'a> {
    graph: &'a [Vec<(usize, usize)>],
    visited: Vec<bool>,
    depth: Vec<usize>,
    low: Vec<usize>,
    parent: Vec<Option<usize>>,
    points: Vec<usize>,
}

impl Articulation<'_> {
    /// articulationPointsRecurse
    fn recurse(&mut self, state: usize, d: usize) -> Result<(), String> {
        self.visited[state] = true;
        self.depth[state] = d;
        self.low[state] = d;
        let mut child_count = 0;
        let mut is_articulation = false;
        for &(_, dest) in self.graph[state].iter() {
            if !self.visited[dest] {
                self.parent[dest] = Some(state);
                if d < MAX_RECURSION_LEVEL {
                    self.recurse(dest, d + 1)?;
                } else {
                    return Err("Exceeded maximum recursion level during graph analysis".into());
                }
                child_count += 1;
                if self.low[dest] >= self.depth[state] {
                    is_articulation = true;
                }
                self.low[state] = self.low[state].min(self.low[dest]);
            } else if Some(dest) != self.parent[state] {
                self.low[state] = self.low[state].min(self.depth[dest]);
            }
        }
        let root = self.parent[state].is_none();
        if (!root && is_articulation) || (root && child_count > 1) {
            self.points.push(state);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standard::TokenType;

    fn t(term: &str, inc: u32, len: u32) -> Token {
        Token {
            term: term.into(),
            start_offset: 0,
            end_offset: 0,
            position_increment: inc,
            position_length: len,
            token_type: TokenType::Word,
            keyword: false,
            payload: None,
            morph: None,
        }
    }

    fn terms(paths: &[Vec<Token>]) -> Vec<Vec<&str>> {
        paths.iter().map(|p| p.iter().map(|t| t.term.as_str()).collect()).collect()
    }

    #[test]
    fn side_paths_between_articulation_points() {
        // "i love ny" with ny => new york: ny (0-2) beside new (1) york (1)
        let g = TokenGraph::new(&[
            t("i", 1, 1),
            t("love", 1, 1),
            t("ny", 1, 2),
            t("new", 0, 1),
            t("york", 1, 1),
            t("city", 1, 1),
        ])
        .unwrap();
        assert_eq!(g.articulation_points().unwrap(), vec![1, 2, 4]);
        assert!(!g.has_side_path(1));
        assert!(g.has_side_path(2));
        assert_eq!(terms(&g.finite_strings(2, Some(4)).unwrap()), vec![vec!["ny"], vec!["new", "york"]]);
        // a stacked token takes the increment of the token it is stacked on
        let paths = g.finite_strings(2, Some(4)).unwrap();
        assert_eq!((paths[1][0].position_increment, paths[1][0].position_length), (1, 1));
        assert_eq!(terms(&g.finite_strings(0, None).unwrap()).len(), 2);
        assert_eq!(g.terms(4).iter().map(|t| t.term.as_str()).collect::<Vec<_>>(), vec!["city"]);
    }

    #[test]
    fn stacked_synonyms_are_one_position() {
        let g = TokenGraph::new(&[t("a", 1, 1), t("b", 0, 1), t("c", 1, 1)]).unwrap();
        assert_eq!(g.articulation_points().unwrap(), vec![1]);
        assert!(!g.has_side_path(0));
        assert_eq!(g.terms(0).iter().map(|t| t.term.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
        assert!(TokenGraph::new(&[t("a", 0, 1)]).is_err());
    }
}
