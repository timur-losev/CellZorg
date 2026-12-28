// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   plugins/mapper-size/src/main/java/org/elasticsearch/index/mapper/size/SizeFieldMapper.java
//   plugins/mapper-size/src/main/java/org/elasticsearch/plugin/mapper/MapperSizePlugin.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The mapper-size plugin's `_size` metadata field: with `enabled: true`
// every document indexes the length of its source as given (an integer
// field with points, doc values and a stored value). The plugin registers
// the mapper only when it is installed: the node installs it at start
// (crate::environment's pattern: one node per process).

use std::sync::OnceLock;

use serde_json::{Map, Value};

use super::MappingError;

/// SizeFieldMapper.NAME
pub const NAME: &str = "_size";

static INSTALLED: OnceLock<()> = OnceLock::new();

/// MapperSizePlugin.getMetadataMappers: the node's plugins include
/// mapper-size.
pub fn install() {
    let _ = INSTALLED.set(());
}

/// Whether this node registers the `_size` metadata mapper.
pub fn installed() -> bool {
    INSTALLED.get().is_some()
}

/// SizeFieldMapper.Builder through MetadataFieldMapper.Builder
/// .parseMetadataField: its one parameter, `enabled`
/// (MetadataFieldMapper.updateableBoolParam, default false).
/// None: not given (the default, an implicit false).
pub(crate) fn parse_params(params: &Map<String, Value>) -> Result<Option<bool>, MappingError> {
    let mut enabled = None;
    for (name, v) in params {
        match name.as_str() {
            "enabled" => enabled = Some(super::metadata_bool(v)?),
            _ => return Err(super::unknown_metadata_param(name, NAME)),
        }
    }
    Ok(enabled)
}
