// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93BFloat16FlatVectorsFormat.java
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93BFloat16FlatVectorsWriter.java
//     (constructor, flush, writeField, writeBFloat16Vectors, alignVectorData, writeMeta, finish,
//     mergeOneFlatVectorField)
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93BFloat16FlatVectorsReader.java
//     (readFields, FieldEntry.create, validateFieldEntry, getOffHeapByteSize)
//   server/src/main/java/org/elasticsearch/index/codec/vectors/BFloat16.java
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/BFloat16Support.java
//
// The raw vectors of a bfloat16 dense_vector field, the format
// ES93GenericFlatVectorsFormat delegates to for that element type: Lucene's
// flat layout (the same metadata records and ordinal-to-doc table) under its
// own codec names, each float written as its upper 16 bits rounded to
// nearest even, little-endian, and each field's data aligned to the largest
// power of two dividing both a page (4096) and a vector's byte length.
// Fields carry FLOAT32 encoding; the reader widens every value back to a
// float (exact), so readers above it see float vectors, as Lucene's
// FloatVectorValues over this format do. A merge rewrites the widened
// floats, which round back to the same 16 bits.

use std::collections::HashMap;

use core_codec_lucene::codec_util::{self, ID_LENGTH};
use core_codec_lucene::input::ByteSliceInput;
use core_codec_lucene::output::Output;
use core_codec_lucene::CorruptIndex;
use core_codec_lucene::vectors::{read_stored_meta, write_stored_meta, FlatVectorField, FlatVectors, ENCODING_FLOAT32};

/// ES93BFloat16FlatVectorsFormat.NAME: the raw format a .vfi names
pub const RAW_BFLOAT16_FORMAT: &str = "ES93BFloat16FlatVectorsFormat";
const META_CODEC_NAME: &str = "ES93BFloat16FlatVectorsFormatMeta";
const VECTOR_DATA_CODEC_NAME: &str = "ES93BFloat16FlatVectorsFormatData";
const VERSION_START: i32 = 0;
const VERSION_CURRENT: i32 = VERSION_START;
const PAGE_SIZE: usize = 0x1000;
/// BFloat16.BYTES
const BYTES: usize = 2;

/// BFloat16Support.floatToBFloat16: round to nearest even on the float's
/// bits (Float.floatToIntBits, so every NaN starts from the canonical one).
pub fn float_to_bfloat16(f: f32) -> u16 {
    let bits = if f.is_nan() { 0x7fc0_0000u32 as i32 } else { f.to_bits() as i32 };
    let rounding_bias = 0x7fff + ((bits >> 16) & 1);
    (bits.wrapping_add(rounding_bias) >> 16) as u16
}

/// BFloat16Support.bFloat16ToFloat
pub fn bfloat16_to_float(bf: u16) -> f32 {
    f32::from_bits((bf as u32) << 16)
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// alignVectorData: IndexOutput.alignFilePointer(gcd(PAGE_SIZE, dims * 2)).
fn align(data: &mut Output, dims: usize) -> u64 {
    // a power of two, as alignFilePointer requires
    core_codec_lucene::vectors::align(data, gcd(PAGE_SIZE, dims * BYTES) as u64)
}

/// The .vemf and .vec of one field (its vectors little-endian floats, in
/// docID order) as ES93BFloat16FlatVectorsWriter writes them for a flushed
/// or merged segment.
pub fn build_bfloat16_vectors(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    fields: &[FlatVectorField],
    max_doc: i32,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut meta = Output::new();
    let mut data = Output::new();
    meta.write_index_header(META_CODEC_NAME, VERSION_CURRENT, seg_id, suffix);
    data.write_index_header(VECTOR_DATA_CODEC_NAME, VERSION_CURRENT, seg_id, suffix);
    for f in fields {
        if f.encoding != ENCODING_FLOAT32 {
            return Err(format!("Incorrect encoding for field number {}: BYTE", f.number));
        }
        let dims = f.dims as usize;
        let offset = align(&mut data, dims);
        for (_, v) in f.vectors {
            for x in v.chunks_exact(4) {
                let bf = float_to_bfloat16(f32::from_le_bytes([x[0], x[1], x[2], x[3]]));
                data.write_bytes(&bf.to_le_bytes());
            }
        }
        let length = data.len() - offset;
        // writeMeta
        meta.write_le_i32(f.number);
        meta.write_le_i32(f.encoding as i32);
        meta.write_le_i32(f.similarity as i32);
        meta.write_vlong(offset);
        meta.write_vlong(length);
        meta.write_vint(f.dims);
        meta.write_le_i32(f.vectors.len() as i32);
        write_stored_meta(&mut meta, &mut data, f.vectors.iter().map(|(d, _)| *d).collect(), max_doc);
    }
    // finish: end of fields marker
    meta.write_le_i32(-1);
    meta.write_footer();
    data.write_footer();
    Ok((meta.buf, data.buf))
}

/// ES93BFloat16FlatVectorsReader: every field of the .vemf / .vec pair, by
/// field number, each value widened to a little-endian float.
/// ES93BFloat16FlatVectorsReader.getOffHeapByteSize of a field read by
/// read_bfloat16_vectors: its vectorDataLength in the .vec, two bytes per
/// value (the field's vectors come back widened to floats).
pub fn bfloat16_off_heap_byte_size(vectors: &FlatVectors) -> core_codec_lucene::vectors::OffHeapSizes {
    core_codec_lucene::vectors::OffHeapSizes::from([("vec".to_string(), (vectors.data.len() / 4 * BYTES) as i64)])
}

pub fn read_bfloat16_vectors(
    vemf: &[u8],
    vec: &[u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
) -> core_codec_lucene::Result<HashMap<i32, FlatVectors>> {
    codec_util::check_footer(vemf)?;
    codec_util::check_footer(vec)?;
    let mut meta = ByteSliceInput::new(vemf);
    let version = codec_util::check_index_header(&mut meta, META_CODEC_NAME, VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)?;
    let mut data_in = ByteSliceInput::new(vec);
    let data_version =
        codec_util::check_index_header(&mut data_in, VECTOR_DATA_CODEC_NAME, VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)?;
    if version != data_version {
        return Err(CorruptIndex::msg(0, format!("Format versions mismatch: meta={version}, vector data={data_version}")));
    }
    let mut out = HashMap::new();
    loop {
        let number = meta.read_le_i32()?;
        if number == -1 {
            break;
        }
        let encoding = meta.read_le_i32()?;
        let similarity = meta.read_le_i32()?;
        let offset = meta.read_vlong()? as u64;
        let length = meta.read_vlong()? as u64;
        let dims = meta.read_vint()? as u32;
        let size = meta.read_le_i32()? as u64;
        let docs = read_stored_meta(&mut meta, vec, size)?;
        let num_bytes = dims as u64 * BYTES as u64 * size;
        if num_bytes != length {
            return Err(CorruptIndex::msg(
                meta.position(),
                format!("Vector data length {length} not matching size={size} * dim={dims} * byteSize={BYTES} = {num_bytes}"),
            ));
        }
        let raw = vec
            .get(offset as usize..(offset + length) as usize)
            .ok_or_else(|| CorruptIndex::msg(meta.position(), "vector data out of bounds".to_string()))?;
        let data = raw
            .chunks_exact(BYTES)
            .flat_map(|p| bfloat16_to_float(u16::from_le_bytes([p[0], p[1]])).to_le_bytes())
            .collect();
        out.insert(number, FlatVectors { encoding: encoding as u8, similarity: similarity as u8, dims, docs, data });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn le(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|f| f.to_le_bytes()).collect()
    }

    #[test]
    fn rounds_to_nearest_even() {
        assert_eq!(float_to_bfloat16(1.0), 0x3f80);
        assert_eq!(bfloat16_to_float(float_to_bfloat16(0.1)), 0.100097656);
        assert_eq!(bfloat16_to_float(float_to_bfloat16(3.3333)), 3.328125);
        // a tie rounds to the even upper half: 1 + 2^-8 sits halfway
        assert_eq!(float_to_bfloat16(f32::from_bits(0x3f80_8000)), 0x3f80);
        assert_eq!(float_to_bfloat16(f32::from_bits(0x3f81_8000)), 0x3f82);
        assert_eq!(float_to_bfloat16(-2.0), 0xc000);
    }

    #[test]
    fn writes_and_reads_widened_vectors() {
        let id = [3u8; ID_LENGTH];
        let vectors = vec![(0, le(&[0.1, -1.5, 3.3333])), (2, le(&[2.0, 0.0, -0.25]))];
        let field = FlatVectorField { number: 5, encoding: ENCODING_FLOAT32, similarity: 1, dims: 3, vectors: &vectors };
        let (vemf, vec) = build_bfloat16_vectors(&id, "ES93FlatVectorFormat_0", std::slice::from_ref(&field), 3).unwrap();
        let read = read_bfloat16_vectors(&vemf, &vec, &id, "ES93FlatVectorFormat_0").unwrap();
        let f = &read[&5];
        assert_eq!(f.docs, vec![0, 2]);
        assert_eq!(f.vector_of(0).unwrap(), &le(&[0.100097656, -1.5, 3.328125])[..]);
        assert_eq!(f.vector_of(2).unwrap(), &le(&[2.0, 0.0, -0.25])[..]);
    }

    #[test]
    fn aligns_to_the_vector_length_within_a_page() {
        let mut out = Output::new();
        out.write_bytes(&[0; 37]);
        assert_eq!(align(&mut out, 3), 38); // gcd(4096, 6) = 2
        assert_eq!(align(&mut out, 768), 512); // gcd(4096, 1536) = 512
        assert_eq!(align(&mut out, 4096), 4096); // a page
    }
}
