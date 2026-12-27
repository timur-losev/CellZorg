// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/analysis/CharFilter.java
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/charfilter/{BaseCharFilter,MappingCharFilter,
//     NormalizeCharMap}.java
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/pattern/PatternReplaceCharFilter.java
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/fa/PersianCharFilter.java
//   (HTMLStripCharFilter is in html_strip.rs)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Char filters: a Reader over the text that changes its characters before
// the tokenizer reads them, and maps the offsets of the changed text back
// to the original (CharFilter.correctOffset). Lucene streams the text
// through a chain of readers; a field value is short and is filtered whole
// here, each filter mapping the UTF-16 units of the one before (JVM
// artifact: RollingCharBuffer and the reader plumbing). The output and the
// offset corrections - BaseCharFilter's map, kept as Lucene records it -
// are Lucene's.

use std::collections::BTreeMap;
use std::sync::Arc;

use cr_java_regex::Pattern;

use crate::html_strip::{html_strip, EscapedTags};

/// BaseCharFilter's offset correction map: at each recorded output offset,
/// the cumulative difference to add to it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OffsetCorrections {
    offsets: Vec<usize>,
    diffs: Vec<i64>,
}

impl OffsetCorrections {
    /// BaseCharFilter.correct: the diff of the last recorded offset at or
    /// before this one.
    pub(crate) fn correct(&self, current: usize) -> i64 {
        let n = self.offsets.partition_point(|&o| o <= current);
        let diff = if n == 0 { 0 } else { self.diffs[n - 1] };
        current as i64 + diff
    }

    /// getLastCumulativeDiff
    fn last_cumulative_diff(&self) -> i64 {
        self.diffs.last().copied().unwrap_or(0)
    }

    /// addOffCorrectMap: an offset recorded again takes the new diff.
    pub(crate) fn add(&mut self, off: usize, cumulative_diff: i64) {
        if self.offsets.last() == Some(&off) {
            *self.diffs.last_mut().expect("a diff per offset") = cumulative_diff;
        } else {
            self.offsets.push(off);
            self.diffs.push(cumulative_diff);
        }
    }
}

/// NormalizeCharMap: the strings a MappingCharFilter replaces and their
/// replacements, matched over UTF-16 units (an FST in Lucene, a trie here:
/// the same greedy longest match).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NormalizeCharMap {
    /// trie nodes; the root is node 0
    nodes: Vec<TrieNode>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TrieNode {
    children: BTreeMap<u16, usize>,
    output: Option<Vec<u16>>,
}

/// NormalizeCharMap.Builder
#[derive(Debug, Default)]
pub struct NormalizeCharMapBuilder {
    pending: BTreeMap<Vec<u16>, Vec<u16>>,
}

impl NormalizeCharMapBuilder {
    /// Builder.add: an IllegalArgumentException with this message for an
    /// empty match or one added before.
    pub fn add(&mut self, matched: &[u16], replacement: &[u16]) -> Result<(), String> {
        if matched.is_empty() {
            return Err("cannot match the empty string".into());
        }
        if self.pending.contains_key(matched) {
            return Err(format!("match \"{}\" was already added", String::from_utf16_lossy(matched)));
        }
        self.pending.insert(matched.to_vec(), replacement.to_vec());
        Ok(())
    }

    pub fn build(self) -> NormalizeCharMap {
        let mut nodes = vec![TrieNode::default()];
        for (key, output) in self.pending {
            let mut node = 0;
            for unit in key {
                node = match nodes[node].children.get(&unit) {
                    Some(&next) => next,
                    None => {
                        nodes.push(TrieNode::default());
                        let next = nodes.len() - 1;
                        nodes[node].children.insert(unit, next);
                        next
                    }
                };
            }
            nodes[node].output = Some(output);
        }
        NormalizeCharMap { nodes }
    }
}

impl NormalizeCharMap {
    /// The longest match starting at `from`: its length and replacement.
    fn longest_match(&self, text: &[u16], from: usize) -> Option<(usize, &[u16])> {
        let mut node = 0;
        let mut last = None;
        for (i, unit) in text[from..].iter().enumerate() {
            match self.nodes[node].children.get(unit) {
                Some(&next) => node = next,
                None => break,
            }
            if let Some(output) = &self.nodes[node].output {
                last = Some((i + 1, output.as_slice()));
            }
        }
        last
    }
}

/// A char filter and its configuration.
#[derive(Clone, Debug)]
pub enum CharFilter {
    /// MappingCharFilter
    Mapping(Arc<NormalizeCharMap>),
    /// PatternReplaceCharFilter: every match replaced, the replacement
    /// expanded as Matcher.appendReplacement does
    PatternReplace { pattern: Arc<Pattern>, replacement: String },
    /// HTMLStripCharFilter
    HtmlStrip(Arc<EscapedTags>),
    /// PersianCharFilter: zero-width non-joiners read as spaces
    Persian,
}

impl PartialEq for CharFilter {
    fn eq(&self, other: &CharFilter) -> bool {
        match (self, other) {
            (CharFilter::Mapping(a), CharFilter::Mapping(b)) => a == b,
            (
                CharFilter::PatternReplace { pattern: a, replacement: r },
                CharFilter::PatternReplace { pattern: b, replacement: s },
            ) => a.pattern() == b.pattern() && a.flags() == b.flags() && r == s,
            (CharFilter::HtmlStrip(a), CharFilter::HtmlStrip(b)) => a == b,
            (CharFilter::Persian, CharFilter::Persian) => true,
            _ => false,
        }
    }
}

impl Eq for CharFilter {}

impl CharFilter {
    /// A pattern_replace filter. The replacement string is checked here: a
    /// replacement that Matcher.appendReplacement would refuse is reported
    /// (Java throws only once a match is replaced).
    pub fn pattern_replace(pattern: Pattern, replacement: String) -> Result<CharFilter, cr_java_regex::MatchError> {
        cr_java_regex::check_replacement(&pattern, &replacement)?;
        Ok(CharFilter::PatternReplace { pattern: Arc::new(pattern), replacement })
    }

    /// The filtered text and its offset corrections.
    pub fn apply(&self, text: &[u16]) -> (Vec<u16>, OffsetCorrections) {
        match self {
            CharFilter::Mapping(map) => mapping(map, text),
            CharFilter::PatternReplace { pattern, replacement } => pattern_replace(pattern, replacement, text),
            CharFilter::HtmlStrip(escaped) => html_strip(escaped, text),
            // the length never changes, so there is nothing to correct
            CharFilter::Persian => (
                text.iter().map(|&c| if c == 0x200C { u16::from(b' ') } else { c }).collect(),
                OffsetCorrections { offsets: Vec::new(), diffs: Vec::new() },
            ),
        }
    }

    /// The filter's correct(currentOff). PatternReplaceCharFilter keeps it
    /// at 0 or above; MappingCharFilter's corrections never take an offset
    /// below 0, so the same bound changes nothing there.
    fn correct(&self, corrections: &OffsetCorrections, current: usize) -> usize {
        corrections.correct(current).max(0) as usize
    }
}

/// MappingCharFilter.read over the whole text.
fn mapping(map: &NormalizeCharMap, text: &[u16]) -> (Vec<u16>, OffsetCorrections) {
    let mut out = Vec::with_capacity(text.len());
    let mut corrections = OffsetCorrections::default();
    let mut input_off = 0;
    while input_off < text.len() {
        let Some((match_len, replacement)) = map.longest_match(text, input_off) else {
            out.push(text[input_off]);
            input_off += 1;
            continue;
        };
        input_off += match_len;
        let diff = match_len as i64 - replacement.len() as i64;
        if diff != 0 {
            let prev = corrections.last_cumulative_diff();
            if diff > 0 {
                // the replacement is shorter than the matched input
                corrections.add((input_off as i64 - diff - prev) as usize, prev + diff);
            } else {
                // longer: the extra chars all map back to the same input offset
                let output_start = input_off as i64 - prev;
                for extra in 0..-diff {
                    corrections.add((output_start + extra) as usize, prev - extra - 1);
                }
            }
        }
        out.extend_from_slice(replacement);
    }
    (out, corrections)
}

/// PatternReplaceCharFilter.processPattern.
fn pattern_replace(pattern: &Pattern, replacement: &str, text: &[u16]) -> (Vec<u16>, OffsetCorrections) {
    // the replacement was checked when the filter was made, and the matcher
    // has no read budget: none of these operations can fail
    const CHECKED: &str = "a checked replacement and no read budget";
    let mut m = pattern.matcher(text.to_vec(), None);
    let mut out: Vec<u16> = Vec::new();
    let mut corrections = OffsetCorrections::default();
    let mut cumulative: i64 = 0;
    let mut last_match_end = 0;
    while m.find().expect(CHECKED) {
        let (start, end) = (m.start().expect(CHECKED), m.end().expect(CHECKED));
        let group_size = end - start;
        let skipped_size = start - last_match_end;
        last_match_end = end;
        let length_before_replacement = out.len() + skipped_size;
        m.append_replacement(&mut out, replacement).expect(CHECKED);
        let replacement_size = out.len() - length_before_replacement;
        if group_size != replacement_size {
            if replacement_size < group_size {
                // the backskip goes to the index after the replacement
                cumulative += (group_size - replacement_size) as i64;
                corrections.add(length_before_replacement + replacement_size, cumulative);
            } else {
                // every new index points to the last char of the group
                for i in group_size..replacement_size {
                    cumulative -= 1;
                    corrections.add(length_before_replacement + i, cumulative);
                }
            }
        }
    }
    m.append_tail(&mut out).expect(CHECKED);
    (out, corrections)
}

/// A text after a chain of char filters, and the way back to the original
/// offsets (CharFilter.correctOffset: each filter corrects, then the one
/// it reads from).
#[derive(Clone, Debug)]
pub struct Filtered {
    pub text: String,
    corrections: Vec<(CharFilter, OffsetCorrections)>,
}

impl Filtered {
    /// The text through the char filters in order.
    pub fn new(filters: &[CharFilter], text: &str) -> Filtered {
        if filters.is_empty() {
            return Filtered { text: text.to_string(), corrections: Vec::new() };
        }
        let mut units: Vec<u16> = text.encode_utf16().collect();
        let mut corrections = Vec::with_capacity(filters.len());
        for f in filters {
            let (out, c) = f.apply(&units);
            units = out;
            corrections.push((f.clone(), c));
        }
        // a filter may split a surrogate pair; the lossy decoding keeps the
        // unit count, so offsets still count as Lucene counts them
        Filtered { text: String::from_utf16_lossy(&units), corrections }
    }

    /// Tokenizer.correctOffset
    pub fn correct_offset(&self, offset: usize) -> usize {
        self.corrections.iter().rev().fold(offset, |off, (f, c)| f.correct(c, off))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn map(rules: &[(&str, &str)]) -> CharFilter {
        let mut b = NormalizeCharMapBuilder::default();
        for (m, r) in rules {
            b.add(&units(m), &units(r)).unwrap();
        }
        CharFilter::Mapping(Arc::new(b.build()))
    }

    #[test]
    fn mapping_takes_the_longest_match_and_corrects_offsets() {
        let f = map(&[("ph", "f"), ("qu", "q"), ("a", "bbbb"), ("aa", "c")]);
        let filtered = Filtered::new(std::slice::from_ref(&f), "jeff quit phish");
        assert_eq!(filtered.text, "jeff qit fish");
        // "fish" starts at 9 in the output, 10 in the input
        assert_eq!(filtered.correct_offset(9), 10);
        assert_eq!(filtered.correct_offset(13), 15);
        let longer = Filtered::new(std::slice::from_ref(&f), "aaa");
        assert_eq!(longer.text, "cbbbb");
        assert_eq!(longer.correct_offset(5), 3);
        assert_eq!(longer.correct_offset(1), 2);
        let mut b = NormalizeCharMapBuilder::default();
        assert_eq!(b.add(&[], &units("x")).unwrap_err(), "cannot match the empty string");
        b.add(&units("x"), &units("y")).unwrap();
        assert_eq!(b.add(&units("x"), &units("z")).unwrap_err(), "match \"x\" was already added");
    }

    #[test]
    fn pattern_replace_corrects_offsets() {
        let p = Pattern::compile("sample(.*)", 0).unwrap();
        let f = CharFilter::pattern_replace(p, "replacedSample $1".into()).unwrap();
        let (out, _) = f.apply(&units("sample6 sample1"));
        assert_eq!(String::from_utf16(&out).unwrap(), "replacedSample 6 sample1");
        let p = Pattern::compile("aa", 0).unwrap();
        let f = CharFilter::pattern_replace(p, "b".into()).unwrap();
        let filtered = Filtered::new(std::slice::from_ref(&f), "xaay");
        assert_eq!(filtered.text, "xby");
        assert_eq!(filtered.correct_offset(2), 3);
        assert_eq!(filtered.correct_offset(3), 4);
        let p = Pattern::compile("a", 0).unwrap();
        assert!(CharFilter::pattern_replace(p, "$2".into()).is_err());
    }
}
