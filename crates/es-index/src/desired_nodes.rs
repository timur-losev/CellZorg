// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/metadata/DesiredNode.java (the constructor's checks,
//     equalsWithProcessorsCloseTo, ProcessorsRange, toInnerXContent)
//   cluster/metadata/DesiredNodes.java (create, createIncludingStatusFrom-
//     PreviousVersion, isSupersededBy, hasSameVersion, checkForDuplicated-
//     ExternalIDs, updateDesiredNodesStatusIfNeeded, toXContent)
//   cluster/metadata/DesiredNodeWithStatus.java (Status, toXContent)
//   cluster/metadata/DesiredNodesMetadata.java (the "desired_nodes" custom
//     with its "latest" field, API and gateway contexts)
//   action/admin/cluster/desirednodes/TransportUpdateDesiredNodesAction.java
//     (updateDesiredNodes and the executor's batch)
//   action/admin/cluster/desirednodes/TransportDeleteDesiredNodesAction.java
//   action/admin/cluster/desirednodes/TransportGetDesiredNodesAction.java
//   cluster/desirednodes/VersionConflictException.java
//   common/unit/Processors.java (the rounding to five decimals, the
//     closeness test)
//   cluster/node/DiscoveryNodeRole.java (the role names, voting_only's check)
//   node/NodeRoleSettings.java, common/settings/Settings.java (getAsList),
//     node/Node.java (node.external_id falling back to node.name)
//
// The desired nodes an orchestrator declares: a cluster custom of the
// metadata, kept in the gateway state with each node's status, served by
// the _internal/desired_nodes APIs without it.
//
// JVM artifact: the sets of actualized and pending nodes DesiredNodes keeps
// beside its map only cache a filter of the map.

use core_codec_lucene::java_hash::{hash_map_copy_order, JavaHashSet};
use es_codec::index_metadata::SettingValue;
use es_codec::settings_tree::{flatten, structured, SettingsNode};
use es_codec::smile::SmileValue;

use crate::byte_size::{parse_bytes_size_value, ByteSizeValue};
use crate::engine::BoxErr;
use crate::errors::EsException;
use crate::gateway::GatewayState;
use crate::indices::IndicesService;
use crate::templates::TemplateSettings;

/// DesiredNodesMetadata.TYPE
pub const TYPE: &str = "desired_nodes";

/// DiscoveryNodeRole: the roles the server defines (ROLE_MAP).
const ROLE_NAMES: [&str; 14] = [
    "data",
    "data_cold",
    "data_content",
    "data_frozen",
    "data_hot",
    "data_warm",
    "index",
    "ingest",
    "master",
    "ml",
    "remote_cluster_client",
    "search",
    "transform",
    "voting_only",
];

// ---------------------------------------------------------------- processors

/// Processors.MIN_REPRESENTABLE_PROCESSORS
const MIN_REPRESENTABLE_PROCESSORS: f64 = 1e-5;

/// new Processors(count): BigDecimal(count).setScale(5, HALF_UP), at least
/// 1e-5, zero kept.
pub fn processors(count: f64) -> f64 {
    if count == 0.0 {
        return count;
    }
    MIN_REPRESENTABLE_PROCESSORS.max(round_half_up_5(count))
}

/// The double nearest to the exact binary value of `x` rounded half up to
/// five decimals, for a finite positive `x`.
fn round_half_up_5(x: f64) -> f64 {
    // x = mantissa * 2^exponent
    let bits = x.to_bits();
    let raw_exponent = ((bits >> 52) & 0x7FF) as i64;
    let fraction = bits & ((1 << 52) - 1);
    let (mantissa, exponent) = if raw_exponent == 0 { (fraction, -1074) } else { (fraction | (1 << 52), raw_exponent - 1075) };
    if exponent >= 0 {
        // an integer already
        return x;
    }
    let shift = -exponent;
    if shift >= 120 {
        // below 2^-67: nothing reaches the fifth decimal
        return 0.0;
    }
    let scaled = mantissa as u128 * 100_000;
    let mut units = scaled >> shift;
    let remainder = scaled & ((1u128 << shift) - 1);
    if remainder >= 1u128 << (shift - 1) {
        units += 1;
    }
    format!("{units}e-5").parse().expect("a decimal")
}

/// Processors.equalsOrCloseTo: equal, or equal as floats within an ulp and
/// the smallest representable count.
fn processors_close_to(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            if a == b {
                return true;
            }
            let (fa, fb) = (a as f32, b as f32);
            let max_error = ulp(fa).max(ulp(fb)) + MIN_REPRESENTABLE_PROCESSORS as f32;
            fa.is_finite() && fb.is_finite() && (fa - fb).abs() < max_error
        }
        _ => false,
    }
}

/// Math.ulp(float)
fn ulp(f: f32) -> f32 {
    if !f.is_finite() {
        return f32::NAN;
    }
    let a = f.abs();
    if a == f32::MAX {
        return 2f32.powi(104);
    }
    f32::from_bits(a.to_bits() + 1) - a
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProcessorsRange {
    pub min: f64,
    pub max: Option<f64>,
}

impl ProcessorsRange {
    /// The record's compact constructor.
    pub fn new(min: f64, max: Option<f64>) -> Result<ProcessorsRange, EsException> {
        if let Some(max) = max {
            if min > max {
                return Err(EsException::illegal_argument(format!(
                    "min processors must be less than or equal to max processors and it was: min: {} max: {}",
                    es_data::java_fmt::java_double(min),
                    es_data::java_fmt::java_double(max)
                )));
            }
        }
        Ok(ProcessorsRange { min, max })
    }

    fn close_to(a: Option<&ProcessorsRange>, b: Option<&ProcessorsRange>) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => a == b || (processors_close_to(Some(a.min), Some(b.min)) && processors_close_to(a.max, b.max)),
            _ => false,
        }
    }
}

// ---------------------------------------------------------------- nodes

#[derive(Debug, Clone, PartialEq)]
pub struct DesiredNode {
    /// Settings.fromXContent: flat keys, null values kept
    pub settings: TemplateSettings,
    pub processors: Option<f64>,
    pub processors_range: Option<ProcessorsRange>,
    pub memory: ByteSizeValue,
    pub storage: ByteSizeValue,
    pub external_id: String,
    /// node.roles has the master role (the default roles do)
    pub has_master_role: bool,
}

/// Settings.get: a list value as List.toString renders it.
fn setting_text(settings: &TemplateSettings, key: &str) -> Option<String> {
    match settings.get(key) {
        Some(Some(SettingValue::Str(s))) => Some(s.clone()),
        Some(Some(SettingValue::List(l))) => Some(format!("[{}]", l.join(", "))),
        _ => None,
    }
}

/// NODE_ROLES_SETTING.get: the roles given by name, None for the defaults.
fn roles_from_settings(settings: &TemplateSettings) -> Result<Option<Vec<String>>, EsException> {
    // Settings.getAsList(key, null): a list as is, a string split on commas
    let names: Vec<String> = match settings.get("node.roles") {
        Some(Some(SettingValue::List(l))) => l.clone(),
        Some(Some(SettingValue::Str(s))) => {
            // Strings.splitStringByCommaToArray (String.split: trailing
            // empty strings dropped), each part trimmed
            let mut parts: Vec<&str> = s.split(',').collect();
            while parts.last().is_some_and(|p| p.is_empty()) {
                parts.pop();
            }
            parts.into_iter().map(|p| p.trim_matches(|c: char| c <= ' ').to_string()).collect()
        }
        _ => return Ok(None),
    };
    if names.is_empty() && !matches!(settings.get("node.roles"), Some(Some(SettingValue::List(_)))) {
        return Ok(None);
    }
    for n in &names {
        if !ROLE_NAMES.contains(&n.as_str()) {
            return Err(EsException::illegal_argument(format!("unknown role [{n}]")));
        }
    }
    if names.iter().any(|n| n == "voting_only") && !names.iter().any(|n| n == "master") {
        return Err(EsException::illegal_argument("voting-only node must be master-eligible"));
    }
    Ok(Some(names))
}

impl DesiredNode {
    /// DesiredNode's constructor and its checks, in their order.
    pub fn new(
        settings: TemplateSettings,
        processors: Option<f64>,
        processors_range: Option<ProcessorsRange>,
        memory: ByteSizeValue,
        storage: ByteSizeValue,
    ) -> Result<DesiredNode, EsException> {
        if processors.is_none() && processors_range.is_none() {
            return Err(EsException::illegal_argument("processors or processors_range should be specified and none was specified"));
        }
        if processors.is_some() && processors_range.is_some() {
            return Err(EsException::illegal_argument(
                "processors and processors_range were specified, but only one should be specified",
            ));
        }
        // node.external_id, falling back to node.name
        let external_id = setting_text(&settings, "node.external_id").or_else(|| setting_text(&settings, "node.name")).unwrap_or_default();
        if external_id.chars().all(char::is_whitespace) {
            return Err(EsException::illegal_argument("[node.name] or [node.external_id] is missing or empty"));
        }
        let has_master_role = roles_from_settings(&settings)?.is_none_or(|r| r.iter().any(|n| n == "master"));
        Ok(DesiredNode { settings, processors, processors_range, memory, storage, external_id, has_master_role })
    }

    /// DesiredNode.equalsWithProcessorsCloseTo (the roles follow from the
    /// settings).
    fn equals_with_processors_close_to(&self, that: &DesiredNode) -> bool {
        self.settings == that.settings
            && self.memory == that.memory
            && self.storage == that.storage
            && self.external_id == that.external_id
            && processors_close_to(self.processors, that.processors)
            && ProcessorsRange::close_to(self.processors_range.as_ref(), that.processors_range.as_ref())
    }
}

/// DesiredNodeWithStatus.Status
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pending = 0,
    Actualized = 1,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DesiredNodeWithStatus {
    pub node: DesiredNode,
    pub status: Status,
}

/// DesiredNodes: a history, its version and the nodes by external id, in
/// the iteration order of their map (a TreeMap when created, a HashMap
/// once a node's status changed).
#[derive(Debug, Clone, PartialEq)]
pub struct DesiredNodes {
    pub history_id: String,
    pub version: i64,
    pub nodes: Vec<DesiredNodeWithStatus>,
}

/// VersionConflictException
fn version_conflict(reason: String) -> EsException {
    EsException::new("version_conflict_exception", reason, 409)
}

impl DesiredNodes {
    /// DesiredNodes.create: no two nodes with one external id; the nodes
    /// sorted by it.
    pub fn create(history_id: &str, version: i64, mut nodes: Vec<DesiredNodeWithStatus>) -> Result<DesiredNodes, EsException> {
        let mut seen: Vec<&str> = Vec::new();
        let mut duplicated = JavaHashSet::new();
        for n in &nodes {
            if seen.contains(&n.node.external_id.as_str()) {
                duplicated.insert(&n.node.external_id);
            } else {
                seen.push(&n.node.external_id);
            }
        }
        if !duplicated.is_empty() {
            let ids: Vec<String> = duplicated.iter().map(str::to_string).collect();
            return Err(EsException::illegal_argument(format!(
                "Some nodes contain the same setting value [{}] for [node.external_id]",
                ids.join(", ")
            )));
        }
        nodes.sort_by(|a, b| java_string_cmp(&a.node.external_id, &b.node.external_id));
        Ok(DesiredNodes { history_id: history_id.to_string(), version, nodes })
    }

    /// createIncludingStatusFromPreviousVersion: a node of the same
    /// history keeps its status, the others are pending.
    fn create_including_status_from_previous(
        history_id: &str,
        version: i64,
        nodes: Vec<DesiredNode>,
        previous: Option<&DesiredNodes>,
    ) -> Result<DesiredNodes, EsException> {
        let previous = previous.filter(|p| p.history_id == history_id);
        let with_status = nodes
            .into_iter()
            .map(|node| {
                let status = previous
                    .and_then(|p| p.find(&node.external_id))
                    .map_or(Status::Pending, |n| n.status);
                DesiredNodeWithStatus { node, status }
            })
            .collect();
        DesiredNodes::create(history_id, version, with_status)
    }

    pub fn find(&self, external_id: &str) -> Option<&DesiredNodeWithStatus> {
        self.nodes.iter().find(|n| n.node.external_id == external_id)
    }

    fn is_superseded_by(&self, other: &DesiredNodes) -> bool {
        self.history_id != other.history_id || self.version < other.version
    }

    fn has_same_version(&self, other: &DesiredNodes) -> bool {
        self.history_id == other.history_id && self.version == other.version
    }

    fn equals_with_processors_close_to(&self, that: &DesiredNodes) -> bool {
        self.version == that.version
            && self.history_id == that.history_id
            && self.nodes.len() == that.nodes.len()
            && self.nodes.iter().all(|n| {
                that.find(&n.node.external_id)
                    .is_some_and(|o| n.status == o.status && n.node.equals_with_processors_close_to(&o.node))
            })
    }

    /// updateDesiredNodesStatusIfNeeded: a pending node whose external id
    /// is a node of the cluster becomes actualized; the nodes then iterate
    /// in the order of the HashMap copy that carries the change.
    pub fn update_status_if_needed(self, cluster_external_ids: &[&str]) -> (DesiredNodes, bool) {
        let pending_present =
            self.nodes.iter().any(|n| n.status == Status::Pending && cluster_external_ids.contains(&n.node.external_id.as_str()));
        if !pending_present {
            return (self, false);
        }
        let keys: Vec<&str> = self.nodes.iter().map(|n| n.node.external_id.as_str()).collect();
        let order = hash_map_copy_order(&keys);
        let mut nodes: Vec<DesiredNodeWithStatus> = order.into_iter().map(|i| self.nodes[i].clone()).collect();
        for n in &mut nodes {
            if n.status == Status::Pending && cluster_external_ids.contains(&n.node.external_id.as_str()) {
                n.status = Status::Actualized;
            }
        }
        (DesiredNodes { history_id: self.history_id, version: self.version, nodes }, true)
    }

    /// DesiredNodesMetadata.toXContentChunked in the gateway context: the
    /// custom's object, `latest` with the nodes and their status.
    pub fn to_gateway(&self) -> SmileValue {
        let mut nodes = Vec::new();
        for n in &self.nodes {
            let d = &n.node;
            // Settings.toXContent without flat_settings: nested
            let settings = SmileValue::Object(
                structured(d.settings.iter().map(|(k, v)| (k, v.as_ref()))).into_iter().map(|(k, v)| (k, settings_node_value(&v))).collect(),
            );
            let mut fields = vec![("settings".to_string(), settings)];
            if let Some(p) = d.processors {
                fields.push(("processors".into(), SmileValue::Double(p)));
            }
            if let Some(r) = &d.processors_range {
                let mut range = vec![("min".to_string(), SmileValue::Double(r.min))];
                if let Some(max) = r.max {
                    range.push(("max".into(), SmileValue::Double(max)));
                }
                fields.push(("processors_range".into(), SmileValue::Object(range)));
            }
            fields.push(("memory".into(), SmileValue::String(d.memory.to_java_string())));
            fields.push(("storage".into(), SmileValue::String(d.storage.to_java_string())));
            fields.push(("status".into(), SmileValue::Int(n.status as i32)));
            nodes.push(SmileValue::Object(fields));
        }
        SmileValue::Object(vec![(
            "latest".into(),
            SmileValue::Object(vec![
                ("history_id".into(), SmileValue::String(self.history_id.clone())),
                ("version".into(), SmileValue::Long(self.version)),
                ("nodes".into(), SmileValue::Array(nodes)),
            ]),
        )])
    }

    /// DesiredNodesMetadata.PARSER over the stored custom (the nodes as
    /// DesiredNodes.create orders them).
    pub fn from_gateway(v: &SmileValue) -> Result<DesiredNodes, BoxErr> {
        let latest = v.get("latest").ok_or("desired_nodes without [latest]")?;
        let history_id = latest.get("history_id").and_then(SmileValue::as_str).ok_or("desired_nodes without [history_id]")?;
        let version = latest.get("version").and_then(SmileValue::as_i64).ok_or("desired_nodes without [version]")?;
        let Some(SmileValue::Array(items)) = latest.get("nodes") else {
            return Err("desired_nodes without [nodes]".into());
        };
        let number = |x: &SmileValue| -> Option<f64> {
            match x {
                SmileValue::Double(d) => Some(*d),
                SmileValue::Float(f) => Some(*f as f64),
                SmileValue::Int(i) => Some(*i as f64),
                SmileValue::Long(l) => Some(*l as f64),
                _ => None,
            }
        };
        let mut nodes = Vec::new();
        for item in items {
            let settings = item.get("settings").and_then(|s| flatten(&s.to_json())).ok_or("a desired node without [settings]")?;
            let count = item.get("processors").and_then(number).map(processors);
            let processors_range = match item.get("processors_range") {
                Some(r @ SmileValue::Object(_)) => Some(ProcessorsRange::new(
                    r.get("min").and_then(number).map(processors).ok_or("processors_range without [min]")?,
                    r.get("max").and_then(number).map(processors),
                )?),
                _ => None,
            };
            let size = |field: &str| -> Result<ByteSizeValue, BoxErr> {
                let text = item.get(field).and_then(SmileValue::as_str).ok_or_else(|| format!("a desired node without [{field}]"))?;
                Ok(parse_bytes_size_value(text, field)?)
            };
            let status = match item.get("status").and_then(SmileValue::as_i64) {
                None | Some(0) => Status::Pending,
                Some(1) => Status::Actualized,
                Some(other) => return Err(format!("Unknown status {other}").into()),
            };
            let node = DesiredNode::new(settings, count, processors_range, size("memory")?, size("storage")?)?;
            nodes.push(DesiredNodeWithStatus { node, status });
        }
        Ok(DesiredNodes::create(history_id, version, nodes)?)
    }
}

fn settings_node_value(n: &SettingsNode) -> SmileValue {
    match n {
        SettingsNode::Value(None) => SmileValue::Null,
        SettingsNode::Value(Some(SettingValue::Str(s))) => SmileValue::String(s.clone()),
        SettingsNode::Value(Some(SettingValue::List(l))) => SmileValue::Array(l.iter().map(|s| SmileValue::String(s.clone())).collect()),
        SettingsNode::Map(m) => SmileValue::Object(m.iter().map(|(k, v)| (k.clone(), settings_node_value(v))).collect()),
        SettingsNode::Array(items) => SmileValue::Array(items.iter().map(settings_node_value).collect()),
    }
}

/// String.compareTo: UTF-16 code unit order.
fn java_string_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// TransportUpdateDesiredNodesAction.updateDesiredNodes: the proposed
/// nodes, or the latest ones when they define the same (processors
/// compared as floats).
fn update_desired_nodes(
    latest: Option<&DesiredNodes>,
    history_id: &str,
    version: i64,
    nodes: Vec<DesiredNode>,
) -> Result<DesiredNodes, EsException> {
    let proposed = DesiredNodes::create_including_status_from_previous(history_id, version, nodes, latest)?;
    if let Some(latest) = latest {
        if latest.equals_with_processors_close_to(&proposed) {
            return Ok(latest.clone());
        }
        if latest.has_same_version(&proposed) {
            return Err(EsException::illegal_argument(format!(
                "Desired nodes with history [{}] and version [{}] already exists with a different definition",
                latest.history_id, latest.version
            )));
        }
        if !latest.is_superseded_by(&proposed) {
            return Err(version_conflict(format!(
                "version [{}] has been superseded by version [{}] for history [{}]",
                proposed.version, latest.version, latest.history_id
            )));
        }
    }
    Ok(proposed)
}

// ---------------------------------------------------------------- actions

/// The latest desired nodes of the state: as this process last set them,
/// else as the stored custom gives them back (DesiredNodesMetadata.PARSER:
/// the nodes sorted by external id, the sizes as stored).
fn current(gateway: &GatewayState) -> Result<Option<DesiredNodes>, EsException> {
    if let Some(live) = &gateway.desired_nodes {
        return Ok(live.clone());
    }
    match gateway.cluster_custom(TYPE) {
        None => Ok(None),
        Some(v) => DesiredNodes::from_gateway(v).map(Some).map_err(|e| EsException::internal(e.to_string())),
    }
}

/// Replace the custom and publish the new state.
fn store_and_publish(svc: &IndicesService, gateway: &mut GatewayState, d: Option<DesiredNodes>) -> Result<(), EsException> {
    gateway.set_cluster_custom(TYPE, d.as_ref().map(DesiredNodes::to_gateway)).map_err(|e| EsException::internal(e.to_string()))?;
    gateway.desired_nodes = Some(d);
    gateway.publish(&svc.owned_metadata(None, &[]), &[]).map_err(|e| EsException::internal(e.to_string()))
}

impl IndicesService {
    /// DesiredNodes.latestFromClusterState
    pub fn latest_desired_nodes(&self) -> Result<Option<DesiredNodes>, EsException> {
        current(&self.gateway.lock().unwrap())
    }

    /// The update executor for one request: a dry run checks the update
    /// and leaves the state alone; otherwise the nodes are replaced (their
    /// status updated for the nodes of the cluster, `external_ids`) and a
    /// new state published when they changed. Returns whether the update
    /// replaced another history.
    pub fn update_desired_nodes(
        &self,
        history_id: &str,
        version: i64,
        nodes: Vec<DesiredNode>,
        dry_run: bool,
        external_ids: &[&str],
    ) -> Result<bool, EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let initial = current(&gateway)?;
        let updated = update_desired_nodes(initial.as_ref(), history_id, version, nodes)?;
        if dry_run {
            return Ok(false);
        }
        let replaced_existing_history_id = initial.as_ref().is_some_and(|p| p.history_id != updated.history_id);
        let (updated, _) = updated.update_status_if_needed(external_ids);
        if initial.as_ref() != Some(&updated) {
            store_and_publish(self, &mut gateway, Some(updated))?;
        }
        Ok(replaced_existing_history_id)
    }

    /// The delete executor: the custom removed, a new state published even
    /// when there was none.
    pub fn delete_desired_nodes(&self) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        store_and_publish(self, &mut gateway, None)
    }

    /// The node joining (NodeJoinExecutor): its pending desired node, if
    /// any, becomes actualized.
    pub fn actualize_desired_node(&self, external_id: &str) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let Some(latest) = current(&gateway)? else { return Ok(()) };
        let (updated, changed) = latest.update_status_if_needed(&[external_id]);
        if changed {
            store_and_publish(self, &mut gateway, Some(updated))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, processors_count: f64) -> DesiredNode {
        let mut settings = TemplateSettings::new();
        settings.insert("node.name".into(), Some(SettingValue::Str(name.into())));
        DesiredNode::new(
            settings,
            Some(processors(processors_count)),
            None,
            parse_bytes_size_value("64gb", "memory").unwrap(),
            parse_bytes_size_value("128gb", "storage").unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn processors_round_half_up_to_five_decimals() {
        assert_eq!(processors(8.5), 8.5);
        assert_eq!(processors(0.015625), 0.01563);
        assert_eq!(processors(1.123456), 1.12346);
        assert_eq!(processors(1e-9), 1e-5);
        assert_eq!(processors(0.0), 0.0);
        assert!(processors_close_to(Some(8.5), Some(8.500001)));
        assert!(!processors_close_to(Some(8.5), Some(8.6)));
    }

    #[test]
    fn updates_follow_the_history_rules() {
        let v1 = update_desired_nodes(None, "test", 1, vec![node("b", 8.5), node("a", 16.0)]).unwrap();
        assert_eq!(v1.nodes.iter().map(|n| n.node.external_id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        // the same definition, processors close as floats: unchanged
        assert_eq!(update_desired_nodes(Some(&v1), "test", 1, vec![node("a", 16.0000001), node("b", 8.5)]).unwrap(), v1);
        let e = update_desired_nodes(Some(&v1), "test", 1, vec![node("a", 4.0)]).unwrap_err();
        assert_eq!(e.reason, "Desired nodes with history [test] and version [1] already exists with a different definition");
        let v2 = update_desired_nodes(Some(&v1), "test", 2, vec![node("a", 4.0)]).unwrap();
        let e = update_desired_nodes(Some(&v2), "test", 1, vec![node("a", 4.0), node("c", 1.0)]).unwrap_err();
        assert_eq!((e.error_type.as_str(), e.status), ("version_conflict_exception", 409));
        assert_eq!(e.reason, "version [1] has been superseded by version [2] for history [test]");
        // another history may start over
        assert!(update_desired_nodes(Some(&v2), "other", 1, vec![node("a", 4.0)]).is_ok());
        let e = update_desired_nodes(None, "test", 1, vec![node("a", 4.0), node("a", 2.0)]).unwrap_err();
        assert_eq!(e.reason, "Some nodes contain the same setting value [a] for [node.external_id]");
    }

    #[test]
    fn statuses_survive_the_gateway_and_actualize() {
        let v1 = update_desired_nodes(None, "h", 1, vec![node("x", 1.0), node("spike", 2.0)]).unwrap();
        let (v1, changed) = v1.update_status_if_needed(&["spike"]);
        assert!(changed);
        assert_eq!(v1.find("spike").unwrap().status, Status::Actualized);
        let back = DesiredNodes::from_gateway(&v1.to_gateway()).unwrap();
        assert_eq!(back.find("spike").unwrap().status, Status::Actualized);
        assert_eq!(back.find("x").unwrap().status, Status::Pending);
        // a later version of the same history keeps the status
        let v2 = update_desired_nodes(Some(&back), "h", 2, vec![node("spike", 2.0)]).unwrap();
        assert_eq!(v2.find("spike").unwrap().status, Status::Actualized);
    }

    #[test]
    fn roles_are_checked() {
        let mut settings = TemplateSettings::new();
        settings.insert("node.name".into(), Some(SettingValue::Str("n".into())));
        settings.insert("node.roles".into(), Some(SettingValue::Str("unknown,other".into())));
        let size = parse_bytes_size_value("1gb", "memory").unwrap();
        let e = DesiredNode::new(settings.clone(), Some(1.0), None, size, size).unwrap_err();
        assert_eq!(e.reason, "unknown role [unknown]");
        settings.insert("node.roles".into(), Some(SettingValue::List(vec!["data".into()])));
        assert!(!DesiredNode::new(settings, Some(1.0), None, size, size).unwrap().has_master_role);
    }
}
