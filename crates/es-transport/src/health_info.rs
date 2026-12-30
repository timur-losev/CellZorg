// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   health/node/UpdateHealthInfoCacheAction.java (NAME, Request)
//   health/node/FetchHealthInfoCacheAction.java (NAME, Request, Response)
//   health/node/HealthInfo.java (writeTo), health/node/DiskHealthInfo.java,
//   health/node/RepositoriesHealthInfo.java,
//   health/node/FileSettingsHealthInfo.java,
//   health/node/DataStreamLifecycleHealthInfo.java, DslErrorInfo.java,
//   health/node/DlmFrozenTransitionsHealthInfo.java,
//   health/node/DataRecoveryHealthInfo.java (each one's StreamInput form)
//   health/HealthStatus.java (writeTo), health/node/action/HealthNodeRequest.java
//   cluster/metadata/ProjectId.java (readFrom)
//
// The health node's transport actions: every node sends it its health
// information (disk, repositories, and from the master the cluster-wide
// parts), and a node computing the health report fetches it all.

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};

use crate::search::ParentTask;
use crate::version::TransportVersion;

/// TransportRequest: the parent TaskId (an empty node id when there is none)
fn read_parent_task(input: &mut StreamIn<'_>) -> Result<ParentTask> {
    let node = input.read_string()?;
    if node.is_empty() {
        return Ok(None);
    }
    Ok(Some((node, input.read_long()?)))
}

/// UpdateHealthInfoCacheAction.NAME
pub const UPDATE_ACTION_NAME: &str = "cluster:monitor/update/health/info";
/// FetchHealthInfoCacheAction.NAME
pub const FETCH_ACTION_NAME: &str = "cluster:monitor/fetch/health/info";

fn file_settings_health_info() -> TransportVersion {
    TransportVersion::from_name("file_settings_health_info")
}

fn dlm_frozen_transitions_health_info() -> TransportVersion {
    TransportVersion::from_name("dlm_frozen_transitions_health_info")
}

fn data_recovery_health_info() -> TransportVersion {
    TransportVersion::from_name("data_recovery_health_info")
}

/// DiskHealthInfo: the node's disk HealthStatus (its byte value: GREEN 0,
/// UNKNOWN 1, YELLOW 2, RED 3) and the Cause's ordinal, if any
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskHealthInfo {
    pub status: u8,
    pub cause: Option<i32>,
}

/// DiskHealthInfo.Cause.NODE_HAS_NO_DISK_STATS's ordinal
pub const CAUSE_NODE_HAS_NO_DISK_STATS: i32 = 3;
/// NODE_OVER_HIGH_THRESHOLD's ordinal
pub const CAUSE_NODE_OVER_HIGH_THRESHOLD: i32 = 0;
/// NODE_OVER_THE_FLOOD_STAGE_THRESHOLD's ordinal
pub const CAUSE_NODE_OVER_THE_FLOOD_STAGE_THRESHOLD: i32 = 1;

impl DiskHealthInfo {
    fn read(input: &mut StreamIn<'_>) -> Result<DiskHealthInfo> {
        // readEnum(HealthStatus.class): the ordinal, equal to the value
        let status = input.read_vint()?;
        if !(0..=3).contains(&status) {
            return Err(StreamError(format!("unknown value for health status [{status}]")));
        }
        let cause = if input.read_bool()? { Some(input.read_vint()?) } else { None };
        Ok(DiskHealthInfo { status: status as u8, cause })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_byte(self.status);
        match self.cause {
            Some(c) => {
                out.write_bool(true);
                out.write_vint(c);
            }
            None => out.write_bool(false),
        }
    }
}

/// RepositoriesHealthInfo: the repositories a node finds of an unknown type
/// and those it could not create
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RepositoriesHealthInfo {
    pub unknown: Vec<String>,
    pub invalid: Vec<String>,
}

impl RepositoriesHealthInfo {
    fn read(input: &mut StreamIn<'_>) -> Result<RepositoriesHealthInfo> {
        Ok(RepositoriesHealthInfo { unknown: input.read_string_collection()?, invalid: input.read_string_collection()? })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_string_collection(&self.unknown);
        out.write_string_collection(&self.invalid);
    }
}

/// FileSettingsHealthInfo
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSettingsHealthInfo {
    pub is_active: bool,
    pub change_count: i64,
    pub failure_streak: i64,
    pub most_recent_failure: Option<String>,
}

impl FileSettingsHealthInfo {
    /// FileSettingsHealthInfo.INDETERMINATE
    pub const INDETERMINATE: FileSettingsHealthInfo =
        FileSettingsHealthInfo { is_active: false, change_count: 0, failure_streak: 0, most_recent_failure: None };

    fn read(input: &mut StreamIn<'_>) -> Result<FileSettingsHealthInfo> {
        Ok(FileSettingsHealthInfo {
            is_active: input.read_bool()?,
            change_count: input.read_vlong()?,
            failure_streak: input.read_vlong()?,
            most_recent_failure: input.read_optional_string()?,
        })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_bool(self.is_active);
        out.write_vlong(self.change_count);
        out.write_vlong(self.failure_streak);
        out.write_optional_string(self.most_recent_failure.as_deref());
    }
}

/// DataStreamLifecycleHealthInfo(StreamInput), read past: only the
/// master's is kept, and this node is the master
fn skip_dsl_health_info(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<()> {
    let n = input.read_vint()?;
    for _ in 0..n.max(0) {
        // DslErrorInfo: the index, the first occurrence, the retry count,
        // the project
        input.read_string()?;
        input.read_long()?;
        input.read_vint()?;
        if version.supports(TransportVersion::from_name("add_project_id_to_dsl_error_info")) {
            input.read_string()?;
        }
    }
    input.read_vint()?;
    Ok(())
}

/// DlmFrozenTransitionsHealthInfo.readFrom, read past (the master's only)
fn skip_dlm_frozen_transitions_health_info(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<()> {
    for _ in 0..3 {
        input.read_bool()?;
    }
    let projects = input.read_vint()?;
    for _ in 0..projects.max(0) {
        input.read_string()?;
        let indices = input.read_vint()?;
        for _ in 0..indices.max(0) {
            input.read_string()?;
            input.read_vint()?;
        }
    }
    input.read_vint()?;
    input.read_vlong()?;
    input.read_vlong()?;
    if version.supports(TransportVersion::from_name("dlm_frozen_transitions_health_state_counts")) {
        let n = input.read_vint()?;
        for _ in 0..n.max(0) {
            input.read_vint()?;
            input.read_vint()?;
        }
    }
    Ok(())
}

/// DataRecoveryHealthInfo(StreamInput), read past (the master's only)
fn skip_data_recovery_health_info(input: &mut StreamIn<'_>) -> Result<()> {
    let n = input.read_vint()?;
    for _ in 0..n.max(0) {
        input.read_string()?;
        // ProjectSummary
        input.read_long()?;
        input.read_long()?;
        input.read_vint()?;
        input.read_vint()?;
        input.read_vint()?;
    }
    input.read_vlong()?;
    input.read_vlong()?;
    Ok(())
}

/// UpdateHealthInfoCacheAction.Request: the node and the health information
/// it sends. The parts only the master's request is kept for are read past
/// and reported as `cluster_wide`.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateRequest {
    pub parent: ParentTask,
    pub node_id: String,
    pub disk: Option<DiskHealthInfo>,
    pub repositories: Option<RepositoriesHealthInfo>,
    pub file_settings: Option<FileSettingsHealthInfo>,
    /// whether it carried data stream lifecycle, frozen transitions or data
    /// recovery information
    pub cluster_wide: bool,
}

impl UpdateRequest {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<UpdateRequest> {
        let parent = read_parent_task(input)?;
        let node_id = input.read_string()?;
        let disk = if input.read_bool()? { Some(DiskHealthInfo::read(input)?) } else { None };
        let mut cluster_wide = false;
        if input.read_bool()? {
            skip_dsl_health_info(input, version)?;
            cluster_wide = true;
        }
        let repositories = if input.read_bool()? { Some(RepositoriesHealthInfo::read(input)?) } else { None };
        let file_settings = if version.supports(file_settings_health_info()) && input.read_bool()? {
            Some(FileSettingsHealthInfo::read(input)?)
        } else {
            None
        };
        if version.supports(dlm_frozen_transitions_health_info()) && input.read_bool()? {
            skip_dlm_frozen_transitions_health_info(input, version)?;
            cluster_wide = true;
        }
        if version.supports(data_recovery_health_info()) && input.read_bool()? {
            skip_data_recovery_health_info(input)?;
            cluster_wide = true;
        }
        Ok(UpdateRequest { parent, node_id, disk, repositories, file_settings, cluster_wide })
    }

    /// Request.writeTo (with no cluster-wide parts)
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        crate::search::write_parent_task(&self.parent, out);
        out.write_string(&self.node_id);
        match &self.disk {
            Some(d) => {
                out.write_bool(true);
                d.write(out);
            }
            None => out.write_bool(false),
        }
        out.write_bool(false);
        match &self.repositories {
            Some(r) => {
                out.write_bool(true);
                r.write(out);
            }
            None => out.write_bool(false),
        }
        if version.supports(file_settings_health_info()) {
            match &self.file_settings {
                Some(f) => {
                    out.write_bool(true);
                    f.write(out);
                }
                None => out.write_bool(false),
            }
        }
        if version.supports(dlm_frozen_transitions_health_info()) {
            out.write_bool(false);
        }
        if version.supports(data_recovery_health_info()) {
            out.write_bool(false);
        }
    }
}

/// FetchHealthInfoCacheAction.Request: a HealthNodeRequest and nothing else
pub fn read_fetch_request(input: &mut StreamIn<'_>) -> Result<ParentTask> {
    read_parent_task(input)
}

/// The health information the health node holds (HealthInfo), without
/// data stream lifecycle, frozen transitions or data recovery information
#[derive(Debug, Clone, PartialEq)]
pub struct HealthInfo {
    pub disk_by_node: Vec<(String, DiskHealthInfo)>,
    pub repositories_by_node: Vec<(String, RepositoriesHealthInfo)>,
    pub file_settings: FileSettingsHealthInfo,
}

impl HealthInfo {
    /// FetchHealthInfoCacheAction.Response.writeTo: HealthInfo.writeTo
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        out.write_vint(self.disk_by_node.len() as i32);
        for (node, d) in &self.disk_by_node {
            out.write_string(node);
            d.write(out);
        }
        // no data stream lifecycle information
        out.write_bool(false);
        out.write_vint(self.repositories_by_node.len() as i32);
        for (node, r) in &self.repositories_by_node {
            out.write_string(node);
            r.write(out);
        }
        if version.supports(file_settings_health_info()) {
            out.write_bool(true);
            self.file_settings.write(out);
        }
        if version.supports(dlm_frozen_transitions_health_info()) {
            out.write_bool(false);
        }
        if version.supports(data_recovery_health_info()) {
            out.write_bool(false);
        }
    }
}

/// AcknowledgedResponse.TRUE
pub fn acknowledged() -> Vec<u8> {
    let mut out = StreamOut::new();
    out.write_bool(true);
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn an_update_request_round_trips() {
        let request = UpdateRequest {
            parent: None,
            node_id: "n1".into(),
            disk: Some(DiskHealthInfo { status: 2, cause: Some(CAUSE_NODE_OVER_HIGH_THRESHOLD) }),
            repositories: Some(RepositoriesHealthInfo { unknown: vec!["r1".into()], invalid: Vec::new() }),
            file_settings: None,
            cluster_wide: false,
        };
        let version = TransportVersion::current();
        let mut out = StreamOut::new();
        request.write(&mut out, version);
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        assert_eq!(UpdateRequest::read(&mut input, version).unwrap(), request);
        assert_eq!(input.remaining(), 0);
    }
}
