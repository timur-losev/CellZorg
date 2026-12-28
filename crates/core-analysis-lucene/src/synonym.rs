// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/synonym/{SynonymMap,SolrSynonymParser,
//     WordnetSynonymParser,SynonymFilter,SynonymGraphFilter}.java
//   lucene/core/src/java/org/apache/lucene/util/RollingBuffer.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Synonyms: the map from input phrases to output phrases, the parsers of
// the Solr and WordNet rule formats, and the two filters that apply a map
// to a token stream (SynonymFilter, which flattens multi-word outputs onto
// the positions after the match, and SynonymGraphFilter, which emits them
// as side paths of a token graph).
//
// JVM artifacts replaced, each with what it decided kept:
// - The map's FST over the input phrases' code points, whose outputs are
//   vInt-encoded (count << 1 | !includeOrig, then the ords), is a code
//   point trie whose final nodes hold the keep-original flag and the ords.
//   The filters walk it as they walk the FST: code point by code point,
//   through the WORD_SEPARATOR arc between words, keeping the longest
//   match; the trie accepts exactly the FST's inputs.
// - The BytesRefHash of output phrases is a vector in insertion order, so
//   the ords are the same; the keys' build order (sorted for the FST) is not
//   observable.
// - Captured attribute states are Token clones and the attribute source is
//   the filter's current token; a cleared token is Token's defaults.
// - SynonymGraphFilter's RollingBuffer (a forever-growing array over reused
//   instances) is a vector by absolute position: a value is analyzed whole.
// SynonymFilter's two ring buffers are kept as they are, size included: the
// slot a pending output lands in decides which input token it is emitted
// with.

use std::collections::{HashMap, VecDeque};

use crate::standard::{Analyzed, Token, TokenType};

/// SynonymMap.WORD_SEPARATOR: separates the words of a phrase.
pub const WORD_SEPARATOR: char = '\u{0}';

/// What an input phrase maps to: whether the matched input is kept, and
/// the ords of the output phrases in the order they were added
/// (deduplicated when the builder dedups).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Output {
    keep_orig: bool,
    ords: Vec<u32>,
}

/// SynonymMap: input phrases to output phrases, words separated by
/// WORD_SEPARATOR.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SynonymMap {
    /// the trie's arcs, (node, code point) -> node; the root is node 0
    arcs: HashMap<(u32, char), u32>,
    /// the final nodes (the input phrases' ends) and their outputs
    finals: HashMap<u32, Output>,
    /// the output phrases by ord
    words: Vec<String>,
    /// maxHorizontalContext: the most words of any input or output phrase
    pub max_horizontal_context: usize,
}

impl SynonymMap {
    /// Whether the map has no rules: its FST is null, and Elasticsearch
    /// then leaves the stream as it is instead of filtering it.
    pub fn is_empty(&self) -> bool {
        self.finals.is_empty()
    }

    fn step(&self, node: u32, c: char) -> Option<u32> {
        self.arcs.get(&(node, c)).copied()
    }

    /// The node after every code point of a term, or None where the trie
    /// has no arc (findTargetArc returning null).
    fn walk(&self, node: u32, term: &str) -> Option<u32> {
        term.chars().try_fold(node, |n, c| self.step(n, c))
    }

    fn output(&self, node: u32) -> Option<&Output> {
        self.finals.get(&node)
    }

    /// The words of an output phrase.
    fn phrase(&self, ord: u32) -> Vec<&str> {
        self.words[ord as usize].split(WORD_SEPARATOR).collect()
    }
}

/// SynonymMap.Builder: collects phrase -> phrase mappings.
#[derive(Debug, Default)]
pub struct SynonymMapBuilder {
    /// workingSet: each input phrase's includeOrig (OR of its adds) and
    /// output ords in add order
    working: HashMap<String, (bool, Vec<u32>)>,
    word_ords: HashMap<String, u32>,
    words: Vec<String>,
    max_horizontal_context: usize,
    dedup: bool,
}

/// countWords: one more than the separators.
fn count_words(phrase: &str) -> usize {
    1 + phrase.chars().filter(|&c| c == WORD_SEPARATOR).count()
}

impl SynonymMapBuilder {
    /// Builder(dedup): with dedup, an output added twice for one input is
    /// kept once.
    pub fn new(dedup: bool) -> SynonymMapBuilder {
        SynonymMapBuilder { dedup, ..Default::default() }
    }

    /// Builder.add: a mapping from an input phrase to an output phrase;
    /// the IllegalArgumentException's message for an empty phrase.
    pub fn add(&mut self, input: &str, output: &str, include_orig: bool) -> Result<(), String> {
        let num_input_words = count_words(input);
        let num_output_words = count_words(output);
        // numInputWords and numOutputWords are at least 1: their checks
        // never fail
        if input.is_empty() {
            return Err("input.length must be > 0 (got 0)".into());
        }
        if output.is_empty() {
            return Err("output.length must be > 0 (got 0)".into());
        }
        let ord = match self.word_ords.get(output) {
            Some(&ord) => ord,
            None => {
                let ord = self.words.len() as u32;
                self.words.push(output.to_string());
                self.word_ords.insert(output.to_string(), ord);
                ord
            }
        };
        let entry = self.working.entry(input.to_string()).or_insert((false, Vec::new()));
        entry.1.push(ord);
        entry.0 |= include_orig;
        self.max_horizontal_context = self.max_horizontal_context.max(num_input_words).max(num_output_words);
        Ok(())
    }

    /// Builder.build
    pub fn build(self) -> SynonymMap {
        let mut map = SynonymMap {
            words: self.words,
            max_horizontal_context: self.max_horizontal_context,
            ..SynonymMap::default()
        };
        let mut next_node = 1u32;
        for (input, (include_orig, ords)) in self.working {
            let mut node = 0u32;
            for c in input.chars() {
                node = *map.arcs.entry((node, c)).or_insert_with(|| {
                    next_node += 1;
                    next_node - 1
                });
            }
            let ords = if self.dedup {
                let mut kept: Vec<u32> = Vec::with_capacity(ords.len());
                for ord in ords {
                    if !kept.contains(&ord) {
                        kept.push(ord);
                    }
                }
                kept
            } else {
                ords
            };
            map.finals.insert(node, Output { keep_orig: include_orig, ords });
        }
        map
    }
}

/// What a parser feeds: SynonymMap.Parser's analyze and Builder's add, which
/// a parser's subclass may override (Elasticsearch's lenient parsers do).
pub trait RuleSink {
    /// Parser.analyze: a rule's phrase as the analyzer's words, or the
    /// IllegalArgumentException's message.
    fn analyze(&mut self, text: &str) -> Result<String, String>;
    /// Builder.add
    fn add(&mut self, input: &str, output: &str, include_orig: bool) -> Result<(), String>;
}

/// SynonymMap.Parser.analyze over the analyzer's tokens of a phrase: the
/// terms joined by WORD_SEPARATOR. Every token must have a term and follow
/// the one before it directly, and one must be left.
pub fn analyze_phrase(text: &str, analyzed: &Analyzed) -> Result<String, String> {
    let mut out = String::new();
    for t in &analyzed.tokens {
        if t.term.is_empty() {
            return Err(format!("term: {text} analyzed to a zero-length token"));
        }
        if t.position_increment != 1 {
            return Err(format!(
                "term: {text} analyzed to a token ({}) with position increment != 1 (got: {})",
                t.term, t.position_increment
            ));
        }
        if !out.is_empty() {
            out.push(WORD_SEPARATOR);
        }
        out.push_str(&t.term);
    }
    if out.is_empty() {
        return Err(format!("term: {text} was completely eliminated by analyzer"));
    }
    Ok(out)
}

/// Why rules did not parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleError {
    /// ParseException("Invalid synonym rule at line N"), caused by an
    /// IllegalArgumentException with this message
    Invalid { line: usize, cause: String },
    /// StringIndexOutOfBoundsException: WordnetSynonymParser's substring of
    /// a line too short or without its quotes
    IndexOutOfBounds(String),
}

/// BufferedReader.readLine over a text: lines end at \n, \r or \r\n; a
/// terminator at the end starts no further line.
fn java_lines(s: &str) -> Vec<&str> {
    let b = s.as_bytes();
    let mut lines = Vec::new();
    let (mut start, mut i) = (0, 0);
    while i < b.len() {
        match b[i] {
            b'\n' => {
                lines.push(&s[start..i]);
                i += 1;
                start = i;
            }
            b'\r' => {
                lines.push(&s[start..i]);
                i += 1;
                if b.get(i) == Some(&b'\n') {
                    i += 1;
                }
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < b.len() {
        lines.push(&s[start..]);
    }
    lines
}

/// String.trim: chars up to U+0020 cut from both ends.
fn java_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c <= ' ')
}

/// SolrSynonymParser.split: the parts between separators (empty parts
/// dropped); a backslash keeps itself and the char after it from being
/// read as a separator.
fn split(s: &str, separator: &str) -> Vec<String> {
    let mut list = Vec::new();
    let mut sb = String::new();
    let mut rest = s;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix(separator) {
            if !sb.is_empty() {
                list.push(std::mem::take(&mut sb));
            }
            rest = after;
            continue;
        }
        let mut chars = rest.chars();
        let ch = chars.next().expect("not empty");
        if ch == '\\' {
            sb.push(ch);
            match chars.next() {
                Some(next) => sb.push(next),
                // a trailing backslash ends the text
                None => break,
            }
        } else {
            sb.push(ch);
        }
        rest = chars.as_str();
    }
    if !sb.is_empty() {
        list.push(sb);
    }
    list
}

/// SolrSynonymParser.unescape: a backslash before a char gives the char.
fn unescape(s: &str) -> String {
    if !s.contains('\\') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek().is_some() {
            out.push(chars.next().expect("peeked"));
        } else {
            out.push(ch);
        }
    }
    out
}

/// SolrSynonymParser.parse: one rule a line, `#` lines and empty lines
/// skipped. `a, b => c, d` maps each input to each output without the
/// original; `a, b, c` maps every word to every other one, keeping the
/// original (expand), or each to the first one, without it.
pub fn parse_solr(rules: &str, expand: bool, sink: &mut dyn RuleSink) -> Result<(), RuleError> {
    let mut line_number = 0;
    solr_rules(rules, expand, sink, &mut line_number).map_err(|cause| RuleError::Invalid { line: line_number, cause })
}

fn analyze_all(parts: &[String], sink: &mut dyn RuleSink) -> Result<Vec<String>, String> {
    parts.iter().map(|p| sink.analyze(java_trim(&unescape(p)))).collect()
}

fn solr_rules(rules: &str, expand: bool, sink: &mut dyn RuleSink, line_number: &mut usize) -> Result<(), String> {
    for line in java_lines(rules) {
        *line_number += 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let sides = split(line, "=>");
        if sides.len() > 1 {
            if sides.len() != 2 {
                return Err("more than one explicit mapping specified on the same line".into());
            }
            let inputs = analyze_all(&split(&sides[0], ","), sink)?;
            let outputs = analyze_all(&split(&sides[1], ","), sink)?;
            for input in &inputs {
                for output in &outputs {
                    sink.add(input, output, false)?;
                }
            }
        } else {
            let inputs = analyze_all(&split(line, ","), sink)?;
            add_group(&inputs, expand, sink)?;
        }
    }
    Ok(())
}

/// The mappings of a group of equivalent phrases: all pairs keeping the
/// original (expand), or each to the first one without it (which, mapping
/// the first one to itself, makes its token a SYNONYM).
fn add_group(group: &[String], expand: bool, sink: &mut dyn RuleSink) -> Result<(), String> {
    if expand {
        for (i, a) in group.iter().enumerate() {
            for (j, b) in group.iter().enumerate() {
                if i != j {
                    sink.add(a, b, true)?;
                }
            }
        }
    } else {
        for a in group {
            sink.add(a, &group[0], false)?;
        }
    }
    Ok(())
}

/// String.substring over UTF-16 units, failing as Java's bounds check.
fn utf16_substring(units: &[u16], begin: i64, end: i64) -> Result<String, RuleError> {
    let len = units.len() as i64;
    if begin < 0 || begin > end || end > len {
        return Err(RuleError::IndexOutOfBounds(format!("Range [{begin}, {end}) out of bounds for length {len}")));
    }
    Ok(String::from_utf16_lossy(&units[begin as usize..end as usize]))
}

/// WordnetSynonymParser.parse: prolog `s(synset_id,w_num,'word',...)`
/// lines; the words of consecutive lines with one synset id (chars 2 to
/// 11) are a group.
pub fn parse_wordnet(rules: &str, expand: bool, sink: &mut dyn RuleSink) -> Result<(), RuleError> {
    let mut line_number = 0;
    let mut last_synset_id = String::new();
    let mut synset: Vec<String> = Vec::new();
    let invalid = |line: usize| move |cause: String| RuleError::Invalid { line, cause };
    for line in java_lines(rules) {
        line_number += 1;
        let units: Vec<u16> = line.encode_utf16().collect();
        let synset_id = utf16_substring(&units, 2, 11)?;
        if synset_id != last_synset_id {
            add_wordnet_synset(&synset, expand, sink).map_err(invalid(line_number))?;
            synset.clear();
        }
        // parseSynonym: between the first and the last quote, '' for '
        let start = units.iter().position(|&u| u == u16::from(b'\'')).map_or(0, |i| i as i64 + 1);
        let end = units.iter().rposition(|&u| u == u16::from(b'\'')).map_or(-1, |i| i as i64);
        let text = utf16_substring(&units, start, end)?.replace("''", "'");
        synset.push(sink.analyze(&text).map_err(invalid(line_number))?);
        last_synset_id = synset_id;
    }
    add_wordnet_synset(&synset, expand, sink).map_err(invalid(line_number))
}

fn add_wordnet_synset(synset: &[String], expand: bool, sink: &mut dyn RuleSink) -> Result<(), String> {
    if synset.len() <= 1 {
        return Ok(());
    }
    add_group(synset, expand, sink)
}

/// A cleared token (clearAttributes) with a synonym's term.
fn synonym_token(term: String, start_offset: usize, end_offset: usize) -> Token {
    Token {
        term,
        start_offset,
        end_offset,
        position_increment: 1,
        position_length: 1,
        token_type: TokenType::Synonym,
        keyword: false,
        payload: None,
        morph: None,
    }
}

// ---------------------------------------------------------------------
// SynonymGraphFilter

/// SynonymGraphFilter(input, map, ignoreCase=false): at each token, the
/// longest phrase the map has; its outputs are side paths from the match's
/// first position to the position after it, before the matched tokens when
/// they are kept, and each output token spans the match's offsets.
pub fn synonym_graph_filter(input: Analyzed, map: &SynonymMap) -> Analyzed {
    let Analyzed { tokens, final_offset, final_position_increment, .. } = input;
    let mut filter = GraphFilter {
        map,
        input: tokens.into_iter(),
        att: synonym_token(String::new(), 0, 0),
        output_buffer: VecDeque::new(),
        next_node_out: 0,
        last_node_out: -1,
        live_token: false,
        match_start_offset: -1,
        match_end_offset: -1,
        finished: false,
        lookahead_next_read: 0,
        lookahead_next_write: 0,
        lookahead: Vec::new(),
    };
    let mut tokens = Vec::new();
    while let Some(t) = filter.increment_token() {
        tokens.push(t);
    }
    // end(): the input's
    Analyzed { tokens, final_offset, final_position_increment, exhausted: None }
}

/// BufferedInputToken
#[derive(Debug, Clone, Default)]
struct BufferedInputToken {
    term: String,
    state: Option<Token>,
    start_offset: i64,
    end_offset: i64,
}

/// BufferedOutputToken: an input token (its state) or a synonym's word,
/// between two graph nodes.
#[derive(Debug, Clone)]
struct BufferedOutputToken {
    state: Option<Token>,
    term: String,
    start_node: i64,
    end_node: i64,
}

struct GraphFilter<'a> {
    map: &'a SynonymMap,
    input: std::vec::IntoIter<Token>,
    /// the attributes
    att: Token,
    output_buffer: VecDeque<BufferedOutputToken>,
    next_node_out: i64,
    last_node_out: i64,
    live_token: bool,
    match_start_offset: i64,
    match_end_offset: i64,
    finished: bool,
    lookahead_next_read: usize,
    lookahead_next_write: usize,
    /// the RollingBuffer by absolute position; getMaxPos is its last index
    lookahead: Vec<BufferedInputToken>,
}

impl GraphFilter<'_> {
    fn increment_token(&mut self) -> Option<Token> {
        if !self.output_buffer.is_empty() {
            // pending outputs of a prior match
            self.release_buffered_token();
            return Some(self.att.clone());
        }
        if self.parse() {
            self.release_buffered_token();
            return Some(self.att.clone());
        }
        if self.lookahead_next_read == self.lookahead_next_write {
            // parse pulled one token that starts no match: it goes out live
            if self.finished {
                return None;
            }
            self.live_token = false;
        } else {
            // replay a token buffered by an earlier parse's lookahead
            let token = &self.lookahead[self.lookahead_next_read];
            self.lookahead_next_read += 1;
            self.att = token.state.clone().expect("a buffered token is captured");
        }
        self.last_node_out += i64::from(self.att.position_increment);
        self.next_node_out = self.last_node_out + i64::from(self.att.position_length);
        Some(self.att.clone())
    }

    fn release_buffered_token(&mut self) {
        let token = self.output_buffer.pop_front().expect("a buffered output");
        match token.state {
            // an original input token (keepOrig)
            Some(state) => self.att = state,
            None => {
                self.att = synonym_token(token.term, self.match_start_offset as usize, self.match_end_offset as usize);
            }
        }
        self.att.position_increment = (token.start_node - self.last_node_out) as u32;
        self.last_node_out = token.start_node;
        self.att.position_length = (token.end_node - token.start_node) as u32;
    }

    fn max_pos(&self) -> i64 {
        self.lookahead.len() as i64 - 1
    }

    /// Scans the next input token(s) for a match; true when one is found
    /// (and its tokens are buffered).
    fn parse(&mut self) -> bool {
        let mut match_node: Option<u32> = None;
        let mut match_input_length = 0usize;
        let mut node = 0u32;
        let mut match_length = 0usize;
        let mut do_final_capture = false;
        let mut lookahead_upto = self.lookahead_next_read;
        self.match_start_offset = -1;
        loop {
            let term: String;
            let input_end_offset: i64;
            if lookahead_upto as i64 <= self.max_pos() {
                let token = &self.lookahead[lookahead_upto];
                lookahead_upto += 1;
                term = token.term.clone();
                input_end_offset = token.end_offset;
                if self.match_start_offset == -1 {
                    self.match_start_offset = token.start_offset;
                }
            } else {
                if self.finished {
                    break;
                }
                match self.input.next() {
                    Some(t) => {
                        self.att = t;
                        self.live_token = true;
                        term = self.att.term.clone();
                        if self.match_start_offset == -1 {
                            self.match_start_offset = self.att.start_offset as i64;
                        }
                        input_end_offset = self.att.end_offset as i64;
                        lookahead_upto += 1;
                    }
                    None => {
                        self.finished = true;
                        break;
                    }
                }
            }
            match_length += 1;
            match self.map.walk(node, &term) {
                Some(n) => node = n,
                None => break,
            }
            if self.map.output(node).is_some() {
                match_node = Some(node);
                match_input_length = match_length;
                self.match_end_offset = input_end_offset;
            }
            match self.map.step(node, WORD_SEPARATOR) {
                // no longer phrase can match here
                None => break,
                Some(n) => {
                    node = n;
                    do_final_capture = true;
                    if self.live_token {
                        self.capture();
                    }
                }
            }
        }
        if do_final_capture && self.live_token && !self.finished {
            // the last token pulled, once any before it was captured
            self.capture();
        }
        let Some(match_node) = match_node else { return false };
        if self.live_token {
            // a one-token match: buffer it now
            self.capture();
        }
        self.buffer_output_tokens(match_node, match_input_length);
        self.lookahead_next_read += match_input_length;
        true
    }

    /// The graph fragment of a match: each output's first word from the
    /// start node, then the first matched token when kept (offsets must not
    /// go backwards), then the rest of each output's path and of the kept
    /// input's, all ending at one end node.
    fn buffer_output_tokens(&mut self, match_node: u32, match_input_length: usize) {
        let output = self.map.output(match_node).expect("a final node").clone();
        let keep_orig = output.keep_orig;
        let mut total_path_nodes: i64 = if keep_orig { match_input_length as i64 - 1 } else { 0 };
        let paths: Vec<Vec<String>> = output
            .ords
            .iter()
            .map(|&ord| self.map.phrase(ord).into_iter().map(String::from).collect())
            .collect();
        for path in &paths {
            total_path_nodes += path.len() as i64 - 1;
        }
        let start_node = self.next_node_out;
        let end_node = start_node + total_path_nodes + 1;
        let mut new_node_count: i64 = 0;
        for path in &paths {
            let path_end_node = if path.len() == 1 {
                end_node
            } else {
                let e = self.next_node_out + new_node_count + 1;
                new_node_count += path.len() as i64 - 1;
                e
            };
            self.output_buffer.push_back(BufferedOutputToken {
                state: None,
                term: path[0].clone(),
                start_node,
                end_node: path_end_node,
            });
        }
        if keep_orig {
            let token = &self.lookahead[self.lookahead_next_read];
            let input_end_node =
                if match_input_length == 1 { end_node } else { self.next_node_out + new_node_count + 1 };
            self.output_buffer.push_back(BufferedOutputToken {
                state: token.state.clone(),
                term: token.term.clone(),
                start_node,
                end_node: input_end_node,
            });
        }
        self.next_node_out = end_node;
        for (path_id, path) in paths.iter().enumerate() {
            if path.len() > 1 {
                let mut last_node = self.output_buffer[path_id].end_node;
                for word in &path[1..path.len() - 1] {
                    self.output_buffer.push_back(BufferedOutputToken {
                        state: None,
                        term: word.clone(),
                        start_node: last_node,
                        end_node: last_node + 1,
                    });
                    last_node += 1;
                }
                self.output_buffer.push_back(BufferedOutputToken {
                    state: None,
                    term: path[path.len() - 1].clone(),
                    start_node: last_node,
                    end_node,
                });
            }
        }
        if keep_orig && match_input_length > 1 {
            let mut last_node = self.output_buffer[paths.len()].end_node;
            for i in 1..match_input_length - 1 {
                let token = &self.lookahead[self.lookahead_next_read + i];
                self.output_buffer.push_back(BufferedOutputToken {
                    state: token.state.clone(),
                    term: token.term.clone(),
                    start_node: last_node,
                    end_node: last_node + 1,
                });
                last_node += 1;
            }
            let token = &self.lookahead[self.lookahead_next_read + match_input_length - 1];
            self.output_buffer.push_back(BufferedOutputToken {
                state: token.state.clone(),
                term: token.term.clone(),
                start_node: last_node,
                end_node,
            });
        }
    }

    /// Buffers the current input token in the lookahead.
    fn capture(&mut self) {
        self.live_token = false;
        let pos = self.lookahead_next_write;
        self.lookahead_next_write += 1;
        if self.lookahead.len() <= pos {
            self.lookahead.resize_with(pos + 1, BufferedInputToken::default);
        }
        self.lookahead[pos] = BufferedInputToken {
            term: self.att.term.clone(),
            state: Some(self.att.clone()),
            start_offset: self.att.start_offset as i64,
            end_offset: self.att.end_offset as i64,
        };
    }
}

// ---------------------------------------------------------------------
// SynonymFilter

/// SynonymFilter(input, map, ignoreCase=false): at each token, the longest
/// phrase the map has; the outputs' words are stacked on the positions from
/// the match's first one on, after the input token at each (kept when the
/// rule keeps the original or the token is not matched).
pub fn synonym_filter(input: Analyzed, map: &SynonymMap) -> Analyzed {
    let Analyzed { tokens, final_offset, final_position_increment, .. } = input;
    // 1+ so that a full lookahead differs from an empty buffer
    let roll_buffer_size = 1 + map.max_horizontal_context;
    let mut filter = LegacyFilter {
        map,
        input: tokens.into_iter(),
        att: synonym_token(String::new(), 0, 0),
        roll_buffer_size,
        future_inputs: vec![PendingInput::default(); roll_buffer_size],
        future_outputs: vec![PendingOutputs::default(); roll_buffer_size],
        input_skip_count: 0,
        next_write: 0,
        next_read: 0,
        finished: false,
        last_start_offset: 0,
        last_end_offset: 0,
    };
    let mut tokens = Vec::new();
    while let Some(t) = filter.increment_token() {
        tokens.push(t);
    }
    Analyzed { tokens, final_offset, final_position_increment, exhausted: None }
}

/// PendingInput: a buffered input token at a future position.
#[derive(Debug, Clone)]
struct PendingInput {
    term: String,
    state: Option<Token>,
    keep_orig: bool,
    matched: bool,
    consumed: bool,
    start_offset: usize,
    end_offset: usize,
}

impl Default for PendingInput {
    fn default() -> PendingInput {
        PendingInput {
            term: String::new(),
            state: None,
            keep_orig: false,
            matched: false,
            consumed: true,
            start_offset: 0,
            end_offset: 0,
        }
    }
}

impl PendingInput {
    /// reset: the term and offsets stay
    fn reset(&mut self) {
        self.state = None;
        self.consumed = true;
        self.keep_orig = false;
        self.matched = false;
    }
}

/// PendingOutputs: the synonym words pending at one future position.
#[derive(Debug, Clone)]
struct PendingOutputs {
    outputs: Vec<String>,
    /// -1: the end offset of the input token at the position
    end_offsets: Vec<i64>,
    pos_lengths: Vec<u32>,
    upto: usize,
    count: usize,
    pos_incr: u32,
    last_end_offset: i64,
    last_pos_length: u32,
}

impl Default for PendingOutputs {
    fn default() -> PendingOutputs {
        PendingOutputs {
            outputs: Vec::new(),
            end_offsets: Vec::new(),
            pos_lengths: Vec::new(),
            upto: 0,
            count: 0,
            pos_incr: 1,
            last_end_offset: 0,
            last_pos_length: 0,
        }
    }
}

impl PendingOutputs {
    fn reset(&mut self) {
        self.upto = 0;
        self.count = 0;
        self.pos_incr = 1;
    }

    fn pull_next(&mut self) -> String {
        self.last_end_offset = self.end_offsets[self.upto];
        self.last_pos_length = self.pos_lengths[self.upto];
        let result = self.outputs[self.upto].clone();
        self.upto += 1;
        self.pos_incr = 0;
        if self.upto == self.count {
            self.reset();
        }
        result
    }

    fn add(&mut self, output: &str, end_offset: i64, pos_length: u32) {
        if self.count < self.outputs.len() {
            self.outputs[self.count] = output.to_string();
            self.end_offsets[self.count] = end_offset;
            self.pos_lengths[self.count] = pos_length;
        } else {
            self.outputs.push(output.to_string());
            self.end_offsets.push(end_offset);
            self.pos_lengths.push(pos_length);
        }
        self.count += 1;
    }
}

struct LegacyFilter<'a> {
    map: &'a SynonymMap,
    input: std::vec::IntoIter<Token>,
    att: Token,
    roll_buffer_size: usize,
    future_inputs: Vec<PendingInput>,
    future_outputs: Vec<PendingOutputs>,
    /// how many future input tokens are already matched (greedy matching
    /// does not match from them again)
    input_skip_count: usize,
    next_write: usize,
    next_read: usize,
    finished: bool,
    last_start_offset: usize,
    last_end_offset: usize,
}

impl LegacyFilter<'_> {
    fn roll_incr(&self, count: usize) -> usize {
        let next = count + 1;
        if next == self.roll_buffer_size {
            0
        } else {
            next
        }
    }

    fn capture(&mut self) {
        let slot = &mut self.future_inputs[self.next_write];
        slot.state = Some(self.att.clone());
        slot.consumed = false;
        slot.term = self.att.term.clone();
        self.next_write = self.roll_incr(self.next_write);
    }

    /// Locates the match at the current position and buffers its outputs.
    /// A token pulled and not captured stays in the attributes for the
    /// caller to pass on.
    fn parse(&mut self) {
        let mut cur_next_read = self.next_read;
        let mut match_node: Option<u32> = None;
        let mut match_input_length = 0usize;
        let mut match_end_offset: i64 = -1;
        let mut node = 0u32;
        let mut token_count = 0usize;
        loop {
            let term: String;
            let input_end_offset: i64;
            if cur_next_read == self.next_write {
                if self.finished {
                    break;
                }
                match self.input.next() {
                    Some(t) => {
                        self.att = t;
                        term = self.att.term.clone();
                        let (start, end) = (self.att.start_offset, self.att.end_offset);
                        let slot = &mut self.future_inputs[self.next_write];
                        slot.start_offset = start;
                        slot.end_offset = end;
                        self.last_start_offset = start;
                        self.last_end_offset = end;
                        input_end_offset = end as i64;
                        if self.next_read != self.next_write {
                            self.capture();
                        } else {
                            self.future_inputs[self.next_write].consumed = false;
                        }
                    }
                    None => {
                        self.finished = true;
                        break;
                    }
                }
            } else {
                let slot = &self.future_inputs[cur_next_read];
                term = slot.term.clone();
                input_end_offset = slot.end_offset as i64;
            }
            token_count += 1;
            match self.map.walk(node, &term) {
                Some(n) => node = n,
                None => break,
            }
            if self.map.output(node).is_some() {
                match_node = Some(node);
                match_input_length = token_count;
                match_end_offset = input_end_offset;
            }
            match self.map.step(node, WORD_SEPARATOR) {
                None => break,
                Some(n) => {
                    node = n;
                    if self.next_read == self.next_write {
                        self.capture();
                    }
                }
            }
            cur_next_read = self.roll_incr(cur_next_read);
        }
        if self.next_read == self.next_write && !self.finished {
            // the token pulled was not captured: skip its slot
            self.next_write = self.roll_incr(self.next_write);
        }
        if let Some(n) = match_node {
            self.input_skip_count = match_input_length;
            self.add_output(n, match_input_length, match_end_offset);
        } else if self.next_read != self.next_write {
            // no match: still skip the current token before matching again
            self.input_skip_count = 1;
        }
    }

    /// Interleaves the outputs' words onto the future positions.
    fn add_output(&mut self, match_node: u32, match_input_length: usize, match_end_offset: i64) {
        let output = self.map.output(match_node).expect("a final node").clone();
        let keep_orig = output.keep_orig;
        for ord in output.ords {
            let words = self.map.phrase(ord);
            let single = words.len() == 1;
            let mut output_upto = self.next_read;
            for word in words {
                let (end_offset, pos_len) = if single {
                    // one output word: it ends where the match does
                    (match_end_offset, if keep_orig { match_input_length as u32 } else { 1 })
                } else {
                    // several: each takes the end offset of the input
                    // token it overlaps
                    (-1, 1)
                };
                self.future_outputs[output_upto].add(word, end_offset, pos_len);
                output_upto = self.roll_incr(output_upto);
            }
        }
        let mut upto = self.next_read;
        for _ in 0..match_input_length {
            let slot = &mut self.future_inputs[upto];
            slot.keep_orig |= keep_orig;
            slot.matched = true;
            upto = self.roll_incr(upto);
        }
    }

    fn increment_token(&mut self) -> Option<Token> {
        loop {
            // play back buffered inputs and outputs first
            while self.input_skip_count != 0 {
                let nr = self.next_read;
                let input = &self.future_inputs[nr];
                if !input.consumed && (input.keep_orig || !input.matched) {
                    if let Some(state) = input.state.clone() {
                        // a token saved by lookahead
                        self.att = state;
                    }
                    // else: the token just pulled, still in the attributes
                    self.future_inputs[nr].reset();
                    if self.future_outputs[nr].count > 0 {
                        self.future_outputs[nr].pos_incr = 0;
                    } else {
                        self.next_read = self.roll_incr(nr);
                        self.input_skip_count -= 1;
                    }
                    return Some(self.att.clone());
                } else if self.future_outputs[nr].upto < self.future_outputs[nr].count {
                    self.future_inputs[nr].reset();
                    let outputs = &mut self.future_outputs[nr];
                    let pos_incr = outputs.pos_incr;
                    let output = outputs.pull_next();
                    let mut end_offset = outputs.last_end_offset;
                    let pos_length = outputs.last_pos_length;
                    let done = outputs.count == 0;
                    let input = &self.future_inputs[nr];
                    if end_offset == -1 {
                        end_offset = input.end_offset as i64;
                    }
                    self.att = synonym_token(output, input.start_offset, end_offset as usize);
                    self.att.position_increment = pos_incr;
                    self.att.position_length = pos_length;
                    if done {
                        self.next_read = self.roll_incr(nr);
                        self.input_skip_count -= 1;
                    }
                    return Some(self.att.clone());
                } else {
                    self.future_inputs[nr].reset();
                    self.next_read = self.roll_incr(nr);
                    self.input_skip_count -= 1;
                }
            }
            if self.finished && self.next_read == self.next_write {
                // outputs past the end of the input
                let nr = self.next_read;
                if self.future_outputs[nr].upto < self.future_outputs[nr].count {
                    let outputs = &mut self.future_outputs[nr];
                    let pos_incr = outputs.pos_incr;
                    let output = outputs.pull_next();
                    let done = outputs.count == 0;
                    self.future_inputs[nr].reset();
                    if done {
                        let next = self.roll_incr(nr);
                        self.next_read = next;
                        self.next_write = next;
                    }
                    // the offsets of the last input token
                    self.att = synonym_token(output, self.last_start_offset, self.last_end_offset);
                    self.att.position_increment = pos_incr;
                    return Some(self.att.clone());
                }
                return None;
            }
            self.parse();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::Tokenizer;

    /// The default rule analyzer of the tests: whitespace tokens.
    struct Sink<'a> {
        builder: &'a mut SynonymMapBuilder,
    }

    impl RuleSink for Sink<'_> {
        fn analyze(&mut self, text: &str) -> Result<String, String> {
            analyze_phrase(text, &Tokenizer::Whitespace { max_token_length: 255 }.tokenize(text))
        }
        fn add(&mut self, input: &str, output: &str, include_orig: bool) -> Result<(), String> {
            self.builder.add(input, output, include_orig)
        }
    }

    fn solr(rules: &[&str], expand: bool) -> SynonymMap {
        let mut builder = SynonymMapBuilder::new(true);
        parse_solr(&rules.join("\n"), expand, &mut Sink { builder: &mut builder }).unwrap();
        builder.build()
    }

    /// (term, start, end, type, position, position length)
    fn run(
        filter: fn(Analyzed, &SynonymMap) -> Analyzed,
        map: &SynonymMap,
        text: &str,
    ) -> Vec<(String, usize, usize, &'static str, i64, u32)> {
        let analyzed = filter(Tokenizer::Whitespace { max_token_length: 255 }.tokenize(text), map);
        let mut position = -1i64;
        analyzed
            .tokens
            .into_iter()
            .map(|t| {
                position += i64::from(t.position_increment);
                (t.term, t.start_offset, t.end_offset, t.token_type.as_str(), position, t.position_length)
            })
            .collect()
    }

    fn tok(term: &str, start: usize, end: usize, ty: &'static str, pos: i64, len: u32) -> (String, usize, usize, &'static str, i64, u32) {
        (term.to_string(), start, end, ty, pos, len)
    }

    // the expected streams are those Elasticsearch 9.6.0's _analyze API
    // gives for the same rules over the whitespace tokenizer

    #[test]
    fn synonym_filter_stacks_outputs() {
        let map = solr(&["a, b"], true);
        assert_eq!(
            run(synonym_filter, &map, "a c"),
            vec![tok("a", 0, 1, "word", 0, 1), tok("b", 0, 1, "SYNONYM", 0, 1), tok("c", 2, 3, "word", 1, 1)]
        );
        let map = solr(&["a b => x y z"], true);
        assert_eq!(
            run(synonym_filter, &map, "a b"),
            vec![tok("x", 0, 1, "SYNONYM", 0, 1), tok("y", 2, 3, "SYNONYM", 1, 1), tok("z", 2, 3, "SYNONYM", 2, 1)]
        );
        // non-expanded groups map each to the first: the first one becomes
        // a SYNONYM of itself
        let map = solr(&["a, b"], false);
        assert_eq!(
            run(synonym_filter, &map, "a b c"),
            vec![tok("a", 0, 1, "SYNONYM", 0, 1), tok("a", 2, 3, "SYNONYM", 1, 1), tok("c", 4, 5, "word", 2, 1)]
        );
    }

    #[test]
    fn synonym_filter_spills_multi_word_outputs_onto_later_tokens() {
        let mut builder = SynonymMapBuilder::new(true);
        let rules = "s(100000001,1,'big apple',n,1,0).\ns(100000001,2,'nyc',n,1,0).\ns(100000002,1,'x',n,1,0).";
        parse_wordnet(rules, true, &mut Sink { builder: &mut builder }).unwrap();
        let map = builder.build();
        assert_eq!(
            run(synonym_filter, &map, "the big apple nyc x"),
            vec![
                tok("the", 0, 3, "word", 0, 1),
                tok("big", 4, 7, "word", 1, 1),
                tok("nyc", 4, 13, "SYNONYM", 1, 2),
                tok("apple", 8, 13, "word", 2, 1),
                tok("nyc", 14, 17, "word", 3, 1),
                tok("big", 14, 17, "SYNONYM", 3, 1),
                tok("x", 18, 19, "word", 4, 1),
                tok("apple", 18, 19, "SYNONYM", 4, 1),
            ]
        );
    }

    #[test]
    fn graph_filter_makes_side_paths() {
        let map = solr(&["a b, x"], true);
        assert_eq!(
            run(synonym_graph_filter, &map, "a b c"),
            vec![
                tok("x", 0, 3, "SYNONYM", 0, 2),
                tok("a", 0, 1, "word", 0, 1),
                tok("b", 2, 3, "word", 1, 1),
                tok("c", 4, 5, "word", 2, 1),
            ]
        );
        // "x" expands to the two-word path beside it
        assert_eq!(
            run(synonym_graph_filter, &map, "x c"),
            vec![
                tok("a", 0, 1, "SYNONYM", 0, 1),
                tok("x", 0, 1, "word", 0, 2),
                tok("b", 0, 1, "SYNONYM", 1, 1),
                tok("c", 2, 3, "word", 2, 1),
            ]
        );
    }

    #[test]
    fn graph_filter_replays_a_failed_lookahead() {
        let map = solr(&["a b c => z"], true);
        assert_eq!(
            run(synonym_graph_filter, &map, "a b d a b c"),
            vec![
                tok("a", 0, 1, "word", 0, 1),
                tok("b", 2, 3, "word", 1, 1),
                tok("d", 4, 5, "word", 2, 1),
                tok("z", 6, 11, "SYNONYM", 3, 1),
            ]
        );
    }

    #[test]
    fn filters_resume_matching_after_a_match() {
        let map = solr(&["a b c => z", "b => y q"], true);
        assert_eq!(
            run(synonym_filter, &map, "a b d a b c b"),
            vec![
                tok("a", 0, 1, "word", 0, 1),
                tok("y", 2, 3, "SYNONYM", 1, 1),
                tok("d", 4, 5, "word", 2, 1),
                tok("q", 4, 5, "SYNONYM", 2, 1),
                tok("z", 6, 11, "SYNONYM", 3, 1),
                tok("y", 12, 13, "SYNONYM", 4, 1),
                tok("q", 12, 13, "SYNONYM", 5, 1),
            ]
        );
        let map = solr(&["a b c => z", "b => y q", "d e, f g h"], true);
        assert_eq!(
            run(synonym_graph_filter, &map, "a b d e a b c b"),
            vec![
                tok("a", 0, 1, "word", 0, 1),
                tok("y", 2, 3, "SYNONYM", 1, 1),
                tok("q", 2, 3, "SYNONYM", 2, 1),
                tok("f", 4, 7, "SYNONYM", 3, 1),
                tok("d", 4, 5, "word", 3, 3),
                tok("g", 4, 7, "SYNONYM", 4, 1),
                tok("h", 4, 7, "SYNONYM", 5, 2),
                tok("e", 6, 7, "word", 6, 1),
                tok("z", 8, 13, "SYNONYM", 7, 1),
                tok("y", 14, 15, "SYNONYM", 8, 1),
                tok("q", 14, 15, "SYNONYM", 9, 1),
            ]
        );
    }

    #[test]
    fn rules_fail_as_lucene_fails() {
        let mut builder = SynonymMapBuilder::new(true);
        let mut sink = Sink { builder: &mut builder };
        assert_eq!(
            parse_solr("a, b\na => b => c", true, &mut sink),
            Err(RuleError::Invalid { line: 2, cause: "more than one explicit mapping specified on the same line".into() })
        );
        assert_eq!(
            parse_solr("# c\n\n , b", true, &mut sink),
            Err(RuleError::Invalid { line: 3, cause: "term:  was completely eliminated by analyzer".into() })
        );
        assert_eq!(
            parse_wordnet("a, b", true, &mut sink),
            Err(RuleError::IndexOutOfBounds("Range [2, 11) out of bounds for length 4".into()))
        );
        assert_eq!(
            parse_wordnet("s(100000001,1,ab'c,n,1,0).", true, &mut sink),
            Err(RuleError::IndexOutOfBounds("Range [17, 16) out of bounds for length 26".into()))
        );
    }

    #[test]
    fn solr_rules_split_on_unescaped_separators() {
        assert_eq!(split("a\\,b,,c", ","), vec!["a\\,b", "c"]);
        assert_eq!(unescape("a\\,b\\"), "a,b\\");
        assert_eq!(java_lines("a\r\nb\rc\n"), vec!["a", "b", "c"]);
        assert_eq!(java_trim("\u{1} a \t"), "a");
        let map = solr(&["a, a, b"], true);
        // a -> a, b (deduplicated), b -> a twice, kept once
        let a = map.walk(0, "a").unwrap();
        assert_eq!(map.output(a).unwrap().ords.len(), 2);
        assert_eq!(map.max_horizontal_context, 1);
    }
}
