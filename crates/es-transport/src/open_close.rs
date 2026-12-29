// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/admin/indices/open/OpenIndexAction.java (NAME)
//   action/admin/indices/open/OpenIndexRequest.java (StreamInput
//     constructor, writeTo)
//   action/admin/indices/open/OpenIndexResponse.java (writeTo)
//   action/admin/indices/close/TransportCloseIndexAction.java (NAME)
//   action/admin/indices/close/CloseIndexRequest.java (StreamInput
//     constructor, writeTo)
//   action/admin/indices/close/CloseIndexResponse.java (writeTo of the
//     response and its IndexResult)
//   action/support/ActiveShardCount.java (readFrom, writeTo)
//
// The open and close index requests a node forwards to the elected
// master: both carry the same fields.

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};
use es_index::rollover::TimeValue;

use crate::master_node::{write_acknowledged, MasterNodeHeader};
use crate::search::IndicesOptions;
use crate::template_metadata::{read_time_value, write_time_value};
use crate::version::TransportVersion;

/// OpenIndexAction.NAME
pub const OPEN_ACTION_NAME: &str = "indices:admin/open";
/// TransportCloseIndexAction.NAME
pub const CLOSE_ACTION_NAME: &str = "indices:admin/close";

/// OpenIndexRequest or CloseIndexRequest
#[derive(Debug, Clone, PartialEq)]
pub struct OpenCloseRequest {
    pub header: MasterNodeHeader,
    pub ack_timeout: TimeValue,
    pub indices: Vec<String>,
    pub indices_options: IndicesOptions,
    /// ActiveShardCount: -2 the default, -1 all, else the count
    pub wait_for_active_shards: i32,
}

impl OpenCloseRequest {
    pub fn read(body: &[u8], version: TransportVersion) -> Result<OpenCloseRequest> {
        let mut input = StreamIn::new(body);
        let input = &mut input;
        let header = MasterNodeHeader::read(input)?;
        let ack_timeout = read_time_value(input)?;
        let indices = input.read_string_collection()?;
        let indices_options = IndicesOptions::read(input, version).map_err(|e| StreamError(e.to_string()))?;
        let wait_for_active_shards = input.read_int()?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the open or close index request has {} bytes left after its end", input.remaining())));
        }
        Ok(OpenCloseRequest { header, ack_timeout, indices, indices_options, wait_for_active_shards })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.header.write(out);
        write_time_value(&self.ack_timeout, out);
        out.write_string_collection(&self.indices);
        self.indices_options.write(out, version);
        out.write_int(self.wait_for_active_shards);
    }
}

/// OpenIndexResponse.writeTo
pub fn write_open_response(out: &mut StreamOut, acknowledged: bool, shards_acknowledged: bool) {
    write_acknowledged(out, acknowledged, Some(shards_acknowledged));
}

/// CloseIndexResponse.writeTo, every index closed: each IndexResult its
/// Index (name, uuid), no exception and no shard results
pub fn write_close_response(out: &mut StreamOut, acknowledged: bool, shards_acknowledged: bool, closed: &[(String, String)]) {
    write_acknowledged(out, acknowledged, Some(shards_acknowledged));
    out.write_vint(closed.len() as i32);
    for (name, uuid) in closed {
        out.write_string(name);
        out.write_string(uuid);
        // writeException(null)
        out.write_bool(false);
        // writeOptionalArray(null)
        out.write_bool(false);
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn an_open_or_close_request_reads_back() {
        let request = OpenCloseRequest {
            header: MasterNodeHeader { master_node_timeout: TimeValue { duration: 30, nanos_per_unit: 1_000_000_000 }, master_term: 0 },
            ack_timeout: TimeValue { duration: 30, nanos_per_unit: 1_000_000_000 },
            indices: vec!["a".into()],
            indices_options: IndicesOptions {
                ignore_unavailable: false,
                allow_no_indices: true,
                match_open: true,
                match_closed: false,
                include_hidden: false,
                allow_alias_to_multiple_indices: true,
                allow_closed_indices: true,
                allow_selectors: true,
                include_failure_indices: false,
                ignore_throttled: false,
                ignore_aliases: false,
                resolve_views: false,
                resolve_datasets: false,
                resolve_cross_project: false,
            },
            wait_for_active_shards: -2,
        };
        let version = TransportVersion::current();
        let mut out = StreamOut::new();
        request.write(&mut out, version);
        let bytes = out.into_bytes();
        assert_eq!(OpenCloseRequest::read(&bytes, version).unwrap(), request);
    }
}
