// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/search/TransportMultiSearchAction.java (the estimate constants,
//     estimateActualBytes, estimateHitBytes, estimateValueBytes,
//     estimateExceptionBytes, estimateShardFailureBytes, estimateFailureBytes)
//   common/io/stream/StreamOutput.java (writeVInt, writeString, writeText,
//     writeArray), common/lucene/Lucene.java (writeExplanation),
//   search/fetch/subphase/highlight/HighlightField.java (writeTo): the wire
//     sizes the estimate counts for highlights and explanations
//
// What a buffered sub-search response of a multi-search costs the
// coordinating node, as Elasticsearch estimates it to reserve on the
// request circuit breaker: a fixed shell, and per hit a shell, its source
// bytes, its field entries and their values, its sort values, its
// highlights and explanation (twice their wire size) and its inner hits;
// shard failures by their exceptions.
//
// Elasticsearch measures the Java objects of the response; this node
// measures the response it rendered, which carries the same figures: the
// source as stored, each field's values by their JSON type, the
// highlights' and explanations' text. What the JSON does not show is
// counted as follows (DIVERGENCES D-0070): exceptions have no stack
// frames, a shard failure's reason is its detailed message rather than a
// stack trace, and the aggregations, suggestions and profile, which
// Elasticsearch charges at the query phase or by their wire size, are not
// counted.

use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;

/// TransportMultiSearchAction.MSEARCH_RESPONSE_BREAKER_LABEL
pub const MSEARCH_RESPONSE_BREAKER_LABEL: &str = "msearch[response]";
/// TransportMultiSearchAction.MSEARCH_FAILURE_BREAKER_LABEL
pub const MSEARCH_FAILURE_BREAKER_LABEL: &str = "msearch[failure]";

const BASE_RESPONSE_OVERHEAD: i64 = 512;
const PER_HIT_OBJECT_OVERHEAD: i64 = 400;
const PER_FIELD_OVERHEAD: i64 = 200;
const SERIALISED_BYTES_HEAP_OVERHEAD_FACTOR: i64 = 2;
const PER_SHARD_FAILURE_OVERHEAD: i64 = 160;
const BASE_FAILURE_ITEM_OVERHEAD: i64 = 64;

/// The metadata fields a hit renders beside `_id` and `_index`
/// (SearchHit's metaFields), as opposed to its document fields under
/// `fields`.
const METADATA_FIELDS: [&str; 2] = ["_routing", "_ignored"];

/// String.length(): UTF-16 code units
fn java_length(s: &str) -> i64 {
    s.encode_utf16().count() as i64
}

/// StreamOutput.writeVInt's size
fn vint_size(v: i64) -> i64 {
    let mut v = v as u32;
    let mut n = 1;
    while v >= 0x80 {
        v >>= 7;
        n += 1;
    }
    n
}

/// StreamOutput.writeString's size: the length in chars, then each char
/// as one to three UTF-8 bytes
fn string_wire_size(s: &str) -> i64 {
    let bytes: i64 = s
        .encode_utf16()
        .map(|c| match c {
            0..=0x7f => 1,
            0x80..=0x7ff => 2,
            _ => 3,
        })
        .sum();
    vint_size(java_length(s)) + bytes
}

/// StreamOutput.writeText's size: a four byte length, then UTF-8
fn text_wire_size(s: &str) -> i64 {
    4 + s.len() as i64
}

/// The byte offsets of the starts of the lines of a text, to turn the
/// parser's (line, byte column) positions into spans.
struct Lines(Vec<usize>);

impl Lines {
    fn of(text: &[u8]) -> Lines {
        let mut starts = vec![0];
        starts.extend(text.iter().enumerate().filter(|(_, b)| **b == b'\n').map(|(i, _)| i + 1));
        Lines(starts)
    }

    /// The length of a value's text, its first token to its last.
    fn span(&self, n: &JNode) -> i64 {
        let at = |(line, column): (usize, usize)| self.0[line - 1] + column - 1;
        (at(n.end) + 1 - at((n.line, n.column))) as i64
    }
}

fn get<'a>(n: &'a JNode, key: &str) -> Option<&'a JNode> {
    match &n.val {
        JVal::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn str_of(n: &JNode) -> Option<&str> {
    match &n.val {
        JVal::Str(s) => Some(s),
        _ => None,
    }
}

/// estimateValueBytes over a value as the response renders it: a string,
/// a number (any numeric type), or anything else
fn estimate_value_bytes(n: &JNode) -> i64 {
    match &n.val {
        JVal::Str(s) => 32 + java_length(s),
        JVal::Num { .. } => 24,
        _ => 32,
    }
}

/// A field's values: an array's elements, else the one value.
fn values(n: &JNode) -> Vec<&JNode> {
    match &n.val {
        JVal::Arr(items) => items.iter().collect(),
        _ => vec![n],
    }
}

/// Lucene.writeExplanation's size over a rendered explanation. A
/// rendered explanation does not say whether it matched: one with a value
/// of zero is taken as a no-match, which writes no value.
fn explanation_wire_size(n: &JNode) -> i64 {
    let description = get(n, "description").and_then(str_of).unwrap_or_default();
    let details: Vec<&JNode> = match get(n, "details").map(|d| &d.val) {
        Some(JVal::Arr(items)) => items.iter().collect(),
        _ => Vec::new(),
    };
    let is_match = match get(n, "value").map(|v| &v.val) {
        Some(JVal::Num { raw, .. }) => raw.parse::<f64>().map_or(true, |v| v != 0.0),
        _ => false,
    };
    // the boolean, the description, the details as an array, and a
    // float's tag byte and four bytes
    1 + string_wire_size(description)
        + vint_size(details.len() as i64)
        + details.iter().map(|d| explanation_wire_size(d)).sum::<i64>()
        + if is_match { 5 } else { 0 }
}

/// estimateHitBytes
fn estimate_hit_bytes(hit: &JNode, lines: &Lines) -> i64 {
    let mut bytes = PER_HIT_OBJECT_OVERHEAD;
    if let Some(source) = get(hit, "_source") {
        bytes += lines.span(source);
    }
    let document_fields: Vec<&JNode> = match get(hit, "fields").map(|f| &f.val) {
        Some(JVal::Obj(fields)) => fields.iter().map(|(_, v)| v).collect(),
        _ => Vec::new(),
    };
    let metadata_fields: Vec<&JNode> = METADATA_FIELDS.iter().filter_map(|k| get(hit, k)).collect();
    bytes += (document_fields.len() + metadata_fields.len()) as i64 * PER_FIELD_OVERHEAD;
    for field in document_fields.iter().chain(metadata_fields.iter()) {
        bytes += values(field).into_iter().map(estimate_value_bytes).sum::<i64>();
    }
    if let Some(JVal::Arr(sort)) = get(hit, "sort").map(|s| &s.val) {
        if !sort.is_empty() {
            // the SearchSortValues shell and both arrays; the raw values
            // of string sorts are BytesRefs (32 bytes), of numeric ones
            // numbers (24)
            bytes += 64 + sort.len() as i64 * 8;
            for v in sort {
                bytes += estimate_value_bytes(v);
                bytes += if matches!(v.val, JVal::Num { .. }) { 24 } else { 32 };
            }
        }
    }
    if let Some(JVal::Obj(highlights)) = get(hit, "highlight").map(|h| &h.val) {
        if !highlights.is_empty() {
            // writeCollection of HighlightField.writeTo
            let mut wire = vint_size(highlights.len() as i64);
            for (name, fragments) in highlights {
                wire += string_wire_size(name) + 1;
                if let JVal::Arr(fragments) = &fragments.val {
                    wire += vint_size(fragments.len() as i64);
                    wire += fragments.iter().filter_map(str_of).map(text_wire_size).sum::<i64>();
                }
            }
            bytes += SERIALISED_BYTES_HEAP_OVERHEAD_FACTOR * wire;
        }
    }
    if let Some(explanation) = get(hit, "_explanation") {
        bytes += SERIALISED_BYTES_HEAP_OVERHEAD_FACTOR * explanation_wire_size(explanation);
    }
    if let Some(JVal::Obj(inner)) = get(hit, "inner_hits").map(|i| &i.val) {
        for (_, inner_hits) in inner {
            if let Some(JVal::Arr(hits)) = get(inner_hits, "hits").and_then(|h| get(h, "hits")).map(|h| &h.val) {
                bytes += hits.iter().map(|h| estimate_hit_bytes(h, lines)).sum::<i64>();
            }
        }
    }
    bytes
}

/// estimateExceptionBytes over a rendered exception (no stack frames):
/// its shell, its message, its causes, at most ten levels deep
fn rendered_exception_bytes(n: &JNode, depth_remaining: i32) -> i64 {
    if depth_remaining == 0 {
        return 0;
    }
    let mut bytes = 96 + 16;
    if let Some(reason) = get(n, "reason").and_then(str_of) {
        bytes += 32 + java_length(reason);
    }
    if let Some(cause) = get(n, "caused_by") {
        bytes += rendered_exception_bytes(cause, depth_remaining - 1);
    }
    bytes
}

/// RamUsageEstimator.sizeOf(String): the String's shell and its char
/// array, aligned to eight bytes
fn string_ram(s: &str) -> i64 {
    let size = 24 + 16 + 2 * java_length(s);
    (size + 7) / 8 * 8
}

/// The detailed message of a rendered exception: type[reason]; nested:
/// over its causes.
fn detailed_message(n: &JNode) -> String {
    let mut out = String::new();
    let mut at = Some(n);
    while let Some(e) = at {
        if !out.is_empty() {
            out.push_str("; nested: ");
        }
        out.push_str(&format!(
            "{}[{}]",
            get(e, "type").and_then(str_of).unwrap_or_default(),
            get(e, "reason").and_then(str_of).unwrap_or_default()
        ));
        at = get(e, "caused_by");
    }
    out
}

/// estimateShardFailureBytes over the response's shard failures
fn shard_failure_bytes(failures: &[JNode]) -> i64 {
    failures
        .iter()
        .map(|f| {
            let reason = get(f, "reason");
            PER_SHARD_FAILURE_OVERHEAD
                + reason.map_or(0, |r| rendered_exception_bytes(r, 10))
                + reason.map_or(0, |r| string_ram(&detailed_message(r)))
        })
        .sum()
}

/// estimateActualBytes over a sub-search's rendered response.
pub fn estimate_actual_bytes(body: &str) -> i64 {
    let mut bytes = BASE_RESPONSE_OVERHEAD;
    let Ok(root) = es_data::json::parse(body.as_bytes()) else {
        return bytes;
    };
    let lines = Lines::of(body.as_bytes());
    if let Some(JVal::Arr(hits)) = get(&root, "hits").and_then(|h| get(h, "hits")).map(|h| &h.val) {
        bytes += hits.iter().map(|h| estimate_hit_bytes(h, &lines)).sum::<i64>();
    }
    if let Some(JVal::Arr(failures)) = get(&root, "_shards").and_then(|s| get(s, "failures")).map(|f| &f.val) {
        bytes += shard_failure_bytes(failures);
    }
    bytes
}

/// estimateExceptionBytes over an exception of this node (no stack
/// frames)
fn exception_bytes(e: &EsException, depth_remaining: i32) -> i64 {
    if depth_remaining == 0 {
        return 0;
    }
    let mut bytes = 96 + 16;
    if !e.null_reason {
        bytes += 32 + java_length(&e.reason);
    }
    if let Some(cause) = &e.caused_by {
        bytes += exception_bytes(cause, depth_remaining - 1);
    }
    for suppressed in &e.suppressed {
        bytes += exception_bytes(suppressed, depth_remaining - 1);
    }
    bytes
}

/// estimateFailureBytes: a failed sub-search's item
pub fn estimate_failure_bytes(e: &EsException) -> i64 {
    BASE_FAILURE_ITEM_OVERHEAD + exception_bytes(e, 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_cost_their_shell_and_source() {
        // the YAML suite's case: 80 hits of an empty source
        let hits: Vec<String> = (1..=80).map(|i| format!(r#"{{"_index":"i","_id":"{i}","_score":1.0,"_source":{{}}}}"#)).collect();
        let body = format!(r#"{{"took":1,"hits":{{"total":{{"value":80,"relation":"eq"}},"hits":[{}]}}}}"#, hits.join(","));
        assert_eq!(estimate_actual_bytes(&body), 512 + 80 * (400 + 2));
        let pretty = "{\n  \"hits\" : {\n    \"hits\" : [\n      {\n        \"_source\" : {\n          \"a\" : 1\n        },\n        \"_routing\" : \"r\"\n      }\n    ]\n  }\n}";
        assert_eq!(estimate_actual_bytes(pretty), 512 + 400 + "{\n          \"a\" : 1\n        }".len() as i64 + 200 + 32 + 1);
    }

    #[test]
    fn fields_sorts_and_highlights_are_counted() {
        let body = r#"{"hits":{"hits":[{"fields":{"a":["xy",3]},"sort":["k",5],"highlight":{"t":["<em>a</em>"]}}]}}"#;
        let hl = 2 * (1 + (1 + 1) + 1 + 1 + (4 + 10));
        assert_eq!(estimate_actual_bytes(body), 512 + 400 + 200 + (32 + 2) + 24 + (64 + 16 + (32 + 1) + 32 + 24 + 24) + hl);
    }

    #[test]
    fn failures_count_their_messages() {
        let e = EsException::new("index_not_found_exception", "no such index [x]", 404);
        assert_eq!(estimate_failure_bytes(&e), 64 + 96 + 16 + 32 + 17);
    }
}
