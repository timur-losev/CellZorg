// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   plugins/mapper-annotated-text/src/main/java/org/elasticsearch/index/mapper/annotatedtext/AnnotatedPassageFormatter.java
//   plugins/mapper-annotated-text/src/main/java/org/elasticsearch/index/mapper/annotatedtext/AnnotatedTextHighlighter.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port

//! The mapper-annotated-text plugin's `annotated` highlighter: the
//! unified highlighter over each value's text without its markup, the
//! value's annotations injected into its analysis, and passages written
//! back in the markup syntax: each search hit as
//! `[text](_hit_term=term)`, merged with the value's own annotations
//! over the same text, which the hits take precedence over.

use core_codec_lucene::uhighlight::Passage;
use es_data::mapping::annotated_text::{AnnotatedText, AnnotationToken};

/// AnnotatedPassageFormatter.SEARCH_HIT_TYPE
const SEARCH_HIT_TYPE: &str = "_hit_term";

/// HighlightUtils.PARAGRAPH_SEPARATOR and NULL_SEPARATOR
const PARAGRAPH_SEPARATOR: u16 = 0x2029;
const NULL_SEPARATOR: u16 = 0;

/// AnnotatedPassageFormatter.Markup: text between two offsets and its
/// metadata (`key=value&...` as in URLs)
#[derive(Clone, Debug, PartialEq)]
struct Markup {
    start: i32,
    end: i32,
    metadata: String,
}

impl Markup {
    fn is_after(&self, other: &Markup) -> bool {
        self.start > other.end
    }

    fn same_position(&self, other: &Markup) -> bool {
        self.start == other.start && self.end == other.end
    }

    fn overlaps(&self, other: &Markup) -> bool {
        (self.start <= other.start && self.end >= other.start)
            || (self.start <= other.end && self.end >= other.end)
            || (self.start >= other.start && self.end <= other.end)
    }
}

/// AnnotatedPassageFormatter.MarkupPassage: markups in start offset
/// order, none overlapping another
#[derive(Default)]
struct MarkupPassage {
    markups: Vec<Markup>,
    last_markup_end: i32,
}

impl MarkupPassage {
    fn new() -> MarkupPassage {
        MarkupPassage { markups: Vec::new(), last_markup_end: -1 }
    }

    /// addUnlessOverlapping: a markup at an existing one's position merges
    /// its metadata in; one overlapping an existing markup is dropped
    fn add_unless_overlapping(&mut self, new: Markup) {
        if new.start > self.last_markup_end {
            self.last_markup_end = new.end;
            self.markups.push(new);
            return;
        }
        for index in 0..self.markups.len() {
            let existing = &mut self.markups[index];
            if existing.same_position(&new) {
                existing.metadata.push('&');
                existing.metadata.push_str(&new.metadata);
                return;
            }
            if existing.overlaps(&new) {
                return;
            }
            if existing.is_after(&new) {
                self.markups.insert(index, new);
                return;
            }
        }
        self.last_markup_end = new.end;
        self.markups.push(new);
    }
}

/// getIntersectingAnnotations: the annotations of every value that
/// intersect the passage, their offsets moved into the values joined by
/// one separator character each
fn intersecting_annotations(annotations: &[AnnotatedText], start: i32, end: i32) -> Vec<AnnotationToken> {
    let mut out = Vec::new();
    let mut value_offset: i64 = 0;
    for value in annotations {
        for token in &value.annotations {
            let (s, e) = (start as i64 - value_offset, end as i64 - value_offset);
            // intersects, over offsets that may fall before this value
            let (o, eo) = (token.offset as i64, token.end_offset as i64);
            let intersects = (s <= o && e >= o) || (s <= eo && e >= eo) || (s >= o && e <= eo);
            if intersects {
                out.push(AnnotationToken {
                    offset: (o + value_offset) as usize,
                    end_offset: (eo + value_offset) as usize,
                    value: token.value.clone(),
                });
            }
        }
        value_offset += value.text_minus_markup.encode_utf16().count() as i64 + 1;
    }
    out
}

/// mergeAnnotations: the passage's search hits first (by start offset,
/// the longest first at one start), then the annotations wholly within
/// the passage, each added unless it overlaps a markup already there
fn merge_annotations(annotations: &[AnnotationToken], passage: &Passage) -> MarkupPassage {
    let mut markup_passage = MarkupPassage::new();
    let mut matches: Vec<usize> = (0..passage.matches.len()).collect();
    // Arrays.sort of boxed indices: a stable merge sort
    matches.sort_by(|&l, &r| {
        let (lm, rm) = (&passage.matches[l], &passage.matches[r]);
        if lm.start_offset == rm.start_offset {
            rm.end_offset.cmp(&lm.end_offset)
        } else {
            lm.start_offset.cmp(&rm.start_offset)
        }
    });
    for i in matches {
        let m = &passage.matches[i];
        let term = String::from_utf8_lossy(&m.term);
        markup_passage.add_unless_overlapping(Markup {
            start: m.start_offset,
            end: m.end_offset,
            metadata: format!("{SEARCH_HIT_TYPE}={}", cr_java_net::url_codec::encode(&term)),
        });
    }
    for token in annotations {
        let (start, end) = (token.offset as i32, token.end_offset as i32);
        if start >= passage.start_offset && end <= passage.end_offset {
            markup_passage.add_unless_overlapping(Markup { start, end, metadata: cr_java_net::url_codec::encode(&token.value) });
        }
    }
    markup_passage
}

/// AnnotatedPassageFormatter.format: each passage's text with its markups
/// written as `[text](metadata)`, a trailing separator removed and the
/// snippet trimmed; with its score.
pub(crate) fn format(passages: &[Passage], content: &[u16], annotations: &[AnnotatedText], html: bool) -> Vec<(String, f32)> {
    let append = |dest: &mut Vec<u16>, start: i32, end: i32| {
        let text = String::from_utf16_lossy(&content[start as usize..end as usize]);
        let encoded = if html { core_codec_lucene::uhighlight::html_encode(&text) } else { text };
        dest.extend(encoded.encode_utf16());
    };
    let mut out = Vec::with_capacity(passages.len());
    for passage in passages {
        let tokens = intersecting_annotations(annotations, passage.start_offset, passage.end_offset);
        let merged = merge_annotations(&tokens, passage);
        let mut sb: Vec<u16> = Vec::new();
        let mut pos = passage.start_offset;
        for markup in &merged.markups {
            // its possible to have overlapping terms
            if markup.start > pos {
                append(&mut sb, pos, markup.start);
            }
            if markup.end > pos {
                sb.push(b'[' as u16);
                append(&mut sb, pos.max(markup.start), markup.end);
                sb.extend("](".encode_utf16());
                sb.extend(markup.metadata.encode_utf16());
                sb.push(b')' as u16);
                pos = markup.end;
            }
        }
        append(&mut sb, pos, pos.max(passage.end_offset));
        if matches!(sb.last(), Some(&PARAGRAPH_SEPARATOR) | Some(&NULL_SEPARATOR)) {
            sb.pop();
        }
        // String.trim: the chars up to U+0020 at either end
        let start = sb.iter().position(|&c| c > 0x20).unwrap_or(sb.len());
        let end = sb.iter().rposition(|&c| c > 0x20).map_or(start, |i| i + 1);
        out.push((String::from_utf16_lossy(&sb[start..end]), passage.score));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_codec_lucene::uhighlight::OffsetMatch;

    #[test]
    fn formatting() {
        let at = es_data::mapping::annotated_text::parse("The [quick brown fox](entity_3789) is brown.").unwrap();
        let content: Vec<u16> = at.text_minus_markup.encode_utf16().collect();
        let passage = |matches: Vec<OffsetMatch>| Passage { start_offset: 0, end_offset: content.len() as i32, score: 1.0, matches };
        let m = |s, e, t: &str| OffsetMatch { start_offset: s, end_offset: e, term: t.as_bytes().to_vec(), freq: 1 };
        let annotations = vec![at.clone()];
        let out = format(&[passage(vec![m(4, 19, "entity_3789")])], &content, &annotations, false);
        assert_eq!(out[0].0, "The [quick brown fox](_hit_term=entity_3789&entity_3789) is brown.");
        let out = format(&[passage(vec![m(4, 9, "quick")])], &content, &annotations, false);
        assert_eq!(out[0].0, "The [quick](_hit_term=quick) brown fox is brown.");
    }
}
