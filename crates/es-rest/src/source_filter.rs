// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/search/fetch/subphase/FetchSourceContext.java
//     (of, fromXContent, parseStringArray, parseFromRestRequest, filter, hasFilter, excludeVectors)
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/XContentFactory.java (xContentType)
//
// What a request asks of a document's _source: whether it is fetched, and
// the includes and excludes it is filtered with. The filter itself
// (SourceFilter) is es-data's, which indexing applies too.

use es_data::json::{JVal, Node};
pub use es_data::source_filter::{FilterError, FilterPath, FilterPathBasedFilter, SourceFilter};
use es_index::errors::EsException;

use crate::indices_options::split_string_by_comma;
use crate::rest::RestRequest;

/// FetchSourceContext: whether the source is fetched, and the filter
/// applied to it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FetchSourceContext {
    pub fetch: bool,
    pub includes: Vec<String>,
    pub excludes: Vec<String>,
    /// excludeVectors: whether dense vector values are left out of the
    /// source (None: index.mapping.exclude_source_vectors decides)
    pub exclude_vectors: Option<bool>,
}

impl FetchSourceContext {
    pub fn of(fetch: bool, includes: Vec<String>, excludes: Vec<String>) -> FetchSourceContext {
        FetchSourceContext { fetch, includes, excludes, exclude_vectors: None }
    }

    /// FetchSourceContext.parseFromRestRequest: `_source` (true, false or
    /// includes), `_source_includes`, `_source_excludes`,
    /// `_source_exclude_vectors`; None when none is given.
    pub fn parse_from_rest_request(req: &RestRequest) -> Result<Option<FetchSourceContext>, EsException> {
        let mut fetch: Option<bool> = None;
        let mut includes: Option<Vec<String>> = None;
        let mut excludes: Option<Vec<String>> = None;
        if let Some(s) = req.param("_source") {
            // Booleans.isTrue / isFalse: exactly "true" or "false"
            match s.as_str() {
                "true" => fetch = Some(true),
                "false" => fetch = Some(false),
                _ => includes = Some(split_string_by_comma(&s)),
            }
        }
        if let Some(s) = req.param("_source_includes") {
            includes = Some(split_string_by_comma(&s));
        }
        if let Some(s) = req.param("_source_excludes") {
            excludes = Some(split_string_by_comma(&s));
        }
        let exclude_vectors = req.param_as_opt_bool("_source_exclude_vectors")?;
        if exclude_vectors.is_some() || fetch.is_some() || includes.is_some() || excludes.is_some() {
            let mut ctx = FetchSourceContext::of(fetch.unwrap_or(true), includes.unwrap_or_default(), excludes.unwrap_or_default());
            ctx.exclude_vectors = exclude_vectors;
            return Ok(Some(ctx));
        }
        Ok(None)
    }

    /// FetchSourceContext.fromXContent on the value of a `_source` key: a
    /// boolean, a string or an array of values (the includes), or an object
    /// of `includes` / `excludes` (deprecated `include` / `exclude`, with a
    /// deprecation warning) and `exclude_vectors`.
    pub fn from_xcontent(node: &Node) -> Result<FetchSourceContext, EsException> {
        FetchSourceContext::from_xcontent_located(node).map_err(|(e, _)| e)
    }

    /// from_xcontent, a failure with the location of the token the parser
    /// was on when it failed (where an ObjectParser wraps it).
    pub fn from_xcontent_located(node: &Node) -> Result<FetchSourceContext, (EsException, (usize, usize))> {
        let at = |token: &Node| (token.line, token.column);
        let unknown_key = |token: &Node, field: &str| {
            (EsException::parsing(token.line, token.column, format!("Unknown key for a {} in [{field}].", token.val.token_name())), at(token))
        };
        let mut ctx = FetchSourceContext::of(true, Vec::new(), Vec::new());
        match &node.val {
            JVal::Bool(b) => ctx.fetch = *b,
            JVal::Str(s) => ctx.includes = vec![s.clone()],
            JVal::Arr(items) => {
                ctx.includes = items.iter().map(|i| text(i).map_err(|e| (e, at(i)))).collect::<Result<_, _>>()?;
            }
            JVal::Obj(entries) => {
                for (field, value) in entries {
                    let includes = field == "includes" || field == "include";
                    let excludes = field == "excludes" || field == "exclude";
                    // ParseField.match on an array or a string: the
                    // deprecated names warn
                    if (includes || excludes) && matches!(value.val, JVal::Arr(_) | JVal::Str(_)) {
                        if let Some(modern) = deprecated_name(field) {
                            es_data::header_warning::add_warning(&format!(
                                "Deprecated field [{field}] used, expected [{modern}] instead"
                            ));
                        }
                    }
                    match &value.val {
                        JVal::Arr(items) if includes || excludes => {
                            // parseStringArray: strings only
                            let mut list = Vec::with_capacity(items.len());
                            for item in items {
                                match &item.val {
                                    JVal::Str(s) => list.push(s.clone()),
                                    _ => return Err(unknown_key(item, field)),
                                }
                            }
                            if includes {
                                ctx.includes = list;
                            } else {
                                ctx.excludes = list;
                            }
                        }
                        JVal::Str(s) if includes => ctx.includes = vec![s.clone()],
                        JVal::Str(s) if excludes => ctx.excludes = vec![s.clone()],
                        // booleanValue on a string: Booleans.parseBoolean
                        JVal::Str(s) if field == "exclude_vectors" => {
                            if s != "true" && s != "false" {
                                return Err((
                                    EsException::illegal_argument(format!("Failed to parse value [{s}] as only [true] or [false] are allowed.")),
                                    at(value),
                                ));
                            }
                            ctx.exclude_vectors = Some(s == "true");
                        }
                        JVal::Bool(b) if field == "exclude_vectors" => ctx.exclude_vectors = Some(*b),
                        _ => return Err(unknown_key(value, field)),
                    }
                }
            }
            other => {
                return Err((
                    EsException::parsing(
                        node.line,
                        node.column,
                        format!(
                            "Expected one of [VALUE_BOOLEAN, VALUE_STRING, START_ARRAY, START_OBJECT] but found [{}]",
                            other.token_name()
                        ),
                    ),
                    at(node),
                ))
            }
        }
        Ok(ctx)
    }

    /// FetchSourceContext.filter, which is null where has_filter is false
    /// (an empty filter here, which leaves a source as it is).
    pub fn filter(&self) -> SourceFilter {
        SourceFilter::new(&self.includes, &self.excludes)
    }

    /// FetchSourceContext.hasFilter
    pub fn has_filter(&self) -> bool {
        !self.includes.is_empty() || !self.excludes.is_empty()
    }
}

/// XContentParser.text: a scalar's text (a number as written, a boolean
/// as true / false); anything else is refused.
/// INCLUDES_FIELD / EXCLUDES_FIELD: the preferred name of a deprecated one.
fn deprecated_name(field: &str) -> Option<&'static str> {
    match field {
        "include" => Some("includes"),
        "exclude" => Some("excludes"),
        _ => None,
    }
}

fn text(node: &Node) -> Result<String, EsException> {
    match &node.val {
        JVal::Str(s) => Ok(s.clone()),
        JVal::Num { raw, .. } => Ok(raw.clone()),
        JVal::Bool(b) => Ok(b.to_string()),
        other => Err(EsException::illegal_argument(format!(
            "Expected text at {} but found {}",
            node.location(),
            other.token_name()
        ))),
    }
}

/// The source a get returns (ShardGetService.innerGetFetch): None when it
/// is not fetched, else the stored source through the context's filter. A
/// source led by a comment is refused (see detected_as_json).
pub fn fetched_source(source: &[u8], fetch: Option<&FetchSourceContext>) -> Result<Option<Vec<u8>>, EsException> {
    match fetch {
        Some(f) if !f.fetch => Ok(None),
        _ if !detected_as_json(source) => Err(undetected_source()),
        None => Ok(Some(source.to_vec())),
        Some(f) => Ok(Some(f.filter().filter_bytes(source)?)),
    }
}

/// XContentFactory.xContentType on a stored JSON source (no other content
/// type is stored here): `{` first, or, as the last chance for JSON, an
/// optional UTF-8 BOM, bytes Character.isWhitespace accepts, then `{`. A
/// document led by a comment is indexed and stored as sent, but its source
/// is not detected as any content type, and ES fails wherever it renders or
/// filters it.
pub fn detected_as_json(source: &[u8]) -> bool {
    let body = source.strip_prefix(b"\xEF\xBB\xBF".as_slice()).filter(|_| source.len() > 3).unwrap_or(source);
    let java_whitespace = |b: u8| matches!(b, b'\t' | b'\n' | 0x0B | 0x0C | b'\r' | 0x1C..=0x1F | b' ');
    source.first() == Some(&b'{') || body.iter().find(|&&b| !java_whitespace(b)) == Some(&b'{')
}

/// What ES's raw rendering of an undetected source fails with
/// (XContentHelper.writeRawField, via CompressorFactory.compressor), status
/// 500.
pub fn not_x_content() -> EsException {
    let mut e = EsException::java(
        "not_x_content_exception",
        "Compressor detection can only be called on some xcontent bytes or compressed xcontent bytes",
    );
    e.status = 500;
    e
}

/// The other paths over an undetected source (filtering it, get_source,
/// mget), where ES fails with a NullPointerException or by closing the
/// connection: refused explicitly here.
pub fn undetected_source() -> EsException {
    EsException::not_supported("returning or filtering a _source that does not start with an object (a leading comment) is not supported yet")
}
