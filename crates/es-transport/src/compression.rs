// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   transport/Compression.java (the DFL\0 and LZ4\0 headers)
//   transport/TransportDecompressor.java (getDecompressor)
//   transport/DeflateTransportDecompressor.java (a raw deflate stream,
//     Inflater(nowrap))
//   transport/Lz4TransportDecompressor.java (the LZ4 blocks: magic,
//     token, little-endian lengths, the unread checksum, the empty end
//     block)
//   common/compress/DeflateCompressor.java (its header, a raw deflate
//     stream at level 3: what a node compresses its partial aggregations
//     with)
//
// The body of a compressed transport message (transport.compress, which
// compresses indexing data by default) read back: a deflate stream or LZ4
// blocks after the scheme's header. JVM artifact: the thread-local and
// recycled buffers of the decompressors - replaced by one Vec.

/// Compression.Scheme.HEADER_LENGTH
const HEADER_LENGTH: usize = 4;
const DEFLATE_HEADER: &[u8; 4] = b"DFL\0";
const LZ4_HEADER: &[u8; 4] = b"LZ4\0";

/// Lz4TransportDecompressor.MAGIC_NUMBER, big endian
const LZ4_MAGIC: &[u8; 8] = b"LZ4Block";
/// magic, token, compressed length, decompressed length, checksum
const LZ4_BLOCK_HEADER_LENGTH: usize = 8 + 1 + 4 + 4 + 4;
const COMPRESSION_LEVEL_BASE: u32 = 10;
const MAX_BLOCK_SIZE: i64 = 1 << (COMPRESSION_LEVEL_BASE + 0x0F);
const BLOCK_TYPE_NON_COMPRESSED: u8 = 0x10;
const BLOCK_TYPE_COMPRESSED: u8 = 0x20;

/// The decompressed body, or why it could not be read (the message's
/// channel closes, as on Elasticsearch's IllegalStateException).
pub fn decompress(body: &[u8]) -> Result<Vec<u8>, String> {
    if body.len() < HEADER_LENGTH {
        return Err("compressed message is shorter than its compression header".to_string());
    }
    match &body[..HEADER_LENGTH] {
        h if h == DEFLATE_HEADER => miniz_oxide::inflate::decompress_to_vec(&body[HEADER_LENGTH..])
            .map_err(|e| format!("failed to inflate the compressed message: {e:?}")),
        h if h == LZ4_HEADER => decompress_lz4(&body[HEADER_LENGTH..]),
        // TransportDecompressor.createIllegalState
        h => Err(format!("unknown compression header [{:?}]", String::from_utf8_lossy(h))),
    }
}

/// DeflateCompressor's form of `data`: its DFL\0 header, then a raw
/// deflate stream (Deflater(LEVEL 3, nowrap)). The compressed bytes need
/// not match Java's, only inflate to the same.
pub fn compress_deflate(data: &[u8]) -> Vec<u8> {
    let mut out = DEFLATE_HEADER.to_vec();
    out.extend_from_slice(&miniz_oxide::deflate::compress_to_vec(data, 3));
    out
}

fn le_i32(b: &[u8]) -> i64 {
    i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as i64
}

/// Lz4TransportDecompressor.decodeBlock over every block of the body
fn decompress_lz4(mut data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while !data.is_empty() {
        if data.len() < LZ4_BLOCK_HEADER_LENGTH {
            return Err("truncated LZ4 block header".to_string());
        }
        if &data[..8] != LZ4_MAGIC {
            return Err("unexpected block identifier".to_string());
        }
        let token = data[8];
        let compression_level = (token & 0x0F) as u32 + COMPRESSION_LEVEL_BASE;
        let block_type = token & 0xF0;
        let compressed_length = le_i32(&data[9..13]);
        if !(0..=MAX_BLOCK_SIZE).contains(&compressed_length) {
            return Err(format!("invalid compressedLength: {compressed_length} (expected: 0-{MAX_BLOCK_SIZE})"));
        }
        let decompressed_length = le_i32(&data[13..17]);
        let max_decompressed_length = 1i64 << compression_level;
        if !(0..=max_decompressed_length).contains(&decompressed_length) {
            return Err(format!("invalid decompressedLength: {decompressed_length} (expected: 0-{max_decompressed_length})"));
        }
        if (decompressed_length == 0) != (compressed_length == 0)
            || block_type == BLOCK_TYPE_NON_COMPRESSED && decompressed_length != compressed_length
        {
            return Err(format!(
                "stream corrupted: compressedLength({compressed_length}) and decompressedLength({decompressed_length}) mismatch"
            ));
        }
        // the checksum's place, which is not read
        data = &data[LZ4_BLOCK_HEADER_LENGTH..];
        if decompressed_length == 0 {
            // the end of the stream
            break;
        }
        let (compressed_length, decompressed_length) = (compressed_length as usize, decompressed_length as usize);
        if data.len() < compressed_length {
            return Err("truncated LZ4 block".to_string());
        }
        let block = &data[..compressed_length];
        match block_type {
            BLOCK_TYPE_NON_COMPRESSED => out.extend_from_slice(block),
            BLOCK_TYPE_COMPRESSED => {
                let mut input = core_codec_lucene::input::ByteSliceInput::new(block);
                let at = out.len();
                let mut decompressed = Vec::new();
                core_codec_lucene::lz4::decompress(&mut input, decompressed_length, &mut decompressed, 0)
                    .map_err(|e| format!("stream corrupted: {e}"))?;
                if input.position() != compressed_length {
                    return Err(format!(
                        "stream corrupted: compressedLength({compressed_length}) and actual length({}) mismatch",
                        input.position()
                    ));
                }
                out.extend_from_slice(&decompressed[..decompressed_length]);
                debug_assert_eq!(out.len(), at + decompressed_length);
            }
            t => {
                return Err(format!("unexpected blockType: {t} (expected: {BLOCK_TYPE_NON_COMPRESSED} or {BLOCK_TYPE_COMPRESSED})"))
            }
        }
        data = &data[compressed_length..];
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    fn lz4_block(token: u8, compressed: &[u8], decompressed_len: i32) -> Vec<u8> {
        let mut b = LZ4_MAGIC.to_vec();
        b.push(token);
        b.extend_from_slice(&(compressed.len() as i32).to_le_bytes());
        b.extend_from_slice(&decompressed_len.to_le_bytes());
        b.extend_from_slice(&0i32.to_le_bytes());
        b.extend_from_slice(compressed);
        b
    }

    #[test]
    fn lz4_blocks_decompress() {
        // "abcabcabcabc": literals "abc", then a match of 9 at offset 3
        // (token 0x35: three literals, match length 5 + 4)
        let compressed = [0x35, b'a', b'b', b'c', 3, 0];
        let mut body = LZ4_HEADER.to_vec();
        body.extend(lz4_block(BLOCK_TYPE_COMPRESSED, &compressed, 12));
        body.extend(lz4_block(BLOCK_TYPE_NON_COMPRESSED, b"xy", 2));
        body.extend(lz4_block(BLOCK_TYPE_NON_COMPRESSED, b"", 0));
        assert_eq!(decompress(&body).unwrap(), b"abcabcabcabcxy");
    }

    #[test]
    fn a_corrupt_lz4_block_is_refused() {
        // a match reaching back before the block's start
        let mut body = LZ4_HEADER.to_vec();
        body.extend(lz4_block(BLOCK_TYPE_COMPRESSED, &[0x15, b'a', 9, 0], 10));
        assert!(decompress(&body).is_err());
        let mut body = LZ4_HEADER.to_vec();
        body.extend(b"LZ4Blokk");
        body.extend([0u8; 13]);
        assert_eq!(decompress(&body).unwrap_err(), "unexpected block identifier");
    }

    #[test]
    fn deflate_decompresses() {
        let mut body = DEFLATE_HEADER.to_vec();
        body.extend(miniz_oxide::deflate::compress_to_vec(b"hello hello hello", 6));
        assert_eq!(decompress(&body).unwrap(), b"hello hello hello");
        assert!(decompress(b"ZZZ\0").is_err());
    }
}
