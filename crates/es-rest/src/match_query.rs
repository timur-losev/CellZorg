// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/search/MatchQueryParser.java
//     (MatchQueryBuilder: its constructor, createFieldQuery, analyzeTerm,
//     add, analyzeMultiBoolean, analyzePhrase, analyzeMultiPhrase,
//     analyzeGraphBoolean)
//   server/src/main/java/org/elasticsearch/index/mapper/TextFieldMapper.java
//     (TextFieldType.phraseQuery, multiPhraseQuery, checkForPositions;
//     createPhraseQuery)
//
// The query a match or match_phrase query makes of the tokens a text
// field's search analyzer gives: a term query for one token, and for more
// a query shaped by what the analysis did, synonyms stacked at a position
// (SynonymQuery, MultiPhraseQuery) or a token graph (a query per stretch
// of the graph between its articulation points).
//
// Not ported: a phrase over a token graph (analyzeGraphPhrase builds span
// queries), which answers feature_not_supported; the prefix types
// (match_bool_prefix, match_phrase_prefix) and fuzziness, which this
// server's match does not take. Graph queries are never disabled here:
// the one filter that disables them (shingle) is not ported.

use core_analysis_lucene::graph::TokenGraph;
use core_analysis_lucene::Token;
use core_codec_lucene::search::Query;

use crate::dsl::{err, unsupported, DslError};

/// MatchQueryParser.Type, of the types ported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchType {
    Boolean,
    Phrase,
}

/// The text field a match query targets: what MatchQueryBuilder reads of
/// its type.
#[derive(Debug, Clone, Copy)]
pub struct TextField<'a> {
    pub name: &'a str,
    /// TextSearchInfo.hasPositions: the field indexes positions
    pub has_positions: bool,
}

/// MatchQueryBuilder: the query of a text field's tokens, None when there
/// are none (the zero_terms_query decides). `must` is the operator
/// (Occur.MUST for `and`, else SHOULD). A failure the field type throws is
/// the illegal_argument_exception SearchExecutionContext.toQuery wraps.
pub fn field_query(
    field: TextField,
    tokens: &[Token],
    kind: MatchType,
    must: bool,
    auto_generate_synonyms_phrase_query: bool,
) -> Result<Option<Query>, DslError> {
    // the constructor: a field without positions never makes phrases of a
    // multi-word synonym
    let auto_phrase = auto_generate_synonyms_phrase_query && field.has_positions;
    create_field_query(field, tokens, kind, must, auto_phrase)
}

/// MatchQueryBuilder.createFieldQuery(TokenStream, ...)
fn create_field_query(
    field: TextField,
    tokens: &[Token],
    kind: MatchType,
    must: bool,
    auto_phrase: bool,
) -> Result<Option<Query>, DslError> {
    // phase 1: the tokens, the positions and whether any is stacked
    let mut position_count: u64 = 0;
    let mut has_synonyms = false;
    let mut is_graph = false;
    for t in tokens {
        if t.position_increment != 0 {
            position_count += u64::from(t.position_increment);
        } else {
            has_synonyms = true;
        }
        if t.position_length > 1 {
            is_graph = true;
        }
    }
    // phase 2: a term, boolean, or phrase query
    let q = match tokens {
        [] => return Ok(None),
        // analyzeTerm
        [t] => term(field, t),
        _ if is_graph => match kind {
            MatchType::Phrase => {
                return Err(unsupported(format!(
                    "[match_phrase] of a value its analyzer turns into a token graph (a multi-word synonym), on field [{}]",
                    field.name
                )))
            }
            MatchType::Boolean => graph_boolean(field, tokens, must, auto_phrase)?,
        },
        _ if kind == MatchType::Phrase && position_count > 1 => {
            if has_synonyms {
                multi_phrase(field, tokens)?
            } else {
                phrase(field, tokens)?
            }
        }
        // QueryBuilder.analyzeBoolean: one position, with synonyms
        _ if position_count == 1 => Query::synonym(field.name, tokens.iter().map(|t| t.term.as_bytes().to_vec()).collect()),
        _ => multi_boolean(field, tokens, must),
    };
    Ok(Some(q))
}

/// newTermQuery: TextFieldType.termQuery, a TermQuery of an indexed field.
fn term(field: TextField, t: &Token) -> Query {
    Query::Term { field: field.name.to_string(), term: t.term.as_bytes().to_vec() }
}

fn boolean(clauses: Vec<Query>, must: bool) -> Query {
    if must {
        Query::Bool { must: clauses, should: Vec::new(), must_not: Vec::new(), filter: Vec::new() }
    } else {
        Query::Bool { must: Vec::new(), should: clauses, must_not: Vec::new(), filter: Vec::new() }
    }
}

/// add: the query of the terms at one position, a term query for one and
/// a SynonymQuery for more.
fn add(clauses: &mut Vec<Query>, field: TextField, current: &[&Token]) {
    match current {
        [] => {}
        [t] => clauses.push(term(field, t)),
        _ => clauses.push(Query::synonym(field.name, current.iter().map(|t| t.term.as_bytes().to_vec()).collect())),
    }
}

/// analyzeMultiBoolean: a clause per position, with the operator.
fn multi_boolean(field: TextField, tokens: &[Token], must: bool) -> Query {
    let mut clauses = Vec::new();
    let mut current: Vec<&Token> = Vec::new();
    for t in tokens {
        if t.position_increment != 0 {
            add(&mut clauses, field, &current);
            current.clear();
        }
        current.push(t);
    }
    add(&mut clauses, field, &current);
    boolean(clauses, must)
}

/// TextFieldType.checkForPositions
fn check_for_positions(field: TextField, multi: bool) -> Result<(), DslError> {
    if field.has_positions {
        return Ok(());
    }
    Err(err(
        "illegal_argument_exception",
        format!(
            "field:[{}] was indexed without position data; cannot run {}",
            field.name,
            if multi { "MultiPhraseQuery" } else { "PhraseQuery" }
        ),
    ))
}

/// analyzePhrase, TextFieldType.phraseQuery: each term at the position its
/// increments add up to.
fn phrase(field: TextField, tokens: &[Token]) -> Result<Query, DslError> {
    check_for_positions(field, false)?;
    let mut position = -1i32;
    let positions = tokens
        .iter()
        .map(|t| {
            position += t.position_increment as i32;
            position
        })
        .collect();
    Ok(Query::Phrase {
        field: field.name.to_string(),
        terms: tokens.iter().map(|t| t.term.as_bytes().to_vec()).collect(),
        positions,
    })
}

/// analyzeMultiPhrase, TextFieldType.multiPhraseQuery, createPhraseQuery:
/// the terms stacked at a position, at the position the increments add up
/// to.
fn multi_phrase(field: TextField, tokens: &[Token]) -> Result<Query, DslError> {
    check_for_positions(field, true)?;
    let mut terms: Vec<Vec<Vec<u8>>> = Vec::new();
    let mut positions = Vec::new();
    let mut position = -1i32;
    let mut multi_terms: Vec<Vec<u8>> = Vec::new();
    for t in tokens {
        if t.position_increment > 0 && !multi_terms.is_empty() {
            terms.push(std::mem::take(&mut multi_terms));
            positions.push(position);
        }
        position += t.position_increment as i32;
        multi_terms.push(t.term.as_bytes().to_vec());
    }
    terms.push(multi_terms);
    positions.push(position);
    Ok(Query::multi_phrase(field.name, terms, positions))
}

/// A failure of GraphTokenStreamFiniteStrings: an
/// IllegalArgumentException, or the IllegalStateException of a stream
/// starting with a stacked token.
fn graph_failure(reason: String) -> DslError {
    let kind = if reason.starts_with("Malformed") { "illegal_state_exception" } else { "illegal_argument_exception" };
    err(kind, reason)
}

/// analyzeGraphBoolean: a clause, with the operator, per stretch of the
/// graph between two articulation points: the query of each path through a
/// stretch with side paths (a phrase of a multi-word path when the field
/// has positions and auto_generate_synonyms_phrase_query is on), else the
/// terms at its start.
fn graph_boolean(field: TextField, tokens: &[Token], must: bool, auto_phrase: bool) -> Result<Query, DslError> {
    let graph = TokenGraph::new(tokens).map_err(graph_failure)?;
    let points = graph.articulation_points().map_err(graph_failure)?;
    let mut clauses = Vec::new();
    let mut last_state = 0;
    for i in 0..=points.len() {
        let start = last_state;
        let end = points.get(i).copied();
        if let Some(e) = end {
            last_state = e;
        }
        let query_pos = if graph.has_side_path(start) {
            let kind = if auto_phrase { MatchType::Phrase } else { MatchType::Boolean };
            let mut queries = Vec::new();
            for path in graph.finite_strings(start, end).map_err(graph_failure)? {
                if let Some(q) = create_field_query(field, &path, kind, true, auto_phrase)? {
                    queries.push(q);
                }
            }
            Query::graph_synonym(queries)
        } else {
            let terms = graph.terms(start);
            match terms.as_slice() {
                [t] => term(field, t),
                _ => Query::synonym(field.name, terms.iter().map(|t| t.term.as_bytes().to_vec()).collect()),
            }
        };
        clauses.push(query_pos);
    }
    Ok(boolean(clauses, must))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_analysis_lucene::TokenType;

    fn t(term: &str, inc: u32, len: u32) -> Token {
        Token {
            term: term.into(),
            start_offset: 0,
            end_offset: 0,
            position_increment: inc,
            position_length: len,
            token_type: TokenType::Word,
        }
    }

    fn tq(term: &str) -> Query {
        Query::Term { field: "f".into(), term: term.as_bytes().to_vec() }
    }

    const F: TextField = TextField { name: "f", has_positions: true };

    #[test]
    fn stacked_synonyms_make_synonym_queries() {
        let one = [t("hi", 1, 1), t("hello", 0, 1)];
        assert_eq!(
            field_query(F, &one, MatchType::Boolean, false, true).unwrap(),
            Some(Query::Synonym { field: "f".into(), terms: vec![b"hello".to_vec(), b"hi".to_vec()] })
        );
        // a phrase of one position is the same SynonymQuery
        assert_eq!(field_query(F, &one, MatchType::Phrase, false, true).unwrap(), field_query(F, &one, MatchType::Boolean, false, true).unwrap());
        let two = [t("say", 1, 1), t("hi", 1, 1), t("hello", 0, 1)];
        assert_eq!(
            field_query(F, &two, MatchType::Boolean, true, true).unwrap(),
            Some(Query::Bool {
                must: vec![tq("say"), Query::Synonym { field: "f".into(), terms: vec![b"hello".to_vec(), b"hi".to_vec()] }],
                should: vec![],
                must_not: vec![],
                filter: vec![],
            })
        );
        assert_eq!(
            field_query(F, &two, MatchType::Phrase, false, true).unwrap(),
            Some(Query::MultiPhrase {
                field: "f".into(),
                terms: vec![vec![b"say".to_vec()], vec![b"hi".to_vec(), b"hello".to_vec()]],
                positions: vec![0, 1],
            })
        );
        let no_positions = TextField { name: "f", has_positions: false };
        let e = field_query(no_positions, &two, MatchType::Phrase, false, true).unwrap_err();
        assert_eq!(e.reason, "field:[f] was indexed without position data; cannot run MultiPhraseQuery");
    }

    #[test]
    fn graphs_make_a_clause_per_stretch() {
        // "ny city" with ny => new york
        let g = [t("ny", 1, 2), t("new", 0, 1), t("york", 1, 1), t("city", 1, 1)];
        let phrase = Query::Phrase { field: "f".into(), terms: vec![b"new".to_vec(), b"york".to_vec()], positions: vec![0, 1] };
        assert_eq!(
            field_query(F, &g, MatchType::Boolean, false, true).unwrap(),
            Some(Query::Bool {
                must: vec![],
                should: vec![
                    Query::Bool { must: vec![], should: vec![tq("ny"), phrase], must_not: vec![], filter: vec![] },
                    tq("city"),
                ],
                must_not: vec![],
                filter: vec![],
            })
        );
        // without positions, or with auto_generate_synonyms_phrase_query
        // off, a path is a conjunction
        let conj = Query::Bool { must: vec![tq("new"), tq("york")], should: vec![], must_not: vec![], filter: vec![] };
        for (f, auto) in [(TextField { name: "f", has_positions: false }, true), (F, false)] {
            let Some(Query::Bool { should, .. }) = field_query(f, &g, MatchType::Boolean, false, auto).unwrap() else {
                panic!("a boolean query")
            };
            assert_eq!(should[0], Query::Bool { must: vec![], should: vec![tq("ny"), conj.clone()], must_not: vec![], filter: vec![] });
        }
        assert_eq!(field_query(F, &g, MatchType::Phrase, false, true).unwrap_err().kind, "unsupported_query_exception");
    }
}
