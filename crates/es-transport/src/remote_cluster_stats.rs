// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/admin/cluster/stats/TransportRemoteClusterStatsAction.java (NAME)
//   action/admin/cluster/stats/RemoteClusterStatsRequest.java
//   action/admin/cluster/stats/RemoteClusterStatsResponse.java
//   action/UntypedActionRequest.java, transport/AbstractTransportRequest.java
//   cluster/health/ClusterHealthStatus.java (writeTo, readFrom)
//
// The statistics a cluster asks of each of its remote clusters for
// `GET /_cluster/stats?include_remotes`: a request with nothing but its
// parent task, answered with the remote cluster's UUID, health, node
// versions and a few totals.

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};

use crate::search::ParentTask;

/// TransportRemoteClusterStatsAction.NAME
pub const ACTION_NAME: &str = "cluster:monitor/stats/remote";

/// RemoteClusterStatsRequest: an untyped request, its parent task alone.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RemoteClusterStatsRequest {
    pub parent_task: ParentTask,
}

impl RemoteClusterStatsRequest {
    pub fn read(input: &mut StreamIn<'_>) -> Result<RemoteClusterStatsRequest> {
        // TaskId.readFromStream
        let node = input.read_string()?;
        let parent_task = if node.is_empty() { None } else { Some((node, input.read_long()?)) };
        Ok(RemoteClusterStatsRequest { parent_task })
    }

    pub fn write(&self, out: &mut StreamOut) {
        match &self.parent_task {
            Some((node, id)) => {
                out.write_string(node);
                out.write_long(*id);
            }
            None => out.write_string(""),
        }
    }
}

/// ClusterHealthStatus
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthStatus {
    Green,
    Yellow,
    Red,
}

impl HealthStatus {
    /// name().toLowerCase(Locale.ROOT)
    pub fn name(self) -> &'static str {
        match self {
            HealthStatus::Green => "green",
            HealthStatus::Yellow => "yellow",
            HealthStatus::Red => "red",
        }
    }

    pub fn of_name(name: &str) -> Option<HealthStatus> {
        match name {
            "green" => Some(HealthStatus::Green),
            "yellow" => Some(HealthStatus::Yellow),
            "red" => Some(HealthStatus::Red),
            _ => None,
        }
    }

    pub(crate) fn read(input: &mut StreamIn<'_>) -> Result<HealthStatus> {
        match input.read_byte()? {
            0 => Ok(HealthStatus::Green),
            1 => Ok(HealthStatus::Yellow),
            2 => Ok(HealthStatus::Red),
            v => Err(StreamError(format!("No cluster health status for value [{v}]"))),
        }
    }

    pub(crate) fn write(self, out: &mut StreamOut) {
        out.write_byte(match self {
            HealthStatus::Green => 0,
            HealthStatus::Yellow => 1,
            HealthStatus::Red => 2,
        });
    }
}

/// RemoteClusterStatsResponse
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteClusterStatsResponse {
    pub cluster_uuid: String,
    pub status: HealthStatus,
    /// the nodes' versions (a HashSet on the sending side; read back in
    /// the order sent)
    pub versions: Vec<String>,
    pub nodes_count: i64,
    pub shards_count: i64,
    pub indices_count: i64,
    pub indices_bytes: i64,
    pub heap_bytes: i64,
    pub mem_bytes: i64,
}

impl RemoteClusterStatsResponse {
    pub fn read(input: &mut StreamIn<'_>) -> Result<RemoteClusterStatsResponse> {
        Ok(RemoteClusterStatsResponse {
            cluster_uuid: input.read_string()?,
            status: HealthStatus::read(input)?,
            versions: input.read_string_collection()?,
            nodes_count: input.read_long()?,
            shards_count: input.read_long()?,
            indices_count: input.read_long()?,
            indices_bytes: input.read_long()?,
            heap_bytes: input.read_long()?,
            mem_bytes: input.read_long()?,
        })
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_string(&self.cluster_uuid);
        self.status.write(out);
        out.write_string_collection(&self.versions);
        for v in [self.nodes_count, self.shards_count, self.indices_count, self.indices_bytes, self.heap_bytes, self.mem_bytes] {
            out.write_long(v);
        }
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn requests_and_responses_read_back() {
        let request = RemoteClusterStatsRequest { parent_task: Some(("abc".to_string(), 42)) };
        let mut out = StreamOut::new();
        request.write(&mut out);
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        assert_eq!(RemoteClusterStatsRequest::read(&mut input).unwrap(), request);
        assert_eq!(input.remaining(), 0);

        let response = RemoteClusterStatsResponse {
            cluster_uuid: "u".to_string(),
            status: HealthStatus::Yellow,
            versions: vec!["9.6.0".to_string()],
            nodes_count: 1,
            shards_count: 3,
            indices_count: 2,
            indices_bytes: 1234,
            heap_bytes: 0,
            mem_bytes: 1 << 34,
        };
        let mut out = StreamOut::new();
        response.write(&mut out);
        let bytes = out.into_bytes();
        // the UUID, the status byte, one version, six longs
        assert_eq!(bytes.len(), 2 + 1 + 1 + 6 + 6 * 8);
        let mut input = StreamIn::new(&bytes);
        assert_eq!(RemoteClusterStatsResponse::read(&mut input).unwrap(), response);
        assert_eq!(input.remaining(), 0);
    }
}
