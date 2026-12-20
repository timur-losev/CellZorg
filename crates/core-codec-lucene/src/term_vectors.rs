// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources, under lucene/core/src/java/org/apache/lucene/:
//   codecs/lucene90/Lucene90TermVectorsFormat.java (the parameters)
//   codecs/lucene90/compressing/Lucene90CompressingTermVectorsWriter.java
//   codecs/lucene90/compressing/Lucene90CompressingTermVectorsReader.java (get, the meta)
//   codecs/lucene90/compressing/FieldsIndexWriter.java, FieldsIndexReader.java (meta)
//   codecs/TermVectorsWriter.java (addAllDocVectors, addProx)
//   util/packed/BlockPackedWriter.java, AbstractBlockPackedWriter.java,
//     BlockPackedReaderIterator.java, PackedInts.java (PACKED writers and readers
//     without a header), BulkOperationPacked.java, DirectWriter.java, DirectReader.java
//   codecs/compressing/CompressionMode.java (FAST: LZ4 with a fast hash table)
//
// The term vectors of a segment (.tvd data, .tvx chunk index, .tvm meta):
// documents are buffered and written in chunks of at most 128 documents or
// 4 KiB of term bytes. A chunk holds, as blocks of packed ints, the number
// of fields of each document, the distinct field numbers, each field's
// flags (positions, offsets, payloads) and term count, every term's prefix
// and suffix length against the previous term of its field, its frequency,
// the positions (delta-coded within a term), the start offsets (deltas
// minus the field's average characters per position step) and lengths,
// the payload lengths, and finally the term suffixes and payloads LZ4
// compressed.
//
// A document's term vector is given whole (TvDoc), its fields in name order
// and terms in byte order, as TermVectorsConsumer hands them to the writer
// and the reader gives them back. A merge copies the chunks of a reader
// without deletions as they are (copyChunks) or adds its documents again.
//
// JVM artifacts not carried over: the writer's shared growable position,
// offset and payload buffers with per-field start indexes, the reused
// scratch outputs and BlockPackedWriter, the reader's skip arithmetic to
// decode a single document of a chunk (every document of a chunk is decoded
// here); per-field vectors hold the same values.

use crate::codec_util::{self, ID_LENGTH};
use crate::input::ByteSliceInput;
use crate::output::{self, Output};
use crate::{CorruptIndex, Result};

/// Lucene90TermVectorsFormat's data codec name
pub const FORMAT_NAME: &str = "Lucene90TermVectorsData";
const INDEX_CODEC_NAME: &str = "Lucene90TermVectorsIndex";
const VERSION_CURRENT: i32 = 0;
/// PackedInts.VERSION_CURRENT
const PACKED_INTS_VERSION: u32 = 2;
/// 1 << 12 bytes of terms and payloads per chunk
pub const CHUNK_SIZE: usize = 1 << 12;
pub const MAX_DOCS_PER_CHUNK: usize = 128;
const PACKED_BLOCK_SIZE: usize = 64;

const POSITIONS: u32 = 0x01;
const OFFSETS: u32 = 0x02;
const PAYLOADS: u32 = 0x04;
/// DirectWriter.bitsRequired(POSITIONS | OFFSETS | PAYLOADS)
const FLAGS_BITS: u32 = 4;

/// One occurrence of a term in a document's field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TvOccurrence {
    /// the position (-1 when the field keeps no positions)
    pub position: i32,
    /// the offsets (-1 when the field keeps no offsets)
    pub start_offset: i32,
    pub end_offset: i32,
    /// the payload (empty: none)
    pub payload: Vec<u8>,
}

/// A term of a document's field and its occurrences.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TvTerm {
    pub term: Vec<u8>,
    pub freq: u32,
    /// one per occurrence when the field keeps positions or offsets, else
    /// empty
    pub occurrences: Vec<TvOccurrence>,
}

/// A field of a document's term vector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TvField {
    pub number: i32,
    pub positions: bool,
    pub offsets: bool,
    pub payloads: bool,
    /// in byte order, at least one
    pub terms: Vec<TvTerm>,
}

impl TvField {
    fn flags(&self) -> u32 {
        (if self.positions { POSITIONS } else { 0 })
            | (if self.offsets { OFFSETS } else { 0 })
            | (if self.payloads { PAYLOADS } else { 0 })
    }
}

/// A document's term vector: its fields in name order (empty: none).
pub type TvDoc = Vec<TvField>;

// ---------------- packed ints ----------------

/// PackedInts.bitsRequired: at least one bit, 64 for a negative value.
fn packed_bits_required(max_value: i64) -> u32 {
    if max_value < 0 {
        64
    } else {
        (64 - (max_value as u64).leading_zeros()).max(1)
    }
}

/// DirectWriter.bitsRequired: the packed bits rounded to a supported width.
fn direct_bits_required(max_value: u64) -> u32 {
    output::unsigned_bits_required(max_value)
}

/// PackedInts.Format.PACKED without a header: the values' low `bits` bits
/// one after the other, most significant first, in ceil(n * bits / 8) bytes.
fn packed_write(out: &mut Output, values: &[u64], bits: u32) {
    let mut acc: u128 = 0;
    let mut acc_bits = 0u32;
    for &v in values {
        let v = if bits == 64 { v } else { v & ((1u64 << bits) - 1) };
        acc = (acc << bits) | v as u128;
        acc_bits += bits;
        while acc_bits >= 8 {
            acc_bits -= 8;
            out.write_u8((acc >> acc_bits) as u8);
        }
        acc &= (1u128 << acc_bits) - 1;
    }
    if acc_bits > 0 {
        out.write_u8((acc << (8 - acc_bits)) as u8);
    }
}

fn packed_read(input: &mut ByteSliceInput, count: usize, bits: u32) -> Result<Vec<u64>> {
    let bytes = input.read_bytes((count * bits as usize).div_ceil(8))?;
    let mut values = Vec::with_capacity(count);
    let mut bit = 0usize;
    for _ in 0..count {
        let mut v: u64 = 0;
        for _ in 0..bits {
            let b = (bytes[bit / 8] >> (7 - bit % 8)) & 1;
            v = (v << 1) | b as u64;
            bit += 1;
        }
        values.push(v);
    }
    Ok(values)
}

/// AbstractBlockPackedWriter.writeVLong: a vlong that admits negative
/// values (nine bytes at most, the last one whole).
fn write_block_vlong(out: &mut Output, mut i: u64) {
    let mut k = 0;
    while i & !0x7F != 0 && k < 8 {
        k += 1;
        out.write_u8(((i & 0x7F) | 0x80) as u8);
        i >>= 7;
    }
    out.write_u8(i as u8);
}

fn read_block_vlong(input: &mut ByteSliceInput) -> Result<u64> {
    let mut i: u64 = 0;
    for shift in (0..56).step_by(7) {
        let b = input.read_u8()?;
        i |= ((b & 0x7F) as u64) << shift;
        if b & 0x80 == 0 {
            return Ok(i);
        }
    }
    Ok(i | (input.read_u8()? as u64) << 56)
}

/// BlockPackedWriter over `values` (blocks of 64, each from its minimum).
fn block_packed_write(out: &mut Output, values: &[i64]) {
    for block in values.chunks(PACKED_BLOCK_SIZE) {
        let mut min = block.iter().copied().min().expect("non-empty block");
        let max = block.iter().copied().max().expect("non-empty block");
        let delta = max.wrapping_sub(min);
        let bits = if delta == 0 { 0 } else { 64 - (delta as u64).leading_zeros() };
        if bits == 64 {
            min = 0;
        } else if min > 0 {
            // PackedInts.maxValue(bits)
            min = 0i64.max(max - ((1i64 << bits) - 1));
        }
        out.write_u8(((bits << 1) | (min == 0) as u32) as u8);
        if min != 0 {
            // zigZagEncode(min) - 1
            let zz = ((min >> 63) ^ (min << 1)) as u64;
            write_block_vlong(out, zz.wrapping_sub(1));
        }
        if bits > 0 {
            let shifted: Vec<u64> = block.iter().map(|v| v.wrapping_sub(min) as u64).collect();
            packed_write(out, &shifted, bits);
        }
    }
}

/// BlockPackedReaderIterator over `count` values.
fn block_packed_read(input: &mut ByteSliceInput, count: usize) -> Result<Vec<i64>> {
    let mut values = Vec::with_capacity(count);
    while values.len() < count {
        let n = (count - values.len()).min(PACKED_BLOCK_SIZE);
        let token = input.read_u8()? as u32;
        let bits = token >> 1;
        if bits > 64 {
            return Err(CorruptIndex::msg(input.position(), "corrupted block packed ints"));
        }
        let min = if token & 1 != 0 {
            0
        } else {
            // zigZagDecode(1 + readVLong)
            let zz = read_block_vlong(input)?.wrapping_add(1);
            ((zz >> 1) as i64) ^ -((zz & 1) as i64)
        };
        if bits == 0 {
            values.extend(std::iter::repeat_n(min, n));
        } else {
            values.extend(packed_read(input, n, bits)?.into_iter().map(|v| (v as i64).wrapping_add(min)));
        }
    }
    Ok(values)
}

/// DirectReader over a slice of `count` values of `bits` bits, little-endian.
fn direct_read(bytes: &[u8], count: usize, bits: u32) -> Result<Vec<u64>> {
    if (count * bits as usize).div_ceil(8) > bytes.len() {
        return Err(CorruptIndex::msg(0, "truncated packed values"));
    }
    let mut values = Vec::with_capacity(count);
    for i in 0..count {
        let mut v: u64 = 0;
        for b in 0..bits as usize {
            let bit = i * bits as usize + b;
            v |= (((bytes[bit / 8] >> (bit % 8)) & 1) as u64) << b;
        }
        values.push(v);
    }
    Ok(values)
}

// ---------------- writer ----------------

/// A field of a buffered document, as the writer will flush it.
struct PendingField {
    number: i32,
    flags: u32,
    freqs: Vec<u32>,
    prefix_lengths: Vec<u32>,
    suffix_lengths: Vec<u32>,
    positions: Vec<i32>,
    start_offsets: Vec<i32>,
    lengths: Vec<i32>,
    payload_lengths: Vec<i32>,
}

impl PendingField {
    fn has(&self, flag: u32) -> bool {
        self.flags & flag != 0
    }
}

/// One chunk of a .tvd file as a bulk merge copies it.
#[derive(Debug, Clone)]
pub struct RawChunk {
    pub docs: u32,
    /// the second header vint: docs << 1 | dirty
    pub code: u32,
    /// everything after the header vints up to the next chunk
    pub payload: Vec<u8>,
}

impl RawChunk {
    pub fn is_dirty(&self) -> bool {
        self.code & 1 != 0
    }
}

/// What the writer receives, in order: a document, or a reader's chunk
/// copied as it is.
pub enum TvItem<'a> {
    Doc(&'a TvDoc),
    /// a document without term vectors (addAllDocVectors(null))
    Empty,
    Chunk(&'a RawChunk),
}

/// Lucene90CompressingTermVectorsWriter's state.
struct Writer {
    tvd: Output,
    pending: Vec<Vec<PendingField>>,
    /// the buffered documents' term suffixes, each document's payloads
    /// after them
    suffixes: Vec<u8>,
    num_docs: u32,
    chunk_doc_counts: Vec<i64>,
    chunk_start_fps: Vec<i64>,
    num_dirty_chunks: u64,
    num_dirty_docs: u64,
    /// the writer's compressor, reused from chunk to chunk (its hash table
    /// keeps entries of earlier chunks, which can change the matches found)
    ht: crate::lz4::FastHashTable,
}

/// The .tvd, .tvx and .tvm files of `items` (TermVectorsWriter fed
/// document after document, then finish).
pub fn build_term_vector_files(seg_id: &[u8; ID_LENGTH], items: &[TvItem]) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut w = Writer {
        tvd: Output::new(),
        pending: Vec::new(),
        suffixes: Vec::new(),
        num_docs: 0,
        chunk_doc_counts: Vec::new(),
        chunk_start_fps: Vec::new(),
        num_dirty_chunks: 0,
        num_dirty_docs: 0,
        ht: crate::lz4::FastHashTable::new(),
    };
    let mut tvm = Output::new();
    tvm.write_index_header(&format!("{INDEX_CODEC_NAME}Meta"), VERSION_CURRENT, seg_id, "");
    w.tvd.write_index_header(FORMAT_NAME, VERSION_CURRENT, seg_id, "");
    tvm.write_vint(PACKED_INTS_VERSION);
    tvm.write_vint(CHUNK_SIZE as u32);
    for item in items {
        match item {
            TvItem::Doc(doc) => w.add_document(doc),
            TvItem::Empty => w.add_document(&Vec::new()),
            TvItem::Chunk(chunk) => w.copy_chunk(chunk),
        }
    }
    // finish
    if !w.pending.is_empty() {
        w.flush(true);
    }
    let max_pointer = w.tvd.len();
    let tvx = crate::segment_writer::write_fields_index(
        &mut tvm,
        seg_id,
        INDEX_CODEC_NAME,
        w.num_docs as usize,
        &w.chunk_doc_counts,
        &w.chunk_start_fps,
        max_pointer,
    );
    tvm.write_vlong(w.chunk_doc_counts.len() as u64);
    tvm.write_vlong(w.num_dirty_chunks);
    tvm.write_vlong(w.num_dirty_docs);
    tvm.write_footer();
    w.tvd.write_footer();
    (w.tvd.buf, tvx, tvm.buf)
}

impl Writer {
    /// startDocument, startField / startTerm / addPosition for each field,
    /// finishDocument.
    fn add_document(&mut self, doc: &TvDoc) {
        let mut fields = Vec::with_capacity(doc.len());
        let mut payload_bytes: Vec<u8> = Vec::new();
        for f in doc {
            let mut pf = PendingField {
                number: f.number,
                flags: f.flags(),
                freqs: Vec::with_capacity(f.terms.len()),
                prefix_lengths: Vec::with_capacity(f.terms.len()),
                suffix_lengths: Vec::with_capacity(f.terms.len()),
                positions: Vec::new(),
                start_offsets: Vec::new(),
                lengths: Vec::new(),
                payload_lengths: Vec::new(),
            };
            let mut last: &[u8] = &[];
            for t in &f.terms {
                // StringHelper.bytesDifference against the previous term
                // (none, or an empty one: no prefix)
                let prefix =
                    if last.is_empty() { 0 } else { last.iter().zip(&t.term).take_while(|(a, b)| a == b).count() };
                pf.freqs.push(t.freq);
                pf.prefix_lengths.push(prefix as u32);
                pf.suffix_lengths.push((t.term.len() - prefix) as u32);
                self.suffixes.extend_from_slice(&t.term[prefix..]);
                last = &t.term;
                for occ in &t.occurrences {
                    if f.positions {
                        pf.positions.push(occ.position);
                    }
                    if f.offsets {
                        pf.start_offsets.push(occ.start_offset);
                        pf.lengths.push(occ.end_offset - occ.start_offset);
                    }
                    if f.payloads {
                        pf.payload_lengths.push(occ.payload.len() as i32);
                        payload_bytes.extend_from_slice(&occ.payload);
                    }
                }
            }
            fields.push(pf);
        }
        self.pending.push(fields);
        // the document's payloads after its terms
        self.suffixes.extend_from_slice(&payload_bytes);
        self.num_docs += 1;
        if self.suffixes.len() >= CHUNK_SIZE || self.pending.len() >= MAX_DOCS_PER_CHUNK {
            self.flush(false);
        }
    }

    /// copyChunks for one chunk: the buffer flushed first (dirty), a new
    /// index entry, the header rebased, the rest as it is.
    fn copy_chunk(&mut self, chunk: &RawChunk) {
        if !self.pending.is_empty() {
            self.flush(true);
        }
        self.chunk_start_fps.push(self.tvd.len() as i64);
        self.chunk_doc_counts.push(chunk.docs as i64);
        self.tvd.write_vint(self.num_docs);
        self.tvd.write_vint(chunk.code);
        self.tvd.write_bytes(&chunk.payload);
        self.num_docs += chunk.docs;
        if chunk.is_dirty() {
            self.num_dirty_chunks += 1;
            self.num_dirty_docs += chunk.docs as u64;
        }
    }

    fn flush(&mut self, force: bool) {
        let chunk_docs = self.pending.len();
        if force {
            self.num_dirty_chunks += 1;
            self.num_dirty_docs += chunk_docs as u64;
        }
        self.chunk_start_fps.push(self.tvd.len() as i64);
        self.chunk_doc_counts.push(chunk_docs as i64);
        let doc_base = self.num_docs - chunk_docs as u32;
        let out = &mut self.tvd;
        out.write_vint(doc_base);
        out.write_vint((chunk_docs as u32) << 1 | force as u32);

        // flushNumFields
        let total_fields: usize = self.pending.iter().map(Vec::len).sum();
        if chunk_docs == 1 {
            out.write_vint(self.pending[0].len() as u32);
        } else {
            let counts: Vec<i64> = self.pending.iter().map(|d| d.len() as i64).collect();
            block_packed_write(out, &counts);
        }

        if total_fields > 0 {
            let all: Vec<&PendingField> = self.pending.iter().flatten().collect();
            // flushFieldNums: the distinct field numbers, sorted
            let mut field_nums: Vec<i32> = all.iter().map(|f| f.number).collect();
            field_nums.sort_unstable();
            field_nums.dedup();
            let distinct = field_nums.len();
            let bits = packed_bits_required(*field_nums.last().expect("non-empty") as i64);
            out.write_u8(((((distinct - 1).min(0x07)) << 5) as u32 | bits) as u8);
            if distinct - 1 >= 0x07 {
                out.write_vint((distinct - 1 - 0x07) as u32);
            }
            packed_write(out, &field_nums.iter().map(|n| *n as u64).collect::<Vec<_>>(), bits);
            let off_of = |n: i32| field_nums.binary_search(&n).expect("listed");

            // flushFields: each field's index among the distinct numbers
            let mut scratch = Output::new();
            let offs: Vec<u64> = all.iter().map(|f| off_of(f.number) as u64).collect();
            output::direct_write(&mut scratch, &offs, direct_bits_required((distinct - 1) as u64));
            out.write_vlong(scratch.len());
            out.write_bytes(&scratch.buf);

            // flushFlags: one per distinct field when they never change
            let mut field_flags: Vec<Option<u32>> = vec![None; distinct];
            let mut non_changing = true;
            for f in &all {
                let slot = &mut field_flags[off_of(f.number)];
                match slot {
                    None => *slot = Some(f.flags),
                    Some(flags) if *flags != f.flags => {
                        non_changing = false;
                        break;
                    }
                    Some(_) => {}
                }
            }
            let mut scratch = Output::new();
            if non_changing {
                out.write_vint(0);
                let flags: Vec<u64> = field_flags.iter().map(|f| f.expect("every field seen") as u64).collect();
                output::direct_write(&mut scratch, &flags, FLAGS_BITS);
            } else {
                out.write_vint(1);
                let flags: Vec<u64> = all.iter().map(|f| f.flags as u64).collect();
                output::direct_write(&mut scratch, &flags, FLAGS_BITS);
            }
            out.write_vint(scratch.len() as u32);
            out.write_bytes(&scratch.buf);

            // flushNumTerms
            let max_num_terms = all.iter().fold(0u64, |acc, f| acc | f.freqs.len() as u64);
            let bits = direct_bits_required(max_num_terms);
            out.write_vint(bits);
            let mut scratch = Output::new();
            let num_terms: Vec<u64> = all.iter().map(|f| f.freqs.len() as u64).collect();
            output::direct_write(&mut scratch, &num_terms, bits);
            out.write_vint(scratch.len() as u32);
            out.write_bytes(&scratch.buf);

            // flushTermLengths, flushTermFreqs
            let prefixes: Vec<i64> = all.iter().flat_map(|f| f.prefix_lengths.iter().map(|v| *v as i64)).collect();
            block_packed_write(out, &prefixes);
            let suffixes: Vec<i64> = all.iter().flat_map(|f| f.suffix_lengths.iter().map(|v| *v as i64)).collect();
            block_packed_write(out, &suffixes);
            let freqs: Vec<i64> = all.iter().flat_map(|f| f.freqs.iter().map(|v| *v as i64 - 1)).collect();
            block_packed_write(out, &freqs);

            // flushPositions: within a term, from the previous position
            let mut deltas: Vec<i64> = Vec::new();
            for f in all.iter().filter(|f| f.has(POSITIONS)) {
                let mut pos = 0usize;
                for &freq in &f.freqs {
                    let mut previous = 0i32;
                    for _ in 0..freq {
                        let position = f.positions[pos];
                        pos += 1;
                        deltas.push(position.wrapping_sub(previous) as i64);
                        previous = position;
                    }
                }
            }
            block_packed_write(out, &deltas);

            // flushOffsets
            if all.iter().any(|f| f.has(OFFSETS)) {
                let mut sum_pos = vec![0i64; distinct];
                let mut sum_offsets = vec![0i64; distinct];
                for f in all.iter().filter(|f| f.has(OFFSETS) && f.has(POSITIONS)) {
                    let off = off_of(f.number);
                    let mut pos = 0usize;
                    for &freq in &f.freqs {
                        // the last occurrence of each term
                        sum_pos[off] += f.positions[pos + freq as usize - 1] as i64;
                        sum_offsets[off] += f.start_offsets[pos + freq as usize - 1] as i64;
                        pos += freq as usize;
                    }
                }
                let chars_per_term: Vec<f32> = (0..distinct)
                    .map(|i| {
                        if sum_pos[i] <= 0 || sum_offsets[i] <= 0 {
                            0.0
                        } else {
                            (sum_offsets[i] as f64 / sum_pos[i] as f64) as f32
                        }
                    })
                    .collect();
                for cpt in &chars_per_term {
                    out.write_le_i32(cpt.to_bits() as i32);
                }
                let mut starts: Vec<i64> = Vec::new();
                let mut lengths: Vec<i64> = Vec::new();
                for f in all.iter().filter(|f| f.has(OFFSETS)) {
                    let cpt = chars_per_term[off_of(f.number)];
                    let mut pos = 0usize;
                    for (i, &freq) in f.freqs.iter().enumerate() {
                        let (mut previous_pos, mut previous_off) = (0i32, 0i32);
                        for _ in 0..freq {
                            let position = if f.has(POSITIONS) { f.positions[pos] } else { 0 };
                            let start = f.start_offsets[pos];
                            // Java: (int) (cpt * (position - previousPos))
                            let step = (cpt * position.wrapping_sub(previous_pos) as f32) as i32;
                            starts.push(start.wrapping_sub(previous_off).wrapping_sub(step) as i64);
                            lengths.push(
                                f.lengths[pos]
                                    .wrapping_sub(f.prefix_lengths[i] as i32)
                                    .wrapping_sub(f.suffix_lengths[i] as i32) as i64,
                            );
                            previous_pos = position;
                            previous_off = start;
                            pos += 1;
                        }
                    }
                }
                block_packed_write(out, &starts);
                block_packed_write(out, &lengths);
            }

            // flushPayloadLengths
            let payload_lengths: Vec<i64> = all
                .iter()
                .filter(|f| f.has(PAYLOADS))
                .flat_map(|f| f.payload_lengths.iter().map(|v| *v as i64))
                .collect();
            block_packed_write(out, &payload_lengths);

            // the terms and payloads, LZ4 (CompressionMode.FAST)
            crate::lz4::compress(&self.suffixes, 0, self.suffixes.len(), out, &mut self.ht);
        }

        self.pending.clear();
        self.suffixes.clear();
    }
}

// ---------------- reader ----------------

/// The term vectors of a segment as a merge or a lookup reads them.
#[derive(Debug, Clone)]
pub struct TvView {
    pub chunk_size: u32,
    pub packed_ints_version: i32,
    pub num_chunks: u64,
    pub num_dirty_chunks: u64,
    pub num_dirty_docs: u64,
    pub chunks: Vec<RawChunk>,
    /// per document
    pub docs: Vec<TvDoc>,
}

impl TvView {
    /// Lucene90CompressingTermVectorsWriter.tooDirty
    pub fn too_dirty(&self) -> bool {
        self.num_dirty_docs > MAX_DOCS_PER_CHUNK as u64 && self.num_dirty_chunks * 100 > self.num_chunks
    }

    /// canPerformBulkMerge for a reader without deletions: the writer's
    /// format, chunk size and packed ints version, and not too dirty.
    pub fn bulk_copyable(&self) -> bool {
        self.chunk_size as usize == CHUNK_SIZE && self.packed_ints_version == PACKED_INTS_VERSION as i32 && !self.too_dirty()
    }
}

/// Read a segment's term vectors files whole.
pub fn read_term_vectors(
    tvd: &[u8],
    tvx: &[u8],
    tvm: &[u8],
    seg_id: &[u8; ID_LENGTH],
    max_doc: i32,
) -> Result<TvView> {
    // the meta: header, versions, chunk size, the fields index, the counts
    codec_util::check_footer(tvm)?;
    let mut meta = ByteSliceInput::new(tvm);
    codec_util::check_index_header(&mut meta, &format!("{INDEX_CODEC_NAME}Meta"), 0, VERSION_CURRENT, Some(seg_id), "")?;
    let packed_ints_version = meta.read_vint()?;
    let chunk_size = meta.read_vint()?;
    if chunk_size <= 0 {
        return Err(CorruptIndex::msg(meta.position(), "invalid chunkSize"));
    }
    skip_fields_index_meta(&mut meta, max_doc)?;
    let num_chunks = meta.read_vlong()? as u64;
    let num_dirty_chunks = meta.read_vlong()? as u64;
    let num_dirty_docs = meta.read_vlong()? as u64;
    codec_util::check_footer(tvx)?;
    let mut idx = ByteSliceInput::new(tvx);
    codec_util::check_index_header(&mut idx, &format!("{INDEX_CODEC_NAME}Idx"), 0, 0, Some(seg_id), "")?;

    codec_util::check_footer(tvd)?;
    let mut input = ByteSliceInput::new(tvd);
    codec_util::check_index_header(&mut input, FORMAT_NAME, 0, VERSION_CURRENT, Some(seg_id), "")?;
    let mut chunks = Vec::new();
    let mut docs: Vec<TvDoc> = Vec::with_capacity(max_doc.max(0) as usize);
    while (docs.len() as i32) < max_doc {
        let doc_base = input.read_vint()?;
        if doc_base != docs.len() as i32 {
            return Err(CorruptIndex::msg(input.position(), format!("chunk docBase {doc_base} != expected {}", docs.len())));
        }
        let code = input.read_vint()? as u32;
        let payload_start = input.position();
        let chunk_docs = (code >> 1) as usize;
        docs.extend(read_chunk(&mut input, chunk_docs)?);
        chunks.push(RawChunk { docs: chunk_docs as u32, code, payload: tvd[payload_start..input.position()].to_vec() });
    }
    Ok(TvView { chunk_size: chunk_size as u32, packed_ints_version, num_chunks, num_dirty_chunks, num_dirty_docs, chunks, docs })
}

/// FieldsIndexReader's meta: the counts and the DirectMonotonic metadata of
/// its two arrays, then the pointers.
fn skip_fields_index_meta(meta: &mut ByteSliceInput, max_doc: i32) -> Result<()> {
    let num_docs = meta.read_le_i32()?;
    if num_docs != max_doc {
        return Err(CorruptIndex::msg(meta.position(), format!("expected {max_doc} docs, got {num_docs}")));
    }
    let block_shift = meta.read_le_i32()?;
    let num_values = meta.read_le_i32()? as i64;
    meta.read_le_i64()?; // docs start pointer
    let blocks = (num_values >> block_shift) + i64::from(num_values & ((1 << block_shift) - 1) != 0);
    for _array in 0..2 {
        for _ in 0..blocks {
            meta.read_le_i64()?; // min
            meta.read_le_i32()?; // average increment
            meta.read_le_i64()?; // offset
            meta.read_u8()?; // bits per value
        }
        meta.read_le_i64()?; // the array's end pointer
    }
    meta.read_le_i64()?; // max pointer
    Ok(())
}

/// Every document of a chunk, `input` past its header vints.
fn read_chunk(input: &mut ByteSliceInput, chunk_docs: usize) -> Result<Vec<TvDoc>> {
    let num_fields: Vec<usize> = if chunk_docs == 1 {
        vec![input.read_vint()? as usize]
    } else {
        block_packed_read(input, chunk_docs)?.into_iter().map(|v| v as usize).collect()
    };
    let total_fields: usize = num_fields.iter().sum();
    if total_fields == 0 {
        return Ok(vec![Vec::new(); chunk_docs]);
    }
    let token = input.read_u8()? as usize;
    let bits = (token & 0x1F) as u32;
    let mut distinct = token >> 5;
    if distinct == 0x07 {
        distinct += input.read_vint()? as usize;
    }
    distinct += 1;
    let field_nums: Vec<i32> = packed_read(input, distinct, bits)?.into_iter().map(|v| v as i32).collect();

    let slice = |input: &mut ByteSliceInput, len: usize| -> Result<Vec<u8>> { Ok(input.read_bytes(len)?.to_vec()) };
    let len = input.read_vlong()? as usize;
    let bytes = slice(input, len)?;
    let field_num_offs: Vec<usize> = direct_read(&bytes, total_fields, direct_bits_required((distinct - 1) as u64))?
        .into_iter()
        .map(|v| v as usize)
        .collect();
    if field_num_offs.iter().any(|o| *o >= distinct) {
        return Err(CorruptIndex::msg(input.position(), "field number offset out of range"));
    }
    let flags: Vec<u32> = match input.read_vint()? {
        0 => {
            let len = input.read_vint()? as usize;
            let bytes = slice(input, len)?;
            let per_field = direct_read(&bytes, distinct, FLAGS_BITS)?;
            field_num_offs.iter().map(|o| per_field[*o] as u32).collect()
        }
        1 => {
            let len = input.read_vint()? as usize;
            let bytes = slice(input, len)?;
            direct_read(&bytes, total_fields, FLAGS_BITS)?.into_iter().map(|v| v as u32).collect()
        }
        other => return Err(CorruptIndex::msg(input.position(), format!("invalid flags mode {other}"))),
    };
    let bits = input.read_vint()? as u32;
    let len = input.read_vint()? as usize;
    let bytes = slice(input, len)?;
    let num_terms: Vec<usize> = direct_read(&bytes, total_fields, bits)?.into_iter().map(|v| v as usize).collect();
    let total_terms: usize = num_terms.iter().sum();

    let prefixes = block_packed_read(input, total_terms)?;
    let suffixes = block_packed_read(input, total_terms)?;
    let freqs: Vec<i64> = block_packed_read(input, total_terms)?.into_iter().map(|v| v + 1).collect();

    // the totals per flag, field instance by field instance
    let (mut total_positions, mut total_offsets, mut total_payloads) = (0usize, 0usize, 0usize);
    let mut term_at = 0usize;
    let mut term_ranges = Vec::with_capacity(total_fields);
    for i in 0..total_fields {
        let range = term_at..term_at + num_terms[i];
        let sum: usize = freqs[range.clone()].iter().map(|f| *f as usize).sum();
        if flags[i] & POSITIONS != 0 {
            total_positions += sum;
        }
        if flags[i] & OFFSETS != 0 {
            total_offsets += sum;
        }
        if flags[i] & PAYLOADS != 0 {
            total_payloads += sum;
        }
        term_at = range.end;
        term_ranges.push(range);
    }
    let positions = if total_positions > 0 { block_packed_read(input, total_positions)? } else { Vec::new() };
    let (chars_per_term, starts, lengths) = if total_offsets > 0 {
        let mut cpt = Vec::with_capacity(distinct);
        for _ in 0..distinct {
            cpt.push(f32::from_bits(input.read_le_i32()? as u32));
        }
        let starts = block_packed_read(input, total_offsets)?;
        let lengths = block_packed_read(input, total_offsets)?;
        (cpt, starts, lengths)
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };
    let payload_lengths = if total_payloads > 0 { block_packed_read(input, total_payloads)? } else { Vec::new() };

    // the terms and payloads
    let total_len: i64 = suffixes.iter().sum::<i64>() + payload_lengths.iter().sum::<i64>();
    let mut data = Vec::with_capacity(total_len as usize);
    crate::lz4::decompress(input, total_len as usize, &mut data, 0)?;

    // documents, fields, terms, occurrences
    let mut docs = Vec::with_capacity(chunk_docs);
    let (mut field_at, mut pos_at, mut off_at, mut pay_at, mut data_at) = (0usize, 0usize, 0usize, 0usize, 0usize);
    for &n in &num_fields {
        let doc_fields = field_at..field_at + n;
        // the document's payloads follow all its term suffixes
        let suffix_len: usize = doc_fields
            .clone()
            .map(|i| term_ranges[i].clone().map(|t| suffixes[t] as usize).sum::<usize>())
            .sum();
        let mut payload_at = data_at + suffix_len;
        let mut doc = Vec::with_capacity(n);
        for i in doc_fields {
            let f = flags[i];
            let mut terms = Vec::with_capacity(num_terms[i]);
            let mut last: Vec<u8> = Vec::new();
            for t in term_ranges[i].clone() {
                let prefix = prefixes[t] as usize;
                let suffix = suffixes[t] as usize;
                if prefix > last.len() || data_at + suffix > data.len() {
                    return Err(CorruptIndex::msg(input.position(), "term out of range"));
                }
                let mut term = last[..prefix].to_vec();
                term.extend_from_slice(&data[data_at..data_at + suffix]);
                data_at += suffix;
                let freq = freqs[t] as usize;
                let mut occurrences = Vec::new();
                if f & (POSITIONS | OFFSETS) != 0 {
                    let (mut position, mut previous_start) = (0i32, 0i32);
                    for k in 0..freq {
                        let mut occ = TvOccurrence { position: -1, start_offset: -1, end_offset: -1, payload: Vec::new() };
                        let delta = if f & POSITIONS != 0 {
                            let d = positions[pos_at] as i32;
                            pos_at += 1;
                            position = position.wrapping_add(d);
                            occ.position = position;
                            d
                        } else {
                            0
                        };
                        if f & OFFSETS != 0 {
                            let cpt = chars_per_term[field_num_offs[i]];
                            let mut start = (starts[off_at] as i32).wrapping_add((cpt * delta as f32) as i32);
                            if k > 0 {
                                start = start.wrapping_add(previous_start);
                            }
                            let length = (lengths[off_at] as i32).wrapping_add((prefix + suffix) as i32);
                            off_at += 1;
                            occ.start_offset = start;
                            occ.end_offset = start.wrapping_add(length);
                            previous_start = start;
                        }
                        if f & PAYLOADS != 0 {
                            let l = payload_lengths[pay_at] as usize;
                            pay_at += 1;
                            if payload_at + l > data.len() {
                                return Err(CorruptIndex::msg(input.position(), "payload out of range"));
                            }
                            occ.payload = data[payload_at..payload_at + l].to_vec();
                            payload_at += l;
                        }
                        occurrences.push(occ);
                    }
                }
                last.clone_from(&term);
                terms.push(TvTerm { term, freq: freq as u32, occurrences });
            }
            doc.push(TvField {
                number: field_nums[field_num_offs[i]],
                positions: f & POSITIONS != 0,
                offsets: f & OFFSETS != 0,
                payloads: f & PAYLOADS != 0,
                terms,
            });
        }
        data_at = payload_at;
        field_at += n;
        docs.push(doc);
    }
    Ok(docs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(t: &str, occ: &[(i32, i32, i32)]) -> TvTerm {
        TvTerm {
            term: t.as_bytes().to_vec(),
            freq: occ.len() as u32,
            occurrences: occ
                .iter()
                .map(|&(p, s, e)| TvOccurrence { position: p, start_offset: s, end_offset: e, payload: Vec::new() })
                .collect(),
        }
    }

    #[test]
    fn block_packed_round_trips() {
        for values in [vec![0i64; 70], (0..200).collect(), vec![5, 5, 5], vec![-3, 7, 1 << 40, -1], vec![i64::MIN, i64::MAX]] {
            let mut out = Output::new();
            block_packed_write(&mut out, &values);
            let mut input = ByteSliceInput::new(&out.buf);
            assert_eq!(block_packed_read(&mut input, values.len()).unwrap(), values);
            assert_eq!(input.remaining(), 0);
        }
    }

    #[test]
    fn packed_ints_are_big_endian() {
        let mut out = Output::new();
        packed_write(&mut out, &[1, 2, 3], 3);
        // 001 010 011 -> 0010 1001 1(000 0000)
        assert_eq!(out.buf, vec![0b0010_1001, 0b1000_0000]);
    }

    #[test]
    fn documents_round_trip_through_the_files() {
        let id = [7u8; ID_LENGTH];
        let doc0: TvDoc = vec![TvField {
            number: 3,
            positions: true,
            offsets: true,
            payloads: false,
            terms: vec![term("brown", &[(1, 4, 9)]), term("fox", &[(2, 10, 13), (5, 30, 33)]), term("quick", &[(0, 0, 5)])],
        }];
        let mut bare = term("a", &[]);
        bare.freq = 2;
        let doc2: TvDoc = vec![
            TvField { number: 1, positions: false, offsets: false, payloads: false, terms: vec![bare] },
            TvField { number: 3, positions: true, offsets: false, payloads: false, terms: vec![term("z", &[(0, -1, -1)])] },
        ];
        let docs = [doc0, Vec::new(), doc2];
        let items: Vec<TvItem> = docs.iter().map(TvItem::Doc).collect();
        let (tvd, tvx, tvm) = build_term_vector_files(&id, &items);
        let view = read_term_vectors(&tvd, &tvx, &tvm, &id, 3).unwrap();
        assert_eq!(view.docs, docs.to_vec());
        assert_eq!(view.chunks.len(), 1);
        assert!(view.chunks[0].is_dirty());
        // a bulk copy writes the same bytes
        let copied = [TvItem::Chunk(&view.chunks[0])];
        assert_eq!(build_term_vector_files(&id, &copied).0, tvd);
    }
}
