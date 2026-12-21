// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestResetFeatureStateAction.java
//   action/admin/cluster/snapshots/features/{TransportResetFeatureStateAction,ResetFeatureStateResponse}.java
//   indices/SystemIndices.java (SERVER_SYSTEM_FEATURE_DESCRIPTORS, Feature.cleanUpFeature)
//   tasks/TaskResultsService.java (TASKS_DESCRIPTOR), synonyms/SynonymsManagementAPIService.java
//     (SYNONYMS_DESCRIPTOR)
//
// POST /_features/_reset: each feature's clean-up deletes the indices its
// system index descriptors match. The features are the server's own
// (tasks, synonyms); the modules' (geoip, kibana) are not served here
// (DIVERGENCES D-0037). Elasticsearch lists the features in the order
// their clean-ups complete, which follows an immutable map's per-JVM
// iteration order; here they come in name order.

use es_index::errors::EsException;

use crate::action::Node;
use crate::http::Response;
use crate::json::string;
use crate::resolver::Project;
use crate::rest::RestRequest;

/// SystemIndices.SERVER_SYSTEM_FEATURE_DESCRIPTORS: each feature with its
/// system index descriptors' patterns.
pub(crate) const FEATURES: &[(&str, &str)] = &[("synonyms", ".synonyms-*"), ("tasks", ".tasks*")];

/// SystemIndices.isSystemName for the server's descriptors: a name their
/// patterns (simple patterns: `*` stands for any characters) or the
/// synonyms alias match.
pub(crate) fn is_system_name(name: &str) -> bool {
    name == ".synonyms" || FEATURES.iter().any(|(_, pattern)| es_data::glob::glob_match(pattern, name))
}

/// Creating a system index other than from its descriptor (a REST create
/// or auto-create of such a name): not modelled yet.
pub(crate) fn system_index_creation_unsupported(name: &str) -> EsException {
    EsException::not_supported(format!(
        "creating system index [{name}] through this API is not supported yet; the feature that owns it creates it"
    ))
}

/// RestResetFeatureStateAction, TransportResetFeatureStateAction: a
/// feature that fails makes the response a 500.
pub fn reset_features(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    req.finish_prepare()?;
    let indices = node.indices_service()?;
    let mut statuses = Vec::new();
    let mut failed = false;
    for (feature, pattern) in FEATURES {
        // Feature.cleanUpFeature: the indices the descriptor matches, deleted
        // with the descriptor's origin
        let project = Project::from_node(node)?;
        let matching: Vec<String> =
            project.indices.keys().filter(|n| es_data::glob::glob_match(pattern, n)).cloned().collect();
        let status = match matching.is_empty() {
            true => Ok(()),
            false => indices.delete_indices(&matching).map(|_| ()),
        };
        statuses.push(match status {
            Ok(()) => format!(r#"{{"feature_name":{},"status":"SUCCESS"}}"#, string(feature)),
            Err(e) => {
                failed = true;
                // ResetFeatureStateStatus.failure: the exceptions' messages
                let reason = format!("[{}]", e.reason);
                format!(
                    r#"{{"feature_name":{},"status":"FAILURE","exception":{{"type":"exception","reason":{}}}}}"#,
                    string(feature),
                    string(&reason)
                )
            }
        });
    }
    Ok(Response::json(if failed { 500 } else { 200 }, format!(r#"{{"features":[{}]}}"#, statuses.join(","))))
}
