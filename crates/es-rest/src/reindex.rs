// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/reindex/src/main/java/org/elasticsearch/reindex/:
//   RestReindexAction.java (buildRequest), TransportReindexAction.java,
//   ReindexValidator.java (initialValidation, checkAllowedRemote,
//     validateAgainstAliases, SORT_DEPRECATED_MESSAGE, validateSliceRouting,
//     validateNoRequiredRoutingMixedWithSlices, isDestinationSliceEnabled,
//     existingDestinationMetadata),
//   Reindexer.java (doExecute, openPitAndExecute, AsyncIndexBySearchAction,
//     destinationSliceEnabled),
//   AbstractAsyncBulkByPaginatedSearchAction.java (prepareSearchRequest)
// and under server/src/main/java/org/elasticsearch/:
//   action/search/SearchRequest.java (searchSlice),
//   index/reindex/ReindexRequest.java (PARSER, validate, routingIsValid,
//     toString, buildRemoteInfo, extractString, extractStringArray,
//     extractStringStringMap, extractTimeValue, headersWithApiKey),
//   index/reindex/RemoteInfo.java (queryForRemote),
//   action/support/AutoCreateIndex.java (shouldAutoCreate),
//   index/IndexMode.java (idTransformerForReindex)
//
// `POST /_reindex`: the documents a search of the source indices matches,
// indexed into the destination batch by batch. The body is ReindexRequest's
// object parser: `source` is read as a map (its `index`, `_slice` and
// `remote` taken out) and the rest parsed as the search's source; `dest` is
// the template of each write. The search reads a point in time (the
// reindex_pit_search feature of 9.6.0) with search_after, sorted by
// `_shard_doc` unless it sorts; the batches are bulk_by_query.rs's, a
// script's applier write_script.rs's.
//
// A `remote` source (allowed by reindex.remote.whitelist) is read over
// HTTP by remote_reindex.rs. Slice indexing: a source `_slice` reads one
// slice (or `_all`) of the source; a destination `_slice` writes every
// document to one slice, else a slice-enabled destination keeps the slice
// each document was read from.

use std::collections::BTreeMap;

use core_codec_lucene::java_hash::hash_map_order;
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;
use es_index::index_templates::{index_not_found_named, patterns_string, ComposableIndexTemplate};
use es_index::rollover::TimeValue;
use es_index::version_type::VersionType;
use serde_json::Value;

use crate::action::Node;
use crate::admin::body_parse_error;
use crate::aliases::{expect_start_object, unknown_field, xcp, Cursor, Kind as Tok};
use crate::bulk_by_query::{
    class_cast, execute, indices_string, parse_requests_per_second, parse_slices, write_as_java_map, Dest, Kind, Request,
    AUTO_SLICES, DEFAULT_BATCH_SIZE, DEFAULT_SCROLL_TIMEOUT_MS, DEFAULT_SLICES, MAX_DOCS_ALL_MATCHES,
};
use crate::documents::request_timeout;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::ingest::java_to_string;
use crate::remote_reindex::{RemoteInfo, RemoteRequest};
use crate::resolver::Project;
use crate::rest::RestRequest;
use crate::search_params::{read_search_params, SearchParams};
use crate::source_filter::FetchSourceContext;

/// ReindexRequest.PARSER's fields
const FIELDS: [&str; 5] = ["source", "dest", "max_docs", "script", "conflicts"];
/// the dest parser's fields
const DEST_FIELDS: [&str; 6] = ["index", "routing", "_slice", "op_type", "pipeline", "version_type"];

/// SliceIndexing.FIELD_NAME
const SLICE_FIELD: &str = "_slice";

/// ReindexValidator.SORT_DEPRECATED_MESSAGE
const SORT_DEPRECATED_MESSAGE: &str =
    "The sort option in reindex is deprecated. Instead consider using query filtering to find the desired subset of data.";

/// AbstractBulkByPaginatedSearchRequest.DEFAULT_SCROLL_TIMEOUT: 5m
const DEFAULT_SCROLL: TimeValue = TimeValue { duration: 5, nanos_per_unit: 60_000_000_000 };

/// What the body parse leaves for the request.
struct Parsed {
    indices: Vec<String>,
    remote: Option<RemoteInfo>,
    /// the source map written back, which the search parses
    search_body: Vec<u8>,
    search: SearchParams,
    /// SearchRequest.validate's errors
    search_errors: Vec<String>,
    dest_index: Option<String>,
    dest_routing: Option<String>,
    /// IndexRequest.isRoutingFromSlice of the template: `dest._slice`
    dest_routing_from_slice: bool,
    /// the source's `_slice` (SearchRequest.searchSlice)
    source_slice: Option<String>,
    create: bool,
    pipeline: Option<String>,
    version_type: VersionType,
    query: Option<Value>,
}

/// ObjectParser's support check of a declared field's value token.
fn supports(field: &str, kind: Option<Tok>) -> bool {
    match field {
        // OBJECT
        "source" | "dest" | "script" => kind == Some(Tok::StartObject),
        // INT
        "max_docs" => matches!(kind, Some(Tok::Number { .. } | Tok::String)),
        // STRING
        _ => kind == Some(Tok::String),
    }
}

/// ReindexRequest.extractStringArray of `index`: a list's items, or a
/// string split on commas.
fn extract_string_array(v: &JNode) -> Result<Vec<String>, EsException> {
    match &v.val {
        JVal::Str(s) => Ok(split_string_by_comma(s)),
        JVal::Arr(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match &item.val {
                    JVal::Str(s) => out.push(s.clone()),
                    // List.toArray(new String[n]): System.arraycopy
                    JVal::Null => return Err(EsException::not_supported("a null index name in [source] is not supported yet")),
                    _ => {
                        let mut e = EsException::java(
                            "array_store_exception",
                            "arraycopy: element type mismatch: can not cast one of the elements of java.lang.Object[] to the type of the destination array, java.lang.String",
                        );
                        e.status = 500;
                        return Err(e);
                    }
                }
            }
            Ok(out)
        }
        _ => Err(EsException::illegal_argument(format!(
            "Expected [index] to be a list or a string but was [{}]",
            java_to_string(v)
        ))),
    }
}

/// Map.remove on a map XContentParser.map() read.
fn take(entries: &mut Vec<(String, JNode)>, key: &str) -> Option<JNode> {
    let i = entries.iter().position(|(k, _)| k == key)?;
    Some(entries.remove(i).1).filter(|v| v.val != JVal::Null)
}

/// ReindexRequest.extractString
fn extract_string(entries: &mut Vec<(String, JNode)>, name: &str) -> Result<Option<String>, EsException> {
    match take(entries, name) {
        None => Ok(None),
        Some(JNode { val: JVal::Str(s), .. }) => Ok(Some(s)),
        Some(v) => Err(EsException::illegal_argument(format!("Expected [{name}] to be a string but was [{}]", java_to_string(&v)))),
    }
}

/// java.net.URI over a remote host: Some(port) for a server-based
/// authority with a port (`scheme://host:port`), None for a URI without
/// one; Err for a string java.net.URI refuses outright.
fn uri_port(host: &str) -> Result<Option<i32>, ()> {
    // characters a URI never holds unquoted
    if host.chars().any(|c| c.is_control() || c.is_whitespace() || "\"<>\\^`{|}".contains(c) || !c.is_ascii()) {
        return Err(());
    }
    let Some((scheme, rest)) = host.split_once("://") else {
        return Ok(None);
    };
    let mut chars = scheme.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic()) || !chars.all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) {
        return Err(());
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let port = match host_port.rfind(':') {
        Some(i) if !host_port[i..].contains(']') => &host_port[i + 1..],
        _ => return Ok(None),
    };
    if port.is_empty() {
        return Ok(None);
    }
    port.parse::<i32>().map(Some).map_err(|_| ())
}

/// ReindexRequest.buildRemoteInfo: the source's `remote` taken out and
/// read, then RemoteInfo.queryForRemote's `query` taken out.
fn build_remote_info(source: &mut Vec<(String, JNode)>) -> Result<Option<RemoteInfo>, EsException> {
    let Some(remote) = take(source, "remote") else {
        return Ok(None);
    };
    let JVal::Obj(mut remote) = remote.val.clone() else {
        return Err(class_cast(&remote.val, "java.util.Map"));
    };
    let username = extract_string(&mut remote, "username")?;
    let password = extract_string(&mut remote, "password")?;
    let Some(host_in_request) = extract_string(&mut remote, "host")? else {
        let mut e = EsException::java("null_pointer_exception", "[host] must be specified to reindex from a remote cluster");
        e.status = 500;
        return Err(e);
    };
    let malformed = || {
        EsException::illegal_argument(format!(
            "[host] must be of the form [scheme]://[host]:[port](/[pathPrefix])? but was [{host_in_request}]"
        ))
    };
    let port = match uri_port(&host_in_request) {
        Ok(Some(port)) => port,
        // URISyntaxException(input, reason): "reason: input"
        Ok(None) => {
            return Err(malformed().with_cause(EsException::java(
                "u_r_i_syntax_exception",
                format!("The port was not defined in the [host]: {host_in_request}"),
            )))
        }
        Err(()) => return Err(malformed()),
    };
    let (scheme, rest) = host_in_request.split_once("://").unwrap_or(("", ""));
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..authority_end];
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let host = host.rsplit_once(':').map_or(host, |(h, _)| h).to_string();
    // URI.getPath: the path, without query or fragment
    let path = rest[authority_end..].split(['?', '#']).next().unwrap_or_default();
    let path_prefix = (!path.is_empty()).then(|| path.to_string());
    // extractStringStringMap
    let mut headers: Vec<(String, String)> = Vec::new();
    if let Some(v) = take(&mut remote, "headers") {
        let JVal::Obj(entries) = &v.val else {
            return Err(EsException::illegal_argument(format!(
                "Expected [headers] to be an object containing strings but was [{}]",
                java_to_string(&v)
            )));
        };
        let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
        for i in hash_map_order(&keys) {
            let (k, value) = &entries[i];
            let JVal::Str(v) = &value.val else {
                return Err(EsException::illegal_argument(format!(
                    "Expected [headers] to be an object containing strings but has [{k}={}]",
                    java_to_string(value)
                )));
            };
            headers.push((k.clone(), v.clone()));
        }
    }
    if let Some(api_key) = extract_string(&mut remote, "api_key")? {
        // headersWithApiKey
        if headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("Authorization")) {
            return Err(EsException::illegal_argument("Cannot specify both [api_key] and [headers] including [Authorization] key"));
        }
        headers.push(("Authorization".to_string(), format!("ApiKey {api_key}")));
        let keys: Vec<&str> = headers.iter().map(|(k, _)| k.as_str()).collect();
        headers = hash_map_order(&keys).into_iter().map(|i| headers[i].clone()).collect();
    }
    let mut timeouts = [RemoteInfo::default_timeout(); 2];
    for (i, name) in ["socket_timeout", "connect_timeout"].into_iter().enumerate() {
        if let Some(text) = extract_string(&mut remote, name)? {
            timeouts[i] = TimeValue::parse(&text, name)?;
        }
    }
    if !remote.is_empty() {
        let keys: Vec<&str> = remote.iter().map(|(k, _)| k.as_str()).collect();
        let names: Vec<&str> = hash_map_order(&keys).into_iter().map(|i| keys[i]).collect();
        return Err(EsException::illegal_argument(format!("Unsupported fields in [remote]: [{}]", names.join(","))));
    }
    // RemoteInfo.queryForRemote
    let query = take(source, "query");
    if let Some(query) = &query {
        if !matches!(query.val, JVal::Obj(_)) {
            return Err(EsException::illegal_argument(format!(
                "Expected [query] to be an object but was [{}]",
                java_to_string(query)
            )));
        }
    }
    Ok(Some(RemoteInfo {
        scheme: scheme.to_string(),
        host,
        port,
        path_prefix,
        query: crate::remote_reindex::query_for_remote(query.as_ref()),
        username,
        password,
        headers,
        socket_timeout: timeouts[0],
        connect_timeout: timeouts[1],
    }))
}

/// The sourceParser: the map's index, _slice and remote taken out, the
/// rest written back and parsed as the search's source.
fn parse_source(req: &RestRequest, node: &JNode, parsed: &mut Parsed) -> Result<(), EsException> {
    let JVal::Obj(entries) = &node.val else { unreachable!("an object") };
    let mut source = entries.clone();
    if let Some(v) = take(&mut source, "index") {
        parsed.indices = extract_string_array(&v)?;
    }
    if let Some(i) = source.iter().position(|(k, _)| k == SLICE_FIELD) {
        match &source[i].1.val {
            JVal::Str(value) => {
                let value = value.clone();
                source.remove(i);
                if !es_data::feature_flags::slice_indexing() {
                    return Err(EsException::illegal_argument(format!("request does not support [{SLICE_FIELD}]")));
                }
                if value != es_data::slice::SLICE_ALL {
                    es_data::slice::validate_user_slice_value(&value).map_err(EsException::illegal_argument)?;
                }
                parsed.source_slice = Some(value);
            }
            // not a String: left to the search source's parser
            JVal::Null => {}
            _ => return Err(EsException::illegal_argument(format!("[{SLICE_FIELD}] must be a string value"))),
        }
    }
    parsed.remote = build_remote_info(&mut source)?;
    parsed.query = source.iter().find(|(k, _)| k == "query").map(|(_, v)| crate::admin::to_value(v));
    let mut out = String::new();
    write_as_java_map(&JVal::Obj(source), &mut out);
    parsed.search_body = out.into_bytes();
    parse_search(req, parsed)
}

/// SearchSourceBuilder.parseXContent over the search body, then the
/// request's search defaults (a scroll, until the point in time replaces
/// it); SearchRequest.validate's errors kept for the request's validate.
fn parse_search(req: &RestRequest, parsed: &mut Parsed) -> Result<(), EsException> {
    let derived = req.item(BTreeMap::new(), parsed.search_body.clone());
    let mut p = read_search_params(&derived)?;
    p.scroll = Some(DEFAULT_SCROLL_TIMEOUT_MS);
    let index = (!parsed.indices.is_empty()).then(|| parsed.indices.join(","));
    parsed.search_errors = match crate::search::rest_checks(&p, index.as_deref()) {
        Ok(errors) => errors,
        // a query this node does not run yet parses in Elasticsearch: the
        // search refuses it when it runs
        Err(e) if matches!(e.error_type.as_str(), "unsupported_query_exception" | "feature_not_supported") => Vec::new(),
        Err(e) => return Err(e),
    };
    // SearchRequest.searchSlice: `_all` leaves the routing unrestricted
    if let Some(slice) = &parsed.source_slice {
        p.routing = (slice != es_data::slice::SLICE_ALL).then(|| slice.clone());
        p.routing_from_slice = true;
    }
    parsed.search = p;
    Ok(())
}

/// The dest parser (an ObjectParser over the IndexRequest template).
fn parse_dest(c: &mut Cursor, parsed: &mut Parsed) -> Result<(), EsException> {
    const P: &str = "dest";
    expect_start_object(c, P)?;
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        let Some(field) = DEST_FIELDS.iter().copied().find(|f| *f == name) else {
            return Err(xcp(name_loc, unknown_field(P, &name, &DEST_FIELDS)));
        };
        if kind != Some(Tok::String) {
            return Err(xcp(c.loc(), format!("[{P}] {name} doesn't support values of type: {}", kind.map_or("null", Tok::name))));
        }
        let text = c.text()?;
        let parsed_field = (|| -> Result<(), EsException> {
            match field {
                "index" => parsed.dest_index = Some(text),
                "routing" => {
                    if parsed.dest_routing_from_slice {
                        return Err(EsException::illegal_argument(format!("[routing] is not allowed together with [{SLICE_FIELD}]")));
                    }
                    parsed.dest_routing = Some(text)
                }
                "_slice" => {
                    if !es_data::feature_flags::slice_indexing() {
                        return Err(EsException::illegal_argument(format!("request does not support [{SLICE_FIELD}]")));
                    }
                    if parsed.dest_routing.is_some() {
                        return Err(EsException::illegal_argument(format!("[routing] is not allowed together with [{SLICE_FIELD}]")));
                    }
                    if text == es_data::slice::SLICE_ALL {
                        return Err(EsException::illegal_argument(format!(
                            "[{}] is not allowed for [{SLICE_FIELD}] in [dest]",
                            es_data::slice::SLICE_ALL
                        )));
                    }
                    // every reindexed document is routed to this slice
                    es_data::slice::validate_user_slice_value(&text).map_err(EsException::illegal_argument)?;
                    parsed.dest_routing = Some(text);
                    parsed.dest_routing_from_slice = true;
                }
                // IndexRequest.opType(String)
                "op_type" => {
                    parsed.create = match text.to_lowercase().as_str() {
                        "create" => true,
                        "index" => false,
                        _ => {
                            return Err(EsException::illegal_argument(format!(
                                "opType must be 'create' or 'index', found: [{text}]"
                            )))
                        }
                    }
                }
                "pipeline" => parsed.pipeline = Some(text),
                "version_type" => parsed.version_type = VersionType::from_string(&text)?,
                _ => unreachable!("declared fields only"),
            }
            Ok(())
        })();
        if let Err(e) = parsed_field {
            return Err(xcp(c.loc(), format!("[{P}] failed to parse field [{name}]")).with_cause(e));
        }
    }
    Ok(())
}

/// ReindexRequest.fromXContent: PARSER over the body.
fn parse_body(req: &RestRequest, r: &mut Request, parsed: &mut Parsed) -> Result<(), EsException> {
    const P: &str = "reindex";
    let body = req.required_content()?;
    if es_data::json::skip_insignificant(body, 0).map_err(body_parse_error)? == body.len() {
        return Err(xcp((1, 0), format!("[{P}] Expected START_OBJECT but was: null")));
    }
    let (root, _) = es_data::json::parse_prefix(body).map_err(body_parse_error)?;
    let mut c = Cursor::new(&root);
    expect_start_object(&mut c, P)?;
    let mut parsed_source = false;
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        let Some(field) = FIELDS.iter().copied().find(|f| *f == name) else {
            return Err(xcp(name_loc, unknown_field(P, &name, &FIELDS)));
        };
        if !supports(field, kind) {
            return Err(xcp(c.loc(), format!("[{P}] {name} doesn't support values of type: {}", kind.map_or("null", Tok::name))));
        }
        let node = c.current().expect("on the value").node;
        let result = (|| -> Result<(), EsException> {
            match field {
                "source" => {
                    // parser.map() reads the object whole
                    c.skip_children();
                    parse_source(req, node, parsed)?;
                    parsed_source = true;
                }
                "dest" => parse_dest(&mut c, parsed)?,
                "max_docs" => r.set_max_docs_validate_identical(crate::term_vectors::int_value(&c)?)?,
                "script" => r.script = Some(crate::script::parse_script(&mut c)?),
                "conflicts" => r.set_conflicts(&c.text()?)?,
                _ => unreachable!("declared fields only"),
            }
            Ok(())
        })();
        if let Err(e) = result {
            return Err(xcp(c.loc(), format!("[{P}] failed to parse field [{name}]")).with_cause(e));
        }
    }
    if !parsed_source {
        parse_search(req, parsed)?;
    }
    Ok(())
}

/// ReindexRequest.validate, over AbstractBulkByPaginatedSearchRequest's.
fn validate(r: &Request, parsed: &Parsed) -> Result<(), EsException> {
    let mut errors = parsed.search_errors.clone();
    if r.has_from {
        errors.push("from is not supported in this context".to_string());
    }
    if r.has_stored_fields {
        errors.push("stored_fields is not supported in this context".to_string());
    }
    if !(r.max_docs == -1 || r.max_docs > 0) {
        errors.push(format!(
            "maxDocs should be greater than 0 if the request is limited to some number of documents or -1 if it isn't but it was [{}]",
            r.max_docs
        ));
    }
    if r.has_slice && r.slices != DEFAULT_SLICES {
        errors.push("can't specify both manual and automatic slicing at the same time".to_string());
    }
    if parsed.indices.is_empty() {
        errors.push("use _all if you really want to copy from all existing indexes".to_string());
    }
    if parsed.search.fetch_source.as_ref().is_some_and(|f| !f.fetch) {
        errors.push("_source:false is not supported in this context".to_string());
    }
    let finish = |errors: Vec<String>| if errors.is_empty() { Ok(()) } else { Err(EsException::validation(&errors)) };
    if parsed.dest_index.is_none() {
        errors.push("index must be specified".to_string());
        return finish(errors);
    }
    // routingIsValid: a destination `_slice` is a plain slice value
    if let Some(routing) = &parsed.dest_routing {
        if parsed.dest_routing_from_slice {
            if es_data::slice::validate_user_slice_value(routing).is_err() {
                errors.push(format!("[{SLICE_FIELD}] must be a valid slice value"));
            }
        } else if routing != "keep" && routing != "discard" && !routing.starts_with('=') {
            errors.push("routing must be unset, [keep], [discard] or [=<some new value>]".to_string());
        }
    }
    if parsed.create && parsed.version_type != VersionType::Internal {
        errors.push("create operations only support internal versioning. use index instead".to_string());
    }
    if let Some(remote) = &parsed.remote {
        if r.slices == AUTO_SLICES || r.slices > 1 {
            errors.push(format!("reindex from remote sources doesn't support slices > 1 but was [{}]", r.slices));
        }
        if parsed.search.routing_from_slice {
            errors.push(format!("reindex from remote sources doesn't support source [{SLICE_FIELD}]"));
        }
        if remote.username.is_some() && remote.password.is_none() {
            errors.push("reindex from remote source included username but not password".to_string());
        }
        if remote.password.is_some() && remote.username.is_none() {
            errors.push("reindex from remote source included password but not username".to_string());
        }
    }
    finish(errors)
}

/// AutoCreateIndex.shouldAutoCreate: false for a name that exists; for a
/// missing one, whether it may be created (a refusal fails the request).
fn should_auto_create(node: &Node, project: &Project, index: &str) -> Result<bool, EsException> {
    let resolved = crate::resolver::resolve_date_math(index)?;
    if node.resolve(&resolved).is_some() || project.has_abstraction(&resolved) {
        return Ok(false);
    }
    let Some(indices) = node.indices.as_ref() else {
        return Ok(true);
    };
    let check = |template: Option<(&str, &ComposableIndexTemplate)>| -> Result<(), EsException> {
        // templates can override action.auto_create_index
        match template.and_then(|(_, t)| t.allow_auto_create.map(|a| (a, t))) {
            Some((true, _)) => Ok(()),
            Some((false, t)) => {
                Err(index_not_found_named(&format!("composable template {} forbids index auto creation", patterns_string(t))))
            }
            None => node.auto_create_index().check(index),
        }
    };
    indices.check_auto_create(index, &check)?;
    Ok(true)
}

/// ReindexValidator.initialValidation: the remote host against the
/// whitelist, the destination against the source indices, the slices of
/// both; the sort deprecation. Whether the destination is slice-enabled
/// (Reindexer.destinationSliceEnabled, false without the feature flag).
fn initial_validation(node: &Node, parsed: &Parsed, has_script: bool, require_alias: bool, sorts: bool) -> Result<bool, EsException> {
    let mut local_sources = Vec::new();
    if let Some(remote) = &parsed.remote {
        crate::remote_reindex::check_allowed_remote(
            &node.settings.reindex_remote_whitelist,
            &node.settings.reindex_remote_blocklist,
            &remote.host,
            remote.port,
        )?;
        // validateAgainstAliases: nothing to check against a remote source
    } else {
        local_sources = validate_against_aliases(node, parsed, require_alias)?;
    }
    let destination_slice_enabled = if es_data::feature_flags::slice_indexing() {
        validate_slice_routing(node, parsed, has_script, &local_sources)?
    } else {
        false
    };
    if sorts {
        es_data::header_warning::add_warning(SORT_DEPRECATED_MESSAGE);
    }
    Ok(destination_slice_enabled)
}

/// ReindexValidator.validateAgainstAliases: the destination (its write
/// index) is none of the source indices; the local source indices.
fn validate_against_aliases(node: &Node, parsed: &Parsed, require_alias: bool) -> Result<Vec<String>, EsException> {
    let project = Project::from_node(node)?;
    let mut target = parsed.dest_index.clone().expect("validated");
    if require_alias && !project.has_alias(&target) {
        // IndexNotFoundException(message, index)
        return Err(crate::documents::index_not_found_because(
            &target,
            &format!("[require_alias] request flag is [true] and [{target}] is not an alias"),
        ));
    }
    if !should_auto_create(node, &project, &target)? {
        // the write index of an alias or data stream
        if let Some(name) =
            crate::resolver::concrete_write_index(&project, IndicesOptions::STRICT_SINGLE_INDEX_NO_EXPAND_FORBID_CLOSED, &target, true)?
        {
            target = name;
        }
    }
    let local: Vec<String> = parsed.indices.iter().filter(|n| !crate::resolver::is_remote_index_name(n)).cloned().collect();
    if !local.is_empty() {
        let names = crate::resolver::concrete_index_names(
            &project,
            IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED,
            true,
            &local,
        )?;
        if names.iter().any(|n| *n == target) {
            return Err(EsException::validation(&[format!("reindex cannot write into an index its reading from [{target}]")]));
        }
        return Ok(names);
    }
    Ok(Vec::new())
}

/// MappingLookup.routingRequired of an index's stored mapping
fn routing_required(meta: &crate::resolver::IndexMeta) -> bool {
    let mapping = meta.mapping.as_ref().and_then(|m| m.get("_doc").or(Some(m)));
    mapping.and_then(|m| m.get("_routing")).and_then(|r| r.get("required")).is_some_and(|v| v.as_bool() == Some(true) || v.as_str() == Some("true"))
}

/// ReindexValidator.validateSliceRouting: a destination `_slice` only into
/// a slice-enabled destination; a slice-enabled destination takes no
/// `routing` and needs its slices from `dest._slice`, the source's slices
/// or a script; slices never mixed with indices that require a routing
/// (validateNoRequiredRoutingMixedWithSlices). Whether the destination is
/// slice-enabled (isDestinationSliceEnabled).
fn validate_slice_routing(node: &Node, parsed: &Parsed, has_script: bool, local_sources: &[String]) -> Result<bool, EsException> {
    let project = Project::from_node(node)?;
    let destination = parsed.dest_index.as_deref().expect("validated");
    // existingDestinationMetadata: none for an index auto-create makes
    let existing = if should_auto_create(node, &project, destination)? {
        None
    } else {
        let write =
            crate::resolver::concrete_write_index(&project, IndicesOptions::STRICT_SINGLE_INDEX_NO_EXPAND_FORBID_CLOSED, destination, true)?;
        Some(write.and_then(|w| project.indices.get(&w).cloned()))
    };
    let destination_slice_enabled = match &existing {
        Some(meta) => meta.as_ref().is_some_and(|m| m.slice_enabled()),
        // the settings of the templates that would create it
        None => match node.indices.as_ref() {
            Some(indices) => matches!(
                indices.creation_template_setting(destination, es_index::settings::INDEX_SLICE_ENABLED)?,
                Some(es_codec::index_metadata::SettingValue::Str(v)) if v == "true"
            ),
            None => false,
        },
    };
    let dest_slice_provided = parsed.dest_routing_from_slice;
    let source_slice_mode = parsed.search.routing_from_slice;
    // validateNoRequiredRoutingMixedWithSlices
    let mut any_source_slice_enabled = false;
    let mut source_requires_routing = false;
    for name in local_sources {
        let Some(meta) = project.indices.get(name) else {
            continue;
        };
        if meta.slice_enabled() {
            any_source_slice_enabled = true;
        } else if routing_required(meta) {
            source_requires_routing = true;
        }
    }
    if source_slice_mode || dest_slice_provided || destination_slice_enabled || any_source_slice_enabled {
        if source_requires_routing {
            return Err(EsException::illegal_argument(
                "reindex from an index that requires [routing] is not supported when a [_slice] is involved; slice-enabled indices and \
                 indices with required [routing] must not be mixed",
            ));
        }
        if !destination_slice_enabled && existing.flatten().is_some_and(|m| routing_required(&m)) {
            return Err(EsException::illegal_argument(format!(
                "reindex into destination [{destination}] that requires [routing] is not supported when a [_slice] is involved; \
                 slice-enabled indices and indices with required [routing] must not be mixed"
            )));
        }
    }
    let slice_enabled = es_index::settings::INDEX_SLICE_ENABLED;
    if dest_slice_provided && !destination_slice_enabled {
        return Err(EsException::illegal_argument(format!(
            "[{SLICE_FIELD}] is not allowed in [dest] when [{slice_enabled}] is false for destination [{destination}]"
        )));
    }
    if destination_slice_enabled {
        if !dest_slice_provided && parsed.dest_routing.is_some() {
            return Err(EsException::illegal_argument(format!(
                "[routing] is not allowed in [dest] when [{slice_enabled}] is true for destination [{destination}], use [{SLICE_FIELD}] instead"
            )));
        }
        // documents left without a slice fail as they are indexed
        if !dest_slice_provided && !source_slice_mode && !has_script {
            return Err(EsException::illegal_argument(format!(
                "[{SLICE_FIELD}] is required in [dest] when [{slice_enabled}] is true for destination [{destination}] unless the source \
                 is read with [{SLICE_FIELD}] or a script assigns [{SLICE_FIELD}]"
            )));
        }
    }
    Ok(destination_slice_enabled)
}

/// IndexMode.idTransformerForReindex of the destination: a time_series
/// index computes the _id again.
fn drops_id(node: &Node, project: &Project, index: &str) -> Result<bool, EsException> {
    if let Some(meta) = project.indices.get(index) {
        return Ok(matches!(
            meta.settings.get("index.mode"),
            Some(es_codec::index_metadata::SettingValue::Str(v)) if v.eq_ignore_ascii_case("time_series")
        ));
    }
    // else the mode of the composable template a new index would take
    let Some(indices) = node.indices.as_ref() else {
        return Ok(false);
    };
    Ok(indices.v2_template_index_mode(index)?.is_some_and(|m| m.eq_ignore_ascii_case("time_series")))
}

/// RestReindexAction + TransportReindexAction.
pub fn reindex(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    if req.has_param("pipeline") {
        return Err(EsException::illegal_argument(
            "_reindex doesn't support [pipeline] as a query parameter. Specify it in the [dest] object instead.",
        ));
    }
    let mut r = Request::new(Kind::Reindex, None);
    let mut parsed = Parsed {
        indices: Vec::new(),
        remote: None,
        search_body: b"{}".to_vec(),
        search: SearchParams::default(),
        search_errors: Vec::new(),
        dest_index: None,
        dest_routing: None,
        dest_routing_from_slice: false,
        source_slice: None,
        create: false,
        pipeline: None,
        version_type: VersionType::Internal,
        query: None,
    };
    parse_body(req, &mut r, &mut parsed)?;
    // setScroll: the scroll a remote before 7.10 is read with
    let scroll = match req.param("scroll") {
        Some(scroll) => TimeValue::parse(&scroll, "scroll")?,
        None => DEFAULT_SCROLL,
    };
    let require_alias = req.has_param("require_alias") && req.param_as_bool("require_alias", false)?;
    // setCommonOptions
    r.refresh = req.param_as_bool("refresh", false)?;
    (r.timeout_ms, r.timeout) = request_timeout(req)?;
    if let Some(s) = parse_slices(req)? {
        r.slices = s;
    }
    if let Some(w) = req.param("wait_for_active_shards") {
        r.wait_for_active_shards = Some(es_index::settings::parse_active_shard_count(&w)?);
    }
    if let Some(rps) = parse_requests_per_second(req)? {
        r.requests_per_second = rps;
    }
    if req.has_param("max_docs") {
        let n = req.param_as_int("max_docs")?.unwrap_or(MAX_DOCS_ALL_MATCHES);
        r.set_max_docs_validate_identical(n)?;
    }
    let wait_for_completion = req.param_as_bool("wait_for_completion", true)?;
    req.finish_prepare()?;
    // the search's source as the body gave it
    let body = &parsed.search_body;
    let (sorts, size) = crate::bulk_by_query::body_sort_and_size(body)?;
    r.batch_size = size.unwrap_or(DEFAULT_BATCH_SIZE);
    r.has_from = parsed.search.from.is_some() || crate::bulk_by_query::body_has(body, "from")?;
    r.has_stored_fields = parsed.search.stored_fields.is_some();
    r.has_slice = crate::bulk_by_query::body_has(body, "slice")?;
    validate(&r, &parsed)?;
    let destination_slice_enabled = initial_validation(node, &parsed, r.script.is_some(), require_alias, sorts)?;
    if r.has_slice {
        // Reindexer.normalizeRequestOnOpeningPit: a manual slice of a
        // point in time slices by _id, without the shard optimization
        return Err(EsException::not_supported("[slice] in the [source] of [_reindex] is not supported yet"));
    }
    let project = Project::from_node(node)?;
    let dest_index = parsed.dest_index.clone().expect("validated");
    let indices = parsed.indices.clone();
    // ReindexRequest.toString, with AbstractBulkIndexByPaginatedSearchRequest
    // .searchToString's script
    let script = r.script.as_ref().map(|s| format!(" updated with {}", s.description_string())).unwrap_or_default();
    let remote = parsed.remote.as_ref().map(|i| format!("[{}]", i.description())).unwrap_or_default();
    let description = format!("reindex from {remote}{}{script} to [{dest_index}]", indices_string(&indices));
    r.index = Some(indices.join(","));
    r.dest = Some(Dest {
        drop_id: drops_id(node, &project, &dest_index)?,
        index: dest_index,
        routing: parsed.dest_routing.clone(),
        routing_from_slice: parsed.dest_routing_from_slice,
        slice_enabled: destination_slice_enabled,
        create: parsed.create,
        pipeline: parsed.pipeline.clone(),
        version_type: parsed.version_type,
        require_alias,
    });
    // prepareSearchRequest over the point in time: sorted by _shard_doc
    // unless it sorts, the versions external versioning needs, no sequence
    // numbers, the whole source with its vectors, no scroll
    let mut p = parsed.search.clone();
    p.scroll = None;
    p.size = Some(r.batch_size);
    if !sorts {
        p.sort = Some("_shard_doc".to_string());
    }
    p.version = Some(parsed.version_type != VersionType::Internal);
    p.seq_no_primary_term = Some(false);
    p.allow_partial_search_results = Some(false);
    match &mut p.fetch_source {
        None => {
            p.fetch_source = Some(FetchSourceContext { exclude_vectors: Some(false), ..FetchSourceContext::of(true, Vec::new(), Vec::new()) })
        }
        Some(f) if f.exclude_vectors.is_none() => f.exclude_vectors = Some(false),
        _ => {}
    }
    p.body = parsed.search_body.clone();
    r.search = p;
    r.body_has_query = parsed.query.is_some();
    r.index_filter = parsed.query.clone();
    let cluster_settings = node.indices.as_ref().map(|i| i.cluster_settings()).unwrap_or_default();
    r.pit_keep_alive_ms = Some(cluster_settings.reindex_pit_keep_alive_ms());
    if let Some(info) = parsed.remote.take() {
        // the search's sorts and track_total_hits, as the remote's search
        // writes them
        let sorts = match es_data::json::parse(&parsed.search_body).ok().and_then(|b| match b.val {
            JVal::Obj(entries) => entries.into_iter().rev().find(|(k, _)| k == "sort").map(|(_, v)| v),
            _ => None,
        }) {
            Some(sort) => crate::sort::parse_body(&sort)?,
            None => Vec::new(),
        };
        let pit_keep_alive = cluster_settings
            .get(es_index::cluster_settings::REINDEX_PIT_KEEP_ALIVE)
            .and_then(|t| TimeValue::parse(&t, es_index::cluster_settings::REINDEX_PIT_KEEP_ALIVE).ok())
            .unwrap_or(TimeValue { duration: 15, nanos_per_unit: 60_000_000_000 });
        r.remote = Some(std::sync::Arc::new(RemoteRequest {
            info,
            indices: indices.clone(),
            sorts,
            track_total_hits: r.search.track_total_hits_up_to,
            scroll,
            pit_keep_alive,
            retry_backoff_initial_ms: 500,
            max_retries: 11,
        }));
    }
    let search_req = req.item(BTreeMap::new(), parsed.search_body.clone());
    execute(node, req, r, &search_req, wait_for_completion, description)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_hosts_need_a_port() {
        assert_eq!(uri_port("http://badremote:9200"), Ok(Some(9200)));
        assert_eq!(uri_port("https://user@host:443/prefix"), Ok(Some(443)));
        assert_eq!(uri_port("http://[::1]:9200"), Ok(Some(9200)));
        assert_eq!(uri_port("badremote"), Ok(None));
        assert_eq!(uri_port("http://okremote"), Ok(None));
        assert_eq!(uri_port("http://[::1]"), Ok(None));
        assert!(uri_port("bad remote").is_err());
    }
}
