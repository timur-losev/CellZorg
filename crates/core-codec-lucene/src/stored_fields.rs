// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/compressing/
//   (Lucene90CompressingStoredFieldsReader/Writer, StoredFieldsInts)
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/LZ4WithPresetDictCompressionMode.java
//   lucene/core/src/java/org/apache/lucene/util/compress/LZ4.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Stored fields, Lucene90 compressing format (ES mode LUCENE / BEST_SPEED):
// .fdm meta, .fdx random-access index (headers validated only; sequential
// reading walks .fdt chunks directly), .fdt chunks of up to 1024 docs
// compressed with LZ4-with-preset-dict (the "dict" is the first dictLength
// bytes of the chunk itself; every block decompresses against it).
// ES Zstd814 modes (ZSTD_*) are a later increment and fail explicitly.

use crate::codec_util::{self, ID_LENGTH};
use crate::input::ByteSliceInput;
use crate::{CorruptIndex, Result};

pub const FORMAT_FAST: &str = "Lucene90StoredFieldsFastData"; // BEST_SPEED .fdt
pub const FORMAT_HIGH: &str = "Lucene90StoredFieldsHighData"; // BEST_COMPRESSION .fdt
pub const INDEX_CODEC_NAME: &str = "Lucene90FieldsIndex";
pub const VERSION_START: i32 = 1;
pub const VERSION_CURRENT: i32 = 1;
pub const META_VERSION_START: i32 = 0;

const TYPE_MASK: u64 = 0x07; // TYPE_BITS = 3
const SECOND: i64 = 1000;
const HOUR: i64 = 60 * 60 * SECOND;
const DAY: i64 = 24 * HOUR;
const SECOND_ENCODING: u8 = 0x40;
const HOUR_ENCODING: u8 = 0x80;
const DAY_ENCODING: u8 = 0xC0;

#[derive(Debug, Clone, PartialEq)]
pub enum StoredValue {
    Str(String),
    Binary(Vec<u8>),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
}

#[derive(Debug)]
pub struct StoredField {
    pub field_number: i32,
    pub value: StoredValue,
}

/// Parse the .fdm header and return chunkSize. The DirectMonotonic blocks that
/// follow serve random access via .fdx only; CRC of the whole file is checked.
pub fn read_meta(fdm: &[u8], seg_id: &[u8; ID_LENGTH]) -> Result<u32> {
    codec_util::check_footer(fdm)?;
    let mut input = ByteSliceInput::new(fdm);
    codec_util::check_index_header(
        &mut input,
        &format!("{INDEX_CODEC_NAME}Meta"),
        META_VERSION_START,
        VERSION_CURRENT,
        Some(seg_id),
        "",
    )?;
    let chunk_size = input.read_vint()?;
    if chunk_size <= 0 {
        return Err(CorruptIndex::msg(input.position(), "invalid chunkSize"));
    }
    Ok(chunk_size as u32)
}

/// Validate the .fdx header + CRC (contents are random-access-only data).
pub fn check_index_file(fdx: &[u8], seg_id: &[u8; ID_LENGTH]) -> Result<()> {
    codec_util::check_footer(fdx)?;
    let mut input = ByteSliceInput::new(fdx);
    codec_util::check_index_header(
        &mut input,
        &format!("{INDEX_CODEC_NAME}Idx"),
        META_VERSION_START,
        VERSION_CURRENT,
        Some(seg_id),
        "",
    )?;
    Ok(())
}

/// Read ALL documents of a segment by walking .fdt chunks sequentially.
/// Returns one Vec<StoredField> per docID in [0, max_doc).
pub fn read_all_documents(
    fdt: &[u8],
    seg_id: &[u8; ID_LENGTH],
    chunk_size: u32,
    max_doc: i32,
) -> Result<Vec<Vec<StoredField>>> {
    codec_util::check_footer(fdt)?;
    let mut input = ByteSliceInput::new(fdt);
    // ES mode LUCENE/BEST_SPEED writes FORMAT_FAST; accept HIGH as well.
    let save = input.position();
    if codec_util::check_index_header(
        &mut input,
        FORMAT_FAST,
        VERSION_START,
        VERSION_CURRENT,
        Some(seg_id),
        "",
    )
    .is_err()
    {
        input.seek(save)?;
        codec_util::check_index_header(
            &mut input,
            FORMAT_HIGH,
            VERSION_START,
            VERSION_CURRENT,
            Some(seg_id),
            "",
        )?;
        return Err(CorruptIndex::msg(
            0,
            "BEST_COMPRESSION (deflate) stored fields not implemented yet",
        ));
    }

    let mut docs: Vec<Vec<StoredField>> = Vec::with_capacity(max_doc.max(0) as usize);
    while (docs.len() as i32) < max_doc {
        let doc_base = input.read_vint()?;
        if doc_base != docs.len() as i32 {
            return Err(CorruptIndex::msg(
                input.position(),
                format!("chunk docBase {doc_base} != expected {}", docs.len()),
            ));
        }
        let token = input.read_vint()?;
        let chunk_docs = (token as u32 >> 2) as usize;
        let sliced = token & 1 != 0;

        let (num_stored_fields, lengths) = if chunk_docs == 1 {
            (vec![input.read_vint()? as u64], vec![input.read_vint()? as u64])
        } else {
            (
                read_stored_ints(&mut input, chunk_docs)?,
                read_stored_ints(&mut input, chunk_docs)?,
            )
        };
        let mut offsets = Vec::with_capacity(chunk_docs + 1);
        offsets.push(0u64);
        for l in &lengths {
            offsets.push(offsets.last().expect("non-empty") + l);
        }
        let total_length = *offsets.last().expect("non-empty") as usize;

        // Decompress the whole chunk (merging path): sliced chunks decompress
        // in chunkSize units, each its own LZ4-with-dict container.
        let mut bytes = Vec::with_capacity(total_length);
        if sliced {
            let mut decompressed = 0usize;
            while decompressed < total_length {
                let to_decompress = (total_length - decompressed).min(chunk_size as usize);
                lz4_with_preset_dict_decompress(&mut input, to_decompress, &mut bytes)?;
                decompressed += to_decompress;
            }
        } else if total_length > 0 {
            lz4_with_preset_dict_decompress(&mut input, total_length, &mut bytes)?;
        }
        if bytes.len() != total_length {
            return Err(CorruptIndex::msg(
                input.position(),
                format!("chunk decompressed to {} bytes, expected {total_length}", bytes.len()),
            ));
        }

        for i in 0..chunk_docs {
            let slice = &bytes[offsets[i] as usize..offsets[i + 1] as usize];
            let mut din = ByteSliceInput::new(slice);
            let mut fields = Vec::with_capacity(num_stored_fields[i] as usize);
            for _ in 0..num_stored_fields[i] {
                fields.push(read_field(&mut din)?);
            }
            docs.push(fields);
        }
    }
    Ok(docs)
}

/// StoredFieldsInts.readInts: bpv byte 0 (all equal vint) / 8 / 16 / 32, with
/// 128-value blocks stored as interleaved LE longs, remainder as plain values.
fn read_stored_ints(input: &mut ByteSliceInput, count: usize) -> Result<Vec<u64>> {
    let bpv = input.read_u8()?;
    let mut values = vec![0u64; count];
    match bpv {
        0 => {
            let v = input.read_vint()? as u64;
            values.fill(v);
        }
        8 => {
            let mut k = 0;
            while k + 128 <= count {
                let mut longs = [0u64; 16];
                for l in longs.iter_mut() {
                    *l = input.read_le_i64()? as u64;
                }
                for (i, l) in longs.iter().enumerate() {
                    for lane in 0..8 {
                        values[k + i + 16 * lane] = (l >> (56 - 8 * lane)) & 0xFF;
                    }
                }
                k += 128;
            }
            while k < count {
                values[k] = input.read_u8()? as u64;
                k += 1;
            }
        }
        16 => {
            let mut k = 0;
            while k + 128 <= count {
                let mut longs = [0u64; 32];
                for l in longs.iter_mut() {
                    *l = input.read_le_i64()? as u64;
                }
                for (i, l) in longs.iter().enumerate() {
                    for lane in 0..4 {
                        values[k + i + 32 * lane] = (l >> (48 - 16 * lane)) & 0xFFFF;
                    }
                }
                k += 128;
            }
            while k < count {
                values[k] = input.read_le_i16()? as u16 as u64;
                k += 1;
            }
        }
        32 => {
            let mut k = 0;
            while k + 128 <= count {
                let mut longs = [0u64; 64];
                for l in longs.iter_mut() {
                    *l = input.read_le_i64()? as u64;
                }
                for (i, l) in longs.iter().enumerate() {
                    values[k + i] = l >> 32;
                    values[k + i + 64] = l & 0xFFFF_FFFF;
                }
                k += 128;
            }
            while k < count {
                values[k] = input.read_le_u32()? as u64;
                k += 1;
            }
        }
        b => {
            return Err(CorruptIndex::msg(
                input.position(),
                format!("unsupported stored-ints bits per value {b}"),
            ))
        }
    }
    Ok(values)
}

/// LZ4WithPresetDictDecompressor.decompress for offset=0, length=originalLength:
/// the container is [vint dictLength][vint blockLength][vint compressedDictLen]
/// [vint per-block compressed lengths][LZ4 dict][LZ4 blocks...]; the dict is
/// the first dictLength bytes of the ORIGINAL data; every block decompresses
/// with the dict (not previous blocks) as its window prefix.
fn lz4_with_preset_dict_decompress(
    input: &mut ByteSliceInput,
    original_length: usize,
    out: &mut Vec<u8>,
) -> Result<()> {
    let dict_length = input.read_vint()? as usize;
    let block_length = input.read_vint()? as usize;
    input.read_vint()?; // compressed length of the dictionary, unused
    let mut num_blocks = 0usize;
    let mut total = dict_length;
    while total < original_length {
        input.read_vint()?; // per-block compressed length, unused when reading all
        num_blocks += 1;
        total += block_length;
    }

    let mut buffer = vec![0u8; dict_length + block_length];
    lz4_decompress(input, dict_length, &mut buffer, 0)?;
    out.extend_from_slice(&buffer[..dict_length]);

    let mut produced = dict_length;
    for _ in 0..num_blocks {
        let n = (original_length - produced).min(block_length);
        lz4_decompress(input, n, &mut buffer, dict_length)?;
        out.extend_from_slice(&buffer[dict_length..dict_length + n]);
        produced += n;
    }
    Ok(())
}

/// LZ4.decompress (block format): token = literalLen<<4 | matchLen, 0x0F
/// escapes continue with 0xFF bytes; match offset is LE u16.
fn lz4_decompress(
    input: &mut ByteSliceInput,
    decompressed_len: usize,
    dest: &mut [u8],
    d_off: usize,
) -> Result<usize> {
    if decompressed_len == 0 {
        return Ok(d_off);
    }
    let dest_end = d_off + decompressed_len;
    let mut d = d_off;
    loop {
        let token = input.read_u8()? as usize;
        let mut literal_len = token >> 4;
        if literal_len != 0 {
            if literal_len == 0x0F {
                loop {
                    let len = input.read_u8()?;
                    literal_len += len as usize;
                    if len != 0xFF {
                        break;
                    }
                }
            }
            let lit = input.read_bytes(literal_len)?;
            dest[d..d + literal_len].copy_from_slice(lit);
            d += literal_len;
        }
        if d >= dest_end {
            break;
        }
        let match_dec = input.read_le_i16()? as u16 as usize;
        if match_dec == 0 {
            return Err(CorruptIndex::msg(input.position(), "LZ4 offset 0 is invalid"));
        }
        let mut match_len = token & 0x0F;
        if match_len == 0x0F {
            loop {
                let len = input.read_u8()?;
                match_len += len as usize;
                if len != 0xFF {
                    break;
                }
            }
        }
        match_len += 4; // MIN_MATCH
        // incremental copy handles overlap
        let mut r = d - match_dec;
        for _ in 0..match_len {
            dest[d] = dest[r];
            d += 1;
            r += 1;
        }
        if d >= dest_end {
            break;
        }
    }
    Ok(d)
}

/// One stored field: vlong (fieldNumber << 3 | type), then the value.
fn read_field(input: &mut ByteSliceInput) -> Result<StoredField> {
    let info_and_bits = input.read_vlong()? as u64;
    let field_number = (info_and_bits >> 3) as i32;
    let value = match info_and_bits & TYPE_MASK {
        0x00 => StoredValue::Str(input.read_string()?),
        0x01 => {
            let len = input.read_vint()?;
            StoredValue::Binary(input.read_bytes(len.max(0) as usize)?.to_vec())
        }
        0x02 => StoredValue::Int(zigzag_decode_i32(input.read_vint()?)),
        0x03 => StoredValue::Float(read_zfloat(input)?),
        0x04 => StoredValue::Long(read_tlong(input)?),
        0x05 => StoredValue::Double(read_zdouble(input)?),
        t => return Err(CorruptIndex::msg(input.position(), format!("unknown stored type {t}"))),
    };
    Ok(StoredField { field_number, value })
}

fn zigzag_decode_i32(v: i32) -> i32 {
    ((v as u32 >> 1) as i32) ^ -(v & 1)
}

fn read_zfloat(input: &mut ByteSliceInput) -> Result<f32> {
    let b = input.read_u8()? as u32;
    if b == 0xFF {
        let bits = input.read_le_u32()?;
        Ok(f32::from_bits(bits))
    } else if b & 0x80 != 0 {
        Ok(((b & 0x7f) as i32 - 1) as f32)
    } else {
        let hi = input.read_le_i16()? as u16 as u32;
        let lo = input.read_u8()? as u32;
        // Java: b << 24 | (readShort & 0xFFFF) << 8 | (readByte & 0xFF)
        Ok(f32::from_bits(b << 24 | hi << 8 | lo))
    }
}

fn read_zdouble(input: &mut ByteSliceInput) -> Result<f64> {
    let b = input.read_u8()? as u64;
    if b == 0xFF {
        Ok(f64::from_bits(input.read_le_i64()? as u64))
    } else if b == 0xFE {
        Ok(f32::from_bits(input.read_le_u32()?) as f64)
    } else if b & 0x80 != 0 {
        Ok(((b & 0x7f) as i64 - 1) as f64)
    } else {
        let i = input.read_le_u32()? as u64;
        let s = input.read_le_i16()? as u16 as u64;
        let l = input.read_u8()? as u64;
        Ok(f64::from_bits(b << 56 | i << 24 | s << 8 | l))
    }
}

fn read_tlong(input: &mut ByteSliceInput) -> Result<i64> {
    let header = input.read_u8()?;
    let mut bits = (header & 0x1F) as i64;
    if header & 0x20 != 0 {
        bits |= input.read_vlong()? << 5;
    }
    let l = (bits as u64 >> 1) as i64 ^ -(bits & 1); // zigzag
    Ok(match header & DAY_ENCODING {
        SECOND_ENCODING => l * SECOND,
        HOUR_ENCODING => l * HOUR,
        DAY_ENCODING => l * DAY,
        _ => l,
    })
}
