// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/codec/zstd/Zstd814StoredFieldsFormat.java
//   server/src/main/java/org/elasticsearch/index/codec/zstd/ZstdCompressionMode.java
//   server/src/main/java/org/elasticsearch/index/codec/ElasticsearchStoredFieldsFormat.java
//   libs/zstd/src/main/java/org/elasticsearch/zstd/Zstd.java (compress, decompress)
//
// Zstandard stored fields: Lucene's compressing stored-fields layout
// (core_codec_lucene::stored_fields) with the format name
// "ZstdStoredFields814" and a ZSTD compression mode. Each chunk (or slice)
// is one ZSTD frame of the libzstd 1.5.7 one-shot compressor, written as
// vint(compressed length) + frame; an empty input writes nothing.
// Elasticsearch writes BEST_COMPRESSION (level 3, 240 KiB chunks of at most
// 2048 documents) for the best_compression codec; BEST_SPEED (level 1,
// 14 KiB, 128 documents) shares the data format and reads alike.
//
// JVM artifact not carried over: the decompressor's choice between a
// direct and a sliced off-heap decompression (MemorySegment arenas); a
// whole block is decompressed into the output vector.

use core_codec_lucene::input::ByteSliceInput;
use core_codec_lucene::output::Output;
use core_codec_lucene::stored_fields::{register_stored_fields_mode, StoredFieldsMode};
use core_codec_lucene::{CorruptIndex, Result};

/// The compressing format's name: the .fdt header's codec name.
pub const FORMAT_NAME: &str = "ZstdStoredFields814";
/// Zstd814StoredFieldsFormat.MODE_KEY, a segment attribute.
pub const MODE_KEY: &str = "Zstd814StoredFieldsFormat.mode";
/// ElasticsearchStoredFieldsFormat.MODE_KEY, a segment attribute.
pub const ES_MODE_KEY: &str = "es.stored_fields.mode";

/// Zstd814StoredFieldsFormat.Mode.BEST_COMPRESSION: level 3, (256 - 16) KiB
/// chunks of at most 2048 documents.
pub const BEST_COMPRESSION: StoredFieldsMode = StoredFieldsMode {
    format_name: FORMAT_NAME,
    chunk_size: (256 - 16) * 1024,
    max_docs_per_chunk: 2048,
    new_compressor: best_compression_compressor,
    decompress,
};

/// Zstd814StoredFieldsFormat.Mode.BEST_SPEED: level 1, (16 - 2) KiB chunks
/// of at most 128 documents (read only: no codec of 9.6.0 writes it).
pub const BEST_SPEED: StoredFieldsMode = StoredFieldsMode {
    format_name: FORMAT_NAME,
    chunk_size: (16 - 2) * 1024,
    max_docs_per_chunk: 128,
    new_compressor: best_speed_compressor,
    decompress,
};

/// Register the format with the stored-fields reader (once per process).
pub fn register() {
    register_stored_fields_mode(BEST_COMPRESSION);
}

fn best_compression_compressor() -> Box<dyn FnMut(&[u8], &mut Output)> {
    Box::new(|src, out| compress(src, 3, out))
}

fn best_speed_compressor() -> Box<dyn FnMut(&[u8], &mut Output)> {
    Box::new(|src, out| compress(src, 1, out))
}

/// ZstdCompressor.compress: nothing for an empty input, else the
/// compressed length as a vint and the ZSTD frame.
pub fn compress(src: &[u8], level: i32, out: &mut Output) {
    if src.is_empty() {
        return;
    }
    let frame = compress_frame(src, level);
    out.write_vint(frame.len() as u32);
    out.write_bytes(&frame);
}

/// Zstd.compress: one ZSTD_compress call into a ZSTD_compressBound buffer.
pub fn compress_frame(src: &[u8], level: i32) -> Vec<u8> {
    // SAFETY: the destination holds ZSTD_compressBound(src.len()) bytes and
    // both pointers cover the lengths passed with them
    unsafe {
        let bound = zstd_sys::ZSTD_compressBound(src.len());
        let mut dst = vec![0u8; bound];
        let n = zstd_sys::ZSTD_compress(dst.as_mut_ptr().cast(), bound, src.as_ptr().cast(), src.len(), level);
        assert_eq!(zstd_sys::ZSTD_isError(n), 0, "ZSTD_compress into a compressBound buffer cannot fail");
        dst.truncate(n);
        dst
    }
}

/// ZstdDecompressor.decompress of a whole block: nothing is read for an
/// empty one; else the vint compressed length and the frame, which must
/// decompress to exactly `original_length` bytes.
pub fn decompress(input: &mut ByteSliceInput, original_length: usize, out: &mut Vec<u8>) -> Result<()> {
    if original_length == 0 {
        return Ok(());
    }
    let compressed_length = input.read_vint()? as usize;
    let at = input.position();
    let src = input.read_bytes(compressed_length)?;
    let block = decompress_frame(src, original_length).map_err(|e| CorruptIndex::msg(at, e))?;
    out.extend_from_slice(&block);
    Ok(())
}

/// Zstd.decompress into a buffer of `original_length` bytes (checkLength:
/// the frame must fill it exactly).
pub fn decompress_frame(src: &[u8], original_length: usize) -> std::result::Result<Vec<u8>, String> {
    let mut dst = vec![0u8; original_length];
    // SAFETY: both pointers cover the lengths passed with them
    let n = unsafe {
        zstd_sys::ZSTD_decompress(dst.as_mut_ptr().cast(), dst.len(), src.as_ptr().cast(), src.len())
    };
    // SAFETY: ZSTD_isError and ZSTD_getErrorName take any return code
    unsafe {
        if zstd_sys::ZSTD_isError(n) != 0 {
            let name = std::ffi::CStr::from_ptr(zstd_sys::ZSTD_getErrorName(n));
            return Err(name.to_string_lossy().into_owned());
        }
    }
    if n != original_length {
        return Err(format!("Expected {original_length} decompressed bytes, got {n}"));
    }
    Ok(dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_is_the_bundled_version() {
        // SAFETY: a static string
        let v = unsafe { std::ffi::CStr::from_ptr(zstd_sys::ZSTD_versionString()) };
        assert_eq!(v.to_str().unwrap(), "1.5.7");
    }

    #[test]
    fn blocks_round_trip_and_empty_writes_nothing() {
        let mut out = Output::new();
        compress(b"", 3, &mut out);
        assert!(out.buf.is_empty());
        let text: Vec<u8> = (0..5000).flat_map(|i| format!("{{\"n\":{i},\"t\":\"v{}\"}}", i % 7).into_bytes()).collect();
        compress(&text, 3, &mut out);
        let mut input = ByteSliceInput::new(&out.buf);
        let mut back = Vec::new();
        decompress(&mut input, text.len(), &mut back).unwrap();
        assert_eq!(back, text);
        assert_eq!(input.remaining(), 0);
        // a frame that does not fill the expected length is corrupt
        let mut input = ByteSliceInput::new(&out.buf);
        assert!(decompress(&mut input, text.len() + 1, &mut Vec::new()).is_err());
    }
}
