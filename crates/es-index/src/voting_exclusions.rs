// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/admin/cluster/configuration/AddVotingConfigExclusionsRequest.java
//     (resolveVotingConfigExclusions, resolveVotingConfigExclusionsAndCheckMaximum)
//   action/admin/cluster/configuration/TransportAddVotingConfigExclusionsAction.java
//     (masterOperation: the update task and the wait for the nodes' removal)
//   action/admin/cluster/configuration/TransportClearVotingConfigExclusionsAction.java
//   cluster/coordination/CoordinationMetadata.java (VotingConfigExclusion,
//     MISSING_VALUE_MARKER, Builder.addVotingConfigExclusion and
//     clearVotingConfigExclusions)
//
// Voting configuration exclusions on a single-node cluster: exclusions of
// absent nodes are recorded in the coordination metadata and cleared. An
// exclusion of this node would wait for the node to leave the voting
// configuration, which a lone master never does: refused before the state
// changes.

use crate::errors::EsException;
use crate::indices::IndicesService;

/// VotingConfigExclusion.MISSING_VALUE_MARKER
pub const MISSING_VALUE_MARKER: &str = "_absent_";

/// The nodes an add request names: by persistent id or by name, never
/// both and never neither (the request constructor's check).
pub enum ExclusionTargets {
    Ids(Vec<String>),
    Names(Vec<String>),
}

/// Arrays.asList(...).toString()
fn java_list(items: &[String]) -> String {
    format!("[{}]", items.join(", "))
}

impl IndicesService {
    /// TransportAddVotingConfigExclusionsAction.masterOperation: the
    /// exclusions resolved against the nodes of the cluster (absent nodes
    /// get the missing-value marker), those already present dropped, the
    /// maximum checked, then a new state published.
    pub fn add_voting_config_exclusions(&self, targets: &ExclusionTargets, node_name: &str) -> Result<(), EsException> {
        let max = self.cluster_settings().max_voting_config_exclusions();
        let mut gateway = self.gateway.lock().unwrap();
        let existing = gateway.voting_config_exclusions();
        let node_id = self.node_id();
        // resolveVotingConfigExclusions, into a set
        let mut resolved: Vec<(String, String)> = Vec::new();
        let this_node = |what: &str| {
            EsException::not_supported(format!(
                "excluding {what} from the voting configuration is not supported yet: the only master-eligible node cannot leave it"
            ))
        };
        match targets {
            ExclusionTargets::Ids(ids) => {
                for id in ids {
                    if id == node_id {
                        return Err(this_node(&format!("this node [{id}]")));
                    }
                    resolved.push((id.clone(), MISSING_VALUE_MARKER.into()));
                }
            }
            ExclusionTargets::Names(names) => {
                for name in names {
                    if name == node_name {
                        return Err(this_node(&format!("this node [{name}]")));
                    }
                    resolved.push((MISSING_VALUE_MARKER.into(), name.clone()));
                }
            }
        }
        let mut new: Vec<(String, String)> = Vec::new();
        for e in resolved {
            if !new.contains(&e) && !existing.contains(&e) {
                new.push(e);
            }
        }
        // resolveVotingConfigExclusionsAndCheckMaximum
        if (existing.len() + new.len()) as i64 > max {
            let nodes = match targets {
                ExclusionTargets::Names(n) => format!("nodes named {}", java_list(n)),
                ExclusionTargets::Ids(i) => format!("nodes with ids {}", java_list(i)),
            };
            return Err(EsException::illegal_argument(format!(
                "add voting config exclusions request for {nodes} would add [{}] exclusions to the existing [{}] which would exceed the maximum of [{max}] set by [{}]",
                new.len(),
                existing.len(),
                crate::cluster_settings::MAX_VOTING_CONFIG_EXCLUSIONS
            )));
        }
        // CoordinationMetadata keeps a Set.copyOf the exclusions, whose
        // iteration order each JVM randomizes: the order kept here is the
        // order they were added in
        let mut all = existing;
        all.extend(new);
        gateway.set_voting_config_exclusions(&all).map_err(|e| EsException::internal(e.to_string()))?;
        // the exclusions name no node of the voting configuration: the
        // wait for their removal is over at once
        gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(|e| EsException::internal(e.to_string()))
    }

    /// TransportClearVotingConfigExclusionsAction.masterOperation: with
    /// wait_for_removal, an exclusion of a node of the cluster (only this
    /// one could be) would wait for it to leave; otherwise the exclusions
    /// are cleared in a new state.
    pub fn clear_voting_config_exclusions(&self, wait_for_removal: bool) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        if wait_for_removal && gateway.voting_config_exclusions().iter().any(|(id, _)| id == self.node_id()) {
            return Err(EsException::not_supported(
                "waiting for this node, which a voting config exclusion names, to leave the cluster is not supported yet; set ?wait_for_removal=false",
            ));
        }
        gateway.set_voting_config_exclusions(&[]).map_err(|e| EsException::internal(e.to_string()))?;
        gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(|e| EsException::internal(e.to_string()))
    }
}
