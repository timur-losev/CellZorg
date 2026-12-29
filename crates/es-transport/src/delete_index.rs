// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/admin/indices/delete/TransportDeleteIndexAction.java (TYPE)
//   action/admin/indices/delete/DeleteIndexRequest.java (StreamInput
//     constructor, writeTo)
//
// The delete index request a node forwards to the elected master; the
// response is an AcknowledgedResponse.

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};
use es_index::rollover::TimeValue;

use crate::master_node::MasterNodeHeader;
use crate::search::IndicesOptions;
use crate::template_metadata::{read_time_value, write_time_value};
use crate::version::TransportVersion;

/// TransportDeleteIndexAction.TYPE
pub const ACTION_NAME: &str = "indices:admin/delete";

#[derive(Debug, Clone, PartialEq)]
pub struct DeleteIndexRequest {
    pub header: MasterNodeHeader,
    pub ack_timeout: TimeValue,
    pub indices: Vec<String>,
    pub indices_options: IndicesOptions,
}

impl DeleteIndexRequest {
    pub fn read(body: &[u8], version: TransportVersion) -> Result<DeleteIndexRequest> {
        let mut input = StreamIn::new(body);
        let input = &mut input;
        let header = MasterNodeHeader::read(input)?;
        let ack_timeout = read_time_value(input)?;
        let indices = input.read_string_collection()?;
        let indices_options = IndicesOptions::read(input, version).map_err(|e| StreamError(e.to_string()))?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the delete index request has {} bytes left after its end", input.remaining())));
        }
        Ok(DeleteIndexRequest { header, ack_timeout, indices, indices_options })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.header.write(out);
        write_time_value(&self.ack_timeout, out);
        out.write_string_collection(&self.indices);
        self.indices_options.write(out, version);
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn a_delete_index_request_reads_back() {
        let request = DeleteIndexRequest {
            header: MasterNodeHeader { master_node_timeout: TimeValue { duration: 30, nanos_per_unit: 1_000_000_000 }, master_term: 3 },
            ack_timeout: TimeValue { duration: 10, nanos_per_unit: 1_000_000_000 },
            indices: vec!["a".into(), "b*".into()],
            indices_options: IndicesOptions {
                ignore_unavailable: false,
                allow_no_indices: true,
                match_open: true,
                match_closed: true,
                include_hidden: false,
                allow_alias_to_multiple_indices: false,
                allow_closed_indices: true,
                allow_selectors: false,
                include_failure_indices: false,
                ignore_throttled: false,
                ignore_aliases: true,
                resolve_views: false,
                resolve_datasets: false,
                resolve_cross_project: false,
            },
        };
        let version = TransportVersion::current();
        let mut out = StreamOut::new();
        request.write(&mut out, version);
        let bytes = out.into_bytes();
        assert_eq!(DeleteIndexRequest::read(&bytes, version).unwrap(), request);
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(DeleteIndexRequest::read(&longer, version).is_err());
    }
}
