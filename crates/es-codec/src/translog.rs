// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/translog/Checkpoint.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Translog checkpoint (translog.ckp), V4: Lucene codec header "ckp" + eight
// little-endian fields + footer. The global checkpoint stored here gates
// which Lucene commit Elasticsearch considers "safe" on recovery.

use core_codec_lucene::codec_util;
use core_codec_lucene::input::ByteSliceInput;
use core_codec_lucene::output::Output;
use core_codec_lucene::{CorruptIndex, Result};

pub const CODEC: &str = "ckp";
pub const VERSION: i32 = 4;

#[derive(Debug, Clone)]
pub struct Checkpoint {
    pub offset: i64,
    pub num_ops: i32,
    pub generation: i64,
    pub min_seq_no: i64,
    pub max_seq_no: i64,
    pub global_checkpoint: i64,
    pub min_translog_generation: i64,
    pub trimmed_above_seq_no: i64,
}

pub fn read(file: &[u8]) -> Result<Checkpoint> {
    codec_util::check_footer(file)?;
    let mut input = ByteSliceInput::new(file);
    let version = codec_util::check_header(&mut input, CODEC, VERSION, VERSION)?;
    if version != VERSION {
        return Err(CorruptIndex::msg(input.position(), "unsupported checkpoint version"));
    }
    Ok(Checkpoint {
        offset: input.read_le_i64()?,
        num_ops: input.read_le_i32()?,
        generation: input.read_le_i64()?,
        min_seq_no: input.read_le_i64()?,
        max_seq_no: input.read_le_i64()?,
        global_checkpoint: input.read_le_i64()?,
        min_translog_generation: input.read_le_i64()?,
        trimmed_above_seq_no: input.read_le_i64()?,
    })
}

pub fn write(c: &Checkpoint) -> Vec<u8> {
    let mut out = Output::new();
    out.write_header(CODEC, VERSION);
    out.write_le_i64(c.offset);
    out.write_le_i32(c.num_ops);
    out.write_le_i64(c.generation);
    out.write_le_i64(c.min_seq_no);
    out.write_le_i64(c.max_seq_no);
    out.write_le_i64(c.global_checkpoint);
    out.write_le_i64(c.min_translog_generation);
    out.write_le_i64(c.trimmed_above_seq_no);
    out.write_footer();
    out.buf
}
