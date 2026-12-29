// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/admin/indices/settings/put/TransportUpdateSettingsAction.java
//     (TYPE)
//   action/admin/indices/settings/put/UpdateSettingsRequest.java
//     (StreamInput constructor, writeTo)
//   common/settings/Settings.java (readSettingsFromStream, writeTo)
//
// The update settings request a node forwards to the elected master; the
// response is an AcknowledgedResponse.

use std::collections::BTreeMap;

use es_codec::index_metadata::SettingValue;
use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};
use es_index::rollover::TimeValue;

use crate::index_metadata::{read_settings_with_nulls, write_settings_with_nulls};
use crate::master_node::MasterNodeHeader;
use crate::search::IndicesOptions;
use crate::template_metadata::{read_time_value, write_time_value};
use crate::version::TransportVersion;

/// TransportUpdateSettingsAction.TYPE
pub const ACTION_NAME: &str = "indices:admin/settings/update";

#[derive(Debug, Clone, PartialEq)]
pub struct UpdateSettingsRequest {
    pub header: MasterNodeHeader,
    pub ack_timeout: TimeValue,
    pub indices: Vec<String>,
    pub indices_options: IndicesOptions,
    /// None: the setting is reset
    pub settings: BTreeMap<String, Option<SettingValue>>,
    pub preserve_existing: bool,
    pub origin: String,
    pub reopen: bool,
}

impl UpdateSettingsRequest {
    pub fn read(body: &[u8], version: TransportVersion) -> Result<UpdateSettingsRequest> {
        let mut input = StreamIn::new(body);
        let input = &mut input;
        let header = MasterNodeHeader::read(input)?;
        let ack_timeout = read_time_value(input)?;
        let indices = input.read_string_collection()?;
        let indices_options = IndicesOptions::read(input, version).map_err(|e| StreamError(e.to_string()))?;
        let settings = read_settings_with_nulls(input)?;
        let preserve_existing = input.read_bool()?;
        let origin = input.read_string()?;
        let reopen = input.read_bool()?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the update settings request has {} bytes left after its end", input.remaining())));
        }
        Ok(UpdateSettingsRequest { header, ack_timeout, indices, indices_options, settings, preserve_existing, origin, reopen })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.header.write(out);
        write_time_value(&self.ack_timeout, out);
        out.write_string_collection(&self.indices);
        self.indices_options.write(out, version);
        write_settings_with_nulls(&self.settings, out);
        out.write_bool(self.preserve_existing);
        out.write_string(&self.origin);
        out.write_bool(self.reopen);
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn an_update_settings_request_reads_back() {
        let mut settings = BTreeMap::new();
        settings.insert("index.number_of_replicas".to_string(), Some(SettingValue::Str("0".into())));
        settings.insert("index.refresh_interval".to_string(), None);
        let request = UpdateSettingsRequest {
            header: MasterNodeHeader { master_node_timeout: TimeValue { duration: 30, nanos_per_unit: 1_000_000_000 }, master_term: 0 },
            ack_timeout: TimeValue { duration: 30, nanos_per_unit: 1_000_000_000 },
            indices: vec!["a".into(), "b".into()],
            indices_options: IndicesOptions {
                ignore_unavailable: false,
                allow_no_indices: false,
                match_open: true,
                match_closed: true,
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
            settings,
            preserve_existing: true,
            origin: String::new(),
            reopen: false,
        };
        let version = TransportVersion::current();
        let mut out = StreamOut::new();
        request.write(&mut out, version);
        let bytes = out.into_bytes();
        assert_eq!(UpdateSettingsRequest::read(&bytes, version).unwrap(), request);
    }
}
