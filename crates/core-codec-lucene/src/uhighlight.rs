// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources, under lucene/highlighter/src/java/org/apache/lucene/search/uhighlight/:
//   FieldHighlighter.java (highlightFieldForDoc, getSummaryPassagesNoHighlight,
//     highlightOffsetsEnums, maybeAddPassage), Passage.java,
//   PassageScorer.java, OffsetsEnum.java (OfMatchesIteratorWithSubs,
//     OfMatchesIterator, CachedOE, compareTo), AnalysisOffsetStrategy.java
//     (MultiValueTokenStream: the values of a multi-valued field as one
//     token stream), UnifiedHighlighter.java (MULTIVAL_SEP_CHAR, the default
//     passage sort); lucene/highlighter/src/java/org/apache/lucene/search/
//   highlight/SimpleHTMLEncoder.java
//
// The passages of one field value: the matches' offsets (from
// `matches.rs`) grouped into the passages a break iterator cuts around
// them, each scored as a miniature document (BM25-like, PassageScorer),
// the best `max_passages` kept and sorted by start offset. Offsets and
// lengths are UTF-16 code units, as Java's.
//
// JVM artifacts not carried over: Passage's growable parallel arrays and
// its reset-and-reuse (a passage is a value here); the
// java.util.PriorityQueue of passages, whose comparator (score, then
// start offset) is a total order over the passages of one value, so a
// sorted pick reproduces it.

use std::cmp::Ordering;

use crate::break_iterator::{BreakIterator, DONE};
use crate::matches::Match;

/// UnifiedHighlighter.MULTIVAL_SEP_CHAR: joins the values of a field.
pub const MULTIVAL_SEP_CHAR: u16 = 0;

/// One match as the passages see it (OffsetsEnum at a position).
#[derive(Clone, Debug, PartialEq)]
pub struct OffsetMatch {
    pub start_offset: i32,
    pub end_offset: i32,
    pub term: Vec<u8>,
    pub freq: i32,
}

/// Passage
#[derive(Clone, Debug, PartialEq)]
pub struct Passage {
    pub start_offset: i32,
    pub end_offset: i32,
    pub score: f32,
    /// (start, end, term, term freq in doc) of each match, in order
    pub matches: Vec<OffsetMatch>,
}

impl Default for Passage {
    fn default() -> Self {
        Passage { start_offset: -1, end_offset: -1, score: 0.0, matches: Vec::new() }
    }
}

impl Passage {
    pub fn length(&self) -> i32 {
        self.end_offset - self.start_offset
    }
}

/// PassageScorer (k1 1.2, b 0.75, pivot 87: the defaults).
#[derive(Clone, Copy, Debug)]
pub struct PassageScorer {
    pub k1: f32,
    pub b: f32,
    pub pivot: f32,
}

impl Default for PassageScorer {
    fn default() -> Self {
        PassageScorer { k1: 1.2, b: 0.75, pivot: 87.0 }
    }
}

impl PassageScorer {
    /// weight: the term's idf, numDocs approximated from the content length
    pub fn weight(&self, content_length: i32, total_term_freq: i32) -> f32 {
        let num_docs = 1.0f32 + content_length as f32 / self.pivot;
        (self.k1 + 1.0) * (1.0f64 + (num_docs as f64 + 0.5) / (total_term_freq as f64 + 0.5)).ln() as f32
    }

    pub fn tf(&self, freq: i32, passage_len: i32) -> f32 {
        let norm = self.k1 * ((1.0 - self.b) + self.b * (passage_len as f32 / self.pivot));
        freq as f32 / (freq as f32 + norm)
    }

    pub fn norm(&self, passage_start: i32) -> f32 {
        1.0 + 1.0 / ((self.pivot + passage_start as f32) as f64).ln() as f32
    }

    /// score: over the passage's distinct terms (in first-seen order), tf
    /// in the passage times the weight of the term's freq in the doc, the
    /// sum times the passage start's norm
    pub fn score(&self, passage: &Passage, content_length: i32) -> f32 {
        let mut terms: Vec<(&[u8], i32, i32)> = Vec::new(); // (term, freq in passage, freq in doc)
        for m in &passage.matches {
            match terms.iter_mut().find(|(t, _, _)| *t == m.term.as_slice()) {
                Some(entry) => entry.1 += 1,
                None => terms.push((m.term.as_slice(), 1, m.freq)),
            }
        }
        let mut score = 0f64;
        for (_, in_passage, in_doc) in terms {
            score += (self.tf(in_passage, passage.length()) * self.weight(content_length, in_doc)) as f64;
        }
        score *= self.norm(passage.start_offset) as f64;
        score as f32
    }
}

/// OffsetsEnum.compareTo: start offset, end offset, then term.
fn offsets_cmp(a: &OffsetMatch, b: &OffsetMatch) -> Ordering {
    a.start_offset.cmp(&b.start_offset).then(a.end_offset.cmp(&b.end_offset)).then_with(|| a.term.cmp(&b.term))
}

/// OffsetsEnum.OfMatchesIteratorWithSubs over a field's matches, in the
/// order it hands them out (each with freq 1). The pending queue holds
/// the matches iterator (keyed by its current match) and cached leaf
/// sub-matches (CachedOE); a match with sub-matches is replaced by them
/// when the iterator moves onto it, or, if the iterator was overtaken by
/// cached entries, when it is the queue's head again.
pub fn offsets_of_matches(matches: &[Match]) -> Vec<OffsetMatch> {
    fn plain(m: &Match) -> OffsetMatch {
        OffsetMatch { start_offset: m.start_offset, end_offset: m.end_offset, term: m.term.clone(), freq: 1 }
    }
    fn cache_leaves(m: &Match, into: &mut Vec<OffsetMatch>) {
        match &m.sub_matches {
            Some(subs) => subs.iter().for_each(|s| cache_leaves(s, into)),
            None => into.push(plain(m)),
        }
    }
    let mut cached: Vec<OffsetMatch> = Vec::new();
    // the iterator's current match, while it is enqueued
    let mut iter: Option<usize> = None;
    let mut next_match = 0usize;
    let mut out = Vec::new();
    // nextWhenMatchesIterator: the iterator stands on matches[i]
    let settle = |i: usize, cached: &mut Vec<OffsetMatch>, next_match: &mut usize| -> Option<usize> {
        if matches[i].sub_matches.is_some() {
            cache_leaves(&matches[i], cached);
            let j = *next_match;
            *next_match += 1;
            (j < matches.len()).then_some(j)
        } else {
            Some(i)
        }
    };
    // the first nextPosition: the iterator moves onto its first match
    if !matches.is_empty() {
        next_match = 1;
        iter = settle(0, &mut cached, &mut next_match);
    }
    loop {
        let head_cached = cached.iter().enumerate().min_by(|a, b| offsets_cmp(a.1, b.1)).map(|(i, _)| i);
        let iter_is_head = match (iter, head_cached) {
            (Some(i), Some(c)) => offsets_cmp(&plain(&matches[i]), &cached[c]) == Ordering::Less,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => return out,
        };
        if iter_is_head {
            let i = iter.expect("the head");
            if matches[i].sub_matches.is_some() {
                // an unexpanded match at the head (after cached entries)
                iter = settle(i, &mut cached, &mut next_match);
                continue;
            }
            out.push(plain(&matches[i]));
            // poll and advance the iterator
            iter = if next_match < matches.len() {
                let j = next_match;
                next_match += 1;
                settle(j, &mut cached, &mut next_match)
            } else {
                None
            };
        } else {
            out.push(cached.remove(head_cached.expect("the head")));
        }
    }
}

/// The passage queue's order: score, then start offset (the least first).
fn passage_cmp(a: &Passage, b: &Passage) -> Ordering {
    if a.score < b.score {
        Ordering::Less
    } else if a.score > b.score {
        Ordering::Greater
    } else {
        a.start_offset.cmp(&b.start_offset)
    }
}

/// FieldHighlighter.highlightOffsetsEnums: the passages around the
/// matches (in offset order), the best `max_passages` kept, by start
/// offset. `bi` is set on the content. Err: a match without offsets.
pub fn highlight_offsets(
    bi: &mut dyn BreakIterator,
    offsets: &[OffsetMatch],
    scorer: &PassageScorer,
    max_passages: usize,
    field: &str,
) -> Result<Vec<Passage>, String> {
    let content_length = bi.text_len();
    if offsets.is_empty() {
        return Ok(Vec::new());
    }
    let mut queue: Vec<Passage> = Vec::new();
    let mut passage = Passage::default();
    let mut last_passage_end = 0;
    for off in offsets {
        let start = off.start_offset;
        if start == -1 {
            return Err(format!("field '{field}' was indexed without offsets, cannot highlight"));
        }
        let end = off.end_offset;
        if start < content_length && end > content_length {
            continue;
        }
        // See if this term should be part of a new passage.
        if start >= passage.end_offset {
            passage = maybe_add_passage(&mut queue, scorer, passage, content_length, max_passages);
            // if we exceed limit, we are done
            if start >= content_length {
                break;
            }
            // find fragment from the middle of the match, so the result's
            // length may be closer to fragsize
            let center = start + (end - start) / 2;
            passage.start_offset = start.min(bi.preceding((start + 1).max(center)).max(last_passage_end));
            last_passage_end = end.max(bi.following((end - 1).min(center)).min(content_length));
            passage.end_offset = last_passage_end;
        }
        passage.matches.push(off.clone());
    }
    maybe_add_passage(&mut queue, scorer, passage, content_length, max_passages);
    // the default passage sort: by start offset
    queue.sort_by_key(|p| p.start_offset);
    Ok(queue)
}

fn maybe_add_passage(
    queue: &mut Vec<Passage>,
    scorer: &PassageScorer,
    mut passage: Passage,
    content_length: i32,
    max_passages: usize,
) -> Passage {
    if passage.start_offset == -1 {
        // empty passage, we can ignore it
        return passage;
    }
    passage.score = scorer.score(&passage, content_length);
    let least = |q: &Vec<Passage>| q.iter().enumerate().min_by(|a, b| passage_cmp(a.1, b.1)).map(|(i, _)| i);
    // new sentence: first add 'passage' to queue
    if queue.len() == max_passages && least(queue).is_some_and(|i| passage.score < queue[i].score) {
        return Passage::default(); // can't compete, just reset it
    }
    queue.push(passage);
    if queue.len() > max_passages {
        let i = least(queue).expect("a non-empty queue");
        queue.remove(i);
    }
    Passage::default()
}

/// FieldHighlighter.getSummaryPassagesNoHighlight: the first
/// `max_passages` passages of the break iterator (which stands at the
/// text's first boundary).
pub fn summary_passages(bi: &mut dyn BreakIterator, max_passages: usize) -> Vec<Passage> {
    let mut passages = Vec::new();
    let mut pos = bi.current();
    while passages.len() < max_passages {
        let next = bi.next();
        if next == DONE {
            break;
        }
        passages.push(Passage { start_offset: pos, end_offset: next, ..Passage::default() });
        pos = next;
    }
    passages
}

/// SimpleHTMLEncoder.htmlEncode
pub fn html_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '"' => out.push_str("&quot;"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\'' => out.push_str("&#x27;"),
            '/' => out.push_str("&#x2F;"),
            c => out.push(c),
        }
    }
    out
}

/// One token of an analyzed value, as AnalysisOffsetStrategy reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HighlightToken {
    pub term: Vec<u8>,
    pub position_increment: u32,
    pub start_offset: i32,
    pub end_offset: i32,
}

/// One value's analysis: its tokens, then the stream's end() state.
#[derive(Clone, Debug, Default)]
pub struct AnalyzedValue {
    pub tokens: Vec<HighlightToken>,
    /// PositionIncrementAttribute after end()
    pub final_position_increment: u32,
}

/// AnalysisOffsetStrategy.tokenStream (MultiValueTokenStream): the values
/// of `content` between MULTIVAL_SEP_CHARs analyzed one by one, as one
/// stream: offsets shifted to the value's start, and each later value's
/// first token moved on by the previous values' end() increments and the
/// analyzer's position increment gap. Returns the tokens for
/// MemoryIndex.addField (one value).
pub fn multi_value_tokens(
    content: &[u16],
    position_increment_gap: u32,
    analyze: &mut dyn FnMut(&[u16]) -> Result<AnalyzedValue, String>,
) -> Result<Vec<HighlightToken>, String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut remaining_pos_inc = 0u32;
    loop {
        let end = content[start..].iter().position(|&c| c == MULTIVAL_SEP_CHAR).map_or(content.len(), |i| start + i);
        let value = analyze(&content[start..end])?;
        for mut t in value.tokens {
            if remaining_pos_inc > 0 {
                t.position_increment += remaining_pos_inc;
                remaining_pos_inc = 0;
            }
            t.start_offset += start as i32;
            t.end_offset += start as i32;
            out.push(t);
        }
        if end == content.len() {
            return Ok(out);
        }
        remaining_pos_inc += value.final_position_increment + position_increment_gap;
        start = end + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::break_iterator::{SplittingBreakIterator, WholeBreakIterator};

    fn om(s: i32, e: i32, t: &str) -> OffsetMatch {
        OffsetMatch { start_offset: s, end_offset: e, term: t.as_bytes().to_vec(), freq: 1 }
    }

    #[test]
    fn scores_follow_the_passage_scorer() {
        let scorer = PassageScorer::default();
        let p = Passage { start_offset: 0, end_offset: 20, score: 0.0, matches: vec![om(0, 3, "a"), om(5, 8, "a"), om(10, 13, "b")] };
        let tf_a = scorer.tf(2, 20);
        let tf_b = scorer.tf(1, 20);
        let w = scorer.weight(40, 1);
        let expected = ((tf_a * w) as f64 + (tf_b * w) as f64) * scorer.norm(0) as f64;
        assert_eq!(scorer.score(&p, 40), expected as f32);
    }

    #[test]
    fn passages_gather_the_matches_of_each_slice() {
        let text: Vec<u16> = "one two\0three four".encode_utf16().collect();
        let mut bi = SplittingBreakIterator::new(WholeBreakIterator::default(), MULTIVAL_SEP_CHAR);
        bi.set_text(&text);
        let offsets = vec![om(0, 3, "one"), om(4, 7, "two"), om(14, 18, "four")];
        let passages = highlight_offsets(&mut bi, &offsets, &PassageScorer::default(), 5, "f").unwrap();
        let spans: Vec<(i32, i32, usize)> = passages.iter().map(|p| (p.start_offset, p.end_offset, p.matches.len())).collect();
        assert_eq!(spans, vec![(0, 7, 2), (8, 18, 1)]);
        // one passage: the better scoring one
        let passages = highlight_offsets(&mut bi, &offsets, &PassageScorer::default(), 1, "f").unwrap();
        assert_eq!(passages.len(), 1);
        assert_eq!(passages[0].start_offset, 0);
    }

    #[test]
    fn summaries_take_the_first_slices() {
        let text: Vec<u16> = "a\0b\0c".encode_utf16().collect();
        let mut bi = SplittingBreakIterator::new(WholeBreakIterator::default(), MULTIVAL_SEP_CHAR);
        bi.set_text(&text);
        let spans: Vec<(i32, i32)> = summary_passages(&mut bi, 2).iter().map(|p| (p.start_offset, p.end_offset)).collect();
        assert_eq!(spans, vec![(0, 1), (1, 2)]);
    }

    #[test]
    fn values_continue_after_the_gap() {
        let text: Vec<u16> = "ab\0c".encode_utf16().collect();
        let mut analyze = |v: &[u16]| -> Result<AnalyzedValue, String> {
            let s = String::from_utf16(v).unwrap();
            Ok(AnalyzedValue {
                tokens: vec![HighlightToken { term: s.clone().into_bytes(), position_increment: 1, start_offset: 0, end_offset: v.len() as i32 }],
                final_position_increment: 0,
            })
        };
        let tokens = multi_value_tokens(&text, 100, &mut analyze).unwrap();
        let summary: Vec<(u32, i32, i32)> = tokens.iter().map(|t| (t.position_increment, t.start_offset, t.end_offset)).collect();
        assert_eq!(summary, vec![(1, 0, 2), (101, 3, 4)]);
    }

    #[test]
    fn plain_matches_pass_through() {
        let m = |s: i32, e: i32, t: &str| Match { start_position: s, end_position: s, start_offset: s, end_offset: e, term: t.as_bytes().to_vec(), sub_matches: None };
        let out = offsets_of_matches(&[m(0, 1, "a"), m(2, 3, "b")]);
        assert_eq!(out, vec![om(0, 1, "a"), om(2, 3, "b")]);
    }

    #[test]
    fn sub_matches_interleave_with_later_matches() {
        let m = |s: i32, e: i32, t: &str, subs: Option<Vec<Match>>| Match {
            start_position: s,
            end_position: s,
            start_offset: s,
            end_offset: e,
            term: t.as_bytes().to_vec(),
            sub_matches: subs,
        };
        let phrase = m(0, 10, "a c", Some(vec![m(0, 3, "a", None), m(7, 10, "c", None)]));
        let out = offsets_of_matches(&[phrase, m(5, 6, "b", None)]);
        assert_eq!(out, vec![om(0, 3, "a"), om(5, 6, "b"), om(7, 10, "c")]);
    }
}
