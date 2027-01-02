// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/codec/postings/{ES812PostingsFormat,ES812PostingsWriter,
//   ES812SkipWriter,ES812PostingsReader,PForUtil}.java
// Origin license: Apache-2.0 (the files' own headers: Lucene's code with Elastic's modifications;
//   notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// ES812Postings, Elasticsearch's fork of the Lucene 9.0 postings format and
// the default postings format of the time_series, logsdb and columnar index
// modes (index.use_legacy_postings_format): documents in blocks of 128
// PFOR-coded deltas (and freqs), a variable-length tail, multi-level skip
// lists with competitive impacts after a term's documents (.doc);
// positions in 128-value PFOR blocks and a variable-length tail (.pos);
// the terms in a Lucene 9.0 BlockTree dictionary (lucene90_terms_writer).
// Payloads and offsets (.pay) are not written: no field this node maps
// has them (the writer refuses them).
//
// JVM artifacts: the per-term state machine of PushPostingsWriterBase
// (startTerm/startDoc/addPosition/finishDoc/finishTerm over reused buffers)
// becomes one pass over a term's postings; PForUtil's two-per-long decoding
// and its prefix-sum tricks become a plain decode and running sum; the
// reader decodes a term sequentially (no skipping, no impacts) as this
// node's search reads postings whole.

use core_codec_lucene::codec_util::{self, ID_LENGTH};
use core_codec_lucene::field_infos::{FieldInfo, IndexOptions};
use core_codec_lucene::impacts::{write_impacts, CompetitiveImpactAccumulator};
use core_codec_lucene::input::ByteSliceInput;
use core_codec_lucene::multi_level_skip::MultiLevelSkipListWriter;
use core_codec_lucene::output::Output;
use core_codec_lucene::postings::IntBlockTermState;
use core_codec_lucene::positions::TermPositions;
use core_codec_lucene::postings_writer::{IndexOpts, Posting};
use core_codec_lucene::reader::{BoxErr, CodecTerms, PostingsCodec, SegmentHandle};
use core_codec_lucene::segment_writer::FieldPostingsIn;
use core_codec_lucene::{CorruptIndex, Result};

use crate::es_for_util;

pub const CODEC_NAME: &str = "ES812Postings";
pub const TERMS_CODEC: &str = "ES812PostingsWriterTerms";
pub const DOC_CODEC: &str = "ES812PostingsWriterDoc";
pub const POS_CODEC: &str = "ES812PostingsWriterPos";
pub const PAY_CODEC: &str = "ES812PostingsWriterPay";
pub const VERSION_START: i32 = 0;
pub const VERSION_CURRENT: i32 = VERSION_START;
pub const BLOCK_SIZE: usize = es_for_util::BLOCK_SIZE;
const MAX_SKIP_LEVELS: usize = 10;
/// ES812SkipWriter: level 1 every 8 blocks
const SKIP_MULTIPLIER: i32 = 8;

// ---------------- PForUtil ----------------

const MAX_EXCEPTIONS: usize = 7;

/// PackedInts.bitsRequired
fn bits_required(max_value: u64) -> u32 {
    (64 - max_value.leading_zeros()).max(1)
}

/// PForUtil.encode: 128 values bit-packed at the width of all but their
/// (up to 7) largest, whose high bits follow as exceptions; all equal
/// values small enough are one vlong.
pub fn pfor_encode(values: &[u64; BLOCK_SIZE], out: &mut Output) {
    let mut longs = *values;
    // the top MAX_EXCEPTIONS + 1 values (LongHeap)
    let mut top = longs.to_vec();
    top.sort_unstable_by(|a, b| b.cmp(a));
    top.truncate(MAX_EXCEPTIONS + 1);
    let top_value = top[MAX_EXCEPTIONS];
    let max = top[0];
    let max_bits_required = bits_required(max) as i32;
    // the patch is stored on a byte: at most 8 bits fewer
    let patched_bits_required = (bits_required(top_value) as i32).max(max_bits_required - 8) as u32;
    let max_unpatched_value = (1u64 << patched_bits_required) - 1;
    let mut exceptions: Vec<u8> = Vec::new();
    for (i, l) in longs.iter_mut().enumerate() {
        if *l > max_unpatched_value {
            exceptions.push(i as u8);
            exceptions.push((*l >> patched_bits_required) as u8);
            *l &= max_unpatched_value;
        }
    }
    let num_exceptions = exceptions.len() / 2;
    debug_assert!(num_exceptions <= MAX_EXCEPTIONS);
    if longs.iter().all(|l| *l == longs[0]) && max_bits_required <= 8 {
        for i in 0..num_exceptions {
            exceptions[2 * i + 1] = ((exceptions[2 * i + 1] as u64) << patched_bits_required) as u8;
        }
        out.write_u8((num_exceptions << 5) as u8);
        out.write_vlong(longs[0]);
    } else {
        out.write_u8(((num_exceptions << 5) as u32 | patched_bits_required) as u8);
        es_for_util::encode(&mut longs, patched_bits_required, out);
    }
    out.write_bytes(&exceptions);
}

/// PForUtil.decode
pub fn pfor_decode(input: &mut ByteSliceInput, longs: &mut [u64; BLOCK_SIZE]) -> Result<()> {
    let token = input.read_u8()? as u32;
    let bits_per_value = token & 0x1F;
    let num_exceptions = token >> 5;
    if bits_per_value == 0 {
        let v = input.read_vlong()? as u64;
        longs.fill(v);
    } else {
        es_for_util::decode(bits_per_value, input, longs)?;
    }
    for _ in 0..num_exceptions {
        let index = input.read_u8()? as usize;
        let exception = input.read_u8()? as u64;
        longs[index] |= exception << bits_per_value;
    }
    Ok(())
}

// ---------------- ES812SkipWriter ----------------

/// ES812SkipWriter: an entry every block of a term with more than one,
/// holding the last document before it, the file pointers and position
/// buffer offset where the block starts, and the block's competitive
/// impacts (higher levels: those of the blocks they cover).
struct SkipWriter {
    base: MultiLevelSkipListWriter,
    state: SkipState,
}

struct SkipState {
    last_skip_doc: [i32; MAX_SKIP_LEVELS],
    last_skip_doc_pointer: [u64; MAX_SKIP_LEVELS],
    last_skip_pos_pointer: [u64; MAX_SKIP_LEVELS],
    last_skip_pay_pointer: [u64; MAX_SKIP_LEVELS],
    cur_doc: i32,
    cur_doc_pointer: u64,
    cur_pos_pointer: u64,
    cur_pay_pointer: u64,
    cur_pos_buffer_upto: usize,
    cur_payload_byte_upto: usize,
    cur_competitive_freq_norms: Vec<CompetitiveImpactAccumulator>,
    field_has_positions: bool,
    field_has_offsets: bool,
    field_has_payloads: bool,
    /// whether the skip lists of the current term were started (they are
    /// only for terms of more than one block: most terms never start them)
    initialized: bool,
    last_doc_fp: u64,
    last_pos_fp: u64,
    last_pay_fp: u64,
}

impl SkipWriter {
    fn new(max_doc: i32) -> Self {
        Self {
            base: MultiLevelSkipListWriter::new(BLOCK_SIZE as i32, SKIP_MULTIPLIER, MAX_SKIP_LEVELS, max_doc),
            state: SkipState {
                last_skip_doc: [0; MAX_SKIP_LEVELS],
                last_skip_doc_pointer: [0; MAX_SKIP_LEVELS],
                last_skip_pos_pointer: [0; MAX_SKIP_LEVELS],
                last_skip_pay_pointer: [0; MAX_SKIP_LEVELS],
                cur_doc: 0,
                cur_doc_pointer: 0,
                cur_pos_pointer: 0,
                cur_pay_pointer: 0,
                cur_pos_buffer_upto: 0,
                cur_payload_byte_upto: 0,
                cur_competitive_freq_norms: (0..MAX_SKIP_LEVELS).map(|_| CompetitiveImpactAccumulator::new()).collect(),
                field_has_positions: false,
                field_has_offsets: false,
                field_has_payloads: false,
                initialized: false,
                last_doc_fp: 0,
                last_pos_fp: 0,
                last_pay_fp: 0,
            },
        }
    }

    fn set_field(&mut self, field_has_positions: bool, field_has_offsets: bool, field_has_payloads: bool) {
        self.state.field_has_positions = field_has_positions;
        self.state.field_has_offsets = field_has_offsets;
        self.state.field_has_payloads = field_has_payloads;
    }

    /// resetSkip: remembers where the term starts; the lists themselves
    /// are started lazily.
    fn reset_skip(&mut self, doc_fp: u64, pos_fp: u64, pay_fp: u64) {
        let s = &mut self.state;
        s.last_doc_fp = doc_fp;
        if s.field_has_positions {
            s.last_pos_fp = pos_fp;
            if s.field_has_offsets || s.field_has_payloads {
                s.last_pay_fp = pay_fp;
            }
        }
        if s.initialized {
            s.cur_competitive_freq_norms.iter_mut().for_each(CompetitiveImpactAccumulator::clear);
        }
        s.initialized = false;
    }

    fn init_skip(&mut self) {
        if !self.state.initialized {
            self.base.reset_skip();
            let s = &mut self.state;
            s.last_skip_doc = [0; MAX_SKIP_LEVELS];
            s.last_skip_doc_pointer = [s.last_doc_fp; MAX_SKIP_LEVELS];
            if s.field_has_positions {
                s.last_skip_pos_pointer = [s.last_pos_fp; MAX_SKIP_LEVELS];
                if s.field_has_offsets || s.field_has_payloads {
                    s.last_skip_pay_pointer = [s.last_pay_fp; MAX_SKIP_LEVELS];
                }
            }
            s.initialized = true;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn buffer_skip(
        &mut self,
        doc: i32,
        competitive_freq_norms: &CompetitiveImpactAccumulator,
        num_docs: i32,
        pos_fp: u64,
        pay_fp: u64,
        pos_buffer_upto: usize,
        payload_byte_upto: usize,
        doc_fp: u64,
    ) {
        self.init_skip();
        let s = &mut self.state;
        s.cur_doc = doc;
        s.cur_doc_pointer = doc_fp;
        s.cur_pos_pointer = pos_fp;
        s.cur_pay_pointer = pay_fp;
        s.cur_pos_buffer_upto = pos_buffer_upto;
        s.cur_payload_byte_upto = payload_byte_upto;
        s.cur_competitive_freq_norms[0].add_all(competitive_freq_norms);
        let number_of_skip_levels = self.base.number_of_skip_levels;
        self.base.buffer_skip(num_docs, &mut |level, buffer| s.write_skip_data(level, buffer, number_of_skip_levels));
    }

    fn write_skip(&self, doc_out: &mut Output) -> u64 {
        self.base.write_skip(doc_out)
    }
}

impl SkipState {
    fn write_skip_data(&mut self, level: usize, skip_buffer: &mut Output, number_of_skip_levels: usize) {
        let delta = self.cur_doc - self.last_skip_doc[level];
        skip_buffer.write_vint(delta as u32);
        self.last_skip_doc[level] = self.cur_doc;
        skip_buffer.write_vlong(self.cur_doc_pointer - self.last_skip_doc_pointer[level]);
        self.last_skip_doc_pointer[level] = self.cur_doc_pointer;
        if self.field_has_positions {
            skip_buffer.write_vlong(self.cur_pos_pointer - self.last_skip_pos_pointer[level]);
            self.last_skip_pos_pointer[level] = self.cur_pos_pointer;
            skip_buffer.write_vint(self.cur_pos_buffer_upto as u32);
            if self.field_has_payloads {
                skip_buffer.write_vint(self.cur_payload_byte_upto as u32);
            }
            if self.field_has_offsets || self.field_has_payloads {
                skip_buffer.write_vlong(self.cur_pay_pointer - self.last_skip_pay_pointer[level]);
                self.last_skip_pay_pointer[level] = self.cur_pay_pointer;
            }
        }
        let (lower, upper) = self.cur_competitive_freq_norms.split_at_mut(level + 1);
        let competitive_freq_norms = &mut lower[level];
        if level + 1 < number_of_skip_levels {
            upper[0].add_all(competitive_freq_norms);
        }
        let mut freq_norm_out = Output::new();
        write_impacts(&competitive_freq_norms.competitive_freq_norm_pairs(), &mut freq_norm_out);
        skip_buffer.write_vint(freq_norm_out.len() as u32);
        skip_buffer.write_bytes(&freq_norm_out.buf);
        competitive_freq_norms.clear();
    }
}

// ---------------- ES812PostingsWriter ----------------

/// ES812PostingsWriter over the .doc, .pos and .pay files of a segment
/// suffix.
pub struct PostingsWriter<'a> {
    doc_out: &'a mut Output,
    pos_out: Option<&'a mut Output>,
    pay_out: Option<&'a mut Output>,
    skip_writer: SkipWriter,
    write_freqs: bool,
    write_positions: bool,
    write_offsets: bool,
    write_payloads: bool,
    /// the start of the last term's positions and payloads/offsets (kept,
    /// as Java does, for fields without them)
    pos_start_fp: u64,
    pay_start_fp: u64,
    /// lastBlockPayFP: where .pay stood after the last full doc block (set
    /// whenever the segment has a .pay)
    last_block_pay_fp: u64,
}

impl<'a> PostingsWriter<'a> {
    /// `pos_out`: the .pos file, present when any field of the segment has
    /// positions (FieldInfos.hasProx); `pay_out` the .pay file, present
    /// when one also has offsets or payloads.
    pub fn new(doc_out: &'a mut Output, pos_out: Option<&'a mut Output>, pay_out: Option<&'a mut Output>, max_doc: i32) -> Self {
        Self {
            doc_out,
            pos_out,
            pay_out,
            skip_writer: SkipWriter::new(max_doc),
            write_freqs: false,
            write_positions: false,
            write_offsets: false,
            write_payloads: false,
            pos_start_fp: 0,
            pay_start_fp: 0,
            last_block_pay_fp: 0,
        }
    }

    /// setField (PushPostingsWriterBase.setField: the index options, and
    /// FieldInfo.hasPayloads; and the skip writer's).
    pub fn set_field(&mut self, opts: IndexOpts, payloads: bool) {
        self.write_freqs = opts >= IndexOpts::Freqs;
        self.write_positions = opts >= IndexOpts::Positions;
        self.write_offsets = opts >= IndexOpts::Offsets;
        self.write_payloads = payloads;
        assert!(!self.write_positions || self.pos_out.is_some(), "positions need a .pos output");
        assert!(!(self.write_offsets || self.write_payloads) || self.pay_out.is_some(), "offsets and payloads need a .pay output");
        self.skip_writer.set_field(self.write_positions, self.write_offsets, self.write_payloads);
    }

    /// PushPostingsWriterBase.writeTerm: one term's postings (documents
    /// ascending; positions, with offsets and payloads, for a positional
    /// field), its state.
    pub fn write_term(&mut self, postings: &[Posting]) -> IntBlockTermState {
        assert!(!postings.is_empty(), "a term without documents");
        // startTerm
        let doc_start_fp = self.doc_out.len();
        if self.write_positions {
            self.pos_start_fp = self.pos_out.as_ref().expect("checked").len();
            if self.write_payloads || self.write_offsets {
                self.pay_start_fp = self.pay_out.as_ref().expect("checked").len();
            }
        }
        let pos_len = self.pos_out.as_ref().map_or(0, |p| p.len());
        let pay_len = self.pay_out.as_ref().map_or(0, |p| p.len());
        self.skip_writer.reset_skip(doc_start_fp, pos_len, pay_len);
        let mut competitive_freq_norm_accumulator = CompetitiveImpactAccumulator::new();
        let mut last_doc_id = 0i32;
        let mut last_block_doc_id = -1i32;
        let mut last_block_pos_fp = 0u64;
        let mut last_block_pos_buffer_upto = 0usize;
        let mut last_block_payload_byte_upto = 0usize;
        let mut doc_delta_buffer = [0u64; BLOCK_SIZE];
        let mut freq_buffer = [0u64; BLOCK_SIZE];
        let mut doc_buffer_upto = 0usize;
        let mut doc_count = 0i32;
        let mut pos_delta_buffer = [0u64; BLOCK_SIZE];
        let mut payload_length_buffer = [0u64; BLOCK_SIZE];
        let mut offset_start_delta_buffer = [0u64; BLOCK_SIZE];
        let mut offset_length_buffer = [0u64; BLOCK_SIZE];
        // payloadBytes up to payloadByteUpto (JVM artifact: the growing
        // array becomes a Vec truncated where Java resets the count)
        let mut payload_bytes: Vec<u8> = Vec::new();
        let mut pos_buffer_upto = 0usize;
        let mut total_term_freq = 0i64;

        for p in postings {
            // startDoc: a new document after a full block writes the
            // block's skip entry
            if last_block_doc_id != -1 && doc_buffer_upto == 0 {
                let doc_fp = self.doc_out.len();
                self.skip_writer.buffer_skip(
                    last_block_doc_id,
                    &competitive_freq_norm_accumulator,
                    doc_count,
                    last_block_pos_fp,
                    self.last_block_pay_fp,
                    last_block_pos_buffer_upto,
                    last_block_payload_byte_upto,
                    doc_fp,
                );
                competitive_freq_norm_accumulator.clear();
            }
            let doc_delta = p.doc - last_doc_id;
            assert!(p.doc >= 0 && (doc_count == 0 || doc_delta > 0), "docs out of order ({} <= {last_doc_id})", p.doc);
            doc_delta_buffer[doc_buffer_upto] = doc_delta as u64;
            if self.write_freqs {
                freq_buffer[doc_buffer_upto] = p.freq as u64;
                total_term_freq += p.freq as i64;
            }
            doc_buffer_upto += 1;
            doc_count += 1;
            if doc_buffer_upto == BLOCK_SIZE {
                pfor_encode(&doc_delta_buffer, self.doc_out);
                if self.write_freqs {
                    pfor_encode(&freq_buffer, self.doc_out);
                }
            }
            last_doc_id = p.doc;
            competitive_freq_norm_accumulator.add(if self.write_freqs { p.freq } else { 1 }, p.norm);
            // addPosition, each position's delta from the document's last
            // (and its start offset's from the last start offset)
            if self.write_positions {
                assert_eq!(p.positions.len(), p.freq as usize, "a position per occurrence");
                let mut last_position = 0i32;
                let mut last_start_offset = 0i32;
                for (i, &position) in p.positions.iter().enumerate() {
                    assert!(position >= 0, "position={position} is < 0");
                    pos_delta_buffer[pos_buffer_upto] = (position - last_position) as u64;
                    if self.write_payloads {
                        let payload = p.payloads.get(i).map_or(&[][..], Vec::as_slice);
                        payload_length_buffer[pos_buffer_upto] = payload.len() as u64;
                        payload_bytes.extend_from_slice(payload);
                    }
                    if self.write_offsets {
                        let (start, end) = p.offsets[i];
                        assert!(start >= last_start_offset && end >= start, "offsets out of order");
                        offset_start_delta_buffer[pos_buffer_upto] = (start - last_start_offset) as u64;
                        offset_length_buffer[pos_buffer_upto] = (end - start) as u64;
                        last_start_offset = start;
                    }
                    pos_buffer_upto += 1;
                    last_position = position;
                    if pos_buffer_upto == BLOCK_SIZE {
                        pfor_encode(&pos_delta_buffer, self.pos_out.as_mut().expect("checked"));
                        let pay_out = self.pay_out.as_mut();
                        if self.write_payloads {
                            let pay_out = pay_out.expect("checked");
                            pfor_encode(&payload_length_buffer, pay_out);
                            pay_out.write_vint(payload_bytes.len() as u32);
                            pay_out.write_bytes(&payload_bytes);
                            payload_bytes.clear();
                            if self.write_offsets {
                                pfor_encode(&offset_start_delta_buffer, pay_out);
                                pfor_encode(&offset_length_buffer, pay_out);
                            }
                        } else if self.write_offsets {
                            let pay_out = pay_out.expect("checked");
                            pfor_encode(&offset_start_delta_buffer, pay_out);
                            pfor_encode(&offset_length_buffer, pay_out);
                        }
                        pos_buffer_upto = 0;
                    }
                }
            }
            // finishDoc
            if doc_buffer_upto == BLOCK_SIZE {
                last_block_doc_id = last_doc_id;
                if let Some(pos_out) = &self.pos_out {
                    if let Some(pay_out) = &self.pay_out {
                        self.last_block_pay_fp = pay_out.len();
                    }
                    last_block_pos_fp = pos_out.len();
                    last_block_pos_buffer_upto = pos_buffer_upto;
                    last_block_payload_byte_upto = payload_bytes.len();
                }
                doc_buffer_upto = 0;
            }
        }

        // finishTerm
        let doc_freq = doc_count;
        let singleton_doc_id = if doc_freq == 1 {
            // pulsed into the terms dictionary; the freq is the total
            doc_delta_buffer[0] as i32
        } else {
            for i in 0..doc_buffer_upto {
                let doc_delta = doc_delta_buffer[i] as u32;
                let freq = freq_buffer[i] as u32;
                if !self.write_freqs {
                    self.doc_out.write_vint(doc_delta);
                } else if freq == 1 {
                    self.doc_out.write_vint((doc_delta << 1) | 1);
                } else {
                    self.doc_out.write_vint(doc_delta << 1);
                    self.doc_out.write_vint(freq);
                }
            }
            -1
        };
        let last_pos_block_offset = if self.write_positions {
            let pos_out = self.pos_out.as_mut().expect("checked");
            let offset =
                if total_term_freq > BLOCK_SIZE as i64 { (pos_out.len() - self.pos_start_fp) as i64 } else { -1 };
            // the remaining positions as vInts: with payloads, the delta
            // shifted left, the low bit set when a new payload length
            // follows, then the payload's bytes; with offsets, the start
            // delta shifted left, the low bit set when a new length follows
            let mut last_payload_length = -1i64;
            let mut last_offset_length = -1i64;
            let mut payload_bytes_read_upto = 0usize;
            for i in 0..pos_buffer_upto {
                let pos_delta = pos_delta_buffer[i] as u32;
                if self.write_payloads {
                    let payload_length = payload_length_buffer[i] as usize;
                    if payload_length as i64 != last_payload_length {
                        last_payload_length = payload_length as i64;
                        pos_out.write_vint((pos_delta << 1) | 1);
                        pos_out.write_vint(payload_length as u32);
                    } else {
                        pos_out.write_vint(pos_delta << 1);
                    }
                    if payload_length != 0 {
                        pos_out.write_bytes(&payload_bytes[payload_bytes_read_upto..payload_bytes_read_upto + payload_length]);
                        payload_bytes_read_upto += payload_length;
                    }
                } else {
                    pos_out.write_vint(pos_delta);
                }
                if self.write_offsets {
                    let delta = offset_start_delta_buffer[i] as u32;
                    let length = offset_length_buffer[i] as i64;
                    if length == last_offset_length {
                        pos_out.write_vint(delta << 1);
                    } else {
                        pos_out.write_vint((delta << 1) | 1);
                        pos_out.write_vint(length as u32);
                        last_offset_length = length;
                    }
                }
            }
            offset
        } else {
            -1
        };
        let skip_offset = if doc_count > BLOCK_SIZE as i32 {
            (self.skip_writer.write_skip(self.doc_out) - doc_start_fp) as i64
        } else {
            -1
        };
        IntBlockTermState {
            doc_freq,
            total_term_freq: if self.write_freqs { total_term_freq } else { -1 },
            doc_start_fp: doc_start_fp as i64,
            pos_start_fp: self.pos_start_fp as i64,
            pay_start_fp: self.pay_start_fp as i64,
            singleton_doc_id,
            last_pos_block_offset,
            skip_offset,
        }
    }
}

/// ES812PostingsWriter.encodeTerm, with the state of the previous term of
/// the block.
pub struct TermEncoder {
    write_positions: bool,
    /// the field writes offsets or payloads (their .pay pointer)
    write_pay: bool,
    last: IntBlockTermState,
}

fn empty_state() -> IntBlockTermState {
    IntBlockTermState { singleton_doc_id: -1, last_pos_block_offset: -1, skip_offset: -1, ..Default::default() }
}

impl TermEncoder {
    pub fn new(opts: IndexOpts, payloads: bool) -> Self {
        let write_positions = opts >= IndexOpts::Positions;
        Self { write_positions, write_pay: write_positions && (opts >= IndexOpts::Offsets || payloads), last: empty_state() }
    }

    pub fn encode_term(&mut self, out: &mut Output, state: &IntBlockTermState, absolute: bool) {
        if absolute {
            self.last = empty_state();
        }
        let last = &self.last;
        if last.singleton_doc_id != -1 && state.singleton_doc_id != -1 && state.doc_start_fp == last.doc_start_fp {
            // runs of rare terms (IDs) keep the .doc pointer: the delta of
            // their (often increasing) documents instead
            let delta = state.singleton_doc_id as i64 - last.singleton_doc_id as i64;
            let zig_zag = ((delta << 1) ^ (delta >> 63)) as u64;
            out.write_vlong((zig_zag << 1) | 0x01);
        } else {
            out.write_vlong(((state.doc_start_fp - last.doc_start_fp) as u64) << 1);
            if state.singleton_doc_id != -1 {
                out.write_vint(state.singleton_doc_id as u32);
            }
        }
        if self.write_positions {
            out.write_vlong((state.pos_start_fp - last.pos_start_fp) as u64);
            if self.write_pay {
                out.write_vlong((state.pay_start_fp - last.pay_start_fp) as u64);
            }
            if state.last_pos_block_offset != -1 {
                out.write_vlong(state.last_pos_block_offset as u64);
            }
        }
        if state.skip_offset != -1 {
            out.write_vlong(state.skip_offset as u64);
        }
        self.last = state.clone();
    }
}

/// The files of one ES812Postings suffix.
pub struct PostingsGroup {
    pub doc: Vec<u8>,
    pub pos: Option<Vec<u8>>,
    /// .pay: a segment with positions whose fields (any format's) have
    /// offsets or payloads (only its header and footer when the fields
    /// written here have neither)
    pub pay: Option<Vec<u8>>,
    pub tim: Vec<u8>,
    pub tip: Vec<u8>,
    pub tmd: Vec<u8>,
}

/// ES812PostingsFormat.fieldsConsumer over the fields of a segment suffix
/// (field-name order; only fields with terms reach it), `segment_has_prox`
/// telling whether any field of the segment has positions (the .pos file
/// exists then), `segment_has_pay` whether any has offsets or payloads
/// (state.fieldInfos.hasPayloads() || hasOffsets(): the .pay file exists
/// then, the segment-wide FieldInfos deciding, as a completion field in
/// its own format does).
pub fn write_group(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    max_doc: i32,
    fields: &[(i32, FieldPostingsIn)],
    segment_has_prox: bool,
    segment_has_pay: bool,
) -> PostingsGroup {
    let mut doc_out = Output::new();
    doc_out.write_index_header(DOC_CODEC, VERSION_CURRENT, seg_id, suffix);
    let mut pos_out = segment_has_prox.then(|| {
        let mut p = Output::new();
        p.write_index_header(POS_CODEC, VERSION_CURRENT, seg_id, suffix);
        p
    });
    let mut pay_out = (segment_has_prox && segment_has_pay).then(|| {
        let mut p = Output::new();
        p.write_index_header(PAY_CODEC, VERSION_CURRENT, seg_id, suffix);
        p
    });
    let mut terms_writer = crate::lucene90_terms_writer::BlockTreeTermsWriter::new(seg_id, suffix, &|meta| {
        // ES812PostingsWriter.init
        meta.write_index_header(TERMS_CODEC, VERSION_CURRENT, seg_id, suffix);
        meta.write_vint(BLOCK_SIZE as u32);
    });
    {
        let mut postings_writer = PostingsWriter::new(&mut doc_out, pos_out.as_mut(), pay_out.as_mut(), max_doc);
        for (field, input) in fields.iter().filter(|(_, input)| !input.terms.is_empty()) {
            postings_writer.set_field(input.opts, input.payloads);
            let mut terms = Vec::with_capacity(input.terms.len());
            let mut docs_seen = std::collections::BTreeSet::new();
            for (term, postings) in &input.terms {
                docs_seen.extend(postings.iter().map(|p| p.doc));
                terms.push((term.clone(), postings_writer.write_term(postings)));
            }
            let index_options = match input.opts {
                IndexOpts::Docs => IndexOptions::Docs,
                IndexOpts::Freqs => IndexOptions::DocsAndFreqs,
                IndexOpts::Positions => IndexOptions::DocsAndFreqsAndPositions,
                IndexOpts::Offsets => IndexOptions::DocsAndFreqsAndPositionsAndOffsets,
            };
            let mut encoder = TermEncoder::new(input.opts, input.payloads);
            terms_writer.write_field(*field, index_options, terms, docs_seen.len() as u32, &mut |out, state, absolute| {
                encoder.encode_term(out, state, absolute)
            });
        }
    }
    doc_out.write_footer();
    if let Some(p) = pos_out.as_mut() {
        p.write_footer();
    }
    if let Some(p) = pay_out.as_mut() {
        p.write_footer();
    }
    let (tim, tip, tmd) = terms_writer.finish();
    PostingsGroup { doc: doc_out.buf, pos: pos_out.map(|p| p.buf), pay: pay_out.map(|p| p.buf), tim, tip, tmd }
}

// ---------------- ES812PostingsReader ----------------

fn has_positions(o: IndexOptions) -> bool {
    matches!(o, IndexOptions::DocsAndFreqsAndPositions | IndexOptions::DocsAndFreqsAndPositionsAndOffsets)
}

/// ES812PostingsReader.decodeTerm
pub fn decode_term(meta: &mut ByteSliceInput, info: &FieldInfo, state: &mut IntBlockTermState, absolute: bool) -> Result<()> {
    let field_has_positions = has_positions(info.index_options);
    let field_has_offsets = info.index_options == IndexOptions::DocsAndFreqsAndPositionsAndOffsets;
    if absolute {
        state.doc_start_fp = 0;
        state.pos_start_fp = 0;
        state.pay_start_fp = 0;
    }
    let l = meta.read_vlong()?;
    if l & 0x01 == 0 {
        state.doc_start_fp += (l as u64 >> 1) as i64;
        state.singleton_doc_id = if state.doc_freq == 1 { meta.read_vint()? } else { -1 };
    } else {
        if absolute || state.singleton_doc_id == -1 {
            return Err(CorruptIndex::msg(meta.position(), "a singleton delta without a previous singleton"));
        }
        let z = l as u64 >> 1;
        state.singleton_doc_id += (((z >> 1) as i64) ^ -((z & 1) as i64)) as i32;
    }
    if field_has_positions {
        state.pos_start_fp += meta.read_vlong()?;
        if field_has_offsets || info.store_payloads {
            state.pay_start_fp += meta.read_vlong()?;
        }
        state.last_pos_block_offset =
            if state.total_term_freq > BLOCK_SIZE as i64 { meta.read_vlong()? } else { -1 };
    }
    state.skip_offset = if state.doc_freq > BLOCK_SIZE as i32 { meta.read_vlong()? } else { -1 };
    Ok(())
}

/// The documents and freqs of a term, sequentially (BlockDocsEnum's
/// refills: PFOR blocks, then the variable-length tail; the skip data
/// after them is not needed).
pub fn read_postings(doc: &[u8], info: &FieldInfo, state: &IntBlockTermState) -> Result<Vec<(i32, i32)>> {
    let index_has_freq = !matches!(info.index_options, IndexOptions::None | IndexOptions::Docs);
    if state.doc_freq == 1 {
        let freq = if index_has_freq { state.total_term_freq as i32 } else { 1 };
        return Ok(vec![(state.singleton_doc_id, freq)]);
    }
    let mut input = ByteSliceInput::new(doc);
    input.seek(state.doc_start_fp as usize)?;
    let mut out = Vec::with_capacity(state.doc_freq.max(0) as usize);
    let mut accum = 0i64;
    let mut left = state.doc_freq as usize;
    let mut docs = [0u64; BLOCK_SIZE];
    let mut freqs = [0u64; BLOCK_SIZE];
    while left >= BLOCK_SIZE {
        pfor_decode(&mut input, &mut docs)?;
        if index_has_freq {
            pfor_decode(&mut input, &mut freqs)?;
        }
        for i in 0..BLOCK_SIZE {
            accum += docs[i] as i64;
            out.push((accum as i32, if index_has_freq { freqs[i] as i32 } else { 1 }));
        }
        left -= BLOCK_SIZE;
    }
    // readVIntBlock
    for _ in 0..left {
        let (delta, freq) = if index_has_freq {
            let code = input.read_vint()? as u32;
            let freq = if code & 1 != 0 { 1 } else { input.read_vint()? };
            ((code >> 1) as i64, freq)
        } else {
            (input.read_vint()? as u32 as i64, 1)
        };
        accum += delta;
        out.push((accum as i32, freq));
    }
    Ok(out)
}

/// The positions of a term in each of its documents (`plist`), from its
/// PFOR blocks and variable-length tail in .pos.
pub fn read_positions(
    pos: &[u8],
    info: &FieldInfo,
    state: &IntBlockTermState,
    plist: &[(i32, i32)],
) -> Result<Vec<Vec<i32>>> {
    if info.index_options == IndexOptions::DocsAndFreqsAndPositionsAndOffsets || info.store_payloads {
        return Err(CorruptIndex::msg(0, format!("the positions of field [{}] need its .pay file", info.name)));
    }
    Ok(read_term_positions(pos, None, info, state, plist)?.positions)
}

/// The positions of a term in each of its documents (`plist`) with their
/// payloads and offsets (ES812PostingsReader's EverythingEnum, read in
/// order): full blocks of position deltas in .pos, each block's payload
/// lengths, payload bytes and offsets in .pay; the tail as vInts in .pos
/// (a delta shifted left with the low bit flagging a new payload length,
/// then the payload's bytes; a start offset delta shifted left with the
/// low bit flagging a new length). Positions and start offsets restart
/// from 0 in each document.
pub fn read_term_positions(
    pos: &[u8],
    pay: Option<&[u8]>,
    info: &FieldInfo,
    state: &IntBlockTermState,
    plist: &[(i32, i32)],
) -> Result<TermPositions> {
    if !has_positions(info.index_options) {
        return Err(CorruptIndex::msg(0, "field has no positions"));
    }
    let has_offsets = info.index_options == IndexOptions::DocsAndFreqsAndPositionsAndOffsets;
    let has_payloads = info.store_payloads;
    let mut input = ByteSliceInput::new(pos);
    input.seek(state.pos_start_fp as usize)?;
    let mut pay = match (has_offsets || has_payloads, pay) {
        (true, Some(p)) => {
            let mut i = ByteSliceInput::new(p);
            i.seek(state.pay_start_fp as usize)?;
            Some(i)
        }
        (true, None) => return Err(CorruptIndex::msg(0, "a field with offsets or payloads needs its .pay file")),
        (false, _) => None,
    };
    let total = state.total_term_freq.max(0) as usize;
    let mut deltas: Vec<u64> = Vec::with_capacity(total);
    let mut payloads: Vec<Vec<u8>> = Vec::new();
    let mut start_deltas: Vec<u64> = Vec::new();
    let mut lengths: Vec<u64> = Vec::new();
    let mut block = [0u64; BLOCK_SIZE];
    for _ in 0..total / BLOCK_SIZE {
        pfor_decode(&mut input, &mut block)?;
        deltas.extend_from_slice(&block);
        if has_payloads {
            let pay = pay.as_mut().expect("pay");
            let mut payload_lengths = [0u64; BLOCK_SIZE];
            pfor_decode(pay, &mut payload_lengths)?;
            let num_bytes = pay.read_vint()? as usize;
            let bytes = pay.read_bytes(num_bytes)?;
            let mut at = 0usize;
            for len in payload_lengths {
                let end = at + len as usize;
                let payload = bytes.get(at..end).ok_or_else(|| CorruptIndex::msg(0, "payload lengths past their bytes"))?;
                payloads.push(payload.to_vec());
                at = end;
            }
        }
        if has_offsets {
            let pay = pay.as_mut().expect("pay");
            pfor_decode(pay, &mut block)?;
            start_deltas.extend_from_slice(&block);
            pfor_decode(pay, &mut block)?;
            lengths.extend_from_slice(&block);
        }
    }
    let mut payload_length = 0usize;
    let mut length = 0u64;
    for _ in 0..total % BLOCK_SIZE {
        if has_payloads {
            let code = input.read_vint()? as u32;
            if code & 1 != 0 {
                payload_length = input.read_vint()? as u32 as usize;
            }
            deltas.push(u64::from(code >> 1));
            payloads.push(input.read_bytes(payload_length)?.to_vec());
        } else {
            deltas.push(input.read_vint()? as u32 as u64);
        }
        if has_offsets {
            let code = input.read_vint()? as u32;
            if code & 1 != 0 {
                length = input.read_vint()? as u32 as u64;
            }
            start_deltas.push(u64::from(code >> 1));
            lengths.push(length);
        }
    }
    let mut out = TermPositions { positions: Vec::with_capacity(plist.len()), payloads: Vec::new(), offsets: Vec::new() };
    let mut idx = 0usize;
    let mut payload_iter = payloads.into_iter();
    for &(_, freq) in plist {
        let freq = freq.max(0) as usize;
        let (mut position, mut start) = (0i64, 0i64);
        let mut positions = Vec::with_capacity(freq);
        let mut doc_payloads = Vec::with_capacity(if has_payloads { freq } else { 0 });
        let mut offsets = Vec::with_capacity(if has_offsets { freq } else { 0 });
        for _ in 0..freq {
            let delta = *deltas.get(idx).ok_or_else(|| CorruptIndex::msg(0, "fewer positions than occurrences"))?;
            position += delta as i64;
            positions.push(position as i32);
            if has_payloads {
                doc_payloads.push(payload_iter.next().ok_or_else(|| CorruptIndex::msg(0, "fewer payloads than positions"))?);
            }
            if has_offsets {
                start += start_deltas[idx] as i64;
                offsets.push((start as i32, (start + lengths[idx] as i64) as i32));
            }
            idx += 1;
        }
        out.positions.push(positions);
        out.payloads.push(doc_payloads);
        out.offsets.push(offsets);
    }
    Ok(out)
}

/// ES812PostingsFormat.fieldsProducer as the segment reader asks it.
#[derive(Debug)]
pub struct Es812Reader;

pub static READER: Es812Reader = Es812Reader;

fn check_file(file: &[u8], codec: &str, seg_id: &[u8; ID_LENGTH], suffix: &str) -> Result<()> {
    codec_util::check_footer(file)?;
    let mut input = ByteSliceInput::new(file);
    codec_util::check_index_header(&mut input, codec, VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)?;
    Ok(())
}

/// The terms of one field of an ES812 suffix: its dictionary's metadata
/// and every term's state.
pub fn read_terms(
    tmd: &[u8],
    tim: &[u8],
    tip: &[u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    max_doc: i32,
    info: &FieldInfo,
    lookup: &dyn Fn(i32) -> Option<IndexOptions>,
) -> Result<Option<(core_codec_lucene::lucene90_terms::FieldTerms, Vec<core_codec_lucene::terms::TermEntry>)>> {
    use core_codec_lucene::lucene90_terms as l90;
    let meta = l90::read_terms_meta(
        tmd,
        seg_id,
        suffix,
        max_doc,
        &|input| {
            codec_util::check_index_header(input, TERMS_CODEC, VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)?;
            let block_size = input.read_vint()?;
            if block_size != BLOCK_SIZE as i32 {
                return Err(CorruptIndex::msg(
                    input.position(),
                    format!("index-time BLOCK_SIZE ({block_size}) != read-time BLOCK_SIZE ({BLOCK_SIZE})"),
                ));
            }
            Ok(())
        },
        lookup,
    )?;
    l90::check_terms_file(tim, false, &meta, seg_id, suffix)?;
    l90::check_terms_file(tip, true, &meta, seg_id, suffix)?;
    let Some(field) = meta.fields.into_iter().find(|f| f.field_number == info.number) else {
        return Ok(None);
    };
    let mut entries = Vec::new();
    core_codec_lucene::terms::enumerate_terms_with(tim, field.root_block_fp, info, decode_term, &mut entries)?;
    Ok(Some((field, entries)))
}

impl PostingsCodec for Es812Reader {
    fn read_field(&self, seg: &SegmentHandle, suffix: &str, info: &FieldInfo) -> std::result::Result<Option<CodecTerms>, BoxErr> {
        let tmd = seg.load(&format!("_{suffix}.tmd"))?;
        let tim = seg.load(&format!("_{suffix}.tim"))?;
        let tip = seg.load(&format!("_{suffix}.tip"))?;
        let lookup = |n: i32| seg.fields.iter().find(|f| f.number == n).map(|f| f.index_options);
        let Some((field, entries)) = read_terms(&tmd, &tim, &tip, &seg.seg_id, suffix, seg.max_doc, info, &lookup)? else {
            return Ok(None);
        };
        Ok(Some(CodecTerms {
            terms: entries.into_iter().map(|e| (e.term, e.state)).collect(),
            doc_count: field.doc_count as u64,
            sum_total_term_freq: field.sum_total_term_freq as u64,
            sum_doc_freq: field.sum_doc_freq as u64,
        }))
    }

    fn check_doc_file(&self, doc: &[u8], seg_id: &[u8; ID_LENGTH], suffix: &str) -> std::result::Result<(), BoxErr> {
        Ok(check_file(doc, DOC_CODEC, seg_id, suffix)?)
    }

    fn check_pos_file(&self, pos: &[u8], seg_id: &[u8; ID_LENGTH], suffix: &str) -> std::result::Result<(), BoxErr> {
        Ok(check_file(pos, POS_CODEC, seg_id, suffix)?)
    }

    fn postings(&self, doc: &[u8], info: &FieldInfo, state: &IntBlockTermState) -> std::result::Result<Vec<(i32, i32)>, BoxErr> {
        Ok(read_postings(doc, info, state)?)
    }

    fn positions(
        &self,
        pos: &[u8],
        info: &FieldInfo,
        state: &IntBlockTermState,
        plist: &[(i32, i32)],
    ) -> std::result::Result<Vec<Vec<i32>>, BoxErr> {
        Ok(read_positions(pos, info, state, plist)?)
    }

    fn check_pay_file(&self, pay: &[u8], seg_id: &[u8; ID_LENGTH], suffix: &str) -> std::result::Result<(), BoxErr> {
        Ok(check_file(pay, PAY_CODEC, seg_id, suffix)?)
    }

    fn term_positions(
        &self,
        pos: &[u8],
        pay: Option<&[u8]>,
        info: &FieldInfo,
        state: &IntBlockTermState,
        plist: &[(i32, i32)],
    ) -> std::result::Result<TermPositions, BoxErr> {
        Ok(read_term_positions(pos, pay, info, state, plist)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn pfor_round_trips_with_exceptions_and_equal_values() {
        let cases: Vec<[u64; BLOCK_SIZE]> = vec![
            [1; BLOCK_SIZE],
            [0; BLOCK_SIZE],
            std::array::from_fn(|i| (i % 5) as u64),
            std::array::from_fn(|i| if i % 31 == 0 { 100_000 + i as u64 } else { (i % 3) as u64 }),
            std::array::from_fn(|i| if i == 7 { 300 } else { 3 }),
            std::array::from_fn(|i| (i as u64) << 20),
        ];
        for values in cases {
            let mut out = Output::new();
            pfor_encode(&values, &mut out);
            let mut back = [0u64; BLOCK_SIZE];
            pfor_decode(&mut ByteSliceInput::new(&out.buf), &mut back).unwrap();
            assert_eq!(back, values);
        }
        // all equal and small: a token and a vlong
        let mut out = Output::new();
        pfor_encode(&[1; BLOCK_SIZE], &mut out);
        assert_eq!(out.buf, vec![0, 1]);
        // one large value among equal small ones: an exception byte, the
        // rest one vlong (the exception's high bits pre-shifted)
        let mut out = Output::new();
        pfor_encode(&std::array::from_fn(|i| if i == 7 { 300 } else { 3 }), &mut out);
        assert_eq!(out.buf[0] >> 5, 1);
    }

    fn info(name: &str, number: i32, opts: IndexOptions) -> FieldInfo {
        FieldInfo {
            name: name.into(),
            number,
            store_term_vector: false,
            omit_norms: false,
            store_payloads: false,
            soft_deletes: false,
            parent_field: false,
            index_options: opts,
            doc_values: core_codec_lucene::field_infos::DocValuesType::None,
            doc_values_skip_index: 0,
            dv_gen: -1,
            attributes: Default::default(),
            point_data_dims: 0,
            point_index_dims: 0,
            point_num_bytes: 0,
            vector_dimension: 0,
            vector_encoding: 0,
            vector_similarity: 0,
        }
    }

    #[test]
    fn postings_round_trip_through_the_dictionary() {
        let id = [7u8; ID_LENGTH];
        let mut terms: BTreeMap<Vec<u8>, Vec<Posting>> = BTreeMap::new();
        // a frequent term over three blocks and a tail (skip data), with
        // positions beyond a block; rare terms (singletons, runs)
        let frequent: Vec<Posting> = (0..400)
            .map(|d| {
                let freq = 1 + (d % 3);
                Posting { doc: d * 2, freq, positions: (0..freq).map(|k| k * 5 + d % 7).collect(), offsets: Vec::new(), norm: 1 + (d % 4) as i64, payloads: Vec::new() }
            })
            .collect();
        terms.insert(b"common".to_vec(), frequent.clone());
        for t in 0..90 {
            let doc = 3 + t * 5;
            terms.insert(format!("rare{t:03}").into_bytes(), vec![Posting { doc, freq: 1, positions: vec![t % 4], offsets: Vec::new(), norm: 2, payloads: Vec::new() }]);
        }
        let fields = vec![(0, FieldPostingsIn { opts: IndexOpts::Positions, payloads: false, terms: terms.clone() })];
        let g = write_group(&id, "ES812Postings_0", 1000, &fields, true, false);
        let fi = info("body", 0, IndexOptions::DocsAndFreqsAndPositions);
        let lookup = |_: i32| Some(IndexOptions::DocsAndFreqsAndPositions);
        let (field, entries) = read_terms(&g.tmd, &g.tim, &g.tip, &id, "ES812Postings_0", 1000, &fi, &lookup).unwrap().unwrap();
        assert_eq!(field.num_terms, 91);
        assert_eq!(entries.len(), 91);
        // the FST index maps the root prefix to the root block
        let index = core_codec_lucene::lucene90_terms::field_index(&g.tip, &field).unwrap();
        let pairs = core_codec_lucene::fst::entries(&field.index, index).unwrap();
        assert_eq!(pairs[0].0, b"".to_vec());
        assert_eq!(pairs[0].1, field.root_code);
        check_file(&g.doc, DOC_CODEC, &id, "ES812Postings_0").unwrap();
        for e in &entries {
            let expected = &terms[&e.term];
            let plist = read_postings(&g.doc, &fi, &e.state).unwrap();
            assert_eq!(plist, expected.iter().map(|p| (p.doc, p.freq)).collect::<Vec<_>>(), "{:?}", e.term);
            let positions = read_positions(g.pos.as_ref().unwrap(), &fi, &e.state, &plist).unwrap();
            assert_eq!(positions, expected.iter().map(|p| p.positions.clone()).collect::<Vec<_>>());
        }
        let common = entries.iter().find(|e| e.term == b"common").unwrap();
        assert!(common.state.skip_offset > 0);
        assert!(common.state.last_pos_block_offset > 0);
        // a segment whose other fields store payloads (a completion field)
        // adds an empty .pay; the group's own files do not change
        assert!(g.pay.is_none());
        let with_pay = write_group(&id, "ES812Postings_0", 1000, &fields, true, true);
        assert_eq!((&with_pay.doc, &with_pay.pos, &with_pay.tim, &with_pay.tip, &with_pay.tmd), (&g.doc, &g.pos, &g.tim, &g.tip, &g.tmd));
        let pay = with_pay.pay.unwrap();
        check_file(&pay, PAY_CODEC, &id, "ES812Postings_0").unwrap();
        let mut header = Output::new();
        header.write_index_header(PAY_CODEC, VERSION_CURRENT, &id, "ES812Postings_0");
        assert_eq!(pay.len(), header.buf.len() + 16);
    }

    #[test]
    fn offsets_and_payloads_round_trip() {
        let id = [5u8; ID_LENGTH];
        let mut terms: BTreeMap<Vec<u8>, Vec<Posting>> = BTreeMap::new();
        // more than a block of documents and of positions: blocks in .pay,
        // the tail in .pos, skip entries pointing into .pay
        let frequent: Vec<Posting> = (0..300)
            .map(|d| Posting {
                doc: d,
                freq: 2,
                positions: vec![1, 4 + d % 3],
                offsets: vec![(5, 9), (20 + d % 7, 26 + d % 7)],
                norm: 3,
                payloads: vec![vec![d as u8; (d % 4) as usize], Vec::new()],
            })
            .collect();
        terms.insert(b"f".to_vec(), frequent.clone());
        terms.insert(b"r".to_vec(), vec![Posting { doc: 9, freq: 1, positions: vec![0], offsets: vec![(0, 1)], norm: 3, payloads: vec![b"xy".to_vec()] }]);
        let fields = vec![(0, FieldPostingsIn { opts: IndexOpts::Offsets, payloads: true, terms: terms.clone() })];
        let g = write_group(&id, "ES812Postings_0", 300, &fields, true, true);
        let mut fi = info("body", 0, IndexOptions::DocsAndFreqsAndPositionsAndOffsets);
        fi.store_payloads = true;
        let lookup = |_: i32| Some(IndexOptions::DocsAndFreqsAndPositionsAndOffsets);
        let (_, entries) = read_terms(&g.tmd, &g.tim, &g.tip, &id, "ES812Postings_0", 300, &fi, &lookup).unwrap().unwrap();
        let pay = g.pay.as_deref().unwrap();
        check_file(pay, PAY_CODEC, &id, "ES812Postings_0").unwrap();
        for e in &entries {
            let expected = &terms[&e.term];
            let plist = read_postings(&g.doc, &fi, &e.state).unwrap();
            let got = read_term_positions(g.pos.as_ref().unwrap(), Some(pay), &fi, &e.state, &plist).unwrap();
            assert_eq!(got.positions, expected.iter().map(|p| p.positions.clone()).collect::<Vec<_>>());
            assert_eq!(got.offsets, expected.iter().map(|p| p.offsets.clone()).collect::<Vec<_>>());
            assert_eq!(got.payloads, expected.iter().map(|p| p.payloads.clone()).collect::<Vec<_>>());
        }
        let f = entries.iter().find(|e| e.term == b"f").unwrap();
        assert!(f.state.skip_offset > 0 && f.state.last_pos_block_offset > 0);
        // without the .pay file the positions of such a field are refused
        assert!(read_positions(g.pos.as_ref().unwrap(), &fi, &f.state, &[(0, 2)]).is_err());
    }

    #[test]
    fn docs_only_fields_round_trip() {
        let id = [3u8; ID_LENGTH];
        let mut terms: BTreeMap<Vec<u8>, Vec<Posting>> = BTreeMap::new();
        terms.insert(b"a".to_vec(), (0..300).map(|d| Posting { doc: d, freq: 1, positions: vec![], offsets: Vec::new(), norm: 1, payloads: Vec::new() }).collect());
        terms.insert(b"b".to_vec(), vec![Posting { doc: 5, freq: 1, positions: vec![], offsets: Vec::new(), norm: 1, payloads: Vec::new() }]);
        let fields = vec![(2, FieldPostingsIn { opts: IndexOpts::Docs, payloads: false, terms: terms.clone() })];
        let g = write_group(&id, "s", 300, &fields, false, false);
        assert!(g.pos.is_none());
        let fi = info("id", 2, IndexOptions::Docs);
        let lookup = |_: i32| Some(IndexOptions::Docs);
        let (field, entries) = read_terms(&g.tmd, &g.tim, &g.tip, &id, "s", 300, &fi, &lookup).unwrap().unwrap();
        assert_eq!((field.sum_doc_freq, field.sum_total_term_freq, field.doc_count), (301, 301, 300));
        for e in &entries {
            let plist = read_postings(&g.doc, &fi, &e.state).unwrap();
            assert_eq!(plist, terms[&e.term].iter().map(|p| (p.doc, 1)).collect::<Vec<_>>());
        }
    }
}
