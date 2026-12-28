// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/miscellaneous/ConditionalTokenFilter.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// ConditionalTokenFilter: the tokens a condition selects run through a
// wrapped filter chain, the others pass by it. Lucene builds the wrapped
// chain once over a OneTimeWrapper that hands it the selected tokens one
// run at a time (a run: consecutive selected tokens), resetting the chain
// before each run and ending it after. So each run is a stream of its own:
//
// - the run's first token, when its position increment is 0, enters the
//   chain with an increment of 1, and the chain's first token leaves with
//   one less (adjustPosition);
// - the chain's end() of a run that a token not selected follows reports
//   the offset of that token's end and the position increment the chain
//   adds (OneTimeWrapper.end() clears the attributes first); that token
//   then takes the chain's end increment on top of its own, less the 1
//   added to the run's first token when the chain dropped it;
// - a run that ends the stream ends with the stream's end offset, and the
//   filter's end() is then the chain's end(): the chain's increment
//   replaces the stream's own.
//
// JVM artifact: the captured and restored attribute states. Here a run is
// handed to the chain as its own Analyzed.
//
// The timing of the pulls is not reproduced: the OneTimeWrapper learns that
// a run is over by reading the token after it, and a condition that looks
// at state the reading changes (Elasticsearch's multiplexer selects by a
// counter the reading advances) sees that state as it is when the chain
// reads ahead. This port runs a run's chain once the run is known, which is
// the same for a chain that emits all its tokens for a token before it
// reads the next one (TokenFilter::reads_ahead is false for it).

use crate::standard::{Analyzed, Token};

/// The stream with the tokens `selected` marks run through `chain`, run by
/// run; and which of the tokens out of it came out of the chain.
pub fn conditional_filter(
    input: Analyzed,
    selected: &[bool],
    mut chain: impl FnMut(Analyzed) -> Analyzed,
) -> (Analyzed, Vec<bool>) {
    assert_eq!(selected.len(), input.tokens.len(), "a selection for each token");
    let count = input.tokens.len();
    let mut tokens: Vec<Option<Token>> = input.tokens.into_iter().map(Some).collect();
    let mut out = Vec::with_capacity(count);
    let mut delegated = Vec::with_capacity(count);
    let mut end = (input.final_offset, input.final_position_increment);
    let mut i = 0;
    while i < count {
        if !selected[i] {
            out.push(tokens[i].take().expect("each token is read once"));
            delegated.push(false);
            i += 1;
            continue;
        }
        let mut j = i;
        while j < count && selected[j] {
            j += 1;
        }
        let mut run: Vec<Token> = tokens[i..j].iter_mut().map(|t| t.take().expect("each token is read once")).collect();
        // OneTimeWrapper, PREBUFFERING: the first token at an increment of
        // at least 1
        let mut adjust = false;
        if run[0].position_increment == 0 {
            adjust = true;
            run[0].position_increment = 1;
        }
        let exhausted = j == count;
        // OneTimeWrapper.end(): the attributes cleared (an increment of 0),
        // the offset of the token after the run, or the stream's end
        let end_offset = if exhausted {
            input.final_offset
        } else {
            tokens[j].as_ref().expect("the token after the run").end_offset
        };
        let result = chain(Analyzed { tokens: run, final_offset: end_offset, final_position_increment: 0, exhausted: None });
        for mut t in result.tokens {
            if adjust {
                t.position_increment = t.position_increment.saturating_sub(1);
                adjust = false;
            }
            out.push(t);
            delegated.push(true);
        }
        if exhausted {
            // end(): the stream's end, then the chain's (lastTokenFiltered)
            end = (result.final_offset, result.final_position_increment);
        } else {
            // endDelegating: the buffered token after the run
            let next = tokens[j].as_mut().expect("the token after the run");
            next.position_increment += result.final_position_increment;
            if adjust {
                next.position_increment = next.position_increment.saturating_sub(1);
            }
        }
        i = j;
    }
    (Analyzed { tokens: out, final_offset: end.0, final_position_increment: end.1, exhausted: None }, delegated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filters::filtering;
    use crate::standard::TokenType;

    fn token(term: &str, start: usize, increment: u32) -> Token {
        Token {
            term: term.into(),
            start_offset: start,
            end_offset: start + term.len(),
            position_increment: increment,
            position_length: 1,
            token_type: TokenType::Alphanum,
            keyword: false,
            payload: None,
            morph: None,
        }
    }

    fn stream(terms: &[&str]) -> Analyzed {
        let mut start = 0;
        let tokens = terms
            .iter()
            .map(|t| {
                let tok = token(t, start, 1);
                start += t.len() + 1;
                tok
            })
            .collect();
        Analyzed { tokens, final_offset: start.saturating_sub(1), final_position_increment: 0, exhausted: None }
    }

    fn upper(input: Analyzed) -> Analyzed {
        let tokens = input.tokens.into_iter().map(|t| Token { term: t.term.to_uppercase(), ..t }).collect();
        Analyzed { tokens, ..input }
    }

    fn terms(a: &Analyzed) -> Vec<(String, u32)> {
        a.tokens.iter().map(|t| (t.term.clone(), t.position_increment)).collect()
    }

    // TestConditionalTokenFilter.testSimple: the tokens that are not "jump"
    // upper-cased
    #[test]
    fn filters_the_selected_tokens() {
        let input = stream(&["alice", "jumps", "over", "the", "fox"]);
        let selected: Vec<bool> = input.tokens.iter().map(|t| t.term != "jumps").collect();
        let (out, delegated) = conditional_filter(input, &selected, upper);
        assert_eq!(
            terms(&out),
            [("ALICE", 1), ("jumps", 1), ("OVER", 1), ("THE", 1), ("FOX", 1)].map(|(t, i)| (t.to_string(), i))
        );
        assert_eq!(delegated, [true, false, true, true, true]);
    }

    // a dropped token's position carries to the token after its run; a run
    // that ends the stream ends with the chain's increment
    #[test]
    fn carries_the_positions_a_chain_drops() {
        let input = stream(&["a", "the", "b", "the"]);
        let selected = [false, true, false, true];
        let drop_the = |a: Analyzed| filtering(a, |t| t.term != "the");
        let (out, _) = conditional_filter(input, &selected, drop_the);
        assert_eq!(terms(&out), [("a".to_string(), 1), ("b".to_string(), 2)]);
        assert_eq!(out.final_position_increment, 1);
        assert_eq!(out.final_offset, 11);
    }

    // a run starting at an increment of 0 enters at 1 and leaves at 0; when
    // the chain drops it, the token after it does not keep the added 1
    #[test]
    fn adjusts_a_stacked_first_token() {
        let mut input = stream(&["a", "b", "c"]);
        input.tokens[1].position_increment = 0;
        let (out, _) = conditional_filter(input.clone(), &[false, true, false], |a| {
            assert_eq!(a.tokens[0].position_increment, 1);
            a
        });
        assert_eq!(terms(&out), [("a", 1), ("b", 0), ("c", 1)].map(|(t, i)| (t.to_string(), i)));
        let (out, _) = conditional_filter(input, &[false, true, false], |a| filtering(a, |_| false));
        assert_eq!(terms(&out), [("a".to_string(), 1), ("c".to_string(), 1)]);
    }

    // a stream whose last token is not selected keeps its own end
    #[test]
    fn keeps_the_end_of_an_unselected_last_token() {
        let mut input = stream(&["a", "b"]);
        input.final_position_increment = 3;
        let (out, _) = conditional_filter(input.clone(), &[true, false], upper);
        assert_eq!(out.final_position_increment, 3);
        let (out, _) = conditional_filter(input, &[false, true], upper);
        assert_eq!(out.final_position_increment, 0);
    }
}
