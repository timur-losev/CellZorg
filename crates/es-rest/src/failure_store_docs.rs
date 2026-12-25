// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/bulk/FailureStoreDocumentConverter.java (transformFailedRequest, createSource)
//   action/bulk/BulkOperation.java (shouldRedirectRequestToFailureStore)
//   ExceptionsHelper.java (limitedStackTrace, printLimitedStackTrace, the captions)
//   common/xcontent/XContentElasticsearchExtension.java (DEFAULT_FORMATTER)
//
// A document that failed on its way into a data stream whose failure
// store is enabled is written to that failure store instead, as a new
// document describing the failure: the time, the original document (its
// id, routing, index and source) and the error (its type, message and a
// short stack trace).
//
// The stack trace cannot be the JVM's: it holds the exception's and its
// causes' type names and messages, each on its own line, as
// printLimitedStackTrace prints them, without the stack frames
// (DIVERGENCES D-0089). The ingest headers (pipeline_origin,
// processor_tag, processor_type) come from processors, which this node
// does not run, so those fields never appear.

use es_index::errors::EsException;

use crate::documents::WriteItem;

/// BulkOperation.shouldRedirectRequestToFailureStore for the error: version
/// conflicts and back pressure (rejected executions, tripped circuit
/// breakers, 429s) are not redirected; a cluster block is redirected unless
/// it is retryable (the retryable blocks answer 503) or answers 429. A
/// feature this node refuses is not a failure Elasticsearch would have, so
/// it is never stored.
pub(crate) fn redirectable(e: &EsException) -> bool {
    match e.error_type.as_str() {
        "version_conflict_engine_exception" | "es_rejected_execution_exception" | "circuit_breaking_exception" => false,
        "cluster_block_exception" => e.status != 503 && e.status != 429,
        "feature_not_supported" => false,
        _ => e.status != 429,
    }
}

/// FailureStoreDocumentConverter.transformFailedRequest: a create request
/// for the data stream `target` (its failure store) whose source describes
/// the failed document `item` (the index it named: `document_index`) and
/// the error. A document whose source does not parse fails the conversion.
pub(crate) fn failure_store_item(item: &WriteItem, document_index: &str, target: &str, e: &EsException, now_millis: i64) -> Result<WriteItem, EsException> {
    let source = failure_document(item, document_index, e, now_millis)?;
    let mut redirected = WriteItem::new(target.to_string());
    redirected.create = true;
    redirected.source = source;
    redirected.write_to_failure_store = true;
    Ok(redirected)
}

/// FailureStoreDocumentConverter.createSource
fn failure_document(item: &WriteItem, document_index: &str, e: &EsException, now_millis: i64) -> Result<Vec<u8>, EsException> {
    // Objects.requireNonNull(source, "source must not be null"): a delete
    // has no index request to convert
    if item.delete || item.update.is_some() {
        return Err(EsException::new("null_pointer_exception", "source must not be null", 500));
    }
    let string = |s: &str| serde_json::to_string(s).expect("a string serializes");
    let timestamp = es_data::date::DateFormatter::for_pattern("strict_date_optional_time_nanos")
        .ok()
        .and_then(|f| f.format_millis(now_millis).ok())
        .ok_or_else(|| EsException::internal("the failure document's timestamp does not print"))?;
    let mut out = String::new();
    out.push_str(&format!(r#"{{"@timestamp":{},"document":{{"#, string(&timestamp)));
    if let Some(id) = &item.id {
        out.push_str(&format!(r#""id":{},"#, string(id)));
    }
    if let Some(routing) = &item.routing {
        out.push_str(&format!(r#""routing":{},"#, string(routing)));
    }
    out.push_str(&format!(r#""index":{},"source":"#, string(document_index)));
    // IndexRequest.sourceAsMap, then mapContents: the source as a map
    let root = es_data::json::parse(&item.source).map_err(crate::admin::body_parse_error)?;
    crate::ingest::write_as_map(&root, &mut out)?;
    out.push_str(r#"},"error":{"#);
    let message = if e.null_reason { "null".to_string() } else { string(&e.reason) };
    out.push_str(&format!(
        r#""type":{},"message":{message},"stack_trace":{}}}}}"#,
        string(&e.error_type),
        string(&limited_stack_trace(e))
    ));
    Ok(out.into_bytes())
}

/// ExceptionsHelper.limitedStackTrace without the stack frames: the
/// exception's line, then its suppressed exceptions ("Suppressed: ", one
/// tab further in) and its cause ("Caused by: "), each line ending in a
/// line feed.
fn limited_stack_trace(e: &EsException) -> String {
    fn print(e: &EsException, caption: &str, prefix: &str, out: &mut String) {
        out.push_str(prefix);
        out.push_str(caption);
        out.push_str(&e.error_type);
        if !e.null_reason {
            out.push_str(": ");
            out.push_str(&e.reason);
        }
        out.push('\n');
        let nested = format!("{prefix}\t");
        for s in &e.suppressed {
            print(s, "Suppressed: ", &nested, out);
        }
        if let Some(cause) = &e.caused_by {
            print(cause, "Caused by: ", prefix, out);
        }
    }
    let mut out = String::new();
    print(e, "", "", &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_failure_document_describes_the_document_and_the_error() {
        let mut item = WriteItem::new("logs-a".into());
        item.id = Some("1".into());
        item.source = br#"{"@timestamp":"2020-12-12","count":"x"}"#.to_vec();
        let e = EsException::new("document_parsing_exception", "[1:35] failed to parse field [count]", 400)
            .with_cause(EsException::illegal_argument("For input string: \"x\""));
        let redirected = failure_store_item(&item, "logs-a", "logs-a", &e, 1_798_192_800_123).unwrap();
        assert!(redirected.create && redirected.write_to_failure_store && redirected.id.is_none());
        let doc: serde_json::Value = serde_json::from_slice(&redirected.source).unwrap();
        assert_eq!(doc["@timestamp"], "2026-12-25T10:00:00.123Z");
        assert_eq!(doc["document"]["id"], "1");
        assert!(doc["document"].get("routing").is_none());
        assert_eq!(doc["document"]["index"], "logs-a");
        assert_eq!(doc["document"]["source"]["count"], "x");
        assert_eq!(doc["error"]["type"], "document_parsing_exception");
        assert_eq!(doc["error"]["message"], "[1:35] failed to parse field [count]");
        assert_eq!(
            doc["error"]["stack_trace"],
            "document_parsing_exception: [1:35] failed to parse field [count]\nCaused by: illegal_argument_exception: For input string: \"x\"\n"
        );
    }

    #[test]
    fn version_conflicts_and_back_pressure_are_not_redirected() {
        assert!(!redirectable(&EsException::new("version_conflict_engine_exception", "x", 409)));
        assert!(!redirectable(&EsException::new("es_rejected_execution_exception", "x", 429)));
        assert!(!redirectable(&EsException::new("cluster_block_exception", "x", 429)));
        assert!(redirectable(&EsException::new("cluster_block_exception", "x", 403)));
        assert!(redirectable(&EsException::new("document_parsing_exception", "x", 400)));
        assert!(!redirectable(&EsException::not_supported("x")));
        let mut delete = WriteItem::new("logs-a".into());
        delete.delete = true;
        let e = failure_store_item(&delete, "logs-a", "logs-a", &EsException::illegal_argument("x"), 0).unwrap_err();
        assert_eq!(e.error_type, "null_pointer_exception");
    }
}
