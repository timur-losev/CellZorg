// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestNodesCapabilitiesAction.java
//   action/admin/cluster/node/capabilities/TransportNodesCapabilitiesAction.java (nodeOperation)
//   action/admin/cluster/node/capabilities/NodesCapabilitiesResponse.java (isSupported, toXContent)
//   rest/RestController.java (checkSupported), rest/RestHandler.java (supportedQueryParameters,
//     supportedCapabilities defaults), common/Strings.java (splitStringByCommaToArray)
//   the supportedQueryParameters() of RestClusterStatsAction, RestDeleteSnapshotAction,
//     RestGetSnapshotsAction, RestNodesCapabilitiesAction, and of
//     modules/data-streams/.../rest/RestGetDataStreamsAction.java and
//     modules/streams/.../rest/streams/logs/{RestSetLogStreamsEnabledAction,RestStreamsStatusAction}.java
//   the supportedCapabilities() of the handlers named in `supported_capabilities`
//
// GET /_capabilities: whether this node serves a method and path with the
// given query parameters and capabilities. The handler a path reaches is
// looked up as RestController.checkSupported looks it up; a route cz has no
// handler for is not supported. A handler that declares its query
// parameters accepts those only; one that does not accepts any, as in
// Elasticsearch. Of the capabilities a handler declares, this node reports
// the ones whose behavior it has: those whose conformance tests pass here
// (the list below). Reporting fewer than Elasticsearch makes a client take
// the older path for the others, never a path this node lacks (D-0108).

use es_index::errors::EsException;

use crate::http::Response;
use crate::json::string;
use crate::rest::RestRequest;
use crate::router::{SpecRoute, METHODS};

/// RestNodesCapabilitiesAction.SUPPORTED_QUERY_PARAMETERS
const OWN_PARAMETERS: &[&str] = &["timeout", "method", "path", "parameters", "capabilities", "local_only"];

/// RestHandler.supportedQueryParameters of the handlers cz serves that
/// declare them; None: any parameter (the default).
fn supported_query_parameters(api: &str) -> Option<&'static [&'static str]> {
    Some(match api {
        // RestClusterStatsAction
        "cluster.stats" => &["include_remotes", "nodeId", "timeout"],
        // RestDeleteSnapshotAction
        "snapshot.delete" => &["master_timeout", "wait_for_completion"],
        // RestSetLogStreamsEnabledAction, RestStreamsStatusAction
        "streams.logs_enable" | "streams.logs_disable" => &["master_timeout", "timeout", "name"],
        "streams.status" => &["master_timeout"],
        // RestGetSnapshotsAction
        "snapshot.get" => &[
            "master_timeout",
            "after",
            "from_sort_value",
            "ignore_unavailable",
            "offset",
            "order",
            "size",
            "slm_policy_filter",
            "sort",
            "state",
            "verbose",
        ],
        "capabilities" => OWN_PARAMETERS,
        // RestGetDataStreamsAction (RestRequest.INTERNAL_MARKER_REQUEST_PARAMETERS
        // and its own)
        "indices.get_data_stream" => &[
            "serverlessRequest",
            "operatorRequest",
            "name",
            "include_defaults",
            "master_timeout",
            "expand_wildcards",
            "ignore_unavailable",
            "allow_no_indices",
            "ignore_throttled",
            "verbose",
        ],
        _ => return None,
    })
}

/// The capabilities this node reports per handler: of each handler's
/// supportedCapabilities(), those the conformance tests that require them
/// pass with (rest-api-spec YAML run at the commit that added this list).
/// A capability left out is reported unsupported.
fn supported_capabilities(api: &str) -> &'static [&'static str] {
    match api {
        // RestAddVotingConfigExclusionAction, RestClearVotingConfigExclusionsAction,
        // RestDeleteDesiredBalanceAction, RestDeleteDesiredNodesAction
        "cluster.post_voting_config_exclusions"
        | "cluster.delete_voting_config_exclusions"
        | "_internal.delete_desired_balance"
        | "_internal.delete_desired_nodes" => &["plain_text_empty_response"],
        // RestAnalyzeAction (AnalyzeCapabilities)
        "indices.analyze" => &["analyze_max_char_count"],
        // RestSegmentsAction (cat)
        "cat.segments" => &["allow_closed"],
        // RestClusterAllocationExplainAction
        "cluster.allocation_explain" => &["query_parameter_support"],
        // RestClusterHealthAction
        "cluster.health" => &["unassigned_pri_shard_count"],
        // RestClusterStatsAction (not retrievers-usage-stats, esql-stats,
        // extended-search-usage-stats)
        "cluster.stats" => &["human-readable-total-docs-size", "verbose-dense-vector-mapping-stats", "ccs-stats"],
        // RestGetComponentTemplateAction, RestGetIndexTemplateAction
        "cluster.get_component_template" | "indices.get_template" => &["local_param_deprecated"],
        // RestGetDesiredBalanceAction
        "_internal.get_desired_balance" => &["desired_balance_node_weights_in_response"],
        // RestNodesStatsAction
        "nodes.stats" => &["dense_vector_off_heap_stats"],
        // RestResolveIndexAction
        "indices.resolve_index" => &["mode_filter"],
        // RestSearchAction (SearchCapabilities)
        "search" => &[
            "dense_vector_docvalue_fields",
            "dense_vector_docvalue_fields_format",
            "dense_vector_updatable_bbq",
            "exclude_source_vectors_setting",
            "exclude_vectors_param",
            "field_exists_query_for_text_fields_no_index_or_dv",
            "highlight_max_analyzed_offset_default",
            "highlight_number_of_fragments_bounded",
            "keyed_flattened_exact_key_queries",
            "keyed_flattened_unsupported_queries_bad_request",
            "knn_filter_on_nested_fields",
            "knn_quantized_vector_rescore_oversample",
            "knn_query_vector_base64",
            "knn_retriever_optional_num_candidates",
            "optimized_scalar_quantization_bbq",
            "range_field_dv_query_description_has_field",
            "range_regexp_interval_queries",
        ],
        // RestSimulateTemplateAction, RestSimulateIndexTemplateAction
        "indices.simulate_template" | "indices.simulate_index_template" => {
            &["index_template_registry_installed_field", "simulate_template_shard_count_fix"]
        }
        // RestRolloverIndexAction
        "indices.rollover" => &["return-404-on-missing-target", "max_size_deprecation"],
        // RestCloseIndexAction
        "indices.close" => &["wait-for-active-shards-index-setting-removed"],
        // RestClusterUpdateSettingsAction
        "cluster.put_settings" => &["repositories.default_repository_setting"],
        // RestFieldUsageStatsAction
        "indices.field_usage_stats" => &["doc_values_skipper"],
        // RestPutComponentTemplateAction
        "cluster.put_component_template" => &[
            "component_template_tracking_info",
            "dlm.downsampling_method",
            "dlm.frozen_after",
            "failure_store.lifecycle.frozen_after_rejected",
        ],
        // RestPutComposableIndexTemplateAction
        "indices.put_index_template" => &[
            "index_template_tracking_info",
            "index_template_registry_installed_field",
            "dlm.downsampling_method",
            "dlm.frozen_after",
            "failure_store.lifecycle.frozen_after_rejected",
        ],
        // RestPutPipelineAction
        "ingest.put_pipeline" => &["pipeline_tracking_info", "field_access_pattern.flexible"],
        // RestPutSynonymsAction (SynonymCapabilities)
        "synonyms.put_synonym" => &["synonyms_refresh_param"],
        // RestCreateIndexAction (CreateIndexCapabilities; not
        // columnar_index_modes, logsdb_index_mode, vectordb_*_index_mode,
        // among others; slice_indexing with its feature flag, in
        // check_supported)
        "indices.create" => &[
            "disable_sequence_numbers",
            "doc_values_on_failure",
            "hunspell_dict_400",
            "lookup_index_mode",
            "poorly_formatted_bad_request",
            "reject_runtime_field_shadowing_sort_field",
        ],
        // RestPutMappingAction
        "indices.put_mapping" => &["reject_runtime_field_shadowing_sort_field"],
        // RestSetLogStreamsEnabledAction, RestStreamsStatusAction
        "streams.logs_enable" | "streams.logs_disable" | "streams.status" => &["stream_split"],
        // RestGetReindexAction, RestListReindexAction, RestCancelReindexAction
        "reindex_get" | "reindex_list" | "reindex_cancel" => &["reindex_management_api"],
        _ => &[],
    }
}

/// Strings.splitStringByCommaToArray: String.split(",") (trailing empty
/// strings dropped, others kept, nothing trimmed)
fn split_by_comma(s: &str) -> Vec<String> {
    let mut parts: Vec<String> = s.split(',').map(str::to_string).collect();
    while parts.last().is_some_and(String::is_empty) {
        parts.pop();
    }
    parts
}

/// java.net.URLDecoder.decode(s, UTF-8): `+` is a space, `%xy` a byte;
/// the bytes of a run of escapes are read as UTF-8 (malformed sequences
/// replaced). Messages are the JDK's (black-box, ES 9.6.0).
fn url_decode(s: &str) -> Result<String, EsException> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '+' => {
                out.push(' ');
                i += 1;
            }
            '%' => {
                let mut bytes = Vec::new();
                while i < chars.len() && chars[i] == '%' {
                    if i + 2 >= chars.len() {
                        return Err(EsException::illegal_argument("URLDecoder: Incomplete trailing escape (%) pattern"));
                    }
                    let mut value = 0u32;
                    for d in &chars[i + 1..i + 3] {
                        let Some(v) = d.to_digit(16) else {
                            return Err(EsException::illegal_argument(format!(
                                "URLDecoder: Illegal hex characters in escape (%) pattern - not a hexadecimal digit: \"{d}\" = {}",
                                *d as u32
                            )));
                        };
                        value = value * 16 + v;
                    }
                    bytes.push(value as u8);
                    i += 3;
                }
                out.push_str(&String::from_utf8_lossy(&bytes));
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    Ok(out)
}

/// RestRequest.Method.valueOf
fn parse_method(m: &str) -> Result<&'static str, EsException> {
    METHODS
        .iter()
        .find(|x| **x == m)
        .copied()
        .ok_or_else(|| EsException::illegal_argument(format!("No enum constant org.elasticsearch.rest.RestRequest.Method.{m}")))
}

/// RestController.checkSupported, given the route the path reaches for the
/// method and whether cz has a handler for it.
fn check_supported(route: Option<&'static SpecRoute>, served: bool, parameters: &[String], capabilities: &[String]) -> bool {
    let Some(route) = route.filter(|_| served) else {
        return false;
    };
    let params_ok = supported_query_parameters(route.api).is_none_or(|p| parameters.iter().all(|x| p.contains(&x.as_str())));
    let caps = supported_capabilities(route.api);
    // CreateIndexCapabilities: slice_indexing while the feature flag is on
    let flagged = |c: &str| route.api == "indices.create" && c == "slice_indexing" && es_data::feature_flags::slice_indexing();
    params_ok && capabilities.iter().all(|c| caps.contains(&c.as_str()) || flagged(c))
}

/// RestNodesCapabilitiesAction.prepareRequest, the nodes action on this
/// node, and the response (NodesResponseRestListener: the nodes header,
/// the cluster name, then `supported`).
pub(crate) fn capabilities(node: &crate::action::Node, r: &RestRequest) -> Result<Response, EsException> {
    r.param_as_bool("local_only", false)?;
    let path = url_decode(&r.param("path").unwrap_or_else(|| "/".to_string()))?;
    r.param_as_time("timeout")?;
    let method = parse_method(r.param("method").as_deref().unwrap_or("GET"))?;
    let parameters = r.param("parameters").map(|p| split_by_comma(&p)).unwrap_or_default();
    let capabilities = r.param("capabilities").map(|c| split_by_comma(&c)).unwrap_or_default();
    // BaseRestHandler: the parameters the handler did not read
    r.finish_prepare()?;
    // MethodHandlers.getHandler: RestKnnSearchAction's routes exist for
    // REST API version 8 only
    let route = crate::router::first_handler(method, &path)
        .filter(|route| route.api != "knn_search" || r.media.rest_api_version == Some(8));
    let served = route.is_some_and(|route| node.serves(method, &path, route));
    let supported = check_supported(route, served, &parameters, &capabilities);
    Ok(Response::json(
        200,
        format!(
            r#"{{"_nodes":{{"total":1,"successful":1,"failed":0}},"cluster_name":{},"supported":{supported}}}"#,
            string(&node.settings.cluster_name)
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comma_split_is_java_string_split() {
        assert!(split_by_comma("").is_empty());
        assert!(split_by_comma(",,").is_empty());
        assert_eq!(split_by_comma(",q"), vec!["", "q"]);
        assert_eq!(split_by_comma("q,,"), vec!["q"]);
        assert_eq!(split_by_comma("a, b"), vec!["a", " b"]);
    }

    #[test]
    fn url_decoding() {
        assert_eq!(url_decode("a+b%2Fc").unwrap(), "a b/c");
        assert_eq!(url_decode("%C3%A9").unwrap(), "é");
        assert_eq!(url_decode("%E2%82").unwrap(), "\u{FFFD}");
        assert_eq!(url_decode("%").unwrap_err().reason, "URLDecoder: Incomplete trailing escape (%) pattern");
        assert_eq!(url_decode("%e").unwrap_err().reason, "URLDecoder: Incomplete trailing escape (%) pattern");
        assert_eq!(
            url_decode("%zz").unwrap_err().reason,
            "URLDecoder: Illegal hex characters in escape (%) pattern - not a hexadecimal digit: \"z\" = 122"
        );
    }

    #[test]
    fn methods() {
        assert_eq!(parse_method("PUT").unwrap(), "PUT");
        assert_eq!(parse_method("get").unwrap_err().reason, "No enum constant org.elasticsearch.rest.RestRequest.Method.get");
    }

    #[test]
    fn parameters_and_capabilities() {
        static OWN: SpecRoute = SpecRoute { path: "/_capabilities", methods: &["GET"], api: "capabilities" };
        static SEARCH: SpecRoute = SpecRoute { path: "/_search", methods: &["GET"], api: "search" };
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(check_supported(Some(&OWN), true, &s(&["method", "path"]), &[]));
        assert!(!check_supported(Some(&OWN), true, &s(&["unknown"]), &[]));
        assert!(check_supported(Some(&SEARCH), true, &s(&["anything"]), &s(&["exclude_vectors_param"])));
        assert!(!check_supported(Some(&SEARCH), true, &[], &s(&["no_such_capability"])));
        assert!(!check_supported(Some(&SEARCH), false, &[], &[]));
        assert!(!check_supported(None, true, &[], &[]));
    }
}
