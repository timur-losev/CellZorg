// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (write sides of the
//   formats ported in this crate: SegmentInfos, Lucene99SegmentInfoFormat,
//   Lucene94FieldInfosFormat, Lucene104PostingsWriter,
//   Lucene90CompressingStoredFieldsWriter, FieldsIndexWriter,
//   LZ4WithPresetDictCompressionMode)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Reusable segment building blocks (field infos, postings group, stored
// fields, .si, segments_N) plus a convenience vanilla-Lucene104 index writer.
// Deliberate limits are explicit panics, never silent: docFreq < 256,
// DOCS-only postings, no norms, unsliced stored chunks, dense doc values.

use std::collections::BTreeMap;
use std::path::Path;

use crate::codec_util::ID_LENGTH;
use crate::output::{self, Output};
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
    /// (data_dims, index_dims, bytes_per_dim) when the field has points
    pub points: Option<(u32, u32, u32)>,
    pub attrs: Vec<(String, String)>,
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
        fnm.write_u8(0); // DocValuesSkipIndexType NONE
        fnm.write_le_i64(-1); // dvGen
        let refs: Vec<(&str, &str)> = f.attrs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        fnm.write_map_of_strings(&refs);
        match f.points {
            None => fnm.write_vint(0),
            Some((dims, index_dims, num_bytes)) => {
                fnm.write_vint(dims);
                fnm.write_vint(index_dims);
                fnm.write_vint(num_bytes);
            }
        }
        fnm.write_vint(0); // vectorDimension
        fnm.write_u8(1); // VectorEncoding FLOAT32 (default when no vectors)
        fnm.write_u8(0); // VectorSimilarityFunction EUCLIDEAN
    }
    fnm.write_footer();
    fnm.buf
}

// ---------------- postings group (one per-field format suffix) ----------------

pub struct PostingsGroup {
    pub doc: Vec<u8>,
    pub pos: Option<Vec<u8>>,
    pub psm: Vec<u8>,
    pub tim: Vec<u8>,
    pub tip: Vec<u8>,
    pub tmd: Vec<u8>,
}

pub struct FieldPostingsIn {
    pub opts: crate::postings_writer::IndexOpts,
    /// term -> postings (docs ascending; positions required for Positions)
    pub terms: BTreeMap<Vec<u8>, Vec<crate::postings_writer::Posting>>,
}

/// Write one Lucene104 postings group under the given per-field segment
/// suffix. `segment_has_prox`: whether ANY field of the SEGMENT (not just
/// this group) has positions — it gates .pos file creation and the .psm
/// pos-length slot, exactly like Lucene's fieldInfos.hasProx().
pub fn build_postings_group(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    fields: &BTreeMap<i32, FieldPostingsIn>,
    segment_has_prox: bool,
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

    struct TermMeta {
        term: Vec<u8>,
        state: crate::postings::IntBlockTermState,
    }
    let mut field_terms: BTreeMap<i32, Vec<TermMeta>> = BTreeMap::new();
    let mut max_num_impacts = 0i32;
    let mut max_impact_bytes = 0i32;
    let mut max_num_impacts_l1 = 0i32;
    let mut max_impact_bytes_l1 = 0i32;
    for (field, input) in fields {
        let mut metas = Vec::new();
        {
            let mut pw = PostingsWriter::new(&mut doc_out, pos_out.as_mut(), input.opts);
            for (term, postings) in &input.terms {
                let state = pw.write_term(postings);
                metas.push(TermMeta { term: term.clone(), state });
            }
            max_num_impacts = max_num_impacts.max(pw.max_num_impacts_l0);
            max_impact_bytes = max_impact_bytes.max(pw.max_impact_bytes_l0);
            max_num_impacts_l1 = max_num_impacts_l1.max(pw.max_num_impacts_l1);
            max_impact_bytes_l1 = max_impact_bytes_l1.max(pw.max_impact_bytes_l1);
        }
        field_terms.insert(*field, metas);
    }
    doc_out.write_footer();
    let doc_len = doc_out.len();
    let pos_len = pos_out.as_mut().map(|p| {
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
    }
    psm.write_footer();

    let mut tim = Output::new();
    tim.write_index_header("BlockTreeTermsDict", 0, seg_id, suffix);
    let mut tip = Output::new();
    tip.write_index_header("BlockTreeTermsIndex", 0, seg_id, suffix);
    let mut tmd_fields = Output::new();

    for (field, metas) in &field_terms {
        let input = &fields[field];
        let mut tw = terms_writer::TermsWriter::new(&mut tim, input.opts);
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
        psm: psm.buf,
        tim: tim.buf,
        tip: tip.buf,
        tmd: tmd.buf,
    }
}

// ---------------- stored fields ----------------

pub enum StoredW {
    Str(String),
    Bin(Vec<u8>),
}

/// Serialize one document's stored fields (numStoredFields counted separately).
pub fn encode_stored_doc(fields: &[(i32, StoredW)]) -> Vec<u8> {
    let mut blob = Output::new();
    for (num, v) in fields {
        match v {
            StoredW::Str(s) => {
                blob.write_vlong((*num as u64) << 3); // type STRING = 0
                blob.write_string(s);
            }
            StoredW::Bin(b) => {
                blob.write_vlong((*num as u64) << 3 | 1); // type BYTE_ARR = 1
                blob.write_vint(b.len() as u32);
                blob.write_bytes(b);
            }
        }
    }
    blob.buf
}

/// Build .fdt/.fdx/.fdm. Documents are split into chunks like Lucene:
/// flush at 1024 docs or at 80 KiB of buffered bytes; the final partial
/// chunk is a forced (dirty) flush. Single docs above 2x chunk size
/// (sliced chunks) are an explicit panic.
pub fn build_stored_files(
    seg_id: &[u8; ID_LENGTH],
    doc_blobs: &[Vec<u8>],
    num_fields: &[u32],
) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    const CHUNK_SIZE: usize = 80 * 1024; // BEST_SPEED block length
    const MAX_DOCS_PER_CHUNK: usize = 1024;
    assert!(doc_blobs.len() > 1, "need at least two docs");

    let mut fdt = Output::new();
    fdt.write_index_header("Lucene90StoredFieldsFastData", 1, seg_id, "");

    let mut chunk_doc_counts: Vec<i64> = Vec::new();
    let mut chunk_start_fps: Vec<i64> = Vec::new();
    let mut num_dirty_chunks = 0u64;
    let mut num_dirty_docs = 0u64;

    let mut i = 0usize;
    while i < doc_blobs.len() {
        // greedily take docs until a flush trigger fires
        let mut j = i;
        let mut bytes = 0usize;
        while j < doc_blobs.len() && j - i < MAX_DOCS_PER_CHUNK && bytes < CHUNK_SIZE {
            bytes += doc_blobs[j].len();
            j += 1;
        }
        let triggered = j - i >= MAX_DOCS_PER_CHUNK || bytes >= CHUNK_SIZE;
        let dirty = !triggered; // final partial chunk = forced flush
        if dirty {
            num_dirty_chunks += 1;
            num_dirty_docs += (j - i) as u64;
        }
        let chunk_docs = j - i;
        let chunk_bytes: Vec<u8> = doc_blobs[i..j].concat();
        assert!(chunk_bytes.len() < 2 * CHUNK_SIZE, "sliced chunks not supported yet");

        chunk_start_fps.push(fdt.len() as i64);
        chunk_doc_counts.push(chunk_docs as i64);
        fdt.write_vint(i as u32); // docBase
        fdt.write_vint((chunk_docs as u32) << 2 | if dirty { 2 } else { 0 });
        if chunk_docs == 1 {
            fdt.write_vint(num_fields[i]);
            fdt.write_vint(doc_blobs[i].len() as u32);
        } else {
            write_stored_ints(&mut fdt, &num_fields[i..j]);
            write_stored_ints(
                &mut fdt,
                &doc_blobs[i..j].iter().map(|b| b.len() as u32).collect::<Vec<_>>(),
            );
        }
        // LZ4WithPresetDict container: empty dict + one literal block
        fdt.write_vint(0); // dictLength
        fdt.write_vint(chunk_bytes.len() as u32); // blockLength
        let mut dict_stream = Output::new();
        output::lz4_store_literals(&mut dict_stream, &[]);
        let mut block_stream = Output::new();
        output::lz4_store_literals(&mut block_stream, &chunk_bytes);
        fdt.write_vint(dict_stream.len() as u32);
        fdt.write_vint(block_stream.len() as u32);
        fdt.write_bytes(&dict_stream.buf);
        fdt.write_bytes(&block_stream.buf);
        i = j;
    }
    let max_pointer = fdt.len();
    fdt.write_footer();

    let num_chunks = chunk_doc_counts.len();
    let mut docs_cumulative: Vec<i64> = Vec::with_capacity(num_chunks + 1);
    docs_cumulative.push(0);
    for c in &chunk_doc_counts {
        docs_cumulative.push(docs_cumulative.last().expect("non-empty") + c);
    }
    let mut pointers: Vec<i64> = chunk_start_fps.clone();
    pointers.push(max_pointer as i64);

    let mut fdx = Output::new();
    fdx.write_index_header("Lucene90FieldsIndexIdx", 0, seg_id, "");
    let mut fdm = Output::new();
    fdm.write_index_header("Lucene90FieldsIndexMeta", 1, seg_id, "");
    fdm.write_vint(CHUNK_SIZE as u32);
    fdm.write_le_i32(doc_blobs.len() as i32); // numDocs
    fdm.write_le_i32(10); // blockShift
    fdm.write_le_i32((num_chunks + 1) as i32);
    fdm.write_le_i64(fdx.len() as i64);
    let base = fdx.len();
    output::direct_monotonic_write(&mut fdm, &mut fdx, base, &docs_cumulative, 10);
    fdm.write_le_i64(fdx.len() as i64);
    let base = fdx.len();
    output::direct_monotonic_write(&mut fdm, &mut fdx, base, &pointers, 10);
    fdm.write_le_i64(fdx.len() as i64);
    fdm.write_le_i64(max_pointer as i64);
    fdm.write_vlong(num_chunks as u64);
    fdm.write_vlong(num_dirty_chunks);
    fdm.write_vlong(num_dirty_docs);
    fdm.write_footer();
    fdx.write_footer();
    (fdt.buf, fdx.buf, fdm.buf)
}

// ---------------- .si and segments_N ----------------

pub struct SiParams<'a> {
    pub seg_id: &'a [u8; ID_LENGTH],
    pub max_doc: i32,
    pub files: Vec<String>,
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
    si.write_u8(0); // isCompoundFile
    si.write_u8(0); // hasBlocks
    let diags: Vec<(&str, &str)> = p.diagnostics.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    si.write_map_of_strings(&diags);
    let mut sorted_files = p.files.clone();
    sorted_files.sort();
    let file_refs: Vec<&str> = sorted_files.iter().map(String::as_str).collect();
    si.write_set_of_strings(&file_refs);
    let attrs: Vec<(&str, &str)> = p.attributes.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    si.write_map_of_strings(&attrs);
    si.write_vint(0); // numSortFields
    si.write_footer();
    si.buf
}

pub struct CommitParams<'a> {
    pub commit_id: &'a [u8; ID_LENGTH],
    pub generation: u64,
    pub sis_version: i64,
    pub counter: u64,
    pub seg_name: &'a str,
    pub seg_id: &'a [u8; ID_LENGTH],
    pub codec: &'a str,
    pub user_data: Vec<(String, String)>,
}

/// SegmentInfos.write mirror (one segment, no deletions/updates).
/// Returns (file_name, bytes).
pub fn build_segments_n(p: &CommitParams) -> (String, Vec<u8>) {
    let mut sis = Output::new();
    sis.write_index_header("segments", 10, p.commit_id, &to_base36(p.generation));
    sis.write_vint(LUCENE_VERSION.0);
    sis.write_vint(LUCENE_VERSION.1);
    sis.write_vint(LUCENE_VERSION.2);
    sis.write_vint(LUCENE_VERSION.0); // indexCreatedVersionMajor
    sis.write_be_i64(p.sis_version);
    sis.write_vlong(p.counter);
    sis.write_be_i32(1); // numSegments
    sis.write_vint(LUCENE_VERSION.0); // minSegmentLuceneVersion
    sis.write_vint(LUCENE_VERSION.1);
    sis.write_vint(LUCENE_VERSION.2);
    sis.write_string(p.seg_name);
    sis.write_bytes(p.seg_id);
    sis.write_string(p.codec);
    sis.write_be_i64(-1); // delGen
    sis.write_be_i32(0); // delCount
    sis.write_be_i64(-1); // fieldInfosGen
    sis.write_be_i64(-1); // dvGen
    sis.write_be_i32(0); // softDelCount
    sis.write_u8(0); // sciId marker: none
    sis.write_set_of_strings(&[]); // fieldInfosFiles
    sis.write_be_i32(0); // numDVFields
    let ud: Vec<(&str, &str)> = p.user_data.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    sis.write_map_of_strings(&ud);
    sis.write_footer();
    (format!("segments_{}", to_base36(p.generation)), sis.buf)
}

pub fn new_segment_id(salt: u8) -> [u8; ID_LENGTH] {
    let mut id = [0u8; ID_LENGTH];
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    id[..16].copy_from_slice(&t.to_le_bytes());
    id[0] |= 1;
    id[15] ^= salt;
    id
}

/// NumericUtils.longToSortableBytes: flip the sign bit, big-endian.
pub fn long_to_sortable_bytes(v: i64) -> Vec<u8> {
    ((v ^ i64::MIN) as u64).to_be_bytes().to_vec()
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
    let mut field_no =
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
            let norm = crate::norms::int_to_byte4(token_count) as i64;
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
                        norm,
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
                            norm: 1,
                        })
                        .collect();
                    (t.clone(), ps)
                })
                .collect();
            (
                *field,
                FieldPostingsIn { opts: crate::postings_writer::IndexOpts::Docs, terms },
            )
        })
        .collect();
    let mut group_input = group_input;
    for (field, terms) in text_postings {
        group_input.insert(
            field,
            FieldPostingsIn { opts: crate::postings_writer::IndexOpts::Positions, terms },
        );
    }
    let group = build_postings_group(&seg_id, pf_suffix, &group_input, segment_has_prox);
    files.push((format!("{seg}_{pf_suffix}.doc"), group.doc));
    if let Some(pos) = group.pos {
        files.push((format!("{seg}_{pf_suffix}.pos"), pos));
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
    let (fdt, fdx, fdm) = build_stored_files(&seg_id, &doc_blobs, &num_fields);
    files.push((format!("{seg}.fdt"), fdt));
    files.push((format!("{seg}.fdx"), fdx));
    files.push((format!("{seg}.fdm"), fdm));

    // ---- doc values ----
    let has_dv = fields.iter().any(|f| f.dv != DvKind::None);
    if has_dv {
        let dv_suffix = "Lucene90_0";
        let mut dvm = Output::new();
        dvm.write_index_header("Lucene90DocValuesMetadata", 0, &seg_id, dv_suffix);
        let mut dvd = Output::new();
        dvd.write_index_header("Lucene90DocValuesData", 0, &seg_id, dv_suffix);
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
                    dvm.write_le_i32(f.number);
                    dvm.write_u8(0); // NUMERIC
                    if with_docs.len() == docs.len() {
                        let values: Vec<i64> = with_docs.iter().map(|(_, v)| *v).collect();
                        crate::dv_writer::write_numeric_dense(&mut dvm, &mut dvd, &values);
                    } else {
                        let ds: Vec<i32> = with_docs.iter().map(|(d, _)| *d).collect();
                        let values: Vec<i64> = with_docs.iter().map(|(_, v)| *v).collect();
                        crate::dv_writer::write_numeric_sparse(&mut dvm, &mut dvd, &ds, &values);
                    }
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
                    dvm.write_le_i32(f.number);
                    dvm.write_u8(3); // SORTED_SET
                    dvm.write_u8(0); // multiValued = 0 (single-valued -> SORTED entry)
                    if with_docs.len() == docs.len() {
                        crate::dv_writer::write_sorted_single(&mut dvm, &mut dvd, &ords, &terms);
                    } else {
                        let ds: Vec<i32> = with_docs.iter().map(|(d, _)| *d).collect();
                        crate::dv_writer::write_sorted_single_sparse(
                            &mut dvm, &mut dvd, &ds, &ords, &terms,
                        );
                    }
                }
            }
        }
        dvm.write_le_i32(-1); // field terminator
        dvm.write_footer();
        dvd.write_footer();
        files.push((format!("{seg}_Lucene90_0.dvm"), dvm.buf));
        files.push((format!("{seg}_Lucene90_0.dvd"), dvd.buf));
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
                bytes_per_dim: 8,
                points: pts,
            });
        }
        if !point_fields.is_empty() {
            let (kdm, kdi, kdd) =
                crate::points_writer::build_points_files(&seg_id, "", &point_fields);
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
                points: if f.has_points { Some((1, 1, 8)) } else { None },
                attrs,
            }
        })
        .collect();
    files.push((format!("{seg}.fnm"), build_fnm(&specs, &seg_id)));

    // ---- .si ----
    let mut all_files: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
    all_files.push(format!("{seg}.si"));
    let si = build_si(&SiParams {
        seg_id: &seg_id,
        max_doc: docs.len() as i32,
        files: all_files,
        attributes: vec![("Lucene90StoredFieldsFormat.mode".into(), "BEST_SPEED".into())],
        diagnostics: vec![
            ("lucene.version".into(), "10.5.2".into()),
            ("source".into(), "flush".into()),
        ],
    });
    files.push((format!("{seg}.si"), si));

    // ---- segments_1 ----
    let (sis_name, sis) = build_segments_n(&CommitParams {
        commit_id: &commit_id,
        generation: 1,
        sis_version: 1,
        counter: 1,
        seg_name: seg,
        seg_id: &seg_id,
        codec: "Lucene104",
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
