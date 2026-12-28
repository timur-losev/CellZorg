// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/query/{IntervalQueryBuilder,
//   IntervalsSourceProvider,IntervalBuilder,ExpansionLimitIntervalsSource,
//   IntervalFilterScript}.java
//   server/src/main/java/org/elasticsearch/index/mapper/{TextFieldMapper,
//   TextFamilyFieldType}.java (the interval sources of a text field)
//   server/src/main/java/org/elasticsearch/index/mapper/ReanalyzingIntervalsSource.java
//     (a text field without positions: its values reanalyzed per document)
//   server/src/main/java/org/elasticsearch/search/SearchUtils.java
//     (DEFAULT_MAX_CLAUSE_COUNT)
//
// The `intervals` query: its rules (match, any_of, all_of, prefix,
// wildcard, regexp, fuzzy, range) and their filters, parsed as
// IntervalQueryBuilder.fromXContent does, then built into a Lucene
// IntervalQuery over a text field (core_codec_lucene::intervals).
//
// The parsers' token-located failures (an unknown option, a value of a
// type a field does not take) cannot be reproduced from the parsed body:
// they answer the unsupported_query_exception this DSL uses for options it
// does not take. Not ported: text fields that answer positional queries
// from their values (columnar indices), match_only_text and the
// index_prefixes subfield (their mappings are not served here).

use std::sync::Arc;

use core_analysis_lucene::graph::TokenGraph;
use core_analysis_lucene::Token;
use core_codec_lucene::automaton::{self as ops, DEFAULT_DETERMINIZE_WORK_LIMIT};
use core_codec_lucene::intervals::{self as iv, IntervalsSource};
use core_codec_lucene::search::Query;
use es_data::analysis::{NamedAnalyzer, Resolved};
use serde_json::{Map, Value};

use crate::dsl::{err, unsupported, DslError, FieldKind, FieldTypes};
use crate::fuzziness::Fuzziness;

/// IndexSearcher.getMaxClauseCount on this node: Lucene's default, which
/// is SearchUtils.DEFAULT_MAX_CLAUSE_COUNT, the floor Elasticsearch puts
/// under the value it derives from its heap (DIVERGENCES D-0045).
fn max_clause_count() -> usize {
    iv::max_clause_count()
}

/// IntervalsSourceProvider: a rule, as parsed.
#[derive(Debug, Clone, PartialEq)]
enum Rule {
    Match {
        query: String,
        max_gaps: i32,
        ordered: bool,
        analyzer: Option<String>,
        filter: Option<Box<Filter>>,
        use_field: Option<String>,
    },
    AnyOf {
        rules: Vec<Rule>,
        filter: Option<Box<Filter>>,
    },
    AllOf {
        rules: Vec<Rule>,
        ordered: bool,
        max_gaps: i32,
        filter: Option<Box<Filter>>,
    },
    Prefix {
        prefix: String,
        analyzer: Option<String>,
        use_field: Option<String>,
    },
    Wildcard {
        pattern: String,
        analyzer: Option<String>,
        use_field: Option<String>,
    },
    Regexp {
        pattern: String,
        analyzer: Option<String>,
        use_field: Option<String>,
    },
    Fuzzy {
        term: String,
        prefix_length: i32,
        transpositions: bool,
        fuzziness: Fuzziness,
        analyzer: Option<String>,
        use_field: Option<String>,
    },
    Range {
        lower: String,
        upper: String,
        include_lower: bool,
        include_upper: bool,
        analyzer: Option<String>,
        use_field: Option<String>,
    },
}

/// IntervalFilter: its type (lower-cased) and the rule it filters with.
#[derive(Debug, Clone, PartialEq)]
struct Filter {
    kind: String,
    /// the filter's own rule (a relation's), or its `script`
    rule: Option<Rule>,
    script: Option<crate::script::Script>,
}

/// The token a value starts with, as XContentParser.Token names it.
fn token_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "VALUE_NULL",
        Value::Bool(_) => "VALUE_BOOLEAN",
        Value::Number(_) => "VALUE_NUMBER",
        Value::String(_) => "VALUE_STRING",
        Value::Array(_) => "START_ARRAY",
        Value::Object(_) => "START_OBJECT",
    }
}

fn parsing(reason: impl Into<String>) -> DslError {
    err("parsing_exception", reason)
}

fn illegal(reason: impl Into<String>) -> DslError {
    err("illegal_argument_exception", reason)
}

// ---------------- parsing ----------------

/// IntervalQueryBuilder.fromXContent, then doToQuery: the query (boosted)
/// and its name.
pub(crate) fn parse(body: &Value, types: &FieldTypes) -> Result<(Query, Option<String>), DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| parsing("[intervals] query malformed, no start_object after query name"))?;
    let mut entries = obj.iter();
    let Some((field, spec)) = entries.next() else {
        return Err(parsing("Expected [FIELD_NAME] but got [END_OBJECT]"));
    };
    let spec = spec
        .as_object()
        .ok_or_else(|| parsing(format!("Expected [START_OBJECT] but got [{}]", token_name(spec))))?;
    let mut name = None;
    let mut boost = 1.0f32;
    let mut rule: Option<(String, Rule)> = None;
    for (k, v) in spec {
        match k.as_str() {
            "_name" => name = Some(crate::dsl::name_text("intervals", v)?),
            "boost" => boost = crate::dsl::boost_value("intervals", v)?,
            _ => {
                if let Some((found, _)) = &rule {
                    return Err(parsing(format!("Only one interval rule can be specified, found [{found}] and [{k}]")));
                }
                rule = Some((k.clone(), parse_rule(k, v)?));
            }
        }
    }
    if entries.next().is_some() {
        return Err(parsing("Expected [END_OBJECT] but got [FIELD_NAME]"));
    }
    let Some((_, rule)) = rule else {
        return Err(parsing("Missing intervals from interval query definition"));
    };
    crate::dsl::check_boost("intervals", body, boost)?;
    let query = to_query(field, &rule, types).map_err(crate::dsl::to_query_failure)?;
    Ok((Query::boosted(query, boost), name))
}

/// IntervalsSourceProvider.fromXContent: the rule under its name.
fn parse_rule(name: &str, v: &Value) -> Result<Rule, DslError> {
    let opts = |allowed: &[&str]| -> Result<Opts<'_>, DslError> {
        let o = v
            .as_object()
            .ok_or_else(|| unsupported(format!("[{name}] an interval rule of [{v}] is not supported yet")))?;
        for k in o.keys() {
            if !allowed.contains(&k.as_str()) {
                return Err(unsupported(format!("[{name}] option [{k}] is not supported yet")));
            }
        }
        Ok(Opts { rule: rule_name(name), o })
    };
    match name {
        "match" => {
            let o = opts(&["query", "max_gaps", "ordered", "analyzer", "filter", "use_field"])?;
            o.required(&["query"])?;
            Ok(Rule::Match {
                query: o.string("query")?.expect("required"),
                max_gaps: o.int("max_gaps")?.unwrap_or(-1),
                ordered: o.boolean("ordered")?.unwrap_or(false),
                analyzer: o.string("analyzer")?,
                filter: o.filter()?,
                use_field: o.string("use_field")?,
            })
        }
        "any_of" => {
            let o = opts(&["intervals", "filter"])?;
            o.required(&["intervals"])?;
            Ok(Rule::AnyOf { rules: o.rules("intervals")?, filter: o.filter()? })
        }
        "all_of" => {
            let o = opts(&["ordered", "intervals", "max_gaps", "filter"])?;
            o.required(&["intervals"])?;
            Ok(Rule::AllOf {
                rules: o.rules("intervals")?,
                ordered: o.boolean("ordered")?.unwrap_or(false),
                max_gaps: o.int("max_gaps")?.unwrap_or(-1),
                filter: o.filter()?,
            })
        }
        "prefix" => {
            let o = opts(&["prefix", "analyzer", "use_field"])?;
            o.required(&["prefix"])?;
            Ok(Rule::Prefix {
                prefix: o.string("prefix")?.expect("required"),
                analyzer: o.string("analyzer")?,
                use_field: o.string("use_field")?,
            })
        }
        "wildcard" | "regexp" => {
            let o = opts(&["pattern", "analyzer", "use_field"])?;
            o.required(&["pattern"])?;
            let pattern = o.string("pattern")?.expect("required");
            let (analyzer, use_field) = (o.string("analyzer")?, o.string("use_field")?);
            Ok(if name == "wildcard" {
                Rule::Wildcard { pattern, analyzer, use_field }
            } else {
                Rule::Regexp { pattern, analyzer, use_field }
            })
        }
        "fuzzy" => {
            let o = opts(&["term", "prefix_length", "transpositions", "fuzziness", "analyzer", "use_field"])?;
            o.required(&["term"])?;
            Ok(Rule::Fuzzy {
                term: o.string("term")?.expect("required"),
                // FuzzyQueryBuilder.DEFAULT_PREFIX_LENGTH, DEFAULT_TRANSPOSITIONS,
                // DEFAULT_FUZZINESS
                prefix_length: o.int("prefix_length")?.unwrap_or(0),
                transpositions: o.boolean("transpositions")?.unwrap_or(true),
                fuzziness: match o.o.get("fuzziness") {
                    Some(v) => Fuzziness::parse("fuzzy", v)?,
                    None => Fuzziness::AUTO,
                },
                analyzer: o.string("analyzer")?,
                use_field: o.string("use_field")?,
            })
        }
        "range" => {
            let o = opts(&["gte", "gt", "lte", "lt", "analyzer", "use_field"])?;
            let (gte, gt, lte, lt) = (o.string("gte")?, o.string("gt")?, o.string("lte")?, o.string("lt")?);
            let (analyzer, use_field) = (o.string("analyzer")?, o.string("use_field")?);
            if gte.is_some() == gt.is_some() {
                return Err(illegal("Either [gte] or [gt], one of them must be provided"));
            }
            if lte.is_some() == lt.is_some() {
                return Err(illegal("Either [lte] or [lt], one of them must be provided"));
            }
            Ok(Rule::Range {
                include_lower: gte.is_some(),
                lower: gte.or(gt).expect("one"),
                include_upper: lte.is_some(),
                upper: lte.or(lt).expect("one"),
                analyzer,
                use_field,
            })
        }
        other => Err(parsing(format!(
            "Unknown interval type [{other}], expecting one of [match, any_of, all_of, prefix, wildcard, regexp, range]"
        ))),
    }
}

fn rule_name(name: &str) -> &'static str {
    match name {
        "match" => "match",
        "any_of" => "any_of",
        "all_of" => "all_of",
        "prefix" => "prefix",
        "wildcard" => "wildcard",
        "regexp" => "regexp",
        "fuzzy" => "fuzzy",
        _ => "range",
    }
}

/// A rule's options, as its ConstructingObjectParser reads them.
struct Opts<'a> {
    rule: &'static str,
    o: &'a Map<String, Value>,
}

impl Opts<'_> {
    fn bad(&self, key: &str, v: &Value) -> DslError {
        unsupported(format!("[{}] a [{key}] of [{v}] is not supported yet", self.rule))
    }

    /// ConstructingObjectParser: the constructor arguments it never saw
    fn required(&self, keys: &[&str]) -> Result<(), DslError> {
        let missing: Vec<&str> = keys.iter().copied().filter(|k| !self.o.contains_key(*k)).collect();
        if missing.is_empty() {
            Ok(())
        } else {
            Err(illegal(format!("Required [{}]", missing.join(", "))))
        }
    }

    /// declareString
    fn string(&self, key: &str) -> Result<Option<String>, DslError> {
        match self.o.get(key) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(v) => Err(self.bad(key, v)),
        }
    }

    /// declareInt: parser.intValue(), a number (a fraction truncated) or
    /// its text
    fn int(&self, key: &str) -> Result<Option<i32>, DslError> {
        let Some(v) = self.o.get(key) else { return Ok(None) };
        let d = match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => es_data::java_fmt::java_parse_double(s).ok(),
            _ => None,
        };
        match d {
            Some(d) if d.is_finite() && d >= i32::MIN as f64 && d <= i32::MAX as f64 => Ok(Some(d as i32)),
            _ => Err(self.bad(key, v)),
        }
    }

    /// declareBoolean
    fn boolean(&self, key: &str) -> Result<Option<bool>, DslError> {
        self.o.get(key).map(|v| crate::multi_term::boolean_value(self.rule, key, v)).transpose()
    }

    /// declareObjectArray of parseInnerIntervals: an array of rules, or one
    fn rules(&self, key: &str) -> Result<Vec<Rule>, DslError> {
        match self.o.get(key) {
            None => Ok(Vec::new()),
            Some(Value::Array(items)) => items.iter().map(|item| self.inner_rule(key, item)).collect(),
            Some(item @ Value::Object(_)) => Ok(vec![self.inner_rule(key, item)?]),
            Some(v) => Err(self.bad(key, v)),
        }
    }

    /// IntervalsSourceProvider.parseInnerIntervals
    fn inner_rule(&self, key: &str, item: &Value) -> Result<Rule, DslError> {
        let o = item.as_object().ok_or_else(|| self.bad(key, item))?;
        let mut entries = o.iter();
        let Some((name, v)) = entries.next() else {
            return Err(parsing("Expected [FIELD_NAME] but got [END_OBJECT]"));
        };
        let rule = parse_rule(name, v)?;
        if entries.next().is_some() {
            return Err(parsing("Expected [END_OBJECT] but got [FIELD_NAME]"));
        }
        Ok(rule)
    }

    /// The rule's ObjectParser over its `filter` field: what
    /// IntervalFilter.fromXContent throws, wrapped (explicit refusals
    /// stay as they are)
    fn filter(&self) -> Result<Option<Box<Filter>>, DslError> {
        self.filter_inner().map_err(|e| {
            if e.kind == "unsupported_query_exception" {
                return e;
            }
            let reason = format!("[{}] failed to parse field [filter]", self.rule);
            let mut wrapper = es_index::errors::EsException::java("x_content_parse_exception", reason.clone());
            wrapper.caused_by = Some(Box::new(crate::action::dsl_exception(e)));
            DslError { exception: Some(Box::new(wrapper)), ..err("x_content_parse_exception", reason) }
        })
    }

    /// IntervalFilter.fromXContent
    fn filter_inner(&self) -> Result<Option<Box<Filter>>, DslError> {
        let Some(v) = self.o.get("filter") else { return Ok(None) };
        let o = v.as_object().ok_or_else(|| self.bad("filter", v))?;
        let mut entries = o.iter();
        let Some((kind, spec)) = entries.next() else {
            return Err(parsing("Expected [FIELD_NAME] but got [END_OBJECT]"));
        };
        // Script.SCRIPT_PARSE_FIELD: the script, then the filter's end
        if kind == "script" {
            // (the filter's parser takes an object, not a script's string)
            if !spec.is_object() {
                return Err(err("x_content_parse_exception", format!("[script] Expected START_OBJECT but was: {}", token_name(spec))));
            }
            let script = crate::script::parse_script_json(spec).map_err(|e| {
                let kind = crate::script_score::leak_kind(&e.error_type);
                DslError { exception: Some(Box::new(e.clone())), ..err(kind, e.reason) }
            })?;
            if entries.next().is_some() {
                return Err(parsing("Expected [END_OBJECT] but got [FIELD_NAME]"));
            }
            return Ok(Some(Box::new(Filter { kind: kind.clone(), rule: None, script: Some(script) })));
        }
        let inner = spec
            .as_object()
            .ok_or_else(|| parsing(format!("Expected [START_OBJECT] but got [{}]", token_name(spec))))?;
        let mut inner_entries = inner.iter();
        let Some((name, rule)) = inner_entries.next() else {
            return Err(parsing("Expected [FIELD_NAME] but got [END_OBJECT]"));
        };
        let rule = parse_rule(name, rule)?;
        if inner_entries.next().is_some() || entries.next().is_some() {
            return Err(parsing("Expected [END_OBJECT] but got [FIELD_NAME]"));
        }
        Ok(Some(Box::new(Filter { kind: kind.to_lowercase(), rule: Some(rule), script: None })))
    }
}

// ---------------- building ----------------

/// The text field type a rule reads (TextFieldType): its name, whether it
/// indexes positions and its search analyzer.
#[derive(Clone)]
struct TextType {
    name: String,
    has_positions: bool,
    /// answersFromValues: a strictly columnar index's text field without
    /// positions reads its values for them (ReanalyzingIntervalsSource)
    from_values: bool,
    /// a field answering from its values that indexes no terms at all
    /// (scansEveryDocument) while the cluster disallows expensive queries
    expensive_refused: bool,
    /// a match_only_text field indexing terms: the values its intervals
    /// are read from (MatchOnlyTextFieldType.toIntervalsSource)
    values: Option<crate::reanalyzing::Values>,
    search_analyzer: Arc<NamedAnalyzer>,
    /// a text field's index_prefixes (min_chars, max_chars)
    index_prefixes: Option<(i32, i32)>,
}

/// IntervalQueryBuilder.doToQuery
fn to_query(field: &str, rule: &Rule, types: &FieldTypes) -> Result<Query, DslError> {
    // lenient with unmapped fields, the use_field ones of the rules too
    // (not of their filters: extractFields does not visit them)
    // (getFieldType: a pass-through alias reaches its source field's type,
    // but the IntervalQuery keeps the name the query gives)
    types.require_mapped(field)?;
    if types.kind(types.resolve(field)) == FieldKind::Unmapped {
        return Ok(Query::MatchNone);
    }
    let mut masked = Vec::new();
    rule.extract_fields(&mut masked);
    for f in &masked {
        types.require_mapped(f)?;
    }
    if masked.iter().any(|f| types.kind(types.resolve(f)) == FieldKind::Unmapped) {
        return Ok(Query::MatchNone);
    }
    // the fields the rules read, where one of them reads the values of a
    // match_only_text field: all of them must
    let reads_values = |f: &str| {
        types
            .mapped(types.resolve(f))
            .is_some_and(|m| m.phrase_values.is_some() || (matches!(m.type_name, "text" | es_data::mapping::annotated_text::ANNOTATED_TEXT) && (m.values.is_some() || m.positions_values.is_some())))
    };
    let read: Vec<&str> = std::iter::once(field).chain(masked.iter().map(String::as_str)).collect();
    if read.iter().any(|f| reads_values(f)) && !read.iter().all(|f| reads_values(f)) {
        return Err(unsupported(format!(
            "[intervals] on field [{field}] reading both a field's values and a field indexing positions (through [use_field]) is not supported yet"
        )));
    }
    let ft = text_type(field, types)?;
    let source = rule.source(&ft, types)?;
    // what a Lucene builder threw while the source was built
    if let Some(e) = source.build_error() {
        let kind = match e.java_type() {
            "IndexOutOfBoundsException" => "index_out_of_bounds_exception",
            _ => "illegal_argument_exception",
        };
        return Err(err(kind, e.to_string()));
    }
    if ft.values.is_none() {
        return Ok(Query::Intervals { field: field.to_string(), source: Arc::new(source) });
    }
    // each field read once, with the values its type reads
    let mut fields: Vec<(String, String, crate::reanalyzing::Values)> = Vec::new();
    for f in read {
        if fields.iter().any(|(n, _, _)| n == f) {
            continue;
        }
        let values = text_type(f, types)?.values.expect("a field reading values");
        fields.push((f.to_string(), types.resolve(f).to_string(), values));
    }
    Ok(crate::reanalyzing::intervals_reading_values(field, Arc::new(source), fields))
}

/// ExpansionLimitIntervalsSource.translate: a rule that expanded to more
/// terms than it may in a segment fails the shard with an
/// IllegalArgumentException naming the field of its interval query (the
/// first of the query's interval queries over that pattern, in the order
/// their scorers are made). None for any other failure.
pub(crate) fn search_failure(
    e: &(dyn std::error::Error + Send + Sync + 'static),
    query: &Query,
) -> Option<es_index::errors::EsException> {
    let t = e.downcast_ref::<iv::TooManyTerms>()?;
    let mut fields = Vec::new();
    interval_queries(query, &mut fields);
    let pattern = format!("({})", t.pattern);
    let field = fields
        .iter()
        .find(|(_, s)| s.to_string().contains(&pattern))
        .or(fields.first())
        .map(|(f, _)| f.as_str())?;
    Some(es_index::errors::EsException::illegal_argument(format!(
        "[intervals] rule on field [{field}] {t}; use a more selective pattern"
    )))
}

/// The interval queries of a query, in clause order.
fn interval_queries<'q>(q: &'q Query, out: &mut Vec<(&'q String, &'q IntervalsSource)>) {
    match q {
        Query::Intervals { field, source } => out.push((field, source)),
        Query::Bool { must, should, must_not, filter, .. } => {
            must.iter().chain(should).chain(must_not).chain(filter).for_each(|c| interval_queries(c, out))
        }
        Query::ConstantScore(inner) | Query::Boost { query: inner, .. } => interval_queries(inner, out),
        Query::FunctionScore { query, .. } => interval_queries(query, out),
        Query::DisMax { disjuncts, .. } => disjuncts.iter().for_each(|d| interval_queries(d, out)),
        Query::ToParentBlockJoin { child, parents, .. } => {
            interval_queries(child, out);
            interval_queries(parents, out);
        }
        _ => {}
    }
}

/// The field a rule names as a TextFamilyFieldType, or the failure of the
/// other field types' interval methods (TextFamilyFieldType, useField).
/// A pass-through alias reads its source field's type, named so
/// (MappedFieldType.name()), as the type failure names it; the unserved
/// cases name the field as it is given.
fn text_type(given: &str, types: &FieldTypes) -> Result<TextType, DslError> {
    let name = given;
    let not_text = |type_name: &str| {
        illegal(format!(
            "Can only use interval queries on text fields - not on [{}] which is of type [{type_name}]",
            types.resolve(given)
        ))
    };
    let resolved = types.resolve(given);
    match types.kind(resolved) {
        FieldKind::Unmapped => Err(unsupported(format!(
            "[intervals] a filter rule whose [use_field] [{name}] is unmapped is not supported yet"
        ))),
        FieldKind::FlattenedKeyed => Err(not_text("flattened")),
        FieldKind::Id => Err(not_text("_id")),
        _ => match types.mapped(resolved) {
            Some(m) if matches!(m.type_name, "text" | es_data::mapping::annotated_text::ANNOTATED_TEXT) => match &m.search_named {
                // a text field indexing no terms has no positions either
                Some(a) => Ok(TextType {
                    name: types.resolve(given).to_string(),
                    has_positions: m.indexed && m.has_positions,
                    from_values: m.values.is_some() || m.positions_from_values,
                    expensive_refused: m.values.is_some() && types.check_expensive(String::new).is_err(),
                    // reanalyzeIntervals: a strictly columnar index's text
                    // without positions reads its values
                    values: m.values.clone().or_else(|| m.positions_values.clone()),
                    search_analyzer: a.clone(),
                    index_prefixes: m.index_prefixes,
                }),
                None => Err(unsupported(format!("[intervals] on field [{name}] is not supported yet"))),
            },
            // MatchOnlyTextFieldType: each source reads the values
            // (ReanalyzingIntervalsSource)
            Some(m) if m.match_only_text => match (&m.phrase_values, &m.search_named) {
                (Some(p), Some(a)) => Ok(TextType {
                    name: types.resolve(given).to_string(),
                    has_positions: false,
                    from_values: false,
                    expensive_refused: false,
                    values: Some(p.values(types.resolve(given))?.clone()),
                    search_analyzer: a.clone(),
                    index_prefixes: None,
                }),
                _ => Err(unsupported(format!("[intervals] on the match_only_text field [{name}] is not supported yet"))),
            },
            Some(m) if !m.type_name.is_empty() => Err(not_text(m.type_name)),
            _ => Err(unsupported(format!("[intervals] on field [{name}] is not supported yet"))),
        },
    }
}

/// IndexAnalyzers.get: the named analyzer, None when the index has none
/// of that name (the rule then uses the field's search analyzer).
fn lookup_analyzer(name: &Option<String>, types: &FieldTypes) -> Result<Option<Arc<NamedAnalyzer>>, DslError> {
    let Some(name) = name else { return Ok(None) };
    match types.analyzers().get(name) {
        Resolved::Found(a) => Ok(Some(a)),
        Resolved::Missing => Ok(None),
        Resolved::NotSupported(_) => Err(unsupported(format!("[intervals] the analyzer [{name}] is not supported yet"))),
    }
}

/// The analyzer and field type of a rule with `analyzer` and `use_field`:
/// the named analyzer (looked up first), else the search analyzer of the
/// field read, which is the use_field's when there is one.
fn analyzer_and_type(
    analyzer: &Option<String>,
    use_field: &Option<String>,
    ft: &TextType,
    types: &FieldTypes,
) -> Result<(Arc<NamedAnalyzer>, TextType), DslError> {
    let named = lookup_analyzer(analyzer, types)?;
    let ft = match use_field {
        Some(u) => text_type(u, types)?,
        None => ft.clone(),
    };
    Ok((named.unwrap_or_else(|| ft.search_analyzer.clone()), ft))
}

/// Intervals.DEFAULT_MAX_EXPANSIONS
const DEFAULT_MAX_EXPANSIONS: usize = 128;

/// Intervals.fixField when the rule reads another field.
fn fixed(use_field: &Option<String>, source: IntervalsSource) -> IntervalsSource {
    match use_field {
        Some(u) => iv::fix_field(u, source),
        None => source,
    }
}

/// IntervalsSourceProvider.checkRegexLength (String.length: UTF-16 units)
fn check_regex_length(pattern: &str, rule: &str, types: &FieldTypes) -> Result<(), DslError> {
    let max = types.limits().max_regex_length;
    let len = pattern.encode_utf16().count();
    if len > max {
        return Err(illegal(format!(
            "The length of [{len}] used in the [{rule}] rule of the Intervals Query request has exceeded the allowed maximum of [{max}]. This maximum can be set by changing the [index.max_regex_length] index level setting."
        )));
    }
    Ok(())
}

/// TextFieldType.reanalyzeIntervals: a field without positions answers no
/// interval (nor from its values: that is the columnar modes')
fn with_positions(ft: &TextType, source: IntervalsSource) -> Result<IntervalsSource, DslError> {
    if ft.has_positions {
        Ok(source)
    } else if ft.expensive_refused {
        // reanalyzeIntervals: nothing narrows the documents a field
        // without terms reads
        Err(crate::dsl::expensive::refused(crate::dsl::expensive::not_indexed(&ft.name)))
    } else if ft.values.is_some() {
        Ok(source)
    } else if ft.from_values {
        Err(unsupported(format!(
            "[intervals] on the text field [{}], which a strictly columnar index keeps without positions, is not supported yet",
            ft.name
        )))
    } else {
        Err(illegal(format!("Cannot create intervals over field [{}] with no positions indexed", ft.name)))
    }
}

fn automaton_failure(e: ops::AutomatonError) -> DslError {
    crate::multi_term::automaton_error(e)
}

impl Rule {
    /// extractFields: the use_field of every rule, but those of filters
    fn extract_fields(&self, out: &mut Vec<String>) {
        match self {
            Rule::AnyOf { rules, .. } | Rule::AllOf { rules, .. } => rules.iter().for_each(|r| r.extract_fields(out)),
            Rule::Match { use_field, .. }
            | Rule::Prefix { use_field, .. }
            | Rule::Wildcard { use_field, .. }
            | Rule::Regexp { use_field, .. }
            | Rule::Fuzzy { use_field, .. }
            | Rule::Range { use_field, .. } => out.extend(use_field.iter().cloned()),
        }
    }

    /// IntervalsSourceProvider.getSource
    fn source(&self, ft: &TextType, types: &FieldTypes) -> Result<IntervalsSource, DslError> {
        match self {
            Rule::Match { query, max_gaps, ordered, analyzer, filter, use_field } => {
                let (analyzer, ft) = analyzer_and_type(analyzer, use_field, ft, types)?;
                let tokens = analyzer.analyze(query).tokens;
                let source = fixed(use_field, analyze_text(&ft, &tokens, *max_gaps, *ordered)?);
                match filter {
                    Some(f) => f.apply(source, &ft, types),
                    None => Ok(source),
                }
            }
            Rule::AnyOf { rules, filter } => {
                let sources = rules.iter().map(|r| r.source(ft, types)).collect::<Result<Vec<_>, _>>()?;
                let source = iv::or(sources);
                match filter {
                    Some(f) => f.apply(source, ft, types),
                    None => Ok(source),
                }
            }
            Rule::AllOf { rules, ordered, max_gaps, filter } => {
                let sources = rules.iter().map(|r| r.source(ft, types)).collect::<Result<Vec<_>, _>>()?;
                let source = combine_sources(sources, *max_gaps, *ordered);
                match filter {
                    Some(f) => f.apply(source, ft, types),
                    None => Ok(source),
                }
            }
            Rule::Prefix { prefix, analyzer, use_field } => {
                let (analyzer, ft) = analyzer_and_type(analyzer, use_field, ft, types)?;
                let term = analyzer.normalize(prefix);
                // TextFieldType.prefixIntervals: the index_prefixes
                // sub-field's (PrefixFieldType.intervals) when the field
                // indexes positions: past max_chars bytes Intervals.prefix
                // (its default expansions), from min_chars its term, below
                // a wildcard of the missing characters on it or the
                // field's term
                if let Some((min, max)) = ft.index_prefixes.filter(|_| ft.has_positions) {
                    let (min, max) = (min as usize, max as usize);
                    let prefix_field = format!("{}{}", ft.name, es_data::mapping::FAST_PREFIX_SUFFIX);
                    let length = term.len();
                    let source = if length > max {
                        let automaton = ops::prefix_automaton(term.as_bytes());
                        iv::multiterm(Arc::new(automaton), true, DEFAULT_MAX_EXPANSIONS, &format!("{term}*"))
                    } else if length >= min {
                        iv::fix_field(&prefix_field, iv::term(term.as_bytes()))
                    } else {
                        let wildcard = format!("{term}{}", "?".repeat(min - length));
                        let automaton =
                            ops::wildcard_automaton(&wildcard, DEFAULT_DETERMINIZE_WORK_LIMIT).map_err(automaton_failure)?;
                        let on_prefixes = iv::multiterm(Arc::new(automaton), false, max_clause_count(), &wildcard);
                        iv::or(vec![iv::fix_field(&prefix_field, on_prefixes), iv::term(term.as_bytes())])
                    };
                    return Ok(fixed(use_field, source));
                }
                // TextFieldType.prefixIntervals: Intervals.prefix
                let automaton = ops::prefix_automaton(term.as_bytes());
                let source = iv::multiterm(Arc::new(automaton), true, max_clause_count(), &format!("{term}*"));
                Ok(fixed(use_field, with_positions(&ft, source)?))
            }
            Rule::Wildcard { pattern, analyzer, use_field } => {
                check_regex_length(pattern, "wildcard", types)?;
                let (analyzer, ft) = analyzer_and_type(analyzer, use_field, ft, types)?;
                let pattern = analyzer.normalize(pattern);
                // Intervals.wildcard: WildcardQuery.toAutomaton
                let automaton = ops::wildcard_automaton(&pattern, DEFAULT_DETERMINIZE_WORK_LIMIT).map_err(automaton_failure)?;
                let source = iv::multiterm(Arc::new(automaton), false, max_clause_count(), &pattern);
                Ok(fixed(use_field, with_positions(&ft, source)?))
            }
            Rule::Regexp { pattern, analyzer, use_field } => {
                check_regex_length(pattern, "regexp", types)?;
                let (analyzer, ft) = analyzer_and_type(analyzer, use_field, ft, types)?;
                let pattern = analyzer.normalize(pattern);
                // Intervals.regexp: new RegExp(text) (every syntax flag),
                // determinized
                let automaton = core_codec_lucene::regexp::regexp_automaton(
                    &pattern,
                    core_codec_lucene::regexp::ALL,
                    0,
                    DEFAULT_DETERMINIZE_WORK_LIMIT,
                )
                .map_err(automaton_failure)?;
                let source = iv::multiterm(Arc::new(automaton), false, max_clause_count(), &pattern);
                Ok(fixed(use_field, with_positions(&ft, source)?))
            }
            Rule::Fuzzy { term, prefix_length, transpositions, fuzziness, analyzer, use_field } => {
                let (analyzer, ft) = analyzer_and_type(analyzer, use_field, ft, types)?;
                let normalized = analyzer.normalize(term);
                let max_edits = fuzziness.as_distance(term);
                // FuzzyQuery's checks (maxEdits within [0, 2] by asDistance)
                if *prefix_length < 0 {
                    return Err(illegal("prefixLength cannot be negative."));
                }
                // FuzzyQuery.getAutomata: a code point automaton, compiled
                // without simplify
                let automaton = core_codec_lucene::levenshtein::fuzzy_automaton(
                    &normalized,
                    max_edits,
                    *prefix_length,
                    *transpositions,
                );
                let source = iv::multiterm_normal(Arc::new(automaton), false, max_clause_count(), &normalized);
                Ok(fixed(use_field, with_positions(&ft, source)?))
            }
            Rule::Range { lower, upper, include_lower, include_upper, analyzer, use_field } => {
                let (analyzer, ft) = analyzer_and_type(analyzer, use_field, ft, types)?;
                let (lower, upper) = (analyzer.normalize(lower), analyzer.normalize(upper));
                // Intervals.range: TermRangeQuery.toAutomaton, binary
                let automaton = ops::term_range_automaton(
                    Some(lower.as_bytes()),
                    Some(upper.as_bytes()),
                    *include_lower,
                    *include_upper,
                );
                let source =
                    iv::multiterm(Arc::new(automaton), true, max_clause_count(), &format!("{{{lower},{upper}}}"));
                Ok(fixed(use_field, with_positions(&ft, source)?))
            }
        }
    }
}

impl Filter {
    /// IntervalFilter.filter: the filter's own source first, then the
    /// relation its type names
    fn apply(&self, input: IntervalsSource, ft: &TextType, types: &FieldTypes) -> Result<IntervalsSource, DslError> {
        // context.compile(script, IntervalFilterScript.CONTEXT), then
        // ScriptFilterSource ("FILTER(" + idOrCode + ")")
        if let Some(script) = &self.script {
            // the coordinator's mapping-free parse only checks the body
            let FieldTypes::Mapping(map) = types;
            if map.parse_only || map.coordinator {
                return Ok(input);
            }
            let compiled = IntervalScript::compile(script)?;
            return Ok(IntervalsSource::Filtered {
                name: format!("FILTER({})", script.id_or_code),
                source: Box::new(input),
                filter: Arc::new(compiled),
            });
        }
        let filter = self.rule.as_ref().expect("a relation's rule").source(ft, types)?;
        Ok(match self.kind.as_str() {
            "containing" => iv::containing(input, filter),
            "contained_by" => iv::contained_by(input, filter),
            "not_containing" => iv::not_containing(input, filter),
            "not_contained_by" => iv::not_contained_by(input, filter),
            "overlapping" => iv::overlapping(input, filter),
            "not_overlapping" => iv::non_overlapping(input, filter),
            "before" => iv::before(input, filter),
            "after" => iv::after(input, filter),
            other => return Err(illegal(format!("Unknown filter type [{other}]"))),
        })
    }
}

/// IntervalFilterScript.CONTEXT ("interval"): execute(Interval interval),
/// a boolean; no params
pub(crate) fn interval_context() -> &'static painless::Context {
    static CONTEXT: std::sync::OnceLock<painless::Context> = std::sync::OnceLock::new();
    CONTEXT.get_or_init(|| painless::Context {
        return_type: Some(painless::types::Ty::Prim(painless::types::Prim::Boolean)),
        compile_time: Vec::new(),
        globals: vec![("interval".into(), painless::types::Ty::class(painless::lookup::INTERVAL))],
        bindings: Vec::new(),
        classes: Vec::new(),
    })
}

/// An IntervalFilterScript instance (the factory's newInstance), run on
/// each interval ScriptFilterSource.accept is asked about
struct IntervalScript {
    script: painless::Script,
}

impl std::fmt::Debug for IntervalScript {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "IntervalScript({})", self.script.source())
    }
}

impl IntervalScript {
    /// scriptService.compile in the interval context; what is not
    /// served is refused
    /// A compile error is SearchExecutionContext.toQuery's "failed to
    /// create query: " over it.
    fn compile(script: &crate::script::Script) -> Result<IntervalScript, DslError> {
        let failed = |cause: es_index::errors::EsException| {
            let mut out =
                es_index::errors::EsException::new("query_shard_exception", format!("failed to create query: {}", cause.reason), 400);
            out.caused_by = Some(Box::new(cause));
            DslError { exception: Some(Box::new(out)), ..err("query_shard_exception", "compile error") }
        };
        let compilable = script.compilable().map_err(failed)?;
        let lang = compilable.lang;
        if lang == crate::lang_expression::LANG {
            let label = crate::lang_expression::script_label(script);
            return Err(failed(crate::lang_expression::refuse_context(compilable.source, &label, "interval")));
        }
        if lang != "painless" {
            return Err(unsupported(format!("[intervals] scripts in the [{lang}] language are not supported yet")));
        }
        let compiled = painless::compile(compilable.source, interval_context())
            .map_err(|e| failed(crate::script_score::script_exception(e)))?;
        Ok(IntervalScript { script: compiled })
    }
}

/// The Interval a script reads: the iterator's current interval
struct IntervalHandle;

impl painless::value::HostObject for IntervalHandle {
    fn class_name(&self) -> String {
        painless::lookup::INTERVAL.to_string()
    }
    fn supertypes(&self) -> Vec<String> {
        vec![painless::lookup::INTERVAL.to_string()]
    }
    fn handle(&self) -> u64 {
        0
    }
}

/// Interval.getStart, getEnd and getGaps of the current interval
struct IntervalBindings {
    start: i32,
    end: i32,
    gaps: i32,
}

impl painless::Bindings for IntervalBindings {
    fn call(&self, _: usize, _: &[painless::value::Value]) -> Result<painless::value::Value, painless::Cause> {
        unreachable!("the interval context binds no functions")
    }

    fn host_call(&self, _: u64, name: &str, args: &[painless::value::Value]) -> Option<Result<painless::value::Value, painless::Cause>> {
        use painless::value::Value as PValue;
        // Object's methods: one Interval per source, its identity hash
        // (the JVM's is arbitrary) taken from this instance's address
        let identity = ((self as *const IntervalBindings as usize) >> 4) as u32 as i32;
        Some(Ok(match (name, args.len()) {
            ("getStart", 0) => PValue::Int(self.start),
            ("getEnd", 0) => PValue::Int(self.end),
            ("getGaps", 0) => PValue::Int(self.gaps),
            ("toString", 0) => PValue::str(&format!("org.elasticsearch.index.query.IntervalFilterScript$Interval@{identity:x}")),
            ("hashCode", 0) => PValue::Int(identity),
            ("equals", 1) => PValue::Bool(matches!(&args[0], PValue::Host(h) if h.class_name() == painless::lookup::INTERVAL)),
            _ => return None,
        }))
    }
}

impl iv::IntervalAccept for IntervalScript {
    /// ScriptFilterSource.accept: interval.setIterator, then execute
    fn accept(&self, start: i32, end: i32, gaps: i32) -> Result<bool, core_codec_lucene::reader::BoxErr> {
        use painless::value::Value as PValue;
        let interval = PValue::Host(std::rc::Rc::new(IntervalHandle));
        let result = self
            .script
            .execute(&[interval], &IntervalBindings { start, end, gaps })
            .map_err(|e| Box::new(crate::script_score::script_exception(e)) as core_codec_lucene::reader::BoxErr)?;
        Ok(matches!(result, PValue::Bool(true)))
    }
}

// ---------------- IntervalBuilder ----------------

/// IntervalBuilder.NO_INTERVALS
fn no_intervals() -> IntervalsSource {
    iv::es_no_intervals()
}

/// TextFieldType.termIntervals
fn term_intervals(ft: &TextType, term: &str) -> Result<IntervalsSource, DslError> {
    with_positions(ft, iv::term(term.as_bytes()))
}

/// IntervalBuilder.analyzeText over the analyzer's tokens
fn analyze_text(ft: &TextType, tokens: &[Token], max_gaps: i32, ordered: bool) -> Result<IntervalsSource, DslError> {
    // phase 1: the tokens, and whether any is stacked or spans positions
    let has_synonyms = tokens.iter().any(|t| t.position_increment == 0);
    let is_graph = tokens.iter().any(|t| t.position_length > 1);
    // phase 2: a term, a graph, or a phrase
    match tokens {
        [] => Ok(no_intervals()),
        [t] => term_intervals(ft, &t.term),
        _ if is_graph => Ok(combine_sources(analyze_graph(ft, tokens)?, max_gaps, ordered)),
        _ if has_synonyms => analyze_synonyms(ft, tokens, max_gaps, ordered),
        _ => Ok(combine_sources(analyze_terms(ft, tokens)?, max_gaps, ordered)),
    }
}

/// IntervalBuilder.combineSources
fn combine_sources(mut sources: Vec<IntervalsSource>, max_gaps: i32, ordered: bool) -> IntervalsSource {
    match sources.len() {
        0 => return no_intervals(),
        1 => return sources.pop().expect("one"),
        _ => {}
    }
    if max_gaps == 0 && ordered {
        return iv::phrase(sources);
    }
    let inner = if ordered { iv::ordered(sources) } else { iv::unordered(sources) };
    if max_gaps == -1 {
        return inner;
    }
    iv::maxgaps(max_gaps, inner)
}

/// IntervalBuilder.analyzeTerms: each token's term, extended back over the
/// positions before it the analysis left empty
fn analyze_terms(ft: &TextType, tokens: &[Token]) -> Result<Vec<IntervalsSource>, DslError> {
    tokens
        .iter()
        .map(|t| Ok(extend(term_intervals(ft, &t.term)?, t.position_increment as i32 - 1)))
        .collect()
}

/// IntervalBuilder.extend
fn extend(source: IntervalsSource, preceding_spaces: i32) -> IntervalsSource {
    if preceding_spaces == 0 {
        return source;
    }
    iv::extend(source, preceding_spaces, 0)
}

/// IntervalBuilder.analyzeSynonyms: a disjunction of the terms stacked at
/// each position
fn analyze_synonyms(ft: &TextType, tokens: &[Token], max_gaps: i32, ordered: bool) -> Result<IntervalsSource, DslError> {
    let mut terms = Vec::new();
    let mut synonyms: Vec<IntervalsSource> = Vec::new();
    let mut spaces = 0;
    for t in tokens {
        let inc = t.position_increment as i32;
        if inc > 0 {
            match synonyms.len() {
                0 => {}
                1 => terms.push(extend(synonyms.pop().expect("one"), spaces)),
                _ => terms.push(extend(iv::or(std::mem::take(&mut synonyms)), spaces)),
            }
            synonyms.clear();
            spaces = inc - 1;
        }
        synonyms.push(term_intervals(ft, &t.term)?);
    }
    if synonyms.len() == 1 {
        terms.push(extend(synonyms.pop().expect("one"), spaces));
    } else {
        terms.push(extend(iv::or(synonyms), spaces));
    }
    Ok(combine_sources(terms, max_gaps, ordered))
}

/// A failure of GraphTokenStreamFiniteStrings (as match_query reports it)
fn graph_failure(reason: String) -> DslError {
    let kind = if reason.starts_with("Malformed") { "illegal_state_exception" } else { "illegal_argument_exception" };
    err(kind, reason)
}

/// IntervalBuilder.analyzeGraph: per stretch between articulation points,
/// a disjunction of the phrases of its paths where it has side paths,
/// else the terms of its one path
fn analyze_graph(ft: &TextType, tokens: &[Token]) -> Result<Vec<IntervalsSource>, DslError> {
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
        let paths = graph.finite_strings(start, end).map_err(graph_failure)?;
        if graph.has_side_path(start) {
            let mut phrases = Vec::new();
            for path in &paths {
                let phrase = combine_sources(analyze_terms(ft, path)?, 0, true);
                if phrases.len() >= max_clause_count() {
                    return Err(err("too_many_clauses", format!("maxClauseCount is set to {}", max_clause_count())));
                }
                phrases.push(phrase);
            }
            if !phrases.is_empty() {
                clauses.push(iv::or(phrases));
            }
        } else if let Some(path) = paths.first() {
            clauses.extend(analyze_terms(ft, path)?);
        }
    }
    Ok(clauses)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_parse_with_their_defaults_and_failures() {
        let rule = |v: Value| {
            let (k, v) = v.as_object().unwrap().iter().next().map(|(k, v)| (k.clone(), v.clone())).unwrap();
            parse_rule(&k, &v).map_err(|e| e.reason)
        };
        assert_eq!(
            rule(serde_json::json!({"match": {"query": "a b"}})),
            Ok(Rule::Match { query: "a b".into(), max_gaps: -1, ordered: false, analyzer: None, filter: None, use_field: None })
        );
        assert_eq!(rule(serde_json::json!({"match": {"ordered": true}})).unwrap_err(), "Required [query]");
        assert_eq!(
            rule(serde_json::json!({"nope": {}})).unwrap_err(),
            "Unknown interval type [nope], expecting one of [match, any_of, all_of, prefix, wildcard, regexp, range]"
        );
        assert_eq!(
            rule(serde_json::json!({"range": {"gte": "a", "gt": "b", "lt": "c"}})).unwrap_err(),
            "Either [gte] or [gt], one of them must be provided"
        );
        assert_eq!(rule(serde_json::json!({"range": {"gte": "a"}})).unwrap_err(), "Either [lte] or [lt], one of them must be provided");
        assert_eq!(
            rule(serde_json::json!({"all_of": {"intervals": [{"match": {"query": "a"}, "prefix": {"prefix": "b"}}]}})).unwrap_err(),
            "Expected [END_OBJECT] but got [FIELD_NAME]"
        );
        assert_eq!(
            rule(serde_json::json!({"match": {"query": "a", "filter": {"Containing": {"match": {"query": "b"}}}}})),
            Ok(Rule::Match {
                query: "a".into(),
                max_gaps: -1,
                ordered: false,
                analyzer: None,
                filter: Some(Box::new(Filter {
                    kind: "containing".into(),
                    rule: Some(Rule::Match {
                        query: "b".into(),
                        max_gaps: -1,
                        ordered: false,
                        analyzer: None,
                        filter: None,
                        use_field: None,
                    }),
                    script: None,
                })),
                use_field: None,
            })
        );
        assert_eq!(
            rule(serde_json::json!({"match": {"query": "a", "filter": {"containing": {}}}})).unwrap_err(),
            "[match] failed to parse field [filter]"
        );
        let Ok(Rule::Match { filter: Some(f), .. }) =
            rule(serde_json::json!({"match": {"query": "a", "filter": {"script": {"source": "interval.start > 3"}}}}))
        else {
            panic!("a script filter")
        };
        assert_eq!(f.script.as_ref().map(|s| s.id_or_code.as_str()), Some("interval.start > 3"));
        let compiled = IntervalScript::compile(f.script.as_ref().unwrap()).unwrap();
        use iv::IntervalAccept;
        assert!(!compiled.accept(3, 3, 0).unwrap());
        assert!(compiled.accept(4, 4, 0).unwrap());
    }
}
