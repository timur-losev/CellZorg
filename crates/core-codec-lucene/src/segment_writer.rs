// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (write sides of the
//   formats ported in this crate: SegmentInfos, Lucene99SegmentInfoFormat,
//   Lucene94FieldInfosFormat, Lucene103BlockTreeTermsWriter,
//   Lucene104PostingsWriter, Lucene90CompressingStoredFieldsWriter,
//   FieldsIndexWriter, LZ4WithPresetDictCompressionMode)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Minimal genuine segment writer: one segment, vanilla "Lucene104" codec,
// keyword-style indexed fields (DOCS, no norms) + stored string fields,
// non-compound. Terms dictionaries are written as a single root leaf block
// per field with a childless trie root — exactly what Lucene produces for
// small fields. Deliberate limits (explicit panics, never silent): <= 48
// terms per field recommended, docFreq < 256, no freqs/positions/doc values.

use std::collections::BTreeMap;
use std::path::Path;

use crate::codec_util::ID_LENGTH;
use crate::output::{self, Output};

pub const LUCENE_VERSION: (u32, u32, u32) = (10, 5, 2);

pub struct WriteDoc {
    /// (field_name, term) single-valued keyword-like indexed values
    pub indexed: Vec<(String, String)>,
    /// (field_name, value) stored strings
    pub stored: Vec<(String, String)>,
}

struct FieldDef {
    name: String,
    number: i32,
    indexed: bool,
}

/// Write a complete one-segment index into `dir`. Returns the file list.
pub fn write_index(dir: &Path, docs: &[WriteDoc]) -> std::io::Result<Vec<String>> {
    assert!(!docs.is_empty() && docs.len() < 1024, "spike writer: 1..1023 docs");
    let seg = "_0";
    let seg_id: [u8; ID_LENGTH] = {
        // deterministic-ish unique id
        let mut id = [0u8; ID_LENGTH];
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        id[..16].copy_from_slice(&t.to_le_bytes());
        id[0] |= 1;
        id
    };
    let commit_id: [u8; ID_LENGTH] = {
        let mut id = seg_id;
        id[15] ^= 0x5A;
        id
    };

    // ---- schema: collect fields (indexed first, then stored-only) ----
    let mut fields: Vec<FieldDef> = Vec::new();
    let mut field_no = |name: &str, indexed: bool, fields: &mut Vec<FieldDef>| -> i32 {
        if let Some(f) = fields.iter().find(|f| f.name == name) {
            assert_eq!(f.indexed, indexed, "field {name} role must be consistent");
            return f.number;
        }
        let number = fields.len() as i32;
        fields.push(FieldDef { name: name.to_string(), number, indexed });
        number
    };
    for d in docs {
        for (f, _) in &d.indexed {
            field_no(f, true, &mut fields);
        }
        for (f, _) in &d.stored {
            field_no(f, false, &mut fields);
        }
    }

    // ---- invert: field -> term -> docids ----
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

    let pf_suffix = "Lucene104_0";
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();

    // ---- .doc + term metadata ----
    #[derive(Clone)]
    struct TermMeta {
        term: Vec<u8>,
        doc_freq: i32,
        doc_start_fp: u64,
        singleton: i32,
    }
    let mut doc_out = Output::new();
    doc_out.write_index_header(
        "Lucene104PostingsWriterDoc",
        0,
        &seg_id,
        pf_suffix,
    );
    let mut field_terms: BTreeMap<i32, Vec<TermMeta>> = BTreeMap::new();
    for (field, terms) in &postings {
        let mut metas = Vec::new();
        for (term, docids) in terms {
            assert!(docids.len() < 256, "spike writer: docFreq < BLOCK_SIZE only");
            let df = docids.len() as i32;
            let (fp, singleton) = if df == 1 {
                (doc_out.len(), docids[0])
            } else {
                let fp = doc_out.len();
                let mut deltas = Vec::with_capacity(docids.len());
                let mut prev = -1i32;
                for d in docids {
                    deltas.push((d - prev) as u32);
                    prev = *d;
                }
                output::write_group_vints(&mut doc_out, &deltas);
                (fp, -1)
            };
            metas.push(TermMeta { term: term.clone(), doc_freq: df, doc_start_fp: fp, singleton });
        }
        field_terms.insert(*field, metas);
    }
    doc_out.write_footer();
    let doc_len = doc_out.len();
    files.push((format!("{seg}_{pf_suffix}.doc"), doc_out.buf));

    // ---- .psm (postings metadata) ----
    let mut psm = Output::new();
    psm.write_index_header("Lucene104PostingsWriterMeta", 0, &seg_id, pf_suffix);
    psm.write_le_i32(0); // maxNumImpactsAtLevel0
    psm.write_le_i32(0); // maxImpactNumBytesAtLevel0
    psm.write_le_i32(0); // maxNumImpactsAtLevel1
    psm.write_le_i32(0); // maxImpactNumBytesAtLevel1
    psm.write_le_i64(doc_len as i64);
    psm.write_footer();
    files.push((format!("{seg}_{pf_suffix}.psm"), psm.buf));

    // ---- .tim: one leaf block per field ----
    let mut tim = Output::new();
    tim.write_index_header("BlockTreeTermsDict", 0, &seg_id, pf_suffix);
    let mut field_root_fp: BTreeMap<i32, u64> = BTreeMap::new();
    for (field, metas) in &field_terms {
        let root_fp = tim.len();
        field_root_fp.insert(*field, root_fp);

        let ent_count = metas.len() as u32;
        tim.write_vint(ent_count << 1 | 1); // isLastInFloor

        let mut suffixes = Output::new();
        let mut suffix_lengths = Output::new();
        for m in metas {
            suffixes.write_bytes(&m.term);
            suffix_lengths.write_vint(m.term.len() as u32);
        }
        // codeL: numSuffixBytes << 3 | isLeaf(0x04) | compression NONE(0)
        tim.write_vlong((suffixes.len() << 3) | 0x04);
        tim.write_bytes(&suffixes.buf);
        tim.write_vint((suffix_lengths.len() as u32) << 1); // allEqual = 0
        tim.write_bytes(&suffix_lengths.buf);

        // stats: runs of singletons, else docFreq<<1 (DOCS: no ttf delta)
        let mut stats = Output::new();
        let mut i = 0usize;
        while i < metas.len() {
            if metas[i].doc_freq == 1 {
                let mut run = 0usize;
                while i + run + 1 < metas.len() && metas[i + run + 1].doc_freq == 1 {
                    run += 1;
                }
                stats.write_vint(((run as u32) << 1) | 1);
                i += run + 1;
            } else {
                stats.write_vint((metas[i].doc_freq as u32) << 1);
                i += 1;
            }
        }
        tim.write_vint(stats.len() as u32);
        tim.write_bytes(&stats.buf);

        // metadata: Lucene104PostingsWriter per-term (DOCS, no positions)
        let mut md = Output::new();
        let mut last_fp = 0u64;
        for m in metas {
            if m.doc_freq == 1 {
                let delta = m.doc_start_fp - last_fp; // singletons write no doc data
                md.write_vlong(delta << 1);
                md.write_vint(m.singleton as u32);
                last_fp = m.doc_start_fp;
            } else {
                md.write_vlong((m.doc_start_fp - last_fp) << 1);
                last_fp = m.doc_start_fp;
            }
        }
        tim.write_vint(md.len() as u32);
        tim.write_bytes(&md.buf);
    }
    tim.write_footer();
    let tim_len = tim.len();
    files.push((format!("{seg}_{pf_suffix}.tim"), tim.buf));

    // ---- .tip: childless trie root per field ----
    let mut tip = Output::new();
    tip.write_index_header("BlockTreeTermsIndex", 0, &seg_id, pf_suffix);
    let mut field_index_range: BTreeMap<i32, (u64, u64)> = BTreeMap::new();
    for (field, _) in &field_terms {
        let start = tip.len();
        let out_fp = field_root_fp[field];
        let fp_bytes = ((64 - u64::leading_zeros(out_fp.max(1)) + 7) / 8).max(1) as usize;
        // leaf node: [1bit x][1bit floor=0][1bit terms=1][3bit fpBytes-1][2bit sign=0]
        tip.write_u8((0x20 | ((fp_bytes as u8 - 1) << 2)) as u8);
        tip.write_bytes(&out_fp.to_le_bytes()[..fp_bytes]);
        tip.write_le_i64(0); // TrieBuilder.save: additional 8 bytes for over-reading
        field_index_range.insert(*field, (start, tip.len()));
    }
    tip.write_footer();
    let tip_len = tip.len();
    files.push((format!("{seg}_{pf_suffix}.tip"), tip.buf));

    // ---- .tmd ----
    let mut tmd = Output::new();
    tmd.write_index_header("BlockTreeTermsMeta", 0, &seg_id, pf_suffix);
    tmd.write_index_header("Lucene104PostingsWriterTerms", 0, &seg_id, pf_suffix);
    tmd.write_vint(256); // BLOCK_SIZE
    tmd.write_vint(field_terms.len() as u32);
    for (field, metas) in &field_terms {
        let num_terms = metas.len() as u64;
        let sum_doc_freq: u64 = metas.iter().map(|m| m.doc_freq as u64).sum();
        let doc_count = {
            let mut set: std::collections::BTreeSet<i32> = std::collections::BTreeSet::new();
            for (_, docids) in &postings[field] {
                set.extend(docids.iter().copied());
            }
            set.len() as u32
        };
        tmd.write_vint(*field as u32);
        tmd.write_vlong(num_terms);
        tmd.write_vlong(sum_doc_freq); // sumTotalTermFreq (== sumDocFreq for DOCS)
        tmd.write_vint(doc_count);
        let min_term = &metas.first().expect("non-empty").term;
        let max_term = &metas.last().expect("non-empty").term;
        tmd.write_vint(min_term.len() as u32);
        tmd.write_bytes(min_term);
        tmd.write_vint(max_term.len() as u32);
        tmd.write_bytes(max_term);
        let (index_start, index_end) = field_index_range[field];
        tmd.write_vlong(index_start);
        tmd.write_vlong(0); // rootFP within the [indexStart, indexEnd) slice
        tmd.write_vlong(index_end);
    }
    tmd.write_le_i64(tip_len as i64); // indexLength
    tmd.write_le_i64(tim_len as i64); // termsLength
    tmd.write_footer();
    files.push((format!("{seg}_{pf_suffix}.tmd"), tmd.buf));

    // ---- stored fields: .fdt ----
    const CHUNK_SIZE: u32 = 80 * 1024; // BEST_SPEED block length
    let mut doc_blobs: Vec<Vec<u8>> = Vec::with_capacity(docs.len());
    for d in docs {
        let mut blob = Output::new();
        for (f, v) in &d.stored {
            let num = fields.iter().find(|x| &x.name == f).expect("known").number as u64;
            blob.write_vlong(num << 3); // type STRING = 0
            blob.write_string(v);
        }
        doc_blobs.push(blob.buf);
    }
    let chunk_bytes: Vec<u8> = doc_blobs.concat();
    assert!(chunk_bytes.len() < 2 * CHUNK_SIZE as usize, "spike writer: unsliced chunks only");

    let mut fdt = Output::new();
    fdt.write_index_header("Lucene90StoredFieldsFastData", 1, &seg_id, "");
    let chunk_start_fp = fdt.len();
    fdt.write_vint(0); // docBase
    fdt.write_vint((docs.len() as u32) << 2 | 2); // dirty (forced final flush), not sliced
    write_stored_ints(&mut fdt, &docs.iter().map(|d| d.stored.len() as u32).collect::<Vec<_>>());
    write_stored_ints(&mut fdt, &doc_blobs.iter().map(|b| b.len() as u32).collect::<Vec<_>>());
    // LZ4WithPresetDict container: empty dict + one literal block
    fdt.write_vint(0); // dictLength
    fdt.write_vint(chunk_bytes.len() as u32); // blockLength
    let mut dict_stream = Output::new();
    output::lz4_store_literals(&mut dict_stream, &[]);
    let mut block_stream = Output::new();
    output::lz4_store_literals(&mut block_stream, &chunk_bytes);
    fdt.write_vint(dict_stream.len() as u32); // compressed dict length (unused by reader)
    fdt.write_vint(block_stream.len() as u32); // per-block compressed length
    fdt.write_bytes(&dict_stream.buf);
    fdt.write_bytes(&block_stream.buf);
    let max_pointer = fdt.len();
    fdt.write_footer();
    files.push((format!("{seg}.fdt"), fdt.buf));

    // ---- .fdx + .fdm (FieldsIndexWriter.finish layout) ----
    let mut fdx = Output::new();
    fdx.write_index_header("Lucene90FieldsIndexIdx", 0, &seg_id, "");
    let mut fdm = Output::new();
    fdm.write_index_header("Lucene90FieldsIndexMeta", 1, &seg_id, "");
    fdm.write_vint(CHUNK_SIZE);
    fdm.write_le_i32(docs.len() as i32); // numDocs
    fdm.write_le_i32(10); // blockShift
    fdm.write_le_i32(2); // totalChunks + 1
    fdm.write_le_i64(fdx.len() as i64);
    let base = fdx.len();
    output::direct_monotonic_write(&mut fdm, &mut fdx, base, &[0, docs.len() as i64], 10);
    fdm.write_le_i64(fdx.len() as i64);
    let base = fdx.len();
    output::direct_monotonic_write(
        &mut fdm,
        &mut fdx,
        base,
        &[chunk_start_fp as i64, max_pointer as i64],
        10,
    );
    fdm.write_le_i64(fdx.len() as i64);
    fdm.write_le_i64(max_pointer as i64);
    fdm.write_vlong(1); // numChunks
    fdm.write_vlong(1); // numDirtyChunks
    fdm.write_vlong(docs.len() as u64); // numDirtyDocs
    fdm.write_footer();
    fdx.write_footer();
    files.push((format!("{seg}.fdx"), fdx.buf));
    files.push((format!("{seg}.fdm"), fdm.buf));

    // ---- .fnm ----
    files.push((format!("{seg}.fnm"), build_fnm(&fields, &seg_id)));

    // ---- .si ----
    let all_files: Vec<String> = {
        let mut v: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
        v.push(format!("{seg}.si"));
        v.sort();
        v
    };
    let mut si = Output::new();
    si.write_index_header("Lucene90SegmentInfo", 0, &seg_id, "");
    si.write_le_i32(LUCENE_VERSION.0 as i32);
    si.write_le_i32(LUCENE_VERSION.1 as i32);
    si.write_le_i32(LUCENE_VERSION.2 as i32);
    si.write_u8(1); // hasMinVersion
    si.write_le_i32(LUCENE_VERSION.0 as i32);
    si.write_le_i32(LUCENE_VERSION.1 as i32);
    si.write_le_i32(LUCENE_VERSION.2 as i32);
    si.write_le_i32(docs.len() as i32); // docCount
    si.write_u8(0); // isCompoundFile
    si.write_u8(0); // hasBlocks
    si.write_map_of_strings(&[
        ("lucene.version", "10.5.2"),
        ("source", "flush"),
    ]);
    let file_refs: Vec<&str> = all_files.iter().map(String::as_str).collect();
    si.write_set_of_strings(&file_refs);
    si.write_map_of_strings(&[("Lucene90StoredFieldsFormat.mode", "BEST_SPEED")]);
    si.write_vint(0); // numSortFields
    si.write_footer();
    files.push((format!("{seg}.si"), si.buf));

    // ---- segments_1 ----
    let generation = 1u64;
    let mut sis = Output::new();
    sis.write_index_header("segments", 10, &commit_id, &to_base36(generation));
    sis.write_vint(LUCENE_VERSION.0);
    sis.write_vint(LUCENE_VERSION.1);
    sis.write_vint(LUCENE_VERSION.2);
    sis.write_vint(LUCENE_VERSION.0); // indexCreatedVersionMajor
    sis.write_be_i64(1); // sis version
    sis.write_vlong(1); // name counter
    sis.write_be_i32(1); // numSegments
    sis.write_vint(LUCENE_VERSION.0); // minSegmentLuceneVersion
    sis.write_vint(LUCENE_VERSION.1);
    sis.write_vint(LUCENE_VERSION.2);
    sis.write_string(seg);
    sis.write_bytes(&seg_id);
    sis.write_string("Lucene104"); // codec
    sis.write_be_i64(-1); // delGen
    sis.write_be_i32(0); // delCount
    sis.write_be_i64(-1); // fieldInfosGen
    sis.write_be_i64(-1); // dvGen
    sis.write_be_i32(0); // softDelCount
    sis.write_u8(0); // sciId marker: none
    sis.write_set_of_strings(&[]); // fieldInfosFiles
    sis.write_be_i32(0); // numDVFields
    sis.write_map_of_strings(&[]); // userData
    sis.write_footer();
    files.push(("segments_1".to_string(), sis.buf));

    // ---- write to disk ----
    std::fs::create_dir_all(dir)?;
    let mut names = Vec::new();
    for (name, bytes) in &files {
        std::fs::write(dir.join(name), bytes)?;
        names.push(name.clone());
    }
    Ok(names)
}

/// Lucene94FieldInfosFormat.write mirror.
fn build_fnm(fields: &[FieldDef], seg_id: &[u8; ID_LENGTH]) -> Vec<u8> {
    let mut fnm = Output::new();
    fnm.write_index_header("Lucene94FieldInfos", 2, seg_id, "");
    fnm.write_vint(fields.len() as u32);
    for f in fields {
        fnm.write_string(&f.name);
        fnm.write_vint(f.number as u32);
        fnm.write_u8(if f.indexed { 0x02 } else { 0 }); // bits: OMIT_NORMS for indexed
        fnm.write_u8(if f.indexed { 1 } else { 0 }); // IndexOptions: DOCS / NONE
        fnm.write_u8(0); // DocValuesType NONE
        fnm.write_u8(0); // DocValuesSkipIndexType NONE
        fnm.write_le_i64(-1); // dvGen
        if f.indexed {
            fnm.write_map_of_strings(&[
                ("PerFieldPostingsFormat.format", "Lucene104"),
                ("PerFieldPostingsFormat.suffix", "0"),
            ]);
        } else {
            fnm.write_map_of_strings(&[]);
        }
        fnm.write_vint(0); // pointDataDimensionCount
        fnm.write_vint(0); // vectorDimension
        fnm.write_u8(1); // VectorEncoding FLOAT32 (default when no vectors)
        fnm.write_u8(0); // VectorSimilarityFunction EUCLIDEAN
    }
    fnm.write_footer();
    fnm.buf
}

/// StoredFieldsInts.writeInts mirror (count < 128: remainder-only encoding).
fn write_stored_ints(out: &mut Output, values: &[u32]) {
    assert!(values.len() > 1, "single-doc chunks use plain vints");
    assert!(values.len() < 128, "spike writer: <128 docs per chunk");
    let all_equal = values.iter().all(|v| *v == values[0]);
    if all_equal {
        out.write_u8(0);
        out.write_vint(values[0]);
        return;
    }
    let max = values.iter().fold(0u32, |a, v| a | *v);
    if max <= 0xFF {
        out.write_u8(8);
        for v in values {
            out.write_u8(*v as u8);
        }
    } else if max <= 0xFFFF {
        out.write_u8(16);
        for v in values {
            out.write_le_i16(*v as u16 as i16);
        }
    } else {
        out.write_u8(32);
        for v in values {
            out.write_le_u32(*v);
        }
    }
}

fn to_base36(mut n: u64) -> String {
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
