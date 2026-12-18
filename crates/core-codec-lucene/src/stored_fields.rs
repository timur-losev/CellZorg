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
//
// For merges (Lucene90CompressingStoredFieldsWriter.merge) the chunks are
// also read raw: their header fields and compressed payload, which a bulk
// merge copies unchanged, and each document's serialized bytes, which a
// document-by-document merge re-buffers (copyOneDoc).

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

/// One chunk of a .fdt file as a bulk merge copies it.
#[derive(Debug, Clone)]
pub struct RawChunk {
    /// documents in the chunk
    pub docs: u32,
    /// the chunk's second header vint: docs << 2 | dirty << 1 | sliced
    pub code: u32,
    /// everything after the header vints up to the next chunk (the stored
    /// field counts and lengths, then the compressed data)
    pub payload: Vec<u8>,
}

impl RawChunk {
    /// The chunk was written by a forced flush (finish or a bulk merge's
    /// boundary) before it filled up.
    pub fn is_dirty(&self) -> bool {
        self.code & 2 != 0
    }
}

/// A segment's stored fields as a merge reads them.
#[derive(Debug, Clone)]
pub struct MergeView {
    pub chunk_size: u32,
    pub chunks: Vec<RawChunk>,
    /// per document: the serialized fields and their count
    pub docs: Vec<(Vec<u8>, u32)>,
}

impl MergeView {
    /// Lucene90CompressingStoredFieldsWriter.tooDirty: enough dirty docs to
    /// fill a chunk and more than 1% of the chunks dirty (the reader's
    /// numDirtyDocs/numDirtyChunks/numChunks, which the writer counts the
    /// same way from the chunk codes).
    pub fn too_dirty(&self, max_docs_per_chunk: u32) -> bool {
        let dirty: Vec<&RawChunk> = self.chunks.iter().filter(|c| c.is_dirty()).collect();
        let dirty_docs: u64 = dirty.iter().map(|c| c.docs as u64).sum();
        dirty_docs > max_docs_per_chunk as u64 && dirty.len() as u64 * 100 > self.chunks.len() as u64
    }
}

/// Every chunk of a segment, raw and decompressed.
pub fn read_merge_view(fdt: &[u8], seg_id: &[u8; ID_LENGTH], chunk_size: u32, max_doc: i32) -> Result<MergeView> {
    let mut chunks = Vec::new();
    let mut docs = Vec::with_capacity(max_doc.max(0) as usize);
    walk_chunks(fdt, seg_id, chunk_size, max_doc, &mut |chunk, doc_bytes| {
        chunks.push(chunk);
        docs.extend(doc_bytes);
        Ok(())
    })?;
    Ok(MergeView { chunk_size, chunks, docs })
}

/// Read ALL documents of a segment by walking .fdt chunks sequentially.
/// Returns one Vec<StoredField> per docID in [0, max_doc).
pub fn read_all_documents(
    fdt: &[u8],
    seg_id: &[u8; ID_LENGTH],
    chunk_size: u32,
    max_doc: i32,
) -> Result<Vec<Vec<StoredField>>> {
    let mut docs: Vec<Vec<StoredField>> = Vec::with_capacity(max_doc.max(0) as usize);
    walk_chunks(fdt, seg_id, chunk_size, max_doc, &mut |_, doc_bytes| {
        for (bytes, num_fields) in doc_bytes {
            let mut din = ByteSliceInput::new(&bytes);
            let mut fields = Vec::with_capacity(num_fields as usize);
            for _ in 0..num_fields {
                fields.push(read_field(&mut din)?);
            }
            docs.push(fields);
        }
        Ok(())
    })?;
    Ok(docs)
}

/// Walk the .fdt chunks in order, handing each one over raw together with
/// its documents' serialized bytes and stored field counts.
fn walk_chunks(
    fdt: &[u8],
    seg_id: &[u8; ID_LENGTH],
    chunk_size: u32,
    max_doc: i32,
    on_chunk: &mut dyn FnMut(RawChunk, Vec<(Vec<u8>, u32)>) -> Result<()>,
) -> Result<()> {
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

    let mut seen = 0i32;
    while seen < max_doc {
        let doc_base = input.read_vint()?;
        if doc_base != seen {
            return Err(CorruptIndex::msg(
                input.position(),
                format!("chunk docBase {doc_base} != expected {seen}"),
            ));
        }
        let token = input.read_vint()?;
        let payload_start = input.position();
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

        let doc_bytes: Vec<(Vec<u8>, u32)> = (0..chunk_docs)
            .map(|i| (bytes[offsets[i] as usize..offsets[i + 1] as usize].to_vec(), num_stored_fields[i] as u32))
            .collect();
        let payload = fdt[payload_start..input.position()].to_vec();
        seen += chunk_docs as i32;
        on_chunk(RawChunk { docs: chunk_docs as u32, code: token as u32, payload }, doc_bytes)?;
    }
    Ok(())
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
    crate::lz4::decompress(input, dict_length, &mut buffer, 0)?;
    out.extend_from_slice(&buffer[..dict_length]);

    let mut produced = dict_length;
    for _ in 0..num_blocks {
        let n = (original_length - produced).min(block_length);
        crate::lz4::decompress(input, n, &mut buffer, dict_length)?;
        out.extend_from_slice(&buffer[dict_length..dict_length + n]);
        produced += n;
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::segment_writer::{encode_stored_doc, StoredW};

    #[test]
    fn numeric_encodings_round_trip() {
        let longs = [0i64, 1, -1, 1000, 3_600_000, 86_400_000, -86_400_000 * 3, 1_700_000_000_123, i64::MIN, i64::MAX];
        let ints = [0i32, -1, 125, i32::MIN, i32::MAX];
        let floats = [0.0f32, -0.0, -1.0, 125.0, 126.0, 1.5, -2.25, f32::MAX, f32::NAN];
        let doubles = [0.0f64, -0.0, -1.0, 124.0, 125.0, 1.5, 0.1, -0.1, f64::MIN_POSITIVE, f64::INFINITY];
        let mut fields = Vec::new();
        for l in longs {
            fields.push((1, StoredW::Long(l)));
        }
        for i in ints {
            fields.push((2, StoredW::Int(i)));
        }
        for f in floats {
            fields.push((3, StoredW::Float(f)));
        }
        for d in doubles {
            fields.push((4, StoredW::Double(d)));
        }
        let blob = encode_stored_doc(&fields);
        let mut input = ByteSliceInput::new(&blob);
        for (num, w) in &fields {
            let f = read_field(&mut input).unwrap();
            assert_eq!(f.field_number, *num);
            match (w, f.value) {
                (StoredW::Long(a), StoredValue::Long(b)) => assert_eq!(*a, b),
                (StoredW::Int(a), StoredValue::Int(b)) => assert_eq!(*a, b),
                (StoredW::Float(a), StoredValue::Float(b)) => assert_eq!(a.to_bits(), b.to_bits()),
                (StoredW::Double(a), StoredValue::Double(b)) => assert_eq!(a.to_bits(), b.to_bits()),
                (w, v) => panic!("{w:?} decoded as {v:?}"),
            }
        }
    }
}
