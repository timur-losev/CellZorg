// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/ElasticsearchException.java
//     (metadata "es." keys, setIndex / setShard / setResources, guessRootCauses)
//   server/src/main/java/org/elasticsearch/ExceptionsHelper.java (status of plain Java exceptions,
//     rethrowAndSuppress)
//   server/src/main/java/org/elasticsearch/action/ActionRequestValidationException.java (message)
//   server/src/main/java/org/elasticsearch/repositories/RepositoryException.java,
//     RepositoryMissingException.java, RepositoryVerificationException.java (messages, status)
//   server/src/main/java/org/elasticsearch/index/engine/OCCNotSupportedException.java (message, status)
//   server/src/main/java/org/elasticsearch/rest/RestStatus.java (the error statuses' names)
//
// The exceptions the node raises, as data: type name, message, HTTP status,
// the `es.`-prefixed metadata (kept in java.util.HashMap iteration order,
// which is the order Elasticsearch prints them in), the cause chain, and
// whether the exception is an ElasticsearchException (only those can be a
// root cause). Rendering to JSON lives in the REST layer.

use core_codec_lucene::java_hash::hash_map_order;
use es_data::document::DocError;

use crate::engine::EngineError;

#[derive(Debug, Clone, PartialEq)]
pub struct EsException {
    /// snake_case exception name, e.g. version_conflict_engine_exception
    pub error_type: String,
    pub reason: String,
    pub status: u16,
    /// metadata keys without the "es." prefix, in HashMap order; a value
    /// list of one renders as a string, a longer one as an array
    pub metadata: Vec<(String, Vec<String>)>,
    pub caused_by: Option<Box<EsException>>,
    /// an ElasticsearchException (as opposed to a plain Java exception)
    pub is_elasticsearch: bool,
    /// the fields an exception class adds itself (metadataToXContent), as
    /// rendered JSON members, after the `es.` metadata
    pub own_xcontent: Option<String>,
    /// ParsingException's line and column, rendered after the metadata
    pub parse_location: Option<(usize, usize)>,
    /// a Java exception without a message (getMessage() null): the reason
    /// renders as null
    pub null_reason: bool,
    /// Throwable.getSuppressed: rendered after the cause
    pub suppressed: Vec<EsException>,
    /// guessRootCauses gives none: a SearchPhaseExecutionException without
    /// shard failures (a failure of the coordinating node's reduce)
    pub no_root_cause: bool,
    /// guessRootCauses overridden (SearchPhaseExecutionException with shard
    /// failures): the root causes of its grouped shard failures' causes,
    /// rendered instead of the cause chain's
    pub root_causes: Vec<EsException>,
    /// IndexDocFailureStoreStatus of a failed write the document APIs
    /// answer (ExceptionWithFailureStoreStatus): rendered last, never in
    /// the root causes; None for NOT_APPLICABLE_OR_UNKNOWN
    pub failure_store: Option<&'static str>,
    /// BulkItemResponse.Failure.failureStoreCause: why a document that
    /// failed could not be stored in its failure store; rendered after the
    /// suppressed exceptions as one of them (additionalSuppressed), never
    /// in the root causes
    pub failure_store_cause: Option<Box<EsException>>,
    /// the body headers of the ElasticsearchWrapperException this
    /// exception came wrapped in (IngestProcessorException,
    /// IngestPipelineException: the processor's type and tag, the
    /// pipelines running). unwrapCause drops the wrapper whenever an
    /// exception is rendered, so they never render; the failure store
    /// document reads them.
    pub wrapper_headers: Vec<(String, Vec<String>)>,
}

impl std::fmt::Display for EsException {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.error_type, self.reason)
    }
}

impl std::error::Error for EsException {}

impl EsException {
    pub fn new(error_type: &str, reason: impl Into<String>, status: u16) -> Self {
        EsException {
            error_type: error_type.to_string(),
            reason: reason.into(),
            status,
            metadata: Vec::new(),
            caused_by: None,
            is_elasticsearch: true,
            own_xcontent: None,
            parse_location: None,
            null_reason: false,
            suppressed: Vec::new(),
            no_root_cause: false,
            root_causes: Vec::new(),
            failure_store: None,
            failure_store_cause: None,
            wrapper_headers: Vec::new(),
        }
    }

    /// ExceptionsHelper.rethrowAndSuppress: the first failure, carrying the
    /// others as suppressed; None when there is none.
    pub fn first_suppressing_others(mut failures: Vec<EsException>) -> Option<EsException> {
        if failures.is_empty() {
            return None;
        }
        let mut main = failures.remove(0);
        main.suppressed.extend(failures);
        Some(main)
    }

    /// A plain Java exception; IllegalArgumentException and friends map to
    /// 400 (ExceptionsHelper.status).
    pub fn java(error_type: &str, reason: impl Into<String>) -> Self {
        EsException { is_elasticsearch: false, ..EsException::new(error_type, reason, 400) }
    }

    pub fn illegal_argument(reason: impl Into<String>) -> Self {
        Self::java("illegal_argument_exception", reason)
    }

    /// COMPATIBILITY §5: a valid request this port does not handle yet.
    pub fn not_supported(reason: impl Into<String>) -> Self {
        Self::new("feature_not_supported", reason, 400)
    }

    pub fn internal(reason: impl Into<String>) -> Self {
        EsException { is_elasticsearch: false, ..EsException::new("exception", reason, 500) }
    }

    /// A boxed failure: the exception it carries (a circuit breaker's
    /// trip), else an internal one with its message.
    pub fn from_error(e: Box<dyn std::error::Error + Send + Sync>) -> Self {
        match e.downcast::<EsException>() {
            Ok(whole) => *whole,
            Err(e) => EsException::internal(e.to_string()),
        }
    }

    /// ActionRequestValidationException: "Validation Failed: 1: a;2: b;"
    pub fn validation(errors: &[String]) -> Self {
        let mut reason = String::from("Validation Failed: ");
        for (i, e) in errors.iter().enumerate() {
            reason.push_str(&format!("{}: {e};", i + 1));
        }
        Self::new("action_request_validation_exception", reason, 400)
    }

    /// org.elasticsearch.common.ValidationException (the base class:
    /// `validation_exception`, same message layout), e.g. from the shard
    /// limit check.
    pub fn validation_base(errors: &[String]) -> Self {
        Self { error_type: "validation_exception".into(), ..Self::validation(errors) }
    }

    /// IndexNotFoundException for a name that resolves to nothing.
    pub fn index_not_found(index: &str) -> Self {
        Self::new("index_not_found_exception", format!("no such index [{index}]"), 404)
            .with_resource("index_or_alias", index)
            .with_index(index, "_na_")
    }

    /// IndexClosedException: "closed", with the index metadata.
    pub fn index_closed(index: &str, uuid: &str) -> Self {
        Self::new("index_closed_exception", "closed", 400).with_index(index, uuid)
    }

    /// IndexNotFoundException(String customMessage, String index):
    /// "no such index [index] and customMessage".
    pub fn index_not_found_because(index: &str, message: &str) -> Self {
        Self::new("index_not_found_exception", format!("no such index [{index}] and {message}"), 404)
            .with_resource("index_or_alias", index)
            .with_index(index, "_na_")
    }

    /// IndexNotFoundException((String) null) with the resources
    /// ("index_expression", expressions): no index metadata, the expressions
    /// as a list.
    pub fn index_expressions_not_found(expressions: &[String]) -> Self {
        Self::new("index_not_found_exception", "no such index [null]", 404)
            .with_meta("resource.type", "index_expression")
            .with_meta_list("resource.id", expressions)
    }

    /// InvalidIndexNameException(name, description).
    pub fn invalid_index_name(name: &str, description: &str) -> Self {
        Self::new("invalid_index_name_exception", format!("Invalid index name [{name}], {description}"), 400)
            .with_index(name, "_na_")
    }

    /// ParsingException(location, msg)
    pub fn parsing(line: usize, column: usize, reason: impl Into<String>) -> Self {
        EsException { parse_location: Some((line, column)), ..EsException::new("parsing_exception", reason, 400) }
    }

    pub fn with_cause(mut self, cause: EsException) -> Self {
        self.caused_by = Some(Box::new(cause));
        self
    }

    /// add `es.<key>` metadata keeping java.util.HashMap iteration order
    pub fn with_meta(self, key: &str, value: &str) -> Self {
        self.with_meta_list(key, &[value.to_string()])
    }

    /// addMetadata(key, List<String>)
    pub fn with_meta_list(mut self, key: &str, values: &[String]) -> Self {
        self.metadata.retain(|(k, _)| k != key);
        self.metadata.push((key.to_string(), values.to_vec()));
        let prefixed: Vec<String> = self.metadata.iter().map(|(k, _)| format!("es.{k}")).collect();
        let keys: Vec<&str> = prefixed.iter().map(String::as_str).collect();
        let order = hash_map_order(&keys);
        self.metadata = order.into_iter().map(|i| self.metadata[i].clone()).collect();
        self
    }

    /// ElasticsearchException.setIndex
    pub fn with_index(self, name: &str, uuid: &str) -> Self {
        self.with_meta("index", name).with_meta("index_uuid", uuid)
    }

    /// ElasticsearchException.setShard
    pub fn with_shard(self, name: &str, uuid: &str, shard: u32) -> Self {
        self.with_index(name, uuid).with_meta("shard", &shard.to_string())
    }

    /// ElasticsearchException.setResources (a single resource id)
    pub fn with_resource(self, resource_type: &str, id: &str) -> Self {
        self.with_meta("resource.type", resource_type).with_meta("resource.id", id)
    }

    /// ElasticsearchException.guessRootCauses: the deepest
    /// ElasticsearchException of the cause chain; a plain exception at the
    /// top stands for itself.
    pub fn root_cause(&self) -> &EsException {
        // ElasticsearchException.guessRootCauses: an ElasticsearchException
        // descends into ElasticsearchException causes; an
        // XContentParseException also into XContentParseException causes
        let mut cur = self;
        while let Some(c) = &cur.caused_by {
            let descend = if cur.is_elasticsearch {
                c.is_elasticsearch
            } else {
                is_x_content_parse_exception(&cur.error_type)
                    && (c.is_elasticsearch || is_x_content_parse_exception(&c.error_type))
            };
            if !descend {
                break;
            }
            cur = c;
        }
        cur
    }
}

/// RepositoryException(repository, msg): "[repository] msg" ("_na" for no
/// repository); 500, whatever its cause (ElasticsearchException.status
/// only unwraps wrapper exceptions).
pub fn repository(name: Option<&str>, msg: &str, cause: Option<EsException>) -> EsException {
    let e = EsException::new("repository_exception", format!("[{}] {msg}", name.unwrap_or("_na")), 500);
    match cause {
        Some(c) => e.with_cause(c),
        None => e,
    }
}

/// RepositoryMissingException: "[repository] missing", 404.
pub fn repository_missing(name: &str) -> EsException {
    EsException::new("repository_missing_exception", format!("[{name}] missing"), 404)
}

/// RepositoryVerificationException: always 500.
pub fn repository_verification(name: &str, msg: &str, cause: Option<EsException>) -> EsException {
    let e = EsException::new("repository_verification_exception", format!("[{name}] {msg}"), 500);
    match cause {
        Some(c) => e.with_cause(c),
        None => e,
    }
}

/// XContentParseException and its subclasses (NamedObjectNotFoundException,
/// XContentEOFException)
fn is_x_content_parse_exception(error_type: &str) -> bool {
    matches!(error_type, "x_content_parse_exception" | "named_object_not_found_exception" | "x_content_e_o_f_exception")
}

/// Exception types that are plain Java / Jackson exceptions rather than
/// ElasticsearchExceptions (they never become a root cause).
pub fn is_java_exception(error_type: &str) -> bool {
    matches!(
        error_type,
        "illegal_argument_exception"
            | "illegal_state_exception"
            | "number_format_exception"
            | "array_index_out_of_bounds_exception"
            | "index_out_of_bounds_exception"
            | "string_index_out_of_bounds_exception"
            | "invocation_target_exception"
            | "arithmetic_exception"
            | "unsupported_operation_exception"
            | "no_such_element_exception"
            | "concurrent_modification_exception"
            | "null_pointer_exception"
            | "negative_array_size_exception"
            | "wrong_method_type_exception"
            | "class_cast_exception"
            | "date_time_parse_exception"
            | "date_time_exception"
            | "zone_rules_exception"
            | "missing_resource_exception"
            | "x_content_parse_exception"
            | "x_content_e_o_f_exception"
            | "json_parse_exception"
            | "json_e_o_f_exception"
            | "input_coercion_exception"
            | "too_many_clauses"
            | "named_object_not_found_exception"
            | "exception"
    )
}

/// A source filter's failure: the explicit refusals of filtering a source
/// that is not a JSON object, and FilterPath's depth limit.
impl From<es_data::source_filter::FilterError> for EsException {
    fn from(e: es_data::source_filter::FilterError) -> Self {
        use es_data::source_filter::FilterError;
        match e {
            FilterError::NotJson => EsException::not_supported("filtering a _source that is not JSON is not supported yet"),
            FilterError::NotObject => EsException::not_supported("filtering a _source that is not a JSON object is not supported yet"),
            FilterError::MaxDepth(head) => EsException::illegal_argument(format!("Filter exceeds maximum depth at [{head}]")),
        }
    }
}

impl From<DocError> for EsException {
    fn from(e: DocError) -> Self {
        let mut out = EsException::new(&e.error_type, e.reason, 400);
        // a DocError of type "exception" is an ElasticsearchException of
        // no subclass (GeoJsonParser's), java.lang.Exception only when
        // marked `java`
        out.is_elasticsearch = !e.java && (e.error_type == "exception" || !is_java_exception(&e.error_type));
        out.parse_location = e.parse_location;
        out.metadata = e.metadata;
        if let Some(c) = e.caused_by {
            out = out.with_cause((*c).into());
        }
        out
    }
}

impl EsException {
    /// An engine failure on shard `shard` of an index: shard-level
    /// exceptions carry the shard.
    pub fn from_engine(e: EngineError, index: &str, uuid: &str, shard: u32) -> Self {
        match e {
            EngineError::VersionConflict { reason } => {
                EsException::new("version_conflict_engine_exception", reason, 409).with_shard(index, uuid, shard)
            }
            EngineError::Document(d) => {
                // a QueryShardException (a percolator query's) names the
                // index of its context
                fn index_queries(e: EsException, index: &str, uuid: &str) -> EsException {
                    let mut e = if e.error_type == "query_shard_exception" { e.with_index(index, uuid) } else { e };
                    if let Some(c) = e.caused_by.take() {
                        e.caused_by = Some(Box::new(index_queries(*c, index, uuid)));
                    }
                    e
                }
                index_queries(d.into(), index, uuid)
            }
            EngineError::MappingUpdateRequired(u) => {
                let paths: Vec<&str> = u.mappers.iter().map(|(p, _)| p.as_str()).collect();
                EsException::internal(format!("mapping updates are still required after applying them: {paths:?}"))
            }
            EngineError::OccNotSupported => {
                EsException::new("o_c_c_not_supported_exception", crate::engine::OCC_NOT_SUPPORTED, 400).with_shard(index, uuid, shard)
            }
            EngineError::NotSupported(r) => EsException::not_supported(r),
            EngineError::Internal(r) => EsException::internal(r),
            EngineError::Analysis(e) => crate::settings::analysis_exception(e),
        }
    }
}

/// RestStatus.name() of an error status.
pub fn status_name(status: u16) -> &'static str {
    match status {
        400 => "BAD_REQUEST",
        401 => "UNAUTHORIZED",
        402 => "PAYMENT_REQUIRED",
        403 => "FORBIDDEN",
        404 => "NOT_FOUND",
        405 => "METHOD_NOT_ALLOWED",
        406 => "NOT_ACCEPTABLE",
        407 => "PROXY_AUTHENTICATION",
        408 => "REQUEST_TIMEOUT",
        409 => "CONFLICT",
        410 => "GONE",
        411 => "LENGTH_REQUIRED",
        412 => "PRECONDITION_FAILED",
        413 => "REQUEST_ENTITY_TOO_LARGE",
        414 => "REQUEST_URI_TOO_LONG",
        415 => "UNSUPPORTED_MEDIA_TYPE",
        416 => "REQUESTED_RANGE_NOT_SATISFIED",
        417 => "EXPECTATION_FAILED",
        422 => "UNPROCESSABLE_ENTITY",
        423 => "LOCKED",
        424 => "FAILED_DEPENDENCY",
        429 => "TOO_MANY_REQUESTS",
        501 => "NOT_IMPLEMENTED",
        502 => "BAD_GATEWAY",
        503 => "SERVICE_UNAVAILABLE",
        504 => "GATEWAY_TIMEOUT",
        505 => "HTTP_VERSION_NOT_SUPPORTED",
        507 => "INSUFFICIENT_STORAGE",
        _ => "INTERNAL_SERVER_ERROR",
    }
}

/// RestStatus.valueOf of an error status's name (None for another name).
pub fn status_of_name(name: &str) -> Option<u16> {
    Some(match name {
        "BAD_REQUEST" => 400,
        "UNAUTHORIZED" => 401,
        "PAYMENT_REQUIRED" => 402,
        "FORBIDDEN" => 403,
        "NOT_FOUND" => 404,
        "METHOD_NOT_ALLOWED" => 405,
        "NOT_ACCEPTABLE" => 406,
        "PROXY_AUTHENTICATION" => 407,
        "REQUEST_TIMEOUT" => 408,
        "CONFLICT" => 409,
        "GONE" => 410,
        "LENGTH_REQUIRED" => 411,
        "PRECONDITION_FAILED" => 412,
        "REQUEST_ENTITY_TOO_LARGE" => 413,
        "REQUEST_URI_TOO_LONG" => 414,
        "UNSUPPORTED_MEDIA_TYPE" => 415,
        "REQUESTED_RANGE_NOT_SATISFIED" => 416,
        "EXPECTATION_FAILED" => 417,
        "UNPROCESSABLE_ENTITY" => 422,
        "LOCKED" => 423,
        "FAILED_DEPENDENCY" => 424,
        "TOO_MANY_REQUESTS" => 429,
        "NOT_IMPLEMENTED" => 501,
        "BAD_GATEWAY" => 502,
        "SERVICE_UNAVAILABLE" => 503,
        "GATEWAY_TIMEOUT" => 504,
        "HTTP_VERSION_NOT_SUPPORTED" => 505,
        "INSUFFICIENT_STORAGE" => 507,
        "INTERNAL_SERVER_ERROR" => 500,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_prints_in_hash_map_order() {
        let e = EsException::new("version_conflict_engine_exception", "x", 409).with_shard("wt1", "u", 0);
        let keys: Vec<&str> = e.metadata.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["index_uuid", "shard", "index"]);
        let e = EsException::index_not_found("wt1");
        let keys: Vec<&str> = e.metadata.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["resource.type", "resource.id", "index_uuid", "index"]);
    }
}
