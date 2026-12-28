// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/RestAnalyzeAction.java
//   server/src/main/java/org/elasticsearch/action/admin/indices/analyze/AnalyzeAction.java
//   server/src/main/java/org/elasticsearch/action/admin/indices/analyze/TransportAnalyzeAction.java
//   server/src/main/java/org/elasticsearch/action/admin/indices/analyze/LimitCharCountAnalyzer.java
//   server/src/main/java/org/elasticsearch/action/admin/indices/analyze/LimitingReader.java
//   server/src/main/java/org/elasticsearch/index/analysis/NameOrDefinition.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// GET/POST [/{index}]/_analyze: the tokens an analyzer, a normalizer, a
// field's index analyzer or a chain of components makes of the texts;
// with `explain`, what a custom chain's tokenizer and each of its token
// filters make.

use std::collections::BTreeSet;
use std::sync::Arc;

use core_analysis_lucene::chain::{Chain, TokenFilter, Tokenizer};
use core_analysis_lucene::morph::MorphAttributes;
use core_analysis_lucene::char_filter::CharFilter;
use core_analysis_lucene::{Analyzed, Analyzer};
use es_data::analysis::{
    build_custom_analyzer, definition_settings, AnalysisError, AnalysisMode, BuildContext, IndexAnalyzers, NameOrDefinition,
    NamedAnalyzer, SynonymSetsReader,
    Resolved,
};
use es_data::json::parse_prefix;
use es_data::mapping::{LeafKind, Mapping, METADATA_FIELDS};
use es_index::errors::EsException;
use es_index::indices::IndexService;
use es_index::settings::{analysis_exception, search_limit, INDEX_ANALYZE_MAX_CHAR_COUNT, INDEX_ANALYZE_MAX_TOKEN_COUNT};
use serde_json::{Map, Value};

use crate::action::{Node, Resolved as Target};
use crate::admin::body_parse_error;
use crate::aliases::{expect_start_object, string_array, unknown_field, xcp, Cursor, Kind};
use crate::documents::read_block;
use crate::http::Response;
use crate::indices_options::IndicesOptions;
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;
use crate::search_params::content_or_source_param;

/// The request's fields (AnalyzeAction.Fields), in declaration order.
const FIELDS: [&str; 9] = ["text", "analyzer", "tokenizer", "filter", "char_filter", "field", "explain", "attributes", "normalizer"];

/// AnalyzeAction.Request
#[derive(Debug, Default)]
struct AnalyzeRequest {
    index: Option<String>,
    text: Option<Vec<String>>,
    analyzer: Option<String>,
    tokenizer: Option<NameOrDefinition>,
    filters: Vec<NameOrDefinition>,
    char_filters: Vec<NameOrDefinition>,
    field: Option<String>,
    explain: bool,
    attributes: Vec<String>,
    normalizer: Option<String>,
}

impl AnalyzeRequest {
    /// Request.validate
    fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.text.as_ref().is_none_or(Vec::is_empty) {
            errors.push("text is missing".to_string());
        }
        if self.index.as_deref().is_none_or(str::is_empty) && self.normalizer.is_some() {
            errors.push("index is required if normalizer is specified".into());
        }
        if self.normalizer.is_some() && (self.tokenizer.is_some() || self.analyzer.is_some()) {
            errors.push("tokenizer/analyze should be null if normalizer is specified".into());
        }
        let components = self.tokenizer.is_some() || !self.char_filters.is_empty() || !self.filters.is_empty();
        if self.analyzer.is_some() && components {
            errors.push("cannot define extra components on a named analyzer".into());
        }
        if self.normalizer.is_some() && components {
            errors.push("cannot define extra components on a named normalizer".into());
        }
        if self.field.is_some() && components {
            errors.push("cannot define extra components on a field-specific analyzer".into());
        }
        errors
    }
}

/// RestAnalyzeAction, then TransportAnalyzeAction
pub fn analyze(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let mut r = AnalyzeRequest { index: req.param("index"), ..AnalyzeRequest::default() };
    // contentOrSourceParamParser
    if !req.has_content() && !req.has_param("source") {
        return Err(EsException::new("parse_exception", "request body or source parameter is required", 400));
    }
    let body = content_or_source_param(req)?;
    let root = parse_prefix(&body).map_err(body_parse_error)?.0;
    parse_request(&mut Cursor::new(&root), &mut r)?;
    req.finish_prepare()?;
    let errors = r.validate();
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    // resolveIndex, checkRequestBlock, then the shard operation on the
    // index's node (none: this node)
    let svc = match &r.index {
        Some(index) => Some(resolve_index(node, index)?),
        None => None,
    };
    let body = match &svc {
        Some(svc) => {
            let get = |k: &str| svc.setting_text(k);
            let limits = Limits {
                max_token_count: search_limit(&get, INDEX_ANALYZE_MAX_TOKEN_COUNT),
                max_char_count: search_limit(&get, INDEX_ANALYZE_MAX_CHAR_COUNT),
            };
            let mapping = svc.mapping();
            run(&crate::synonyms::IndexSynonymSets(node), &r, Some((&mapping.analysis, &mapping)), limits)?
        }
        // the node's settings (no index setting can be given to a node)
        None => run(&crate::synonyms::IndexSynonymSets(node), &r, None, Limits { max_token_count: 10_000, max_char_count: 1_000_000 })?,
    };
    Ok(Response::json(200, body.to_string()))
}

/// concreteSingleIndex with SingleShardRequest's options (no wildcards,
/// closed indices forbidden), then the READ blocks.
fn resolve_index(node: &Node, index: &str) -> Result<Arc<IndexService>, EsException> {
    let project = Project::from_node(node).map_err(|_| EsException::index_not_found(index))?;
    let concrete =
        concrete_index_names(&project, IndicesOptions::STRICT_SINGLE_INDEX_NO_EXPAND_FORBID_CLOSED, false, &[index.to_string()])?;
    let [name] = concrete.as_slice() else {
        return Err(EsException::illegal_argument(
            "unable to return a single index as the index and options provided got resolved to multiple indices",
        ));
    };
    match node.resolve(name) {
        Some(Target::Managed(svc)) => {
            if svc.is_closed() {
                return Err(EsException::index_closed(svc.name(), svc.uuid()));
            }
            read_block(&svc)?;
            Ok(svc)
        }
        Some(Target::Static(_)) => Err(EsException::not_supported(format!(
            "analyzing with index [{name}], which this node serves read-only, is not supported yet"
        ))),
        None => Err(EsException::index_not_found(name)),
    }
}

// ------------------------------------------------------------- parsing

/// The ValueType each field is declared with.
fn supports(field: &str, kind: Kind) -> bool {
    match field {
        // STRING_ARRAY
        "text" | "attributes" => matches!(kind, Kind::StartArray | Kind::String),
        // STRING
        "analyzer" | "field" | "normalizer" => kind == Kind::String,
        // OBJECT_OR_STRING
        "tokenizer" => matches!(kind, Kind::StartObject | Kind::String),
        // OBJECT_ARRAY
        "filter" | "char_filter" => matches!(kind, Kind::StartObject | Kind::StartArray),
        // BOOLEAN
        "explain" => matches!(kind, Kind::Boolean | Kind::String),
        _ => unreachable!("declared fields only"),
    }
}

/// Request.PARSER, the ObjectParser "analyze_request".
fn parse_request(c: &mut Cursor, r: &mut AnalyzeRequest) -> Result<(), EsException> {
    const PARSER: &str = "analyze_request";
    expect_start_object(c, PARSER)?;
    let mut field: Option<(String, (usize, usize))> = None;
    loop {
        let Some(t) = c.next() else { break };
        let (tk, text, loc) = (t.kind, t.text.clone(), t.loc);
        match tk {
            Kind::EndObject => break,
            Kind::FieldName => field = Some((text.unwrap_or_default(), loc)),
            _ => {
                let Some((name, name_loc)) = field.take() else {
                    return Err(xcp(loc, format!("[{PARSER}] no field found")));
                };
                if !FIELDS.contains(&name.as_str()) {
                    return Err(xcp(name_loc, unknown_field(PARSER, &name, &FIELDS)));
                }
                if !supports(&name, tk) {
                    return Err(xcp(loc, format!("[{PARSER}] {name} doesn't support values of type: {}", tk.name())));
                }
                let set = (|| -> Result<(), EsException> {
                    match name.as_str() {
                        "text" => r.text = Some(string_array(c)?),
                        "analyzer" => r.analyzer = Some(c.text()?),
                        "tokenizer" => r.tokenizer = Some(name_or_definition(c)?),
                        "filter" => r.filters.extend(definition_array(c)?),
                        "char_filter" => r.char_filters.extend(definition_array(c)?),
                        "field" => r.field = Some(c.text()?),
                        "explain" => r.explain = c.boolean_value()?,
                        "attributes" => r.attributes = string_array(c)?,
                        "normalizer" => r.normalizer = Some(c.text()?),
                        _ => unreachable!("declared fields only"),
                    }
                    Ok(())
                })();
                set.map_err(|e| xcp(c.loc(), format!("[{PARSER}] failed to parse field [{name}]")).with_cause(e))?;
            }
        }
    }
    Ok(())
}

/// NameOrDefinition.fromXContent: a name, or an object of settings.
fn name_or_definition(c: &mut Cursor) -> Result<NameOrDefinition, EsException> {
    match c.kind() {
        Some(Kind::String) => Ok(NameOrDefinition::Name(c.text()?)),
        Some(Kind::StartObject) => match c.map_ordered() {
            Value::Object(m) => Ok(NameOrDefinition::Definition(definition_settings(&m))),
            _ => unreachable!("an object"),
        },
        other => Err(xcp(
            c.loc(),
            format!("Expected [VALUE_STRING] or [START_OBJECT], got {}", other.map_or("null", Kind::name)),
        )),
    }
}

/// AbstractObjectParser.parseArray of NameOrDefinition items: a single
/// item, or an array of them.
fn definition_array(c: &mut Cursor) -> Result<Vec<NameOrDefinition>, EsException> {
    if c.kind() != Some(Kind::StartArray) {
        return Ok(vec![name_or_definition(c)?]);
    }
    let mut out = Vec::new();
    loop {
        match c.next().map(|t| t.kind) {
            Some(Kind::EndArray) | None => break,
            Some(k) if k.is_value() || k == Kind::Null || k == Kind::StartObject => out.push(name_or_definition(c)?),
            Some(k) => {
                return Err(EsException::java("illegal_state_exception", format!("expected value but got [{}]", k.name())))
            }
        }
    }
    Ok(out)
}

// ------------------------------------------------------------ analysis

/// IndexSettings.getMaxTokenCount, getMaxAnalyzeCharCount
#[derive(Clone, Copy)]
struct Limits {
    max_token_count: i64,
    max_char_count: i64,
}

/// TransportAnalyzeAction.analyze: a chain the request builds (in
/// RELOAD_ANALYZERS: its synonym filters read their synonyms sets), else
/// the analyzer it names (or the field's, or the default one).
fn run(
    sets: &dyn SynonymSetsReader,
    r: &AnalyzeRequest,
    index: Option<(&Arc<IndexAnalyzers>, &Mapping)>,
    limits: Limits,
) -> Result<Value, EsException> {
    let analysis = index.map(|(a, _)| a.as_ref());
    let context = BuildContext::Reload(sets);
    let custom = if let Some(tokenizer) = &r.tokenizer {
        Some(build_custom_analyzer(analysis, false, tokenizer, &r.char_filters, &r.filters, context))
    } else if !r.filters.is_empty() || !r.char_filters.is_empty() {
        let keyword = NameOrDefinition::Name("keyword".into());
        Some(build_custom_analyzer(analysis, true, &keyword, &r.char_filters, &r.filters, context))
    } else {
        None
    };
    let analyzer = match custom {
        // an IllegalStateException building it
        Some(Err(AnalysisError::IllegalState(reason))) => {
            return Err(EsException::illegal_argument("Can not build a custom analyzer")
                .with_cause(EsException::java("illegal_state_exception", reason)))
        }
        Some(built) => built.map_err(analysis_exception)?,
        None => get_analyzer(r, index)?,
    };
    // a script that fails while the text is analyzed fails the request
    let _ = es_data::analysis_filters::take_failure();
    let out = if r.explain {
        detail_analyze(r, &analyzer, limits).map(|detail| Map::from_iter([("detail".to_string(), detail)]))
    } else {
        simple_analyze(r, &analyzer, limits).map(|tokens| Map::from_iter([("tokens".to_string(), Value::Array(tokens))]))
    };
    if let Some(e) = es_data::analysis_filters::take_failure() {
        return Err(analysis_exception(e));
    }
    Ok(Value::Object(out?))
}

/// The attributes the filters of a chain add to its stream beside those
/// every stream has, which its tokens then report.
#[derive(Clone, Copy, Default)]
struct Added {
    keyword: bool,
    payload: bool,
    /// nori's PartOfSpeechAttribute
    part_of_speech: bool,
    /// nori's ReadingAttribute
    reading: bool,
}

impl Added {
    fn by(tokenizer: &Tokenizer, filters: &[TokenFilter]) -> Added {
        let korean = tokenizer.adds_korean_attributes();
        Added {
            keyword: filters.iter().any(TokenFilter::adds_keyword_attribute),
            payload: filters.iter().any(TokenFilter::adds_payload_attribute),
            part_of_speech: korean || filters.iter().any(TokenFilter::adds_part_of_speech_attribute),
            reading: korean || filters.iter().any(TokenFilter::adds_reading_attribute),
        }
    }
}

/// BytesRef.toString: the bytes in lowercase hex between brackets.
fn payload_string(bytes: &[u8]) -> String {
    let hex: Vec<String> = bytes.iter().map(|b| format!("{b:x}")).collect();
    format!("[{}]", hex.join(" "))
}

/// getAnalyzer: the named analyzer, the named normalizer, the field's index
/// analyzer, else the default one.
fn get_analyzer(r: &AnalyzeRequest, index: Option<(&Arc<IndexAnalyzers>, &Mapping)>) -> Result<NamedAnalyzer, EsException> {
    if let Some(name) = &r.analyzer {
        let (resolved, missing) = match index {
            None => (IndexAnalyzers::none().get(name), format!("failed to find global analyzer [{name}]")),
            Some((analysis, _)) => (analysis.get(name), format!("failed to find analyzer [{name}]")),
        };
        return found(resolved, missing);
    }
    if let Some(name) = &r.normalizer {
        let Some((analysis, _)) = index else {
            return Err(EsException::illegal_argument("analysis based on a normalizer requires an index"));
        };
        return found(analysis.get_normalizer(name), format!("failed to find normalizer under [{name}]"));
    }
    if let Some(field) = &r.field {
        let Some((analysis, mapping)) = index else {
            return Err(EsException::illegal_argument("analysis based on a specific field requires an index"));
        };
        if let Some(a) = field_analyzer(analysis, mapping, field)? {
            return Ok(a);
        }
    }
    match index {
        None => found(IndexAnalyzers::none().get("standard"), "failed to find global analyzer [standard]".into()),
        Some((analysis, _)) => found(analysis.get(es_data::analysis::DEFAULT_ANALYZER_NAME), "no default analyzer".into()),
    }
}

fn found(resolved: Resolved, missing: String) -> Result<NamedAnalyzer, EsException> {
    match resolved {
        Resolved::Found(a) => Ok((*a).clone()),
        Resolved::NotSupported(e) => Err(analysis_exception(e)),
        Resolved::Missing => Err(EsException::illegal_argument(missing)),
    }
}

/// mapperService.fieldType(field) and, for a StringFieldType, its index
/// analyzer (MappingLookup.indexAnalyzer); None for a field the mapping
/// does not have.
fn field_analyzer(analysis: &IndexAnalyzers, mapping: &Mapping, field: &str) -> Result<Option<NamedAnalyzer>, EsException> {
    let not_tokenized = || {
        EsException::illegal_argument(format!(
            "Can't process field [{field}], Analysis requests are only supported on tokenized fields"
        ))
    };
    if METADATA_FIELDS.contains(&field) {
        // RoutingFieldType and IgnoredFieldType are StringFieldTypes; only
        // _routing has an index analyzer, Lucene.KEYWORD_ANALYZER
        return match field {
            "_routing" => Ok(Some(keyword_analyzer())),
            "_ignored" => Err(EsException::illegal_argument(format!("No analyzer configured for field {field}"))),
            _ => Err(not_tokenized()),
        };
    }
    let Some((fm, _)) = crate::fetch_fields::mapped_fields(mapping).into_iter().find(|(f, _)| f.full_path == field) else {
        return Ok(None);
    };
    Ok(Some(match &fm.kind {
        // TextParams.Analyzers.getIndexAnalyzer: the gap the field gives it
        LeafKind::Text { position_increment_gap, .. } => {
            let mut a = (*fm.index_analyzer(&analysis)).clone();
            a.position_increment_gap = *position_increment_gap as i32;
            a
        }
        LeafKind::MatchOnlyText | LeafKind::SearchAsYouType { .. } => (*fm.index_analyzer(&analysis)).clone(),
        // KeywordFieldMapper.indexAnalyzers: the normalizer, else
        // Lucene.KEYWORD_ANALYZER
        LeafKind::Keyword { normalizer, .. } => match analysis.keyword_normalizer(normalizer.as_deref()) {
            Some(n) => (*n).clone(),
            None => keyword_analyzer(),
        },
        _ => return Err(not_tokenized()),
    }))
}

/// Lucene.KEYWORD_ANALYZER: KeywordAnalyzer as `_keyword`
fn keyword_analyzer() -> NamedAnalyzer {
    NamedAnalyzer {
        name: "_keyword".into(),
        analyzer: Analyzer::Keyword,
        position_increment_gap: 0,
        offset_gap: es_data::analysis::DEFAULT_OFFSET_GAP,
        normalize_char_filters: Vec::new(),
        normalize_filters: Vec::new(),
        mode: AnalysisMode::All,
        filter_modes: Vec::new(),
        components: None,
        resources: Vec::new(),
    }
}

/// LimitingReader: the characters a stream reads, at most the limit.
fn check_char_count(text: &str, limits: Limits) -> Result<(), EsException> {
    let max = limits.max_char_count;
    if text.encode_utf16().count() as i64 > max {
        return Err(EsException::new(
            "status_exception",
            format!(
                "The number of characters produced by calling _analyze has exceeded the allowed maximum of [{max}]. This limit can be set by changing the [{INDEX_ANALYZE_MAX_CHAR_COUNT}] index level setting."
            ),
            400,
        ));
    }
    Ok(())
}

/// The tokens of one or more streams, as TokenListCreator (and
/// simpleAnalyze) collects them: positions and offsets run on across the
/// texts, separated by the analyzer's gaps; at most max_token_count.
struct TokenList {
    last_position: i64,
    last_offset: i64,
    tokens: Vec<Value>,
    max_token_count: i64,
}

impl TokenList {
    fn new(limits: Limits) -> TokenList {
        TokenList { last_position: -1, last_offset: 0, tokens: Vec::new(), max_token_count: limits.max_token_count }
    }

    /// `keyword_attribute`: the stream has a KeywordAttribute
    fn add(
        &mut self,
        analyzed: Analyzed,
        attributes: Option<&BTreeSet<String>>,
        added: Added,
        gap: i32,
        offset_gap: i32,
    ) -> Result<(), EsException> {
        for t in analyzed.tokens {
            if t.position_increment > 0 {
                self.last_position += t.position_increment as i64;
            }
            let mut token = Map::new();
            token.insert("token".into(), Value::from(t.term.clone()));
            token.insert("start_offset".into(), Value::from(self.last_offset + t.start_offset as i64));
            token.insert("end_offset".into(), Value::from(self.last_offset + t.end_offset as i64));
            token.insert("type".into(), Value::from(t.token_type.as_str()));
            token.insert("position".into(), Value::from(self.last_position));
            if t.position_length > 1 {
                token.insert("positionLength".into(), Value::from(t.position_length));
            }
            if let Some(include) = attributes {
                // extractExtendedAttributes: the attributes other than the
                // term, offsets, increment and type, sorted by name
                // nori's PartOfSpeechAttributeImpl and ReadingAttributeImpl:
                // null without a nori token
                let korean = match t.morph.as_deref() {
                    Some(MorphAttributes::Korean(a)) => Some(a),
                    None => None,
                };
                let or_null = |v: Option<String>| v.map_or(Value::Null, Value::from);
                let extended = [
                    Some(("bytes", Value::from(bytes_ref_string(t.term.as_bytes())))),
                    added.keyword.then(|| ("keyword", Value::Bool(t.keyword))),
                    added.part_of_speech.then(|| ("leftPOS", or_null(korean.map(|a| a.left_pos.display())))),
                    added.part_of_speech.then(|| ("morphemes", or_null(korean.and_then(|a| a.display_morphemes())))),
                    // PayloadAttributeImpl: a BytesRef's toString, or null
                    added.payload.then(|| {
                        ("payload", t.payload.as_deref().map_or(Value::Null, |p| Value::from(payload_string(p))))
                    }),
                    added.part_of_speech.then(|| ("posType", or_null(korean.map(|a| a.pos_type.name().to_string())))),
                    Some(("positionLength", Value::from(t.position_length))),
                    added.reading.then(|| ("reading", or_null(korean.and_then(|a| a.reading.clone())))),
                    added.part_of_speech.then(|| ("rightPOS", or_null(korean.map(|a| a.right_pos.display())))),
                    Some(("termFrequency", Value::from(1))),
                ];
                for (key, value) in extended.into_iter().flatten() {
                    if include.is_empty() || include.contains(&key.to_lowercase()) {
                        token.insert(key.into(), value);
                    }
                }
            }
            self.tokens.push(Value::Object(token));
            // TokenCounter.increment
            if self.tokens.len() as i64 > self.max_token_count {
                return Err(EsException::new(
                    "status_exception",
                    format!(
                        "The number of tokens produced by calling _analyze has exceeded the allowed maximum of [{}]. This limit can be set by changing the [{INDEX_ANALYZE_MAX_TOKEN_COUNT}] index level setting.",
                        self.max_token_count
                    ),
                    400,
                ));
            }
        }
        self.last_offset += analyzed.final_offset as i64;
        self.last_position += analyzed.final_position_increment as i64;
        self.last_position += gap as i64;
        self.last_offset += offset_gap as i64;
        Ok(())
    }
}

/// BytesRef.toString: the bytes in hex, space separated, in brackets.
fn bytes_ref_string(bytes: &[u8]) -> String {
    let hex: Vec<String> = bytes.iter().map(|b| format!("{b:x}")).collect();
    format!("[{}]", hex.join(" "))
}

/// simpleAnalyze over LimitCharCountAnalyzer
fn simple_analyze(r: &AnalyzeRequest, analyzer: &NamedAnalyzer, limits: Limits) -> Result<Vec<Value>, EsException> {
    let mut list = TokenList::new(limits);
    for text in r.text.iter().flatten() {
        // LimitCharCountAnalyzer: the characters the tokenizer reads, after
        // the char filters
        let filtered = analyzer.analyzer.filter_chars(text);
        check_char_count(&filtered.text, limits)?;
        let analyzed = analyzer.analyzer.analyze_filtered(&filtered);
        list.add(analyzed, None, Added::default(), analyzer.position_increment_gap, analyzer.offset_gap)?;
    }
    Ok(list.tokens)
}

/// detailAnalyze: a custom analyzer's tokenizer, then each of its token
/// filters stacked on it, else the analyzer as a whole.
fn detail_analyze(r: &AnalyzeRequest, analyzer: &NamedAnalyzer, limits: Limits) -> Result<Value, EsException> {
    let include: BTreeSet<String> = r.attributes.iter().map(|a| a.to_lowercase()).collect();
    let texts: Vec<&String> = r.text.iter().flatten().collect();
    let token_list = |name: &str, list: TokenList| {
        Value::Object(Map::from_iter([("name".to_string(), Value::from(name)), ("tokens".to_string(), Value::Array(list.tokens))]))
    };
    let mut detail = Map::new();
    if let Some(components) = &analyzer.components {
        let (gap, offset_gap) = (components.position_increment_gap, components.offset_gap);
        let char_filters: Vec<CharFilter> = components.char_filters.iter().map(|(_, f)| f.clone()).collect();
        let stacked = |n: usize| Chain {
            char_filters: char_filters.clone(),
            tokenizer: components.tokenizer.clone(),
            filters: components.filters[..n].iter().flat_map(|(_, f)| f.iter().cloned()).collect(),
        };
        let mut char_filter_texts: Vec<Vec<Value>> = components.char_filters.iter().map(|_| Vec::new()).collect();
        let mut tokenizer_list = TokenList::new(limits);
        let mut filter_lists: Vec<TokenList> = components.filters.iter().map(|_| TokenList::new(limits)).collect();
        for text in &texts {
            // each char filter's text, written out through a LimitingReader
            let mut source: Vec<u16> = text.encode_utf16().collect();
            for (i, f) in char_filters.iter().enumerate() {
                source = f.apply(&source).0;
                let written = String::from_utf16_lossy(&source);
                check_char_count(&written, limits)?;
                char_filter_texts[i].push(Value::from(written));
            }
            let chain = stacked(0);
            let filtered = chain.filter_chars(text);
            check_char_count(&filtered.text, limits)?;
            let added = Added::by(&chain.tokenizer, &[]);
            tokenizer_list.add(chain.analyze_filtered(&filtered, 0), Some(&include), added, gap, offset_gap)?;
            for (i, list) in filter_lists.iter_mut().enumerate() {
                let chain = stacked(i + 1);
                let added = Added::by(&chain.tokenizer, &chain.filters);
                list.add(chain.analyze_filtered(&filtered, i + 1), Some(&include), added, gap, offset_gap)?;
            }
        }
        detail.insert("custom_analyzer".into(), Value::Bool(true));
        let char_filtered = components.char_filters.iter().zip(char_filter_texts).map(|((name, _), texts)| {
            Value::Object(Map::from_iter([
                ("name".to_string(), Value::from(name.as_str())),
                ("filtered_text".to_string(), Value::Array(texts)),
            ]))
        });
        detail.insert("charfilters".into(), Value::Array(char_filtered.collect()));
        detail.insert("tokenizer".into(), token_list(&components.tokenizer_name, tokenizer_list));
        let filters = components.filters.iter().zip(filter_lists).map(|((name, _), list)| token_list(name, list)).collect();
        detail.insert("tokenfilters".into(), Value::Array(filters));
    } else {
        let mut list = TokenList::new(limits);
        for text in &texts {
            let filtered = analyzer.analyzer.filter_chars(text);
            check_char_count(&filtered.text, limits)?;
            let added = match &analyzer.analyzer {
                Analyzer::Chain(chain) => Added::by(&chain.tokenizer, &chain.filters),
                _ => Added::default(),
            };
            let analyzed = analyzer.analyzer.analyze_filtered(&filtered);
            list.add(analyzed, Some(&include), added, analyzer.position_increment_gap, analyzer.offset_gap)?;
        }
        detail.insert("custom_analyzer".into(), Value::Bool(false));
        detail.insert("analyzer".into(), token_list(&analyzer.name, list));
    }
    Ok(Value::Object(detail))
}


#[cfg(test)]
mod tests {
    use super::*;

    /// No synonyms set exists.
    struct NoSets;

    impl SynonymSetsReader for NoSets {
        fn rules(&self, sets: &[String], _: bool) -> Result<Vec<String>, AnalysisError> {
            Err(AnalysisError::IllegalState(format!("no synonyms sets {sets:?}")))
        }
    }

    fn request(body: &str) -> Result<AnalyzeRequest, String> {
        let root = parse_prefix(body.as_bytes()).unwrap().0;
        let mut r = AnalyzeRequest::default();
        parse_request(&mut Cursor::new(&root), &mut r).map_err(|e| {
            let mut s = format!("{}: {}", e.error_type, e.reason);
            if let Some(c) = &e.caused_by {
                s.push_str(&format!(" / {}: {}", c.error_type, c.reason));
            }
            s
        })?;
        Ok(r)
    }

    fn tokens(body: &str) -> Value {
        let r = request(body).unwrap();
        run(&NoSets, &r, None, Limits { max_token_count: 10_000, max_char_count: 1_000_000 }).unwrap()
    }

    #[test]
    fn the_request_parses_as_the_object_parser_reads_it() {
        let r = request(r#"{"text":"a","tokenizer":"standard","filter":["lowercase",{"type":"stop","stopwords":["a"]}],"explain":"true"}"#)
            .unwrap();
        assert_eq!(r.text, Some(vec!["a".to_string()]));
        assert_eq!(r.filters.len(), 2);
        assert!(r.explain);
        assert_eq!(
            request(r#"{"txt":"a"}"#).unwrap_err(),
            "x_content_parse_exception: [1:2] [analyze_request] unknown field [txt] did you mean [text]?"
        );
        assert_eq!(
            request(r#"{"filter":"lowercase"}"#).unwrap_err(),
            "x_content_parse_exception: [1:11] [analyze_request] filter doesn't support values of type: VALUE_STRING"
        );
        assert_eq!(
            request(r#"{"filter":[1]}"#).unwrap_err(),
            "x_content_parse_exception: [1:12] [analyze_request] failed to parse field [filter] / x_content_parse_exception: [1:12] Expected [VALUE_STRING] or [START_OBJECT], got VALUE_NUMBER"
        );
    }

    #[test]
    fn texts_run_on_with_the_analyzers_gaps() {
        let out = tokens(r#"{"text":["Foo Bar","Baz"],"analyzer":"standard"}"#);
        let t = &out["tokens"];
        assert_eq!(t[2]["token"], "baz");
        // 1 + the end increment 0 + the gap 100, then 1
        assert_eq!(t[2]["position"], 102);
        // "Foo Bar" ends at 7, then the offset gap 1
        assert_eq!(t[2]["start_offset"], 8);
        assert_eq!(t[0]["type"], "<ALPHANUM>");
    }

    #[test]
    fn explain_shows_each_component() {
        let out = tokens(
            r#"{"text":"foo bar buzz","tokenizer":"standard","explain":true,"filter":[{"type":"stop","stopwords":["foo","buzz"]}]}"#,
        );
        let d = &out["detail"];
        assert_eq!(d["custom_analyzer"], true);
        assert_eq!(d["tokenizer"]["name"], "standard");
        assert_eq!(d["tokenizer"]["tokens"].as_array().unwrap().len(), 3);
        assert_eq!(d["tokenfilters"][0]["name"], "__anonymous__stop");
        assert_eq!(d["tokenfilters"][0]["tokens"][0]["token"], "bar");
        assert_eq!(d["tokenfilters"][0]["tokens"][0]["position"], 1);
        assert_eq!(d["tokenizer"]["tokens"][0]["bytes"], "[66 6f 6f]");
        assert_eq!(d["tokenizer"]["tokens"][0]["termFrequency"], 1);
        let out = tokens(r#"{"text":"This is","analyzer":"standard","explain":true,"attributes":["termfrequency"]}"#);
        let token = out["detail"]["analyzer"]["tokens"][0].as_object().unwrap();
        assert_eq!(token.keys().collect::<Vec<_>>(), ["token", "start_offset", "end_offset", "type", "position", "termFrequency"]);
    }

    #[test]
    fn filters_without_a_tokenizer_make_a_normalizer() {
        let r = request(r#"{"text":"Foo","filter":["stop"]}"#).unwrap();
        let e = run(&NoSets, &r, None, Limits { max_token_count: 10, max_char_count: 10 }).unwrap_err();
        assert_eq!(e.reason, "Custom normalizer may not use filter [stop]");
        let out = tokens(r#"{"text":"Foo BAR","filter":["lowercase"]}"#);
        assert_eq!(out["tokens"][0]["token"], "foo bar");
        assert_eq!(out["tokens"][0]["type"], "word");
    }

    #[test]
    fn the_limits_hold() {
        let r = request(r#"{"text":"a b c d","analyzer":"standard"}"#).unwrap();
        let e = run(&NoSets, &r, None, Limits { max_token_count: 3, max_char_count: 100 }).unwrap_err();
        assert!(e.reason.starts_with("The number of tokens produced by calling _analyze has exceeded the allowed maximum of [3]."));
        let e = run(&NoSets, &r, None, Limits { max_token_count: 30, max_char_count: 5 }).unwrap_err();
        assert!(e.reason.starts_with("The number of characters produced by calling _analyze has exceeded the allowed maximum of [5]."));
        assert_eq!(e.status, 400);
    }
}
