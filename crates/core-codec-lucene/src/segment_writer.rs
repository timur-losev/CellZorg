// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (write sides of the
//   formats ported in this crate: SegmentInfos, Lucene99SegmentInfoFormat,
//   Lucene94FieldInfosFormat, Lucene104PostingsWriter,
//   Lucene90CompressingStoredFieldsWriter, FieldsIndexWriter,
//   LZ4WithPresetDictCompressionMode; DocumentsWriterPerThread
//   .sealFlushedSegment, IndexWriter.createCompoundFile, SegmentInfo files,
//   FreqProxTermsWriter.flush, Lucene103BlockTreeTermsWriter.TermsWriter.finish;
//   NumericUtils' sortable encodings)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Reusable segment building blocks (field infos, postings group, stored
// fields, .si, segments_N) plus a convenience vanilla-Lucene104 index writer.
// Deliberate limits are explicit panics, never silent: docFreq < 256,
// DOCS-only postings, no norms, dense doc values (vanilla writer only).

use std::collections::BTreeMap;
use std::path::Path;

use crate::codec_util::ID_LENGTH;
use crate::java_hash::JavaHashSet;
use crate::output::{self, Output};
use crate::stored_fields::StoredFieldsMode;
use crate::terms_writer;

pub const LUCENE_VERSION: (u32, u32, u32) = (10, 5, 2);

// ---------------- field infos ----------------

pub struct FieldSpec {
    pub name: String,
    pub number: i32,
    /// IndexOptions byte: 0 = NONE, 1 = DOCS (others unsupported here)
    pub index_options: u8,
    /// bits: 0x02 OMIT_NORMS, 0x08 soft-deletes marker
    pub bits: u8,
    /// DocValuesType byte: 0 NONE, 1 NUMERIC, 4 SORTED_SET
    pub dv_type: u8,
    /// DocValuesSkipIndexType byte: 0 NONE, 1 RANGE
    pub dv_skip_index: u8,
    /// (data_dims, index_dims, bytes_per_dim) when the field has points
    pub points: Option<(u32, u32, u32)>,
    pub attrs: Vec<(String, String)>,
    /// doc-values generation (-1 until a doc-values update is written)
    pub dv_gen: i64,
    /// (dimension, VectorEncoding ordinal, VectorSimilarityFunction ordinal)
    /// when the field has vectors
    pub vector: Option<(u32, u8, u8)>,
}

/// Lucene94FieldInfosFormat.write mirror.
pub fn build_fnm(fields: &[FieldSpec], seg_id: &[u8; ID_LENGTH]) -> Vec<u8> {
    let mut fnm = Output::new();
    fnm.write_index_header("Lucene94FieldInfos", 2, seg_id, "");
    fnm.write_vint(fields.len() as u32);
    for f in fields {
        fnm.write_string(&f.name);
        fnm.write_vint(f.number as u32);
        fnm.write_u8(f.bits);
        fnm.write_u8(f.index_options);
        fnm.write_u8(f.dv_type);
        fnm.write_u8(f.dv_skip_index); // DocValuesSkipIndexType
        fnm.write_le_i64(f.dv_gen);
        // FieldInfo.attributes is a java.util.HashMap that putAttribute
        // copies for each put: written in its iteration order
        let keys: Vec<&str> = f.attrs.iter().map(|(k, _)| k.as_str()).collect();
        let refs: Vec<(&str, &str)> = crate::java_hash::put_attribute_order(&keys)
            .into_iter()
            .map(|i| (f.attrs[i].0.as_str(), f.attrs[i].1.as_str()))
            .collect();
        fnm.write_map_of_strings(&refs);
        match f.points {
            None => fnm.write_vint(0),
            Some((dims, index_dims, num_bytes)) => {
                fnm.write_vint(dims);
                fnm.write_vint(index_dims);
                fnm.write_vint(num_bytes);
            }
        }
        // vectorDimension, VectorEncoding, VectorSimilarityFunction (FLOAT32
        // and EUCLIDEAN, the defaults, for a field without vectors)
        let (dims, encoding, similarity) = f.vector.unwrap_or((0, 1, 0));
        fnm.write_vint(dims);
        fnm.write_u8(encoding);
        fnm.write_u8(similarity);
    }
    fnm.write_footer();
    fnm.buf
}

// ---------------- postings group (one per-field format suffix) ----------------

pub struct PostingsGroup {
    pub doc: Vec<u8>,
    pub pos: Option<Vec<u8>>,
    pub pay: Option<Vec<u8>>,
    pub psm: Vec<u8>,
    pub tim: Vec<u8>,
    pub tip: Vec<u8>,
    pub tmd: Vec<u8>,
}

pub struct FieldPostingsIn {
    pub opts: crate::postings_writer::IndexOpts,
    /// FieldInfo.hasPayloads
    pub payloads: bool,
    /// term -> postings (docs ascending; positions required for Positions)
    pub terms: BTreeMap<Vec<u8>, Vec<crate::postings_writer::Posting>>,
}

/// Write one Lucene104 postings group under the given per-field segment
/// suffix. `fields` are (field number, postings) in write order, which is
/// field-NAME order (PerFieldPostingsFormat collects a group's fields in a
/// TreeSet; see `sort_by_field_name`). `segment_has_prox`: whether ANY field
/// of the SEGMENT (not just this group) has positions — it gates .pos file
/// creation and the .psm pos-length slot, exactly like Lucene's
/// fieldInfos.hasProx(). `segment_has_pay` likewise gates the .pay file
/// and its .psm slot (fieldInfos.hasOffsets() || hasPayloads()): a group
/// without offset or payload fields still gets one.
pub fn build_postings_group(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    fields: &[(i32, FieldPostingsIn)],
    segment_has_prox: bool,
    segment_has_pay: bool,
) -> PostingsGroup {
    use crate::postings_writer::{IndexOpts, PostingsWriter};

    let mut doc_out = Output::new();
    doc_out.write_index_header("Lucene104PostingsWriterDoc", 0, seg_id, suffix);
    let mut pos_out = if segment_has_prox {
        let mut p = Output::new();
        p.write_index_header("Lucene104PostingsWriterPos", 0, seg_id, suffix);
        Some(p)
    } else {
        None
    };
    // .pay: a segment whose fields have offsets or payloads
    let mut pay_out = if segment_has_prox && segment_has_pay {
        let mut p = Output::new();
        p.write_index_header("Lucene104PostingsWriterPay", 0, seg_id, suffix);
        Some(p)
    } else {
        None
    };

    struct TermMeta {
        term: Vec<u8>,
        state: crate::postings::IntBlockTermState,
    }
    let mut field_terms: Vec<(i32, &FieldPostingsIn, Vec<TermMeta>)> = Vec::new();
    let mut max_num_impacts = 0i32;
    let mut max_impact_bytes = 0i32;
    let mut max_num_impacts_l1 = 0i32;
    let mut max_impact_bytes_l1 = 0i32;
    // FreqProxTermsWriter.flush hands the postings format only the fields
    // with at least one term (a field whose values produced no tokens, e.g.
    // an empty string, is in FieldInfos and norms but not in the terms
    // dictionary); BlockTreeTermsWriter.TermsWriter.finish likewise writes
    // nothing for numTerms == 0
    for (field, input) in fields.iter().filter(|(_, input)| !input.terms.is_empty()) {
        let mut metas = Vec::new();
        {
            let mut pw = PostingsWriter::new(&mut doc_out, pos_out.as_mut(), pay_out.as_mut(), input.opts).with_payloads(input.payloads);
            for (term, postings) in &input.terms {
                let state = pw.write_term(postings);
                metas.push(TermMeta { term: term.clone(), state });
            }
            max_num_impacts = max_num_impacts.max(pw.max_num_impacts_l0);
            max_impact_bytes = max_impact_bytes.max(pw.max_impact_bytes_l0);
            max_num_impacts_l1 = max_num_impacts_l1.max(pw.max_num_impacts_l1);
            max_impact_bytes_l1 = max_impact_bytes_l1.max(pw.max_impact_bytes_l1);
        }
        field_terms.push((*field, input, metas));
    }
    doc_out.write_footer();
    let doc_len = doc_out.len();
    let pos_len = pos_out.as_mut().map(|p| {
        p.write_footer();
        p.len()
    });
    let pay_len = pay_out.as_mut().map(|p| {
        p.write_footer();
        p.len()
    });

    let mut psm = Output::new();
    psm.write_index_header("Lucene104PostingsWriterMeta", 0, seg_id, suffix);
    psm.write_le_i32(max_num_impacts);
    psm.write_le_i32(max_impact_bytes);
    psm.write_le_i32(max_num_impacts_l1);
    psm.write_le_i32(max_impact_bytes_l1);
    psm.write_le_i64(doc_len as i64);
    if let Some(pl) = pos_len {
        psm.write_le_i64(pl as i64);
        if let Some(pl) = pay_len {
            psm.write_le_i64(pl as i64);
        }
    }
    psm.write_footer();

    let mut tim = Output::new();
    tim.write_index_header("BlockTreeTermsDict", 0, seg_id, suffix);
    let mut tip = Output::new();
    tip.write_index_header("BlockTreeTermsIndex", 0, seg_id, suffix);
    let mut tmd_fields = Output::new();

    for (field, input, metas) in &field_terms {
        let mut tw = terms_writer::TermsWriter::new(&mut tim, input.opts).with_payloads(input.payloads);
        for m in metas {
            tw.write_term(m.term.clone(), m.state.clone());
        }
        let trie = tw.finish();

        let num_terms = metas.len() as u64;
        let sum_doc_freq: u64 = metas.iter().map(|m| m.state.doc_freq as u64).sum();
        let sum_ttf: u64 = metas.iter().map(|m| m.state.total_term_freq as u64).sum();
        let doc_count = {
            let mut set: std::collections::BTreeSet<i32> = std::collections::BTreeSet::new();
            for postings in input.terms.values() {
                set.extend(postings.iter().map(|p| p.doc));
            }
            set.len() as u32
        };
        tmd_fields.write_vint(*field as u32);
        tmd_fields.write_vlong(num_terms);
        if input.opts != IndexOpts::Docs {
            tmd_fields.write_vlong(sum_ttf);
        }
        tmd_fields.write_vlong(sum_doc_freq);
        tmd_fields.write_vint(doc_count);
        let min_term = &metas.first().expect("non-empty").term;
        let max_term = &metas.last().expect("non-empty").term;
        tmd_fields.write_vint(min_term.len() as u32);
        tmd_fields.write_bytes(min_term);
        tmd_fields.write_vint(max_term.len() as u32);
        tmd_fields.write_bytes(max_term);
        trie.save(&mut tmd_fields, &mut tip);
    }

    tim.write_footer();
    let tim_len = tim.len();
    tip.write_footer();
    let tip_len = tip.len();

    let mut tmd = Output::new();
    tmd.write_index_header("BlockTreeTermsMeta", 0, seg_id, suffix);
    tmd.write_index_header("Lucene104PostingsWriterTerms", 0, seg_id, suffix);
    tmd.write_vint(256); // BLOCK_SIZE
    tmd.write_vint(field_terms.len() as u32);
    tmd.write_bytes(&tmd_fields.buf);
    tmd.write_le_i64(tip_len as i64); // indexLength
    tmd.write_le_i64(tim_len as i64); // termsLength
    tmd.write_footer();

    PostingsGroup {
        doc: doc_out.buf,
        pos: pos_out.map(|p| p.buf),
        pay: pay_out.map(|p| p.buf),
        psm: psm.buf,
        tim: tim.buf,
        tip: tip.buf,
        tmd: tmd.buf,
    }
}

/// Order a postings group's fields by name as Java's String.compareTo does
/// (UTF-16 code units), the order Lucene writes them in.
pub fn sort_by_field_name<T>(fields: &mut [(i32, T)], name_of: impl Fn(i32) -> String) {
    fields.sort_by_cached_key(|(n, _)| name_of(*n).encode_utf16().collect::<Vec<u16>>());
}

// ---------------- stored fields ----------------

#[derive(Clone, Debug)]
pub enum StoredW {
    Str(String),
    Bin(Vec<u8>),
    Int(i32),
    Float(f32),
    Long(i64),
    Double(f64),
}

/// Lucene90CompressingStoredFieldsWriter.writeZFloat
fn write_zfloat(out: &mut Output, f: f32) {
    let int_val = f as i32; // Java (int) cast: saturating, NaN -> 0
    let bits = f.to_bits() as i32;
    if f == int_val as f32 && (-1..=0x7D).contains(&int_val) && bits != (-0.0f32).to_bits() as i32 {
        out.write_u8((0x80 | (1 + int_val)) as u8);
    } else if (bits as u32 >> 31) == 0 {
        out.write_u8((bits >> 24) as u8);
        out.write_le_i16((bits as u32 >> 8) as i16);
        out.write_u8(bits as u8);
    } else {
        out.write_u8(0xFF);
        out.write_le_i32(bits);
    }
}

/// Lucene90CompressingStoredFieldsWriter.writeZDouble
fn write_zdouble(out: &mut Output, d: f64) {
    let int_val = d as i32;
    let bits = d.to_bits() as i64;
    if d == int_val as f64 && (-1..=0x7C).contains(&int_val) && bits != (-0.0f64).to_bits() as i64 {
        out.write_u8((0x80 | (int_val + 1)) as u8);
    } else if d == (d as f32) as f64 {
        out.write_u8(0xFE);
        out.write_le_i32((d as f32).to_bits() as i32);
    } else if (bits as u64 >> 63) == 0 {
        out.write_u8((bits >> 56) as u8);
        out.write_le_i32((bits as u64 >> 24) as i32);
        out.write_le_i16((bits as u64 >> 8) as i16);
        out.write_u8(bits as u8);
    } else {
        out.write_u8(0xFF);
        out.write_le_i64(bits);
    }
}

/// Lucene90CompressingStoredFieldsWriter.writeTLong (timestamp-friendly).
fn write_tlong(out: &mut Output, mut l: i64) {
    const SECOND: i64 = 1000;
    const HOUR: i64 = 60 * 60 * SECOND;
    const DAY: i64 = 24 * HOUR;
    let mut header: u64 = if l % SECOND != 0 {
        0
    } else if l % DAY == 0 {
        l /= DAY;
        0xC0
    } else if l % HOUR == 0 {
        l /= HOUR;
        0x80
    } else {
        l /= SECOND;
        0x40
    };
    let zig = ((l << 1) ^ (l >> 63)) as u64;
    header |= zig & 0x1F;
    let upper = zig >> 5;
    if upper != 0 {
        header |= 0x20;
    }
    out.write_u8(header as u8);
    if upper != 0 {
        out.write_vlong(upper);
    }
}

/// Serialize one document's stored fields (numStoredFields counted separately).
pub fn encode_stored_doc(fields: &[(i32, StoredW)]) -> Vec<u8> {
    let mut blob = Output::new();
    for (num, v) in fields {
        let info = (*num as u64) << 3;
        match v {
            StoredW::Str(s) => {
                blob.write_vlong(info); // STRING = 0
                blob.write_string(s);
            }
            StoredW::Bin(b) => {
                blob.write_vlong(info | 1); // BYTE_ARR = 1
                blob.write_vint(b.len() as u32);
                blob.write_bytes(b);
            }
            StoredW::Int(i) => {
                blob.write_vlong(info | 2); // NUMERIC_INT = 2
                blob.write_vint(((i << 1) ^ (i >> 31)) as u32); // writeZInt
            }
            StoredW::Float(f) => {
                blob.write_vlong(info | 3); // NUMERIC_FLOAT = 3
                write_zfloat(&mut blob, *f);
            }
            StoredW::Long(l) => {
                blob.write_vlong(info | 4); // NUMERIC_LONG = 4
                write_tlong(&mut blob, *l);
            }
            StoredW::Double(d) => {
                blob.write_vlong(info | 5); // NUMERIC_DOUBLE = 5
                write_zdouble(&mut blob, *d);
            }
        }
    }
    blob.buf
}

/// LZ4WithPresetDictCompressor.compress: a dictionary of len/20 bytes (at
/// most 64 KiB) compressed on its own, then ~10 sub-blocks each compressed
/// with that dictionary; vint lengths first, then the concatenated streams.
/// `ht` is the writer's single FastCompressionHashTable, carried across
/// calls exactly as Lucene carries it (its stale entries can still match).
fn lz4_preset_dict_compress(input: &[u8], out: &mut Output, ht: &mut crate::lz4::FastHashTable) {
    const NUM_SUB_BLOCKS: usize = 10;
    const DICT_SIZE_FACTOR: usize = 2;
    let len = input.len();
    let dict_length = (crate::lz4::MAX_DISTANCE as usize).min(len / (NUM_SUB_BLOCKS * DICT_SIZE_FACTOR));
    let block_length = (len - dict_length).div_ceil(NUM_SUB_BLOCKS);
    out.write_vint(dict_length as u32);
    out.write_vint(block_length as u32);
    let mut compressed = Output::new();
    let mut buffer = vec![0u8; dict_length + block_length];
    buffer[..dict_length].copy_from_slice(&input[..dict_length]);
    let before = compressed.len();
    crate::lz4::compress_with_dictionary(&buffer, 0, 0, dict_length, &mut compressed, ht);
    out.write_vint((compressed.len() - before) as u32);
    let mut start = dict_length;
    while start < len {
        let l = block_length.min(len - start);
        buffer[dict_length..dict_length + l].copy_from_slice(&input[start..start + l]);
        let before = compressed.len();
        crate::lz4::compress_with_dictionary(&buffer, 0, dict_length, l, &mut compressed, ht);
        out.write_vint((compressed.len() - before) as u32);
        start += block_length;
    }
    out.write_bytes(&compressed.buf);
}

/// LZ4WithPresetDictCompressionMode.newCompressor: a compressor owning the
/// writer's hash table.
pub(crate) fn lz4_preset_dict_compressor() -> Box<dyn FnMut(&[u8], &mut Output)> {
    let mut ht = crate::lz4::FastHashTable::new();
    Box::new(move |input, out| lz4_preset_dict_compress(input, out, &mut ht))
}

/// What the stored-fields writer receives: a document to buffer (its
/// serialized fields and their count), or, in a bulk merge, a chunk of
/// another segment copied as it is.
pub enum StoredItem<'a> {
    Doc { blob: &'a [u8], num_fields: u32 },
    Chunk(&'a crate::stored_fields::RawChunk),
}

/// Build .fdt/.fdx/.fdm. Documents are split into chunks like Lucene:
/// flush at the mode's documents per chunk or chunk size of buffered bytes
/// (BEST_SPEED: 1024 docs, 80 KiB); the final partial chunk is a forced
/// (dirty) flush; chunks of >= 2x the chunk size are "sliced" and
/// compressed in chunk-size pieces.
pub fn build_stored_files(
    seg_id: &[u8; ID_LENGTH],
    doc_blobs: &[Vec<u8>],
    num_fields: &[u32],
    mode: &StoredFieldsMode,
) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let items: Vec<StoredItem> =
        doc_blobs.iter().zip(num_fields).map(|(b, n)| StoredItem::Doc { blob: b, num_fields: *n }).collect();
    build_stored_files_from(seg_id, &items, mode)
}

/// Lucene90CompressingStoredFieldsWriter fed item by item: documents are
/// buffered and flushed into a chunk when the buffer reaches
/// maxDocsPerChunk documents or chunkSize bytes; a copied chunk first
/// force-flushes the buffer (a dirty chunk), then gets a new index entry
/// and its header rebased onto the documents written so far (copyChunks);
/// finish force-flushes what is left.
pub fn build_stored_files_from(
    seg_id: &[u8; ID_LENGTH],
    items: &[StoredItem],
    mode: &StoredFieldsMode,
) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    assert!(!items.is_empty(), "a segment holds at least one document");
    let mut w = StoredWriter {
        fdt: Output::new(),
        buffered: Vec::new(),
        buffered_bytes: 0,
        doc_base: 0,
        chunk_doc_counts: Vec::new(),
        chunk_start_fps: Vec::new(),
        num_dirty_chunks: 0,
        num_dirty_docs: 0,
        chunk_size: mode.chunk_size,
        compress: (mode.new_compressor)(),
    };
    w.fdt.write_index_header(mode.format_name, 1, seg_id, "");
    for item in items {
        match item {
            StoredItem::Doc { blob, num_fields } => {
                w.buffered_bytes += blob.len();
                w.buffered.push((blob, *num_fields));
                if w.buffered.len() >= mode.max_docs_per_chunk || w.buffered_bytes >= mode.chunk_size {
                    w.flush(false);
                }
            }
            StoredItem::Chunk(chunk) => {
                if !w.buffered.is_empty() {
                    w.flush(true);
                }
                w.chunk_start_fps.push(w.fdt.len() as i64);
                w.chunk_doc_counts.push(chunk.docs as i64);
                w.fdt.write_vint(w.doc_base); // rebase
                w.fdt.write_vint(chunk.code);
                w.fdt.write_bytes(&chunk.payload);
                w.doc_base += chunk.docs;
                if chunk.is_dirty() {
                    w.num_dirty_chunks += 1;
                    w.num_dirty_docs += chunk.docs as u64;
                }
            }
        }
    }
    if !w.buffered.is_empty() {
        w.flush(true);
    }
    let StoredWriter { mut fdt, doc_base, chunk_doc_counts, chunk_start_fps, num_dirty_chunks, num_dirty_docs, .. } = w;
    let num_docs = doc_base as usize;
    let max_pointer = fdt.len();
    fdt.write_footer();

    let mut fdm = Output::new();
    fdm.write_index_header("Lucene90FieldsIndexMeta", 1, seg_id, "");
    fdm.write_vint(mode.chunk_size as u32);
    let fdx = write_fields_index(&mut fdm, seg_id, "Lucene90FieldsIndex", num_docs, &chunk_doc_counts, &chunk_start_fps, max_pointer);
    fdm.write_vlong(chunk_doc_counts.len() as u64);
    fdm.write_vlong(num_dirty_chunks);
    fdm.write_vlong(num_dirty_docs);
    fdm.write_footer();
    (fdt.buf, fdx, fdm.buf)
}

/// FieldsIndexWriter.finish: the chunk index of a compressing stored-fields
/// or term-vectors format, `codec_name` + "Idx" (returned), its metadata
/// appended to `meta`: the documents before each chunk and each chunk's
/// start pointer as DirectMonotonic blocks of 2^10 values.
pub fn write_fields_index(
    meta: &mut Output,
    seg_id: &[u8; ID_LENGTH],
    codec_name: &str,
    num_docs: usize,
    chunk_doc_counts: &[i64],
    chunk_start_fps: &[i64],
    max_pointer: u64,
) -> Vec<u8> {
    let num_chunks = chunk_doc_counts.len();
    let mut docs_cumulative: Vec<i64> = Vec::with_capacity(num_chunks + 1);
    docs_cumulative.push(0);
    for c in chunk_doc_counts {
        docs_cumulative.push(docs_cumulative.last().expect("non-empty") + c);
    }
    let mut pointers: Vec<i64> = chunk_start_fps.to_vec();
    pointers.push(max_pointer as i64);

    let mut idx = Output::new();
    idx.write_index_header(&format!("{codec_name}Idx"), 0, seg_id, "");
    meta.write_le_i32(num_docs as i32); // numDocs
    meta.write_le_i32(10); // blockShift
    meta.write_le_i32((num_chunks + 1) as i32);
    meta.write_le_i64(idx.len() as i64);
    let base = idx.len();
    output::direct_monotonic_write(meta, &mut idx, base, &docs_cumulative, 10);
    meta.write_le_i64(idx.len() as i64);
    let base = idx.len();
    output::direct_monotonic_write(meta, &mut idx, base, &pointers, 10);
    meta.write_le_i64(idx.len() as i64);
    meta.write_le_i64(max_pointer as i64);
    idx.write_footer();
    idx.buf
}

/// The writer's state between documents (JVM artifact not carried over:
/// the reused ByteBuffersDataOutput and the growable arrays of counts).
struct StoredWriter<'a> {
    fdt: Output,
    buffered: Vec<(&'a [u8], u32)>,
    buffered_bytes: usize,
    doc_base: u32,
    chunk_doc_counts: Vec<i64>,
    chunk_start_fps: Vec<i64>,
    num_dirty_chunks: u64,
    num_dirty_docs: u64,
    chunk_size: usize,
    /// the mode's compressor (Compressor.compress)
    compress: Box<dyn FnMut(&[u8], &mut Output)>,
}

impl StoredWriter<'_> {
    /// Lucene90CompressingStoredFieldsWriter.flush(force).
    fn flush(&mut self, force: bool) {
        let chunk_docs = self.buffered.len();
        if force {
            self.num_dirty_chunks += 1;
            self.num_dirty_docs += chunk_docs as u64;
        }
        let chunk_bytes: Vec<u8> = self.buffered.iter().flat_map(|(b, _)| b.iter().copied()).collect();
        let sliced = chunk_bytes.len() >= 2 * self.chunk_size;
        self.chunk_start_fps.push(self.fdt.len() as i64);
        self.chunk_doc_counts.push(chunk_docs as i64);
        let fdt = &mut self.fdt;
        fdt.write_vint(self.doc_base);
        fdt.write_vint((chunk_docs as u32) << 2 | if force { 2 } else { 0 } | sliced as u32);
        if chunk_docs == 1 {
            fdt.write_vint(self.buffered[0].1);
            fdt.write_vint(self.buffered[0].0.len() as u32);
        } else {
            let counts: Vec<u32> = self.buffered.iter().map(|(_, n)| *n).collect();
            let lengths: Vec<u32> = self.buffered.iter().map(|(b, _)| b.len() as u32).collect();
            write_stored_ints(fdt, &counts);
            write_stored_ints(fdt, &lengths);
        }
        if sliced {
            for piece in chunk_bytes.chunks(self.chunk_size) {
                (self.compress)(piece, fdt);
            }
        } else {
            (self.compress)(&chunk_bytes, fdt);
        }
        self.doc_base += chunk_docs as u32;
        self.buffered.clear();
        self.buffered_bytes = 0;
    }
}

// ---------------- .si and segments_N ----------------

pub struct SiParams<'a> {
    pub seg_id: &'a [u8; ID_LENGTH],
    pub max_doc: i32,
    /// SegmentInfo.files() in its iteration order (see segment_file_set)
    pub files: Vec<String>,
    pub compound: bool,
    /// SegmentInfo.hasBlocks
    pub has_blocks: bool,
    /// SegmentInfo.getIndexSort (empty: none)
    pub index_sort: &'a [crate::index_sort::SortField],
    pub attributes: Vec<(String, String)>,
    pub diagnostics: Vec<(String, String)>,
}

/// Lucene99SegmentInfoFormat.write mirror.
pub fn build_si(p: &SiParams) -> Vec<u8> {
    let mut si = Output::new();
    si.write_index_header("Lucene90SegmentInfo", 0, p.seg_id, "");
    si.write_le_i32(LUCENE_VERSION.0 as i32);
    si.write_le_i32(LUCENE_VERSION.1 as i32);
    si.write_le_i32(LUCENE_VERSION.2 as i32);
    si.write_u8(1); // hasMinVersion
    si.write_le_i32(LUCENE_VERSION.0 as i32);
    si.write_le_i32(LUCENE_VERSION.1 as i32);
    si.write_le_i32(LUCENE_VERSION.2 as i32);
    si.write_le_i32(p.max_doc);
    // SegmentInfo.YES = 1, NO = -1
    si.write_u8(if p.compound { 1 } else { 0xFF }); // isCompoundFile
    si.write_u8(if p.has_blocks { 1 } else { 0xFF }); // hasBlocks
    // diagnostics and attributes are Map.copyOf maps in Lucene, whose
    // iteration order is randomized per JVM run: any order is faithful
    let diags: Vec<(&str, &str)> = p.diagnostics.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    si.write_map_of_strings(&diags);
    let file_refs: Vec<&str> = p.files.iter().map(String::as_str).collect();
    si.write_set_of_strings(&file_refs);
    let attrs: Vec<(&str, &str)> = p.attributes.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    si.write_map_of_strings(&attrs);
    si.write_vint(p.index_sort.len() as u32);
    for f in p.index_sort {
        f.write(&mut si);
    }
    si.write_footer();
    si.buf
}

/// The files of a freshly flushed segment as SegmentInfo.files() holds
/// them: TrackingDirectoryWrapper records created files in a HashSet, DWPT
/// copies it (`new HashSet<>(created)`) into SegmentInfo.setFiles, which
/// re-adds them into a fresh HashSet. `creation_order` is the order the
/// codec created the files in; it only matters for names sharing a bucket.
/// IndexWriter.createCompoundFile and the .si write go through the same
/// steps (then SegmentInfo.addFile for the .si itself).
pub fn segment_file_set(creation_order: &[&str]) -> JavaHashSet {
    let mut created = JavaHashSet::new();
    for f in creation_order {
        created.insert(f);
    }
    let copy = JavaHashSet::from_collection(created.iter());
    let mut files = JavaHashSet::new();
    for f in copy.iter() {
        files.insert(f);
    }
    files
}

/// DocumentsWriterPerThread.sealFlushedSegment (no deletes, no index sort):
/// `files` are the codec's files in the order the flush created them. With
/// `compound` they are packed into .cfs/.cfe (IndexWriter.createCompoundFile),
/// then the .si is written listing the segment's final file set. Returns
/// the files to put on disk.
pub fn seal_flushed_segment(
    seg: &str,
    seg_id: &[u8; ID_LENGTH],
    max_doc: i32,
    files: Vec<(String, Vec<u8>)>,
    compound: bool,
    has_blocks: bool,
    index_sort: &[crate::index_sort::SortField],
    attributes: Vec<(String, String)>,
    diagnostics: Vec<(String, String)>,
) -> Vec<(String, Vec<u8>)> {
    let created: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    let file_set = segment_file_set(&created);
    let mut out: Vec<(String, Vec<u8>)> = if compound {
        let by_name: BTreeMap<&str, &Vec<u8>> = files.iter().map(|(n, b)| (n.as_str(), b)).collect();
        let ordered: Vec<(String, Vec<u8>)> =
            file_set.iter().map(|n| (n.to_string(), by_name[n].clone())).collect();
        let (cfs, cfe) = crate::compound::write_compound(seg_id, &ordered)
            .expect("segment files carry this segment's id and valid footers");
        vec![(format!("{seg}.cfs"), cfs), (format!("{seg}.cfe"), cfe)]
    } else {
        files
    };
    // the .si lists the files then current (CFS files replace the others),
    // plus itself (SegmentInfo.addFile in the .si writer)
    let current: Vec<&str> = out.iter().map(|(n, _)| n.as_str()).collect();
    let mut si_files = if compound { segment_file_set(&current) } else { file_set };
    let si_name = format!("{seg}.si");
    si_files.insert(&si_name);
    let si = build_si(&SiParams {
        seg_id,
        max_doc,
        files: si_files.iter().map(str::to_string).collect(),
        compound,
        has_blocks,
        index_sort,
        attributes,
        diagnostics,
    });
    out.push((si_name, si));
    out
}

/// One SegmentCommitInfo of a commit point.
#[derive(Debug, Clone)]
pub struct CommitSegment {
    pub name: String,
    pub id: [u8; ID_LENGTH],
    /// SegmentCommitInfo id (Lucene 10 writes one per segment; a new random
    /// id whenever a deletes / field-infos / doc-values generation advances)
    pub sci_id: [u8; ID_LENGTH],
    pub codec: String,
    pub del_gen: i64,
    pub del_count: i32,
    pub field_infos_gen: i64,
    pub dv_gen: i64,
    pub soft_del_count: i32,
    /// fieldInfosFiles, in java.util.HashSet iteration order
    pub field_infos_files: Vec<String>,
    /// dvUpdatesFiles: field number -> files (HashSet iteration order),
    /// in the Integer-keyed HashMap's iteration order
    pub dv_update_files: Vec<(i32, Vec<String>)>,
}

impl Default for CommitSegment {
    fn default() -> Self {
        CommitSegment {
            name: String::new(),
            id: [0; ID_LENGTH],
            sci_id: [0; ID_LENGTH],
            codec: String::new(),
            del_gen: -1,
            del_count: 0,
            field_infos_gen: -1,
            dv_gen: -1,
            soft_del_count: 0,
            field_infos_files: Vec::new(),
            dv_update_files: Vec::new(),
        }
    }
}

pub struct CommitParams<'a> {
    pub commit_id: &'a [u8; ID_LENGTH],
    pub generation: u64,
    pub sis_version: i64,
    pub counter: u64,
    pub segments: &'a [CommitSegment],
    /// written in this order (callers pass Java HashMap iteration order)
    pub user_data: Vec<(String, String)>,
}

/// SegmentInfos.write mirror. Returns (file_name, bytes).
pub fn build_segments_n(p: &CommitParams) -> (String, Vec<u8>) {
    let mut sis = Output::new();
    sis.write_index_header("segments", 10, p.commit_id, &to_base36(p.generation));
    sis.write_vint(LUCENE_VERSION.0);
    sis.write_vint(LUCENE_VERSION.1);
    sis.write_vint(LUCENE_VERSION.2);
    sis.write_vint(LUCENE_VERSION.0); // indexCreatedVersionMajor
    sis.write_be_i64(p.sis_version);
    sis.write_vlong(p.counter);
    sis.write_be_i32(p.segments.len() as i32);
    if !p.segments.is_empty() {
        sis.write_vint(LUCENE_VERSION.0); // minSegmentLuceneVersion
        sis.write_vint(LUCENE_VERSION.1);
        sis.write_vint(LUCENE_VERSION.2);
    }
    for seg in p.segments {
        sis.write_string(&seg.name);
        sis.write_bytes(&seg.id);
        sis.write_string(&seg.codec);
        sis.write_be_i64(seg.del_gen);
        sis.write_be_i32(seg.del_count);
        sis.write_be_i64(seg.field_infos_gen);
        sis.write_be_i64(seg.dv_gen);
        sis.write_be_i32(seg.soft_del_count);
        sis.write_u8(1); // SegmentCommitInfo id present
        sis.write_bytes(&seg.sci_id);
        let fi_files: Vec<&str> = seg.field_infos_files.iter().map(String::as_str).collect();
        sis.write_set_of_strings(&fi_files);
        sis.write_be_i32(seg.dv_update_files.len() as i32);
        for (field, files) in &seg.dv_update_files {
            sis.write_be_i32(*field);
            let names: Vec<&str> = files.iter().map(String::as_str).collect();
            sis.write_set_of_strings(&names);
        }
    }
    let ud: Vec<(&str, &str)> = p.user_data.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    sis.write_map_of_strings(&ud);
    sis.write_footer();
    (format!("segments_{}", to_base36(p.generation)), sis.buf)
}

/// StringHelper.randomId: a 128-bit id unique within this process and
/// unlikely to repeat across processes (clock, process id and a counter run
/// through splitmix64; the JVM's xorshift128 state is an artifact).
pub fn new_segment_id(salt: u8) -> [u8; ID_LENGTH] {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    fn splitmix(mut z: u64) -> u64 {
        z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos() as u64;
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let seed = t ^ ((std::process::id() as u64) << 32) ^ (salt as u64);
    let a = splitmix(seed ^ splitmix(n));
    let b = splitmix(a ^ n.rotate_left(17));
    let mut id = [0u8; ID_LENGTH];
    id[..8].copy_from_slice(&a.to_le_bytes());
    id[8..].copy_from_slice(&b.to_le_bytes());
    id
}

/// NumericUtils.longToSortableBytes: flip the sign bit, big-endian.
pub fn long_to_sortable_bytes(v: i64) -> Vec<u8> {
    ((v ^ i64::MIN) as u64).to_be_bytes().to_vec()
}

/// NumericUtils.sortableBytesToLong (LongPoint.decodeDimension): the
/// inverse of long_to_sortable_bytes over the first 8 bytes.
pub fn sortable_bytes_to_long(b: &[u8]) -> i64 {
    let bytes: [u8; 8] = b[..8].try_into().expect("8 bytes");
    i64::from_be_bytes(bytes) ^ i64::MIN
}

/// NumericUtils.intToSortableBytes: flip the sign bit, big-endian.
pub fn int_to_sortable_bytes(v: i32) -> Vec<u8> {
    ((v ^ i32::MIN) as u32).to_be_bytes().to_vec()
}

/// NumericUtils.floatToSortableInt: the raw bits with the magnitude bits
/// flipped for negative values, so the ints sort like the floats.
pub fn float_to_sortable_int(f: f32) -> i32 {
    let bits = f.to_bits() as i32;
    bits ^ ((bits >> 31) & 0x7fff_ffff)
}

/// NumericUtils.doubleToSortableLong
pub fn double_to_sortable_long(d: f64) -> i64 {
    let bits = d.to_bits() as i64;
    bits ^ ((bits >> 63) & 0x7fff_ffff_ffff_ffff)
}

/// NumericUtils.sortableIntToFloat: the inverse of float_to_sortable_int
/// (the same bit flip).
pub fn sortable_int_to_float(i: i32) -> f32 {
    f32::from_bits((i ^ ((i >> 31) & 0x7fff_ffff)) as u32)
}

/// NumericUtils.sortableLongToDouble
pub fn sortable_long_to_double(l: i64) -> f64 {
    f64::from_bits((l ^ ((l >> 63) & 0x7fff_ffff_ffff_ffff)) as u64)
}

pub fn to_base36(mut n: u64) -> String {
    if n == 0 {
        return "0".into();
    }
    const D: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    while n > 0 {
        out.push(D[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).expect("ascii")
}

/// StoredFieldsInts.writeInts mirror: 128-value blocks stored as interleaved
/// LE longs (lane order matches readInts8/16/32), remainder as plain values.
pub fn write_stored_ints(out: &mut Output, values: &[u32]) {
    assert!(values.len() > 1, "single-doc chunks use plain vints");
    let all_equal = values.iter().all(|v| *v == values[0]);
    if all_equal {
        out.write_u8(0);
        out.write_vint(values[0]);
        return;
    }
    let max = values.iter().fold(0u32, |a, v| a | *v);
    let mut k = 0usize;
    if max <= 0xFF {
        out.write_u8(8);
        while k + 128 <= values.len() {
            for i in 0..16 {
                let mut l: u64 = 0;
                for lane in 0..8 {
                    l |= (values[k + i + 16 * lane] as u64) << (56 - 8 * lane);
                }
                out.write_le_i64(l as i64);
            }
            k += 128;
        }
        for v in &values[k..] {
            out.write_u8(*v as u8);
        }
    } else if max <= 0xFFFF {
        out.write_u8(16);
        while k + 128 <= values.len() {
            for i in 0..32 {
                let mut l: u64 = 0;
                for lane in 0..4 {
                    l |= (values[k + i + 32 * lane] as u64) << (48 - 16 * lane);
                }
                out.write_le_i64(l as i64);
            }
            k += 128;
        }
        for v in &values[k..] {
            out.write_le_i16(*v as u16 as i16);
        }
    } else {
        out.write_u8(32);
        while k + 128 <= values.len() {
            for i in 0..64 {
                let l = ((values[k + i] as u64) << 32) | values[k + i + 64] as u64;
                out.write_le_i64(l as i64);
            }
            k += 128;
        }
        for v in &values[k..] {
            out.write_le_u32(*v);
        }
    }
}

// ---------------- vanilla convenience writer ----------------

#[derive(Default)]
pub struct WriteDoc {
    /// (field_name, term) single-valued keyword-like indexed values
    pub indexed: Vec<(String, String)>,
    /// (field_name, whitespace-tokenized text) — indexed with freqs+positions
    pub text: Vec<(String, String)>,
    /// (field_name, value) stored strings
    pub stored: Vec<(String, String)>,
    /// (field_name, value) dense NUMERIC doc values (value required per doc)
    pub dv_numeric: Vec<(String, i64)>,
    /// (field_name, value) single-valued SORTED_SET doc values (required per doc)
    pub dv_keyword: Vec<(String, String)>,
    /// (field_name, value) 1D long points (sortable-bytes encoded)
    pub points_long: Vec<(String, i64)>,
}

#[derive(Clone, Copy, PartialEq)]
enum DvKind {
    None,
    Numeric,
    SortedSet,
}

struct FieldDef {
    name: String,
    number: i32,
    indexed: bool,
    positional: bool,
    dv: DvKind,
    has_points: bool,
}

/// Write a complete one-segment vanilla-Lucene104 index into `dir`.
pub fn write_index(dir: &Path, docs: &[WriteDoc]) -> std::io::Result<Vec<String>> {
    assert!(docs.len() > 1, "spike writer needs at least two docs");
    let seg = "_0";
    let seg_id = new_segment_id(0);
    let commit_id = new_segment_id(0x5A);

    // ---- schema: collect fields ----
    let mut fields: Vec<FieldDef> = Vec::new();
    let field_no =
        |name: &str, indexed: bool, positional: bool, dv: DvKind, fields: &mut Vec<FieldDef>| -> i32 {
            if let Some(f) = fields.iter_mut().find(|f| f.name == name) {
                f.indexed |= indexed;
                f.positional |= positional;
                if dv != DvKind::None {
                    assert!(
                        f.dv == DvKind::None || f.dv == dv,
                        "field {name} dv kind must be consistent"
                    );
                    f.dv = dv;
                }
                return f.number;
            }
            let number = fields.len() as i32;
            fields.push(FieldDef {
                name: name.to_string(),
                number,
                indexed,
                positional,
                dv,
                has_points: false,
            });
            number
        };
    for d in docs {
        for (f, _) in &d.indexed {
            field_no(f, true, false, DvKind::None, &mut fields);
        }
        for (f, _) in &d.text {
            field_no(f, true, true, DvKind::None, &mut fields);
        }
        for (f, _) in &d.stored {
            field_no(f, false, false, DvKind::None, &mut fields);
        }
        for (f, _) in &d.dv_numeric {
            field_no(f, false, false, DvKind::Numeric, &mut fields);
        }
        for (f, _) in &d.dv_keyword {
            field_no(f, false, false, DvKind::SortedSet, &mut fields);
        }
        for (f, _) in &d.points_long {
            let n = field_no(f, false, false, DvKind::None, &mut fields);
            fields[n as usize].has_points = true;
        }
    }

    // ---- invert: field -> term -> postings ----
    let mut postings: BTreeMap<i32, BTreeMap<Vec<u8>, Vec<i32>>> = BTreeMap::new();
    for (doc_id, d) in docs.iter().enumerate() {
        for (f, term) in &d.indexed {
            let num = fields.iter().find(|x| &x.name == f).expect("known field").number;
            postings
                .entry(num)
                .or_default()
                .entry(term.as_bytes().to_vec())
                .or_default()
                .push(doc_id as i32);
        }
    }
    // text fields: whitespace tokens with positions; norms = SmallFloat(len)
    let mut text_postings: BTreeMap<i32, BTreeMap<Vec<u8>, Vec<crate::postings_writer::Posting>>> =
        BTreeMap::new();
    let mut text_norms: BTreeMap<i32, Vec<(i32, i64)>> = BTreeMap::new();
    for (doc_id, d) in docs.iter().enumerate() {
        for (f, content) in &d.text {
            let num = fields.iter().find(|x| &x.name == f).expect("known field").number;
            let mut per_term: BTreeMap<Vec<u8>, Vec<i32>> = BTreeMap::new();
            for (pos, tok) in content.split_whitespace().enumerate() {
                per_term.entry(tok.as_bytes().to_vec()).or_default().push(pos as i32);
            }
            let token_count: i32 = content.split_whitespace().count() as i32;
            let norm = crate::norms::length_norm(token_count);
            text_norms
                .entry(num)
                .or_default()
                .push((doc_id as i32, norm));
            for (term, positions) in per_term {
                text_postings.entry(num).or_default().entry(term).or_default().push(
                    crate::postings_writer::Posting {
                        doc: doc_id as i32,
                        freq: positions.len() as i32,
                        positions,
                        offsets: Vec::new(),
                        norm,
                        payloads: Vec::new(),
                    },
                );
            }
        }
    }
    let segment_has_prox = !text_postings.is_empty();

    let pf_suffix = "Lucene104_0";
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();

    let group_input: BTreeMap<i32, FieldPostingsIn> = postings
        .iter()
        .map(|(field, terms)| {
            let terms = terms
                .iter()
                .map(|(t, docs)| {
                    let ps = docs
                        .iter()
                        .map(|d| crate::postings_writer::Posting {
                            doc: *d,
                            freq: 1,
                            positions: vec![],
                            offsets: Vec::new(),
                            norm: 1,
                            payloads: Vec::new(),
                        })
                        .collect();
                    (t.clone(), ps)
                })
                .collect();
            (
                *field,
                FieldPostingsIn { opts: crate::postings_writer::IndexOpts::Docs, payloads: false, terms },
            )
        })
        .collect();
    let mut group_input = group_input;
    for (field, terms) in text_postings {
        group_input.insert(
            field,
            FieldPostingsIn { opts: crate::postings_writer::IndexOpts::Positions, payloads: false, terms },
        );
    }
    let mut group_input: Vec<(i32, FieldPostingsIn)> = group_input.into_iter().collect();
    sort_by_field_name(&mut group_input, |n| fields.iter().find(|f| f.number == n).expect("field").name.clone());
    let group = build_postings_group(&seg_id, pf_suffix, &group_input, segment_has_prox, false);
    files.push((format!("{seg}_{pf_suffix}.doc"), group.doc));
    if let Some(pos) = group.pos {
        files.push((format!("{seg}_{pf_suffix}.pos"), pos));
    }
    if let Some(pay) = group.pay {
        files.push((format!("{seg}_{pf_suffix}.pay"), pay));
    }
    files.push((format!("{seg}_{pf_suffix}.psm"), group.psm));
    files.push((format!("{seg}_{pf_suffix}.tim"), group.tim));
    files.push((format!("{seg}_{pf_suffix}.tip"), group.tip));
    files.push((format!("{seg}_{pf_suffix}.tmd"), group.tmd));

    // ---- stored fields ----
    let doc_blobs: Vec<Vec<u8>> = docs
        .iter()
        .map(|d| {
            let fs: Vec<(i32, StoredW)> = d
                .stored
                .iter()
                .map(|(f, v)| {
                    let num = fields.iter().find(|x| &x.name == f).expect("known").number;
                    (num, StoredW::Str(v.clone()))
                })
                .collect();
            encode_stored_doc(&fs)
        })
        .collect();
    let num_fields: Vec<u32> = docs.iter().map(|d| d.stored.len() as u32).collect();
    let (fdt, fdx, fdm) = build_stored_files(&seg_id, &doc_blobs, &num_fields, &crate::stored_fields::LUCENE_BEST_SPEED);
    files.push((format!("{seg}.fdt"), fdt));
    files.push((format!("{seg}.fdx"), fdx));
    files.push((format!("{seg}.fdm"), fdm));

    // ---- doc values ----
    let has_dv = fields.iter().any(|f| f.dv != DvKind::None);
    if has_dv {
        let mut dv = crate::dv_writer::DvOutputs::new(&seg_id, "Lucene90_0");
        let (dvm, dvd) = (&mut dv.meta, &mut dv.data);
        for f in &fields {
            match f.dv {
                DvKind::None => {}
                DvKind::Numeric => {
                    let mut with_docs: Vec<(i32, i64)> = Vec::new();
                    for (doc, d) in docs.iter().enumerate() {
                        if let Some((_, v)) = d.dv_numeric.iter().find(|(n, _)| n == &f.name) {
                            with_docs.push((doc as i32, *v));
                        }
                    }
                    let ds: Vec<i32> = with_docs.iter().map(|(d, _)| *d).collect();
                    let values: Vec<i64> = with_docs.iter().map(|(_, v)| *v).collect();
                    let col = crate::dv_writer::DvColumn::single(&ds, &values);
                    crate::dv_writer::add_numeric(dvm, dvd, f.number, docs.len() as i32, &col);
                }
                DvKind::SortedSet => {
                    let mut with_docs: Vec<(i32, &str)> = Vec::new();
                    for (doc, d) in docs.iter().enumerate() {
                        if let Some((_, v)) = d.dv_keyword.iter().find(|(n, _)| n == &f.name) {
                            with_docs.push((doc as i32, v));
                        }
                    }
                    let mut terms: Vec<Vec<u8>> =
                        with_docs.iter().map(|(_, s)| s.as_bytes().to_vec()).collect();
                    terms.sort();
                    terms.dedup();
                    let ords: Vec<i64> = with_docs
                        .iter()
                        .map(|(_, s)| {
                            terms
                                .binary_search_by(|t| t.as_slice().cmp(s.as_bytes()))
                                .expect("term present") as i64
                        })
                        .collect();
                    let ds: Vec<i32> = with_docs.iter().map(|(d, _)| *d).collect();
                    let col = crate::dv_writer::DvColumn::single(&ds, &ords);
                    crate::dv_writer::add_sorted_set(dvm, dvd, f.number, docs.len() as i32, &col, &terms);
                }
            }
        }
        let (dvm, dvd, dvs) = dv.finish();
        files.push((format!("{seg}_Lucene90_0.dvm"), dvm));
        files.push((format!("{seg}_Lucene90_0.dvd"), dvd));
        files.push((format!("{seg}_Lucene90_0.dvs"), dvs));
    }

    // ---- points (.kdm/.kdi/.kdd) for long point fields ----
    {
        let mut point_fields: Vec<crate::points_writer::PointsFieldIn> = Vec::new();
        for f in &fields {
            if !f.has_points {
                continue;
            }
            let mut pts: Vec<(Vec<u8>, i32)> = Vec::new();
            for (doc, d) in docs.iter().enumerate() {
                for (name, v) in &d.points_long {
                    if name == &f.name {
                        pts.push((long_to_sortable_bytes(*v), doc as i32));
                    }
                }
            }
            pts.sort();
            point_fields.push(crate::points_writer::PointsFieldIn {
                field_number: f.number,
                num_dims: 1,
                bytes_per_dim: 8,
                points: pts,
            });
        }
        if !point_fields.is_empty() {
            let (kdm, kdi, kdd) = crate::points_writer::build_points_files(
                &seg_id,
                "",
                &point_fields,
                docs.len() as i32,
            );
            files.push((format!("{seg}.kdm"), kdm));
            files.push((format!("{seg}.kdi"), kdi));
            files.push((format!("{seg}.kdd"), kdd));
        }
    }

    // ---- norms (.nvm/.nvd) for text fields ----
    if !text_norms.is_empty() {
        let max_doc = docs.len() as i32;
        let norm_fields: Vec<(i32, Option<Vec<i32>>, Vec<i64>)> = text_norms
            .iter()
            .map(|(field, pairs)| {
                if pairs.len() as i32 == max_doc {
                    (*field, None, pairs.iter().map(|(_, n)| *n).collect())
                } else {
                    (
                        *field,
                        Some(pairs.iter().map(|(d, _)| *d).collect()),
                        pairs.iter().map(|(_, n)| *n).collect(),
                    )
                }
            })
            .collect();
        let (nvm, nvd) = crate::norms::build_norms_files(&seg_id, &norm_fields, max_doc);
        files.push((format!("{seg}.nvm"), nvm));
        files.push((format!("{seg}.nvd"), nvd));
    }

    // ---- .fnm ----
    let specs: Vec<FieldSpec> = fields
        .iter()
        .map(|f| {
            let mut attrs: Vec<(String, String)> = Vec::new();
            if f.indexed {
                attrs.push(("PerFieldPostingsFormat.format".into(), "Lucene104".into()));
                attrs.push(("PerFieldPostingsFormat.suffix".into(), "0".into()));
            }
            if f.dv != DvKind::None {
                attrs.push(("PerFieldDocValuesFormat.format".into(), "Lucene90".into()));
                attrs.push(("PerFieldDocValuesFormat.suffix".into(), "0".into()));
            }
            attrs.sort();
            FieldSpec {
                name: f.name.clone(),
                number: f.number,
                index_options: if f.positional {
                    3
                } else if f.indexed {
                    1
                } else {
                    0
                },
                bits: if f.positional {
                    0x00 // text: norms kept
                } else if f.indexed {
                    0x02 // OMIT_NORMS
                } else {
                    0
                },
                dv_type: match f.dv {
                    DvKind::None => 0,
                    DvKind::Numeric => 1,
                    DvKind::SortedSet => 4,
                },
                dv_skip_index: 0,
                points: if f.has_points { Some((1, 1, 8)) } else { None },
                attrs,
                dv_gen: -1,
                vector: None,
            }
        })
        .collect();
    files.push((format!("{seg}.fnm"), build_fnm(&specs, &seg_id)));

    // ---- .si ----
    let created: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    let mut file_set = segment_file_set(&created);
    let si_name = format!("{seg}.si");
    file_set.insert(&si_name);
    let all_files: Vec<String> = file_set.iter().map(str::to_string).collect();
    let si = build_si(&SiParams {
        seg_id: &seg_id,
        max_doc: docs.len() as i32,
        files: all_files,
        compound: false,
        has_blocks: false,
        index_sort: &[],
        attributes: vec![("Lucene90StoredFieldsFormat.mode".into(), "BEST_SPEED".into())],
        diagnostics: vec![
            ("lucene.version".into(), "10.5.2".into()),
            ("source".into(), "flush".into()),
        ],
    });
    files.push((format!("{seg}.si"), si));

    // ---- segments_1 ----
    let segments = [CommitSegment {
        name: seg.to_string(),
        id: seg_id,
        sci_id: new_segment_id(3),
        codec: "Lucene104".into(),
        ..Default::default()
    }];
    let (sis_name, sis) = build_segments_n(&CommitParams {
        commit_id: &commit_id,
        generation: 1,
        sis_version: 1,
        counter: 1,
        segments: &segments,
        user_data: vec![],
    });
    files.push((sis_name, sis));

    // ---- write to disk ----
    std::fs::create_dir_all(dir)?;
    let mut names = Vec::new();
    for (name, bytes) in &files {
        std::fs::write(dir.join(name), bytes)?;
        names.push(name.clone());
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::postings_writer::{IndexOpts, Posting};

    #[test]
    fn sortable_encodings_round_trip() {
        for v in [i64::MIN, -1, 0, 1, 1_600_000_000_000, i64::MAX] {
            assert_eq!(sortable_bytes_to_long(&long_to_sortable_bytes(v)), v);
        }
        for f in [0.0f32, -0.0, 1.1, -2.5, f32::MAX, f32::MIN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(sortable_int_to_float(float_to_sortable_int(f)).to_bits(), f.to_bits());
        }
        for d in [0.0f64, -0.0, 1.1, -2.5, f64::MAX, f64::MIN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(sortable_long_to_double(double_to_sortable_long(d)).to_bits(), d.to_bits());
        }
        assert!(float_to_sortable_int(-1.0) < float_to_sortable_int(-0.0));
        assert!(double_to_sortable_long(-0.0) < double_to_sortable_long(0.0));
    }

    fn field(terms: &[&str]) -> FieldPostingsIn {
        FieldPostingsIn {
            payloads: false,
            opts: IndexOpts::Positions,
            terms: terms
                .iter()
                .map(|t| (t.as_bytes().to_vec(), vec![Posting { doc: 0, freq: 1, positions: vec![0], offsets: Vec::new(), norm: 1, payloads: Vec::new() }]))
                .collect(),
        }
    }

    #[test]
    fn a_field_without_terms_is_left_out_of_the_terms_dictionary() {
        // FreqProxTermsWriter.flush drops a field with no terms (e.g. only
        // an empty string was indexed): the group is written as if the
        // field were not there, and nothing panics
        let id = [7u8; ID_LENGTH];
        let with = build_postings_group(&id, "Lucene104_0", &[(1, field(&[])), (2, field(&["a", "b"])), (3, field(&[]))], true, false);
        let without = build_postings_group(&id, "Lucene104_0", &[(2, field(&["a", "b"]))], true, false);
        assert_eq!((with.doc, with.pos, with.psm), (without.doc, without.pos, without.psm));
        assert_eq!((with.tim, with.tip, with.tmd), (without.tim, without.tip, without.tmd));
        // a group of empty fields alone still has the headers and footers
        // and a zero field count, no panic
        let empty = build_postings_group(&id, "Lucene104_0", &[(1, field(&[]))], true, false);
        assert!(!empty.tmd.is_empty());
    }

    #[test]
    fn a_block_below_its_prefix_start_round_trips() {
        // thirty terms under "a" (three sub-prefixes of ten, each too few
        // for a block), then "b": closing "a" writes the thirty from the
        // first pending entry, and Lucene's prefixStarts[0] goes negative
        use crate::field_infos::{DocValuesType, FieldInfo, IndexOptions};
        let names: Vec<String> = (0..30).map(|i| format!("a{i:02}")).chain(["b".to_string()]).collect();
        let terms: Vec<&str> = names.iter().map(String::as_str).collect();
        let id = [7u8; ID_LENGTH];
        let group = build_postings_group(&id, "Lucene104_0", &[(0, field(&terms))], true, false);
        let lookup = |n: i32| (n == 0).then_some(IndexOptions::DocsAndFreqsAndPositions);
        let meta = crate::terms::read_terms_meta(&group.tmd, &id, "Lucene104_0", &lookup).unwrap();
        assert_eq!(meta[0].num_terms, 31);
        let info = FieldInfo {
            name: "f".into(),
            number: 0,
            store_term_vector: false,
            omit_norms: false,
            store_payloads: false,
            soft_deletes: false,
            parent_field: false,
            index_options: IndexOptions::DocsAndFreqsAndPositions,
            doc_values: DocValuesType::None,
            doc_values_skip_index: 0,
            dv_gen: -1,
            attributes: Default::default(),
            point_data_dims: 0,
            point_index_dims: 0,
            point_num_bytes: 0,
            vector_dimension: 0,
            vector_encoding: 1,
            vector_similarity: 0,
        };
        let root = crate::terms::trie_root_block_fp(&group.tip, &meta[0]).unwrap();
        let mut read = Vec::new();
        crate::terms::enumerate_terms(&group.tim, root, &info, &mut read).unwrap();
        let read: Vec<&[u8]> = read.iter().map(|t| t.term.as_slice()).collect();
        assert_eq!(read, terms.iter().map(|t| t.as_bytes()).collect::<Vec<_>>());
    }
}
