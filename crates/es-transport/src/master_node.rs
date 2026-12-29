// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   transport/TransportRequest.java (the parent task)
//   action/support/master/MasterNodeRequest.java (StreamInput constructor,
//     writeTo: the master node timeout and term)
//   action/support/master/AcknowledgedRequest.java (the ack timeout)
//   action/support/master/AcknowledgedResponse.java,
//     ShardsAcknowledgedResponse.java (writeTo)
//
// What every request to the elected master starts with, and the
// acknowledged responses.

use es_codec::stream::{Result, StreamIn, StreamOut};
use es_index::rollover::TimeValue;

use crate::template_metadata::{read_time_value, write_time_value};

/// MasterNodeRequest's fields (after the parent task)
#[derive(Debug, Clone, PartialEq)]
pub struct MasterNodeHeader {
    pub master_node_timeout: TimeValue,
    pub master_term: i64,
}

impl MasterNodeHeader {
    /// TransportRequest(StreamInput), then MasterNodeRequest(StreamInput)
    pub fn read(input: &mut StreamIn<'_>) -> Result<MasterNodeHeader> {
        if !input.read_string()?.is_empty() {
            input.read_long()?;
        }
        Ok(MasterNodeHeader { master_node_timeout: read_time_value(input)?, master_term: input.read_vlong()? })
    }

    /// TransportRequest.writeTo (no parent task), MasterNodeRequest.writeTo
    pub fn write(&self, out: &mut StreamOut) {
        out.write_string("");
        write_time_value(&self.master_node_timeout, out);
        out.write_vlong(self.master_term);
    }
}

/// AcknowledgedResponse.writeTo, with ShardsAcknowledgedResponse's flag
/// when it has one
pub fn write_acknowledged(out: &mut StreamOut, acknowledged: bool, shards_acknowledged: Option<bool>) {
    out.write_bool(acknowledged);
    if let Some(shards) = shards_acknowledged {
        out.write_bool(shards);
    }
}
