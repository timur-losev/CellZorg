// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/CodecUtil.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

use crate::input::ByteSliceInput;
use crate::{CorruptIndex, Result};

pub const CODEC_MAGIC: u32 = 0x3fd7_6c17;
pub const FOOTER_MAGIC: u32 = !CODEC_MAGIC; // 0xc028_93e8
pub const ID_LENGTH: usize = 16;
pub const FOOTER_LENGTH: usize = 16; // BE magic + BE 0 + BE i64 CRC32

/// CodecUtil.checkHeader: BE magic, codec string, BE version in [min, max].
pub fn check_header(
    input: &mut ByteSliceInput,
    codec: &str,
    min_version: i32,
    max_version: i32,
) -> Result<i32> {
    let _quiet = crate::input::observe::Quiet::new();
    let magic = input.read_be_u32()?;
    if magic != CODEC_MAGIC {
        return Err(CorruptIndex::msg(
            input.position(),
            format!("codec header mismatch: magic {magic:#x} != {CODEC_MAGIC:#x}"),
        ));
    }
    check_header_no_magic(input, codec, min_version, max_version)
}

pub fn check_header_no_magic(
    input: &mut ByteSliceInput,
    codec: &str,
    min_version: i32,
    max_version: i32,
) -> Result<i32> {
    let _quiet = crate::input::observe::Quiet::new();
    let actual_codec = input.read_string()?;
    if actual_codec != codec {
        return Err(CorruptIndex::msg(
            input.position(),
            format!("codec mismatch: expected '{codec}', got '{actual_codec}'"),
        ));
    }
    let version = input.read_be_i32()?;
    if version < min_version || version > max_version {
        return Err(CorruptIndex::msg(
            input.position(),
            format!("unsupported '{codec}' version {version} (supported {min_version}..={max_version})"),
        ));
    }
    Ok(version)
}

/// CodecUtil.checkIndexHeader: header + 16-byte object id + suffix.
pub fn check_index_header(
    input: &mut ByteSliceInput,
    codec: &str,
    min_version: i32,
    max_version: i32,
    expected_id: Option<&[u8; ID_LENGTH]>,
    expected_suffix: &str,
) -> Result<i32> {
    let _quiet = crate::input::observe::Quiet::new();
    let version = check_header(input, codec, min_version, max_version)?;
    let id: [u8; ID_LENGTH] = input.read_bytes(ID_LENGTH)?.try_into().expect("len checked");
    if let Some(expected) = expected_id {
        if &id != expected {
            return Err(CorruptIndex::msg(
                input.position(),
                format!(
                    "index header id mismatch: expected {} got {}",
                    hex(expected),
                    hex(&id)
                ),
            ));
        }
    }
    let suffix_len = input.read_u8()? as usize;
    let suffix_bytes = input.read_bytes(suffix_len)?;
    let suffix = std::str::from_utf8(suffix_bytes)
        .map_err(|_| CorruptIndex::msg(input.position(), "non-UTF8 header suffix"))?;
    if suffix != expected_suffix {
        return Err(CorruptIndex::msg(
            input.position(),
            format!("index header suffix mismatch: expected '{expected_suffix}', got '{suffix}'"),
        ));
    }
    Ok(version)
}

/// The object id of an index header (CodecUtil.verifyAndCopyIndexHeader
/// reads it without knowing the codec): magic, codec name, version, id.
pub fn read_index_header_id(file: &[u8]) -> Result<[u8; ID_LENGTH]> {
    let _quiet = crate::input::observe::Quiet::new();
    let mut input = ByteSliceInput::new(file);
    let magic = input.read_be_i32()? as u32;
    if magic != CODEC_MAGIC {
        return Err(CorruptIndex::msg(0, format!("codec header mismatch: magic {magic:#x}")));
    }
    let name_len = input.read_u8()? as usize;
    input.read_bytes(name_len)?;
    input.read_be_i32()?; // version
    Ok(input.read_bytes(ID_LENGTH)?.try_into().expect("len checked"))
}

/// CodecUtil footer: BE FOOTER_MAGIC, BE 0 (algorithm id), BE i64 CRC32 of
/// file[0 .. len-8]. Validates against the whole file buffer.
pub fn check_footer(file: &[u8]) -> Result<u32> {
    let _quiet = crate::input::observe::Quiet::new();
    if file.len() < FOOTER_LENGTH {
        return Err(CorruptIndex::msg(0, "file too small for codec footer"));
    }
    let foot = &file[file.len() - FOOTER_LENGTH..];
    let mut fin = ByteSliceInput::new(foot);
    let magic = fin.read_be_u32()?;
    if magic != FOOTER_MAGIC {
        return Err(CorruptIndex::msg(
            file.len() - FOOTER_LENGTH,
            format!("codec footer mismatch: magic {magic:#x} != {FOOTER_MAGIC:#x}"),
        ));
    }
    let algorithm = fin.read_be_i32()?;
    if algorithm != 0 {
        return Err(CorruptIndex::msg(
            file.len() - 12,
            format!("unknown footer checksum algorithm {algorithm}"),
        ));
    }
    let stored = fin.read_be_i64()?;
    let actual = crc32fast::hash(&file[..file.len() - 8]) as i64;
    if stored != actual {
        return Err(CorruptIndex::msg(
            file.len() - 8,
            format!("checksum failed: stored {stored:#x}, computed {actual:#x}"),
        ));
    }
    Ok(actual as u32)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
