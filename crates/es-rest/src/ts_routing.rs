// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/cluster/routing/IndexRouting.java
//     (ExtractFromSource: its parser configuration, defaultOnEmpty; ForRoutingPath.hashSource,
//     hashRoutingFields)
//   server/src/main/java/org/elasticsearch/cluster/routing/RoutingHashBuilder.java
//     (extractObject, extractArray, extractItem)
//   server/src/main/java/org/elasticsearch/common/xcontent/XContentParserUtils.java (expectValueToken)
//   server/src/main/java/org/elasticsearch/cluster/routing/IndexRouting.java
//     (ForIndexDimensions.hashSource, buildTsid: its failures)
//   server/src/main/java/org/elasticsearch/cluster/metadata/DataStream.java
//     (getTimeSeriesTimestamp, TS_EXTRACT_CONFIG, TIMESTAMP_FORMATTER,
//     getTimestampFromParser, getCanonicalTimestampBound, TimestampError)
//
// How the coordinating node routes a document into a time_series index.
// The source is read through an include filter of the index's routing paths,
// where field names with dots match as paths. Every string, number and
// boolean leaf left is hashed under its dotted path; a number hashes as its
// source text. The hash of those hashes picks the shard and becomes the
// request's routing (ExtractFromSource.postProcess).

use es_data::json::{parse, JVal, Node};
use es_data::time_series::RoutingHashBuilder;
use es_index::errors::EsException;

use es_data::source_filter::{FilterPath, FilterPathBasedFilter};
use es_data::token_filter::{filter_root, Inclusion, TokenFilter, Tree};

fn extracting_error(message: &str) -> EsException {
    EsException::illegal_argument(format!("Error extracting routing: {message}"))
}

/// ExtractFromSource.defaultOnEmpty
fn no_routing_fields() -> EsException {
    extracting_error("source didn't contain any routing fields")
}

/// ForRoutingPath.hashSource: the routing hash of a JSON source, its fields
/// filtered by the index's routing paths.
pub fn routing_hash(source: &[u8], routing_paths: &[String]) -> Result<i32, EsException> {
    let root = match parse(source) {
        Ok(root) => root,
        // the parser has no first token
        Err(_) if source.iter().all(u8::is_ascii_whitespace) => return Err(no_routing_fields()),
        // a JSON failure is no ParsingException: it is not wrapped
        Err(e) => return Err(crate::admin::body_parse_error(e)),
    };
    let mut builder = RoutingHashBuilder::default();
    // withFiltering(null, includePaths, null, true)
    let Some(paths) = FilterPath::compile(routing_paths)? else {
        return Err(no_routing_fields());
    };
    let filter = FilterPathBasedFilter::new(paths.iter().collect(), true, true);
    match root.val {
        JVal::Obj(_) => filter_object(None, &root, &filter, &mut builder)?,
        // a value the filter leaves nothing of reads as an empty source
        _ if filter_root(&Tree::Whole(&root), &filter).is_none() => {}
        _ => {
            return Err(EsException::not_supported(
                "routing a time_series document whose source is not a JSON object is not supported yet",
            ))
        }
    }
    builder.build_hash().ok_or_else(no_routing_fields)
}

/// ForIndexDimensions.hashSource: the routing hash of the tsid a JSON
/// source's dimensions build (es_data::tsid), its failures as
/// Elasticsearch words them.
pub fn tsid_routing_hash(source: &[u8], dimensions: &[String], index_version: i32) -> Result<i32, EsException> {
    use es_data::tsid::TsidError;
    let no_dimension_fields = || EsException::illegal_argument("Error extracting tsid: source didn't contain any dimension fields");
    let root = match parse(source) {
        Ok(root) => root,
        // the parser has no first token
        Err(_) if source.iter().all(u8::is_ascii_whitespace) => return Err(no_dimension_fields()),
        Err(e) => return Err(crate::admin::body_parse_error(e)),
    };
    match es_data::tsid::build_tsid(&root, dimensions, index_version) {
        Ok(tsid) => Ok(es_data::tsid::routing_hash(&tsid)),
        Err(TsidError::NoDimensionFields) => Err(no_dimension_fields()),
        // TsidBuilder.throwIfNoDimensions, outside the parse's catch
        Err(TsidError::Empty) => Err(EsException::illegal_argument("Dimensions are empty")),
        Err(TsidError::NotAValue { token, line, column }) => {
            let message = TsidError::parsing_message(token);
            Err(EsException::illegal_argument(format!("Error extracting tsid: {message}"))
                .with_cause(EsException::parsing(line, column, message)))
        }
        Err(TsidError::Filter(e)) => Err(e.into()),
        Err(TsidError::NotAnObject) => Err(EsException::not_supported(
            "routing a time_series document whose source is not a JSON object is not supported yet",
        )),
    }
}

/// DataStream.TimestampError: an IllegalArgumentException, so no
/// ElasticsearchException (it is its own root cause)
pub fn timestamp_error(reason: impl Into<String>) -> EsException {
    EsException::java("timestamp_error", reason)
}

/// DataStream.TIMESTAMP_FORMATTER
const TIMESTAMP_FORMAT: &str = "strict_date_optional_time_nanos||strict_date_optional_time||epoch_millis";

/// DataStream.getTimeSeriesTimestamp of a request no ingest pipeline gave
/// a raw timestamp: getTimestampFromParser over a JSON source read through
/// the include filter of @timestamp (a dotted name does not match), then
/// getCanonicalTimestampBound. Milliseconds since the epoch, to the second.
pub fn time_series_timestamp(source: &[u8]) -> Result<i64, EsException> {
    let wrap = |e: EsException| timestamp_error(format!("Error extracting data stream timestamp field: {}", e.reason)).with_cause(e);
    let unsupported =
        |what: &str| EsException::not_supported(format!("extracting the timestamp of a time_series document whose source {what} is not supported yet"));
    let root = parse(source).map_err(|_| unsupported("does not parse"))?;
    let JVal::Obj(entries) = &root.val else { return Err(unsupported("is not a JSON object")) };
    // the filtered parser has no token when nothing matches:
    // ensureExpectedToken(START_OBJECT, null)
    let Some((_, value)) = entries.iter().find(|(k, _)| k == "@timestamp") else {
        let message = "Failed to parse object: expecting token of type [START_OBJECT] but found [null]";
        return Err(wrap(EsException::parsing(root.end.0, root.end.1, message)));
    };
    let millis = match &value.val {
        JVal::Str(text) => {
            let formatter = es_data::date::DateFormatter::for_pattern(TIMESTAMP_FORMAT).expect("a built-in format");
            formatter.parse_millis(text).map_err(|e| {
                let chain = e.chain();
                if chain.is_empty() {
                    return unsupported("has an unsupported @timestamp");
                }
                wrap(es_index::time_series::exception_chain(&chain))
            })?
        }
        // parser.longValue()
        JVal::Num { raw, is_int: true } => raw.parse::<i64>().map_err(|_| unsupported("has a @timestamp out of the range of a long"))?,
        JVal::Num { raw, .. } => match raw.parse::<f64>() {
            Ok(d) if d.is_finite() && d.abs() < 9.2e18 => d as i64,
            _ => return Err(unsupported("has a @timestamp out of the range of a long")),
        },
        other => {
            let message = format!(
                "Failed to parse object: expecting token of type [VALUE_STRING] or [VALUE_NUMBER] but found [{}]",
                other.token_name()
            );
            return Err(wrap(EsException::parsing(value.line, value.column, message)));
        }
    };
    Ok(es_index::time_series_provider::canonical_bound(millis))
}

fn sub_path(path: Option<&str>, name: &str) -> String {
    match path {
        Some(p) => format!("{p}.{name}"),
        None => name.to_string(),
    }
}

/// RoutingHashBuilder.extractObject over an object the filter reads
/// through: a property included whole is extracted whole, one the filter
/// passes on is read through the property's filter.
fn filter_object<F: TokenFilter>(path: Option<&str>, node: &Node, f: &F, b: &mut RoutingHashBuilder) -> Result<(), EsException> {
    let JVal::Obj(entries) = &node.val else {
        return filter_value(path, node, f, b);
    };
    for (name, value) in entries {
        match f.include_property(name) {
            Inclusion::Exclude => {}
            Inclusion::All => extract_node(Some(&sub_path(path, name)), value, b)?,
            Inclusion::Sub(g) => filter_value(Some(&sub_path(path, name)), value, &g, b)?,
        }
    }
    Ok(())
}

/// A value under a filter: an object is read through it; an array's
/// elements are, and an object or array the filter leaves something of is
/// an element extractArray refuses; a scalar the filter keeps is hashed.
fn filter_value<F: TokenFilter>(path: Option<&str>, node: &Node, f: &F, b: &mut RoutingHashBuilder) -> Result<(), EsException> {
    match &node.val {
        JVal::Obj(_) => filter_object(path, node, f, b),
        JVal::Arr(items) => {
            for item in items {
                match item.val {
                    JVal::Obj(_) | JVal::Arr(_) => {
                        if let Some(location) = first_included(item, f) {
                            return Err(not_a_value(item, location));
                        }
                    }
                    _ => filter_value(path, item, f, b)?,
                }
            }
            Ok(())
        }
        _ => {
            if f.include_scalar() {
                extract_node(path, node, b)?;
            }
            Ok(())
        }
    }
}

/// RoutingHashBuilder.extractItem over a value included whole.
fn extract_node(path: Option<&str>, node: &Node, b: &mut RoutingHashBuilder) -> Result<(), EsException> {
    let path_text = || path.unwrap_or_default().to_string();
    match &node.val {
        JVal::Obj(entries) => {
            for (name, value) in entries {
                extract_node(Some(&sub_path(path, name)), value, b)?;
            }
        }
        // extractArray
        JVal::Arr(items) => {
            for value in items {
                if matches!(value.val, JVal::Obj(_) | JVal::Arr(_)) {
                    return Err(not_a_value(value, (value.line, value.column)));
                }
                extract_node(path, value, b)?;
            }
        }
        // optimizedText: a string's value, a number's or boolean's text
        JVal::Str(s) => b.add(&path_text(), s.as_bytes()),
        JVal::Num { raw, .. } => b.add(&path_text(), raw.as_bytes()),
        JVal::Bool(v) => b.add(&path_text(), if *v { b"true" } else { b"false" }),
        JVal::Null => {}
    }
    Ok(())
}

/// The location of the first token of `node` a filter includes, None when
/// it includes none. A container the filter reads through is handed on
/// only once the filtered parser has read ahead to such a token, which is
/// where the parser stands (its token location) as the container's start
/// comes out.
fn first_included<F: TokenFilter>(node: &Node, f: &F) -> Option<(usize, usize)> {
    match &node.val {
        JVal::Obj(entries) => entries.iter().find_map(|(name, value)| match f.include_property(name) {
            Inclusion::Exclude => None,
            // the property's name
            Inclusion::All => Some(value.key.unwrap_or((value.line, value.column))),
            Inclusion::Sub(g) => first_included(value, &g),
        }),
        JVal::Arr(items) => items.iter().find_map(|item| first_included(item, f)),
        _ => f.include_scalar().then_some((node.line, node.column)),
    }
}

/// extractArray's expectValueToken: an array's elements are scalars or
/// nulls (Token.isValue), never objects or arrays. The ParsingException is
/// wrapped, with the location the parser reports for the element's start.
fn not_a_value(node: &Node, (line, column): (usize, usize)) -> EsException {
    let token = if matches!(node.val, JVal::Obj(_)) { "START_OBJECT" } else { "START_ARRAY" };
    let message = format!("Failed to parse object: expecting value token but found [{token}]");
    extracting_error(&message).with_cause(EsException::parsing(line, column, message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_series_timestamps_as_elasticsearch_reads_them() {
        // to the second
        assert_eq!(time_series_timestamp(br#"{"@timestamp":"2026-12-25T14:22:37.987Z","host":"a"}"#).unwrap(), 1_798_208_557_000);
        assert_eq!(time_series_timestamp(br#"{"host":"a","@timestamp":1798208557987}"#).unwrap(), 1_798_208_557_000);
        // a dotted name does not match; nothing matching fails at the end
        let e = time_series_timestamp(b"{\"host\":\"a\",\n  \"v\":2}").unwrap_err();
        assert_eq!((e.error_type.as_str(), e.status, e.is_elasticsearch), ("timestamp_error", 400, false));
        assert_eq!(
            e.reason,
            "Error extracting data stream timestamp field: Failed to parse object: expecting token of type [START_OBJECT] but found [null]"
        );
        assert_eq!(e.caused_by.as_ref().unwrap().parse_location, Some((2, 8)));
        assert!(time_series_timestamp(br#"{"@timestamp.x":1}"#).is_err());
        for (source, token) in [(r#"{"@timestamp":null,"host":"a"}"#, "VALUE_NULL"), (r#"{"@timestamp":{"x":1}}"#, "START_OBJECT"), (r#"{"@timestamp":true}"#, "VALUE_BOOLEAN")] {
            let e = time_series_timestamp(source.as_bytes()).unwrap_err();
            let message = format!("Failed to parse object: expecting token of type [VALUE_STRING] or [VALUE_NUMBER] but found [{token}]");
            assert_eq!(e.reason, format!("Error extracting data stream timestamp field: {message}"));
            let cause = e.caused_by.unwrap();
            assert_eq!((cause.reason.as_str(), cause.parse_location), (message.as_str(), Some((1, 15))));
        }
        let e = time_series_timestamp(br#"{"@timestamp":"bad","host":"a"}"#).unwrap_err();
        let format = "strict_date_optional_time_nanos||strict_date_optional_time||epoch_millis";
        assert_eq!(e.reason, format!("Error extracting data stream timestamp field: failed to parse date field [bad] with format [{format}]"));
        let cause = e.caused_by.unwrap();
        assert_eq!(cause.error_type, "illegal_argument_exception");
        assert_eq!(cause.caused_by.unwrap().reason, "Failed to parse with all enclosed parsers");
    }

    fn paths(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn hashes_the_routing_fields_as_an_elasticsearch_node() {
        // tsprobe1's first document: Elasticsearch derived the routing
        // hash its synthetic id ends with
        let src = br#"{"@timestamp": "2021-04-28T18:50:04.467Z", "metricset": "pod", "k8s": {"pod": {"uid": "abc", "name": "cat", "n": 5, "v": 1}}}"#;
        let id = "LKPxkuOhN6mELzmiyu5FowVGZCAxfWgdYvvqqMgyplK-3kXQU2S6e4Yayb4Tf__-huYu5szhulkL";
        let expected = es_data::time_series::synthetic_uid_routing_hash(&es_codec::uid::encode_id(id)).unwrap();
        let p = paths(&["metricset", "k8s.pod.u*"]);
        assert_eq!(routing_hash(src, &p).unwrap(), expected);
        // dotted field names match as paths
        let dotted = br#"{"k8s.pod.uid": "abc", "metricset": "pod", "@timestamp": 1}"#;
        assert_eq!(routing_hash(dotted, &p).unwrap(), expected);
    }

    #[test]
    fn tsid_failures_as_elasticsearch_words_them() {
        // a 9.6.0 node's time_series data stream (index.dimensions)
        let dims = paths(&["attrs.*", "b", "n", "host"]);
        let e = |src: &str| tsid_routing_hash(src.as_bytes(), &dims, 9_127_000).unwrap_err();
        let none = e(r#"{"@timestamp":"2026-12-25T15:45:04.000Z","other":1}"#);
        assert_eq!((none.error_type.as_str(), none.reason.as_str()), ("illegal_argument_exception", "Error extracting tsid: source didn't contain any dimension fields"));
        assert_eq!(e(r#"{"@timestamp":"2026-12-25T15:45:04.000Z","host":null}"#).reason, "Dimensions are empty");
        let arr = e(r#"{"@timestamp":"2026-12-25T15:45:04.000Z","host":[{"a":1}]}"#);
        assert_eq!(arr.reason, "Error extracting tsid: Failed to parse object: expecting value token but found [START_OBJECT]");
        let cause = arr.caused_by.unwrap();
        assert_eq!((cause.error_type.as_str(), cause.parse_location), ("parsing_exception", Some((1, 50))));
        assert!(tsid_routing_hash(br#"{"host":"h1"}"#, &dims, 9_127_000).is_ok());
    }

    #[test]
    fn fails_as_elasticsearch_does() {
        let p = paths(&["metricset"]);
        let reason = |src: &[u8]| routing_hash(src, &p).unwrap_err().reason;
        assert_eq!(reason(br#"{"other": 1}"#), "Error extracting routing: source didn't contain any routing fields");
        assert_eq!(reason(br#"{"metricset": null}"#), "Error extracting routing: source didn't contain any routing fields");
        assert_eq!(
            reason(br#"{"metricset": [{"a": 1}]}"#),
            "Error extracting routing: Failed to parse object: expecting value token but found [START_OBJECT]"
        );
        // an object under a routing path hashes its leaves
        assert!(routing_hash(br#"{"metricset": {"a": 1}}"#, &p).is_ok());
        assert!(routing_hash(br#"{"metricset": [7, null, true]}"#, &p).is_ok());
        // tsprobe3: arrays of objects or arrays fail at the element (an
        // element the filter reads through: at its first included token)
        let p = paths(&["k", "a.b"]);
        let e = routing_hash(br#"{"a": [{"b": "x"}]}"#, &p).unwrap_err();
        assert_eq!(e.caused_by.unwrap().parse_location, Some((1, 9)));
        let e = routing_hash(br#"{"k": [["a"]]}"#, &p).unwrap_err();
        assert_eq!(e.reason, "Error extracting routing: Failed to parse object: expecting value token but found [START_ARRAY]");
        assert_eq!(e.caused_by.unwrap().parse_location, Some((1, 8)));
        assert!(routing_hash(br#"{"k": [{}]}"#, &p).is_err());
        // an element the filter leaves nothing of is no element
        assert!(routing_hash(br#"{"a": [{"c": "x"}], "k": "z"}"#, &p).is_ok());
        for src in [&br#"[1]"#[..], br#""x""#, b"{}", b"   "] {
            assert_eq!(routing_hash(src, &p).unwrap_err().reason, "Error extracting routing: source didn't contain any routing fields");
        }
        assert_eq!(routing_hash(br#"{"k": tru}"#, &p).unwrap_err().error_type, "x_content_parse_exception");
    }
}
