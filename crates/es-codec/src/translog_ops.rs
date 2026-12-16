// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/translog/TranslogHeader.java
//   server/src/main/java/org/elasticsearch/index/translog/TranslogHeaderWriter.java
//   server/src/main/java/org/elasticsearch/index/translog/Translog.java (Index/Delete/NoOp, readOperation)
//   server/src/main/java/org/elasticsearch/index/translog/Checkpoint.java (emptyTranslogCheckpoint)
//   libs/core .. StreamOutput.writeString / StreamInput.readString (string encoding)
//
// translog-N.tlog files: a header (Lucene codec header "translog" v3, BE
// uuid length + UTF-8 uuid, BE primary term, BE CRC32 of all that), then
// framed operations: BE int size (body + 4), body, BE CRC32 of the body.
// Bodies (current formats): INDEX = type 2, vint 12, BE version, seq_no,
// primary_term, auto-generated-id timestamp, vint uid length + uid bytes,
// optional routing string, vint source length + the original source bytes;
// DELETE = type 3, vint 8, BE version, seq_no, primary_term, uid;
// NO_OP = type 4, BE seq_no, primary_term, reason string.
//
// JVM artifacts not carried over: the paged recycler buffers and the
// "fast header" page writes (they produce the same bytes as the slow path).

use core_codec_lucene::codec_util;
use core_codec_lucene::input::ByteSliceInput;
use core_codec_lucene::output::Output;

use crate::translog::Checkpoint;

pub const TRANSLOG_CODEC: &str = "translog";
pub const VERSION_PRIMARY_TERM: i32 = 3;
pub const TRANSLOG_FILE_PREFIX: &str = "translog-";
pub const TRANSLOG_FILE_SUFFIX: &str = ".tlog";
pub const CHECKPOINT_SUFFIX: &str = ".ckp";
pub const CHECKPOINT_FILE_NAME: &str = "translog.ckp";

/// SequenceNumbers
pub const UNASSIGNED_SEQ_NO: i64 = -2;
pub const NO_OPS_PERFORMED: i64 = -1;
/// IndexRequest.UNSET_AUTO_GENERATED_TIMESTAMP
pub const UNSET_AUTO_GENERATED_TIMESTAMP: i64 = -1;

const INDEX_FORMAT: u32 = 12; // Translog.Index.FORMAT_REORDERED
const DELETE_FORMAT: u32 = 8; // Translog.Delete.FORMAT_REORDERED
const TYPE_CREATE: u8 = 1;
const TYPE_INDEX: u8 = 2;
const TYPE_DELETE: u8 = 3;
const TYPE_NO_OP: u8 = 4;
const TYPE_BATCH: u8 = 5;

pub type BoxErr = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, Clone, PartialEq)]
pub enum Operation {
    Index {
        /// Uid.encodeId bytes
        uid: Vec<u8>,
        seq_no: i64,
        primary_term: i64,
        version: i64,
        source: Vec<u8>,
        routing: Option<String>,
        auto_generated_id_timestamp: i64,
    },
    Delete {
        uid: Vec<u8>,
        seq_no: i64,
        primary_term: i64,
        version: i64,
    },
    NoOp {
        seq_no: i64,
        primary_term: i64,
        reason: String,
    },
}

impl Operation {
    pub fn seq_no(&self) -> i64 {
        match self {
            Operation::Index { seq_no, .. } | Operation::Delete { seq_no, .. } | Operation::NoOp { seq_no, .. } => *seq_no,
        }
    }

    pub fn primary_term(&self) -> i64 {
        match self {
            Operation::Index { primary_term, .. }
            | Operation::Delete { primary_term, .. }
            | Operation::NoOp { primary_term, .. } => *primary_term,
        }
    }
}

pub fn translog_file_name(generation: i64) -> String {
    format!("{TRANSLOG_FILE_PREFIX}{generation}{TRANSLOG_FILE_SUFFIX}")
}

pub fn commit_checkpoint_file_name(generation: i64) -> String {
    format!("{TRANSLOG_FILE_PREFIX}{generation}{CHECKPOINT_SUFFIX}")
}

/// Checkpoint.emptyTranslogCheckpoint
pub fn empty_checkpoint(offset: i64, generation: i64, global_checkpoint: i64, min_translog_generation: i64) -> Checkpoint {
    Checkpoint {
        offset,
        num_ops: 0,
        generation,
        min_seq_no: NO_OPS_PERFORMED,
        max_seq_no: NO_OPS_PERFORMED,
        global_checkpoint,
        min_translog_generation,
        trimmed_above_seq_no: UNASSIGNED_SEQ_NO,
    }
}

/// StreamOutput.writeString: vint UTF-16 length, then each UTF-16 unit as
/// 1-3 bytes (surrogates encoded one by one, as in CESU-8).
pub fn write_es_string(out: &mut Output, s: &str) {
    let units: Vec<u16> = s.encode_utf16().collect();
    out.write_vint(units.len() as u32);
    for c in units {
        let c = c as u32;
        if c <= 0x7F {
            out.write_u8(c as u8);
        } else if c > 0x07FF {
            out.write_u8((0xE0 | ((c >> 12) & 0x0F)) as u8);
            out.write_u8((0x80 | ((c >> 6) & 0x3F)) as u8);
            out.write_u8((0x80 | (c & 0x3F)) as u8);
        } else {
            out.write_u8((0xC0 | ((c >> 6) & 0x1F)) as u8);
            out.write_u8((0x80 | (c & 0x3F)) as u8);
        }
    }
}

pub fn read_es_string(input: &mut ByteSliceInput) -> Result<String, BoxErr> {
    let n = input.read_vint()? as usize;
    let mut units = Vec::with_capacity(n);
    for _ in 0..n {
        let b = input.read_u8()? as u32;
        let c = match b >> 4 {
            0..=7 => b,
            12 | 13 => ((b & 0x1F) << 6) | (input.read_u8()? as u32 & 0x3F),
            14 => {
                let b2 = input.read_u8()? as u32;
                let b3 = input.read_u8()? as u32;
                ((b & 0x0F) << 12) | ((b2 & 0x3F) << 6) | (b3 & 0x3F)
            }
            _ => return Err(format!("invalid string encoding byte {b:#x}").into()),
        };
        units.push(c as u16);
    }
    Ok(String::from_utf16(&units)?)
}

/// TranslogHeader.write
pub fn header_bytes(translog_uuid: &str, primary_term: i64) -> Vec<u8> {
    let mut out = Output::new();
    out.write_header(TRANSLOG_CODEC, VERSION_PRIMARY_TERM);
    out.write_be_i32(translog_uuid.len() as i32);
    out.write_bytes(translog_uuid.as_bytes());
    out.write_be_i64(primary_term);
    let crc = crc32fast::hash(&out.buf);
    out.write_be_u32(crc);
    out.buf
}

pub struct TranslogHeader {
    pub translog_uuid: String,
    pub primary_term: i64,
    pub size_in_bytes: usize,
}

/// TranslogHeader.read: header, uuid, primary term, checksum; the uuid must
/// match the expected one when given.
pub fn read_header(file: &[u8], expected_uuid: Option<&str>) -> Result<TranslogHeader, BoxErr> {
    let mut input = ByteSliceInput::new(file);
    codec_util::check_header(&mut input, TRANSLOG_CODEC, VERSION_PRIMARY_TERM, VERSION_PRIMARY_TERM)
        .map_err(|e| format!("translog header corrupted: {e}"))?;
    let uuid_len = input.read_be_i32()?;
    if uuid_len <= 0 || uuid_len as usize > file.len() {
        return Err(format!("translog header: bad UUID length {uuid_len}").into());
    }
    let uuid = String::from_utf8(input.read_bytes(uuid_len as usize)?.to_vec())?;
    let primary_term = input.read_be_i64()?;
    let end = input.position();
    let expected = crc32fast::hash(&file[..end]);
    if input.read_be_u32()? != expected {
        return Err("translog header checksum verification failed".into());
    }
    if let Some(want) = expected_uuid {
        if want != uuid {
            return Err(format!(
                "expected shard UUID {want} but got: {uuid} this translog file belongs to a different translog"
            )
            .into());
        }
    }
    Ok(TranslogHeader { translog_uuid: uuid, primary_term, size_in_bytes: input.position() })
}

/// One framed operation as appended to a translog file.
pub fn serialize(op: &Operation) -> Vec<u8> {
    let mut body = Output::new();
    body.write_be_i32(0); // size placeholder
    match op {
        Operation::Index { uid, seq_no, primary_term, version, source, routing, auto_generated_id_timestamp } => {
            body.write_u8(TYPE_INDEX);
            body.write_vint(INDEX_FORMAT);
            body.write_be_i64(*version);
            body.write_be_i64(*seq_no);
            body.write_be_i64(*primary_term);
            body.write_be_i64(*auto_generated_id_timestamp);
            body.write_vint(uid.len() as u32);
            body.write_bytes(uid);
            match routing {
                Some(r) => {
                    body.write_u8(1);
                    write_es_string(&mut body, r);
                }
                None => body.write_u8(0),
            }
            body.write_vint(source.len() as u32);
            body.write_bytes(source);
        }
        Operation::Delete { uid, seq_no, primary_term, version } => {
            body.write_u8(TYPE_DELETE);
            body.write_vint(DELETE_FORMAT);
            body.write_be_i64(*version);
            body.write_be_i64(*seq_no);
            body.write_be_i64(*primary_term);
            body.write_vint(uid.len() as u32);
            body.write_bytes(uid);
        }
        Operation::NoOp { seq_no, primary_term, reason } => {
            body.write_u8(TYPE_NO_OP);
            body.write_be_i64(*seq_no);
            body.write_be_i64(*primary_term);
            write_es_string(&mut body, reason);
        }
    }
    let crc = crc32fast::hash(&body.buf[4..]);
    body.write_be_u32(crc);
    let size = (body.buf.len() - 4) as u32;
    body.buf[..4].copy_from_slice(&size.to_be_bytes());
    body.buf
}

fn read_body(input: &mut ByteSliceInput) -> Result<Operation, BoxErr> {
    let t = input.read_u8()?;
    match t {
        TYPE_CREATE | TYPE_INDEX => {
            let format = input.read_vint()?;
            if format != INDEX_FORMAT as i32 {
                return Err(format!("translog index operation format {format} is not supported").into());
            }
            let version = input.read_be_i64()?;
            let seq_no = input.read_be_i64()?;
            let primary_term = input.read_be_i64()?;
            let auto_generated_id_timestamp = input.read_be_i64()?;
            let uid_len = input.read_vint()? as usize;
            let uid = input.read_bytes(uid_len)?.to_vec();
            let routing = if input.read_u8()? != 0 { Some(read_es_string(input)?) } else { None };
            let source_len = input.read_vint()? as usize;
            let source = input.read_bytes(source_len)?.to_vec();
            Ok(Operation::Index { uid, seq_no, primary_term, version, source, routing, auto_generated_id_timestamp })
        }
        TYPE_DELETE => {
            let format = input.read_vint()?;
            if format != DELETE_FORMAT as i32 {
                return Err(format!("translog delete operation format {format} is not supported").into());
            }
            let version = input.read_be_i64()?;
            let seq_no = input.read_be_i64()?;
            let primary_term = input.read_be_i64()?;
            let uid_len = input.read_vint()? as usize;
            let uid = input.read_bytes(uid_len)?.to_vec();
            Ok(Operation::Delete { uid, seq_no, primary_term, version })
        }
        TYPE_NO_OP => {
            let seq_no = input.read_be_i64()?;
            let primary_term = input.read_be_i64()?;
            let reason = read_es_string(input)?;
            Ok(Operation::NoOp { seq_no, primary_term, reason })
        }
        TYPE_BATCH => Err("translog batch records (synthetic-source batch indexing) are not supported".into()),
        other => Err(format!("no type mapped for [{other}]").into()),
    }
}

/// Translog.readOperation over one framed record starting at `pos`;
/// returns the operation and the position after it.
pub fn read_operation(file: &[u8], pos: usize) -> Result<(Operation, usize), BoxErr> {
    if pos + 4 > file.len() {
        return Err("reached premature end of file, translog is truncated".into());
    }
    let size = i32::from_be_bytes(file[pos..pos + 4].try_into().unwrap());
    if size < 4 {
        return Err(format!("operation size must be at least 4 but was: {size}").into());
    }
    let end = pos + 4 + size as usize;
    if end > file.len() {
        return Err("reached premature end of file, translog is truncated".into());
    }
    let body = &file[pos + 4..end - 4];
    let expected = crc32fast::hash(body);
    let stored = u32::from_be_bytes(file[end - 4..end].try_into().unwrap());
    if expected != stored {
        return Err(format!("checksum verification failed - expected: 0x{expected:x}, got: 0x{stored:x}").into());
    }
    let mut input = ByteSliceInput::new(body);
    let op = read_body(&mut input)?;
    if input.remaining() != 0 {
        return Err("operation has trailing bytes".into());
    }
    Ok((op, end))
}

/// The operations of one generation file, as its checkpoint describes them
/// (`num_ops` records within `offset` bytes).
pub fn read_operations(file: &[u8], ckp: &Checkpoint, expected_uuid: Option<&str>) -> Result<Vec<Operation>, BoxErr> {
    let header = read_header(file, expected_uuid)?;
    let limit = ckp.offset as usize;
    if limit > file.len() {
        return Err(format!("translog file is shorter ({}) than its checkpoint offset ({limit})", file.len()).into());
    }
    let mut pos = header.size_in_bytes;
    let mut ops = Vec::with_capacity(ckp.num_ops.max(0) as usize);
    for _ in 0..ckp.num_ops {
        let (op, next) = read_operation(&file[..limit], pos)?;
        ops.push(op);
        pos = next;
    }
    Ok(ops)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/translog").join(name)).unwrap()
    }

    #[test]
    fn rewrites_an_elasticsearch_translog_byte_for_byte() {
        let tlog = fixture("translog-2.tlog");
        let ckp = crate::translog::read(&fixture("translog.ckp")).unwrap();
        assert_eq!(ckp.num_ops, 8);
        let header = read_header(&tlog, None).unwrap();
        let ops = read_operations(&tlog, &ckp, Some(&header.translog_uuid)).unwrap();
        // ids 1, 2 (routed), auto, 3, 4, auto, 1 again, delete 3
        assert!(matches!(&ops[1], Operation::Index { routing: Some(r), .. } if r == "r1"));
        assert!(matches!(&ops[2], Operation::Index { auto_generated_id_timestamp: t, .. } if *t > 0));
        assert!(matches!(&ops[7], Operation::Delete { version: 2, seq_no: 7, .. }));
        let mut rebuilt = header_bytes(&header.translog_uuid, header.primary_term);
        for op in &ops {
            rebuilt.extend_from_slice(&serialize(op));
        }
        assert_eq!(rebuilt, tlog);
        assert_eq!(crate::translog::write(&ckp), fixture("translog.ckp"));
    }

    #[test]
    fn es_strings_use_utf16_units() {
        let mut out = Output::new();
        write_es_string(&mut out, "r\u{e9}\u{1F600}");
        // 4 UTF-16 units; the surrogate pair takes 3 + 3 bytes
        assert_eq!(out.buf.len(), 1 + 1 + 2 + 6);
        let mut input = ByteSliceInput::new(&out.buf);
        assert_eq!(read_es_string(&mut input).unwrap(), "r\u{e9}\u{1F600}");
        let noop = Operation::NoOp { seq_no: 5, primary_term: 2, reason: "x".into() };
        let bytes = serialize(&noop);
        assert_eq!(bytes.len(), 21 + 2 + 4); // fixed header, reason, checksum
        assert_eq!(read_operation(&bytes, 0).unwrap().0, noop);
    }
}
