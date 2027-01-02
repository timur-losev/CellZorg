// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/common/lucene/search/MultiPhrasePrefixQuery.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// MultiPhrasePrefixQuery: a phrase whose last position matches every term
// starting with one of its terms. Against a reader it rewrites to a
// MultiPhraseQuery holding, at the last position, the terms the prefixes
// expand to: the leaves in order, each one's terms of the field from the
// prefix on in term order, gathered into a set until it holds
// maxExpansions terms (a prefix after the first one adds one more before
// the gathering stops). No position, or no expansion, matches nothing.
//
// JVM artifact: the HashSet whose iteration order puts the expansions into
// the MultiPhraseQuery. Here they stay in the order they were found. The
// order changes neither the documents a position matches (the union of
// its terms' postings) nor the scores (the statistics of a position's
// terms are summed in double, as are the scores of the BooleanQuery a
// MultiPhraseQuery of one position rewrites to).

use std::any::Any;
use std::collections::HashSet;
use std::sync::Arc;

use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::multi_term::{TermSelector, TermSource};
use core_codec_lucene::search::{CustomQuery, Query, ReaderRewrite};
use core_codec_lucene::spans::{SpanQuery, SpanRewrite};
use core_codec_lucene::uh_terms::{Occur, QueryVisitor, TermMatcher};

/// MultiPhrasePrefixQuery, as TextFieldMapper.createPhrasePrefixQuery
/// builds it.
#[derive(Debug, Clone)]
pub(crate) struct MultiPhrasePrefixQuery {
    field: String,
    /// the terms at each position, in the order they were added
    term_arrays: Vec<Vec<Vec<u8>>>,
    positions: Vec<i32>,
    max_expansions: i32,
    slop: i32,
}

impl MultiPhrasePrefixQuery {
    /// The query with its setters applied (setSlop, setMaxExpansions) and
    /// each position's terms added (add(Term[], int)).
    pub(crate) fn query(field: &str, term_arrays: Vec<Vec<Vec<u8>>>, positions: Vec<i32>, slop: i32, max_expansions: i32) -> Query {
        debug_assert_eq!(term_arrays.len(), positions.len());
        Query::Custom(CustomQuery(Arc::new(MultiPhrasePrefixQuery {
            field: field.to_string(),
            term_arrays,
            positions,
            max_expansions,
            slop,
        })))
    }

    /// The terms of each position, the positions, the slop and the
    /// expansion limit (a query reading a field's values answers it over
    /// each document's tokens).
    pub(crate) fn parts(&self) -> (&[Vec<Vec<u8>>], &[i32], i32, i32) {
        (&self.term_arrays, &self.positions, self.slop, self.max_expansions)
    }

    pub(crate) fn field(&self) -> &str {
        &self.field
    }

    /// getPrefixTerms: the terms of the field starting with `prefix`, the
    /// leaves in order, into `terms` until it holds maxExpansions of them.
    fn prefix_terms(&self, terms: &mut Expansions, prefix: &[u8], source: &mut dyn TermSource) -> Result<(), BoxErr> {
        // each leaf's terms from seekCeil, next() while the term starts
        // with the prefix; done once the expansions reach the limit
        let mut done = false;
        let max = i64::from(self.max_expansions);
        source.visit_terms(&self.field, &mut |term, _| {
            if !done && term.starts_with(prefix) {
                terms.add(term);
                done = terms.len() as i64 >= max;
            }
            Ok(())
        })
    }

    /// rewrite(IndexSearcher) over the terms `source` gives.
    fn rewrite_from(&self, source: &mut dyn TermSource) -> Result<Query, BoxErr> {
        let Some((suffix_terms, rest)) = self.term_arrays.split_last() else {
            // Queries.NO_DOCS_INSTANCE
            return Ok(Query::MatchNone);
        };
        let mut terms = Expansions::default();
        for term in suffix_terms {
            self.prefix_terms(&mut terms, term, source)?;
            if terms.len() as i64 > i64::from(self.max_expansions) {
                break;
            }
        }
        if terms.len() == 0 {
            return Ok(Query::MatchNone);
        }
        let mut term_arrays = rest.to_vec();
        term_arrays.push(terms.terms);
        Ok(Query::multi_phrase(&self.field, term_arrays, self.positions.clone(), self.slop))
    }
}

/// The HashSet<Term> of the expansions, kept in the order they were added.
#[derive(Default)]
struct Expansions {
    seen: HashSet<Vec<u8>>,
    terms: Vec<Vec<u8>>,
}

impl Expansions {
    fn add(&mut self, term: &[u8]) {
        if self.seen.insert(term.to_vec()) {
            self.terms.push(term.to_vec());
        }
    }

    fn len(&self) -> usize {
        self.terms.len()
    }
}

impl MultiPhrasePrefixQuery {
    /// visit: the terms of the positions but the last (a SHOULD for a
    /// position of several), then each prefix of the last position's
    /// terms as a prefix automaton, labelled by the query.
    pub(crate) fn visit(&self, visitor: &mut dyn QueryVisitor, label: &[u8]) {
        if !visitor.accept_field(&self.field) || !visitor.sub_visitor(Occur::Must, false) {
            return;
        }
        let Some((last, rest)) = self.term_arrays.split_last() else { return };
        for terms in rest {
            if terms.len() == 1 {
                visitor.consume_term(&self.field, &terms[0]);
            } else if visitor.sub_visitor(Occur::Should, false) {
                for t in terms {
                    visitor.consume_term(&self.field, t);
                }
            }
        }
        for prefix in last {
            let automaton = Arc::new(core_codec_lucene::automaton::prefix_automaton(prefix));
            visitor.consume_terms_matching(label, &self.field, TermMatcher::Automaton { automaton, binary: true });
        }
    }

    /// CustomUnifiedHighlighter.preSpanQueryRewrite: the span query the
    /// highlighter extracts in its place, a span_near of the positions
    /// (a span_or of several terms), the last position's terms as
    /// SpanMultiTermQueryWrappers of their PrefixQuery.
    pub(crate) fn pre_span_rewrite(&self) -> SpanQuery {
        let size_minus_1 = self.term_arrays.len() as i64 - 1;
        let mut position_span_queries: Vec<SpanQuery> = Vec::with_capacity(self.positions.len());
        for (i, terms) in self.term_arrays.iter().enumerate() {
            let mut inner: Vec<SpanQuery> = terms
                .iter()
                .map(|t| {
                    if i as i64 == size_minus_1 {
                        let automaton = Arc::new(core_codec_lucene::automaton::prefix_automaton(t));
                        SpanQuery::MultiTerm {
                            field: self.field.clone(),
                            terms: TermSelector::Automaton { automaton, binary: true },
                            rewrite: SpanRewrite::Scoring,
                            // PrefixQuery.toString()
                            query: format!("{}:{}*", self.field, String::from_utf8_lossy(t)),
                        }
                    } else {
                        SpanQuery::Term { field: self.field.clone(), term: t.clone() }
                    }
                })
                .collect();
            position_span_queries.push(if inner.len() > 1 {
                SpanQuery::Or { field: Some(self.field.clone()), clauses: inner }
            } else {
                inner.pop().expect("a term at each position")
            });
        }
        if position_span_queries.len() == 1 {
            return position_span_queries.pop().expect("one");
        }
        // sum position increments beyond 1
        let mut position_gaps = 0;
        if self.positions.len() >= 2 {
            position_gaps = 0.max(self.positions[self.positions.len() - 1] - self.positions[0] - self.positions.len() as i32 + 1);
        }
        SpanQuery::Near {
            field: Some(self.field.clone()),
            clauses: position_span_queries,
            slop: self.slop + position_gaps,
            in_order: self.slop == 0,
        }
    }
}

impl MultiPhrasePrefixQuery {
    /// The field and each position's terms, as visit reads them.
    pub(crate) fn field_and_terms(&self) -> (&str, &[Vec<Vec<u8>>]) {
        (&self.field, &self.term_arrays)
    }
}

impl ReaderRewrite for MultiPhrasePrefixQuery {
    /// rewrite(IndexSearcher)
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        self.rewrite_from(reader)
    }

    fn rewrite_over_terms(&self, terms: &mut dyn TermSource) -> Option<Result<Query, BoxErr>> {
        Some(self.rewrite_from(terms))
    }

    /// equals: the slop, the terms and the positions (the field is the
    /// terms', the expansion limit not compared)
    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<MultiPhrasePrefixQuery>().is_some_and(|o| {
            self.slop == o.slop && self.positions == o.positions && self.field == o.field && self.term_arrays == o.term_arrays
        })
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    /// toString(field): the positions' terms in quotes, several at a
    /// position in parentheses, the last position's marked as prefixes,
    /// then `~slop` when there is one.
    fn query_string(&self, field: &str) -> Option<String> {
        let mut buffer = String::new();
        if self.field != field {
            buffer.push_str(&self.field);
            buffer.push(':');
        }
        buffer.push('"');
        let count = self.term_arrays.len();
        for (i, terms) in self.term_arrays.iter().enumerate() {
            let has_next = i + 1 < count;
            let text = |t: &Vec<u8>| String::from_utf8_lossy(t).into_owned();
            if terms.len() > 1 {
                buffer.push('(');
                for (j, t) in terms.iter().enumerate() {
                    buffer.push_str(&text(t));
                    if j + 1 < terms.len() {
                        buffer.push_str(if has_next { " " } else { "* " });
                    }
                }
                buffer.push_str(if has_next { ") " } else { "*)" });
            } else if let Some(t) = terms.first() {
                buffer.push_str(&text(t));
                buffer.push_str(if has_next { " " } else { "*" });
            }
        }
        buffer.push('"');
        if self.slop != 0 {
            buffer.push_str(&format!("~{}", self.slop));
        }
        Some(buffer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prints_as_elasticsearch_prints_it() {
        let t = |s: &str| s.as_bytes().to_vec();
        let print = |arrays: Vec<Vec<Vec<u8>>>, slop: i32, field: &str| {
            let positions = (0..arrays.len() as i32).collect();
            let Query::Custom(c) = MultiPhrasePrefixQuery::query("field", arrays, positions, slop, 50) else { unreachable!() };
            c.0.query_string(field).unwrap()
        };
        assert_eq!(print(vec![vec![t("foo")]], 0, ""), r#"field:"foo*""#);
        assert_eq!(print(vec![vec![t("one"), t("two")], vec![t("bar")]], 0, ""), r#"field:"(one two) bar*""#);
        assert_eq!(print(vec![vec![t("foo")], vec![t("one"), t("two")]], 2, "field"), r#""foo (one* two*)"~2"#);
    }
    use core_codec_lucene::index_writer::{IndexWriter, WriterConfig};
    use core_codec_lucene::indexing_chain::{DocField, IndexOptions, InvertState, InvertToken, InvertValue};
    use core_codec_lucene::lucene104_codec::Lucene104Codec;
    use core_codec_lucene::norms::length_norm;

    /// An index of field `f`, one segment per slice, each text split on
    /// spaces.
    fn index(name: &str, segments: &[&[&str]]) -> (std::path::PathBuf, IndexReader) {
        let dir = std::env::temp_dir().join(format!("cz-mppq-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let config =
            WriterConfig { soft_deletes_field: None, retention_field: None, index_sort: Vec::new(), parent_field: None, keep_commits: false };
        let mut writer = IndexWriter::create(&dir, Box::new(Lucene104Codec { compound: false }), config).unwrap();
        let norm = |_: &str, _: IndexOptions, st: &InvertState| length_norm((st.length - st.num_overlap) as i32);
        for segment in segments {
            for text in *segment {
                let mut offset = 0;
                let tokens = text
                    .split(' ')
                    .map(|t| {
                        let tok = InvertToken {
                            term: t.as_bytes().to_vec(),
                            position_increment: 1,
                            start_offset: offset,
                            end_offset: offset + t.len(),
                            payload: None,
                        };
                        offset += t.len() + 1;
                        tok
                    })
                    .collect();
                let mut field = DocField::new("f");
                field.invert = Some((
                    IndexOptions::DocsAndFreqsAndPositions,
                    false,
                    InvertValue::Tokens {
                        tokens,
                        final_offset: offset,
                        final_position_increment: 0,
                        position_increment_gap: 0,
                        offset_gap: 1,
                    },
                ));
                writer.add_document(&[field], &norm).unwrap();
            }
            writer.commit(Vec::new(), &mut || 0).unwrap();
        }
        drop(writer);
        (dir.clone(), IndexReader::open(&dir, None).unwrap())
    }

    fn terms(ts: &[&str]) -> Vec<Vec<u8>> {
        ts.iter().map(|t| t.as_bytes().to_vec()).collect()
    }

    fn rewrite(q: &Query, reader: &mut IndexReader) -> Query {
        let Query::Custom(c) = q else { panic!("a custom query") };
        c.0.rewrite(reader).unwrap()
    }

    #[test]
    fn prefixes_expand_over_the_leaves_in_order() {
        let (dir, mut reader) = index("expand", &[&["quick brown fox", "quack"], &["quick brawn", "quicker brownie"]]);
        let q = |last: &[&str], max: i32| {
            MultiPhrasePrefixQuery::query("f", vec![terms(&["quick"]), terms(last)], vec![0, 1], 0, max)
        };
        // the first leaf's terms in term order, then the second's not seen
        assert_eq!(
            rewrite(&q(&["br"], 50), &mut reader),
            Query::multi_phrase("f", vec![terms(&["quick"]), terms(&["brown", "brawn", "brownie"])], vec![0, 1], 0)
        );
        // stopped as soon as the set holds max_expansions terms
        assert_eq!(rewrite(&q(&["br"], 1), &mut reader), Query::multi_phrase("f", vec![terms(&["quick"]), terms(&["brown"])], vec![0, 1], 0));
        assert_eq!(rewrite(&q(&["br"], 0), &mut reader), Query::multi_phrase("f", vec![terms(&["quick"]), terms(&["brown"])], vec![0, 1], 0));
        // a second prefix adds one more term before the gathering stops
        assert_eq!(
            rewrite(&q(&["br", "qu"], 1), &mut reader),
            Query::multi_phrase("f", vec![terms(&["quick"]), terms(&["brown", "quack"])], vec![0, 1], 0)
        );
        // no expansion, no position: nothing
        assert_eq!(rewrite(&q(&["zz"], 50), &mut reader), Query::MatchNone);
        let empty = MultiPhrasePrefixQuery::query("f", Vec::new(), Vec::new(), 0, 50);
        assert_eq!(rewrite(&empty, &mut reader), Query::MatchNone);
        // one position: a disjunction of the expansions
        let one = MultiPhrasePrefixQuery::query("f", vec![terms(&["quic"])], vec![0], 0, 50);
        assert_eq!(rewrite(&one, &mut reader), Query::multi_phrase("f", vec![terms(&["quick", "quicker"])], vec![0], 0));
        // searched through IndexSearcher.rewrite
        let hits = core_codec_lucene::search::search(&mut reader, &q(&["bro"], 50), 10).unwrap();
        assert_eq!(hits.iter().map(|h| h.doc).collect::<Vec<_>>(), vec![0]);
        drop(reader);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn equal_as_lucene_compares_them() {
        let a = MultiPhrasePrefixQuery::query("f", vec![terms(&["a"]), terms(&["b"])], vec![0, 1], 1, 50);
        assert_eq!(a, MultiPhrasePrefixQuery::query("f", vec![terms(&["a"]), terms(&["b"])], vec![0, 1], 1, 10));
        assert_ne!(a, MultiPhrasePrefixQuery::query("f", vec![terms(&["a"]), terms(&["b"])], vec![0, 2], 1, 50));
        assert_ne!(a, MultiPhrasePrefixQuery::query("f", vec![terms(&["a"]), terms(&["b"])], vec![0, 1], 0, 50));
        assert_ne!(a, Query::MatchNone);
    }
}
