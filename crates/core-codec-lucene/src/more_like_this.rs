// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 server/src/main/java/org/elasticsearch/common/lucene/search/XMoreLikeThis.java
// Origin license: Apache-2.0 (the file's own header; notices preserved below and in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The file's notices, preserved as they ask:
//   Licensed to the Apache Software Foundation (ASF) under one or more
//   contributor license agreements. See the NOTICE file distributed with
//   this work for additional information regarding copyright ownership.
//   The ASF licenses this file to You under the Apache License, Version 2.0
//   (the "License"); you may not use this file except in compliance with
//   the License. You may obtain a copy of the License at
//   http://www.apache.org/licenses/LICENSE-2.0
//   Unless required by applicable law or agreed to in writing, software
//   distributed under the License is distributed on an "AS IS" BASIS,
//   WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
//   See the License for the specific language governing permissions and
//   limitations under the License.
//   Modifications copyright (C) 2020 Elasticsearch B.V.
//
// XMoreLikeThis, Elasticsearch's fork of Lucene's MoreLikeThis: the terms
// of the liked text (re-tokenized) or of the liked documents' term
// vectors, each scored tf * idf against the index (ClassicSimilarity's
// idf over the reader's top-level document frequency), the best
// `max_query_terms` of them kept and turned into a boolean query of term
// queries.
//
// Contract kept: the words are visited in the iteration order of the
// Java HashMap that counts them, and the field names in that of a Java
// HashSet, and the queue is Lucene's PriorityQueue; together they decide
// which of equally scored terms survive and the order of the clauses (the
// queue's pops, lowest score first), which the sum of a document's score
// follows. JVM artifact: the Reader and TokenStream plumbing; the caller
// hands over the tokens its analyzer produced.

use std::collections::{HashMap, HashSet};

use crate::java_hash::JavaHashSet;
use crate::priority_queue::PriorityQueue;
use crate::reader::{BoxErr, IndexReader};
use crate::search::Query;

/// DEFAULT_MAX_NUM_TOKENS_PARSED: the tokens read from one text.
pub const DEFAULT_MAX_NUM_TOKENS_PARSED: usize = 5000;
pub const DEFAULT_MIN_TERM_FREQ: i32 = 2;
pub const DEFAULT_MIN_DOC_FREQ: i32 = 5;
pub const DEFAULT_MAX_DOC_FREQ: i32 = i32::MAX;
pub const DEFAULT_MIN_WORD_LENGTH: i32 = 0;
pub const DEFAULT_MAX_WORD_LENGTH: i32 = 0;
pub const DEFAULT_MAX_QUERY_TERMS: i32 = 25;

/// One token of a text, as the analyzer gave it: the term and its
/// TermFrequencyAttribute (1 unless a filter set it).
#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub term: String,
    pub term_freq: i32,
}

/// A document's term vector (Fields) as the like and unlike items give
/// it: per field, its terms (in term order) with their frequency in the
/// document.
pub type VectorFields = Vec<(String, Vec<(String, i64)>)>;

/// The term selection parameters (XMoreLikeThis's setters).
#[derive(Debug, Clone, PartialEq)]
pub struct MoreLikeThis {
    pub min_term_freq: i32,
    pub min_doc_freq: i32,
    pub max_doc_freq: i32,
    pub boost: bool,
    pub boost_factor: f32,
    pub field_names: Vec<String>,
    pub min_word_len: i32,
    pub max_word_len: i32,
    pub stop_words: Option<HashSet<String>>,
    pub max_query_terms: i32,
    /// (field, term) pairs never selected (the unlike terms)
    pub skip_terms: Option<HashSet<(String, String)>>,
    /// IndexSearcher.getMaxClauseCount: a clause past it ends the query
    /// (BooleanQuery.Builder.add throws TooManyClauses, caught)
    pub max_clause_count: usize,
}

impl Default for MoreLikeThis {
    fn default() -> Self {
        MoreLikeThis {
            min_term_freq: DEFAULT_MIN_TERM_FREQ,
            min_doc_freq: DEFAULT_MIN_DOC_FREQ,
            max_doc_freq: DEFAULT_MAX_DOC_FREQ,
            boost: false,
            boost_factor: 1.0,
            field_names: vec!["contents".to_string()],
            min_word_len: DEFAULT_MIN_WORD_LENGTH,
            max_word_len: DEFAULT_MAX_WORD_LENGTH,
            stop_words: None,
            max_query_terms: DEFAULT_MAX_QUERY_TERMS,
            skip_terms: None,
            max_clause_count: 1024,
        }
    }
}

/// A word's count, in a map iterated as a Java HashMap of the words is.
#[derive(Default)]
struct TermFreqMap {
    keys: JavaHashSet,
    counts: HashMap<String, i64>,
}

impl TermFreqMap {
    fn add(&mut self, word: &str, initial: i64, increment: i64) {
        match self.counts.get_mut(word) {
            Some(c) => *c += increment,
            None => {
                self.keys.insert(word);
                self.counts.insert(word.to_string(), initial);
            }
        }
    }

    fn len(&self) -> usize {
        self.counts.len()
    }
}

/// ScoreTerm
#[derive(Debug, Clone)]
struct ScoreTerm {
    word: String,
    top_field: String,
    score: f32,
}

/// ClassicSimilarity.idf
fn classic_idf(doc_freq: i64, doc_count: i64) -> f32 {
    (((doc_count + 1) as f64 / (doc_freq + 1) as f64).ln() + 1.0) as f32
}

/// IndexReader.docFreq: the term's document frequency over the leaves
/// (deleted documents included).
fn doc_freq(reader: &mut IndexReader, field: &str, word: &str) -> Result<i64, BoxErr> {
    let mut df = 0i64;
    for leaf in reader.leaves.iter_mut() {
        if let Some(data) = leaf.seg.field_data(field)? {
            if let Some(state) = data.terms.get(word.as_bytes()) {
                df += state.doc_freq as i64;
            }
        }
    }
    Ok(df)
}

impl MoreLikeThis {
    /// like(String fieldName, Reader... readers): the query of the texts,
    /// each given as its tokens (analyzed as `field`).
    pub fn like_texts(&self, reader: &mut IndexReader, field: &str, texts: &[Vec<Token>]) -> Result<Query, BoxErr> {
        let mut words = TermFreqMap::default();
        for tokens in texts {
            self.add_text_term_frequencies(tokens, &mut words, field);
        }
        let queue = self.create_queue(reader, &words, &self.field_names)?;
        let mut should = Vec::new();
        self.add_to_query(queue, &mut should);
        Ok(should_query(should))
    }

    /// like(Fields... likeFields): per field (the fields of every
    /// vector, as a set), the best terms of that field across the vectors.
    pub fn like_fields(&self, reader: &mut IndexReader, like_fields: &[VectorFields]) -> Result<Query, BoxErr> {
        let mut field_names = JavaHashSet::new();
        for fields in like_fields {
            for (name, _) in fields {
                field_names.insert(name);
            }
        }
        let mut should = Vec::new();
        for field in field_names.iter() {
            let mut words = TermFreqMap::default();
            for fields in like_fields {
                if let Some((_, terms)) = fields.iter().find(|(n, _)| n == field) {
                    self.add_vector_term_frequencies(&mut words, terms, field);
                }
            }
            let queue = self.create_queue(reader, &words, &[field.to_string()])?;
            self.add_to_query(queue, &mut should);
        }
        Ok(should_query(should))
    }

    /// addToQuery: the queue's terms, lowest score first, as SHOULD term
    /// queries (boosted relative to the first one when boosting), until
    /// the clause limit.
    fn add_to_query<F: Fn(&ScoreTerm, &ScoreTerm) -> bool>(&self, mut queue: PriorityQueue<ScoreTerm, F>, should: &mut Vec<Query>) {
        let mut best_score = -1f32;
        while let Some(term) = queue.pop() {
            let mut tq = Query::Term { field: term.top_field.clone(), term: term.word.as_bytes().to_vec() };
            if self.boost {
                if best_score == -1.0 {
                    best_score = term.score;
                }
                tq = Query::boosted(tq, self.boost_factor * term.score / best_score);
            }
            if should.len() >= self.max_clause_count {
                break;
            }
            should.push(tq);
        }
    }

    /// createQueue: the words scored tf * idf, the best `limit` of them.
    fn create_queue(
        &self,
        reader: &mut IndexReader,
        words: &TermFreqMap,
        field_names: &[String],
    ) -> Result<PriorityQueue<ScoreTerm, impl Fn(&ScoreTerm, &ScoreTerm) -> bool>, BoxErr> {
        let num_docs = reader.num_docs() as i64;
        let limit = (self.max_query_terms.max(0) as usize).min(words.len());
        let mut queue = PriorityQueue::new(|a: &ScoreTerm, b: &ScoreTerm| a.score < b.score);
        for word in words.keys.iter() {
            let tf = words.counts[word];
            if self.min_term_freq > 0 && tf < self.min_term_freq as i64 {
                continue;
            }
            // the field where the word is in most documents
            let mut top_field = field_names[0].clone();
            let mut doc_freq_max = 0i64;
            for field in field_names {
                let freq = doc_freq(reader, field, word)?;
                if freq > doc_freq_max {
                    top_field = field.clone();
                }
                doc_freq_max = doc_freq_max.max(freq);
            }
            if self.min_doc_freq > 0 && doc_freq_max < self.min_doc_freq as i64 {
                continue;
            }
            if doc_freq_max > self.max_doc_freq as i64 {
                continue;
            }
            if doc_freq_max == 0 {
                continue;
            }
            let idf = classic_idf(doc_freq_max, num_docs);
            // int tf * float idf
            let score = tf as i32 as f32 * idf;
            if queue.len() < limit {
                queue.add(ScoreTerm { word: word.to_string(), top_field, score });
            } else if let Some(top) = queue.top_mut() {
                if top.score < score {
                    *top = ScoreTerm { word: word.to_string(), top_field, score };
                    queue.update_top();
                }
            }
        }
        Ok(queue)
    }

    /// addTermFrequencies(Map, Terms, String): a term vector's terms with
    /// their frequency in the document.
    fn add_vector_term_frequencies(&self, words: &mut TermFreqMap, terms: &[(String, i64)], field: &str) {
        for (term, freq) in terms {
            if self.is_noise_word(term) || self.is_skip_term(Some(field), term) {
                continue;
            }
            words.add(term, *freq, *freq);
        }
    }

    /// addTermFrequencies(Reader, Map, String): the text's tokens, the
    /// first DEFAULT_MAX_NUM_TOKENS_PARSED of them.
    fn add_text_term_frequencies(&self, tokens: &[Token], words: &mut TermFreqMap, field: &str) {
        for token in tokens.iter().take(DEFAULT_MAX_NUM_TOKENS_PARSED) {
            if self.is_noise_word(&token.term) || self.is_skip_term(Some(field), &token.term) {
                continue;
            }
            words.add(&token.term, token.term_freq as i64, token.term_freq as i64);
        }
    }

    /// isNoiseWord: String.length counts UTF-16 units.
    fn is_noise_word(&self, term: &str) -> bool {
        let len = term.encode_utf16().count() as i32;
        if self.min_word_len > 0 && len < self.min_word_len {
            return true;
        }
        if self.max_word_len > 0 && len > self.max_word_len {
            return true;
        }
        self.stop_words.as_ref().is_some_and(|s| s.contains(term))
    }

    fn is_skip_term(&self, field: Option<&str>, value: &str) -> bool {
        match (field, &self.skip_terms) {
            (Some(f), Some(skip)) => skip.contains(&(f.to_string(), value.to_string())),
            _ => false,
        }
    }
}

/// A BooleanQuery of SHOULD clauses.
fn should_query(should: Vec<Query>) -> Query {
    Query::Bool { must: Vec::new(), should, must_not: Vec::new(), filter: Vec::new(), minimum_should_match: 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idf_is_classic() {
        assert_eq!(classic_idf(1, 3), ((4.0f64 / 2.0).ln() + 1.0) as f32);
    }

    #[test]
    fn noise_words_count_utf16_units() {
        let mlt = MoreLikeThis { min_word_len: 2, max_word_len: 3, ..MoreLikeThis::default() };
        assert!(mlt.is_noise_word("a"));
        assert!(!mlt.is_noise_word("ab"));
        // one code point, two UTF-16 units
        assert!(!mlt.is_noise_word("\u{1F600}"));
        assert!(mlt.is_noise_word("abcd"));
    }

    #[test]
    fn text_tokens_are_counted_up_to_the_parse_limit() {
        let mlt = MoreLikeThis::default();
        let mut words = TermFreqMap::default();
        let tokens: Vec<Token> =
            (0..DEFAULT_MAX_NUM_TOKENS_PARSED + 10).map(|_| Token { term: "w".into(), term_freq: 1 }).collect();
        mlt.add_text_term_frequencies(&tokens, &mut words, "f");
        assert_eq!(words.counts["w"], DEFAULT_MAX_NUM_TOKENS_PARSED as i64);
    }

    #[test]
    fn skip_terms_are_per_field() {
        let mut skip = HashSet::new();
        skip.insert(("f".to_string(), "x".to_string()));
        let mlt = MoreLikeThis { skip_terms: Some(skip), ..MoreLikeThis::default() };
        assert!(mlt.is_skip_term(Some("f"), "x"));
        assert!(!mlt.is_skip_term(Some("g"), "x"));
        assert!(!mlt.is_skip_term(None, "x"));
    }
}
