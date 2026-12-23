// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestAddVotingConfigExclusionAction.java
//     (resolveVotingConfigExclusionsRequest, DEFAULT_TIMEOUT)
//   rest/action/admin/cluster/RestClearVotingConfigExclusionsAction.java
//   action/admin/cluster/configuration/AddVotingConfigExclusionsRequest.java
//     (the constructor's checks)
//   action/admin/cluster/configuration/ClearVotingConfigExclusionsRequest.java
//     (waitForRemoval defaulting to true)
//   rest/action/EmptyResponseListener.java (the plain-text empty response)
//
// POST and DELETE /_cluster/voting_config_exclusions.

use es_index::errors::EsException;
use es_index::voting_exclusions::ExclusionTargets;

use crate::action::Node;
use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::rest::RestRequest;

/// EmptyResponseListener: 200, an empty plain-text body
fn empty_response() -> Response {
    let mut resp = Response::json(200, String::new());
    resp.headers.push(("content-type".into(), "text/plain; charset=UTF-8".into()));
    resp
}

/// RestAddVotingConfigExclusionAction
pub fn add_voting_config_exclusions(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let node_ids = split_string_by_comma(&req.param("node_ids").unwrap_or_default());
    let node_names = split_string_by_comma(&req.param("node_names").unwrap_or_default());
    let _master_timeout = req.param_as_time("master_timeout")?;
    // the wait for the excluded nodes to leave the voting configuration
    // (30s by default) never starts: no exclusion here names one of its nodes
    let timeout = req.param_as_time("timeout")?;
    // AddVotingConfigExclusionsRequest: TimeValue refuses every other
    // negative duration while parsing
    if timeout == Some(-1) {
        return Err(EsException::illegal_argument("timeout [-1] must be non-negative"));
    }
    if node_ids.is_empty() == node_names.is_empty() {
        return Err(EsException::illegal_argument("You must set [node_names] or [node_ids] but not both"));
    }
    req.finish_prepare()?;
    let targets = if node_ids.is_empty() { ExclusionTargets::Names(node_names) } else { ExclusionTargets::Ids(node_ids) };
    node.indices_service()?.add_voting_config_exclusions(&targets, &node.settings.node_name)?;
    Ok(empty_response())
}

/// RestClearVotingConfigExclusionsAction
pub fn clear_voting_config_exclusions(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let wait_for_removal = req.param_as_bool("wait_for_removal", true)?;
    req.finish_prepare()?;
    node.indices_service()?.clear_voting_config_exclusions(wait_for_removal)?;
    Ok(empty_response())
}
