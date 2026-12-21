// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene104/Lucene104PostingsWriter.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene104/PostingsUtil.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Postings writing for DOCS / DOCS_AND_FREQS / DOCS_AND_FREQS_AND_POSITIONS
// (_AND_OFFSETS): group-varint tail blocks, bit-packed 256-doc full blocks
// with level0 skip entries and impacts, PFOR freq and position blocks, the
// offsets' start deltas and lengths as PFOR blocks in .pay, payloads (each
// full block's lengths as a PFOR block and its bytes in .pay, the tail's
// interleaved in .pos), singleton inlining.

use crate::for_util;
use crate::impacts::{write_impacts, CompetitiveImpactAccumulator};
use crate::output::{self, Output};
use crate::postings::IntBlockTermState;

pub const BLOCK_SIZE: usize = 256;
pub const LEVEL1_NUM_DOCS: usize = 32 * BLOCK_SIZE;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd)]
pub enum IndexOpts {
    Docs = 1,
    Freqs = 2,
    Positions = 3,
    /// positions and offsets
    Offsets = 4,
}

/// One posting as fed by the caller: docID, freq, and (for Positions) the
/// in-document positions (len == freq).
#[derive(Clone, Debug)]
pub struct Posting {
    pub doc: i32,
    pub freq: i32,
    pub positions: Vec<i32>,
    /// (start, end) offsets of each position (Offsets only, else empty)
    pub offsets: Vec<(i32, i32)>,
    /// norm of this doc for the field (1 when norms are omitted)
    pub norm: i64,
    /// the payload of each position, for a field storing payloads (empty:
    /// no payload at any position; an empty payload is none)
    pub payloads: Vec<Vec<u8>>,
}

/// The positions not yet written: their deltas and, with offsets, the
/// start offset deltas and lengths (posDeltaBuffer, offsetStartDeltaBuffer,
/// offsetLengthBuffer).
#[derive(Default)]
struct PosBuffer {
    deltas: Vec<u32>,
    start_deltas: Vec<u32>,
    lengths: Vec<u32>,
    /// payloadLengthBuffer and the payload bytes buffered with them
    payload_lengths: Vec<u32>,
    payload_bytes: Vec<u8>,
}

pub struct PostingsWriter<'a> {
    doc_out: &'a mut Output,
    pos_out: Option<&'a mut Output>,
    /// .pay (a segment with offsets or payloads)
    pay_out: Option<&'a mut Output>,
    opts: IndexOpts,
    /// the field stores payloads (writePayloads)
    payloads: bool,
    // per-segment-group accumulators for .psm
    pub max_num_impacts_l0: i32,
    pub max_impact_bytes_l0: i32,
    pub max_num_impacts_l1: i32,
    pub max_impact_bytes_l1: i32,
}

impl<'a> PostingsWriter<'a> {
    pub fn new(
        doc_out: &'a mut Output,
        pos_out: Option<&'a mut Output>,
        pay_out: Option<&'a mut Output>,
        opts: IndexOpts,
    ) -> Self {
        assert!(opts < IndexOpts::Positions || pos_out.is_some(), "positions need a .pos output");
        assert!(opts < IndexOpts::Offsets || pay_out.is_some(), "offsets need a .pay output");
        Self {
            doc_out,
            pos_out,
            pay_out,
            opts,
            payloads: false,
            max_num_impacts_l0: 0,
            max_impact_bytes_l0: 0,
            max_num_impacts_l1: 0,
            max_impact_bytes_l1: 0,
        }
    }

    /// A field storing payloads (FieldInfo.hasPayloads), positional.
    pub fn with_payloads(mut self, payloads: bool) -> Self {
        assert!(!payloads || (self.opts >= IndexOpts::Positions && self.pay_out.is_some()), "payloads need positions and a .pay output");
        self.payloads = payloads;
        self
    }

    /// Write one term's postings; returns its BlockTermState.
    pub fn write_term(&mut self, postings: &[Posting]) -> IntBlockTermState {
        let df = postings.len() as i32;
        assert!(df > 0, "empty postings");
        let has_freqs = self.opts >= IndexOpts::Freqs;
        let has_pos = self.opts >= IndexOpts::Positions;
        let has_offsets = self.opts == IndexOpts::Offsets;
        let ttf: i64 = if has_freqs {
            postings.iter().map(|p| p.freq as i64).sum()
        } else {
            df as i64
        };

        let doc_start_fp = self.doc_out.len();
        let pos_start_fp = self.pos_out.as_ref().map(|p| p.len()).unwrap_or(0);
        let has_pay = has_offsets || self.payloads;
        let pay_start_fp = if has_pay { self.pay_out.as_ref().map_or(0, |p| p.len()) } else { 0 };

        // position stream state (buffer spans doc blocks; deltas reset per doc)
        let mut pos_buffer = PosBuffer::default();
        let mut last_pos_block_offset: i64 = -1;

        if df == 1 {
            // singleton: no doc data; positions still written below
            if has_pos {
                self.write_positions(&postings[0], &mut pos_buffer);
                last_pos_block_offset =
                    self.flush_term_positions(&mut pos_buffer, ttf, pos_start_fp);
            }
            return IntBlockTermState {
                doc_freq: 1,
                total_term_freq: ttf,
                doc_start_fp: doc_start_fp as i64,
                pos_start_fp: pos_start_fp as i64,
                pay_start_fp: pay_start_fp as i64,
                singleton_doc_id: postings[0].doc,
                last_pos_block_offset,
                skip_offset: -1,
            };
        }

        let mut level0_last_doc = -1i32;
        let mut level0_last_pos_fp = pos_start_fp;
        let mut level0_last_pay_fp = pay_start_fp;
        // level1 state (used when df >= 8192): level0 entries buffer, impacts
        let has_level1 = postings.len() >= LEVEL1_NUM_DOCS;
        let mut level1_buf = Output::new();
        let mut level1_last_doc = -1i32;
        let mut level1_last_pos_fp = pos_start_fp;
        let mut level1_last_pay_fp = pay_start_fp;
        let mut level1_acc = CompetitiveImpactAccumulator::new();
        let mut blocks_in_level1 = 0usize;
        let mut docs_written = 0usize;
        let mut i = 0usize;
        // full 256-doc blocks
        while postings.len() - i >= BLOCK_SIZE {
            let block = &postings[i..i + BLOCK_SIZE];
            // prefix = impacts section (+ pos skip); data = doc deltas + freqs
            let mut prefix = Output::new();
            if has_freqs {
                // level0 impacts: the competitive (freq, norm) pairs of the block
                let mut level0_acc = CompetitiveImpactAccumulator::new();
                for p in block {
                    level0_acc.add(p.freq, p.norm);
                }
                let pairs = level0_acc.competitive_freq_norm_pairs();
                let mut impacts = Output::new();
                write_impacts(&pairs, &mut impacts);
                self.max_num_impacts_l0 = self.max_num_impacts_l0.max(pairs.len() as i32);
                self.max_impact_bytes_l0 = self.max_impact_bytes_l0.max(impacts.len() as i32);
                prefix.write_vlong(impacts.len());
                prefix.write_bytes(&impacts.buf);
                level1_acc.add_all(&level0_acc);
                if has_pos {
                    // positions are flushed as docs stream in; the level0 skip
                    // records the .pos state at the block boundary
                    for p in block {
                        self.write_positions(p, &mut pos_buffer);
                    }
                    let pos_fp = self.pos_out.as_ref().expect("pos").len();
                    prefix.write_vlong(pos_fp - level0_last_pos_fp);
                    prefix.write_u8(pos_buffer.deltas.len() as u8);
                    level0_last_pos_fp = pos_fp;
                    if has_pay {
                        // the .pay state, and payloadByteUpto
                        let pay_fp = self.pay_out.as_ref().expect("pay").len();
                        prefix.write_vlong(pay_fp - level0_last_pay_fp);
                        prefix.write_vint(pos_buffer.payload_bytes.len() as u32);
                        level0_last_pay_fp = pay_fp;
                    }
                }
            }
            let mut data = Output::new();
            let mut deltas = [0u32; BLOCK_SIZE];
            let mut prev = level0_last_doc;
            for (k, p) in block.iter().enumerate() {
                deltas[k] = (p.doc - prev) as u32;
                prev = p.doc;
            }
            let block_last_doc = prev;
            // flushDocBlock: pick the smallest of three encodings for the
            // block's doc deltas. docRange == 256 means 256 consecutive docs
            // (byte 0, no payload). FOR at bitsPerValue costs bpv*256 bits; a
            // bitset over the doc range costs docRange bits. Lucene compares
            // against (bpv+1)*256 so FOR keeps a margin over the bitset.
            let or = deltas.iter().fold(0u32, |a, d| a | *d);
            let bpv = 32 - or.leading_zeros();
            let doc_range = (block_last_doc - level0_last_doc) as usize;
            let num_bit_set_longs = doc_range.div_ceil(64);
            let num_bits_next_bpv = (bpv as usize + 1).min(32) * BLOCK_SIZE;
            if doc_range == BLOCK_SIZE {
                data.write_u8(0);
            } else if num_bits_next_bpv <= doc_range {
                data.write_u8(bpv as u8);
                for_util::encode(&mut deltas, bpv, &mut data.buf);
            } else {
                let mut words = vec![0u64; num_bit_set_longs];
                let mut s: i64 = -1;
                for d in &deltas {
                    s += *d as i64;
                    words[(s >> 6) as usize] |= 1u64 << (s & 63);
                }
                data.write_u8((-(num_bit_set_longs as i32)) as i8 as u8);
                for w in words {
                    data.write_le_i64(w as i64);
                }
            }
            if has_freqs {
                let mut freqs = [0u32; BLOCK_SIZE];
                for (k, p) in block.iter().enumerate() {
                    freqs[k] = p.freq as u32;
                }
                for_util::pfor_encode(&mut freqs, &mut data.buf);
            }
            // skip entry wrapper
            let mut scratch = Output::new();
            scratch.write_vint15(block_last_doc - level0_last_doc);
            scratch.write_vlong15((prefix.len() + data.len()) as i64);
            let num_skip_bytes = scratch.len() + prefix.len();
            let sink: &mut Output = if has_level1 { &mut level1_buf } else { self.doc_out };
            sink.write_vlong(num_skip_bytes);
            sink.write_bytes(&scratch.buf);
            sink.write_bytes(&prefix.buf);
            sink.write_bytes(&data.buf);
            level0_last_doc = block_last_doc;
            i += BLOCK_SIZE;
            docs_written += BLOCK_SIZE;
            if has_level1 {
                blocks_in_level1 += 1;
                if docs_written % LEVEL1_NUM_DOCS == 0 {
                    // writeLevel1SkipData
                    self.doc_out.write_vint((block_last_doc - level1_last_doc) as u32);
                    if has_freqs {
                        let pairs = level1_acc.competitive_freq_norm_pairs();
                        let mut impacts = Output::new();
                        write_impacts(&pairs, &mut impacts);
                        self.max_num_impacts_l1 = self.max_num_impacts_l1.max(pairs.len() as i32);
                        self.max_impact_bytes_l1 =
                            self.max_impact_bytes_l1.max(impacts.len() as i32);
                        let mut scratch1 = Output::new();
                        scratch1.write_bytes(&impacts.buf);
                        if has_pos {
                            let pos_fp = self.pos_out.as_ref().expect("pos").len();
                            scratch1.write_vlong(pos_fp - level1_last_pos_fp);
                            scratch1.write_u8(pos_buffer.deltas.len() as u8);
                            level1_last_pos_fp = pos_fp;
                            if has_pay {
                                let pay_fp = self.pay_out.as_ref().expect("pay").len();
                                scratch1.write_vlong(pay_fp - level1_last_pay_fp);
                                scratch1.write_vint(pos_buffer.payload_bytes.len() as u32);
                                level1_last_pay_fp = pay_fp;
                            }
                        }
                        let level1_len = 2 * 2 + scratch1.len() + level1_buf.len();
                        self.doc_out.write_vlong(level1_len);
                        self.doc_out.write_le_i16((scratch1.len() + 2) as i16);
                        self.doc_out.write_le_i16(impacts.len() as i16);
                        self.doc_out.write_bytes(&scratch1.buf);
                    } else {
                        self.doc_out.write_vlong(level1_buf.len());
                    }
                    self.doc_out.write_bytes(&level1_buf.buf);
                    level1_buf = Output::new();
                    level1_last_doc = block_last_doc;
                    level1_acc.clear();
                    blocks_in_level1 = 0;
                }
            }
        }
        // residual buffered level0 entries (no level1 header)
        let _ = blocks_in_level1;
        if has_level1 && !level1_buf.is_empty() {
            self.doc_out.write_bytes(&level1_buf.buf);
        }
        // remainder
        let tail = &postings[i..];
        if !tail.is_empty() {
            let mut deltas: Vec<u32> = Vec::with_capacity(tail.len());
            let mut prev = level0_last_doc;
            for p in tail {
                let mut d = (p.doc - prev) as u32;
                if has_freqs {
                    d = (d << 1) | (p.freq == 1) as u32;
                }
                deltas.push(d);
                prev = p.doc;
            }
            output::write_group_vints(self.doc_out, &deltas);
            if has_freqs {
                for p in tail {
                    if p.freq != 1 {
                        self.doc_out.write_vint(p.freq as u32);
                    }
                }
            }
            if has_pos {
                for p in tail {
                    self.write_positions(p, &mut pos_buffer);
                }
            }
        } else if has_pos {
            // positions of full blocks already buffered/flushed above
        }
        if has_pos {
            last_pos_block_offset = self.flush_term_positions(&mut pos_buffer, ttf, pos_start_fp);
        }

        IntBlockTermState {
            doc_freq: df,
            total_term_freq: ttf,
            doc_start_fp: doc_start_fp as i64,
            pos_start_fp: pos_start_fp as i64,
            pay_start_fp: pay_start_fp as i64,
            singleton_doc_id: -1,
            last_pos_block_offset,
            skip_offset: -1,
        }
    }

    /// addPosition for one doc's positions (payloads, offsets): the deltas
    /// buffered, each full block flushed as PFOR blocks (positions to .pos;
    /// payload lengths, their byte count and bytes, then offset start
    /// deltas and lengths to .pay).
    fn write_positions(&mut self, p: &Posting, buf: &mut PosBuffer) {
        assert_eq!(p.positions.len(), p.freq as usize, "positions.len() must equal freq");
        let has_offsets = self.opts == IndexOpts::Offsets;
        if has_offsets {
            assert_eq!(p.offsets.len(), p.positions.len(), "an offset pair per position");
        }
        let (mut last, mut last_start) = (0i32, 0i32);
        for (k, pos) in p.positions.iter().enumerate() {
            buf.deltas.push((pos - last) as u32);
            last = *pos;
            if self.payloads {
                let payload = p.payloads.get(k).map_or(&[][..], Vec::as_slice);
                buf.payload_lengths.push(payload.len() as u32);
                buf.payload_bytes.extend_from_slice(payload);
            }
            if has_offsets {
                let (start, end) = p.offsets[k];
                debug_assert!(start >= last_start && end >= start, "offsets go forward");
                buf.start_deltas.push((start - last_start) as u32);
                buf.lengths.push((end - start) as u32);
                last_start = start;
            }
            if buf.deltas.len() == BLOCK_SIZE {
                let mut block = [0u32; BLOCK_SIZE];
                block.copy_from_slice(&buf.deltas);
                for_util::pfor_encode(&mut block, &mut self.pos_out.as_mut().expect("pos").buf);
                buf.deltas.clear();
                if self.payloads {
                    let pay = self.pay_out.as_mut().expect("pay");
                    block.copy_from_slice(&buf.payload_lengths);
                    for_util::pfor_encode(&mut block, &mut pay.buf);
                    pay.write_vint(buf.payload_bytes.len() as u32);
                    pay.write_bytes(&buf.payload_bytes);
                    buf.payload_lengths.clear();
                    buf.payload_bytes.clear();
                }
                if has_offsets {
                    let pay = self.pay_out.as_mut().expect("pay");
                    block.copy_from_slice(&buf.start_deltas);
                    for_util::pfor_encode(&mut block, &mut pay.buf);
                    block.copy_from_slice(&buf.lengths);
                    for_util::pfor_encode(&mut block, &mut pay.buf);
                    buf.start_deltas.clear();
                    buf.lengths.clear();
                }
            }
        }
    }

    /// finishTerm's vint tail of the positions (with payloads: the delta
    /// shifted left, its low bit set when the payload length differs from
    /// the previous one, which follows, then the payload's bytes; with
    /// offsets: the start delta likewise with the length); returns
    /// lastPosBlockOffset (-1 when ttf <= 256).
    fn flush_term_positions(&mut self, buf: &mut PosBuffer, ttf: i64, pos_start_fp: u64) -> i64 {
        let has_offsets = self.opts == IndexOpts::Offsets;
        let payloads = self.payloads;
        let out = self.pos_out.as_mut().expect("pos");
        let last_pos_block_offset = if ttf > BLOCK_SIZE as i64 { (out.len() - pos_start_fp) as i64 } else { -1 };
        let mut last_length: i64 = -1;
        let mut last_payload_length: i64 = -1;
        let mut payload_upto = 0usize;
        for (k, d) in buf.deltas.drain(..).enumerate() {
            if payloads {
                let payload_length = buf.payload_lengths[k];
                if payload_length as i64 != last_payload_length {
                    last_payload_length = payload_length as i64;
                    out.write_vint((d << 1) | 1);
                    out.write_vint(payload_length);
                } else {
                    out.write_vint(d << 1);
                }
                if payload_length != 0 {
                    let end = payload_upto + payload_length as usize;
                    out.write_bytes(&buf.payload_bytes[payload_upto..end]);
                    payload_upto = end;
                }
            } else {
                out.write_vint(d);
            }
            if has_offsets {
                let (delta, length) = (buf.start_deltas[k], buf.lengths[k]);
                if length as i64 == last_length {
                    out.write_vint(delta << 1);
                } else {
                    out.write_vint((delta << 1) | 1);
                    out.write_vint(length);
                    last_length = length as i64;
                }
            }
        }
        buf.start_deltas.clear();
        buf.lengths.clear();
        buf.payload_lengths.clear();
        buf.payload_bytes.clear();
        last_pos_block_offset
    }
}
