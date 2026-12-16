// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene104/Lucene104PostingsWriter.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene104/PostingsUtil.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Postings writing for DOCS / DOCS_AND_FREQS / DOCS_AND_FREQS_AND_POSITIONS:
// group-varint tail blocks, bit-packed 256-doc full blocks with level0 skip
// entries and impacts, PFOR freq and position blocks, singleton inlining.
// Explicit limits: no payloads/offsets.

use crate::for_util;
use crate::output::{self, Output};
use crate::postings::IntBlockTermState;

pub const BLOCK_SIZE: usize = 256;
pub const LEVEL1_NUM_DOCS: usize = 32 * BLOCK_SIZE;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd)]
pub enum IndexOpts {
    Docs = 1,
    Freqs = 2,
    Positions = 3,
}

/// One posting as fed by the caller: docID, freq, and (for Positions) the
/// in-document positions (len == freq).
pub struct Posting {
    pub doc: i32,
    pub freq: i32,
    pub positions: Vec<i32>,
    /// norm of this doc for the field (1 when norms are omitted)
    pub norm: i64,
}

pub struct PostingsWriter<'a> {
    doc_out: &'a mut Output,
    pos_out: Option<&'a mut Output>,
    opts: IndexOpts,
    // per-segment-group accumulators for .psm
    pub max_num_impacts_l0: i32,
    pub max_impact_bytes_l0: i32,
    pub max_num_impacts_l1: i32,
    pub max_impact_bytes_l1: i32,
}

impl<'a> PostingsWriter<'a> {
    pub fn new(doc_out: &'a mut Output, pos_out: Option<&'a mut Output>, opts: IndexOpts) -> Self {
        assert!(
            (opts == IndexOpts::Positions) == pos_out.is_some() || pos_out.is_some(),
            "positions need a .pos output"
        );
        Self {
            doc_out,
            pos_out,
            opts,
            max_num_impacts_l0: 0,
            max_impact_bytes_l0: 0,
            max_num_impacts_l1: 0,
            max_impact_bytes_l1: 0,
        }
    }

    /// Write one term's postings; returns its BlockTermState.
    pub fn write_term(&mut self, postings: &[Posting]) -> IntBlockTermState {
        let df = postings.len() as i32;
        assert!(df > 0, "empty postings");
        let has_freqs = self.opts >= IndexOpts::Freqs;
        let has_pos = self.opts == IndexOpts::Positions;
        let ttf: i64 = if has_freqs {
            postings.iter().map(|p| p.freq as i64).sum()
        } else {
            df as i64
        };

        let doc_start_fp = self.doc_out.len();
        let pos_start_fp = self.pos_out.as_ref().map(|p| p.len()).unwrap_or(0);

        // position stream state (buffer spans doc blocks; deltas reset per doc)
        let mut pos_buffer: Vec<u32> = Vec::with_capacity(BLOCK_SIZE);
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
                pay_start_fp: 0,
                singleton_doc_id: postings[0].doc,
                last_pos_block_offset,
            };
        }

        let mut level0_last_doc = -1i32;
        let mut level0_last_pos_fp = pos_start_fp;
        // level1 state (used when df >= 8192): level0 entries buffer, impacts
        let has_level1 = postings.len() >= LEVEL1_NUM_DOCS;
        let mut level1_buf = Output::new();
        let mut level1_last_doc = -1i32;
        let mut level1_last_pos_fp = pos_start_fp;
        let mut level1_max_freq = 0i32;
        let mut level1_min_norm = u64::MAX;
        let mut blocks_in_level1 = 0usize;
        let mut docs_written = 0usize;
        let mut i = 0usize;
        // full 256-doc blocks
        while postings.len() - i >= BLOCK_SIZE {
            let block = &postings[i..i + BLOCK_SIZE];
            // prefix = impacts section (+ pos skip); data = doc deltas + freqs
            let mut prefix = Output::new();
            if has_freqs {
                // impacts: norms are omitted everywhere we write, so the
                // competitive set collapses to one (maxFreq, norm=1) impact;
                // writeImpacts: freqDelta = freq-0-1, normDelta = 1-0-1 = 0
                let max_freq = block.iter().map(|p| p.freq).max().expect("non-empty");
                let min_norm = block
                    .iter()
                    .map(|p| p.norm as u64)
                    .min()
                    .expect("non-empty") as i64;
                let mut impacts = Output::new();
                // writeImpacts, single pair (maxFreq, minNorm): dominates every
                // (freq, norm) in the block. freqDelta = maxFreq-0-1;
                // normDelta = minNorm-0-1, folded when it is 0.
                let norm_delta = min_norm.wrapping_sub(1);
                if norm_delta == 0 {
                    impacts.write_vint(((max_freq - 1) as u32) << 1);
                } else {
                    impacts.write_vint((((max_freq - 1) as u32) << 1) | 1);
                    impacts.write_zlong(norm_delta);
                }
                self.max_num_impacts_l0 = self.max_num_impacts_l0.max(1);
                self.max_impact_bytes_l0 = self.max_impact_bytes_l0.max(impacts.len() as i32);
                prefix.write_vlong(impacts.len());
                prefix.write_bytes(&impacts.buf);
                if has_pos {
                    // positions are flushed as docs stream in; the level0 skip
                    // records the .pos state at the block boundary
                    for p in block {
                        self.write_positions(p, &mut pos_buffer);
                    }
                    let pos_fp = self.pos_out.as_ref().expect("pos").len();
                    prefix.write_vlong(pos_fp - level0_last_pos_fp);
                    prefix.write_u8(pos_buffer.len() as u8);
                    level0_last_pos_fp = pos_fp;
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
            if deltas.iter().all(|d| *d == 1) {
                data.write_u8(0); // dense: 256 consecutive docs
            } else {
                let max = deltas.iter().fold(0u32, |a, d| a | *d);
                let bpv = 32 - max.leading_zeros();
                data.write_u8(bpv as u8);
                for_util::encode(&mut deltas, bpv, &mut data.buf);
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
                if has_freqs {
                    let bf = block.iter().map(|p| p.freq).max().expect("non-empty");
                    level1_max_freq = level1_max_freq.max(bf);
                    let bn = block.iter().map(|p| p.norm as u64).min().expect("non-empty");
                    level1_min_norm = level1_min_norm.min(bn);
                }
                blocks_in_level1 += 1;
                if docs_written % LEVEL1_NUM_DOCS == 0 {
                    // writeLevel1SkipData
                    self.doc_out.write_vint((block_last_doc - level1_last_doc) as u32);
                    if has_freqs {
                        let mut impacts = Output::new();
                        let norm_delta = (level1_min_norm as i64).wrapping_sub(1);
                        if norm_delta == 0 {
                            impacts.write_vint(((level1_max_freq - 1) as u32) << 1);
                        } else {
                            impacts.write_vint((((level1_max_freq - 1) as u32) << 1) | 1);
                            impacts.write_zlong(norm_delta);
                        }
                        self.max_num_impacts_l1 = self.max_num_impacts_l1.max(1);
                        self.max_impact_bytes_l1 =
                            self.max_impact_bytes_l1.max(impacts.len() as i32);
                        let mut scratch1 = Output::new();
                        scratch1.write_bytes(&impacts.buf);
                        if has_pos {
                            let pos_fp = self.pos_out.as_ref().expect("pos").len();
                            scratch1.write_vlong(pos_fp - level1_last_pos_fp);
                            scratch1.write_u8(pos_buffer.len() as u8);
                            level1_last_pos_fp = pos_fp;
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
                    level1_max_freq = 0;
                    level1_min_norm = u64::MAX;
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
            pay_start_fp: 0,
            singleton_doc_id: -1,
            last_pos_block_offset,
        }
    }

    /// Buffer one doc's position deltas, flushing full PFOR blocks.
    fn write_positions(&mut self, p: &Posting, pos_buffer: &mut Vec<u32>) {
        assert_eq!(p.positions.len(), p.freq as usize, "positions.len() must equal freq");
        let mut last = 0i32;
        for pos in &p.positions {
            pos_buffer.push((pos - last) as u32);
            last = *pos;
            if pos_buffer.len() == BLOCK_SIZE {
                let mut block = [0u32; BLOCK_SIZE];
                block.copy_from_slice(pos_buffer);
                let out = self.pos_out.as_mut().expect("pos");
                for_util::pfor_encode(&mut block, &mut out.buf);
                pos_buffer.clear();
            }
        }
    }

    /// Flush the vint tail; returns lastPosBlockOffset (-1 when ttf <= 256).
    fn flush_term_positions(
        &mut self,
        pos_buffer: &mut Vec<u32>,
        ttf: i64,
        pos_start_fp: u64,
    ) -> i64 {
        let out = self.pos_out.as_mut().expect("pos");
        let last_pos_block_offset = if ttf > BLOCK_SIZE as i64 {
            (out.len() - pos_start_fp) as i64
        } else {
            -1
        };
        for d in pos_buffer.drain(..) {
            out.write_vint(d);
        }
        last_pos_block_offset
    }
}
