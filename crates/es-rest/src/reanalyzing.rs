// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/ReanalyzingTextQuery.java
//     (scansEveryDocument: MATCHED_CLAUSES_SIMILARITY, matchedClausesScorer,
//      walkablePhrase, walkPhraseFreq)
//   server/src/main/java/org/elasticsearch/index/mapper/TextFamilyFieldType.java
//     (answersTextQueryFromValues, toReanalyzingQuery, *QueryFromValues)
//   server/src/main/java/org/elasticsearch/index/mapper/TextFieldMapper.java
//     (TextFieldType.answersFromValues, scansEveryDocument, readingValues)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldValueFetchers.java
//     (fromBinaryDocValues)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (MatchOnlyTextFieldType.toQuery, readingValues)
//
// A text field that indexes no terms in a strictly columnar index answers
// its text queries by reading its values from its doc values and analyzing
// them again with its index analyzer. Every document is read, and the
// query is answered against an index of that document's tokens alone
// (MemoryIndex in the Java code; a map of each token to its positions
// here, which answers the same queries). Nothing weighs a term: a clause
// the document answers scores one, a constant-score clause its boost, so a
// match scores the number of its terms a document holds.
//
// JVM artifact: the MemoryIndex reused between documents and the cache of
// the values read are replaced by a map built per document.
//
// The wrap is applied where each clause is built (string_terms_query and
// the multi-term builders), not once around a whole match query: each
// term clause scores one either way. The difference is a boost inside the
// wrapped query, which MATCHED_CLAUSES_SIMILARITY ignores on a term and a
// clause wrapped alone keeps; the match family builds no such boost.

use std::any::Any;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use core_codec_lucene::multi_term::{RewriteMethod, TermSelector};
use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::search::{BinarySplit, CustomQuery, Query, ReaderRewrite};
use es_data::analysis::NamedAnalyzer;

/// Where a text field that indexes no terms reads its values, and how it
/// analyzes them (FieldValueFetchers.fromBinaryDocValues and the index
/// analyzer with the field's position increment gap).
#[derive(Debug, Clone, PartialEq)]
pub struct Values {
    pub split: BinarySplit,
    pub analyzer: Arc<NamedAnalyzer>,
    pub position_increment_gap: u32,
    /// MatchOnlyTextFieldType.toQuery: the reading query under a
    /// ConstantScoreQuery
    pub constant_score: bool,
}

/// ReanalyzingTextQuery with scansEveryDocument: `query` answered over the
/// tokens of each document's values.
#[derive(Debug)]
pub struct ReanalyzingTextQuery {
    field: String,
    query: Query,
    values: Values,
}

/// TextFamilyFieldType.toReanalyzingQuery: `query`, built as it is over an
/// index of the field's tokens, answered by reading the field's values.
pub fn reading_values(field: &str, query: Query, values: &Values) -> Query {
    match query {
        // a query matching nothing reads nothing (ReanalyzingTextQuery.rewrite)
        Query::MatchNone => Query::MatchNone,
        query => {
            let reading = Query::Custom(CustomQuery(Arc::new(ReanalyzingTextQuery {
                field: field.to_string(),
                query,
                values: values.clone(),
            })));
            match values.constant_score {
                true => Query::ConstantScore(Box::new(reading)),
                false => reading,
            }
        }
    }
}

/// One document's tokens: each term with the positions it holds, positions
/// running on from one value to the next past the analyzer's gap
/// (MemoryIndex.addField of each value).
struct DocTokens {
    positions: HashMap<Vec<u8>, Vec<i32>>,
}

impl DocTokens {
    fn of(values: &[Option<Vec<u8>>], v: &Values) -> DocTokens {
        let mut positions: HashMap<Vec<u8>, Vec<i32>> = HashMap::new();
        let mut position = -1i32;
        let mut first = true;
        for value in values.iter().flatten() {
            if !first {
                position += v.position_increment_gap as i32;
            }
            first = false;
            let analyzed = v.analyzer.analyze(&String::from_utf8_lossy(value));
            for t in analyzed.tokens {
                position += t.position_increment as i32;
                positions.entry(t.term.into_bytes()).or_default().push(position);
            }
            position += analyzed.final_position_increment as i32;
        }
        DocTokens { positions }
    }

    fn has(&self, term: &[u8]) -> bool {
        self.positions.contains_key(term)
    }

    /// Whether the document holds the phrase: a token of each of its
    /// terms (any of a position's alternatives) such that, each taken back
    /// by its offset in the phrase, they lie within `slop` of one another,
    /// a term repeated in the phrase taking a different token each time
    /// (PhraseQuery and MultiPhraseQuery: ExactPhraseMatcher for no slop,
    /// SloppyPhraseMatcher's matchLength <= slop otherwise).
    fn holds_phrase(&self, alternatives: &[Vec<&[u8]>], offsets: &[i32], slop: i32) -> bool {
        // each term's tokens: the token's term and its position less the
        // term's offset in the phrase
        let candidates: Vec<Vec<(&[u8], i32, i32)>> = alternatives
            .iter()
            .zip(offsets)
            .map(|(terms, &offset)| {
                terms
                    .iter()
                    .flat_map(|t| self.positions.get(*t).into_iter().flatten().map(move |&p| (*t, p, p - offset)))
                    .collect()
            })
            .collect();
        if candidates.is_empty() || candidates.iter().any(Vec::is_empty) {
            return false;
        }
        fn assign<'a>(
            candidates: &[Vec<(&'a [u8], i32, i32)>],
            i: usize,
            low: i32,
            slop: i32,
            used: &mut Vec<(&'a [u8], i32)>,
        ) -> bool {
            let Some(here) = candidates.get(i) else { return true };
            for &(term, position, shifted) in here {
                if shifted < low || shifted > low + slop || used.contains(&(term, position)) {
                    continue;
                }
                used.push((term, position));
                if assign(candidates, i + 1, low, slop, used) {
                    return true;
                }
                used.pop();
            }
            false
        }
        // the lowest shifted position of a match is one of the candidates'
        candidates.iter().flatten().any(|&(_, _, low)| assign(&candidates, 0, low, slop.max(0), &mut Vec::new()))
    }

    /// The distinct terms `accepts` takes.
    fn count_matching(&self, accepts: impl Fn(&[u8]) -> bool) -> usize {
        self.positions.keys().filter(|t| accepts(t)).count()
    }
}

fn unsupported(what: &str) -> BoxErr {
    format!("{what} over the values of a text field that indexes no terms is not supported yet").into()
}

/// The score the document's tokens give `query` under
/// MATCHED_CLAUSES_SIMILARITY, None where it does not match: a term-like
/// clause the document holds scores one whatever its boost, a
/// constant-score one its boost; a boolean query sums its scoring clauses.
fn score(query: &Query, doc: &DocTokens, boost: f32) -> Result<Option<f32>, BoxErr> {
    let hit = |b: bool, s: f32| if b { Some(s) } else { None };
    Ok(match query {
        Query::MatchAll => Some(boost),
        Query::MatchNone => None,
        Query::Term { term, .. } | Query::TermWithStates { term, .. } => hit(doc.has(term), 1.0),
        Query::Synonym { terms, .. } => hit(terms.iter().any(|t| doc.has(t)), 1.0),
        Query::TermSet { terms, .. } => hit(terms.iter().any(|t| doc.has(t)), boost),
        Query::Automaton { automaton, binary, .. } => hit(doc.count_matching(|t| automaton.accepts_term(t, *binary)) > 0, boost),
        Query::MultiTerm { terms: TermSelector::Automaton { automaton, binary }, method, .. } => {
            let n = doc.count_matching(|t| automaton.accepts_term(t, *binary));
            match method {
                _ if n == 0 => None,
                RewriteMethod::ConstantScore | RewriteMethod::ConstantScoreBlended | RewriteMethod::ConstantScoreBoolean => {
                    Some(boost)
                }
                // a TermQuery for each term it expands to, one point each
                RewriteMethod::ScoringBoolean => Some(n as f32),
                _ => return Err(unsupported("a multi-term query under a top-terms rewrite")),
            }
        }
        Query::MultiTerm { .. } => return Err(unsupported("a fuzzy query")),
        // a phrase is one clause, held or not (walkablePhrase for an exact
        // one; the index of the document's tokens for a sloppy one)
        Query::Phrase { terms, positions, slop, .. } => {
            let alternatives: Vec<Vec<&[u8]>> = terms.iter().map(|t| vec![t.as_slice()]).collect();
            hit(doc.holds_phrase(&alternatives, positions, *slop), 1.0)
        }
        Query::MultiPhrase { terms, positions, slop, .. } => {
            let alternatives: Vec<Vec<&[u8]>> = terms.iter().map(|ts| ts.iter().map(Vec::as_slice).collect()).collect();
            hit(doc.holds_phrase(&alternatives, positions, *slop), 1.0)
        }
        Query::ConstantScore(inner) => hit(score(inner, doc, 1.0)?.is_some(), boost),
        Query::Boost { query, boost: b } => score(query, doc, boost * b)?,
        Query::DisMax { disjuncts, tie_breaker } => {
            let mut scores = Vec::new();
            for d in disjuncts {
                if let Some(s) = score(d, doc, boost)? {
                    scores.push(s);
                }
            }
            let max = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            match scores.is_empty() {
                true => None,
                false => Some(max + tie_breaker * (scores.iter().sum::<f32>() - max)),
            }
        }
        Query::Bool { must, should, must_not, filter, minimum_should_match } => {
            let mut total = 0f32;
            for q in must {
                match score(q, doc, boost)? {
                    Some(s) => total += s,
                    None => return Ok(None),
                }
            }
            for q in filter {
                if score(q, doc, boost)?.is_none() {
                    return Ok(None);
                }
            }
            for q in must_not {
                if score(q, doc, boost)?.is_some() {
                    return Ok(None);
                }
            }
            let mut matched = 0;
            for q in should {
                if let Some(s) = score(q, doc, boost)? {
                    total += s;
                    matched += 1;
                }
            }
            // without a required clause, one optional clause at least
            let required = must.len() + filter.len();
            let min = if required == 0 { (*minimum_should_match).max(1) } else { *minimum_should_match };
            if (matched as i32) < min || (required == 0 && should.is_empty()) {
                return Ok(None);
            }
            Some(total)
        }
        _ => return Err(unsupported("this query")),
    })
}

impl ReaderRewrite for ReanalyzingTextQuery {
    /// Every document of every segment read, its values analyzed, and
    /// scored as the query asks of its tokens.
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        let mut by_segment: BTreeMap<String, Vec<(i32, f32)>> = BTreeMap::new();
        for leaf in reader.leaves.iter() {
            let Some(per_doc) = self.values.split.values_by_doc(&leaf.seg, &self.field)? else {
                continue;
            };
            let mut docs = Vec::new();
            for (doc, values) in per_doc.iter().enumerate() {
                if values.iter().all(Option::is_none) {
                    continue;
                }
                let tokens = DocTokens::of(values, &self.values);
                if let Some(s) = score(&self.query, &tokens, 1.0)? {
                    docs.push((doc as i32, s));
                }
            }
            if !docs.is_empty() {
                by_segment.insert(leaf.seg.seg_name.clone(), docs);
            }
        }
        Ok(Query::DocScores(Arc::new(by_segment)))
    }

    /// ReanalyzingTextQuery.equals: the query it wraps (the values and the
    /// analyzer are not compared).
    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<ReanalyzingTextQuery>().is_some_and(|o| o.query == self.query)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(values: &[&str]) -> DocTokens {
        let analysis = es_data::analysis::IndexAnalyzers::none();
        let v = Values {
            split: crate::dsl::columnar_split(false),
            analyzer: analysis.analyzer("standard"),
            position_increment_gap: 100,
            constant_score: false,
        };
        let values: Vec<Option<Vec<u8>>> = values.iter().map(|s| Some(s.as_bytes().to_vec())).collect();
        DocTokens::of(&values, &v)
    }

    fn term(t: &str) -> Query {
        Query::Term { field: "f".into(), term: t.as_bytes().to_vec() }
    }

    #[test]
    fn clauses_score_one_each_and_phrases_keep_their_order() {
        let doc = tokens(&["the quick brown fox jumps"]);
        let should = |qs: Vec<Query>| Query::Bool { must: vec![], should: qs, must_not: vec![], filter: vec![], minimum_should_match: 0 };
        assert_eq!(score(&should(vec![term("quick"), term("brown")]), &doc, 1.0).unwrap(), Some(2.0));
        assert_eq!(score(&should(vec![term("quick"), term("nothing")]), &doc, 1.0).unwrap(), Some(1.0));
        assert_eq!(score(&should(vec![term("nothing")]), &doc, 1.0).unwrap(), None);
        // a term ignores the boost; a constant score keeps it
        assert_eq!(score(&Query::Boost { query: Box::new(term("fox")), boost: 3.0 }, &doc, 1.0).unwrap(), Some(1.0));
        let cs = Query::ConstantScore(Box::new(term("fox")));
        assert_eq!(score(&Query::Boost { query: Box::new(cs), boost: 3.0 }, &doc, 1.0).unwrap(), Some(3.0));
        let phrase = |a: &str, b: &str| Query::Phrase {
            field: "f".into(),
            terms: vec![a.as_bytes().to_vec(), b.as_bytes().to_vec()],
            positions: vec![0, 1],
            slop: 0,
        };
        assert_eq!(score(&phrase("quick", "brown"), &doc, 1.0).unwrap(), Some(1.0));
        assert_eq!(score(&phrase("brown", "quick"), &doc, 1.0).unwrap(), None);
        // the gap keeps a phrase from spanning two values
        let two = tokens(&["london heathrow", "airport"]);
        assert_eq!(score(&phrase("heathrow", "airport"), &two, 1.0).unwrap(), None);
        // a slop moves the terms apart or reorders them
        let sloppy = |a: &str, b: &str, slop: i32| Query::Phrase {
            field: "f".into(),
            terms: vec![a.as_bytes().to_vec(), b.as_bytes().to_vec()],
            positions: vec![0, 1],
            slop,
        };
        assert_eq!(score(&sloppy("quick", "fox", 1), &doc, 1.0).unwrap(), Some(1.0));
        assert_eq!(score(&sloppy("quick", "fox", 0), &doc, 1.0).unwrap(), None);
        assert_eq!(score(&sloppy("brown", "quick", 2), &doc, 1.0).unwrap(), Some(1.0));
        assert_eq!(score(&sloppy("brown", "quick", 1), &doc, 1.0).unwrap(), None);
        // a repeated term takes two tokens
        assert_eq!(score(&sloppy("fox", "fox", 5), &doc, 1.0).unwrap(), None);
    }
}
