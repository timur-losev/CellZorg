// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/...):
//   index/query/AbstractQueryBuilder.java (writeTo, the StreamInput constructor,
//     rewrite's inherited name and boost, maybeConvertToBytesRef/ToString,
//     writeQueries/readQueries, boostAndQueryNameToXContent)
//   index/query/{MatchAll,MatchNone,Term,BaseTerm,Terms,Match,MatchPhrase,Bool,Range,
//     Exists,Prefix,Wildcard,Regexp,Ids,ConstantScore,DisMax,Boosting,Nested,
//     QueryString,MatchPhrasePrefix,MatchBoolPrefix,MultiMatch,CombinedFields,
//     Fuzzy,SpanTerm,SpanNear,SpanOr,SpanFirst,SpanNot,SpanContaining,SpanWithin,
//     SpanMultiTerm,FieldMaskingSpan,Script,TermsSet,DistanceFeature}QueryBuilder.java
//     (SpanNearQueryBuilder's SpanGapQueryBuilder too) and
//     index/query/SimpleQueryStringBuilder.java
//   script/{Script,ScriptType}.java (parse, the Builder, writeTo, the
//     StreamInput constructor, toXContent)
//   common/io/stream/StreamOutput.java (writeMapWithConsistentOrder)
//   index/query/functionscore/{FunctionScoreQueryBuilder (and its
//     FilterFunctionBuilder),ScoreFunctionBuilder,WeightBuilder,
//     FieldValueFactorFunctionBuilder,RandomScoreFunctionBuilder,
//     ScriptScoreFunctionBuilder,DecayFunctionBuilder,DecayFunctionParser}.java,
//     common/lucene/search/function/{CombineFunction,FieldValueFactorFunction,
//     FunctionScoreQuery}.java (the enums' order), search/MultiValueMode.java
//   index/query/functionscore/ScriptScoreQueryBuilder.java,
//   search/aggregations/bucket/sampler/random/RandomSamplingQueryBuilder.java
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/RankFeatureQueryBuilder.java
//     (PARSER, its ScoreFunctions' writeTo and readScoreFunction)
//     (fromXContent, doWriteTo, the StreamInput constructors, doXContent, the
//     context-free doRewrite)
//   index/query/{GeoBoundingBox,GeoDistance,GeoShape}QueryBuilder.java,
//     index/query/AbstractGeometryQueryBuilder.java (doWriteTo, the StreamInput
//     constructors, the parsed params' boost), index/query/GeoValidationMethod.java,
//     common/geo/{GeometryIO,GeoBoundingBox,ShapeRelation,SpatialStrategy,
//     GeoDistance,GeoJson}.java (writeGeometry/readGeometry, getGeoJsonName, the
//     enums' order), common/unit/DistanceUnit.java (the order),
//     StreamOutput.writeGeoPoint, and libs/geo/src/main/java/org/elasticsearch/
//     geometry/{Point,Rectangle,Circle}.java (the EMPTY constructors)
//   index/query/MoreLikeThisQueryBuilder.java (fromXContent, the defaults of
//     common/lucene/search/{XMoreLikeThis,MoreLikeThisQuery}.java, doWriteTo, the
//     StreamInput constructor; Item's parse, writeTo, StreamInput constructor
//     and toXContent), index/VersionType.java (the byte values, fromString),
//     common/xcontent/XContentHelper.java (writeTo of an XContentType)
//   index/query/{IntervalQueryBuilder,IntervalsSourceProvider}.java (fromXContent and
//     each provider's PARSER, doWriteTo and writeTo, the StreamInput constructors,
//     IntervalFilter, toXContent)
//   (from the repository root) modules/parent-join/src/main/java/org/elasticsearch/join/query/ParentIdQueryBuilder.java
//     and modules/bitmap/src/main/java/org/elasticsearch/index/query/bitmapterms/BitmapTermsQueryBuilder.java
//     (fromXContent, doWriteTo, the StreamInput constructors, doXContent)
//   index/query/{Operator,ZeroTermsQueryOption}.java, common/unit/Fuzziness.java,
//   index/query/RegexpFlag.java, index/query/MultiMatchQueryBuilder.java (Type),
//   index/search/QueryParserHelper.java (parseFieldsAndWeights)
//   common/io/stream/StreamOutput.java (writeNamedWriteable: the name, then the body)
//
// A query builder as the transport layer and the percolator's stored
// queries serialize it (writeNamedWriteable). Requests reach this engine as
// JSON, which its query parser checks; `from_json` builds the builder state
// fromXContent gives the same (already valid) JSON — the value types
// (objectBytes: a string as a BytesRef, a number as Integer, Long,
// BigInteger or Double; objectText: a string as a String) and the defaults —,
// `write`/`read` are doWriteTo and the StreamInput constructor, `to_json` is
// toXContent, which the query parser reads back, and `rewrite` the rewrite a
// QueryRewriteContext without a shard performs (an empty bool is match_all,
// a match_none clause empties its parent). A builder outside this set is
// refused as not supported.

use es_codec::stream::{Generic, StreamError, StreamIn, StreamOut};
use serde_json::{json, Map, Value};

/// A builder outside the ported set (its name)
#[derive(Debug, Clone, PartialEq)]
pub struct Unsupported(pub String);

/// The ordinals of MultiMatchQueryBuilder.Type
const MULTI_MATCH_TYPES: [&str; 6] = ["best_fields", "most_fields", "cross_fields", "phrase", "phrase_prefix", "bool_prefix"];

/// RegexpFlag.ALL: RegExp.ALL | RegExp.DEPRECATED_COMPLEMENT
const DEFAULT_REGEXP_FLAGS: i32 = crate::multi_term::ALL_FLAGS;
/// Operations.DEFAULT_DETERMINIZE_WORK_LIMIT
const DEFAULT_MAX_DETERMINIZED_STATES: i32 = 10000;
/// FuzzyQuery.defaultMaxExpansions
const DEFAULT_MAX_EXPANSIONS: i32 = 50;

/// Fuzziness: its text and, for AUTO:low,high other than 3,6, the bounds
#[derive(Debug, Clone, PartialEq)]
pub struct Fuzziness {
    pub text: String,
    pub custom: Option<(i32, i32)>,
}

impl Fuzziness {
    fn auto() -> Fuzziness {
        Fuzziness { text: "AUTO".into(), custom: None }
    }

    /// Fuzziness.parse of a value the query parser accepted
    fn parse(v: &Value) -> Fuzziness {
        match v {
            Value::Number(n) => Fuzziness { text: edits(n.as_f64().unwrap_or(0.0) as i32), custom: None },
            other => {
                let upper = text(other).to_uppercase();
                if upper == "AUTO" {
                    return Fuzziness::auto();
                }
                if let Some(rest) = upper.strip_prefix("AUTO:") {
                    let mut parts = rest.split(',').map(|p| p.parse::<i32>().unwrap_or(0));
                    let (low, high) = (parts.next().unwrap_or(3), parts.next().unwrap_or(6));
                    return Fuzziness { text: "AUTO".into(), custom: ((low, high) != (3, 6)).then_some((low, high)) };
                }
                Fuzziness { text: edits(upper.parse::<f32>().unwrap_or(0.0) as i32), custom: None }
            }
        }
    }

    fn as_string(&self) -> String {
        match self.custom {
            Some((low, high)) => format!("{}:{low},{high}", self.text),
            None => self.text.clone(),
        }
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_string(&self.text);
        match self.custom {
            Some((low, high)) => {
                out.write_bool(true);
                out.write_vint(low);
                out.write_vint(high);
            }
            None => out.write_bool(false),
        }
    }

    fn read(input: &mut StreamIn) -> Result<Fuzziness, StreamError> {
        let text = input.read_string()?;
        let custom = if input.read_bool()? { Some((input.read_vint()?, input.read_vint()?)) } else { None };
        Ok(Fuzziness { text, custom })
    }
}

/// Fuzziness.fromEdits
fn edits(n: i32) -> String {
    n.to_string()
}

/// A Script: its type (stored or inline), language, source or id,
/// compiler options (None for a stored script) and params (a HashMap,
/// as parser.map() reads them)
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptState {
    pub stored: bool,
    pub lang: Option<String>,
    pub id_or_code: String,
    pub options: Option<Vec<(String, String)>>,
    pub params: Vec<(String, Generic)>,
}

impl ScriptState {
    /// Script.parse(parser) with Script.DEFAULT_SCRIPT_LANG: a string is
    /// an inline source; an object holds source (or inline) or id (or
    /// stored), lang, options and params. A source given as an object is
    /// its JSON text, with the content_type option.
    fn from_json(v: &Value) -> ScriptState {
        let inline = |code: String| ScriptState {
            stored: false,
            lang: Some("painless".into()),
            id_or_code: code,
            options: Some(Vec::new()),
            params: Vec::new(),
        };
        let Some(o) = v.as_object() else {
            return inline(text(v));
        };
        let mut options: Vec<(String, String)> = Vec::new();
        let mut s = match o.get("id").or_else(|| o.get("stored")) {
            Some(id) => ScriptState { stored: true, lang: None, id_or_code: text(id), options: None, params: Vec::new() },
            None => {
                let source = o.get("source").or_else(|| o.get("inline")).unwrap_or(&Value::Null);
                let code = match source {
                    Value::Object(_) => {
                        options.push(("content_type".into(), "application/json".into()));
                        crate::json::value(source)
                    }
                    other => text(other),
                };
                inline(code)
            }
        };
        if let Some(lang) = o.get("lang") {
            s.lang = Some(text(lang));
        }
        // setOptions: putAll into the HashMap
        if let Some(Value::Object(given)) = o.get("options") {
            for (k, v) in given {
                options.retain(|(have, _)| have != k);
                options.push((k.clone(), text(v)));
            }
        }
        if !s.stored {
            s.options = Some(hash_ordered(options));
        }
        if let Some(Value::Object(params)) = o.get("params") {
            s.params = hash_ordered(params.iter().map(|(k, v)| (k.clone(), map_value(v))).collect());
        }
        s
    }

    /// Script.writeTo
    fn write(&self, out: &mut StreamOut) {
        out.write_vint(i32::from(self.stored));
        out.write_optional_string(self.lang.as_deref());
        out.write_string(&self.id_or_code);
        match &self.options {
            Some(options) => {
                let entries: Vec<(String, Generic)> = options.iter().map(|(k, v)| (k.clone(), Generic::String(v.clone()))).collect();
                write_map_with_consistent_order(out, &entries);
            }
            None => out.write_byte(0xFF),
        }
        write_map_with_consistent_order(out, &self.params);
    }

    /// The StreamInput constructor
    fn read(input: &mut StreamIn) -> Result<ScriptState, ReadError> {
        let stored = match input.read_vint()? {
            0 => false,
            1 => true,
            other => return Err(ReadError::Unsupported(format!("script type [{other}]"))),
        };
        let lang = input.read_optional_string()?;
        let id_or_code = input.read_string()?;
        let options = match input.read_generic()? {
            Generic::Null => None,
            Generic::Map { entries, .. } => Some(hash_ordered(entries.iter().map(|(k, v)| (generic_text(k), generic_text(v))).collect())),
            _ => return Err(ReadError::Unsupported("script options".into())),
        };
        let params = match input.read_generic()? {
            Generic::Map { entries, .. } => hash_ordered(entries.into_iter().map(|(k, v)| (generic_text(&k), v)).collect()),
            _ => Vec::new(),
        };
        Ok(ScriptState { stored, lang, id_or_code, options, params })
    }

    /// Script.toXContent
    fn to_json(&self) -> Value {
        let mut o = Map::new();
        let content_type = self.options.as_ref().and_then(|opts| opts.iter().find(|(k, _)| k == "content_type")).map(|(_, v)| v.as_str());
        if self.stored {
            o.insert("id".into(), json!(self.id_or_code));
        } else if content_type == Some("application/json") {
            o.insert("source".into(), serde_json::from_str(&self.id_or_code).unwrap_or_else(|_| json!(self.id_or_code)));
        } else {
            o.insert("source".into(), json!(self.id_or_code));
        }
        if let Some(lang) = &self.lang {
            o.insert("lang".into(), json!(lang));
        }
        if let Some(options) = self.options.as_ref().filter(|opts| !opts.is_empty()) {
            o.insert("options".into(), Value::Object(options.iter().map(|(k, v)| (k.clone(), json!(v))).collect()));
        }
        if !self.params.is_empty() {
            o.insert("params".into(), Value::Object(self.params.iter().map(|(k, v)| (k.clone(), generic_json(v))).collect()));
        }
        Value::Object(o)
    }
}

/// MoreLikeThisQueryBuilder.Item: a document by index and id, or an
/// artificial one (its source as copyCurrentStructure writes it)
#[derive(Debug, Clone, PartialEq)]
pub struct MltItem {
    pub index: Option<String>,
    pub id: Option<String>,
    pub doc: Option<Vec<u8>>,
    pub fields: Option<Vec<String>>,
    /// a HashMap (readPerFieldAnalyzer), in its order
    pub per_field_analyzer: Option<Vec<(String, String)>>,
    pub routing: Option<String>,
    pub version: i64,
    /// VersionType's byte value
    pub version_type: i8,
}

impl MltItem {
    /// Item.parse (the query parsed already checked it)
    fn from_json(o: &Map<String, Value>) -> MltItem {
        let mut item = MltItem { index: None, id: None, doc: None, fields: None, per_field_analyzer: None, routing: None, version: -3, version_type: 0 };
        for (k, v) in o {
            match k.as_str() {
                "_index" => item.index = Some(text(v)),
                "_id" => item.id = Some(text(v)),
                "doc" => item.doc = Some(crate::json::value(v).into_bytes()),
                "fields" => item.fields = v.as_array().map(|a| a.iter().map(text).collect()),
                "per_field_analyzer" => {
                    let entries: Vec<(String, String)> = v.as_object().map(|m| m.iter().map(|(k, v)| (k.clone(), text(v))).collect()).unwrap_or_default();
                    item.per_field_analyzer = Some(hash_ordered(entries));
                }
                "routing" => item.routing = Some(text(v)),
                "version" => item.version = v.as_i64().unwrap_or_else(|| text(v).parse().unwrap_or(-3)),
                "version_type" => {
                    item.version_type = match text(v).as_str() {
                        "external" | "external_gt" => 1,
                        "external_gte" => 2,
                        _ => 0,
                    }
                }
                _ => {}
            }
        }
        item
    }

    /// Item.writeTo
    fn write(&self, out: &mut StreamOut) {
        out.write_optional_string(self.index.as_deref());
        out.write_bool(self.doc.is_some());
        match &self.doc {
            Some(doc) => {
                out.write_generic(&Generic::BytesReference(doc.clone()));
                // XContentHelper.writeTo: XContentType.JSON's ordinal
                out.write_vint(0);
            }
            None => out.write_string(self.id.as_deref().unwrap_or_default()),
        }
        write_optional_strings(out, self.fields.as_deref());
        out.write_generic(&match &self.per_field_analyzer {
            Some(m) => Generic::Map { linked: false, entries: m.iter().map(|(k, v)| (Generic::String(k.clone()), Generic::String(v.clone()))).collect() },
            None => Generic::Null,
        });
        out.write_optional_string(self.routing.as_deref());
        out.write_long(self.version);
        out.write_byte(self.version_type as u8);
    }

    fn read(input: &mut StreamIn) -> Result<MltItem, ReadError> {
        let index = input.read_optional_string()?;
        let (doc, id) = if input.read_bool()? {
            let doc = match input.read_generic()? {
                Generic::BytesReference(b) => b,
                _ => return Err(ReadError::Unsupported("more_like_this (a document that is not a BytesReference)".into())),
            };
            if input.read_vint()? != 0 {
                return Err(ReadError::Unsupported("more_like_this (a document that is not JSON)".into()));
            }
            (Some(doc), None)
        } else {
            (None, Some(input.read_string()?))
        };
        let fields = read_optional_strings(input)?;
        let per_field_analyzer = match input.read_generic()? {
            Generic::Null => None,
            Generic::Map { entries, .. } => Some(entries.iter().map(|(k, v)| (generic_text(k), generic_text(v))).collect()),
            _ => return Err(ReadError::Unsupported("more_like_this (per_field_analyzer)".into())),
        };
        let routing = input.read_optional_string()?;
        let version = input.read_long()?;
        let version_type = input.read_byte()? as i8;
        Ok(MltItem { index, id, doc, fields, per_field_analyzer, routing, version, version_type })
    }

    /// Item.toXContent
    fn to_json(&self) -> Value {
        let mut o = Map::new();
        if let Some(i) = &self.index {
            o.insert("_index".into(), json!(i));
        }
        if let Some(i) = &self.id {
            o.insert("_id".into(), json!(i));
        }
        if let Some(d) = &self.doc {
            o.insert("doc".into(), serde_json::from_slice(d).unwrap_or(Value::Null));
        }
        if let Some(f) = &self.fields {
            o.insert("fields".into(), json!(f));
        }
        if let Some(m) = &self.per_field_analyzer {
            o.insert("per_field_analyzer".into(), Value::Object(m.iter().map(|(k, v)| (k.clone(), json!(v))).collect()));
        }
        if let Some(r) = &self.routing {
            o.insert("routing".into(), json!(r));
        }
        if self.version != -3 {
            o.insert("version".into(), json!(self.version));
        }
        match self.version_type {
            1 => {
                o.insert("version_type".into(), json!("external"));
            }
            2 => {
                o.insert("version_type".into(), json!("external_gte"));
            }
            _ => {}
        }
        Value::Object(o)
    }
}

/// MoreLikeThisQueryBuilder
#[derive(Debug, Clone, PartialEq)]
pub struct MoreLikeThis {
    pub fields: Option<Vec<String>>,
    pub like_texts: Vec<String>,
    pub like_items: Vec<MltItem>,
    pub unlike_texts: Vec<String>,
    pub unlike_items: Vec<MltItem>,
    pub max_query_terms: i32,
    pub min_term_freq: i32,
    pub min_doc_freq: i32,
    pub max_doc_freq: i32,
    pub min_word_length: i32,
    pub max_word_length: i32,
    pub stop_words: Option<Vec<String>>,
    pub analyzer: Option<String>,
    pub minimum_should_match: String,
    pub boost_terms: f32,
    pub include: bool,
    pub fail_on_unsupported_field: bool,
}

impl MoreLikeThis {
    /// fromXContent: like and unlike a text or an array of texts (an
    /// object is a document, refused here), the defaults of XMoreLikeThis
    /// and MoreLikeThisQuery
    fn from_json(o: &Map<String, Value>) -> Result<MoreLikeThis, Unsupported> {
        // parseLikeField: a text, or an object (an Item, whose term
        // vectors doToQuery fetches)
        let texts_and_items = |k: &str| -> (Vec<String>, Vec<MltItem>) {
            let values: Vec<&Value> = match o.get(k) {
                None => Vec::new(),
                Some(Value::Array(a)) => a.iter().collect(),
                Some(v) => vec![v],
            };
            let mut texts = Vec::new();
            let mut items = Vec::new();
            for v in values {
                match v {
                    Value::Object(item) => items.push(MltItem::from_json(item)),
                    other => texts.push(text(other)),
                }
            }
            (texts, items)
        };
        let (like_texts, like_items) = texts_and_items("like");
        let (unlike_texts, unlike_items) = texts_and_items("unlike");
        let strings = |k: &str| o.get(k).and_then(Value::as_array).map(|a| a.iter().map(text).collect::<Vec<_>>());
        let int = |k: &str, default: i32| o.get(k).map(int_value).unwrap_or(default);
        Ok(MoreLikeThis {
            fields: strings("fields"),
            like_texts,
            like_items,
            unlike_texts,
            unlike_items,
            max_query_terms: int("max_query_terms", 25),
            min_term_freq: int("min_term_freq", 2),
            min_doc_freq: int("min_doc_freq", 5),
            max_doc_freq: int("max_doc_freq", i32::MAX),
            min_word_length: int("min_word_length", 0),
            max_word_length: int("max_word_length", 0),
            stop_words: strings("stop_words"),
            analyzer: o.get("analyzer").map(text),
            minimum_should_match: o.get("minimum_should_match").map(text).unwrap_or_else(|| "30%".into()),
            boost_terms: o.get("boost_terms").map(float_value).unwrap_or(0.0),
            include: o.get("include").is_some_and(bool_value),
            fail_on_unsupported_field: o.get("fail_on_unsupported_field").is_none_or(bool_value),
        })
    }

    /// doWriteTo
    fn write(&self, out: &mut StreamOut) {
        write_optional_strings(out, self.fields.as_deref());
        write_strings(out, &self.like_texts);
        out.write_vint(self.like_items.len() as i32);
        for item in &self.like_items {
            item.write(out);
        }
        write_strings(out, &self.unlike_texts);
        out.write_vint(self.unlike_items.len() as i32);
        for item in &self.unlike_items {
            item.write(out);
        }
        for v in [self.max_query_terms, self.min_term_freq, self.min_doc_freq, self.max_doc_freq, self.min_word_length, self.max_word_length] {
            out.write_vint(v);
        }
        write_optional_strings(out, self.stop_words.as_deref());
        out.write_optional_string(self.analyzer.as_deref());
        out.write_string(&self.minimum_should_match);
        out.write_generic(&Generic::Float(self.boost_terms));
        out.write_bool(self.include);
        out.write_bool(self.fail_on_unsupported_field);
    }

    fn read(input: &mut StreamIn) -> Result<MoreLikeThis, ReadError> {
        let items = |input: &mut StreamIn| -> Result<Vec<MltItem>, ReadError> {
            let n = input.read_vint()?;
            (0..n).map(|_| MltItem::read(input)).collect()
        };
        let fields = read_optional_strings(input)?;
        let like_texts = read_strings(input)?;
        let like_items = items(input)?;
        let unlike_texts = read_strings(input)?;
        let unlike_items = items(input)?;
        let mut ints = [0i32; 6];
        for v in &mut ints {
            *v = input.read_vint()?;
        }
        let stop_words = read_optional_strings(input)?;
        let analyzer = input.read_optional_string()?;
        let minimum_should_match = input.read_string()?;
        let boost_terms = match input.read_generic()? {
            Generic::Float(f) => f,
            _ => return Err(ReadError::Unsupported("more_like_this (boost_terms)".into())),
        };
        Ok(MoreLikeThis {
            fields,
            like_texts,
            like_items,
            unlike_texts,
            unlike_items,
            max_query_terms: ints[0],
            min_term_freq: ints[1],
            min_doc_freq: ints[2],
            max_doc_freq: ints[3],
            min_word_length: ints[4],
            max_word_length: ints[5],
            stop_words,
            analyzer,
            minimum_should_match,
            boost_terms,
            include: input.read_bool()?,
            fail_on_unsupported_field: input.read_bool()?,
        })
    }

    fn to_json(&self, o: &mut Map<String, Value>) {
        if let Some(f) = &self.fields {
            o.insert("fields".into(), json!(f));
        }
        let like = |texts: &[String], items: &[MltItem]| -> Value {
            Value::Array(texts.iter().map(|t| json!(t)).chain(items.iter().map(MltItem::to_json)).collect())
        };
        o.insert("like".into(), like(&self.like_texts, &self.like_items));
        if !self.unlike_texts.is_empty() || !self.unlike_items.is_empty() {
            o.insert("unlike".into(), like(&self.unlike_texts, &self.unlike_items));
        }
        o.insert("max_query_terms".into(), json!(self.max_query_terms));
        o.insert("min_term_freq".into(), json!(self.min_term_freq));
        o.insert("min_doc_freq".into(), json!(self.min_doc_freq));
        o.insert("max_doc_freq".into(), json!(self.max_doc_freq));
        o.insert("min_word_length".into(), json!(self.min_word_length));
        o.insert("max_word_length".into(), json!(self.max_word_length));
        if let Some(sw) = &self.stop_words {
            o.insert("stop_words".into(), json!(sw));
        }
        if let Some(a) = &self.analyzer {
            o.insert("analyzer".into(), json!(a));
        }
        o.insert("minimum_should_match".into(), json!(self.minimum_should_match));
        o.insert("boost_terms".into(), float_json(self.boost_terms));
        o.insert("include".into(), json!(self.include));
        o.insert("fail_on_unsupported_field".into(), json!(self.fail_on_unsupported_field));
    }
}

/// writeStringArray
fn write_strings(out: &mut StreamOut, v: &[String]) {
    out.write_vint(v.len() as i32);
    for s in v {
        out.write_string(s);
    }
}

/// writeOptionalStringArray
fn write_optional_strings(out: &mut StreamOut, v: Option<&[String]>) {
    match v {
        Some(v) => {
            out.write_bool(true);
            write_strings(out, v);
        }
        None => out.write_bool(false),
    }
}

fn read_strings(input: &mut StreamIn) -> Result<Vec<String>, StreamError> {
    let n = input.read_vint()?;
    (0..n).map(|_| input.read_string()).collect()
}

fn read_optional_strings(input: &mut StreamIn) -> Result<Option<Vec<String>>, StreamError> {
    Ok(if input.read_bool()? { Some(read_strings(input)?) } else { None })
}

/// An IntervalsSourceProvider: match, any_of, all_of, prefix, wildcard,
/// regexp, fuzzy or range
#[derive(Debug, Clone, PartialEq)]
pub enum IntervalsRule {
    Match {
        query: String,
        max_gaps: i32,
        ordered: bool,
        analyzer: Option<String>,
        filter: Option<Box<IntervalFilter>>,
        use_field: Option<String>,
    },
    AnyOf {
        subs: Vec<IntervalsRule>,
        filter: Option<Box<IntervalFilter>>,
    },
    AllOf {
        ordered: bool,
        subs: Vec<IntervalsRule>,
        max_gaps: i32,
        filter: Option<Box<IntervalFilter>>,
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

/// IntervalFilter: its type (lowercased) over a rule, or a script
#[derive(Debug, Clone, PartialEq)]
pub struct IntervalFilter {
    pub kind: String,
    pub rule: Option<IntervalsRule>,
    pub script: Option<ScriptState>,
}

impl IntervalsRule {
    /// IntervalsSourceProvider.fromXContent over `{name: body}`, the
    /// defaults of each PARSER
    fn from_json(v: &Value) -> IntervalsRule {
        let (name, body) = v.as_object().and_then(|o| o.iter().next()).map(|(k, v)| (k.as_str(), v.clone())).unwrap_or(("", Value::Null));
        let o = body.as_object().cloned().unwrap_or_default();
        let opt = |k: &str| o.get(k).map(text);
        let filter = || o.get("filter").map(|f| Box::new(IntervalFilter::from_json(f)));
        let subs = || o.get("intervals").and_then(Value::as_array).map(|a| a.iter().map(IntervalsRule::from_json).collect()).unwrap_or_default();
        match name {
            "match" => IntervalsRule::Match {
                query: opt("query").unwrap_or_default(),
                max_gaps: o.get("max_gaps").map(int_value).unwrap_or(-1),
                ordered: o.get("ordered").is_some_and(bool_value),
                analyzer: opt("analyzer"),
                filter: filter(),
                use_field: opt("use_field"),
            },
            "any_of" => IntervalsRule::AnyOf { subs: subs(), filter: filter() },
            "all_of" => IntervalsRule::AllOf {
                ordered: o.get("ordered").is_some_and(bool_value),
                subs: subs(),
                max_gaps: o.get("max_gaps").map(int_value).unwrap_or(-1),
                filter: filter(),
            },
            "prefix" => IntervalsRule::Prefix { prefix: opt("prefix").unwrap_or_default(), analyzer: opt("analyzer"), use_field: opt("use_field") },
            "wildcard" => {
                IntervalsRule::Wildcard { pattern: opt("pattern").unwrap_or_default(), analyzer: opt("analyzer"), use_field: opt("use_field") }
            }
            "regexp" => IntervalsRule::Regexp { pattern: opt("pattern").unwrap_or_default(), analyzer: opt("analyzer"), use_field: opt("use_field") },
            "fuzzy" => IntervalsRule::Fuzzy {
                term: opt("term").unwrap_or_default(),
                // FuzzyQueryBuilder.DEFAULT_PREFIX_LENGTH, DEFAULT_TRANSPOSITIONS
                // and DEFAULT_FUZZINESS
                prefix_length: o.get("prefix_length").map(int_value).unwrap_or(0),
                transpositions: o.get("transpositions").is_none_or(bool_value),
                fuzziness: o.get("fuzziness").map(Fuzziness::parse).unwrap_or_else(Fuzziness::auto),
                analyzer: opt("analyzer"),
                use_field: opt("use_field"),
            },
            // gte or gt, lte or lt (the parser takes exactly one of each)
            _ => IntervalsRule::Range {
                lower: opt("gte").or_else(|| opt("gt")).unwrap_or_default(),
                upper: opt("lte").or_else(|| opt("lt")).unwrap_or_default(),
                include_lower: o.contains_key("gte"),
                include_upper: o.contains_key("lte"),
                analyzer: opt("analyzer"),
                use_field: opt("use_field"),
            },
        }
    }

    fn name(&self) -> &'static str {
        match self {
            IntervalsRule::Match { .. } => "match",
            IntervalsRule::AnyOf { .. } => "any_of",
            IntervalsRule::AllOf { .. } => "all_of",
            IntervalsRule::Prefix { .. } => "prefix",
            IntervalsRule::Wildcard { .. } => "wildcard",
            IntervalsRule::Regexp { .. } => "regexp",
            IntervalsRule::Fuzzy { .. } => "fuzzy",
            IntervalsRule::Range { .. } => "range",
        }
    }

    /// writeNamedWriteable: the name, then writeTo
    fn write_named(&self, out: &mut StreamOut) {
        out.write_string(self.name());
        match self {
            IntervalsRule::Match { query, max_gaps, ordered, analyzer, filter, use_field } => {
                out.write_string(query);
                out.write_vint(*max_gaps);
                out.write_bool(*ordered);
                out.write_optional_string(analyzer.as_deref());
                write_optional_filter(out, filter.as_deref());
                out.write_optional_string(use_field.as_deref());
            }
            IntervalsRule::AnyOf { subs, filter } => {
                write_rules(out, subs);
                write_optional_filter(out, filter.as_deref());
            }
            IntervalsRule::AllOf { ordered, subs, max_gaps, filter } => {
                out.write_bool(*ordered);
                write_rules(out, subs);
                out.write_int(*max_gaps);
                write_optional_filter(out, filter.as_deref());
            }
            IntervalsRule::Prefix { prefix: text, analyzer, use_field }
            | IntervalsRule::Wildcard { pattern: text, analyzer, use_field }
            | IntervalsRule::Regexp { pattern: text, analyzer, use_field } => {
                out.write_string(text);
                out.write_optional_string(analyzer.as_deref());
                out.write_optional_string(use_field.as_deref());
            }
            IntervalsRule::Fuzzy { term, prefix_length, transpositions, fuzziness, analyzer, use_field } => {
                out.write_string(term);
                out.write_vint(*prefix_length);
                out.write_bool(*transpositions);
                fuzziness.write(out);
                out.write_optional_string(analyzer.as_deref());
                out.write_optional_string(use_field.as_deref());
            }
            IntervalsRule::Range { lower, upper, include_lower, include_upper, analyzer, use_field } => {
                out.write_string(lower);
                out.write_string(upper);
                out.write_bool(*include_lower);
                out.write_bool(*include_upper);
                out.write_optional_string(analyzer.as_deref());
                out.write_optional_string(use_field.as_deref());
            }
        }
    }

    /// readNamedWriteable(IntervalsSourceProvider.class)
    fn read_named(input: &mut StreamIn) -> Result<IntervalsRule, ReadError> {
        let name = input.read_string()?;
        Ok(match name.as_str() {
            "match" => IntervalsRule::Match {
                query: input.read_string()?,
                max_gaps: input.read_vint()?,
                ordered: input.read_bool()?,
                analyzer: input.read_optional_string()?,
                filter: read_optional_filter(input)?.map(Box::new),
                use_field: input.read_optional_string()?,
            },
            "any_of" => IntervalsRule::AnyOf { subs: read_rules(input)?, filter: read_optional_filter(input)?.map(Box::new) },
            "all_of" => IntervalsRule::AllOf {
                ordered: input.read_bool()?,
                subs: read_rules(input)?,
                max_gaps: input.read_int()?,
                filter: read_optional_filter(input)?.map(Box::new),
            },
            "prefix" => IntervalsRule::Prefix {
                prefix: input.read_string()?,
                analyzer: input.read_optional_string()?,
                use_field: input.read_optional_string()?,
            },
            "wildcard" => IntervalsRule::Wildcard {
                pattern: input.read_string()?,
                analyzer: input.read_optional_string()?,
                use_field: input.read_optional_string()?,
            },
            "regexp" => IntervalsRule::Regexp {
                pattern: input.read_string()?,
                analyzer: input.read_optional_string()?,
                use_field: input.read_optional_string()?,
            },
            "fuzzy" => IntervalsRule::Fuzzy {
                term: input.read_string()?,
                prefix_length: input.read_vint()?,
                transpositions: input.read_bool()?,
                fuzziness: Fuzziness::read(input)?,
                analyzer: input.read_optional_string()?,
                use_field: input.read_optional_string()?,
            },
            "range" => IntervalsRule::Range {
                lower: input.read_string()?,
                upper: input.read_string()?,
                include_lower: input.read_bool()?,
                include_upper: input.read_bool()?,
                analyzer: input.read_optional_string()?,
                use_field: input.read_optional_string()?,
            },
            other => return Err(ReadError::Unsupported(format!("intervals rule [{other}]"))),
        })
    }

    /// toXContent: `{name: {...}}`
    fn to_json(&self) -> Value {
        let mut o = Map::new();
        let put_opt = |o: &mut Map<String, Value>, k: &str, v: &Option<String>| {
            if let Some(v) = v {
                o.insert(k.into(), json!(v));
            }
        };
        let rules = |subs: &[IntervalsRule]| Value::Array(subs.iter().map(IntervalsRule::to_json).collect());
        match self {
            IntervalsRule::Match { query, max_gaps, ordered, analyzer, filter, use_field } => {
                o.insert("query".into(), json!(query));
                o.insert("max_gaps".into(), json!(max_gaps));
                o.insert("ordered".into(), json!(ordered));
                put_opt(&mut o, "analyzer", analyzer);
                if let Some(f) = filter {
                    o.insert("filter".into(), f.to_json());
                }
                put_opt(&mut o, "use_field", use_field);
            }
            IntervalsRule::AnyOf { subs, filter } => {
                o.insert("intervals".into(), rules(subs));
                if let Some(f) = filter {
                    o.insert("filter".into(), f.to_json());
                }
            }
            IntervalsRule::AllOf { ordered, subs, max_gaps, filter } => {
                o.insert("ordered".into(), json!(ordered));
                o.insert("max_gaps".into(), json!(max_gaps));
                o.insert("intervals".into(), rules(subs));
                if let Some(f) = filter {
                    o.insert("filter".into(), f.to_json());
                }
            }
            IntervalsRule::Prefix { prefix, analyzer, use_field } => {
                o.insert("prefix".into(), json!(prefix));
                put_opt(&mut o, "analyzer", analyzer);
                put_opt(&mut o, "use_field", use_field);
            }
            IntervalsRule::Wildcard { pattern, analyzer, use_field } | IntervalsRule::Regexp { pattern, analyzer, use_field } => {
                o.insert("pattern".into(), json!(pattern));
                put_opt(&mut o, "analyzer", analyzer);
                put_opt(&mut o, "use_field", use_field);
            }
            IntervalsRule::Fuzzy { term, prefix_length, transpositions, fuzziness, analyzer, use_field } => {
                o.insert("term".into(), json!(term));
                o.insert("prefix_length".into(), json!(prefix_length));
                o.insert("transpositions".into(), json!(transpositions));
                o.insert("fuzziness".into(), json!(fuzziness.as_string()));
                put_opt(&mut o, "analyzer", analyzer);
                put_opt(&mut o, "use_field", use_field);
            }
            IntervalsRule::Range { lower, upper, include_lower, include_upper, analyzer, use_field } => {
                o.insert(if *include_lower { "gte" } else { "gt" }.into(), json!(lower));
                o.insert(if *include_upper { "lte" } else { "lt" }.into(), json!(upper));
                put_opt(&mut o, "analyzer", analyzer);
                put_opt(&mut o, "use_field", use_field);
            }
        }
        json!({ self.name(): Value::Object(o) })
    }
}

impl IntervalFilter {
    /// IntervalFilter.fromXContent: `{"script": script}` or `{type: rule}`
    fn from_json(v: &Value) -> IntervalFilter {
        let (key, value) = v.as_object().and_then(|o| o.iter().next()).map(|(k, v)| (k.clone(), v.clone())).unwrap_or_default();
        if key == "script" {
            return IntervalFilter { kind: "script".into(), rule: None, script: Some(ScriptState::from_json(&value)) };
        }
        IntervalFilter { kind: key.to_lowercase(), rule: Some(IntervalsRule::from_json(&value)), script: None }
    }

    fn to_json(&self) -> Value {
        match (&self.rule, &self.script) {
            (Some(rule), _) => json!({ self.kind.clone(): rule.to_json() }),
            (None, Some(script)) => json!({ "script": script.to_json() }),
            (None, None) => json!({}),
        }
    }
}

/// writeOptionalWriteable of an IntervalFilter: its type, its rule
/// (writeOptionalNamedWriteable), then whether a script follows
fn write_optional_filter(out: &mut StreamOut, filter: Option<&IntervalFilter>) {
    let Some(f) = filter else {
        out.write_bool(false);
        return;
    };
    out.write_bool(true);
    out.write_string(&f.kind);
    match &f.rule {
        Some(rule) => {
            out.write_bool(true);
            rule.write_named(out);
        }
        None => out.write_bool(false),
    }
    match &f.script {
        Some(script) => {
            out.write_bool(true);
            script.write(out);
        }
        None => out.write_bool(false),
    }
}

fn read_optional_filter(input: &mut StreamIn) -> Result<Option<IntervalFilter>, ReadError> {
    if !input.read_bool()? {
        return Ok(None);
    }
    let kind = input.read_string()?;
    let rule = if input.read_bool()? { Some(IntervalsRule::read_named(input)?) } else { None };
    let script = if input.read_bool()? { Some(ScriptState::read(input)?) } else { None };
    Ok(Some(IntervalFilter { kind, rule, script }))
}

/// writeNamedWriteableCollection
fn write_rules(out: &mut StreamOut, rules: &[IntervalsRule]) {
    out.write_vint(rules.len() as i32);
    for r in rules {
        r.write_named(out);
    }
}

/// readNamedWriteableCollectionAsList
fn read_rules(input: &mut StreamIn) -> Result<Vec<IntervalsRule>, ReadError> {
    let n = input.read_vint()?;
    (0..n).map(|_| IntervalsRule::read_named(input)).collect()
}

/// A value of parser.map(): strings as String, numbers as the parser
/// reads them, objects as HashMaps (in java.util.HashMap's order).
fn map_value(v: &Value) -> Generic {
    match v {
        Value::Null => Generic::Null,
        Value::Bool(b) => Generic::Bool(*b),
        Value::Number(n) => number(n),
        Value::String(s) => Generic::String(s.clone()),
        Value::Array(items) => Generic::List(items.iter().map(map_value).collect()),
        Value::Object(o) => {
            let keys: Vec<&str> = o.keys().map(String::as_str).collect();
            let entries = core_codec_lucene::java_hash::hash_map_order(&keys)
                .into_iter()
                .map(|i| (Generic::String(keys[i].to_string()), map_value(&o[keys[i]])))
                .collect();
            Generic::Map { linked: false, entries }
        }
    }
}

/// A HashMap's entries in its iteration order
fn hash_ordered<T>(entries: Vec<(String, T)>) -> Vec<(String, T)> {
    let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
    let order = core_codec_lucene::java_hash::hash_map_order(&keys);
    let mut slots: Vec<Option<(String, T)>> = entries.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| slots[i].take()).collect()
}

/// A generic value's text (a map key, an option)
fn generic_text(g: &Generic) -> String {
    match generic_json(g) {
        Value::String(s) => s,
        other => other.to_string(),
    }
}

/// StreamOutput.writeMapWithConsistentOrder: a map (type 10) of its
/// entries sorted by key, each key a generic String
fn write_map_with_consistent_order(out: &mut StreamOut, entries: &[(String, Generic)]) {
    let mut sorted: Vec<&(String, Generic)> = entries.iter().collect();
    // String.compareTo: UTF-16 code units
    sorted.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    out.write_byte(10);
    out.write_vint(sorted.len() as i32);
    for (k, v) in sorted {
        out.write_generic(&Generic::String(k.clone()));
        out.write_generic(v);
    }
}

/// One query builder: AbstractQueryBuilder's boost and name, and its own state
#[derive(Debug, Clone, PartialEq)]
pub struct Builder {
    pub boost: f32,
    pub name: Option<String>,
    pub kind: Kind,
}

/// What a builder fetches as Rewriteable.rewriteAndFetch rewrites it
#[derive(Debug, Clone, PartialEq)]
pub enum Fetch {
    /// TermsQueryBuilder.doRewrite's TermsLookupFetch
    TermsLookup { field: String, lookup: Value },
    /// AbstractGeometryQueryBuilder.doRewrite's get of the indexed shape:
    /// the query's object, its relation and ignore_unmapped
    IndexedShape { body: Value, field: String, relation: i32, ignore_unmapped: bool },
}

impl Fetch {
    /// The builder fetched: TermsQueryBuilder(fieldName, values), or
    /// newShapeQueryBuilder(fieldName, shape) with the relation and
    /// ignore_unmapped (no strategy)
    pub fn fetched(&self, values: Option<&[Value]>, shape: Option<es_data::geometry::Geometry>) -> Option<Kind> {
        Some(match self {
            Fetch::TermsLookup { field, .. } => Kind::Terms { field: field.clone(), values: values?.iter().map(object_bytes).collect() },
            Fetch::IndexedShape { field, relation, ignore_unmapped, .. } => {
                let shape = shape?;
                Kind::GeoShape { field: field.clone(), shape: Box::new(shape), relation: *relation, ignore_unmapped: *ignore_unmapped, strategy: None }
            }
        })
    }
}

/// FunctionScoreQueryBuilder's state
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionScoreState {
    query: Builder,
    functions: Vec<FilterFunction>,
    max_boost: f32,
    min_score: Option<f32>,
    /// CombineFunction's ordinal
    boost_mode: Option<i32>,
    /// FunctionScoreQuery.ScoreMode's ordinal
    score_mode: i32,
}

/// FunctionScoreQueryBuilder.FilterFunctionBuilder
#[derive(Debug, Clone, PartialEq)]
pub struct FilterFunction {
    filter: Builder,
    weight: Option<f32>,
    function: ScoreFn,
    name: Option<String>,
}

/// A ScoreFunctionBuilder's own state
#[derive(Debug, Clone, PartialEq)]
pub enum ScoreFn {
    Weight,
    FieldValueFactor { field: String, factor: f32, missing: Option<f64>, modifier: i32 },
    RandomScore { seed: Option<i32>, field: Option<String> },
    ScriptScore(Box<ScriptState>),
    /// a decay function: its field and that field's object, copied as JSON
    Decay { name: String, field: String, bytes: Vec<u8>, multi_value_mode: i32 },
}

/// RankFeatureQueryBuilder.ScoreFunction
#[derive(Debug, Clone, PartialEq)]
pub enum RankFeatureFn {
    Log { scaling_factor: f32 },
    Saturation { pivot: Option<f32> },
    Sigmoid { pivot: f32, exponent: f32 },
    Linear,
}

const SHAPE_RELATIONS: [&str; 4] = ["intersects", "disjoint", "within", "contains"];
const SPATIAL_STRATEGIES: [&str; 2] = ["term", "recursive"];

// ---------------------------------------------------------------------------
// GeometryIO

/// GeometryIO.writeGeometry: the GeoJSON type's name in lower case, then
/// the geometry; points as lon, lat and an optional altitude
fn write_geometry(out: &mut StreamOut, g: &es_data::geometry::Geometry) {
    use es_data::geometry::{Geometry, Line, Polygon};
    fn coordinate(out: &mut StreamOut, lat: f64, lon: f64, alt: f64) {
        out.write_double(lon);
        out.write_double(lat);
        // writeOptionalDouble
        if alt.is_nan() {
            out.write_bool(false);
        } else {
            out.write_bool(true);
            out.write_double(alt);
        }
    }
    fn line(out: &mut StreamOut, l: &Line) {
        out.write_vint(l.x.len() as i32);
        for i in 0..l.x.len() {
            coordinate(out, l.y[i], l.x[i], l.z.as_ref().map_or(f64::NAN, |z| z[i]));
        }
    }
    fn polygon(out: &mut StreamOut, p: &Polygon) {
        line(out, &p.shell);
        // the orientation, for ShapeBuilder's BWC
        out.write_bool(true);
        out.write_vint(p.holes.len() as i32);
        p.holes.iter().for_each(|h| line(out, h));
    }
    out.write_string(geometry_name(g));
    match g {
        Geometry::Circle(Some(c)) => {
            coordinate(out, c.y, c.x, c.z);
            out.write_double(c.radius_meters);
            // DistanceUnit.METERS.writeTo: its ordinal as a byte
            out.write_byte(8);
        }
        Geometry::Collection(v) => {
            out.write_vint(v.len() as i32);
            v.iter().for_each(|g| write_geometry(out, g));
        }
        Geometry::Line(l) => line(out, l),
        Geometry::MultiLine(v) => {
            out.write_vint(v.len() as i32);
            v.iter().for_each(|l| line(out, l));
        }
        Geometry::MultiPoint(v) => {
            out.write_vint(v.len() as i32);
            v.iter().for_each(|p| coordinate(out, p.y, p.x, p.z));
        }
        Geometry::MultiPolygon(v) => {
            out.write_bool(true);
            out.write_vint(v.len() as i32);
            v.iter().for_each(|p| polygon(out, p));
        }
        Geometry::Point(Some(p)) => {
            // the number of points, for ShapeBuilder's BWC
            out.write_vint(1);
            coordinate(out, p.y, p.x, p.z);
        }
        Geometry::Polygon(p) => polygon(out, p),
        Geometry::Rectangle(Some(r)) => {
            coordinate(out, r.max_y, r.min_x, f64::NAN);
            coordinate(out, r.min_y, r.max_x, f64::NAN);
        }
        // the EMPTY instances: their coordinates 0, an empty circle's
        // radius -1
        Geometry::Point(None) => {
            out.write_vint(1);
            coordinate(out, 0.0, 0.0, f64::NAN);
        }
        Geometry::Rectangle(None) => {
            coordinate(out, 0.0, 0.0, f64::NAN);
            coordinate(out, 0.0, 0.0, f64::NAN);
        }
        Geometry::Circle(None) => {
            coordinate(out, 0.0, 0.0, f64::NAN);
            out.write_double(-1.0);
            out.write_byte(8);
        }
        // refused by from_json
        Geometry::LinearRing(_) => {}
    }
}

/// GeoJson.getGeoJsonName, in lower case
fn geometry_name(g: &es_data::geometry::Geometry) -> &'static str {
    use es_data::geometry::Geometry;
    match g {
        Geometry::Circle(_) => "circle",
        Geometry::Collection(_) => "geometrycollection",
        Geometry::Line(_) | Geometry::LinearRing(_) => "linestring",
        Geometry::MultiLine(_) => "multilinestring",
        Geometry::MultiPoint(_) => "multipoint",
        Geometry::MultiPolygon(_) => "multipolygon",
        Geometry::Point(_) => "point",
        Geometry::Polygon(_) => "polygon",
        Geometry::Rectangle(_) => "envelope",
    }
}

/// A geometry GeometryIO.writeGeometry cannot write (a linear ring)
fn unwritable(g: &es_data::geometry::Geometry) -> bool {
    use es_data::geometry::Geometry;
    match g {
        Geometry::LinearRing(_) => true,
        Geometry::Collection(v) => v.iter().any(unwritable),
        _ => false,
    }
}

/// GeometryIO.readGeometry
fn read_geometry(input: &mut StreamIn) -> Result<es_data::geometry::Geometry, ReadError> {
    use es_data::geometry::{Circle, Geometry, Line, Point, Polygon, Rectangle};
    fn coordinate(input: &mut StreamIn) -> Result<(f64, f64, f64), ReadError> {
        let lon = input.read_double()?;
        let lat = input.read_double()?;
        let alt = if input.read_bool()? { input.read_double()? } else { f64::NAN };
        Ok((lon, lat, alt))
    }
    fn line(input: &mut StreamIn) -> Result<Line, ReadError> {
        let n = input.read_vint()?.max(0) as usize;
        let (mut x, mut y, mut z) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n));
        for _ in 0..n {
            let (lon, lat, alt) = coordinate(input)?;
            x.push(lon);
            y.push(lat);
            z.push(alt);
        }
        let z = (!z.is_empty() && z.iter().all(|a| !a.is_nan())).then_some(z);
        Ok(Line { x, y, z })
    }
    fn polygon(input: &mut StreamIn) -> Result<Polygon, ReadError> {
        let shell = line(input)?;
        let orientation = input.read_bool()?;
        let n = input.read_vint()?.max(0);
        let mut holes = Vec::new();
        for _ in 0..n {
            holes.push(line(input)?);
        }
        let mut p = Polygon { shell, holes };
        if !orientation {
            // buildLinearRing: a ring of the other orientation reversed
            for ring in std::iter::once(&mut p.shell).chain(p.holes.iter_mut()) {
                ring.x.reverse();
                ring.y.reverse();
                if let Some(z) = ring.z.as_mut() {
                    z.reverse();
                }
            }
        }
        Ok(p)
    }
    let name = input.read_string()?;
    Ok(match name.as_str() {
        "geometrycollection" => {
            let n = input.read_vint()?.max(0);
            let mut v = Vec::new();
            for _ in 0..n {
                v.push(read_geometry(input)?);
            }
            Geometry::Collection(v)
        }
        "polygon" => Geometry::Polygon(polygon(input)?),
        "point" => {
            if input.read_vint()? != 1 {
                return Err(ReadError::Unsupported("geo_shape (a point count other than 1)".into()));
            }
            let (x, y, z) = coordinate(input)?;
            Geometry::Point(Some(Point { x, y, z }))
        }
        "linestring" => Geometry::Line(line(input)?),
        "multilinestring" => {
            let n = input.read_vint()?.max(0);
            let mut v = Vec::new();
            for _ in 0..n {
                v.push(line(input)?);
            }
            Geometry::MultiLine(v)
        }
        "multipoint" => {
            let n = input.read_vint()?.max(0);
            let mut v = Vec::new();
            for _ in 0..n {
                let (x, y, z) = coordinate(input)?;
                v.push(Point { x, y, z });
            }
            Geometry::MultiPoint(v)
        }
        "multipolygon" => {
            let _orientation = input.read_bool()?;
            let n = input.read_vint()?.max(0);
            let mut v = Vec::new();
            for _ in 0..n {
                v.push(polygon(input)?);
            }
            Geometry::MultiPolygon(v)
        }
        "envelope" => {
            let (min_x, max_y, _) = coordinate(input)?;
            let (max_x, min_y, _) = coordinate(input)?;
            Geometry::Rectangle(Some(Rectangle { min_x, max_x, max_y, min_y }))
        }
        "circle" => {
            let (x, y, z) = coordinate(input)?;
            let radius = input.read_double()?;
            if input.read_byte()? != 8 {
                return Err(ReadError::Unsupported("geo_shape (a circle radius in a unit other than meters)".into()));
            }
            Geometry::Circle(Some(Circle { x, y, z, radius_meters: radius }))
        }
        other => return Err(ReadError::Unsupported(format!("geo_shape (a geometry [{other}])"))),
    })
}

/// The geometry as GeoJSON, which the query parser reads back
fn geometry_json(g: &es_data::geometry::Geometry) -> Value {
    use es_data::geometry::{Geometry, Line};
    fn position(x: f64, y: f64, z: f64) -> Value {
        if z.is_nan() {
            json!([x, y])
        } else {
            json!([x, y, z])
        }
    }
    fn line(l: &Line) -> Value {
        Value::Array((0..l.x.len()).map(|i| position(l.x[i], l.y[i], l.z.as_ref().map_or(f64::NAN, |z| z[i]))).collect())
    }
    fn rings(p: &es_data::geometry::Polygon) -> Value {
        Value::Array(std::iter::once(&p.shell).chain(&p.holes).map(line).collect())
    }
    match g {
        Geometry::Point(Some(p)) => json!({"type": "Point", "coordinates": position(p.x, p.y, p.z)}),
        Geometry::MultiPoint(v) => json!({"type": "MultiPoint", "coordinates": v.iter().map(|p| position(p.x, p.y, p.z)).collect::<Vec<_>>()}),
        Geometry::Line(l) => json!({"type": "LineString", "coordinates": line(l)}),
        Geometry::MultiLine(v) => json!({"type": "MultiLineString", "coordinates": v.iter().map(line).collect::<Vec<_>>()}),
        Geometry::Polygon(p) => json!({"type": "Polygon", "coordinates": rings(p)}),
        Geometry::MultiPolygon(v) => json!({"type": "MultiPolygon", "coordinates": v.iter().map(rings).collect::<Vec<_>>()}),
        Geometry::Rectangle(Some(r)) => json!({"type": "envelope", "coordinates": [[r.min_x, r.max_y], [r.max_x, r.min_y]]}),
        Geometry::Circle(Some(c)) => json!({"type": "circle", "coordinates": position(c.x, c.y, c.z), "radius": format!("{}m", crate::json::java_double(c.radius_meters))}),
        Geometry::Collection(v) => json!({"type": "GeometryCollection", "geometries": v.iter().map(geometry_json).collect::<Vec<_>>()}),
        _ => Value::Null,
    }
}

const VALIDATION_METHODS: [&str; 3] = ["COERCE", "IGNORE_MALFORMED", "STRICT"];
const GEO_DISTANCES: [&str; 2] = ["plane", "arc"];

const SCORE_MODES: [&str; 6] = ["first", "avg", "max", "sum", "min", "multiply"];
const BOOST_MODES: [&str; 6] = ["multiply", "replace", "sum", "avg", "min", "max"];
const MODIFIERS: [&str; 10] = ["none", "log", "log1p", "log2p", "ln", "ln1p", "ln2p", "square", "sqrt", "reciprocal"];
const MULTI_VALUE_MODES: [&str; 5] = ["sum", "avg", "median", "min", "max"];

/// valueOf(text.toUpperCase(Locale.ROOT)): the ordinal
fn ordinal(names: &[&str], v: &Value) -> i32 {
    let t = text(v).to_lowercase();
    names.iter().position(|n| *n == t).unwrap_or(0) as i32
}

impl ScoreFn {
    /// the ScoreFunctionParser registered under `name`
    fn from_json(name: &str, body: &Value) -> Result<ScoreFn, Unsupported> {
        let o = body.as_object().cloned().unwrap_or_default();
        Ok(match name {
            "field_value_factor" => ScoreFn::FieldValueFactor {
                field: o.get("field").map(text).unwrap_or_default(),
                factor: o.get("factor").map(float_value).unwrap_or(1.0),
                missing: o.get("missing").map(|v| match v {
                    Value::Number(n) => n.as_f64().unwrap_or(0.0),
                    other => text(other).trim().parse().unwrap_or(0.0),
                }),
                modifier: o.get("modifier").map(|v| ordinal(&MODIFIERS, v)).unwrap_or(0),
            },
            // seed: an INT as is, a LONG by Long.hashCode, a string by
            // String.hashCode
            "random_score" => ScoreFn::RandomScore {
                seed: o.get("seed").map(|v| match v {
                    Value::Number(n) => match n.as_i64() {
                        Some(i) => i32::try_from(i).unwrap_or((i ^ (i >> 32)) as i32),
                        None => 0,
                    },
                    other => core_codec_lucene::java_hash::string_hash_code(&text(other)),
                }),
                field: o.get("field").map(text),
            },
            "script_score" => ScoreFn::ScriptScore(Box::new(ScriptState::from_json(o.get("script").unwrap_or(&Value::Null)))),
            // DecayFunctionParser: the field's object copied into a JSON
            // builder
            "gauss" | "linear" | "exp" => {
                let mut field = String::new();
                let mut bytes = Vec::new();
                let mut multi_value_mode = 3; // MIN
                for (k, v) in &o {
                    if v.is_object() {
                        field = k.clone();
                        bytes = crate::json::value(v).into_bytes();
                    } else if k == "multi_value_mode" {
                        multi_value_mode = ordinal(&MULTI_VALUE_MODES, v);
                    }
                }
                ScoreFn::Decay { name: name.to_string(), field, bytes, multi_value_mode }
            }
            other => return Err(Unsupported(format!("function_score (a [{other}] function)"))),
        })
    }

    fn writeable_name(&self) -> &str {
        match self {
            ScoreFn::Weight => "weight",
            ScoreFn::FieldValueFactor { .. } => "field_value_factor",
            ScoreFn::RandomScore { .. } => "random_score",
            ScoreFn::ScriptScore(_) => "script_score",
            ScoreFn::Decay { name, .. } => name,
        }
    }

    /// doWriteTo
    fn write(&self, out: &mut StreamOut) {
        match self {
            ScoreFn::Weight => {}
            ScoreFn::FieldValueFactor { field, factor, missing, modifier } => {
                out.write_string(field);
                out.write_float(*factor);
                // writeOptionalDouble
                match missing {
                    Some(m) => {
                        out.write_bool(true);
                        out.write_double(*m);
                    }
                    None => out.write_bool(false),
                }
                out.write_vint(*modifier);
            }
            ScoreFn::RandomScore { seed, field } => {
                match seed {
                    Some(s) => {
                        out.write_bool(true);
                        out.write_int(*s);
                    }
                    None => out.write_bool(false),
                }
                out.write_optional_string(field.as_deref());
            }
            ScoreFn::ScriptScore(script) => script.write(out),
            ScoreFn::Decay { field, bytes, multi_value_mode, .. } => {
                out.write_string(field);
                // writeBytesReference: a vint length, the bytes
                out.write_byte_array(bytes);
                out.write_vint(*multi_value_mode);
            }
        }
    }

    fn read(name: &str, input: &mut StreamIn) -> Result<ScoreFn, ReadError> {
        Ok(match name {
            "weight" => ScoreFn::Weight,
            "field_value_factor" => ScoreFn::FieldValueFactor {
                field: input.read_string()?,
                factor: input.read_float()?,
                missing: if input.read_bool()? { Some(input.read_double()?) } else { None },
                modifier: input.read_vint()?,
            },
            "random_score" => ScoreFn::RandomScore {
                seed: if input.read_bool()? { Some(input.read_int()?) } else { None },
                field: input.read_optional_string()?,
            },
            "script_score" => ScoreFn::ScriptScore(Box::new(ScriptState::read(input)?)),
            "gauss" | "linear" | "exp" => ScoreFn::Decay {
                name: name.to_string(),
                field: input.read_string()?,
                bytes: input.read_byte_array()?,
                multi_value_mode: input.read_vint()?,
            },
            other => return Err(ReadError::Unsupported(format!("function_score (a [{other}] function)"))),
        })
    }

    /// doXContent: the function's object, if it has one
    fn to_json(&self) -> Option<Value> {
        Some(match self {
            ScoreFn::Weight => return None,
            ScoreFn::FieldValueFactor { field, factor, missing, modifier } => {
                let mut o = Map::new();
                o.insert("field".into(), json!(field));
                o.insert("factor".into(), float_json(*factor));
                if let Some(m) = missing {
                    o.insert("missing".into(), json!(m));
                }
                o.insert("modifier".into(), json!(MODIFIERS[*modifier as usize]));
                Value::Object(o)
            }
            ScoreFn::RandomScore { seed, field } => {
                let mut o = Map::new();
                if let Some(s) = seed {
                    o.insert("seed".into(), json!(s));
                }
                if let Some(f) = field {
                    o.insert("field".into(), json!(f));
                }
                Value::Object(o)
            }
            ScoreFn::ScriptScore(script) => json!({"script": script.to_json()}),
            ScoreFn::Decay { field, bytes, multi_value_mode, .. } => {
                let mut o = Map::new();
                o.insert(field.clone(), serde_json::from_slice(bytes).unwrap_or(Value::Null));
                o.insert("multi_value_mode".into(), json!(MULTI_VALUE_MODES[*multi_value_mode as usize]));
                Value::Object(o)
            }
        })
    }
}

impl FunctionScoreState {
    /// FunctionScoreQueryBuilder.fromXContent over JSON the query parser
    /// accepted
    fn from_json(obj: &Map<String, Value>, b: &mut Builder) -> Result<FunctionScoreState, Unsupported> {
        let mut s = FunctionScoreState {
            query: Builder { boost: 1.0, name: None, kind: Kind::MatchAll },
            functions: Vec::new(),
            max_boost: f32::MAX,
            min_score: None,
            boost_mode: None,
            score_mode: 5, // MULTIPLY
        };
        let match_all = || Builder { boost: 1.0, name: None, kind: Kind::MatchAll };
        for (k, v) in obj {
            match (k.as_str(), v) {
                ("query", _) => s.query = from_json(v)?,
                ("functions", Value::Array(entries)) => {
                    for entry in entries {
                        let e = entry.as_object().cloned().unwrap_or_default();
                        let mut filter = match_all();
                        let mut function = None;
                        let mut weight = None;
                        let mut name = None;
                        for (ek, ev) in &e {
                            match ek.as_str() {
                                "filter" => filter = from_json(ev)?,
                                "weight" => weight = Some(float_value(ev)),
                                "_name" => name = Some(text(ev)),
                                fname => function = Some(ScoreFn::from_json(fname, ev)?),
                            }
                        }
                        // FilterFunctionBuilder(filter, name, scoreFunction):
                        // the name is the filter's query name too
                        if name.is_some() {
                            filter.name = name.clone();
                        }
                        s.functions.push(FilterFunction { filter, weight, function: function.unwrap_or(ScoreFn::Weight), name });
                    }
                }
                ("score_mode", _) => s.score_mode = ordinal(&SCORE_MODES, v),
                ("boost_mode", _) => s.boost_mode = Some(ordinal(&BOOST_MODES, v)),
                ("max_boost", _) => s.max_boost = float_value(v),
                ("min_score", _) => s.min_score = Some(float_value(v)),
                ("boost", _) => b.boost = float_value(v),
                ("_name", _) => b.name = Some(text(v)),
                ("weight", _) => s.functions.push(FilterFunction { filter: match_all(), weight: Some(float_value(v)), function: ScoreFn::Weight, name: None }),
                (fname, Value::Object(_)) => {
                    s.functions.push(FilterFunction { filter: match_all(), weight: None, function: ScoreFn::from_json(fname, v)?, name: None })
                }
                _ => {}
            }
        }
        Ok(s)
    }

    fn write(&self, out: &mut StreamOut) {
        self.query.write(out);
        out.write_vint(self.functions.len() as i32);
        for f in &self.functions {
            f.filter.write(out);
            // writeNamedWriteable(scoreFunction): ScoreFunctionBuilder.writeTo
            out.write_string(f.function.writeable_name());
            out.write_optional_float(f.weight);
            f.function.write(out);
            out.write_optional_string(f.name.as_deref());
        }
        out.write_float(self.max_boost);
        out.write_optional_float(self.min_score);
        match self.boost_mode {
            Some(m) => {
                out.write_bool(true);
                out.write_vint(m);
            }
            None => out.write_bool(false),
        }
        out.write_vint(self.score_mode);
    }

    fn read(input: &mut StreamIn) -> Result<FunctionScoreState, ReadError> {
        let query = Builder::read(input)?;
        let n = input.read_vint()?;
        let mut functions = Vec::new();
        for _ in 0..n.max(0) {
            let filter = Builder::read(input)?;
            let fname = input.read_string()?;
            let weight = input.read_optional_float()?;
            let function = ScoreFn::read(&fname, input)?;
            functions.push(FilterFunction { filter, weight, function, name: input.read_optional_string()? });
        }
        let max_boost = input.read_float()?;
        let min_score = input.read_optional_float()?;
        let boost_mode = if input.read_bool()? { Some(input.read_vint()?) } else { None };
        Ok(FunctionScoreState { query, functions, max_boost, min_score, boost_mode, score_mode: input.read_vint()? })
    }

    fn to_json(&self, o: &mut Map<String, Value>) {
        o.insert("query".into(), self.query.to_json());
        let functions = self
            .functions
            .iter()
            .map(|f| {
                let mut e = Map::new();
                e.insert("filter".into(), f.filter.to_json());
                if let Some(body) = f.function.to_json() {
                    e.insert(f.function.writeable_name().to_string(), body);
                }
                if let Some(w) = f.weight {
                    e.insert("weight".into(), float_json(w));
                }
                if let Some(n) = &f.name {
                    e.insert("_name".into(), json!(n));
                }
                Value::Object(e)
            })
            .collect();
        o.insert("functions".into(), Value::Array(functions));
        o.insert("score_mode".into(), json!(SCORE_MODES[self.score_mode as usize]));
        if let Some(m) = self.boost_mode {
            o.insert("boost_mode".into(), json!(BOOST_MODES[m as usize]));
        }
        if self.max_boost != f32::MAX {
            o.insert("max_boost".into(), float_json(self.max_boost));
        }
        if let Some(m) = self.min_score {
            o.insert("min_score".into(), float_json(m));
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    MatchAll,
    MatchNone {
        reason: Option<String>,
    },
    Term {
        field: String,
        value: Generic,
        case_insensitive: bool,
    },
    /// a TermsQueryBuilder with inline values (BinaryValues)
    Terms {
        field: String,
        values: Vec<Generic>,
    },
    Match {
        field: String,
        value: Generic,
        operator_and: bool,
        prefix_length: i32,
        max_expansions: i32,
        fuzzy_transpositions: bool,
        lenient: bool,
        zero_terms_all: bool,
        analyzer: Option<String>,
        minimum_should_match: Option<String>,
        fuzzy_rewrite: Option<String>,
        fuzziness: Option<Fuzziness>,
        auto_generate_synonyms_phrase_query: bool,
    },
    MatchPhrase {
        field: String,
        value: Generic,
        slop: i32,
        zero_terms_all: bool,
        analyzer: Option<String>,
    },
    Bool {
        must: Vec<Builder>,
        must_not: Vec<Builder>,
        should: Vec<Builder>,
        filter: Vec<Builder>,
        adjust_pure_negative: bool,
        minimum_should_match: Option<String>,
    },
    Range {
        field: String,
        from: Generic,
        to: Generic,
        include_lower: bool,
        include_upper: bool,
        time_zone: Option<String>,
        format: Option<String>,
        relation: Option<String>,
    },
    Exists {
        field: String,
    },
    Intervals {
        field: String,
        rule: Box<IntervalsRule>,
    },
    MoreLikeThis(Box<MoreLikeThis>),
    ParentId {
        child_type: String,
        id: String,
        ignore_unmapped: bool,
    },
    BitmapTerms {
        field: String,
        value: String,
    },
    Prefix {
        field: String,
        value: String,
        rewrite: Option<String>,
        case_insensitive: bool,
    },
    Wildcard {
        field: String,
        value: String,
        rewrite: Option<String>,
        case_insensitive: bool,
        force_string_match: bool,
    },
    Regexp {
        field: String,
        value: String,
        flags: i32,
        max_determinized_states: i32,
        rewrite: Option<String>,
        case_insensitive: bool,
    },
    Ids {
        ids: Vec<String>,
    },
    ConstantScore {
        filter: Box<Builder>,
    },
    DisMax {
        queries: Vec<Builder>,
        tie_breaker: f32,
    },
    Boosting {
        positive: Box<Builder>,
        negative: Box<Builder>,
        negative_boost: f32,
    },
    Script(Box<ScriptState>),
    FunctionScore(Box<FunctionScoreState>),
    /// A builder Rewriteable.rewriteAndFetch replaces with what it
    /// fetches (a terms lookup's TermsQueryBuilder, an indexed shape's
    /// GeoShapeQueryBuilder): never written, read or rewritten as itself
    Fetch(Box<Fetch>),
    ScriptScore {
        query: Box<Builder>,
        script: Box<ScriptState>,
        min_score: Option<f32>,
    },
    RandomSampling {
        probability: f64,
        seed: i32,
        hash: i32,
    },
    RankFeature {
        field: String,
        function: RankFeatureFn,
    },
    /// corners as (lat, lon); GeoValidationMethod's ordinal
    GeoBoundingBox {
        field: String,
        top_left: (f64, f64),
        bottom_right: (f64, f64),
        validation: i32,
        ignore_unmapped: bool,
    },
    GeoShape {
        field: String,
        shape: Box<es_data::geometry::Geometry>,
        /// ShapeRelation's ordinal
        relation: i32,
        ignore_unmapped: bool,
        /// SpatialStrategy's ordinal
        strategy: Option<i32>,
    },
    GeoDistance {
        field: String,
        meters: f64,
        validation: i32,
        center: (f64, f64),
        /// GeoDistance's ordinal (PLANE, ARC)
        geo_distance: i32,
        ignore_unmapped: bool,
    },
    TermsSet {
        field: String,
        values: Vec<Generic>,
        minimum_should_match_field: Option<String>,
        minimum_should_match_script: Option<Box<ScriptState>>,
        minimum_should_match: Option<String>,
    },
    DistanceFeature {
        field: String,
        /// a Long, a String or a GeoPoint
        origin: Generic,
        pivot: String,
    },
    SpanTerm {
        field: String,
        value: Generic,
    },
    SpanNear {
        clauses: Vec<Builder>,
        slop: i32,
        in_order: bool,
    },
    /// SpanNearQueryBuilder.SpanGapQueryBuilder: no boost, no name
    SpanGap {
        field: String,
        width: i32,
    },
    SpanOr {
        clauses: Vec<Builder>,
    },
    SpanFirst {
        inner: Box<Builder>,
        end: i32,
    },
    SpanNot {
        include: Box<Builder>,
        exclude: Box<Builder>,
        pre: i32,
        post: i32,
    },
    SpanContaining {
        big: Box<Builder>,
        little: Box<Builder>,
    },
    SpanWithin {
        big: Box<Builder>,
        little: Box<Builder>,
    },
    SpanMulti {
        inner: Box<Builder>,
    },
    FieldMaskingSpan {
        inner: Box<Builder>,
        field: String,
    },
    MatchPhrasePrefix {
        field: String,
        value: Generic,
        slop: i32,
        max_expansions: i32,
        analyzer: Option<String>,
        zero_terms_all: bool,
    },
    MatchBoolPrefix(Box<MatchBoolPrefix>),
    MultiMatch(Box<MultiMatch>),
    SimpleQueryString(Box<SimpleQueryString>),
    CombinedFields {
        value: Generic,
        /// a TreeMap: sorted by field name
        fields: Vec<(String, f32)>,
        operator_and: bool,
        minimum_should_match: Option<String>,
        zero_terms_all: bool,
        auto_generate_synonyms_phrase_query: bool,
    },
    Fuzzy {
        field: String,
        value: Generic,
        fuzziness: Fuzziness,
        prefix_length: i32,
        max_expansions: i32,
        transpositions: bool,
        rewrite: Option<String>,
    },
    QueryString(Box<QueryString>),
    Nested {
        path: String,
        query: Box<Builder>,
        /// the ordinal of Lucene's join ScoreMode (None, Avg, Max, Total, Min)
        score_mode: i32,
        ignore_unmapped: bool,
    },
}

/// NestedQueryBuilder.scoreModeAsString, by ScoreMode ordinal
const NESTED_SCORE_MODES: [&str; 5] = ["none", "avg", "max", "sum", "min"];

#[derive(Debug, Clone, PartialEq)]
pub struct QueryString {
    pub query: String,
    pub default_field: Option<String>,
    /// a TreeMap: sorted by field name
    pub fields: Vec<(String, f32)>,
    pub operator_and: bool,
    pub analyzer: Option<String>,
    pub quote_analyzer: Option<String>,
    pub quote_field_suffix: Option<String>,
    pub allow_leading_wildcard: Option<bool>,
    pub analyze_wildcard: Option<bool>,
    pub enable_position_increments: bool,
    pub fuzziness: Fuzziness,
    pub fuzzy_prefix_length: i32,
    pub fuzzy_max_expansions: i32,
    pub fuzzy_rewrite: Option<String>,
    pub phrase_slop: i32,
    /// the MultiMatchQueryBuilder.Type ordinal
    pub r#type: usize,
    pub tie_breaker: Option<f32>,
    pub rewrite: Option<String>,
    pub minimum_should_match: Option<String>,
    pub lenient: Option<bool>,
    pub time_zone: Option<String>,
    pub escape: bool,
    pub max_determinized_states: i32,
    pub auto_generate_synonyms_phrase_query: bool,
    pub fuzzy_transpositions: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchBoolPrefix {
    pub field: String,
    pub value: Generic,
    pub analyzer: Option<String>,
    pub operator_and: bool,
    pub minimum_should_match: Option<String>,
    pub fuzziness: Option<Fuzziness>,
    pub prefix_length: i32,
    pub max_expansions: i32,
    pub fuzzy_transpositions: bool,
    pub fuzzy_rewrite: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MultiMatch {
    pub value: Generic,
    /// a TreeMap: sorted by field name
    pub fields: Vec<(String, f32)>,
    /// the MultiMatchQueryBuilder.Type ordinal
    pub r#type: usize,
    pub operator_and: bool,
    pub analyzer: Option<String>,
    pub slop: i32,
    pub fuzziness: Option<Fuzziness>,
    pub prefix_length: i32,
    pub max_expansions: i32,
    pub minimum_should_match: Option<String>,
    pub fuzzy_rewrite: Option<String>,
    pub tie_breaker: Option<f32>,
    pub lenient: Option<bool>,
    pub zero_terms_all: bool,
    pub auto_generate_synonyms_phrase_query: bool,
    pub fuzzy_transpositions: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SimpleQueryString {
    pub query: String,
    /// a HashMap: in java.util.HashMap's iteration order
    pub fields: Vec<(String, f32)>,
    pub flags: i32,
    pub analyzer: Option<String>,
    pub operator_and: bool,
    pub lenient: bool,
    pub lenient_set: bool,
    pub analyze_wildcard: bool,
    pub minimum_should_match: Option<String>,
    pub quote_field_suffix: Option<String>,
    pub auto_generate_synonyms_phrase_query: bool,
    pub fuzzy_prefix_length: i32,
    pub fuzzy_max_expansions: i32,
    pub fuzzy_transpositions: bool,
    /// the MultiMatchQueryBuilder.Type ordinal (MOST_FIELDS by default)
    pub r#type: usize,
}

// ---------------------------------------------------------------------------
// XContentParser value conversions

/// parser.text(): a string as is, a number or boolean by its text
fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn text_or_null(v: &Value) -> Option<String> {
    (!v.is_null()).then(|| text(v))
}

/// A JSON number as Jackson types it: INT, LONG, BIG_INTEGER or DOUBLE
fn number(n: &serde_json::Number) -> Generic {
    if let Some(i) = n.as_i64() {
        match i32::try_from(i) {
            Ok(i) => Generic::Int(i),
            Err(_) => Generic::Long(i),
        }
    } else if let Some(u) = n.as_u64() {
        Generic::BigInteger(u.to_string())
    } else {
        Generic::Double(n.as_f64().unwrap_or(0.0))
    }
}

/// parser.objectText()
fn object_text(v: &Value) -> Generic {
    match v {
        Value::String(s) => Generic::String(s.clone()),
        Value::Number(n) => number(n),
        Value::Bool(b) => Generic::Bool(*b),
        _ => Generic::Null,
    }
}

/// maybeConvertToBytesRef(parser.objectBytes())
fn object_bytes(v: &Value) -> Generic {
    match object_text(v) {
        Generic::String(s) | Generic::BigInteger(s) => Generic::BytesRef(s.into_bytes()),
        other => other,
    }
}

fn float_value(v: &Value) -> f32 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0) as f32,
        other => text(other).trim().parse::<f32>().unwrap_or(0.0),
    }
}

fn double_value(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        other => text(other).trim().parse::<f64>().unwrap_or(0.0),
    }
}

fn int_value(v: &Value) -> i32 {
    match v {
        Value::Number(n) => n.as_i64().map(|i| i as i32).unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i32),
        other => {
            let t = text(other);
            t.trim().parse::<i32>().unwrap_or_else(|_| t.trim().parse::<f64>().unwrap_or(0.0) as i32)
        }
    }
}

fn bool_value(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        other => text(other) == "true",
    }
}

/// maybeConvertToString of a generic value, as XContentBuilder writes it
fn generic_json(g: &Generic) -> Value {
    match g {
        Generic::Null => Value::Null,
        Generic::String(s) | Generic::Text(s) | Generic::BigInteger(s) => Value::String(s.clone()),
        Generic::BytesRef(b) | Generic::BytesReference(b) => Value::String(String::from_utf8_lossy(b).into_owned()),
        Generic::Int(i) => json!(i),
        Generic::Long(l) => json!(l),
        Generic::Short(s) => json!(s),
        Generic::Byte(b) => json!(b),
        Generic::Date(ms) => json!(ms),
        Generic::Float(f) => float_json(*f),
        Generic::Double(d) => json!(d),
        Generic::Bool(b) => json!(b),
        Generic::List(l) | Generic::Array(l) => Value::Array(l.iter().map(generic_json).collect()),
        Generic::Set { values, .. } => Value::Array(values.iter().map(generic_json).collect()),
        Generic::Map { entries, .. } => {
            Value::Object(entries.iter().map(|(k, v)| (generic_json(k).as_str().map(str::to_string).unwrap_or_else(|| generic_json(k).to_string()), generic_json(v))).collect())
        }
        Generic::ByteArray(b) => Value::Array(b.iter().map(|x| json!(x)).collect()),
        Generic::IntArray(a) => Value::Array(a.iter().map(|x| json!(x)).collect()),
        Generic::LongArray(a) => Value::Array(a.iter().map(|x| json!(x)).collect()),
        Generic::FloatArray(a) => Value::Array(a.iter().map(|x| float_json(*x)).collect()),
        Generic::DoubleArray(a) => Value::Array(a.iter().map(|x| json!(x)).collect()),
        Generic::GeoPoint(lat, lon) => json!({"lat": lat, "lon": lon}),
        Generic::ZonedDateTime { zone, seconds, nanos } => json!(format!("{seconds}.{nanos:09}[{zone}]")),
    }
}

/// a float as its shortest decimal, so the query parser reads it back exactly
fn float_json(f: f32) -> Value {
    let shortest: f64 = format!("{f}").parse().unwrap_or(f as f64);
    json!(shortest)
}

/// Java's Float.toString for the ordinary range ("1.0", "0.7")
fn java_float(f: f32) -> String {
    let s = format!("{f}");
    if s.contains('.') || s.contains('e') || s.contains("inf") || s.contains("NaN") {
        s
    } else {
        format!("{s}.0")
    }
}

/// ZoneId.of(text).getId()
fn zone_id(text: &str) -> String {
    match es_data::java_time::zone_id_of(text) {
        Ok(Some(zone)) => zone.id(),
        _ => text.to_string(),
    }
}

// ---------------------------------------------------------------------------
// fromXContent

/// The one field of a query keyed by its field (`{"f": ...}`), and its value
fn field_entry(body: &Value) -> (String, Value) {
    body.as_object()
        .and_then(|o| o.iter().find(|(k, _)| k.as_str() != "boost" && k.as_str() != "_name"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .unwrap_or_default()
}

/// The boost and _name next to the field of a field-keyed query; `inner`
/// holds them when the field's value is an object
fn top_boost_name(body: &Value, b: &mut Builder) {
    if let Some(o) = body.as_object() {
        if let Some(v) = o.get("boost") {
            b.boost = float_value(v);
        }
        if let Some(v) = o.get("_name") {
            b.name = Some(text(v));
        }
    }
}

fn inner_boost_name(inner: &Map<String, Value>, b: &mut Builder) {
    if let Some(v) = inner.get("boost") {
        b.boost = float_value(v);
    }
    if let Some(v) = inner.get("_name") {
        b.name = Some(text(v));
    }
}

/// A span query's clauses (readQueries order: as given)
fn span_clauses(obj: &Map<String, Value>) -> Result<Vec<Builder>, Unsupported> {
    obj.get("clauses").and_then(Value::as_array).into_iter().flatten().map(from_json).collect()
}

/// The query under `key`
fn inner_builder(obj: &Map<String, Value>, key: &str) -> Result<Box<Builder>, Unsupported> {
    from_json(obj.get(key).unwrap_or(&Value::Null)).map(Box::new)
}

/// parseInnerQueryBuilder over JSON the query parser accepted:
/// `{"<name>": <body>}`
pub fn from_json(v: &Value) -> Result<Builder, Unsupported> {
    let (name, body) = v.as_object().and_then(|o| o.iter().next()).ok_or_else(|| Unsupported(String::new()))?;
    let mut b = Builder { boost: 1.0, name: None, kind: Kind::MatchAll };
    let obj = body.as_object().cloned().unwrap_or_default();
    b.kind = match name.as_str() {
        "match_all" => {
            top_boost_name(body, &mut b);
            Kind::MatchAll
        }
        "match_none" => {
            top_boost_name(body, &mut b);
            Kind::MatchNone { reason: None }
        }
        "term" => {
            top_boost_name(body, &mut b);
            let (field, value) = field_entry(body);
            match value.as_object() {
                Some(inner) => {
                    inner_boost_name(inner, &mut b);
                    let v = inner.get("value").or_else(|| inner.get("term")).unwrap_or(&Value::Null);
                    Kind::Term {
                        field,
                        value: object_bytes(v),
                        case_insensitive: inner.get("case_insensitive").is_some_and(bool_value),
                    }
                }
                None => Kind::Term { field, value: object_bytes(&value), case_insensitive: false },
            }
        }
        "terms" => {
            top_boost_name(body, &mut b);
            let (field, value) = field_entry(body);
            match value.as_array() {
                Some(values) => Kind::Terms { field, values: values.iter().map(object_bytes).collect() },
                None => Kind::Fetch(Box::new(Fetch::TermsLookup { field, lookup: value })),
            }
        }
        "match" => {
            top_boost_name(body, &mut b);
            let (field, value) = field_entry(body);
            match value.as_object() {
                Some(inner) => {
                    inner_boost_name(inner, &mut b);
                    let get = |k: &str| inner.get(k);
                    Kind::Match {
                        field,
                        value: object_text(get("query").unwrap_or(&Value::Null)),
                        operator_and: get("operator").is_some_and(|v| text(v).eq_ignore_ascii_case("and")),
                        prefix_length: get("prefix_length").map(int_value).unwrap_or(0),
                        max_expansions: get("max_expansions").map(int_value).unwrap_or(DEFAULT_MAX_EXPANSIONS),
                        fuzzy_transpositions: get("fuzzy_transpositions").map(bool_value).unwrap_or(true),
                        lenient: get("lenient").is_some_and(bool_value),
                        zero_terms_all: get("zero_terms_query").is_some_and(|v| text(v).eq_ignore_ascii_case("all")),
                        analyzer: get("analyzer").map(text),
                        minimum_should_match: get("minimum_should_match").and_then(text_or_null),
                        fuzzy_rewrite: get("fuzzy_rewrite").and_then(text_or_null),
                        fuzziness: get("fuzziness").map(Fuzziness::parse),
                        auto_generate_synonyms_phrase_query: get("auto_generate_synonyms_phrase_query")
                            .map(bool_value)
                            .unwrap_or(true),
                    }
                }
                None => Kind::Match {
                    field,
                    value: object_text(&value),
                    operator_and: false,
                    prefix_length: 0,
                    max_expansions: DEFAULT_MAX_EXPANSIONS,
                    fuzzy_transpositions: true,
                    lenient: false,
                    zero_terms_all: false,
                    analyzer: None,
                    minimum_should_match: None,
                    fuzzy_rewrite: None,
                    fuzziness: None,
                    auto_generate_synonyms_phrase_query: true,
                },
            }
        }
        "match_phrase" => {
            top_boost_name(body, &mut b);
            let (field, value) = field_entry(body);
            match value.as_object() {
                Some(inner) => {
                    inner_boost_name(inner, &mut b);
                    Kind::MatchPhrase {
                        field,
                        value: object_text(inner.get("query").unwrap_or(&Value::Null)),
                        slop: inner.get("slop").map(int_value).unwrap_or(0),
                        zero_terms_all: inner.get("zero_terms_query").is_some_and(|v| text(v).eq_ignore_ascii_case("all")),
                        analyzer: inner.get("analyzer").map(text),
                    }
                }
                None => Kind::MatchPhrase { field, value: object_text(&value), slop: 0, zero_terms_all: false, analyzer: None },
            }
        }
        "match_phrase_prefix" => {
            top_boost_name(body, &mut b);
            let (field, value) = field_entry(body);
            match value.as_object() {
                Some(inner) => {
                    inner_boost_name(inner, &mut b);
                    let get = |k: &str| inner.get(k);
                    Kind::MatchPhrasePrefix {
                        field,
                        value: object_text(get("query").unwrap_or(&Value::Null)),
                        slop: get("slop").map(int_value).unwrap_or(0),
                        max_expansions: get("max_expansions").map(int_value).unwrap_or(DEFAULT_MAX_EXPANSIONS),
                        analyzer: get("analyzer").map(text),
                        zero_terms_all: get("zero_terms_query").is_some_and(|v| text(v).eq_ignore_ascii_case("all")),
                    }
                }
                None => Kind::MatchPhrasePrefix {
                    field,
                    value: object_text(&value),
                    slop: 0,
                    max_expansions: DEFAULT_MAX_EXPANSIONS,
                    analyzer: None,
                    zero_terms_all: false,
                },
            }
        }
        "match_bool_prefix" => {
            top_boost_name(body, &mut b);
            let (field, value) = field_entry(body);
            let empty = Map::new();
            let inner = match value.as_object() {
                Some(inner) => {
                    inner_boost_name(inner, &mut b);
                    inner
                }
                None => &empty,
            };
            let get = |k: &str| inner.get(k);
            let value = if value.is_object() { get("query").map(object_text).unwrap_or(Generic::Null) } else { object_text(&value) };
            Kind::MatchBoolPrefix(Box::new(MatchBoolPrefix {
                field,
                value,
                analyzer: get("analyzer").map(text),
                operator_and: get("operator").is_some_and(|v| text(v).eq_ignore_ascii_case("and")),
                minimum_should_match: get("minimum_should_match").and_then(text_or_null),
                fuzziness: get("fuzziness").map(Fuzziness::parse),
                prefix_length: get("prefix_length").map(int_value).unwrap_or(0),
                max_expansions: get("max_expansions").map(int_value).unwrap_or(DEFAULT_MAX_EXPANSIONS),
                fuzzy_transpositions: get("fuzzy_transpositions").map(bool_value).unwrap_or(true),
                fuzzy_rewrite: get("fuzzy_rewrite").and_then(text_or_null),
            }))
        }
        "multi_match" => {
            top_boost_name(body, &mut b);
            let get = |k: &str| obj.get(k);
            // parseFieldAndBoost into a HashMap (the last of a name wins),
            // then the builder's TreeMap
            let mut fields: std::collections::BTreeMap<String, f32> = std::collections::BTreeMap::new();
            let items: Vec<String> = match get("fields") {
                Some(Value::Array(a)) => a.iter().map(text).collect(),
                Some(v) => vec![text(v)],
                None => Vec::new(),
            };
            for f in items {
                match f.find('^') {
                    Some(i) => fields.insert(f[..i].to_string(), f[i + 1..].parse::<f32>().unwrap_or(1.0)),
                    None => fields.insert(f, 1.0),
                };
            }
            Kind::MultiMatch(Box::new(MultiMatch {
                value: get("query").map(object_text).unwrap_or(Generic::Null),
                fields: fields.into_iter().collect(),
                r#type: get("type").map(|v| multi_match_type(&text(v))).unwrap_or(0),
                operator_and: get("operator").is_some_and(|v| text(v).eq_ignore_ascii_case("and")),
                analyzer: get("analyzer").map(text),
                slop: get("slop").map(int_value).unwrap_or(0),
                fuzziness: get("fuzziness").map(Fuzziness::parse),
                prefix_length: get("prefix_length").map(int_value).unwrap_or(0),
                max_expansions: get("max_expansions").map(int_value).unwrap_or(DEFAULT_MAX_EXPANSIONS),
                minimum_should_match: get("minimum_should_match").and_then(text_or_null),
                fuzzy_rewrite: get("fuzzy_rewrite").and_then(text_or_null),
                tie_breaker: get("tie_breaker").map(float_value),
                lenient: get("lenient").map(bool_value),
                zero_terms_all: get("zero_terms_query").is_some_and(|v| text(v).eq_ignore_ascii_case("all")),
                auto_generate_synonyms_phrase_query: get("auto_generate_synonyms_phrase_query").map(bool_value).unwrap_or(true),
                fuzzy_transpositions: get("fuzzy_transpositions").map(bool_value).unwrap_or(true),
            }))
        }
        "simple_query_string" => {
            top_boost_name(body, &mut b);
            let get = |k: &str| obj.get(k);
            let fields: Vec<String> = get("fields").and_then(Value::as_array).into_iter().flatten().map(text).collect();
            let flags = match get("flags") {
                // (a negative number is ALL)
                Some(Value::Number(n)) => (n.as_i64().unwrap_or(-1) as i32).max(-1),
                Some(v) => crate::simple_query_string::resolve_flags(&text(v)).unwrap_or(-1),
                None => -1,
            };
            Kind::SimpleQueryString(Box::new(SimpleQueryString {
                query: get("query").map(text).unwrap_or_default(),
                fields: hash_map_put_all(parse_fields_and_weights(&fields)),
                flags,
                analyzer: get("analyzer").map(text),
                operator_and: get("default_operator").is_some_and(|v| text(v).eq_ignore_ascii_case("and")),
                lenient: get("lenient").is_some_and(bool_value),
                lenient_set: get("lenient").is_some(),
                analyze_wildcard: get("analyze_wildcard").is_some_and(bool_value),
                minimum_should_match: get("minimum_should_match").and_then(text_or_null),
                quote_field_suffix: get("quote_field_suffix").and_then(text_or_null),
                auto_generate_synonyms_phrase_query: get("auto_generate_synonyms_phrase_query").map(bool_value).unwrap_or(true),
                fuzzy_prefix_length: get("fuzzy_prefix_length").map(int_value).unwrap_or(0),
                fuzzy_max_expansions: get("fuzzy_max_expansions").map(int_value).unwrap_or(DEFAULT_MAX_EXPANSIONS),
                fuzzy_transpositions: get("fuzzy_transpositions").map(bool_value).unwrap_or(true),
                r#type: get("type").map(|v| multi_match_type(&text(v))).unwrap_or(1),
            }))
        }
        "combined_fields" => {
            top_boost_name(body, &mut b);
            let get = |k: &str| obj.get(k);
            let fields: Vec<String> = get("fields").and_then(Value::as_array).into_iter().flatten().map(text).collect();
            Kind::CombinedFields {
                value: Generic::String(get("query").map(text).unwrap_or_default()),
                fields: fields_and_weights(&fields),
                operator_and: get("operator").is_some_and(|v| text(v).eq_ignore_ascii_case("and")),
                minimum_should_match: get("minimum_should_match").and_then(text_or_null),
                zero_terms_all: get("zero_terms_query").is_some_and(|v| text(v).eq_ignore_ascii_case("all")),
                auto_generate_synonyms_phrase_query: get("auto_generate_synonyms_phrase_query").map(bool_value).unwrap_or(true),
            }
        }
        "fuzzy" => {
            top_boost_name(body, &mut b);
            let (field, value) = field_entry(body);
            match value.as_object() {
                Some(inner) => {
                    inner_boost_name(inner, &mut b);
                    let get = |k: &str| inner.get(k);
                    Kind::Fuzzy {
                        field,
                        value: object_bytes(get("value").or_else(|| get("term")).unwrap_or(&Value::Null)),
                        fuzziness: get("fuzziness").map(Fuzziness::parse).unwrap_or_else(Fuzziness::auto),
                        prefix_length: get("prefix_length").map(int_value).unwrap_or(0),
                        max_expansions: get("max_expansions").map(int_value).unwrap_or(DEFAULT_MAX_EXPANSIONS),
                        transpositions: get("transpositions").map(bool_value).unwrap_or(true),
                        rewrite: get("rewrite").and_then(text_or_null),
                    }
                }
                None => Kind::Fuzzy {
                    field,
                    value: object_bytes(&value),
                    fuzziness: Fuzziness::auto(),
                    prefix_length: 0,
                    max_expansions: DEFAULT_MAX_EXPANSIONS,
                    transpositions: true,
                    rewrite: None,
                },
            }
        }
        "bool" => {
            top_boost_name(body, &mut b);
            let clauses = |k: &str| -> Result<Vec<Builder>, Unsupported> {
                match obj.get(k) {
                    None | Some(Value::Null) => Ok(Vec::new()),
                    Some(Value::Array(a)) => a.iter().map(from_json).collect(),
                    Some(one) => Ok(vec![from_json(one)?]),
                }
            };
            Kind::Bool {
                must: clauses("must")?,
                must_not: clauses("must_not")?,
                should: clauses("should")?,
                filter: clauses("filter")?,
                adjust_pure_negative: obj.get("adjust_pure_negative").map(bool_value).unwrap_or(true),
                minimum_should_match: obj.get("minimum_should_match").and_then(text_or_null),
            }
        }
        "range" => {
            top_boost_name(body, &mut b);
            let (field, value) = field_entry(body);
            let inner = value.as_object().cloned().unwrap_or_default();
            inner_boost_name(&inner, &mut b);
            let (mut from, mut to, mut include_lower, mut include_upper) = (Generic::Null, Generic::Null, true, true);
            // in the order of the request: a later bound replaces an earlier one
            for (k, v) in &inner {
                match k.as_str() {
                    "gt" => (from, include_lower) = (object_bytes(v), false),
                    "gte" => (from, include_lower) = (object_bytes(v), true),
                    "lt" => (to, include_upper) = (object_bytes(v), false),
                    "lte" => (to, include_upper) = (object_bytes(v), true),
                    _ => {}
                }
            }
            Kind::Range {
                field,
                from,
                to,
                include_lower,
                include_upper,
                time_zone: inner.get("time_zone").map(|v| zone_id(&text(v))),
                format: inner.get("format").map(text),
                relation: inner.get("relation").map(|v| text(v).to_lowercase()),
            }
        }
        "exists" => {
            top_boost_name(body, &mut b);
            Kind::Exists { field: obj.get("field").map(text).unwrap_or_default() }
        }
        "more_like_this" => {
            top_boost_name(body, &mut b);
            Kind::MoreLikeThis(Box::new(MoreLikeThis::from_json(&obj)?))
        }
        // IntervalQueryBuilder.fromXContent: the field, its object holding
        // the rule, _name and boost
        "intervals" => {
            let (field, value) = obj.iter().next().map(|(k, v)| (k.clone(), v.clone())).unwrap_or_default();
            let inner = value.as_object().cloned().unwrap_or_default();
            inner_boost_name(&inner, &mut b);
            let rule = inner
                .iter()
                .find(|(k, _)| k.as_str() != "boost" && k.as_str() != "_name")
                .map(|(k, v)| IntervalsRule::from_json(&json!({ k.clone(): v.clone() })))
                .unwrap_or_else(|| IntervalsRule::from_json(&Value::Null));
            Kind::Intervals { field, rule: Box::new(rule) }
        }
        "parent_id" => {
            top_boost_name(body, &mut b);
            Kind::ParentId {
                child_type: obj.get("type").map(text).unwrap_or_default(),
                id: obj.get("id").map(text).unwrap_or_default(),
                ignore_unmapped: obj.get("ignore_unmapped").map(bool_value).unwrap_or(false),
            }
        }
        "bitmap_terms" => {
            top_boost_name(body, &mut b);
            Kind::BitmapTerms {
                field: obj.get("field").map(text).unwrap_or_default(),
                value: obj.get("value").map(text).unwrap_or_default(),
            }
        }
        "prefix" | "wildcard" => {
            top_boost_name(body, &mut b);
            let (field, value) = field_entry(body);
            let (value, rewrite, case_insensitive) = match value.as_object() {
                Some(inner) => {
                    inner_boost_name(inner, &mut b);
                    let key = if name == "prefix" { "prefix" } else { "wildcard" };
                    let v = inner.get(key).or_else(|| inner.get("value")).and_then(text_or_null).unwrap_or_default();
                    (v, inner.get("rewrite").and_then(text_or_null), inner.get("case_insensitive").is_some_and(bool_value))
                }
                None => (text(&value), None, false),
            };
            if name == "prefix" {
                Kind::Prefix { field, value, rewrite, case_insensitive }
            } else {
                Kind::Wildcard { field, value, rewrite, case_insensitive, force_string_match: false }
            }
        }
        "regexp" => {
            top_boost_name(body, &mut b);
            let (field, value) = field_entry(body);
            match value.as_object() {
                Some(inner) => {
                    inner_boost_name(inner, &mut b);
                    let mut flags = DEFAULT_REGEXP_FLAGS;
                    for (k, v) in inner {
                        match k.as_str() {
                            "flags" => flags = crate::multi_term::resolve_flags(text_or_null(v).as_deref()).unwrap_or(DEFAULT_REGEXP_FLAGS),
                            "flags_value" => flags = int_value(v),
                            _ => {}
                        }
                    }
                    Kind::Regexp {
                        field,
                        value: inner.get("value").and_then(text_or_null).unwrap_or_default(),
                        flags,
                        max_determinized_states: inner
                            .get("max_determinized_states")
                            .map(int_value)
                            .unwrap_or(DEFAULT_MAX_DETERMINIZED_STATES),
                        rewrite: inner.get("rewrite").and_then(text_or_null),
                        case_insensitive: inner.get("case_insensitive").is_some_and(bool_value),
                    }
                }
                None => Kind::Regexp {
                    field,
                    value: text(&value),
                    flags: DEFAULT_REGEXP_FLAGS,
                    max_determinized_states: DEFAULT_MAX_DETERMINIZED_STATES,
                    rewrite: None,
                    case_insensitive: false,
                },
            }
        }
        "ids" => {
            top_boost_name(body, &mut b);
            let mut ids: Vec<String> = Vec::new();
            for v in obj.get("values").and_then(Value::as_array).into_iter().flatten() {
                // a LinkedHashSet: the first occurrence keeps its place
                let id = text(v);
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            Kind::Ids { ids }
        }
        "constant_score" => {
            top_boost_name(body, &mut b);
            Kind::ConstantScore { filter: Box::new(from_json(obj.get("filter").unwrap_or(&Value::Null))?) }
        }
        "dis_max" => {
            top_boost_name(body, &mut b);
            let queries = obj.get("queries").and_then(Value::as_array).into_iter().flatten().map(from_json).collect::<Result<_, _>>()?;
            Kind::DisMax { queries, tie_breaker: obj.get("tie_breaker").map(float_value).unwrap_or(0.0) }
        }
        "boosting" => {
            top_boost_name(body, &mut b);
            Kind::Boosting {
                positive: Box::new(from_json(obj.get("positive").unwrap_or(&Value::Null))?),
                negative: Box::new(from_json(obj.get("negative").unwrap_or(&Value::Null))?),
                negative_boost: obj.get("negative_boost").map(float_value).unwrap_or(-1.0),
            }
        }
        "query_string" => {
            top_boost_name(body, &mut b);
            Kind::QueryString(Box::new(query_string_from_json(&obj)))
        }
        "script" => {
            top_boost_name(body, &mut b);
            Kind::Script(Box::new(ScriptState::from_json(obj.get("script").unwrap_or(&Value::Null))))
        }
        "function_score" => Kind::FunctionScore(Box::new(FunctionScoreState::from_json(&obj, &mut b)?)),
        // the geo queries as their parsers in geo_query read them
        "geo_bounding_box" => {
            top_boost_name(body, &mut b);
            let s = crate::geo_query::read_bounding_box(body).map_err(|e| Unsupported(format!("geo_bounding_box ({})", e.reason)))?;
            Kind::GeoBoundingBox {
                field: s.field,
                top_left: (s.top_left.lat, s.top_left.lon),
                bottom_right: (s.bottom_right.lat, s.bottom_right.lon),
                validation: s.validation.ordinal(),
                ignore_unmapped: s.ignore_unmapped,
            }
        }
        "geo_shape" => {
            // ParsedGeometryQueryParams.boost: a float field, 0 unless
            // given, which the builder takes as its boost
            b.boost = 0.0;
            top_boost_name(body, &mut b);
            let s = crate::geo_shape_query::read_spec(body).map_err(|e| Unsupported(format!("geo_shape ({})", e.reason)))?;
            // an indexed shape is fetched by rewriteAndFetch (fetch)
            let Some(shape) = s.shape else {
                let fetch = Fetch::IndexedShape { body: body.clone(), field: s.field, relation: s.relation, ignore_unmapped: s.ignore_unmapped };
                return Ok(Builder { kind: Kind::Fetch(Box::new(fetch)), ..b });
            };
            if unwritable(&shape) {
                return Err(Unsupported("geo_shape (a linear ring)".into()));
            }
            Kind::GeoShape { field: s.field, shape: Box::new(shape), relation: s.relation, ignore_unmapped: s.ignore_unmapped, strategy: s.strategy }
        }
        "geo_distance" => {
            top_boost_name(body, &mut b);
            let s = crate::geo_query::read_distance(body).map_err(|e| Unsupported(format!("geo_distance ({})", e.reason)))?;
            Kind::GeoDistance {
                field: s.field,
                meters: s.meters,
                validation: s.validation.ordinal(),
                center: (s.center.lat, s.center.lon),
                geo_distance: s.geo_distance,
                ignore_unmapped: s.ignore_unmapped,
            }
        }
        "script_score" => {
            top_boost_name(body, &mut b);
            Kind::ScriptScore {
                query: inner_builder(&obj, "query")?,
                script: Box::new(ScriptState::from_json(obj.get("script").unwrap_or(&Value::Null))),
                min_score: obj.get("min_score").map(float_value),
            }
        }
        // RandomSamplingQueryBuilder.PARSER: no boost or name; the seed
        // Randomness.get().nextInt() unless given
        "random_sampling" => Kind::RandomSampling {
            probability: obj.get("query").map(double_value).unwrap_or(0.0),
            seed: obj.get("seed").map(int_value).unwrap_or_else(|| i32::from_le_bytes(es_index::uuids::random_bytes::<4>())),
            hash: obj.get("hash").map(int_value).unwrap_or(0),
        },
        // RankFeatureQueryBuilder.PARSER: saturation without a pivot unless
        // a function is given
        "rank_feature" => {
            top_boost_name(body, &mut b);
            let f = |k: &str| obj.get(k).and_then(Value::as_object);
            let function = if let Some(o) = f("log") {
                RankFeatureFn::Log { scaling_factor: o.get("scaling_factor").map(float_value).unwrap_or(0.0) }
            } else if let Some(o) = f("sigmoid") {
                RankFeatureFn::Sigmoid {
                    pivot: o.get("pivot").map(float_value).unwrap_or(0.0),
                    exponent: o.get("exponent").map(float_value).unwrap_or(0.0),
                }
            } else if f("linear").is_some() {
                RankFeatureFn::Linear
            } else {
                RankFeatureFn::Saturation { pivot: f("saturation").and_then(|o| o.get("pivot")).map(float_value) }
            };
            Kind::RankFeature { field: obj.get("field").map(text).unwrap_or_default(), function }
        }
        // TermsSetQueryBuilder.fromXContent: the field's object
        "terms_set" => {
            let (field, value) = field_entry(body);
            let inner = value.as_object().cloned().unwrap_or_default();
            inner_boost_name(&inner, &mut b);
            Kind::TermsSet {
                field,
                values: inner.get("terms").and_then(Value::as_array).into_iter().flatten().map(object_bytes).collect(),
                minimum_should_match_field: inner.get("minimum_should_match_field").map(text),
                minimum_should_match_script: inner.get("minimum_should_match_script").map(|s| Box::new(ScriptState::from_json(s))),
                minimum_should_match: inner.get("minimum_should_match").map(text),
            }
        }
        // DistanceFeatureQueryBuilder.Origin.originFromXContent: a number
        // as a long, a string, or a geo point
        "distance_feature" => {
            top_boost_name(body, &mut b);
            let origin = match obj.get("origin").unwrap_or(&Value::Null) {
                Value::Number(n) => Generic::Long(n.as_i64().unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i64)),
                Value::String(s) => Generic::String(s.clone()),
                Value::Object(o) => match (o.get("lat").and_then(Value::as_f64), o.get("lon").and_then(Value::as_f64)) {
                    (Some(lat), Some(lon)) if o.len() == 2 => Generic::GeoPoint(lat, lon),
                    _ => return Err(Unsupported("distance_feature (an origin of that form)".into())),
                },
                Value::Array(a) => match (a.first().and_then(Value::as_f64), a.get(1).and_then(Value::as_f64)) {
                    (Some(lon), Some(lat)) if a.len() == 2 => Generic::GeoPoint(lat, lon),
                    _ => return Err(Unsupported("distance_feature (an origin of that form)".into())),
                },
                _ => return Err(Unsupported("distance_feature".into())),
            };
            Kind::DistanceFeature { field: obj.get("field").map(text).unwrap_or_default(), origin, pivot: obj.get("pivot").map(text).unwrap_or_default() }
        }
        // SpanTermQueryBuilder.fromXContent: the field's value, or its
        // object of term or value, boost and _name
        "span_term" => {
            let (field, value) = field_entry(body);
            match value.as_object() {
                Some(inner) => {
                    inner_boost_name(inner, &mut b);
                    let v = inner.get("value").or_else(|| inner.get("term")).unwrap_or(&Value::Null);
                    Kind::SpanTerm { field, value: object_bytes(v) }
                }
                None => Kind::SpanTerm { field, value: object_bytes(&value) },
            }
        }
        "span_near" => {
            top_boost_name(body, &mut b);
            Kind::SpanNear {
                clauses: span_clauses(&obj)?,
                slop: obj.get("slop").map(int_value).unwrap_or(0),
                in_order: obj.get("in_order").is_none_or(bool_value),
            }
        }
        // SpanGapQueryBuilder.fromXContent: the last field and its width
        "span_gap" => match obj.iter().last() {
            Some((field, width)) => Kind::SpanGap { field: field.clone(), width: int_value(width) },
            None => Kind::SpanGap { field: String::new(), width: 0 },
        },
        "span_or" => {
            top_boost_name(body, &mut b);
            Kind::SpanOr { clauses: span_clauses(&obj)? }
        }
        "span_first" => {
            top_boost_name(body, &mut b);
            Kind::SpanFirst { inner: inner_builder(&obj, "match")?, end: obj.get("end").map(int_value).unwrap_or(0) }
        }
        // SpanNotQueryBuilder.fromXContent: dist sets pre and post, each
        // at least 0
        "span_not" => {
            top_boost_name(body, &mut b);
            let dist = obj.get("dist").map(int_value);
            let side = |key: &str| obj.get(key).map(int_value).or(dist).unwrap_or(0).max(0);
            Kind::SpanNot { include: inner_builder(&obj, "include")?, exclude: inner_builder(&obj, "exclude")?, pre: side("pre"), post: side("post") }
        }
        "span_containing" => {
            top_boost_name(body, &mut b);
            Kind::SpanContaining { big: inner_builder(&obj, "big")?, little: inner_builder(&obj, "little")? }
        }
        "span_within" => {
            top_boost_name(body, &mut b);
            Kind::SpanWithin { big: inner_builder(&obj, "big")?, little: inner_builder(&obj, "little")? }
        }
        "span_multi" => {
            top_boost_name(body, &mut b);
            Kind::SpanMulti { inner: inner_builder(&obj, "match")? }
        }
        "span_field_masking" | "field_masking_span" => {
            top_boost_name(body, &mut b);
            Kind::FieldMaskingSpan { inner: inner_builder(&obj, "query")?, field: obj.get("field").map(text).unwrap_or_default() }
        }
        "nested" => {
            top_boost_name(body, &mut b);
            // the inner hits' InnerHitBuilder is not ported
            if obj.contains_key("inner_hits") {
                return Err(Unsupported("nested (with inner_hits)".into()));
            }
            let score_mode = obj.get("score_mode").map(text).map_or(1, |m| NESTED_SCORE_MODES.iter().position(|s| *s == m).unwrap_or(1));
            Kind::Nested {
                path: obj.get("path").map(text).unwrap_or_default(),
                query: Box::new(from_json(obj.get("query").unwrap_or(&Value::Null))?),
                score_mode: score_mode as i32,
                ignore_unmapped: obj.get("ignore_unmapped").is_some_and(bool_value),
            }
        }
        // the builder stored is the rewritten one: WrapperQueryBuilder's
        // rewrite is the query of its source (the search DSL checked it)
        "wrapper" => return crate::wrapper_query::rewritten_json(body).ok_or_else(|| Unsupported("wrapper".into())).and_then(|v| from_json(&v)),
        other => return Err(Unsupported(other.to_string())),
    };
    Ok(b)
}

/// QueryParserHelper.parseFieldsAndWeights: its HashMap's entries in the
/// order they were first put
fn parse_fields_and_weights(fields: &[String]) -> Vec<(String, f32)> {
    let mut entries: Vec<(String, f32)> = Vec::new();
    for field in fields {
        let (name, mut boost) = match field.find('^') {
            Some(i) => (field[..i].to_string(), field[i + 1..].parse::<f32>().unwrap_or(1.0)),
            None => (field.clone(), 1.0),
        };
        // "handle duplicates": the lookup is by the entry as written, boost included
        if let Some((_, prev)) = entries.iter().find(|(n, _)| n == field) {
            boost *= prev;
        }
        match entries.iter_mut().find(|(n, _)| *n == name) {
            Some(e) => e.1 = boost,
            None => entries.push((name, boost)),
        }
    }
    entries
}

/// QueryParserHelper.parseFieldsAndWeights into the builder's TreeMap
fn fields_and_weights(fields: &[String]) -> Vec<(String, f32)> {
    let map: std::collections::BTreeMap<String, f32> = parse_fields_and_weights(fields).into_iter().collect();
    map.into_iter().collect()
}

/// A `new HashMap<>()` put with `entries` (distinct names, in order), then
/// putAll into the builder's empty HashMap: the entries in that map's
/// iteration order (JVM artifact kept: the order reaches the wire)
fn hash_map_put_all(entries: Vec<(String, f32)>) -> Vec<(String, f32)> {
    let mut source = core_codec_lucene::java_hash::JavaHashSet::new();
    for (k, _) in &entries {
        source.insert(k);
    }
    let target = source.copy_of_map();
    target.iter().filter_map(|k| entries.iter().find(|(n, _)| n == k).cloned()).collect()
}

fn query_string_from_json(o: &Map<String, Value>) -> QueryString {
    let get = |k: &str| o.get(k);
    let fields: Vec<String> = get("fields").and_then(Value::as_array).into_iter().flatten().map(text).collect();
    QueryString {
        query: get("query").map(text).unwrap_or_default(),
        default_field: get("default_field").map(text),
        fields: fields_and_weights(&fields),
        operator_and: get("default_operator").is_some_and(|v| text(v).eq_ignore_ascii_case("and")),
        analyzer: get("analyzer").map(text),
        quote_analyzer: get("quote_analyzer").map(text),
        quote_field_suffix: get("quote_field_suffix").and_then(text_or_null),
        allow_leading_wildcard: get("allow_leading_wildcard").map(bool_value),
        analyze_wildcard: get("analyze_wildcard").map(bool_value),
        enable_position_increments: get("enable_position_increments").map(bool_value).unwrap_or(true),
        fuzziness: get("fuzziness").map(Fuzziness::parse).unwrap_or_else(Fuzziness::auto),
        fuzzy_prefix_length: get("fuzzy_prefix_length").map(int_value).unwrap_or(0),
        fuzzy_max_expansions: get("fuzzy_max_expansions").map(int_value).unwrap_or(DEFAULT_MAX_EXPANSIONS),
        fuzzy_rewrite: get("fuzzy_rewrite").and_then(text_or_null),
        phrase_slop: get("phrase_slop").map(int_value).unwrap_or(0),
        r#type: get("type").map(|v| multi_match_type(&text(v))).unwrap_or(0),
        tie_breaker: get("tie_breaker").map(float_value),
        rewrite: get("rewrite").and_then(text_or_null),
        minimum_should_match: get("minimum_should_match").and_then(text_or_null),
        lenient: get("lenient").map(bool_value),
        time_zone: get("time_zone").map(|v| zone_id(&text(v))),
        escape: get("escape").is_some_and(bool_value),
        max_determinized_states: get("max_determinized_states").map(int_value).unwrap_or(DEFAULT_MAX_DETERMINIZED_STATES),
        auto_generate_synonyms_phrase_query: get("auto_generate_synonyms_phrase_query").map(bool_value).unwrap_or(true),
        fuzzy_transpositions: get("fuzzy_transpositions").map(bool_value).unwrap_or(true),
    }
}

/// MultiMatchQueryBuilder.Type.parse (its names and their aliases)
fn multi_match_type(t: &str) -> usize {
    match t.to_lowercase().as_str() {
        "most_fields" | "mostfields" => 1,
        "cross_fields" | "crossfields" => 2,
        "phrase" => 3,
        "phrase_prefix" | "phraseprefix" => 4,
        "bool_prefix" | "boolprefix" => 5,
        _ => 0,
    }
}

/// writeOptionalWriteable of a Fuzziness
fn write_optional_fuzziness(out: &mut StreamOut, f: Option<&Fuzziness>) {
    match f {
        Some(f) => {
            out.write_bool(true);
            f.write(out);
        }
        None => out.write_bool(false),
    }
}

/// readOptionalWriteable(Fuzziness::new)
fn read_optional_fuzziness(input: &mut StreamIn) -> Result<Option<Fuzziness>, StreamError> {
    Ok(if input.read_bool()? { Some(Fuzziness::read(input)?) } else { None })
}

/// `fields` as doXContent writes them: `name^boost`
fn weighted_fields_json(fields: &[(String, f32)]) -> Value {
    Value::Array(fields.iter().map(|(f, w)| json!(format!("{f}^{}", java_float(*w)))).collect())
}

// ---------------------------------------------------------------------------
// writeNamedWriteable / readNamedWriteable

/// AbstractQueryBuilder.writeQueries: the count, then each builder
fn write_queries(out: &mut StreamOut, queries: &[Builder]) {
    out.write_vint(queries.len() as i32);
    queries.iter().for_each(|q| q.write(out));
}

/// AbstractQueryBuilder.readQueries
fn read_queries(input: &mut StreamIn) -> Result<Vec<Builder>, ReadError> {
    let n = input.read_vint()?;
    (0..n.max(0)).map(|_| Builder::read(input)).collect()
}

impl Builder {
    pub fn writeable_name(&self) -> &'static str {
        match &self.kind {
            Kind::MatchAll => "match_all",
            Kind::MatchNone { .. } => "match_none",
            Kind::Fetch(f) => match **f {
                Fetch::TermsLookup { .. } => "terms",
                Fetch::IndexedShape { .. } => "geo_shape",
            },
            Kind::Term { .. } => "term",
            Kind::Terms { .. } => "terms",
            Kind::Match { .. } => "match",
            Kind::MatchPhrase { .. } => "match_phrase",
            Kind::Bool { .. } => "bool",
            Kind::Range { .. } => "range",
            Kind::Exists { .. } => "exists",
            Kind::Intervals { .. } => "intervals",
            Kind::MoreLikeThis(_) => "more_like_this",
            Kind::ParentId { .. } => "parent_id",
            Kind::BitmapTerms { .. } => "bitmap_terms",
            Kind::Prefix { .. } => "prefix",
            Kind::Wildcard { .. } => "wildcard",
            Kind::Regexp { .. } => "regexp",
            Kind::Ids { .. } => "ids",
            Kind::ConstantScore { .. } => "constant_score",
            Kind::Nested { .. } => "nested",
            Kind::DisMax { .. } => "dis_max",
            Kind::Boosting { .. } => "boosting",
            Kind::FunctionScore(_) => "function_score",
            Kind::ScriptScore { .. } => "script_score",
            Kind::RandomSampling { .. } => "random_sampling",
            Kind::RankFeature { .. } => "rank_feature",
            Kind::GeoBoundingBox { .. } => "geo_bounding_box",
            Kind::GeoDistance { .. } => "geo_distance",
            Kind::GeoShape { .. } => "geo_shape",
            Kind::Script(_) => "script",
            Kind::TermsSet { .. } => "terms_set",
            Kind::DistanceFeature { .. } => "distance_feature",
            Kind::SpanTerm { .. } => "span_term",
            Kind::SpanNear { .. } => "span_near",
            Kind::SpanGap { .. } => "span_gap",
            Kind::SpanOr { .. } => "span_or",
            Kind::SpanFirst { .. } => "span_first",
            Kind::SpanNot { .. } => "span_not",
            Kind::SpanContaining { .. } => "span_containing",
            Kind::SpanWithin { .. } => "span_within",
            Kind::SpanMulti { .. } => "span_multi",
            Kind::FieldMaskingSpan { .. } => "span_field_masking",
            Kind::QueryString(_) => "query_string",
            Kind::MatchPhrasePrefix { .. } => "match_phrase_prefix",
            Kind::MatchBoolPrefix(_) => "match_bool_prefix",
            Kind::MultiMatch(_) => "multi_match",
            Kind::SimpleQueryString(_) => "simple_query_string",
            Kind::CombinedFields { .. } => "combined_fields",
            Kind::Fuzzy { .. } => "fuzzy",
        }
    }

    /// writeNamedWriteable: the name, then writeTo
    /// writeNamedWriteable's bytes, which tell two builders apart (their
    /// fields may hold NaN)
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = StreamOut::new();
        self.write(&mut out);
        out.into_bytes()
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_string(self.writeable_name());
        // SpanGapQueryBuilder.writeTo: no AbstractQueryBuilder fields
        if let Kind::SpanGap { field, width } = &self.kind {
            out.write_string(field);
            out.write_int(*width);
            return;
        }
        out.write_float(self.boost);
        out.write_optional_string(self.name.as_deref());
        match &self.kind {
            // TermsQueryBuilder.doWriteTo's IllegalStateException: the
            // percolator writes builders rewriteAndFetch has fetched
            Kind::Fetch(_) => unreachable!("supplier must be null, can't serialize suppliers, missing a rewriteAndFetch?"),
            Kind::MatchAll => {}
            Kind::MatchNone { reason } => out.write_optional_string(reason.as_deref()),
            Kind::Term { field, value, case_insensitive } => {
                out.write_string(field);
                out.write_generic(value);
                out.write_bool(*case_insensitive);
            }
            Kind::Terms { field, values } => {
                out.write_string(field);
                // termsLookup: none
                out.write_bool(false);
                // BinaryValues: a BytesReference of the generic list
                let mut list = StreamOut::new();
                list.write_byte(7);
                list.write_vint(values.len() as i32);
                values.iter().for_each(|v| list.write_generic(v));
                out.write_bool(true);
                out.write_byte_array(&list.into_bytes());
            }
            Kind::Match {
                field,
                value,
                operator_and,
                prefix_length,
                max_expansions,
                fuzzy_transpositions,
                lenient,
                zero_terms_all,
                analyzer,
                minimum_should_match,
                fuzzy_rewrite,
                fuzziness,
                auto_generate_synonyms_phrase_query,
            } => {
                out.write_string(field);
                out.write_generic(value);
                out.write_enum(*operator_and as usize);
                out.write_vint(*prefix_length);
                out.write_vint(*max_expansions);
                out.write_bool(*fuzzy_transpositions);
                out.write_bool(*lenient);
                out.write_vint(*zero_terms_all as i32);
                out.write_optional_string(analyzer.as_deref());
                out.write_optional_string(minimum_should_match.as_deref());
                out.write_optional_string(fuzzy_rewrite.as_deref());
                match fuzziness {
                    Some(f) => {
                        out.write_bool(true);
                        f.write(out);
                    }
                    None => out.write_bool(false),
                }
                out.write_bool(*auto_generate_synonyms_phrase_query);
            }
            Kind::MatchPhrase { field, value, slop, zero_terms_all, analyzer } => {
                out.write_string(field);
                out.write_generic(value);
                out.write_vint(*slop);
                out.write_vint(*zero_terms_all as i32);
                out.write_optional_string(analyzer.as_deref());
            }
            Kind::Bool { must, must_not, should, filter, adjust_pure_negative, minimum_should_match } => {
                for clauses in [must, must_not, should, filter] {
                    out.write_vint(clauses.len() as i32);
                    clauses.iter().for_each(|c| c.write(out));
                }
                out.write_bool(*adjust_pure_negative);
                out.write_optional_string(minimum_should_match.as_deref());
            }
            Kind::Range { field, from, to, include_lower, include_upper, time_zone, format, relation } => {
                out.write_string(field);
                out.write_generic(from);
                out.write_generic(to);
                out.write_bool(*include_lower);
                out.write_bool(*include_upper);
                out.write_optional_string(time_zone.as_deref());
                out.write_optional_string(format.as_deref());
                out.write_optional_string(relation.as_deref());
            }
            Kind::Exists { field } => out.write_string(field),
            Kind::Intervals { field, rule } => {
                out.write_string(field);
                rule.write_named(out);
            }
            Kind::MoreLikeThis(m) => m.write(out),
            Kind::ParentId { child_type, id, ignore_unmapped } => {
                out.write_string(child_type);
                out.write_string(id);
                out.write_bool(*ignore_unmapped);
            }
            Kind::BitmapTerms { field, value } => {
                out.write_string(field);
                out.write_string(value);
            }
            Kind::Prefix { field, value, rewrite, case_insensitive } => {
                out.write_string(field);
                out.write_string(value);
                out.write_optional_string(rewrite.as_deref());
                out.write_bool(*case_insensitive);
            }
            Kind::Wildcard { field, value, rewrite, case_insensitive, force_string_match } => {
                out.write_string(field);
                out.write_string(value);
                out.write_optional_string(rewrite.as_deref());
                out.write_bool(*case_insensitive);
                // expressionTransportSupported: every version this node writes
                out.write_bool(*force_string_match);
            }
            Kind::Regexp { field, value, flags, max_determinized_states, rewrite, case_insensitive } => {
                out.write_string(field);
                out.write_string(value);
                out.write_vint(*flags);
                out.write_vint(*max_determinized_states);
                out.write_optional_string(rewrite.as_deref());
                out.write_bool(*case_insensitive);
            }
            Kind::Ids { ids } => out.write_string_collection(ids),
            Kind::ConstantScore { filter } => filter.write(out),
            Kind::Nested { path, query, score_mode, ignore_unmapped } => {
                out.write_string(path);
                out.write_vint(*score_mode);
                query.write(out);
                // writeOptionalWriteable(innerHitBuilder): none
                out.write_bool(false);
                out.write_bool(*ignore_unmapped);
            }
            Kind::DisMax { queries, tie_breaker } => {
                out.write_vint(queries.len() as i32);
                queries.iter().for_each(|q| q.write(out));
                out.write_float(*tie_breaker);
            }
            Kind::Boosting { positive, negative, negative_boost } => {
                positive.write(out);
                negative.write(out);
                out.write_float(*negative_boost);
            }
            Kind::Script(script) => script.write(out),
            Kind::FunctionScore(fs) => fs.write(out),
            Kind::ScriptScore { query, script, min_score } => {
                query.write(out);
                script.write(out);
                out.write_optional_float(*min_score);
            }
            Kind::GeoBoundingBox { field, top_left, bottom_right, validation, ignore_unmapped } => {
                out.write_string(field);
                // GeoBoundingBox.writeTo: writeGeoPoint (lat, lon) of each corner
                for (lat, lon) in [top_left, bottom_right] {
                    out.write_double(*lat);
                    out.write_double(*lon);
                }
                out.write_vint(*validation);
                out.write_bool(*ignore_unmapped);
            }
            // AbstractGeometryQueryBuilder.doWriteTo, then the strategy
            Kind::GeoShape { field, shape, relation, ignore_unmapped, strategy } => {
                out.write_string(field);
                out.write_bool(true);
                write_geometry(out, shape);
                out.write_vint(*relation);
                out.write_bool(*ignore_unmapped);
                match strategy {
                    Some(s) => {
                        out.write_bool(true);
                        out.write_vint(*s);
                    }
                    None => out.write_bool(false),
                }
            }
            Kind::GeoDistance { field, meters, validation, center, geo_distance, ignore_unmapped } => {
                out.write_string(field);
                out.write_double(*meters);
                out.write_vint(*validation);
                out.write_double(center.0);
                out.write_double(center.1);
                out.write_vint(*geo_distance);
                out.write_bool(*ignore_unmapped);
            }
            Kind::RandomSampling { probability, seed, hash } => {
                out.write_double(*probability);
                out.write_int(*seed);
                out.write_int(*hash);
            }
            Kind::RankFeature { field, function } => {
                out.write_string(field);
                match function {
                    RankFeatureFn::Log { scaling_factor } => {
                        out.write_byte(0);
                        out.write_float(*scaling_factor);
                    }
                    RankFeatureFn::Saturation { pivot } => {
                        out.write_byte(1);
                        out.write_optional_float(*pivot);
                    }
                    RankFeatureFn::Sigmoid { pivot, exponent } => {
                        out.write_byte(2);
                        out.write_float(*pivot);
                        out.write_float(*exponent);
                    }
                    RankFeatureFn::Linear => out.write_byte(3),
                }
            }
            Kind::TermsSet { field, values, minimum_should_match_field, minimum_should_match_script, minimum_should_match } => {
                out.write_string(field);
                out.write_generic(&Generic::List(values.clone()));
                out.write_optional_string(minimum_should_match_field.as_deref());
                match minimum_should_match_script {
                    Some(s) => {
                        out.write_bool(true);
                        s.write(out);
                    }
                    None => out.write_bool(false),
                }
                out.write_optional_string(minimum_should_match.as_deref());
            }
            Kind::DistanceFeature { field, origin, pivot } => {
                out.write_string(field);
                out.write_generic(origin);
                out.write_string(pivot);
            }
            Kind::SpanTerm { field, value } => {
                out.write_string(field);
                out.write_generic(value);
            }
            Kind::SpanNear { clauses, slop, in_order } => {
                write_queries(out, clauses);
                out.write_vint(*slop);
                out.write_bool(*in_order);
            }
            Kind::SpanGap { .. } => unreachable!("written above"),
            Kind::SpanOr { clauses } => write_queries(out, clauses),
            Kind::SpanFirst { inner, end } => {
                inner.write(out);
                out.write_int(*end);
            }
            Kind::SpanNot { include, exclude, pre, post } => {
                include.write(out);
                exclude.write(out);
                out.write_vint(*pre);
                out.write_vint(*post);
            }
            Kind::SpanContaining { big, little } | Kind::SpanWithin { big, little } => {
                big.write(out);
                little.write(out);
            }
            Kind::SpanMulti { inner } => inner.write(out),
            Kind::FieldMaskingSpan { inner, field } => {
                inner.write(out);
                out.write_string(field);
            }
            Kind::QueryString(q) => {
                out.write_string(&q.query);
                out.write_optional_string(q.default_field.as_deref());
                out.write_vint(q.fields.len() as i32);
                for (f, w) in &q.fields {
                    out.write_string(f);
                    out.write_float(*w);
                }
                out.write_enum(q.operator_and as usize);
                out.write_optional_string(q.analyzer.as_deref());
                out.write_optional_string(q.quote_analyzer.as_deref());
                out.write_optional_string(q.quote_field_suffix.as_deref());
                out.write_optional_bool(q.allow_leading_wildcard);
                out.write_optional_bool(q.analyze_wildcard);
                out.write_bool(q.enable_position_increments);
                q.fuzziness.write(out);
                out.write_vint(q.fuzzy_prefix_length);
                out.write_vint(q.fuzzy_max_expansions);
                out.write_optional_string(q.fuzzy_rewrite.as_deref());
                out.write_vint(q.phrase_slop);
                out.write_vint(q.r#type as i32);
                out.write_optional_float(q.tie_breaker);
                out.write_optional_string(q.rewrite.as_deref());
                out.write_optional_string(q.minimum_should_match.as_deref());
                out.write_optional_bool(q.lenient);
                out.write_optional_string(q.time_zone.as_deref());
                out.write_bool(q.escape);
                out.write_vint(q.max_determinized_states);
                out.write_bool(q.auto_generate_synonyms_phrase_query);
                out.write_bool(q.fuzzy_transpositions);
            }
            Kind::MatchPhrasePrefix { field, value, slop, max_expansions, analyzer, zero_terms_all } => {
                out.write_string(field);
                out.write_generic(value);
                out.write_vint(*slop);
                out.write_vint(*max_expansions);
                out.write_optional_string(analyzer.as_deref());
                out.write_vint(*zero_terms_all as i32);
            }
            Kind::MatchBoolPrefix(q) => {
                out.write_string(&q.field);
                out.write_generic(&q.value);
                out.write_optional_string(q.analyzer.as_deref());
                out.write_enum(q.operator_and as usize);
                out.write_optional_string(q.minimum_should_match.as_deref());
                write_optional_fuzziness(out, q.fuzziness.as_ref());
                out.write_vint(q.prefix_length);
                out.write_vint(q.max_expansions);
                out.write_bool(q.fuzzy_transpositions);
                out.write_optional_string(q.fuzzy_rewrite.as_deref());
            }
            Kind::MultiMatch(q) => {
                out.write_generic(&q.value);
                // writeMap: the size, then each key and value
                out.write_vint(q.fields.len() as i32);
                for (f, w) in &q.fields {
                    out.write_string(f);
                    out.write_float(*w);
                }
                out.write_vint(q.r#type as i32);
                out.write_enum(q.operator_and as usize);
                out.write_optional_string(q.analyzer.as_deref());
                out.write_vint(q.slop);
                write_optional_fuzziness(out, q.fuzziness.as_ref());
                out.write_vint(q.prefix_length);
                out.write_vint(q.max_expansions);
                out.write_optional_string(q.minimum_should_match.as_deref());
                out.write_optional_string(q.fuzzy_rewrite.as_deref());
                out.write_optional_float(q.tie_breaker);
                out.write_optional_bool(q.lenient);
                out.write_vint(q.zero_terms_all as i32);
                out.write_bool(q.auto_generate_synonyms_phrase_query);
                out.write_bool(q.fuzzy_transpositions);
            }
            Kind::SimpleQueryString(q) => {
                out.write_string(&q.query);
                out.write_int(q.fields.len() as i32);
                for (f, w) in &q.fields {
                    out.write_string(f);
                    out.write_float(*w);
                }
                out.write_int(q.flags);
                out.write_optional_string(q.analyzer.as_deref());
                out.write_enum(q.operator_and as usize);
                out.write_bool(q.lenient);
                out.write_bool(q.lenient_set);
                out.write_bool(q.analyze_wildcard);
                out.write_optional_string(q.minimum_should_match.as_deref());
                out.write_optional_string(q.quote_field_suffix.as_deref());
                out.write_bool(q.auto_generate_synonyms_phrase_query);
                out.write_vint(q.fuzzy_prefix_length);
                out.write_vint(q.fuzzy_max_expansions);
                out.write_bool(q.fuzzy_transpositions);
                out.write_vint(q.r#type as i32);
            }
            Kind::CombinedFields { value, fields, operator_and, minimum_should_match, zero_terms_all, auto_generate_synonyms_phrase_query } => {
                out.write_generic(value);
                out.write_vint(fields.len() as i32);
                for (f, w) in fields {
                    out.write_string(f);
                    out.write_float(*w);
                }
                out.write_enum(*operator_and as usize);
                out.write_optional_string(minimum_should_match.as_deref());
                out.write_vint(*zero_terms_all as i32);
                out.write_bool(*auto_generate_synonyms_phrase_query);
            }
            Kind::Fuzzy { field, value, fuzziness, prefix_length, max_expansions, transpositions, rewrite } => {
                out.write_string(field);
                out.write_generic(value);
                fuzziness.write(out);
                out.write_vint(*prefix_length);
                out.write_vint(*max_expansions);
                out.write_bool(*transpositions);
                out.write_optional_string(rewrite.as_deref());
            }
        }
    }

    /// readNamedWriteable(QueryBuilder.class)
    pub fn read(input: &mut StreamIn) -> Result<Builder, ReadError> {
        let name = input.read_string()?;
        if name == "span_gap" {
            let kind = Kind::SpanGap { field: input.read_string()?, width: input.read_int()? };
            return Ok(Builder { boost: 1.0, name: None, kind });
        }
        let boost = input.read_float()?;
        let query_name = input.read_optional_string()?;
        let kind = match name.as_str() {
            "match_all" => Kind::MatchAll,
            "match_none" => Kind::MatchNone { reason: input.read_optional_string()? },
            "term" => Kind::Term { field: input.read_string()?, value: input.read_generic()?, case_insensitive: input.read_bool()? },
            "terms" => {
                let field = input.read_string()?;
                if input.read_bool()? {
                    return Err(ReadError::Unsupported("terms lookup".into()));
                }
                let mut values = Vec::new();
                if input.read_bool()? {
                    let bytes = input.read_byte_array()?;
                    let mut list = StreamIn::new(&bytes);
                    match list.read_generic()? {
                        Generic::List(v) => values = v,
                        other => return Err(StreamError(format!("unexpected terms values {other:?}")).into()),
                    }
                }
                Kind::Terms { field, values }
            }
            "match" => Kind::Match {
                field: input.read_string()?,
                value: input.read_generic()?,
                operator_and: input.read_enum(2)? == 1,
                prefix_length: input.read_vint()?,
                max_expansions: input.read_vint()?,
                fuzzy_transpositions: input.read_bool()?,
                lenient: input.read_bool()?,
                zero_terms_all: input.read_enum(2)? == 1,
                analyzer: input.read_optional_string()?,
                minimum_should_match: input.read_optional_string()?,
                fuzzy_rewrite: input.read_optional_string()?,
                fuzziness: if input.read_bool()? { Some(Fuzziness::read(input)?) } else { None },
                auto_generate_synonyms_phrase_query: input.read_bool()?,
            },
            "match_phrase" => Kind::MatchPhrase {
                field: input.read_string()?,
                value: input.read_generic()?,
                slop: input.read_vint()?,
                zero_terms_all: input.read_enum(2)? == 1,
                analyzer: input.read_optional_string()?,
            },
            "bool" => {
                let mut lists = Vec::with_capacity(4);
                for _ in 0..4 {
                    let n = input.read_vint()?;
                    let mut clauses = Vec::new();
                    for _ in 0..n.max(0) {
                        clauses.push(Builder::read(input)?);
                    }
                    lists.push(clauses);
                }
                let filter = lists.pop().unwrap_or_default();
                let should = lists.pop().unwrap_or_default();
                let must_not = lists.pop().unwrap_or_default();
                let must = lists.pop().unwrap_or_default();
                Kind::Bool {
                    must,
                    must_not,
                    should,
                    filter,
                    adjust_pure_negative: input.read_bool()?,
                    minimum_should_match: input.read_optional_string()?,
                }
            }
            "range" => Kind::Range {
                field: input.read_string()?,
                from: input.read_generic()?,
                to: input.read_generic()?,
                include_lower: input.read_bool()?,
                include_upper: input.read_bool()?,
                time_zone: input.read_optional_string()?,
                format: input.read_optional_string()?,
                relation: input.read_optional_string()?,
            },
            "exists" => Kind::Exists { field: input.read_string()? },
            "more_like_this" => Kind::MoreLikeThis(Box::new(MoreLikeThis::read(input)?)),
            "intervals" => Kind::Intervals { field: input.read_string()?, rule: Box::new(IntervalsRule::read_named(input)?) },
            "parent_id" => Kind::ParentId {
                child_type: input.read_string()?,
                id: input.read_string()?,
                ignore_unmapped: input.read_bool()?,
            },
            "bitmap_terms" => Kind::BitmapTerms { field: input.read_string()?, value: input.read_string()? },
            "prefix" => Kind::Prefix {
                field: input.read_string()?,
                value: input.read_string()?,
                rewrite: input.read_optional_string()?,
                case_insensitive: input.read_bool()?,
            },
            "wildcard" => Kind::Wildcard {
                field: input.read_string()?,
                value: input.read_string()?,
                rewrite: input.read_optional_string()?,
                case_insensitive: input.read_bool()?,
                force_string_match: input.read_bool()?,
            },
            "regexp" => Kind::Regexp {
                field: input.read_string()?,
                value: input.read_string()?,
                flags: input.read_vint()?,
                max_determinized_states: input.read_vint()?,
                rewrite: input.read_optional_string()?,
                case_insensitive: input.read_bool()?,
            },
            "ids" => Kind::Ids { ids: input.read_string_collection()? },
            "constant_score" => Kind::ConstantScore { filter: Box::new(Builder::read(input)?) },
            "nested" => {
                let path = input.read_string()?;
                let score_mode = input.read_vint()?;
                let query = Box::new(Builder::read(input)?);
                if input.read_bool()? {
                    return Err(ReadError::Unsupported("nested (with inner_hits)".into()));
                }
                Kind::Nested { path, query, score_mode, ignore_unmapped: input.read_bool()? }
            }
            "dis_max" => {
                let n = input.read_vint()?;
                let mut queries = Vec::new();
                for _ in 0..n.max(0) {
                    queries.push(Builder::read(input)?);
                }
                Kind::DisMax { queries, tie_breaker: input.read_float()? }
            }
            "boosting" => Kind::Boosting {
                positive: Box::new(Builder::read(input)?),
                negative: Box::new(Builder::read(input)?),
                negative_boost: input.read_float()?,
            },
            "script" => Kind::Script(Box::new(ScriptState::read(input)?)),
            "function_score" => Kind::FunctionScore(Box::new(FunctionScoreState::read(input)?)),
            "script_score" => Kind::ScriptScore {
                query: Box::new(Builder::read(input)?),
                script: Box::new(ScriptState::read(input)?),
                min_score: input.read_optional_float()?,
            },
            "random_sampling" => Kind::RandomSampling { probability: input.read_double()?, seed: input.read_int()?, hash: input.read_int()? },
            "geo_bounding_box" => Kind::GeoBoundingBox {
                field: input.read_string()?,
                top_left: (input.read_double()?, input.read_double()?),
                bottom_right: (input.read_double()?, input.read_double()?),
                validation: input.read_vint()?,
                ignore_unmapped: input.read_bool()?,
            },
            "geo_shape" => {
                let field = input.read_string()?;
                if !input.read_bool()? {
                    return Err(ReadError::Unsupported("geo_shape (an indexed shape)".into()));
                }
                let shape = Box::new(read_geometry(input)?);
                let relation = input.read_vint()?;
                let ignore_unmapped = input.read_bool()?;
                let strategy = if input.read_bool()? { Some(input.read_vint()?) } else { None };
                Kind::GeoShape { field, shape, relation, ignore_unmapped, strategy }
            }
            "geo_distance" => Kind::GeoDistance {
                field: input.read_string()?,
                meters: input.read_double()?,
                validation: input.read_vint()?,
                center: (input.read_double()?, input.read_double()?),
                geo_distance: input.read_vint()?,
                ignore_unmapped: input.read_bool()?,
            },
            "rank_feature" => {
                let field = input.read_string()?;
                let function = match input.read_byte()? {
                    0 => RankFeatureFn::Log { scaling_factor: input.read_float()? },
                    1 => RankFeatureFn::Saturation { pivot: input.read_optional_float()? },
                    2 => RankFeatureFn::Sigmoid { pivot: input.read_float()?, exponent: input.read_float()? },
                    3 => RankFeatureFn::Linear,
                    b => return Err(ReadError::Unsupported(format!("rank_feature (score function id {b})"))),
                };
                Kind::RankFeature { field, function }
            }
            "terms_set" => {
                let field = input.read_string()?;
                let values = match input.read_generic()? {
                    Generic::List(v) | Generic::Array(v) => v,
                    _ => return Err(ReadError::Unsupported("terms_set values".into())),
                };
                let minimum_should_match_field = input.read_optional_string()?;
                let minimum_should_match_script = if input.read_bool()? { Some(Box::new(ScriptState::read(input)?)) } else { None };
                Kind::TermsSet { field, values, minimum_should_match_field, minimum_should_match_script, minimum_should_match: input.read_optional_string()? }
            }
            "distance_feature" => Kind::DistanceFeature { field: input.read_string()?, origin: input.read_generic()?, pivot: input.read_string()? },
            "span_term" => Kind::SpanTerm { field: input.read_string()?, value: input.read_generic()? },
            "span_near" => Kind::SpanNear { clauses: read_queries(input)?, slop: input.read_vint()?, in_order: input.read_bool()? },
            "span_or" => Kind::SpanOr { clauses: read_queries(input)? },
            "span_first" => Kind::SpanFirst { inner: Box::new(Builder::read(input)?), end: input.read_int()? },
            "span_not" => Kind::SpanNot {
                include: Box::new(Builder::read(input)?),
                exclude: Box::new(Builder::read(input)?),
                pre: input.read_vint()?,
                post: input.read_vint()?,
            },
            "span_containing" => Kind::SpanContaining { big: Box::new(Builder::read(input)?), little: Box::new(Builder::read(input)?) },
            "span_within" => Kind::SpanWithin { big: Box::new(Builder::read(input)?), little: Box::new(Builder::read(input)?) },
            "span_multi" => Kind::SpanMulti { inner: Box::new(Builder::read(input)?) },
            "span_field_masking" => Kind::FieldMaskingSpan { inner: Box::new(Builder::read(input)?), field: input.read_string()? },
            "query_string" => {
                let query = input.read_string()?;
                let default_field = input.read_optional_string()?;
                let n = input.read_vint()?;
                let mut fields = Vec::new();
                for _ in 0..n.max(0) {
                    let f = input.read_string()?;
                    fields.push((f, input.read_float()?));
                }
                Kind::QueryString(Box::new(QueryString {
                    query,
                    default_field,
                    fields,
                    operator_and: input.read_enum(2)? == 1,
                    analyzer: input.read_optional_string()?,
                    quote_analyzer: input.read_optional_string()?,
                    quote_field_suffix: input.read_optional_string()?,
                    allow_leading_wildcard: input.read_optional_bool()?,
                    analyze_wildcard: input.read_optional_bool()?,
                    enable_position_increments: input.read_bool()?,
                    fuzziness: Fuzziness::read(input)?,
                    fuzzy_prefix_length: input.read_vint()?,
                    fuzzy_max_expansions: input.read_vint()?,
                    fuzzy_rewrite: input.read_optional_string()?,
                    phrase_slop: input.read_vint()?,
                    r#type: input.read_enum(MULTI_MATCH_TYPES.len())?,
                    tie_breaker: input.read_optional_float()?,
                    rewrite: input.read_optional_string()?,
                    minimum_should_match: input.read_optional_string()?,
                    lenient: input.read_optional_bool()?,
                    time_zone: input.read_optional_string()?,
                    escape: input.read_bool()?,
                    max_determinized_states: input.read_vint()?,
                    auto_generate_synonyms_phrase_query: input.read_bool()?,
                    fuzzy_transpositions: input.read_bool()?,
                }))
            }
            "match_phrase_prefix" => Kind::MatchPhrasePrefix {
                field: input.read_string()?,
                value: input.read_generic()?,
                slop: input.read_vint()?,
                max_expansions: input.read_vint()?,
                analyzer: input.read_optional_string()?,
                zero_terms_all: input.read_enum(2)? == 1,
            },
            "match_bool_prefix" => Kind::MatchBoolPrefix(Box::new(MatchBoolPrefix {
                field: input.read_string()?,
                value: input.read_generic()?,
                analyzer: input.read_optional_string()?,
                operator_and: input.read_enum(2)? == 1,
                minimum_should_match: input.read_optional_string()?,
                fuzziness: read_optional_fuzziness(input)?,
                prefix_length: input.read_vint()?,
                max_expansions: input.read_vint()?,
                fuzzy_transpositions: input.read_bool()?,
                fuzzy_rewrite: input.read_optional_string()?,
            })),
            "multi_match" => {
                let value = input.read_generic()?;
                // into a TreeMap
                let mut fields = std::collections::BTreeMap::new();
                for _ in 0..input.read_vint()?.max(0) {
                    let f = input.read_string()?;
                    fields.insert(f, input.read_float()?);
                }
                Kind::MultiMatch(Box::new(MultiMatch {
                    value,
                    fields: fields.into_iter().collect(),
                    r#type: input.read_enum(MULTI_MATCH_TYPES.len())?,
                    operator_and: input.read_enum(2)? == 1,
                    analyzer: input.read_optional_string()?,
                    slop: input.read_vint()?,
                    fuzziness: read_optional_fuzziness(input)?,
                    prefix_length: input.read_vint()?,
                    max_expansions: input.read_vint()?,
                    minimum_should_match: input.read_optional_string()?,
                    fuzzy_rewrite: input.read_optional_string()?,
                    tie_breaker: input.read_optional_float()?,
                    lenient: input.read_optional_bool()?,
                    zero_terms_all: input.read_enum(2)? == 1,
                    auto_generate_synonyms_phrase_query: input.read_bool()?,
                    fuzzy_transpositions: input.read_bool()?,
                }))
            }
            "simple_query_string" => {
                let query = input.read_string()?;
                let mut fields: Vec<(String, f32)> = Vec::new();
                for _ in 0..input.read_int()?.max(0) {
                    let f = input.read_string()?;
                    let w = input.read_float()?;
                    match fields.iter_mut().find(|(n, _)| *n == f) {
                        Some(e) => e.1 = w,
                        None => fields.push((f, w)),
                    }
                }
                Kind::SimpleQueryString(Box::new(SimpleQueryString {
                    query,
                    fields: hash_map_put_all(fields),
                    flags: input.read_int()?,
                    analyzer: input.read_optional_string()?,
                    operator_and: input.read_enum(2)? == 1,
                    lenient: input.read_bool()?,
                    lenient_set: input.read_bool()?,
                    analyze_wildcard: input.read_bool()?,
                    minimum_should_match: input.read_optional_string()?,
                    quote_field_suffix: input.read_optional_string()?,
                    auto_generate_synonyms_phrase_query: input.read_bool()?,
                    fuzzy_prefix_length: input.read_vint()?,
                    fuzzy_max_expansions: input.read_vint()?,
                    fuzzy_transpositions: input.read_bool()?,
                    r#type: input.read_enum(MULTI_MATCH_TYPES.len())?,
                }))
            }
            "combined_fields" => {
                let value = input.read_generic()?;
                let mut fields = std::collections::BTreeMap::new();
                for _ in 0..input.read_vint()?.max(0) {
                    let f = input.read_string()?;
                    fields.insert(f, input.read_float()?);
                }
                Kind::CombinedFields {
                    value,
                    fields: fields.into_iter().collect(),
                    operator_and: input.read_enum(2)? == 1,
                    minimum_should_match: input.read_optional_string()?,
                    zero_terms_all: input.read_enum(2)? == 1,
                    auto_generate_synonyms_phrase_query: input.read_bool()?,
                }
            }
            "fuzzy" => Kind::Fuzzy {
                field: input.read_string()?,
                value: input.read_generic()?,
                fuzziness: Fuzziness::read(input)?,
                prefix_length: input.read_vint()?,
                max_expansions: input.read_vint()?,
                transpositions: input.read_bool()?,
                rewrite: input.read_optional_string()?,
            },
            other => return Err(ReadError::Unsupported(other.to_string())),
        };
        Ok(Builder { boost, name: query_name, kind })
    }

    /// Rewriteable.rewriteAndFetch's fetches: each Fetch builder, in the
    /// order the rewrite reaches them, replaced by the builder `fetch`
    /// gives for it (keeping its boost and name, as
    /// AbstractQueryBuilder.rewrite keeps them)
    pub fn fetch<E>(self, fetch: &mut dyn FnMut(&Fetch) -> Result<Kind, E>) -> Result<Builder, E> {
        let mut b = self;
        if let Kind::Fetch(f) = &b.kind {
            b.kind = fetch(f)?;
            if let Kind::Fetch(_) = b.kind {
                unreachable!("a fetch gives the fetched builder");
            }
            return Ok(b);
        }
        let mut children: Vec<&mut Builder> = match &mut b.kind {
            Kind::Bool { must, must_not, should, filter, .. } => {
                must.iter_mut().chain(must_not.iter_mut()).chain(should.iter_mut()).chain(filter.iter_mut()).collect()
            }
            Kind::ConstantScore { filter: q } | Kind::Nested { query: q, .. } | Kind::ScriptScore { query: q, .. } => vec![&mut **q],
            Kind::DisMax { queries: qs, .. } | Kind::SpanNear { clauses: qs, .. } | Kind::SpanOr { clauses: qs } => qs.iter_mut().collect(),
            Kind::Boosting { positive: x, negative: y, .. }
            | Kind::SpanNot { include: x, exclude: y, .. }
            | Kind::SpanContaining { big: x, little: y }
            | Kind::SpanWithin { big: x, little: y } => vec![&mut **x, &mut **y],
            Kind::SpanFirst { inner, .. } | Kind::SpanMulti { inner } | Kind::FieldMaskingSpan { inner, .. } => vec![&mut **inner],
            Kind::FunctionScore(fs) => {
                let fs = &mut **fs;
                std::iter::once(&mut fs.query).chain(fs.functions.iter_mut().map(|f| &mut f.filter)).collect()
            }
            _ => Vec::new(),
        };
        for c in children.iter_mut() {
            let taken = std::mem::replace(&mut **c, Builder { boost: 1.0, name: None, kind: Kind::MatchAll });
            **c = taken.fetch(fetch)?;
        }
        Ok(b)
    }

    /// Whether toQuery reads other documents: a more_like_this query of
    /// like or unlike items (their term vectors)
    pub fn reads_documents(&self) -> bool {
        match &self.kind {
            Kind::MoreLikeThis(m) => !m.like_items.is_empty() || !m.unlike_items.is_empty(),
            _ => self.children().iter().any(|c| c.reads_documents()),
        }
    }

    /// The builders this one holds, in toQuery's order.
    fn children(&self) -> Vec<&Builder> {
        match &self.kind {
            Kind::Bool { must, must_not, should, filter, .. } => must.iter().chain(must_not).chain(should).chain(filter).collect(),
            Kind::ConstantScore { filter: q } | Kind::Nested { query: q, .. } => vec![q],
            Kind::DisMax { queries: qs, .. } | Kind::SpanNear { clauses: qs, .. } | Kind::SpanOr { clauses: qs } => qs.iter().collect(),
            Kind::Boosting { positive: a, negative: b, .. }
            | Kind::SpanNot { include: a, exclude: b, .. }
            | Kind::SpanContaining { big: a, little: b }
            | Kind::SpanWithin { big: a, little: b } => vec![a, b],
            Kind::SpanFirst { inner, .. } | Kind::SpanMulti { inner } | Kind::FieldMaskingSpan { inner, .. } => vec![inner],
            // doToQuery: the functions' filters, then the query
            Kind::FunctionScore(fs) => fs.functions.iter().map(|f| &f.filter).chain(std::iter::once(&fs.query)).collect(),
            Kind::ScriptScore { query, .. } => vec![query],
            _ => Vec::new(),
        }
    }

    /// toQuery in a context that rewrites to named queries (the
    /// percolator's): a named query becomes a NamedMatches.NamedQuery,
    /// which a span query's cast of its span clause to SpanQuery fails on
    /// (span_near returns a lone clause uncast).
    pub fn named_span_clause(&self) -> bool {
        let cast: Vec<&Builder> = match &self.kind {
            Kind::SpanNear { clauses, .. } if clauses.len() == 1 => Vec::new(),
            Kind::SpanMulti { .. } => Vec::new(),
            Kind::SpanNear { .. }
            | Kind::SpanOr { .. }
            | Kind::SpanNot { .. }
            | Kind::SpanContaining { .. }
            | Kind::SpanWithin { .. }
            | Kind::SpanFirst { .. }
            | Kind::FieldMaskingSpan { .. } => self.children(),
            _ => Vec::new(),
        };
        cast.iter().any(|c| c.name.is_some()) || self.children().iter().any(|c| c.named_span_clause())
    }

    // -----------------------------------------------------------------------
    // toXContent

    fn boost_and_name(&self, o: &mut Map<String, Value>) {
        o.insert("boost".into(), float_json(self.boost));
        if let Some(n) = &self.name {
            o.insert("_name".into(), json!(n));
        }
    }

    pub fn to_json(&self) -> Value {
        let name = self.writeable_name();
        let mut o = Map::new();
        match &self.kind {
            Kind::Fetch(f) => match &**f {
                Fetch::TermsLookup { field, lookup } => {
                    o.insert(field.clone(), lookup.clone());
                    self.boost_and_name(&mut o);
                }
                Fetch::IndexedShape { body, .. } => return serde_json::json!({ name: body }),
            },
            Kind::MatchAll | Kind::MatchNone { .. } => self.boost_and_name(&mut o),
            Kind::Term { field, value, case_insensitive } => {
                let mut f = Map::new();
                f.insert("value".into(), generic_json(value));
                if *case_insensitive {
                    f.insert("case_insensitive".into(), json!(true));
                }
                self.boost_and_name(&mut f);
                o.insert(field.clone(), Value::Object(f));
            }
            Kind::Terms { field, values } => {
                o.insert(field.clone(), Value::Array(values.iter().map(generic_json).collect()));
                self.boost_and_name(&mut o);
            }
            Kind::Match {
                field,
                value,
                operator_and,
                prefix_length,
                max_expansions,
                fuzzy_transpositions,
                lenient,
                zero_terms_all,
                analyzer,
                minimum_should_match,
                fuzzy_rewrite,
                fuzziness,
                auto_generate_synonyms_phrase_query,
            } => {
                let mut f = Map::new();
                f.insert("query".into(), generic_json(value));
                if *operator_and {
                    f.insert("operator".into(), json!("AND"));
                }
                if let Some(a) = analyzer {
                    f.insert("analyzer".into(), json!(a));
                }
                if let Some(fz) = fuzziness {
                    f.insert("fuzziness".into(), json!(fz.as_string()));
                }
                if *prefix_length != 0 {
                    f.insert("prefix_length".into(), json!(prefix_length));
                }
                if *max_expansions != DEFAULT_MAX_EXPANSIONS {
                    f.insert("max_expansions".into(), json!(max_expansions));
                }
                if let Some(m) = minimum_should_match {
                    f.insert("minimum_should_match".into(), json!(m));
                }
                if let Some(r) = fuzzy_rewrite {
                    f.insert("fuzzy_rewrite".into(), json!(r));
                }
                if !fuzzy_transpositions {
                    f.insert("fuzzy_transpositions".into(), json!(false));
                }
                if *lenient {
                    f.insert("lenient".into(), json!(true));
                }
                if *zero_terms_all {
                    f.insert("zero_terms_query".into(), json!("ALL"));
                }
                if !auto_generate_synonyms_phrase_query {
                    f.insert("auto_generate_synonyms_phrase_query".into(), json!(false));
                }
                self.boost_and_name(&mut f);
                o.insert(field.clone(), Value::Object(f));
            }
            Kind::MatchPhrase { field, value, slop, zero_terms_all, analyzer } => {
                let mut f = Map::new();
                f.insert("query".into(), generic_json(value));
                if let Some(a) = analyzer {
                    f.insert("analyzer".into(), json!(a));
                }
                if *slop != 0 {
                    f.insert("slop".into(), json!(slop));
                }
                if *zero_terms_all {
                    f.insert("zero_terms_query".into(), json!("ALL"));
                }
                self.boost_and_name(&mut f);
                o.insert(field.clone(), Value::Object(f));
            }
            Kind::Bool { must, must_not, should, filter, adjust_pure_negative, minimum_should_match } => {
                for (key, clauses) in [("must", must), ("filter", filter), ("must_not", must_not), ("should", should)] {
                    if !clauses.is_empty() {
                        o.insert(key.into(), Value::Array(clauses.iter().map(Builder::to_json).collect()));
                    }
                }
                if !adjust_pure_negative {
                    o.insert("adjust_pure_negative".into(), json!(false));
                }
                if let Some(m) = minimum_should_match {
                    o.insert("minimum_should_match".into(), json!(m));
                }
                self.boost_and_name(&mut o);
            }
            Kind::Range { field, from, to, include_lower, include_upper, time_zone, format, relation } => {
                let mut f = Map::new();
                if *from != Generic::Null {
                    f.insert(if *include_lower { "gte" } else { "gt" }.into(), generic_json(from));
                }
                if *to != Generic::Null {
                    f.insert(if *include_upper { "lte" } else { "lt" }.into(), generic_json(to));
                }
                if let Some(z) = time_zone {
                    f.insert("time_zone".into(), json!(z));
                }
                if let Some(fm) = format.as_ref().filter(|f| !f.trim().is_empty()) {
                    f.insert("format".into(), json!(fm));
                }
                if let Some(r) = relation {
                    f.insert("relation".into(), json!(r));
                }
                self.boost_and_name(&mut f);
                o.insert(field.clone(), Value::Object(f));
            }
            Kind::Exists { field } => {
                o.insert("field".into(), json!(field));
                self.boost_and_name(&mut o);
            }
            Kind::MoreLikeThis(m) => {
                m.to_json(&mut o);
                self.boost_and_name(&mut o);
            }
            Kind::Intervals { field, rule } => {
                let mut f = match rule.to_json() {
                    Value::Object(m) => m,
                    _ => Map::new(),
                };
                self.boost_and_name(&mut f);
                o.insert(field.clone(), Value::Object(f));
            }
            Kind::ParentId { child_type, id, ignore_unmapped } => {
                o.insert("type".into(), json!(child_type));
                o.insert("id".into(), json!(id));
                if *ignore_unmapped {
                    o.insert("ignore_unmapped".into(), json!(true));
                }
                self.boost_and_name(&mut o);
            }
            Kind::BitmapTerms { field, value } => {
                o.insert("field".into(), json!(field));
                o.insert("value".into(), json!(value));
                self.boost_and_name(&mut o);
            }
            Kind::Prefix { field, value, rewrite, case_insensitive } | Kind::Wildcard { field, value, rewrite, case_insensitive, .. } => {
                let mut f = Map::new();
                f.insert(if name == "prefix" { "value" } else { "wildcard" }.into(), json!(value));
                if let Some(r) = rewrite {
                    f.insert("rewrite".into(), json!(r));
                }
                if *case_insensitive {
                    f.insert("case_insensitive".into(), json!(true));
                }
                self.boost_and_name(&mut f);
                o.insert(field.clone(), Value::Object(f));
            }
            Kind::Regexp { field, value, flags, max_determinized_states, rewrite, case_insensitive } => {
                let mut f = Map::new();
                f.insert("value".into(), json!(value));
                f.insert("flags_value".into(), json!(flags));
                if *case_insensitive {
                    f.insert("case_insensitive".into(), json!(true));
                }
                f.insert("max_determinized_states".into(), json!(max_determinized_states));
                if let Some(r) = rewrite {
                    f.insert("rewrite".into(), json!(r));
                }
                self.boost_and_name(&mut f);
                o.insert(field.clone(), Value::Object(f));
            }
            Kind::Ids { ids } => {
                o.insert("values".into(), json!(ids));
                self.boost_and_name(&mut o);
            }
            Kind::ConstantScore { filter } => {
                o.insert("filter".into(), filter.to_json());
                self.boost_and_name(&mut o);
            }
            Kind::Nested { path, query, score_mode, ignore_unmapped } => {
                o.insert("query".into(), query.to_json());
                o.insert("path".into(), json!(path));
                o.insert("ignore_unmapped".into(), json!(ignore_unmapped));
                let mode = NESTED_SCORE_MODES.get(*score_mode as usize).copied().unwrap_or("avg");
                o.insert("score_mode".into(), json!(mode));
                self.boost_and_name(&mut o);
            }
            Kind::DisMax { queries, tie_breaker } => {
                o.insert("tie_breaker".into(), float_json(*tie_breaker));
                o.insert("queries".into(), Value::Array(queries.iter().map(Builder::to_json).collect()));
                self.boost_and_name(&mut o);
            }
            Kind::Boosting { positive, negative, negative_boost } => {
                o.insert("positive".into(), positive.to_json());
                o.insert("negative".into(), negative.to_json());
                o.insert("negative_boost".into(), float_json(*negative_boost));
                self.boost_and_name(&mut o);
            }
            Kind::Script(script) => {
                o.insert("script".into(), script.to_json());
                self.boost_and_name(&mut o);
            }
            Kind::FunctionScore(fs) => {
                fs.to_json(&mut o);
                self.boost_and_name(&mut o);
            }
            Kind::ScriptScore { query, script, min_score } => {
                o.insert("query".into(), query.to_json());
                o.insert("script".into(), script.to_json());
                if let Some(m) = min_score {
                    o.insert("min_score".into(), float_json(*m));
                }
                self.boost_and_name(&mut o);
            }
            Kind::GeoBoundingBox { field, top_left, bottom_right, validation, ignore_unmapped } => {
                o.insert(
                    field.clone(),
                    json!({"top_left": {"lat": top_left.0, "lon": top_left.1}, "bottom_right": {"lat": bottom_right.0, "lon": bottom_right.1}}),
                );
                o.insert("validation_method".into(), json!(VALIDATION_METHODS[*validation as usize]));
                o.insert("ignore_unmapped".into(), json!(ignore_unmapped));
                self.boost_and_name(&mut o);
            }
            Kind::GeoShape { field, shape, relation, ignore_unmapped, strategy } => {
                let mut f = Map::new();
                f.insert("shape".into(), geometry_json(shape));
                f.insert("relation".into(), json!(SHAPE_RELATIONS[*relation as usize]));
                if let Some(s) = strategy {
                    f.insert("strategy".into(), json!(SPATIAL_STRATEGIES[*s as usize]));
                }
                o.insert(field.clone(), Value::Object(f));
                o.insert("ignore_unmapped".into(), json!(ignore_unmapped));
                self.boost_and_name(&mut o);
            }
            Kind::GeoDistance { field, meters, validation, center, geo_distance, ignore_unmapped } => {
                o.insert(field.clone(), json!({"lat": center.0, "lon": center.1}));
                o.insert("distance".into(), json!(meters));
                o.insert("distance_type".into(), json!(GEO_DISTANCES[*geo_distance as usize]));
                o.insert("validation_method".into(), json!(VALIDATION_METHODS[*validation as usize]));
                o.insert("ignore_unmapped".into(), json!(ignore_unmapped));
                self.boost_and_name(&mut o);
            }
            Kind::RandomSampling { probability, seed, hash } => {
                o.insert("query".into(), json!(probability));
                o.insert("seed".into(), json!(seed));
                o.insert("hash".into(), json!(hash));
            }
            Kind::RankFeature { field, function } => {
                o.insert("field".into(), json!(field));
                let (k, v) = match function {
                    RankFeatureFn::Log { scaling_factor } => ("log", json!({"scaling_factor": float_json(*scaling_factor)})),
                    RankFeatureFn::Saturation { pivot: Some(p) } => ("saturation", json!({"pivot": float_json(*p)})),
                    RankFeatureFn::Saturation { pivot: None } => ("saturation", json!({})),
                    RankFeatureFn::Sigmoid { pivot, exponent } => ("sigmoid", json!({"pivot": float_json(*pivot), "exponent": float_json(*exponent)})),
                    RankFeatureFn::Linear => ("linear", json!({})),
                };
                o.insert(k.into(), v);
                self.boost_and_name(&mut o);
            }
            Kind::TermsSet { field, values, minimum_should_match_field, minimum_should_match_script, minimum_should_match } => {
                let mut f = Map::new();
                f.insert("terms".into(), Value::Array(values.iter().map(generic_json).collect()));
                if let Some(m) = minimum_should_match_field {
                    f.insert("minimum_should_match_field".into(), json!(m));
                }
                if let Some(s) = minimum_should_match_script {
                    f.insert("minimum_should_match_script".into(), s.to_json());
                }
                if let Some(m) = minimum_should_match {
                    f.insert("minimum_should_match".into(), json!(m));
                }
                self.boost_and_name(&mut f);
                o.insert(field.clone(), Value::Object(f));
            }
            Kind::DistanceFeature { field, origin, pivot } => {
                o.insert("field".into(), json!(field));
                o.insert("origin".into(), generic_json(origin));
                o.insert("pivot".into(), json!(pivot));
                self.boost_and_name(&mut o);
            }
            Kind::SpanTerm { field, value } => {
                let mut f = Map::new();
                f.insert("value".into(), generic_json(value));
                self.boost_and_name(&mut f);
                o.insert(field.clone(), Value::Object(f));
            }
            Kind::SpanNear { clauses, slop, in_order } => {
                o.insert("clauses".into(), Value::Array(clauses.iter().map(Builder::to_json).collect()));
                o.insert("slop".into(), json!(slop));
                o.insert("in_order".into(), json!(in_order));
                self.boost_and_name(&mut o);
            }
            Kind::SpanGap { field, width } => {
                o.insert(field.clone(), json!(width));
            }
            Kind::SpanOr { clauses } => {
                o.insert("clauses".into(), Value::Array(clauses.iter().map(Builder::to_json).collect()));
                self.boost_and_name(&mut o);
            }
            Kind::SpanFirst { inner, end } => {
                o.insert("match".into(), inner.to_json());
                o.insert("end".into(), json!(end));
                self.boost_and_name(&mut o);
            }
            Kind::SpanNot { include, exclude, pre, post } => {
                o.insert("include".into(), include.to_json());
                o.insert("exclude".into(), exclude.to_json());
                if *pre != 0 {
                    o.insert("pre".into(), json!(pre));
                }
                if *post != 0 {
                    o.insert("post".into(), json!(post));
                }
                self.boost_and_name(&mut o);
            }
            Kind::SpanContaining { big, little } | Kind::SpanWithin { big, little } => {
                o.insert("big".into(), big.to_json());
                o.insert("little".into(), little.to_json());
                self.boost_and_name(&mut o);
            }
            Kind::SpanMulti { inner } => {
                o.insert("match".into(), inner.to_json());
                self.boost_and_name(&mut o);
            }
            Kind::FieldMaskingSpan { inner, field } => {
                o.insert("query".into(), inner.to_json());
                o.insert("field".into(), json!(field));
                self.boost_and_name(&mut o);
            }
            Kind::QueryString(q) => query_string_json(q, &mut o, self),
            Kind::MatchPhrasePrefix { field, value, slop, max_expansions, analyzer, zero_terms_all } => {
                let mut f = Map::new();
                f.insert("query".into(), generic_json(value));
                if let Some(a) = analyzer {
                    f.insert("analyzer".into(), json!(a));
                }
                if *slop != 0 {
                    f.insert("slop".into(), json!(slop));
                }
                if *max_expansions != DEFAULT_MAX_EXPANSIONS {
                    f.insert("max_expansions".into(), json!(max_expansions));
                }
                if *zero_terms_all {
                    f.insert("zero_terms_query".into(), json!("ALL"));
                }
                self.boost_and_name(&mut f);
                o.insert(field.clone(), Value::Object(f));
            }
            Kind::MatchBoolPrefix(q) => {
                let mut f = Map::new();
                f.insert("query".into(), generic_json(&q.value));
                if let Some(a) = &q.analyzer {
                    f.insert("analyzer".into(), json!(a));
                }
                if q.operator_and {
                    f.insert("operator".into(), json!("AND"));
                }
                if let Some(m) = &q.minimum_should_match {
                    f.insert("minimum_should_match".into(), json!(m));
                }
                if let Some(fz) = &q.fuzziness {
                    f.insert("fuzziness".into(), json!(fz.as_string()));
                }
                if q.prefix_length != 0 {
                    f.insert("prefix_length".into(), json!(q.prefix_length));
                }
                if q.max_expansions != DEFAULT_MAX_EXPANSIONS {
                    f.insert("max_expansions".into(), json!(q.max_expansions));
                }
                if !q.fuzzy_transpositions {
                    f.insert("fuzzy_transpositions".into(), json!(false));
                }
                if let Some(r) = &q.fuzzy_rewrite {
                    f.insert("fuzzy_rewrite".into(), json!(r));
                }
                self.boost_and_name(&mut f);
                o.insert(q.field.clone(), Value::Object(f));
            }
            Kind::MultiMatch(q) => {
                o.insert("query".into(), generic_json(&q.value));
                o.insert("fields".into(), weighted_fields_json(&q.fields));
                if q.r#type != 0 {
                    o.insert("type".into(), json!(MULTI_MATCH_TYPES[q.r#type]));
                }
                if q.operator_and {
                    o.insert("operator".into(), json!("AND"));
                }
                if let Some(a) = &q.analyzer {
                    o.insert("analyzer".into(), json!(a));
                }
                if q.slop != 0 {
                    o.insert("slop".into(), json!(q.slop));
                }
                if let Some(fz) = &q.fuzziness {
                    o.insert("fuzziness".into(), json!(fz.as_string()));
                }
                if q.prefix_length != 0 {
                    o.insert("prefix_length".into(), json!(q.prefix_length));
                }
                if q.max_expansions != DEFAULT_MAX_EXPANSIONS {
                    o.insert("max_expansions".into(), json!(q.max_expansions));
                }
                if let Some(m) = &q.minimum_should_match {
                    o.insert("minimum_should_match".into(), json!(m));
                }
                if let Some(r) = &q.fuzzy_rewrite {
                    o.insert("fuzzy_rewrite".into(), json!(r));
                }
                if let Some(t) = q.tie_breaker {
                    o.insert("tie_breaker".into(), float_json(t));
                }
                if let Some(l) = q.lenient {
                    o.insert("lenient".into(), json!(l));
                }
                if q.zero_terms_all {
                    o.insert("zero_terms_query".into(), json!("ALL"));
                }
                if !q.auto_generate_synonyms_phrase_query {
                    o.insert("auto_generate_synonyms_phrase_query".into(), json!(false));
                }
                if !q.fuzzy_transpositions {
                    o.insert("fuzzy_transpositions".into(), json!(false));
                }
                self.boost_and_name(&mut o);
            }
            Kind::SimpleQueryString(q) => {
                o.insert("query".into(), json!(q.query));
                if !q.fields.is_empty() {
                    o.insert("fields".into(), weighted_fields_json(&q.fields));
                }
                if let Some(a) = &q.analyzer {
                    o.insert("analyzer".into(), json!(a));
                }
                if q.flags != -1 {
                    o.insert("flags".into(), json!(q.flags));
                }
                if q.operator_and {
                    o.insert("default_operator".into(), json!("and"));
                }
                if q.lenient_set {
                    o.insert("lenient".into(), json!(q.lenient));
                }
                if q.analyze_wildcard {
                    o.insert("analyze_wildcard".into(), json!(true));
                }
                if let Some(s) = &q.quote_field_suffix {
                    o.insert("quote_field_suffix".into(), json!(s));
                }
                if let Some(m) = &q.minimum_should_match {
                    o.insert("minimum_should_match".into(), json!(m));
                }
                if !q.auto_generate_synonyms_phrase_query {
                    o.insert("auto_generate_synonyms_phrase_query".into(), json!(false));
                }
                if q.fuzzy_prefix_length != 0 {
                    o.insert("fuzzy_prefix_length".into(), json!(q.fuzzy_prefix_length));
                }
                if q.fuzzy_max_expansions != DEFAULT_MAX_EXPANSIONS {
                    o.insert("fuzzy_max_expansions".into(), json!(q.fuzzy_max_expansions));
                }
                if !q.fuzzy_transpositions {
                    o.insert("fuzzy_transpositions".into(), json!(false));
                }
                if q.r#type != 1 {
                    o.insert("type".into(), json!(MULTI_MATCH_TYPES[q.r#type]));
                }
                self.boost_and_name(&mut o);
            }
            Kind::CombinedFields { value, fields, operator_and, minimum_should_match, zero_terms_all, auto_generate_synonyms_phrase_query } => {
                o.insert("query".into(), generic_json(value));
                o.insert("fields".into(), weighted_fields_json(fields));
                if *operator_and {
                    o.insert("operator".into(), json!("AND"));
                }
                if let Some(m) = minimum_should_match {
                    o.insert("minimum_should_match".into(), json!(m));
                }
                if *zero_terms_all {
                    o.insert("zero_terms_query".into(), json!("ALL"));
                }
                if !auto_generate_synonyms_phrase_query {
                    o.insert("auto_generate_synonyms_phrase_query".into(), json!(false));
                }
                self.boost_and_name(&mut o);
            }
            Kind::Fuzzy { field, value, fuzziness, prefix_length, max_expansions, transpositions, rewrite } => {
                // (printBoostAndQueryName: the boost always)
                let mut f = Map::new();
                f.insert("value".into(), generic_json(value));
                f.insert("fuzziness".into(), json!(fuzziness.as_string()));
                f.insert("prefix_length".into(), json!(prefix_length));
                f.insert("max_expansions".into(), json!(max_expansions));
                f.insert("transpositions".into(), json!(transpositions));
                if let Some(r) = rewrite {
                    f.insert("rewrite".into(), json!(r));
                }
                self.boost_and_name(&mut f);
                o.insert(field.clone(), Value::Object(f));
            }
        }
        json!({ name: Value::Object(o) })
    }
}

fn query_string_json(q: &QueryString, o: &mut Map<String, Value>, b: &Builder) {
    o.insert("query".into(), json!(q.query));
    if let Some(d) = &q.default_field {
        o.insert("default_field".into(), json!(d));
    }
    o.insert("fields".into(), Value::Array(q.fields.iter().map(|(f, w)| json!(format!("{f}^{}", java_float(*w)))).collect()));
    if q.r#type != 0 {
        o.insert("type".into(), json!(MULTI_MATCH_TYPES[q.r#type]));
    }
    if let Some(t) = q.tie_breaker {
        o.insert("tie_breaker".into(), float_json(t));
    }
    if q.operator_and {
        o.insert("default_operator".into(), json!("and"));
    }
    if let Some(a) = &q.analyzer {
        o.insert("analyzer".into(), json!(a));
    }
    if let Some(a) = &q.quote_analyzer {
        o.insert("quote_analyzer".into(), json!(a));
    }
    if q.max_determinized_states != DEFAULT_MAX_DETERMINIZED_STATES {
        o.insert("max_determinized_states".into(), json!(q.max_determinized_states));
    }
    if let Some(v) = q.allow_leading_wildcard {
        o.insert("allow_leading_wildcard".into(), json!(v));
    }
    if !q.enable_position_increments {
        o.insert("enable_position_increments".into(), json!(false));
    }
    if q.fuzziness != Fuzziness::auto() {
        o.insert("fuzziness".into(), json!(q.fuzziness.as_string()));
    }
    if q.fuzzy_prefix_length != 0 {
        o.insert("fuzzy_prefix_length".into(), json!(q.fuzzy_prefix_length));
    }
    if q.fuzzy_max_expansions != DEFAULT_MAX_EXPANSIONS {
        o.insert("fuzzy_max_expansions".into(), json!(q.fuzzy_max_expansions));
    }
    if let Some(r) = &q.fuzzy_rewrite {
        o.insert("fuzzy_rewrite".into(), json!(r));
    }
    if q.phrase_slop != 0 {
        o.insert("phrase_slop".into(), json!(q.phrase_slop));
    }
    if let Some(v) = q.analyze_wildcard {
        o.insert("analyze_wildcard".into(), json!(v));
    }
    if let Some(r) = &q.rewrite {
        o.insert("rewrite".into(), json!(r));
    }
    if let Some(m) = &q.minimum_should_match {
        o.insert("minimum_should_match".into(), json!(m));
    }
    if let Some(s) = &q.quote_field_suffix {
        o.insert("quote_field_suffix".into(), json!(s));
    }
    if let Some(v) = q.lenient {
        o.insert("lenient".into(), json!(v));
    }
    if let Some(z) = &q.time_zone {
        o.insert("time_zone".into(), json!(z));
    }
    if q.escape {
        o.insert("escape".into(), json!(true));
    }
    if !q.auto_generate_synonyms_phrase_query {
        o.insert("auto_generate_synonyms_phrase_query".into(), json!(false));
    }
    if !q.fuzzy_transpositions {
        o.insert("fuzzy_transpositions".into(), json!(false));
    }
    b.boost_and_name(o);
}

/// Why stored bytes could not be read
#[derive(Debug, Clone, PartialEq)]
pub enum ReadError {
    Stream(StreamError),
    /// a builder outside the ported set
    Unsupported(String),
}

impl From<StreamError> for ReadError {
    fn from(e: StreamError) -> ReadError {
        ReadError::Stream(e)
    }
}

/// The reader of the query builders es-transport does not model, as the
/// node registers it (es_transport::search::register_foreign_queries): the
/// builder read whole, given as its toXContent. The builders here read the
/// stream forms of this node's transport version (a wildcard query's
/// forceStringMatch among them), so a peer of another version is refused.
pub fn read_foreign(
    input: &mut StreamIn<'_>,
    version: es_transport::version::TransportVersion,
) -> Result<Value, es_transport::search::WireError> {
    use es_transport::search::WireError;
    if version != es_transport::version::TransportVersion::current() {
        let name = input.clone().read_string()?;
        return Err(WireError::NotSupported(format!("the [{name}] query from a node of transport version [{}]", version.id())));
    }
    match Builder::read(input) {
        Ok(b) => Ok(b.to_json()),
        Err(ReadError::Stream(e)) => Err(WireError::Stream(e)),
        Err(ReadError::Unsupported(name)) => Err(WireError::NotSupported(format!("the [{name}] query"))),
    }
}

// ---------------------------------------------------------------------------
// Rewriteable.rewrite with a QueryRewriteContext that has no shard

fn match_none_of(query: &str) -> Builder {
    Builder {
        boost: 1.0,
        name: None,
        kind: Kind::MatchNone { reason: Some(format!("The \"{query}\" query was rewritten to a \"match_none\" query.")) },
    }
}

/// AbstractQueryBuilder.rewrite: doRewrite, a rewritten builder inheriting
/// the name and boost it lacks; Rewriteable.rewrite repeats it until it
/// changes nothing
pub fn rewrite(b: Builder) -> Builder {
    let mut current = b;
    loop {
        let (next, changed) = rewrite_once(&current);
        if !changed {
            return current;
        }
        current = next;
    }
}

fn rewrite_once(b: &Builder) -> (Builder, bool) {
    let Some(mut rewritten) = do_rewrite(b) else {
        return (b.clone(), false);
    };
    if b.name.is_some() && rewritten.name.is_none() {
        rewritten.name = b.name.clone();
    }
    if b.boost != 1.0 && rewritten.boost == 1.0 {
        rewritten.boost = b.boost;
    }
    (rewritten, true)
}

/// a clause's rewrite: the builder and whether it changed
fn rewrite_clause(c: &Builder) -> (Builder, bool) {
    rewrite_once(c)
}

/// doRewrite; None where it returns `this`
fn do_rewrite(b: &Builder) -> Option<Builder> {
    match &b.kind {
        Kind::Terms { values, .. } if values.is_empty() => Some(match_none_of("terms")),
        Kind::Ids { ids } if ids.is_empty() => Some(match_none_of("ids")),
        Kind::Bool { must, must_not, should, filter, adjust_pure_negative, minimum_should_match } => {
            if must.len() + must_not.len() + should.len() + filter.len() == 0 {
                return Some(Builder { boost: b.boost, name: b.name.clone(), kind: Kind::MatchAll });
            }
            let mut changed = false;
            let mut map = |clauses: &[Builder]| -> Vec<Builder> {
                clauses
                    .iter()
                    .map(|c| {
                        let (r, ch) = rewrite_clause(c);
                        changed |= ch;
                        r
                    })
                    .collect()
            };
            let (new_must, new_must_not, new_filter, new_should) = (map(must), map(must_not), map(filter), map(should));
            let is_none = |c: &Builder| matches!(c.kind, Kind::MatchNone { .. });
            if must.is_empty() && filter.is_empty() && !should.is_empty() && must_not.is_empty() && new_should.iter().all(is_none) {
                return Some(match_none_of("bool"));
            }
            if new_must.iter().any(is_none) || new_filter.iter().any(is_none) || new_must_not.iter().any(|c| matches!(c.kind, Kind::MatchAll)) {
                return Some(match_none_of("bool"));
            }
            changed.then(|| Builder {
                boost: b.boost,
                name: b.name.clone(),
                kind: Kind::Bool {
                    must: new_must,
                    must_not: new_must_not,
                    should: new_should,
                    filter: new_filter,
                    adjust_pure_negative: *adjust_pure_negative,
                    minimum_should_match: minimum_should_match.clone(),
                },
            })
        }
        Kind::ConstantScore { filter } => {
            let (r, changed) = rewrite_clause(filter);
            if matches!(r.kind, Kind::MatchNone { .. }) {
                return Some(r);
            }
            changed.then(|| Builder { boost: 1.0, name: None, kind: Kind::ConstantScore { filter: Box::new(r) } })
        }
        // NestedQueryBuilder.doRewrite: the inner query rewritten
        Kind::Nested { path, query, score_mode, ignore_unmapped } => {
            let (r, changed) = rewrite_clause(query);
            changed.then(|| Builder {
                boost: 1.0,
                name: None,
                kind: Kind::Nested { path: path.clone(), query: Box::new(r), score_mode: *score_mode, ignore_unmapped: *ignore_unmapped },
            })
        }
        Kind::DisMax { queries, tie_breaker } => {
            let mut changed = false;
            let new: Vec<Builder> = queries
                .iter()
                .map(|q| {
                    let (r, ch) = rewrite_clause(q);
                    changed |= ch;
                    r
                })
                .collect();
            changed.then(|| Builder { boost: b.boost, name: b.name.clone(), kind: Kind::DisMax { queries: new, tie_breaker: *tie_breaker } })
        }
        Kind::Boosting { positive, negative, negative_boost } => {
            let (p, pc) = rewrite_clause(positive);
            if matches!(p.kind, Kind::MatchNone { .. }) {
                return Some(p);
            }
            let (n, nc) = rewrite_clause(negative);
            (pc || nc).then(|| Builder {
                boost: 1.0,
                name: None,
                kind: Kind::Boosting { positive: Box::new(p), negative: Box::new(n), negative_boost: *negative_boost },
            })
        }
        // ScriptScoreQueryBuilder.doRewrite: a query rewritten to
        // match_none returned, else the query rewritten (boost and name
        // left to the builder's rewrite)
        Kind::ScriptScore { query, script, min_score } => {
            let (q, changed) = rewrite_clause(query);
            if matches!(q.kind, Kind::MatchNone { .. }) {
                return Some(q);
            }
            changed.then(|| Builder {
                boost: 1.0,
                name: None,
                kind: Kind::ScriptScore { query: Box::new(q), script: script.clone(), min_score: *min_score },
            })
        }
        // FunctionScoreQueryBuilder.doRewrite: a query rewritten to
        // match_none returned, else the query and the filters rewritten
        Kind::FunctionScore(fs) => {
            let (q, mut changed) = rewrite_clause(&fs.query);
            if matches!(q.kind, Kind::MatchNone { .. }) {
                return Some(q);
            }
            let functions: Vec<FilterFunction> = fs
                .functions
                .iter()
                .map(|f| {
                    let (filter, ch) = rewrite_clause(&f.filter);
                    changed |= ch;
                    FilterFunction { filter, ..f.clone() }
                })
                .collect();
            changed.then(|| Builder {
                boost: 1.0,
                name: None,
                kind: Kind::FunctionScore(Box::new(FunctionScoreState { query: q, functions, ..(**fs).clone() })),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(v: Value) -> (Builder, Vec<u8>) {
        let b = from_json(&v).unwrap();
        let mut out = StreamOut::new();
        b.write(&mut out);
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        let back = Builder::read(&mut input).unwrap();
        assert_eq!(input.remaining(), 0);
        // by their bytes: a missing altitude is a NaN
        assert_eq!(back.bytes(), bytes);
        assert_eq!(from_json(&b.to_json()).unwrap().bytes(), bytes);
        (b, bytes)
    }

    #[test]
    fn script_builders() {
        // Script.writeTo: INLINE, the language, the source, then the
        // options and params maps in key order (keys as generic strings)
        let (_, bytes) = round_trip(json!({"script": {"script": {"source": "true"}}}));
        let tail = b"\x00\x01\x08painless\x04true\x0a\x00\x0a\x00";
        assert!(bytes.ends_with(tail));
        let (b, bytes) = round_trip(json!({"script": {"script": {"source": "x", "params": {"b": 1, "a": "s"}}, "boost": 2}}));
        let Kind::Script(s) = &b.kind else { panic!() };
        assert_eq!(s.params.len(), 2);
        let params = b"\x0a\x02\x00\x01a\x00\x01s\x00\x01b\x01\x00\x00\x00\x01";
        assert!(bytes.ends_with(params));
        // a stored script: no language, null options
        let (_, bytes) = round_trip(json!({"script": {"script": {"id": "s1"}}}));
        assert!(bytes.ends_with(b"\x01\x00\x02s1\xff\x0a\x00"));
        // a source object: its JSON, with the content_type option
        let (b, _) = round_trip(json!({"script": {"script": {"source": {"a": 1}, "lang": "mustache"}}}));
        let Kind::Script(s) = &b.kind else { panic!() };
        assert_eq!(s.options.as_deref(), Some(&[("content_type".to_string(), "application/json".to_string())][..]));
        round_trip(json!({"terms_set": {"f": {"terms": ["a", 1], "minimum_should_match_script": {"source": "1"}, "_name": "n"}}}));
        round_trip(json!({"terms_set": {"f": {"terms": ["a"], "minimum_should_match_field": "m", "minimum_should_match": "1"}}}));
        round_trip(json!({"distance_feature": {"field": "d", "origin": "2020-01-01", "pivot": "1d", "boost": 2}}));
        round_trip(json!({"distance_feature": {"field": "d", "origin": 1577836800000i64, "pivot": "1d"}}));
        round_trip(json!({"distance_feature": {"field": "g", "origin": {"lat": 1.5, "lon": 2.5}, "pivot": "1km"}}));
    }

    #[test]
    fn function_score_builders() {
        // ES 9.6.0 bytes of {"function_score":{"query":{"term":{"f":"a"}},"weight":2}}
        // after the transport version and the writeable name
        let (b, bytes) = round_trip(json!({"function_score": {"query": {"term": {"f": "a"}}, "weight": 2}}));
        let tail: &[u8] = b"\x00\x01\x09match_all\x3f\x80\x00\x00\x00\x06weight\x01\x40\x00\x00\x00\x00\x7f\x7f\xff\xff\x00\x00\x05";
        assert!(bytes.ends_with(tail), "{bytes:?}");
        assert_eq!(b.children().len(), 2);
        let (_, bytes) = round_trip(json!({"function_score": {"query": {"term": {"f": "a"}}, "min_score": 1}}));
        assert!(bytes.ends_with(b"\x00\x00\x7f\x7f\xff\xff\x01\x3f\x80\x00\x00\x00\x05"));
        round_trip(json!({"function_score": {"functions": [
            {"filter": {"term": {"f": "a"}}, "field_value_factor": {"field": "n", "factor": 1.5, "missing": 2, "modifier": "log1p"}, "weight": 3, "_name": "x"},
            {"random_score": {"seed": 10, "field": "_seq_no"}},
            {"random_score": {"seed": "abc"}},
            {"random_score": {"seed": 30000000000i64}},
            {"script_score": {"script": {"source": "1", "params": {"a": 1}}}},
            {"gauss": {"d": {"origin": "2020-01-01", "scale": "1d", "decay": 0.5}, "multi_value_mode": "avg"}},
            {"weight": 2}
        ], "score_mode": "sum", "boost_mode": "replace", "max_boost": 10, "boost": 2, "_name": "fs"}}));
        let (b, _) = round_trip(json!({"function_score": {"exp": {"g": {"origin": [1, 2], "scale": "1km"}}}}));
        let Kind::FunctionScore(fs) = &b.kind else { panic!() };
        let ScoreFn::Decay { bytes, multi_value_mode, .. } = &fs.functions[0].function else { panic!() };
        assert_eq!(bytes, br#"{"origin":[1,2],"scale":"1km"}"#);
        assert_eq!(*multi_value_mode, 3);
    }

    #[test]
    fn score_builders() {
        round_trip(json!({"script_score": {"query": {"term": {"f": "a"}}, "script": "1", "min_score": 0.5, "boost": 2, "_name": "s"}}));
        let (b, bytes) = round_trip(json!({"random_sampling": {"query": 0.5, "seed": 42}}));
        assert_eq!(b.boost, 1.0);
        assert!(bytes.ends_with(b"\x3f\xe0\x00\x00\x00\x00\x00\x00\x00\x00\x00\x2a\x00\x00\x00\x00"));
        let (b, _) = round_trip(json!({"random_sampling": {"query": 0.5}}));
        assert!(matches!(b.kind, Kind::RandomSampling { hash: 0, .. }));
        let (b, bytes) = round_trip(json!({"rank_feature": {"field": "rf"}}));
        assert_eq!(b.kind, Kind::RankFeature { field: "rf".into(), function: RankFeatureFn::Saturation { pivot: None } });
        assert!(bytes.ends_with(b"\x02rf\x01\x00"));
        round_trip(json!({"rank_feature": {"field": "rf", "log": {"scaling_factor": 4}, "_name": "n"}}));
        round_trip(json!({"rank_feature": {"field": "rf", "sigmoid": {"pivot": 7, "exponent": 0.6}}}));
        round_trip(json!({"rank_feature": {"field": "rf", "linear": {}}}));
        round_trip(json!({"rank_feature": {"field": "rf", "saturation": {"pivot": 8}}}));
    }

    #[test]
    fn more_like_this() {
        // doWriteTo: no fields, one like text, no items, no unlike, the
        // defaults, minimum_should_match, boost_terms as a generic float
        let (_, bytes) = round_trip(json!({"more_like_this": {"like": "a b"}}));
        let mut tail = b"\x00\x01\x03a b\x00\x00\x00\x19\x02\x05\xff\xff\xff\xff\x07\x00\x00\x00\x00\x0330%\x03".to_vec();
        tail.extend_from_slice(&0f32.to_be_bytes());
        tail.extend_from_slice(b"\x00\x01");
        assert!(bytes.ends_with(&tail), "{bytes:?}");
        round_trip(json!({"more_like_this": {"fields": ["t", "u"], "like": ["a", "b"], "unlike": "c", "max_query_terms": 3,
            "min_term_freq": 1, "min_doc_freq": 0, "max_doc_freq": 9, "min_word_length": 2, "max_word_length": 8,
            "stop_words": ["x"], "analyzer": "simple", "minimum_should_match": "1", "boost_terms": 1.5, "include": true,
            "fail_on_unsupported_field": false, "boost": 2, "_name": "m"}}));
        // a document: an Item (more_like_this_items_round_trip)
        assert!(from_json(&json!({"more_like_this": {"like": [{"_id": "1"}]}})).unwrap().reads_documents());
    }

    #[test]
    fn intervals() {
        // IntervalQueryBuilder.doWriteTo: the field, then the rule's name
        // and Match.writeTo (max_gaps -1 as a five-byte vint)
        let (_, bytes) = round_trip(json!({"intervals": {"t": {"match": {"query": "a b"}}}}));
        assert!(bytes.ends_with(b"\x01t\x05match\x03a b\xff\xff\xff\xff\x0f\x00\x00\x00\x00"), "{bytes:?}");
        // Combine.writeTo: max_gaps as an int
        let (_, bytes) = round_trip(json!({"intervals": {"t": {"all_of": {"intervals": [{"prefix": {"prefix": "x"}}], "max_gaps": 2}}}}));
        assert!(bytes.ends_with(b"\x06all_of\x00\x01\x06prefix\x01x\x00\x00\x00\x00\x00\x02\x00"), "{bytes:?}");
        round_trip(json!({"intervals": {"t": {"any_of": {"intervals": [
            {"match": {"query": "a", "max_gaps": 3, "ordered": true, "analyzer": "simple", "use_field": "u",
                "filter": {"not_containing": {"match": {"query": "c"}}}}},
            {"wildcard": {"pattern": "a*"}}, {"regexp": {"pattern": "a.*"}},
            {"fuzzy": {"term": "abc", "fuzziness": 1, "prefix_length": 1, "transpositions": false}},
            {"fuzzy": {"term": "abc"}},
            {"range": {"gt": "a", "lte": "c"}}
        ], "filter": {"script": {"source": "interval.start > 0"}}}, "boost": 2, "_name": "n"}}}));
    }

    #[test]
    fn parent_id_and_bitmap_terms() {
        // ParentIdQueryBuilder.doWriteTo: type, id, ignore_unmapped
        let (_, bytes) = round_trip(json!({"parent_id": {"type": "answer", "id": "1", "ignore_unmapped": true}}));
        assert!(bytes.ends_with(b"\x06answer\x011\x01"), "{bytes:?}");
        round_trip(json!({"parent_id": {"type": "answer", "id": 7, "boost": 2, "_name": "p"}}));
        // BitmapTermsQueryBuilder.doWriteTo: field, value
        let (_, bytes) = round_trip(json!({"bitmap_terms": {"field": "n", "value": "OjAAAAEAAAAAAAAAEAAAAAEA"}}));
        assert!(bytes.ends_with(b"\x01n\x18OjAAAAEAAAAAAAAAEAAAAAEA"), "{bytes:?}");
    }

    #[test]
    fn geo_builders() {
        let (_, bytes) = round_trip(json!({"geo_bounding_box": {"g": {"top_left": [1.5, 40.0], "bottom_right": "30, 2"}, "boost": 2}}));
        let mut tail = Vec::new();
        for d in [40.0f64, 1.5, 30.0, 2.0] {
            tail.extend_from_slice(&d.to_be_bytes());
        }
        tail.extend_from_slice(b"\x02\x00");
        assert!(bytes.ends_with(&tail));
        round_trip(json!({"geo_bounding_box": {"g": {"wkt": "BBOX (1, 2, 40, 30)"}, "validation_method": "coerce", "ignore_unmapped": true, "_name": "b"}}));
        let (b, _) = round_trip(json!({"geo_distance": {"g": {"lat": 40, "lon": 1}, "distance": "2km", "distance_type": "plane"}}));
        assert!(matches!(b.kind, Kind::GeoDistance { meters, geo_distance: 0, .. } if meters == 2000.0));
        round_trip(json!({"geo_distance": {"g": "u0", "distance": 12, "unit": "mi", "validation_method": "IGNORE_MALFORMED"}}));
        // GeometryIO: the type's name, the count of a point's coordinates,
        // lon, lat, no altitude
        let (_, bytes) = round_trip(json!({"geo_shape": {"g": {"shape": {"type": "point", "coordinates": [1.5, 2.5]}}}}));
        let mut tail = b"\x05point\x01".to_vec();
        tail.extend_from_slice(&1.5f64.to_be_bytes());
        tail.extend_from_slice(&2.5f64.to_be_bytes());
        tail.extend_from_slice(b"\x00\x00\x00\x00");
        assert!(bytes.ends_with(&tail), "{bytes:?}");
        for shape in [
            json!("POLYGON ((0 0, 10 0, 10 10, 0 10, 0 0), (2 2, 3 2, 3 3, 2 2))"),
            json!("MULTIPOLYGON (((0 0, 1 0, 1 1, 0 0)), ((5 5, 6 5, 6 6, 5 5)))"),
            json!("LINESTRING (0 0, 1 1, 2 0)"),
            json!("MULTILINESTRING ((0 0, 1 1), (2 2, 3 3))"),
            json!("MULTIPOINT (0 0, 1 1)"),
            json!("BBOX (-10, 10, 20, -20)"),
            json!("GEOMETRYCOLLECTION (POINT (1 2), LINESTRING (0 0, 1 1))"),
            json!({"type": "envelope", "coordinates": [[-1, 2], [3, -4]]}),
            json!("POINT (1 2 3)"),
        ] {
            round_trip(json!({"geo_shape": {"g": {"shape": shape, "relation": "within"}, "_name": "s"}}));
        }
        round_trip(json!({"geo_shape": {"g": {"shape": "POINT (1 2)", "strategy": "recursive", "relation": "disjoint"}, "ignore_unmapped": true}}));
    }

    #[test]
    fn span_builders() {
        let (b, bytes) = round_trip(json!({"span_near": {"clauses": [
            {"span_term": {"t": "quick"}},
            {"span_gap": {"t": 2}},
            {"span_term": {"t": {"value": "fox", "boost": 2, "_name": "x"}}}
        ], "slop": 1, "in_order": false}}));
        let Kind::SpanNear { clauses, slop, in_order } = &b.kind else { panic!() };
        assert_eq!((clauses.len(), *slop, *in_order), (3, 1, false));
        // span_gap: its name, the field, a 4-byte width; no boost or name
        let gap = b"\x08span_gap\x01t\x00\x00\x00\x02";
        assert!(bytes.windows(gap.len()).any(|w| w == gap));
        let (b, _) = round_trip(json!({"span_not": {"include": {"span_term": {"t": "a"}}, "exclude": {"span_term": {"t": "b"}}, "dist": 3, "post": -2}}));
        let Kind::SpanNot { pre, post, .. } = b.kind else { panic!() };
        assert_eq!((pre, post), (3, 0));
        for v in [
            json!({"span_or": {"clauses": [{"span_multi": {"match": {"prefix": {"t": "qu"}}}}]}}),
            json!({"span_first": {"match": {"span_term": {"t": "a"}}, "end": 3, "boost": 2}}),
            json!({"span_containing": {"big": {"span_term": {"t": "a"}}, "little": {"span_term": {"t": "b"}}}}),
            json!({"span_within": {"big": {"span_term": {"t": "a"}}, "little": {"span_term": {"t": "b"}}, "_name": "w"}}),
            json!({"field_masking_span": {"query": {"span_term": {"t2": "a"}}, "field": "t"}}),
        ] {
            round_trip(v);
        }
    }

    #[test]
    fn match_all_bytes() {
        let (_, bytes) = round_trip(json!({"match_all": {}}));
        // "match_all", boost 1.0f, no name
        let mut expected = vec![9];
        expected.extend_from_slice(b"match_all");
        expected.extend_from_slice(&[0x3f, 0x80, 0, 0, 0]);
        assert_eq!(bytes, expected);
    }

    #[test]
    fn builders_round_trip() {
        round_trip(json!({"term": {"f": "v"}}));
        round_trip(json!({"term": {"f": {"value": 5, "boost": 2, "_name": "n", "case_insensitive": true}}}));
        round_trip(json!({"terms": {"f": ["a", 1, 3000000000_i64, 1.5]}}));
        round_trip(json!({"match": {"f": {"query": "a b", "operator": "and", "fuzziness": "AUTO:2,5", "zero_terms_query": "all"}}}));
        round_trip(json!({"match_phrase": {"f": {"query": "a b", "slop": 2}}}));
        round_trip(json!({"range": {"f": {"gte": 3, "lt": "x", "time_zone": "+1", "format": "yyyy"}}}));
        round_trip(json!({"bool": {"should": [{"exists": {"field": "f"}}], "filter": {"ids": {"values": ["1", "1", "2"]}}, "minimum_should_match": 1}}));
        round_trip(json!({"prefix": {"f": "ab"}}));
        round_trip(json!({"wildcard": {"f": {"value": "a*", "case_insensitive": true}}}));
        round_trip(json!({"regexp": {"f": {"value": "a.*", "flags": "INTERSECTION|EMPTY"}}}));
        round_trip(json!({"constant_score": {"filter": {"match_all": {}}, "boost": 3}}));
        round_trip(json!({"nested": {"path": "o", "query": {"term": {"o.k": "z"}}, "score_mode": "sum", "ignore_unmapped": true}}));
        round_trip(json!({"dis_max": {"queries": [{"match_none": {}}], "tie_breaker": 0.7}}));
        round_trip(json!({"boosting": {"positive": {"match_all": {}}, "negative": {"match_none": {}}, "negative_boost": 0.2}}));
        round_trip(json!({"query_string": {"query": "fire*", "fields": ["b^2", "a"], "_name": "q"}}));
        round_trip(json!({"match_phrase_prefix": {"f": {"query": "a b", "slop": 1, "max_expansions": 7, "zero_terms_query": "all"}}}));
        round_trip(json!({"match_phrase_prefix": {"f": "a b"}}));
        round_trip(json!({"match_bool_prefix": {"f": {"query": "a b", "operator": "and", "fuzziness": 1, "prefix_length": 2}}}));
        round_trip(json!({"multi_match": {"query": "a", "fields": ["t^2", "f"], "type": "phrase", "tie_breaker": 0.3, "lenient": true}}));
        round_trip(json!({"multi_match": {"query": 5, "fields": "f"}}));
        round_trip(json!({"simple_query_string": {"query": "a +b", "fields": ["t", "f^3"], "flags": "AND|OR", "lenient": false}}));
        round_trip(json!({"simple_query_string": {"query": "a", "default_operator": "and", "type": "best_fields"}}));
        round_trip(json!({"combined_fields": {"query": "a b", "fields": ["t2", "t^2"], "operator": "and", "minimum_should_match": "1"}}));
        round_trip(json!({"fuzzy": {"f": {"value": "ab", "fuzziness": "AUTO:2,4", "transpositions": false, "rewrite": "constant_score"}}}));
        round_trip(json!({"fuzzy": {"f": "ab"}}));
    }

    #[test]
    fn simple_query_string_fields_in_hash_order() {
        // parseFieldsAndWeights' HashMap, then putAll into the builder's
        // empty one, pre-sized to ceil(3 / 0.75) = 4 buckets: "t" (hash
        // 116, bucket 0), "a" (97, 1), "b" (98, 2); a repeated name keeps
        // its place and takes the last weight
        let b = from_json(&json!({"simple_query_string": {"query": "x", "fields": ["t", "b^2", "a", "t^3"]}})).unwrap();
        let Kind::SimpleQueryString(q) = &b.kind else { panic!() };
        assert_eq!(q.fields, vec![("t".to_string(), 3.0), ("a".to_string(), 1.0), ("b".to_string(), 2.0)]);
        // multi_match keeps a TreeMap: the last weight of a name, no product
        let b = from_json(&json!({"multi_match": {"query": "x", "fields": ["t^2", "a", "t^3"]}})).unwrap();
        let Kind::MultiMatch(q) = &b.kind else { panic!() };
        assert_eq!(q.fields, vec![("a".to_string(), 1.0), ("t".to_string(), 3.0)]);
    }

    #[test]
    fn nested_bytes() {
        // the stored query of {"nested":{"path":"o","query":{"term":{"o.k":"z"}}}},
        // as ES2 indexed it (its docvalue, past the transport version)
        let (_, bytes) = round_trip(json!({"nested": {"path": "o", "query": {"term": {"o.k": "z"}}}}));
        let mut expected = vec![6];
        expected.extend_from_slice(b"nested");
        expected.extend_from_slice(&[0x3f, 0x80, 0, 0, 0, 1, b'o', 1, 4]);
        expected.extend_from_slice(b"term");
        expected.extend_from_slice(&[0x3f, 0x80, 0, 0, 0, 3]);
        expected.extend_from_slice(b"o.k");
        expected.extend_from_slice(&[0x15, 1, b'z', 0, 0, 0]);
        assert_eq!(bytes, expected);
        assert!(from_json(&json!({"nested": {"path": "o", "query": {"match_all": {}}, "inner_hits": {}}})).is_err());
    }

    #[test]
    fn value_types() {
        let b = from_json(&json!({"range": {"f": {"gte": "a", "lte": 3000000000_i64}}})).unwrap();
        let Kind::Range { from, to, time_zone, .. } = &b.kind else { panic!() };
        assert_eq!((from, to, time_zone), (&Generic::BytesRef(b"a".to_vec()), &Generic::Long(3000000000), &None));
        let b = from_json(&json!({"match": {"f": 3}})).unwrap();
        let Kind::Match { value, .. } = &b.kind else { panic!() };
        assert_eq!(value, &Generic::Int(3));
        let b = from_json(&json!({"range": {"f": {"gte": 1, "time_zone": "+1"}}})).unwrap();
        let Kind::Range { time_zone, .. } = &b.kind else { panic!() };
        assert_eq!(time_zone.as_deref(), Some("+01:00"));
    }

    #[test]
    fn rewrites() {
        let r = rewrite(from_json(&json!({"bool": {"_name": "x"}})).unwrap());
        assert_eq!((r.kind, r.name.as_deref()), (Kind::MatchAll, Some("x")));
        let r = rewrite(from_json(&json!({"bool": {"must": [{"terms": {"f": []}}], "boost": 2}})).unwrap());
        assert_eq!(r.kind, Kind::MatchNone { reason: Some("The \"bool\" query was rewritten to a \"match_none\" query.".into()) });
        assert_eq!(r.boost, 2.0);
        let r = rewrite(from_json(&json!({"constant_score": {"filter": {"bool": {}}, "_name": "c"}})).unwrap());
        assert_eq!(r.name.as_deref(), Some("c"));
        assert!(matches!(&r.kind, Kind::ConstantScore { filter } if filter.kind == Kind::MatchAll));
    }

    #[test]
    fn fetches_replace_lookups_keeping_boost_and_name() {
        let v = serde_json::json!({"bool": {"should": [
            {"terms": {"f": {"index": "i", "id": "1", "path": "p"}, "boost": 2.0, "_name": "n"}},
            {"term": {"g": "x"}},
        ]}});
        let b = from_json(&v).unwrap();
        let mut seen = 0;
        let fetched = b
            .fetch(&mut |f: &Fetch| -> Result<Kind, ()> {
                seen += 1;
                Ok(f.fetched(Some(&[Value::from("a"), Value::from(3)]), None).unwrap())
            })
            .unwrap();
        assert_eq!(seen, 1);
        let Kind::Bool { should, .. } = &fetched.kind else { panic!("a bool") };
        assert_eq!(should[0].boost, 2.0);
        assert_eq!(should[0].name.as_deref(), Some("n"));
        assert!(matches!(&should[0].kind, Kind::Terms { field, values } if field == "f" && values.len() == 2));
        // the empty lookup: TermsQueryBuilder's rewrite to match_none
        let empty = from_json(&serde_json::json!({"terms": {"f": {"index": "i", "id": "1", "path": "p"}}}))
            .unwrap()
            .fetch(&mut |f: &Fetch| -> Result<Kind, ()> { Ok(f.fetched(Some(&[]), None).unwrap()) })
            .unwrap();
        assert!(matches!(rewrite(empty).kind, Kind::MatchNone { .. }));
    }

    #[test]
    fn more_like_this_items_round_trip() {
        let (b, _) = round_trip(serde_json::json!({"more_like_this": {
            "fields": ["t"],
            "like": ["some text", {"_index": "i", "_id": "1", "routing": "r", "version": 3, "version_type": "external_gte"},
                     {"doc": {"t": "a b", "n": 1.5}, "per_field_analyzer": {"t": "keyword", "u": "standard"}}],
            "unlike": [{"_id": "2", "fields": ["t", "u"]}],
            "min_term_freq": 1
        }}));
        let Kind::MoreLikeThis(m) = &b.kind else { panic!("more_like_this") };
        assert_eq!(m.like_texts, vec!["some text".to_string()]);
        assert_eq!(m.like_items.len(), 2);
        assert_eq!(m.like_items[0].version_type, 2);
        assert_eq!(m.like_items[1].doc.as_deref(), Some(&br#"{"t":"a b","n":1.5}"#[..]));
        assert_eq!(m.unlike_items[0].fields.as_deref(), Some(&["t".to_string(), "u".to_string()][..]));
        assert!(b.reads_documents());
    }

    #[test]
    fn the_transport_layer_reads_the_builders_it_does_not_model_through_this_reader() {
        use es_transport::search::{Query, QueryKind};
        use es_transport::version::TransportVersion;
        es_transport::search::register_foreign_queries(read_foreign);
        // a bool query (modeled there) with a match_phrase clause (read here)
        let phrase = from_json(&json!({"match_phrase": {"body": {"query": "quick fox", "slop": 1}}})).unwrap();
        let mut out = StreamOut::new();
        out.write_string("bool");
        out.write_float(1.0);
        out.write_optional_string(None);
        out.write_vint(1);
        phrase.write(&mut out);
        for _ in 0..3 {
            out.write_vint(0);
        }
        out.write_bool(true);
        out.write_optional_string(None);
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        let q = Query::read(&mut input, TransportVersion::current()).unwrap();
        assert_eq!(input.remaining(), 0);
        let QueryKind::Bool(b) = &q.kind else { panic!("{q:?}") };
        let QueryKind::Foreign(f) = &b.must[0].kind else { panic!("{q:?}") };
        assert_eq!((f.name.as_str(), &f.json), ("match_phrase", &phrase.to_json()));
        assert_eq!(f.bytes, phrase.bytes());
        let mut again = StreamOut::new();
        q.write(&mut again);
        assert_eq!(again.into_bytes(), bytes);
        // a peer of another transport version
        let older = TransportVersion::from_id(TransportVersion::current().id() - 1000);
        let e = Query::read(&mut StreamIn::new(&phrase.bytes()), older).unwrap_err();
        assert!(format!("{e:?}").contains("the [match_phrase] query from a node of transport version"), "{e:?}");
    }
}
