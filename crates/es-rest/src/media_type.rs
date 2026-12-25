// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/ParsedMediaType.java
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/MediaTypeRegistry.java
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/XContentType.java
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/MediaType.java
//   server/src/main/java/org/elasticsearch/rest/RestCompatibleVersionHelper.java
//   server/src/main/java/org/elasticsearch/rest/RestRequest.java
//     (parseHeaderWithMediaType, parseContentType, MediaTypeHeaderException)
//
// Media types as Elasticsearch reads the Accept and Content-Type headers and
// the source_content_type parameter: the parse, the XContent type registry
// with its parameter patterns, and the REST API version a request asks for.

use es_index::errors::EsException;

/// ParsedMediaType: type and subtype lowercased and trimmed, parameters
/// lowercased, the header value kept as given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedMediaType {
    pub original: String,
    pub type_: String,
    pub sub_type: String,
    /// in header order; a repeated name keeps its first place and its last
    /// value (HashMap.put)
    pub params: Vec<(String, String)>,
}

impl ParsedMediaType {
    pub fn media_type_without_parameters(&self) -> String {
        format!("{}/{}", self.type_, self.sub_type)
    }

    pub fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// RFC 7230 tchar, as ParsedMediaType's TCHAR_PATTERN matches it
pub fn is_tchars(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c))
}

/// String.split(literal): Java drops trailing empty pieces (an empty input
/// stays one empty piece).
pub fn java_split(s: &str, sep: char) -> Vec<&str> {
    if s.is_empty() {
        return vec![""];
    }
    let mut v: Vec<&str> = s.split(sep).collect();
    while v.last() == Some(&"") {
        v.pop();
    }
    v
}

/// String.trim: every char up to U+0020 at both ends
fn java_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c <= ' ')
}

/// ParsedMediaType.parseMediaType: None for a media range or */*, an
/// IllegalArgumentException's message for a malformed value.
pub fn parse_media_type(header: &str) -> Result<Option<ParsedMediaType>, String> {
    if header.contains(',') || header == "*/*" {
        return Ok(None);
    }
    let lower = header.to_lowercase();
    let elements = java_split(&lower, ';');
    let split = java_split(elements[0], '/');
    if !(split.len() == 2 && is_tchars(java_trim(split[0])) && is_tchars(java_trim(split[1]))) {
        return Err(format!("invalid media-type [{header}]"));
    }
    let mut params: Vec<(String, String)> = Vec::new();
    for element in &elements[1..] {
        let element = java_trim(element);
        if element.is_empty() {
            continue;
        }
        // spaces are allowed between parameters, but not around '='
        let kv = java_split(element, '=');
        let trailing_space = |s: &str| s.chars().last().is_none_or(char::is_whitespace);
        let leading_space = |s: &str| s.chars().next().is_none_or(char::is_whitespace);
        if kv.len() != 2 || trailing_space(kv[0]) || leading_space(kv[1]) {
            return Err(format!("invalid parameters for header [{header}]"));
        }
        let (k, v) = (java_trim(kv[0]).to_string(), java_trim(kv[1]).to_string());
        match params.iter_mut().find(|(n, _)| *n == k) {
            Some(p) => p.1 = v,
            None => params.push((k, v)),
        }
    }
    Ok(Some(ParsedMediaType {
        original: header.to_string(),
        type_: java_trim(split[0]).to_string(),
        sub_type: java_trim(split[1]).to_string(),
        params,
    }))
}

/// XContentType: the four formats and their vnd.elasticsearch+ variants
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XContentType {
    Json,
    Smile,
    Yaml,
    Cbor,
    VndJson,
    VndSmile,
    VndYaml,
    VndCbor,
}

impl XContentType {
    const ALL: [XContentType; 8] = [
        XContentType::Json,
        XContentType::Smile,
        XContentType::Yaml,
        XContentType::Cbor,
        XContentType::VndJson,
        XContentType::VndSmile,
        XContentType::VndYaml,
        XContentType::VndCbor,
    ];

    pub fn media_type_without_parameters(self) -> &'static str {
        match self {
            XContentType::Json => "application/json",
            XContentType::Smile => "application/smile",
            XContentType::Yaml => "application/yaml",
            XContentType::Cbor => "application/cbor",
            XContentType::VndJson => "application/vnd.elasticsearch+json",
            XContentType::VndSmile => "application/vnd.elasticsearch+smile",
            XContentType::VndYaml => "application/vnd.elasticsearch+yaml",
            XContentType::VndCbor => "application/vnd.elasticsearch+cbor",
        }
    }

    fn query_parameter(self) -> &'static str {
        match self {
            XContentType::Json => "json",
            XContentType::Smile => "smile",
            XContentType::Yaml => "yaml",
            XContentType::Cbor => "cbor",
            XContentType::VndJson => "vnd_json",
            XContentType::VndSmile => "vnd_smile",
            XContentType::VndYaml => "vnd_yaml",
            XContentType::VndCbor => "vnd_cbor",
        }
    }

    /// the header values registered for the type; the vnd ones take a
    /// compatible-with parameter matching \d+
    fn header_values(self) -> &'static [&'static str] {
        match self {
            XContentType::Json => &["application/json", "application/x-ndjson", "application/*"],
            XContentType::Smile => &["application/smile"],
            XContentType::Yaml => &["application/yaml"],
            XContentType::Cbor => &["application/cbor"],
            XContentType::VndJson => &["application/vnd.elasticsearch+json", "application/vnd.elasticsearch+x-ndjson"],
            XContentType::VndSmile => &["application/vnd.elasticsearch+smile"],
            XContentType::VndYaml => &["application/vnd.elasticsearch+yaml"],
            XContentType::VndCbor => &["application/vnd.elasticsearch+cbor"],
        }
    }

    fn is_vendor(self) -> bool {
        matches!(self, XContentType::VndJson | XContentType::VndSmile | XContentType::VndYaml | XContentType::VndCbor)
    }

    /// XContentType.canonical
    pub fn canonical(self) -> XContentType {
        match self {
            XContentType::VndJson => XContentType::Json,
            XContentType::VndSmile => XContentType::Smile,
            XContentType::VndYaml => XContentType::Yaml,
            XContentType::VndCbor => XContentType::Cbor,
            t => t,
        }
    }

    /// the format's name (XContentType.canonical().queryParameter())
    pub fn name(self) -> &'static str {
        self.canonical().query_parameter()
    }

    /// XContentType.supportsDelimitedBulkRequests: formats with a bulk
    /// separator (JSON and Smile)
    pub fn supports_delimited_bulk_requests(self) -> bool {
        matches!(self.canonical(), XContentType::Json | XContentType::Smile)
    }

    /// XContentType.fromFormat (MediaTypeRegistry.queryParamToMediaType)
    pub fn from_format(format: &str) -> Option<XContentType> {
        let f = format.to_lowercase();
        Self::ALL.into_iter().find(|t| t.query_parameter() == f)
    }

    /// ParsedMediaType.toMediaType(XContentType.MEDIA_TYPE_REGISTRY): a
    /// registered type whose registered parameters all match (others are
    /// allowed)
    pub fn from_parsed(parsed: &ParsedMediaType) -> Option<XContentType> {
        let without = parsed.media_type_without_parameters();
        let t = Self::ALL.into_iter().find(|t| t.header_values().contains(&without.as_str()))?;
        if t.is_vendor() {
            if let Some(v) = parsed.param("compatible-with") {
                if v.is_empty() || !v.chars().all(|c| c.is_ascii_digit()) {
                    return None;
                }
            }
        }
        Some(t)
    }

    /// XContentType.fromMediaType
    pub fn from_media_type(header: &str) -> Result<Option<XContentType>, String> {
        Ok(parse_media_type(header)?.as_ref().and_then(XContentType::from_parsed))
    }
}

/// RestRequest.parseContentType for a single value (source_content_type):
/// the parameters are ignored.
pub fn parse_content_type(raw: &str) -> Result<Option<XContentType>, EsException> {
    let invalid = || EsException::illegal_argument(format!("invalid Content-Type header [{raw}]"));
    // split("[ \t]*;")
    let mut parts = Vec::new();
    let mut start = 0;
    for (i, c) in raw.char_indices() {
        if c == ';' {
            parts.push(raw[start..i].trim_end_matches([' ', '\t']));
            start = i + 1;
        }
    }
    parts.push(&raw[start..]);
    if !raw.is_empty() {
        while parts.last() == Some(&"") {
            parts.pop();
        }
    }
    let Some(first) = parts.first() else {
        return Err(EsException::illegal_argument("empty Content-Type header"));
    };
    let split = java_split(first, '/');
    if !(split.len() == 2 && is_tchars(split[0]) && is_tchars(java_trim(split[1]))) {
        return Err(invalid());
    }
    XContentType::from_media_type(first).map_err(EsException::illegal_argument)
}

/// RestApiVersion: the current major and the one before it
pub const CURRENT_REST_API_VERSION: i8 = 9;
pub const MINIMUM_REST_API_VERSION: i8 = 8;

/// How the request headers failed (RestRequest's constructor)
#[derive(Debug)]
pub enum HeaderFailure {
    /// MediaTypeHeaderException: the headers named, and the cause
    MediaType(&'static [&'static str], EsException),
    /// a NumberFormatException out of Byte.parseByte, which escapes the
    /// HTTP layer: the connection is closed without a response
    NumberFormat,
}

/// The media types a request's headers name, and the REST API version
#[derive(Debug, Default)]
pub struct RequestMediaTypes {
    pub accept: Option<ParsedMediaType>,
    pub content_type: Option<ParsedMediaType>,
    pub xcontent_type: Option<XContentType>,
    /// RestRequest.restApiVersion (None: no version was asked for)
    pub rest_api_version: Option<i8>,
}

thread_local! {
    /// The REST API version of the request this thread handles (its
    /// parsers' XContentParserConfiguration.restApiVersion)
    static REQUEST_REST_API_VERSION: std::cell::Cell<Option<i8>> = const { std::cell::Cell::new(None) };
}

/// Sets the REST API version this thread's parsers read while it lives.
pub struct RestApiVersionScope(Option<i8>);

impl RestApiVersionScope {
    pub fn enter(version: Option<i8>) -> Self {
        RestApiVersionScope(REQUEST_REST_API_VERSION.with(|v| v.replace(version)))
    }
}

impl Drop for RestApiVersionScope {
    fn drop(&mut self) {
        REQUEST_REST_API_VERSION.with(|v| v.set(self.0));
    }
}

/// Whether the request this thread handles asked for REST API version 8
/// (ParseField.forRestApiVersion's compatible fields match then).
pub fn is_rest_api_v8() -> bool {
    REQUEST_REST_API_VERSION.with(|v| v.get()) == Some(8)
}

/// RestRequest.parseHeaderWithMediaType: header names compare without case
fn parse_header_with_media_type(headers: &[(String, String)], name: &str) -> Result<Option<ParsedMediaType>, String> {
    let values: Vec<&str> =
        headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str()).collect();
    match values.as_slice() {
        [] => Ok(None),
        [one] if one.trim().is_empty() => Err(format!("Header [{name}] cannot be empty.")),
        [one] => parse_media_type(one),
        _ => Err(format!("Incorrect header [{name}]. Only one value should be provided")),
    }
}

/// The RestRequest constructor's header steps, in its order.
pub fn parse_request_media_types(headers: &[(String, String)], has_content: bool) -> Result<RequestMediaTypes, HeaderFailure> {
    let iae = |reason: String| EsException::illegal_argument(reason);
    let accept =
        parse_header_with_media_type(headers, "Accept").map_err(|e| HeaderFailure::MediaType(&["Accept"], iae(e)))?;
    let content_type = parse_header_with_media_type(headers, "Content-Type")
        .map_err(|e| HeaderFailure::MediaType(&["Content-Type"], iae(e)))?;
    let xcontent_type = content_type.as_ref().and_then(XContentType::from_parsed);
    let rest_api_version = compatible_version(accept.as_ref(), content_type.as_ref(), has_content)?;
    Ok(RequestMediaTypes { accept, content_type, xcontent_type, rest_api_version })
}

/// Byte.parseByte: an optional sign, decimal digits, -128..127
fn parse_byte(s: &str) -> Option<i8> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.strip_prefix('+').unwrap_or(s).parse::<i8>().ok()
}

/// RestCompatibleVersionHelper.parseVersion
fn parse_version(parsed: Option<&ParsedMediaType>) -> Result<Option<i8>, HeaderFailure> {
    match parsed.and_then(|p| p.param("compatible-with")) {
        None => Ok(None),
        Some(v) => parse_byte(v).map(Some).ok_or(HeaderFailure::NumberFormat),
    }
}

/// RestCompatibleVersionHelper.getCompatibleVersion. A failure names both
/// headers: Set.of("Accept", "Content-Type"), whose iteration order is
/// salted per JVM start; the order the probed node printed is used
/// (DIVERGENCES D-0015).
fn compatible_version(
    accept: Option<&ParsedMediaType>,
    content_type: Option<&ParsedMediaType>,
    has_content: bool,
) -> Result<Option<i8>, HeaderFailure> {
    const BOTH: &[&str] = &["Content-Type", "Accept"];
    let status = |reason: String| HeaderFailure::MediaType(BOTH, EsException::new("status_exception", reason, 400));
    let shown = |p: Option<&ParsedMediaType>| p.map_or("null".to_string(), |p| p.original.clone());
    let (current, minimum) = (CURRENT_REST_API_VERSION, MINIMUM_REST_API_VERSION);
    let a_version = parse_version(accept)?;
    let accept_version = a_version.unwrap_or(current);
    let c_version = parse_version(content_type)?;
    let content_type_version = c_version.unwrap_or(current);
    if accept_version > current || accept_version < minimum {
        return Err(status(format!(
            "Accept version must be either version {current} or {minimum}, but found {accept_version}. Accept={}",
            shown(accept)
        )));
    }
    if has_content {
        if content_type_version > current || content_type_version < minimum {
            return Err(status(format!(
                "Content-Type version must be either version {current} or {minimum}, but found {content_type_version}. Content-Type={}",
                shown(content_type)
            )));
        }
        if content_type_version != accept_version {
            return Err(status(format!(
                "A compatible version is required on both Content-Type and Accept headers if either one has requested a \
                 compatible version and the compatible versions must match. Accept={}, Content-Type={}",
                shown(accept),
                shown(content_type)
            )));
        }
        if c_version.is_none() != a_version.is_none() {
            return Err(status(format!(
                "A compatible version is required on both Content-Type and Accept headers if either one has requested a \
                 compatible version. Accept={}, Content-Type={}",
                shown(accept),
                shown(content_type)
            )));
        }
        if content_type_version < current {
            return Ok(Some(minimum));
        }
    }
    if accept_version < current {
        return Ok(Some(minimum));
    }
    Ok(if c_version.is_none() && a_version.is_none() { None } else { Some(current) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_types_parse_as_parsed_media_type_does() {
        let p = parse_media_type("Application/JSON; Charset=UTF-8; ;").unwrap().unwrap();
        assert_eq!((p.type_.as_str(), p.sub_type.as_str()), ("application", "json"));
        assert_eq!(p.params, vec![("charset".to_string(), "utf-8".to_string())]);
        assert_eq!(parse_media_type("*/*"), Ok(None));
        assert_eq!(parse_media_type("a/b, c/d"), Ok(None));
        // Java's split drops the trailing empty piece
        assert!(parse_media_type("application/json/").unwrap().is_some());
        assert_eq!(parse_media_type("application"), Err("invalid media-type [application]".to_string()));
        for bad in ["application/json; charset", "application/json;a=b=c", "application/json;a =b", "application/json;a= b"] {
            assert_eq!(parse_media_type(bad), Err(format!("invalid parameters for header [{bad}]")));
        }
    }

    #[test]
    fn the_registry_checks_registered_parameters_only() {
        let t = |h: &str| XContentType::from_media_type(h).unwrap();
        assert_eq!(t("application/x-ndjson"), Some(XContentType::Json));
        assert_eq!(t("application/json;compatible-with=x"), Some(XContentType::Json));
        assert_eq!(t("application/vnd.elasticsearch+json;compatible-with=9"), Some(XContentType::VndJson));
        assert_eq!(t("application/vnd.elasticsearch+json;compatible-with=+9"), None);
        assert_eq!(t("text/plain"), None);
        assert_eq!(XContentType::from_format("JSON"), Some(XContentType::Json));
        assert_eq!(XContentType::from_format("txt"), None);
    }

    #[test]
    fn versions_follow_rest_compatible_version_helper() {
        let h = |a: Option<&str>, c: Option<&str>| {
            let mut v = Vec::new();
            if let Some(a) = a {
                v.push(("accept".to_string(), a.to_string()));
            }
            if let Some(c) = c {
                v.push(("content-type".to_string(), c.to_string()));
            }
            v
        };
        let vnd = |n: &str| format!("application/vnd.elasticsearch+json;compatible-with={n}");
        let version = |a: Option<&str>, c: Option<&str>, body: bool| match parse_request_media_types(&h(a, c), body) {
            Ok(m) => Ok(m.rest_api_version),
            Err(HeaderFailure::MediaType(names, e)) => Err(format!("{names:?} {}", e.reason)),
            Err(HeaderFailure::NumberFormat) => Err("NFE".to_string()),
        };
        assert_eq!(version(None, None, true), Ok(None));
        assert_eq!(version(Some(&vnd("9")), None, false), Ok(Some(9)));
        assert_eq!(version(Some(&vnd("8")), Some(&vnd("8")), true), Ok(Some(8)));
        assert_eq!(version(Some(&vnd("8")), None, false), Ok(Some(8)));
        assert_eq!(version(Some(&vnd("x")), None, false), Err("NFE".to_string()));
        assert_eq!(version(Some("application/json;compatible-with=300"), None, false), Err("NFE".to_string()));
        assert_eq!(
            version(Some(&vnd("7")), None, false),
            Err(format!(
                "[\"Content-Type\", \"Accept\"] Accept version must be either version 9 or 8, but found 7. Accept={}",
                vnd("7")
            ))
        );
        assert_eq!(
            version(None, Some(&vnd("9")), true),
            Err(format!(
                "[\"Content-Type\", \"Accept\"] A compatible version is required on both Content-Type and Accept headers if \
                 either one has requested a compatible version. Accept=null, Content-Type={}",
                vnd("9")
            ))
        );
        assert_eq!(version(Some(" "), None, false), Err("[\"Accept\"] Header [Accept] cannot be empty.".to_string()));
        assert_eq!(
            version(None, Some("bogus"), false),
            Err("[\"Content-Type\"] invalid media-type [bogus]".to_string())
        );
    }

    #[test]
    fn source_content_types_ignore_parameters() {
        let t = |raw: &str| parse_content_type(raw).map_err(|e| e.reason);
        assert_eq!(t("application/vnd.elasticsearch+json;compatible-with=x"), Ok(Some(XContentType::VndJson)));
        assert_eq!(t("Application/JSON; charset=UTF-8"), Ok(Some(XContentType::Json)));
        assert_eq!(t("application/*"), Ok(Some(XContentType::Json)));
        assert_eq!(t("application/yaml"), Ok(Some(XContentType::Yaml)));
        assert_eq!(t("*/*"), Ok(None));
        assert_eq!(t("text/plain"), Ok(None));
        // Java's split keeps a lone empty piece but drops trailing ones
        assert_eq!(t(""), Err("invalid Content-Type header []".to_string()));
        assert_eq!(t(" ;"), Err("empty Content-Type header".to_string()));
        assert_eq!(t("application/"), Err("invalid Content-Type header [application/]".to_string()));
        assert_eq!(t("a/b/c"), Err("invalid Content-Type header [a/b/c]".to_string()));
        assert_eq!(t("application/json,text/plain"), Err("invalid Content-Type header [application/json,text/plain]".to_string()));
    }
}
