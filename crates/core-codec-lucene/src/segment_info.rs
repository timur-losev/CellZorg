// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene99/Lucene99SegmentInfoFormat.java
//   lucene/core/src/java/org/apache/lucene/index/SegmentInfo.java (setFiles, namedForThisSegment)
//   lucene/core/src/java/org/apache/lucene/index/IndexFileNames.java (stripSegmentName, indexOfSegmentName)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// .si file. Codec name on disk is "Lucene90SegmentInfo" (unchanged since 9.0);
// body ints are little-endian (Lucene 9+ DataInput).

use std::collections::BTreeMap;

use crate::codec_util::{self, ID_LENGTH};
use crate::input::ByteSliceInput;
use crate::{CorruptIndex, LuceneVersion, Result};

pub const CODEC_NAME: &str = "Lucene90SegmentInfo";
pub const VERSION_START: i32 = 0;
pub const VERSION_CURRENT: i32 = 0;

#[derive(Debug)]
pub struct SegmentInfo {
    pub version: LuceneVersion,
    pub min_version: Option<LuceneVersion>,
    pub max_doc: i32,
    pub is_compound_file: bool,
    pub has_blocks: bool,
    pub diagnostics: BTreeMap<String, String>,
    pub files: Vec<String>,
    pub attributes: BTreeMap<String, String>,
    pub num_sort_fields: i32,
    /// the segment's index sort (empty: none)
    pub index_sort: Vec<crate::index_sort::SortField>,
}

/// Lucene99SegmentInfoFormat.read over a fully loaded .si file.
/// IndexFileNames.stripSegmentName: the file name from the '_' after its
/// segment name (else from its first '.') on
pub fn strip_segment_name(file: &str) -> &str {
    let idx = file.get(1..).and_then(|rest| rest.find('_')).map(|i| i + 1).or_else(|| file.find('.'));
    match idx {
        Some(i) => &file[i..],
        None => file,
    }
}

/// SegmentInfo.namedForThisSegment: a file of another segment renamed for
/// segment `name`
pub fn named_for_this_segment(name: &str, file: &str) -> String {
    format!("{name}{}", strip_segment_name(file))
}

/// The .si of segment `name`. Its file set is renamed for the segment
/// (SegmentInfo.setFiles): a segment copied under a new name by
/// IndexWriter.addIndexes(Directory...) keeps the .si it had, listing the
/// files by the old name.
pub fn read(file: &[u8], segment_id: &[u8; ID_LENGTH], name: &str) -> Result<SegmentInfo> {
    let mut si = read_as_written(file, segment_id)?;
    si.files = si.files.iter().map(|f| named_for_this_segment(name, f)).collect();
    Ok(si)
}

/// The .si as written: its file set under the names it holds
pub fn read_as_written(file: &[u8], segment_id: &[u8; ID_LENGTH]) -> Result<SegmentInfo> {
    codec_util::check_footer(file)?;
    let mut input = ByteSliceInput::new(file);
    codec_util::check_index_header(
        &mut input,
        CODEC_NAME,
        VERSION_START,
        VERSION_CURRENT,
        Some(segment_id),
        "",
    )?;

    let version = LuceneVersion {
        major: input.read_le_i32()?,
        minor: input.read_le_i32()?,
        bugfix: input.read_le_i32()?,
    };
    let min_version = match input.read_u8()? {
        0 => None,
        1 => Some(LuceneVersion {
            major: input.read_le_i32()?,
            minor: input.read_le_i32()?,
            bugfix: input.read_le_i32()?,
        }),
        b => return Err(CorruptIndex::msg(input.position(), format!("illegal bool {b}"))),
    };
    let max_doc = input.read_le_i32()?;
    if max_doc < 0 {
        return Err(CorruptIndex::msg(input.position(), "negative docCount"));
    }
    let is_compound_file = input.read_u8()? == 1;
    let has_blocks = input.read_u8()? == 1;
    let diagnostics = input.read_map_of_strings()?;
    let files = input.read_set_of_strings()?;
    let attributes = input.read_map_of_strings()?;
    let num_sort_fields = input.read_vint()?;
    if num_sort_fields < 0 {
        return Err(CorruptIndex::msg(input.position(), "invalid index sort field count"));
    }
    let mut index_sort = Vec::with_capacity(num_sort_fields as usize);
    for _ in 0..num_sort_fields {
        index_sort.push(crate::index_sort::SortField::read(&mut input)?);
    }

    Ok(SegmentInfo {
        version,
        min_version,
        max_doc,
        is_compound_file,
        has_blocks,
        diagnostics,
        files,
        attributes,
        num_sort_fields,
        index_sort,
    })
}
