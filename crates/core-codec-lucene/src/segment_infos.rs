// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/index/SegmentInfos.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

use std::collections::BTreeMap;

use crate::codec_util::{self, ID_LENGTH};
use crate::input::ByteSliceInput;
use crate::{CorruptIndex, LuceneVersion, Result};

pub const VERSION_74: i32 = 9;
pub const VERSION_86: i32 = 10;
pub const VERSION_CURRENT: i32 = VERSION_86;

#[derive(Debug)]
pub struct SegmentInfos {
    pub generation: u64,
    pub id: [u8; ID_LENGTH],
    pub format: i32,
    pub lucene_version: LuceneVersion,
    pub index_created_version_major: i32,
    pub version: i64,
    pub counter: i64,
    pub min_segment_lucene_version: Option<LuceneVersion>,
    pub segments: Vec<SegmentCommitInfo>,
    pub user_data: BTreeMap<String, String>,
}

#[derive(Debug)]
pub struct SegmentCommitInfo {
    pub name: String,
    pub id: [u8; ID_LENGTH],
    pub codec: String,
    pub del_gen: i64,
    pub del_count: i32,
    pub field_infos_gen: i64,
    pub dv_gen: i64,
    pub soft_del_count: i32,
    pub sci_id: Option<[u8; ID_LENGTH]>,
    pub field_infos_files: Vec<String>,
    pub dv_update_files: BTreeMap<i32, Vec<String>>,
}

/// Find the latest segments_N in a directory listing and its generation.
pub fn latest_segments_file(names: &[String]) -> Option<(String, u64)> {
    names
        .iter()
        .filter_map(|n| {
            let gen_str = n.strip_prefix("segments_")?;
            let generation = u64::from_str_radix(gen_str, 36).ok()?;
            Some((n.clone(), generation))
        })
        .max_by_key(|(_, generation)| *generation)
}

/// SegmentInfos.readCommit over a fully loaded segments_N file.
pub fn read_commit(file: &[u8], generation: u64) -> Result<SegmentInfos> {
    codec_util::check_footer(file)?;
    let mut input = ByteSliceInput::new(file);

    let magic = input.read_be_u32()?;
    if magic != codec_util::CODEC_MAGIC {
        return Err(CorruptIndex::msg(0, "not a segments file (bad magic)"));
    }
    let format = codec_util::check_header_no_magic(&mut input, "segments", VERSION_74, VERSION_CURRENT)?;
    let id: [u8; ID_LENGTH] = input.read_bytes(ID_LENGTH)?.try_into().expect("len checked");
    // suffix must equal base36(generation)
    let suffix_len = input.read_u8()? as usize;
    let suffix = std::str::from_utf8(input.read_bytes(suffix_len)?)
        .map_err(|_| CorruptIndex::msg(input.position(), "non-UTF8 suffix"))?
        .to_string();
    let expected_suffix = to_base36(generation);
    if suffix != expected_suffix {
        return Err(CorruptIndex::msg(
            input.position(),
            format!("generation suffix mismatch: '{suffix}' != '{expected_suffix}'"),
        ));
    }

    let lucene_version = LuceneVersion::from_vints(&mut input)?;
    let index_created_version_major = input.read_vint()?;

    let version = input.read_be_i64()?;
    let counter = input.read_vlong()?;
    let num_segments = input.read_be_i32()?;
    if num_segments < 0 {
        return Err(CorruptIndex::msg(input.position(), "negative segment count"));
    }
    let min_segment_lucene_version = if num_segments > 0 {
        Some(LuceneVersion::from_vints(&mut input)?)
    } else {
        None
    };

    let mut segments = Vec::with_capacity(num_segments as usize);
    for _ in 0..num_segments {
        let name = input.read_string()?;
        let seg_id: [u8; ID_LENGTH] = input.read_bytes(ID_LENGTH)?.try_into().expect("len checked");
        let codec = input.read_string()?; // readCodec = readString + SPI lookup
        let del_gen = input.read_be_i64()?;
        let del_count = input.read_be_i32()?;
        let field_infos_gen = input.read_be_i64()?;
        let dv_gen = input.read_be_i64()?;
        let soft_del_count = input.read_be_i32()?;
        let sci_id = match input.read_u8()? {
            1 => Some(input.read_bytes(ID_LENGTH)?.try_into().expect("len checked")),
            0 => None,
            m => {
                return Err(CorruptIndex::msg(
                    input.position(),
                    format!("invalid SegmentCommitInfo ID marker {m}"),
                ))
            }
        };
        let field_infos_files = input.read_set_of_strings()?;
        let num_dv_fields = input.read_be_i32()?;
        let mut dv_update_files = BTreeMap::new();
        for _ in 0..num_dv_fields {
            let field = input.read_be_i32()?;
            dv_update_files.insert(field, input.read_set_of_strings()?);
        }
        segments.push(SegmentCommitInfo {
            name,
            id: seg_id,
            codec,
            del_gen,
            del_count,
            field_infos_gen,
            dv_gen,
            soft_del_count,
            sci_id,
            field_infos_files,
            dv_update_files,
        });
    }

    let user_data = input.read_map_of_strings()?;

    Ok(SegmentInfos {
        generation,
        id,
        format,
        lucene_version,
        index_created_version_major,
        version,
        counter,
        min_segment_lucene_version,
        segments,
        user_data,
    })
}

fn to_base36(mut n: u64) -> String {
    if n == 0 {
        return "0".into();
    }
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    while n > 0 {
        out.push(DIGITS[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).expect("ascii digits")
}
