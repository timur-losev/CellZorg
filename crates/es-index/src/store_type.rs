// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/IndexModule.java
//     (INDEX_STORE_TYPE_SETTING, Type, isBuiltinType, getDirectoryFactory)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataCreateIndexService.java
//     (validateStoreTypeSetting)
//   plugins/store-smb/src/main/java/org/elasticsearch/plugin/store/smb/SMBStorePlugin.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port

//! The index's store type (`index.store.type`): which directory factory
//! opens its shards. The built-in types and those of installed plugins
//! (IndexStorePlugin.getDirectoryFactories) are accepted; any other fails
//! when the index service is built.
//!
//! JVM artifact: the factories differ only in how Lucene's Java
//! directories read and write the same files (memory maps, NIO channels,
//! and store-smb's 8 KiB write chunks, which keep FileOutputStream from
//! allocating a native buffer). The files on disk are identical; this
//! node opens every store type with its one directory.

use std::sync::RwLock;

use crate::errors::EsException;

/// IndexModule.INDEX_STORE_TYPE_SETTING: Setting.simpleString, IndexScope
/// (neither dynamic nor final)
pub const INDEX_STORE_TYPE: &str = "index.store.type";

/// IndexModule.Type's settings keys: hybridfs, niofs, mmapfs, simplefs, fs
const BUILTIN_TYPES: [&str; 5] = ["hybridfs", "niofs", "mmapfs", "simplefs", "fs"];

/// The searchable snapshots store type, which only the x-pack plugin
/// registers (DIVERGENCES D-0132).
const SNAPSHOT_TYPE: &str = "snapshot";

/// The directory factories of installed plugins, by store type
static PLUGIN_TYPES: RwLock<Vec<&'static str>> = RwLock::new(Vec::new());

/// SMBStorePlugin.getDirectoryFactories: SmbMmapFsDirectoryFactory, and
/// SmbNIOFSDirectoryFactory under two names
pub const SMB_TYPES: [&str; 3] = ["smb_mmap_fs", "smb_simple_fs", "smb_nio_fs"];

/// An installed plugin's store types (PluginsService's
/// IndexStorePlugin.getDirectoryFactories, collected by the IndicesService)
pub fn register_plugin_types(types: &[&'static str]) {
    let mut registered = PLUGIN_TYPES.write().expect("not poisoned");
    for t in types {
        if !registered.contains(t) {
            registered.push(t);
        }
    }
}

/// The store-smb plugin's install: its three store types
pub fn install_smb() {
    register_plugin_types(&SMB_TYPES);
}

/// IndexModule.isBuiltinType
fn is_builtin_type(store_type: &str) -> bool {
    BUILTIN_TYPES.contains(&store_type)
}

/// MetadataCreateIndexService.validateStoreTypeSetting: a deprecation
/// warning for simplefs (Type.SIMPLEFS.match: the exact key)
pub fn validate_store_type_setting(store_type: Option<&str>) {
    if store_type == Some("simplefs") {
        es_data::header_warning::add_warning(
            "[simplefs] is deprecated and will be removed in 8.0. Use [niofs] or other file systems instead. \
             Elasticsearch 7.15 or later uses [niofs] for the [simplefs] store type as it offers superior \
             or equivalent performance to [simplefs].",
        );
    }
}

/// IndexModule.getDirectoryFactory, as IndexModule.newIndexService calls
/// it first: an empty type or a built-in one takes the default factory
/// (node.store.allow_mmap, which could refuse mmapfs and hybridfs, is not
/// a setting this node takes, so mmap is always allowed), an installed
/// plugin's type its factory, any other fails.
pub fn check_directory_factory(store_type: Option<&str>) -> Result<(), EsException> {
    let store_type = store_type.unwrap_or("");
    if store_type.is_empty() || is_builtin_type(store_type) {
        return Ok(());
    }
    if PLUGIN_TYPES.read().expect("not poisoned").contains(&store_type) {
        return Ok(());
    }
    if store_type == SNAPSHOT_TYPE {
        return Err(EsException::not_supported(format!("index setting [{INDEX_STORE_TYPE}] set to [{SNAPSHOT_TYPE}] is not supported yet")));
    }
    Err(EsException::illegal_argument(format!("Unknown store type [{store_type}]")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factories() {
        assert!(check_directory_factory(None).is_ok());
        for t in ["", "fs", "niofs", "mmapfs", "simplefs", "hybridfs"] {
            assert!(check_directory_factory(Some(t)).is_ok(), "{t}");
        }
        let e = check_directory_factory(Some("FS")).unwrap_err();
        assert_eq!(e.reason, "Unknown store type [FS]");
        assert!(check_directory_factory(Some("snapshot")).is_err());
        assert!(check_directory_factory(Some("smb_nio_fs")).is_err());
        install_smb();
        for t in SMB_TYPES {
            assert!(check_directory_factory(Some(t)).is_ok(), "{t}");
        }
    }
}
