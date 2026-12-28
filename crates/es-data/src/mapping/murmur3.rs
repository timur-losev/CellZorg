// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   plugins/mapper-murmur3/src/main/java/org/elasticsearch/index/mapper/murmur3/Murmur3FieldMapper.java
//   plugins/mapper-murmur3/src/main/java/org/elasticsearch/plugin/mapper/MapperMurmur3Plugin.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The mapper-murmur3 plugin's `murmur3` field type: each value's text
// hashed (MurmurHash3.hash128 of its UTF-8 bytes, seed 0, the first long)
// into sorted numeric doc values, and a stored long with `store`. The
// field is not searchable; its doc values serve aggregations, sorts and
// scripts as longs. The plugin registers the type only when it is
// installed (crate::environment's pattern: one node per process).

use std::sync::OnceLock;

/// Murmur3FieldMapper.CONTENT_TYPE
pub const MURMUR3: &str = "murmur3";

/// Murmur3FieldMapper.Builder's parameters: store and meta
pub(crate) const PARAMS: &[&str] = &["store", "meta"];

static INSTALLED: OnceLock<()> = OnceLock::new();

/// MapperMurmur3Plugin.getMappers: the node's plugins include
/// mapper-murmur3.
pub fn install() {
    let _ = INSTALLED.set(());
}

/// Whether this node registers the `murmur3` field type.
pub fn installed() -> bool {
    INSTALLED.get().is_some()
}

/// Murmur3FieldMapper.parseCreateField's hash of a value's text:
/// MurmurHash3.hash128(new BytesRef(value), seed 0).h1
pub fn hash(text: &str) -> i64 {
    crate::time_series::murmur3_x64_128(text.as_bytes(), 0).0 as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes() {
        // the plugin's suite: "foo" and "a quick brown fox"
        assert_eq!(hash("foo"), -2129773440516405919);
        assert_eq!(hash("a quick brown fox"), -3758089825743606896);
    }
}
