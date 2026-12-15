// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90CompoundReader.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// .cfe lists virtual files as (suffix-id, offset, length) into the .cfs blob.

use std::collections::BTreeMap;

use crate::codec_util::{self, ID_LENGTH};
use crate::input::ByteSliceInput;
use crate::Result;

pub const ENTRY_CODEC: &str = "Lucene90CompoundEntries";
pub const VERSION_START: i32 = 0;
pub const VERSION_CURRENT: i32 = 0;

#[derive(Debug, Clone, Copy)]
pub struct FileEntry {
    pub offset: u64,
    pub length: u64,
}

/// Parse a .cfe file. Keys are the file-name part after the segment name,
/// e.g. ".fnm" (Lucene stores IndexFileNames.stripSegmentName(name)).
pub fn read_entries(cfe: &[u8], segment_id: &[u8; ID_LENGTH]) -> Result<BTreeMap<String, FileEntry>> {
    codec_util::check_footer(cfe)?;
    let mut input = ByteSliceInput::new(cfe);
    codec_util::check_index_header(
        &mut input,
        ENTRY_CODEC,
        VERSION_START,
        VERSION_CURRENT,
        Some(segment_id),
        "",
    )?;
    let num = input.read_vint()?;
    let mut map = BTreeMap::new();
    for _ in 0..num {
        let id = input.read_string()?;
        let offset = input.read_le_i64()? as u64;
        let length = input.read_le_i64()? as u64;
        map.insert(id, FileEntry { offset, length });
    }
    Ok(map)
}
