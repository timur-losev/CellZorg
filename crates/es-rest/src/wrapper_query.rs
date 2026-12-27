// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/query/WrapperQueryBuilder.java
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/XContentFactory.java
//   (xContentType(byte[], int, int)) and the detectContent checks of
//   libs/x-content/impl/src/main/java/org/elasticsearch/xcontent/provider/
//   {json/JsonXContentImpl,smile/SmileXContentImpl,yaml/YamlXContentImpl,
//   cbor/CborXContentImpl}.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The wrapper query: a query given as the base64 of its source bytes.
// fromXContent reads the first field only (`query`, as Jackson's
// getBinaryValue decodes it), and doRewrite parses the bytes as a query of
// its own (parseTopLevelQuery: a fresh nested depth and clause count, no
// usage tracked) in the content type the bytes start with (JSON or Smile
// here; YAML and CBOR are refused as not supported yet). A wrapper never
// gets a boost or a name from JSON, so its rewrite is the wrapped query
// itself (the bool wrapping of doRewrite serves the Java API only). This
// node reads requests in one pass, so the rewrite runs as the query is
// parsed.

use serde_json::Value;

use core_codec_lucene::search::Query;

use crate::dsl::{err, parse_top_level_in, unsupported, Cx, DslError, FieldTypes};

const NAME: &str = "wrapper";

/// WrapperQueryBuilder.fromXContent, then doRewrite.
pub(crate) fn parse(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let source = read_source(body)?;
    // parseInnerQueryBuilder's check that the query object ended: before
    // the rewrite reads the bytes
    if body.as_object().is_some_and(|o| o.len() > 1) {
        return Err(err("parsing_exception", format!("[{NAME}] malformed query, expected [END_OBJECT] but found [FIELD_NAME]")));
    }
    parse_top_level_in(&source_query(&source)?, types, cx)
}

/// The JSON query a wrapper query's body rewrites to, None if it fails.
pub(crate) fn rewritten_json(body: &Value) -> Option<Value> {
    source_query(&read_source(body).ok()?).ok()
}

/// fromXContent: the first field, `query`, its value's bytes.
fn read_source(body: &Value) -> Result<Vec<u8>, DslError> {
    let Some((key, v)) = body.as_object().and_then(|o| o.iter().next()) else {
        return Err(err("parsing_exception", format!("[{NAME}] query malformed")));
    };
    if key != "query" {
        return Err(err("parsing_exception", format!("[{NAME}] query malformed, expected `query` but was {key}")));
    }
    let source = match v {
        Value::String(s) => es_data::document::decode_base64_mime(s).map_err(|e| err("x_content_parse_exception", e))?,
        other => {
            return Err(err(
                "x_content_parse_exception",
                format!("Current token ({}) not VALUE_STRING or VALUE_EMBEDDED_OBJECT, can not access as binary", token_name(other)),
            ))
        }
    };
    // new WrapperQueryBuilder(byte[])
    if source.is_empty() {
        return Err(err("illegal_argument_exception", "query source text cannot be null or empty"));
    }
    Ok(source)
}

/// Jackson's name of the token a JSON value starts with.
fn token_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "VALUE_NULL",
        Value::Bool(true) => "VALUE_TRUE",
        Value::Bool(false) => "VALUE_FALSE",
        Value::Number(n) if n.is_f64() => "VALUE_NUMBER_FLOAT",
        Value::Number(_) => "VALUE_NUMBER_INT",
        Value::String(_) => "VALUE_STRING",
        Value::Array(_) => "START_ARRAY",
        Value::Object(_) => "START_OBJECT",
    }
}

/// The content types XContentFactory.xContentType tells apart.
#[derive(Debug, PartialEq)]
enum Content {
    /// JSON, its text starting at the offset (after a UTF-8 byte order mark)
    Json(usize),
    Smile,
    Yaml,
    Cbor,
}

/// XContentFactory.xContentType(byte[], int, int) over non-empty bytes.
fn content_type(bytes: &[u8]) -> Option<Content> {
    let first = bytes[0];
    if first == b'{' {
        return Some(Content::Json(0));
    }
    // SmileConstants.HEADER_BYTE_1 to 3: ":)\n"
    if bytes.len() > 2 && bytes[..3] == *b":)\n" {
        return Some(Content::Smile);
    }
    if bytes.len() > 2 && bytes[..3] == *b"---" {
        return Some(Content::Yaml);
    }
    // CborXContentImpl.detectContent: an indefinite-length map, the
    // self-describe tag, or any map
    let major = |b: u8| b >> 5;
    if (first == 0xBF && bytes.len() > 1)
        || (major(first) == 6 && bytes.len() > 2 && bytes[..3] == [0xD9, 0xD9, 0xF7])
        || major(first) == 5
    {
        return Some(Content::Cbor);
    }
    // the last chance for JSON: a `{` after a byte order mark and
    // whitespace (Character.isWhitespace of the signed byte)
    let start = if bytes.len() > 3 && bytes[..3] == [0xEF, 0xBB, 0xBF] { 3 } else { 0 };
    for &b in &bytes[start..] {
        if b == b'{' {
            return Some(Content::Json(start));
        }
        if !matches!(b, b'\t' | b'\n' | 0x0B | 0x0C | b'\r' | 0x1C..=0x1F | b' ') {
            break;
        }
    }
    None
}

/// doRewrite's parse of the source bytes: one query object, in JSON (what
/// follows it is never read) or Smile; YAML and CBOR sources are refused.
fn source_query(source: &[u8]) -> Result<Value, DslError> {
    match content_type(source) {
        Some(Content::Json(start)) => {
            let (node, _) = es_data::json::parse_prefix(&source[start..]).map_err(|e| err("x_content_parse_exception", e.message))?;
            Ok(crate::admin::to_value(&node))
        }
        // es-codec's Smile decoder (a document's bytes are in a header,
        // then one value)
        Some(Content::Smile) => es_codec::smile::decode(source).map_err(|e| err("x_content_parse_exception", e.0)),
        Some(kind) => Err(unsupported(format!("a [{NAME}] query whose source is {kind:?} is not supported yet"))),
        None => Err(err("x_content_parse_exception", "Failed to derive xcontent")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detects_content() {
        assert_eq!(content_type(b"{}"), Some(Content::Json(0)));
        assert_eq!(content_type(b" \n{}"), Some(Content::Json(0)));
        assert_eq!(content_type(b"\xEF\xBB\xBF {}"), Some(Content::Json(3)));
        assert_eq!(content_type(b"---\na: 1"), Some(Content::Yaml));
        assert_eq!(content_type(b":)\n\x00"), Some(Content::Smile));
        assert_eq!(content_type(b"\xA1"), Some(Content::Cbor));
        assert_eq!(content_type(b"x{}"), None);
        assert_eq!(content_type(b"[1]"), None);
    }

    #[test]
    fn reads_the_first_field() {
        let e = read_source(&json!({})).unwrap_err();
        assert_eq!(e.reason, "[wrapper] query malformed");
        let e = read_source(&json!({"q": "e30="})).unwrap_err();
        assert_eq!(e.reason, "[wrapper] query malformed, expected `query` but was q");
        let e = read_source(&json!({"query": ""})).unwrap_err();
        assert_eq!(e.reason, "query source text cannot be null or empty");
        assert_eq!(read_source(&json!({"query": "e30="})).unwrap(), b"{}");
        let v = source_query(b"{\"match_all\":{}} trailing").unwrap();
        assert_eq!(v, json!({"match_all": {}}));
        let v = source_query(b":)\n\x00\xfa\x88match_all\xfa\xfb\xfb").unwrap();
        assert_eq!(v, json!({"match_all": {}}));
    }
}
