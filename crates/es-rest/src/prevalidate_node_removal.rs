// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/rest/action/admin/cluster/
//     RestPrevalidateNodeRemovalAction.java (the parameters)
//   server/src/main/java/org/elasticsearch/action/admin/cluster/node/shutdown/
//     PrevalidateNodeRemovalRequest.java (validate)
//     TransportPrevalidateNodeRemovalAction.java (resolveNodes,
//     doPrevalidation)
//     NodesRemovalPrevalidation.java (toXContent, Reason)
//
// The node removal prevalidation API: whether the nodes named by name, id
// or external id can leave the cluster without losing the data of a red
// index.

use es_index::errors::EsException;

use crate::action::Node;
use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::json::string;
use crate::rest::RestRequest;

/// RestPrevalidateNodeRemovalAction.prepareRequest, then the request's
/// validate and TransportPrevalidateNodeRemovalAction.masterOperation.
pub fn prevalidate_node_removal(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    if req.param("master_timeout").is_some() {
        req.param_as_time("master_timeout")?;
    } else {
        req.param_as_time("timeout")?;
    }
    let array = |key: &str| req.param(key).map(|v| split_string_by_comma(&v)).unwrap_or_default();
    let ids = array("ids");
    let names = array("names");
    let external_ids = array("external_ids");
    req.param_as_time("timeout")?;
    req.finish_prepare()?;
    // PrevalidateNodeRemovalRequest.validate
    let given = [&names, &ids, &external_ids].iter().filter(|a| !a.is_empty()).count();
    if given == 0 {
        return Err(EsException::validation(&["request must contain one of the parameters 'names', 'ids', or 'external_ids'".into()]));
    }
    if given > 1 {
        return Err(EsException::validation(&[
            "request must contain only one of the parameters 'names', 'ids', or 'external_ids'".into(),
        ]));
    }
    let local = &node.local;
    resolve_nodes(&local.id, &local.name, &local.external_id, &names, &ids, &external_ids)?;
    // doPrevalidation: ClusterStateHealth over every index
    let health = crate::health::cluster_health_summary(node);
    if health.status == "red" {
        return Err(EsException::not_supported(
            "prevalidating a node removal while the cluster is red (the shard path check) is not supported yet",
        ));
    }
    Ok(Response::json(
        200,
        format!(
            r#"{{"is_safe":true,"message":"cluster status is not RED","nodes":[{{"name":{},"id":{},"external_id":{},"result":{{"is_safe":true,"reason":"no_problems","message":""}}}}]}}"#,
            string(&local.name),
            string(&local.id),
            string(&local.external_id),
        ),
    ))
}

/// TransportPrevalidateNodeRemovalAction.resolveNodes over this one-node
/// cluster: by name and by external id, the names are a set; by id, each
/// id of the array must resolve (a repeated id fails, naming none).
fn resolve_nodes(
    id: &str,
    name: &str,
    external_id: &str,
    names: &[String],
    ids: &[String],
    external_ids: &[String],
) -> Result<(), EsException> {
    let not_found = |reason: String| EsException::new("resource_not_found_exception", reason, 404);
    // the given values as a set, less the node's own: the ones not found
    let unresolved = |given: &[String], own: &str| -> Vec<String> {
        let mut set: Vec<String> = Vec::new();
        for g in given {
            if g != own && !set.contains(g) {
                set.push(g.clone());
            }
        }
        set
    };
    if !names.is_empty() {
        let left = unresolved(names, name);
        if !left.is_empty() {
            return Err(not_found(format!("could not resolve node names {}", hash_set_string(&left))));
        }
        return Ok(());
    }
    if !ids.is_empty() {
        let resolved = ids.iter().any(|i| i == id) as usize;
        if resolved < ids.len() {
            return Err(not_found(format!("could not resolve node IDs {}", hash_set_string(&unresolved(ids, id)))));
        }
        return Ok(());
    }
    let left = unresolved(external_ids, external_id);
    if !left.is_empty() {
        return Err(not_found(format!("could not resolve node external IDs {}", hash_set_string(&left))));
    }
    Ok(())
}

/// AbstractCollection.toString of a HashSet of strings.
fn hash_set_string(items: &[String]) -> String {
    let keys: Vec<&str> = items.iter().map(String::as_str).collect();
    let ordered: Vec<&str> = core_codec_lucene::java_hash::hash_map_order(&keys).into_iter().map(|i| keys[i]).collect();
    format!("[{}]", ordered.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn nodes_resolve_as_the_transport_action_does() {
        let resolve = |names: &[&str], ids: &[&str], ext: &[&str]| resolve_nodes("I", "N", "E", &v(names), &v(ids), &v(ext));
        assert!(resolve(&["N"], &[], &[]).is_ok());
        assert!(resolve(&["N", "N"], &[], &[]).is_ok());
        assert_eq!(resolve(&["N", "x"], &[], &[]).unwrap_err().reason, "could not resolve node names [x]");
        assert!(resolve(&[], &["I"], &[]).is_ok());
        // the ids are an array: a repeated id resolves to one node
        assert_eq!(resolve(&[], &["I", "I"], &[]).unwrap_err().reason, "could not resolve node IDs []");
        let e = resolve(&[], &[], &["non-existing-id"]).unwrap_err();
        assert_eq!((e.status, e.reason.as_str()), (404, "could not resolve node external IDs [non-existing-id]"));
    }
}
