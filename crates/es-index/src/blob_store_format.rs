// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/repositories/blobstore/ChecksumBlobStoreFormat.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The checksummed metadata blobs of a snapshot repository (snap-*.dat,
// meta-*.dat, a shard's index-* list): a Lucene codec header naming the
// blob's codec (version 1), the SMILE body, deflated behind the "DFL\0"
// marker when the repository compresses, and a codec footer whose CRC32
// covers everything before its checksum.
//
// JVM artifact: Elasticsearch streams the blob through an 8 KiB window
// that holds back the last 16 bytes until it knows whether they are the
// footer. A blob is read whole here and the footer is the slice at its end.

use core_codec_lucene::codec_util::{CODEC_MAGIC, FOOTER_LENGTH, FOOTER_MAGIC};
use core_codec_lucene::input::ByteSliceInput;
use core_codec_lucene::output::Output;
use es_codec::cluster_state::DEFLATE_HEADER;
use serde_json::Value;

/// ChecksumBlobStoreFormat.VERSION
pub const VERSION: i32 = 1;
/// BlobStoreRepository.SNAPSHOT_CODEC
pub const SNAPSHOT_CODEC: &str = "snapshot";
/// the codec of GLOBAL_METADATA_FORMAT
pub const GLOBAL_METADATA_CODEC: &str = "metadata";
/// the codec of INDEX_METADATA_FORMAT
pub const INDEX_METADATA_CODEC: &str = "index-metadata";
/// the codec of INDEX_SHARD_SNAPSHOTS_FORMAT
pub const INDEX_SHARD_SNAPSHOTS_CODEC: &str = "snapshots";

/// Why a blob could not be read: CorruptStateException (a bad header or
/// footer) or the content's own failure (inflating, decoding the SMILE).
#[derive(Debug, Clone, PartialEq)]
pub enum BlobFormatError {
    Corrupt(String),
    Content(String),
}

impl std::fmt::Display for BlobFormatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BlobFormatError::Corrupt(m) | BlobFormatError::Content(m) => f.write_str(m),
        }
    }
}

/// ChecksumBlobStoreFormat.deserialize: the blob's SMILE body as a tree.
pub fn deserialize(codec: &str, blob: &[u8]) -> Result<Value, BlobFormatError> {
    let smile = smile_body(codec, blob)?;
    es_codec::smile::decode(&smile).map_err(|e| BlobFormatError::Content(e.to_string()))
}

/// deserialize, keeping the SMILE value types (for blobs copied into new
/// ones)
pub fn deserialize_tree(codec: &str, blob: &[u8]) -> Result<es_codec::smile::SmileValue, BlobFormatError> {
    let smile = smile_body(codec, blob)?;
    es_codec::smile::decode_tree(&smile).map_err(|e| BlobFormatError::Content(e.to_string()))
}

/// The blob's checked header and footer, then its body, inflated
fn smile_body(codec: &str, blob: &[u8]) -> Result<Vec<u8>, BlobFormatError> {
    let corrupt = |m: String| BlobFormatError::Corrupt(m);
    // CodecUtil.checkHeader(..., codec, VERSION, VERSION)
    let mut input = ByteSliceInput::new(blob);
    let magic = input.read_be_u32().map_err(|e| corrupt(e.to_string()))?;
    if magic != CODEC_MAGIC {
        return Err(corrupt(format!(
            "codec header mismatch: actual header={magic} vs expected header={CODEC_MAGIC} (resource=blob)"
        )));
    }
    let actual = input.read_string().map_err(|e| corrupt(e.to_string()))?;
    if actual != codec {
        return Err(corrupt(format!("codec mismatch: actual codec={actual} vs expected codec={codec} (resource=blob)")));
    }
    let version = input.read_be_i32().map_err(|e| corrupt(e.to_string()))?;
    if version != VERSION {
        return Err(corrupt(format!(
            "Format version is not supported (resource blob): {version} (needs to be between {VERSION} and {VERSION})"
        )));
    }
    let start = input.position();
    if blob.len() < start + FOOTER_LENGTH {
        return Err(corrupt(format!(
            "should have consumed all but 16 bytes from the buffer but saw buffer pos [{start}] and count [{}]",
            blob.len()
        )));
    }
    let body = &blob[start..blob.len() - FOOTER_LENGTH];
    verify_footer(blob)?;
    if body.starts_with(DEFLATE_HEADER) {
        es_codec::cluster_state::uncompress(body).map_err(|e| BlobFormatError::Content(e.to_string()))
    } else {
        Ok(body.to_vec())
    }
}

/// DeserializeMetaBlobInputStream.verifyFooter
fn verify_footer(blob: &[u8]) -> Result<(), BlobFormatError> {
    let at = blob.len() - FOOTER_LENGTH;
    let int = |o: usize| i32::from_be_bytes(blob[at + o..at + o + 4].try_into().expect("4 bytes"));
    let magic = int(0);
    if magic as u32 != FOOTER_MAGIC {
        return Err(BlobFormatError::Corrupt(format!("unexpected footer magic [{magic}]")));
    }
    let algorithm = int(4);
    if algorithm != 0 {
        return Err(BlobFormatError::Corrupt(format!("unexpected algorithm [{algorithm}]")));
    }
    let checksum = crc32fast::hash(&blob[..at + 8]) as i64;
    let stored = i64::from_be_bytes(blob[at + 8..].try_into().expect("8 bytes"));
    if checksum != stored {
        return Err(BlobFormatError::Corrupt(format!(
            "checksums do not match read [{checksum}] but expected [{stored}]"
        )));
    }
    Ok(())
}

/// ChecksumBlobStoreFormat.serialize: the header, the SMILE body (deflated
/// when the repository compresses) and the footer.
pub fn serialize(codec: &str, smile: &[u8], compress: bool) -> Vec<u8> {
    let mut out = Output::new();
    out.write_header(codec, VERSION);
    if compress {
        out.write_bytes(&es_codec::index_metadata::compress(smile));
    } else {
        out.write_bytes(smile);
    }
    out.write_footer();
    out.buf
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body() -> Vec<u8> {
        let mut g = es_codec::smile_gen::SmileGenerator::new();
        g.start_object().field_name("snapshot").start_object().field_string("name", "s1").end_object().end_object();
        g.finish()
    }

    #[test]
    fn round_trips_plain_and_compressed() {
        for compress in [false, true] {
            let blob = serialize(SNAPSHOT_CODEC, &body(), compress);
            let v = deserialize(SNAPSHOT_CODEC, &blob).unwrap();
            assert_eq!(v["snapshot"]["name"], "s1");
        }
    }

    #[test]
    fn rejects_corruption() {
        let mut blob = serialize(SNAPSHOT_CODEC, &body(), false);
        assert!(matches!(deserialize("metadata", &blob), Err(BlobFormatError::Corrupt(_))));
        let n = blob.len();
        blob[n - 20] ^= 1;
        let e = deserialize(SNAPSHOT_CODEC, &blob).unwrap_err();
        assert!(e.to_string().starts_with("checksums do not match"), "{e}");
    }
}
