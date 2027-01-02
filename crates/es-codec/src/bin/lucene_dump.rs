// SPDX-License-Identifier: AGPL-3.0-only
// Method: original CLI around the ported readers.
//
// Usage: lucene-dump <index-directory>
// Dumps the latest commit of a Lucene/Elasticsearch shard index directory.

use std::collections::BTreeMap;
use std::path::Path;

use core_codec_lucene::field_infos::IndexOptions;
use core_codec_lucene::{
    compound, doc_values, field_infos, norms, points, positions, postings, segment_info,
    segment_infos, stored_fields, terms,
};
use es_codec::{bloom_filter, tsdb_dv_reader};

/// Bloom validation data attached to a delegate work item.
struct BloomCheck {
    bfi: Vec<u8>,
    filters: Vec<bloom_filter::BloomFilterMeta>,
    raw_suffix: String,
}

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_else(|| usage());
    if let Err(e) = run(Path::new(&arg)) {
        eprintln!("ERROR: {e}");
        std::process::exit(1);
    }
}

fn usage() -> ! {
    eprintln!("usage: lucene-dump <index-directory>");
    std::process::exit(2);
}

fn run(dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    es_codec::register_formats();
    let names: Vec<String> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    let (segments_file, generation) = segment_infos::latest_segments_file(&names)
        .ok_or("no segments_N file found in directory")?;

    let bytes = std::fs::read(dir.join(&segments_file))?;
    let commit = segment_infos::read_commit(&bytes, generation)?;

    println!("=== {segments_file} (generation {generation}) ===");
    println!("format version : {}", commit.format);
    println!("written by     : Lucene {}", commit.lucene_version);
    println!("created major  : {}", commit.index_created_version_major);
    println!("commit id      : {}", hex(&commit.id));
    println!("sis version    : {}", commit.version);
    println!("name counter   : {}", commit.counter);
    println!("segments       : {}", commit.segments.len());
    if !commit.user_data.is_empty() {
        println!("user data      :");
        for (k, v) in &commit.user_data {
            println!("  {k} = {v}");
        }
    }

    for sci in &commit.segments {
        println!("\n--- segment {} (codec: {}) ---", sci.name, sci.codec);
        println!("id          : {}", hex(&sci.id));
        println!(
            "deletes     : hard={} soft={} delGen={}",
            sci.del_count, sci.soft_del_count, sci.del_gen
        );

        let si_bytes = std::fs::read(dir.join(format!("{}.si", sci.name)))?;
        let si = segment_info::read(&si_bytes, &sci.id, &sci.name)?;
        println!("maxDoc      : {}", si.max_doc);
        println!("luceneVer   : {} (min {})", si.version,
            si.min_version.map(|v| v.to_string()).unwrap_or_else(|| "-".into()));
        println!("compound    : {}  hasBlocks: {}  sortFields: {}",
            si.is_compound_file, si.has_blocks, si.num_sort_fields);
        if !si.index_sort.is_empty() {
            println!("  indexSort   : {}", core_codec_lucene::index_sort::sort_to_string(&si.index_sort));
        }
        if !si.attributes.is_empty() {
            println!("attributes  : {:?}", si.attributes);
        }
        if let Some(src) = si.diagnostics.get("source") {
            println!("diagnostics : source={src}, lucene.version={}",
                si.diagnostics.get("lucene.version").map(String::as_str).unwrap_or("?"));
        }
        println!("files       : {}", si.files.join(" "));

        // Field infos: either <seg>.fnm on disk, or inside <seg>.cfs via <seg>.cfe
        // Updated field infos (soft-deletes / DV updates) live in gen'd .fnm
        // files outside the compound, with the gen (base36) as header suffix.
        let (fnm, fnm_suffix) = if sci.field_infos_gen != -1 {
            let g = to_base36(sci.field_infos_gen as u64);
            (std::fs::read(dir.join(format!("{}_{g}.fnm", sci.name)))?, g)
        } else {
            (
                load_virtual_file(dir, &sci.name, ".fnm", si.is_compound_file, &sci.id)?,
                String::new(),
            )
        };
        let fields = field_infos::read(&fnm, &sci.id, &fnm_suffix)?;
        println!("fields      : {}", fields.len());
        for f in &fields {
            let mut extras: Vec<String> = Vec::new();
            if f.doc_values != field_infos::DocValuesType::None {
                extras.push(format!("dv={:?}", f.doc_values));
            }
            if f.point_data_dims > 0 {
                extras.push(format!("points={}d/{}B", f.point_data_dims, f.point_num_bytes));
            }
            if f.vector_dimension > 0 {
                extras.push(format!("knn={}d", f.vector_dimension));
            }
            if f.soft_deletes {
                extras.push("soft-deletes".into());
            }
            if f.parent_field {
                extras.push("parent".into());
            }
            println!(
                "  #{:<3} {:<30} {:?} {}",
                f.number,
                f.name,
                f.index_options,
                extras.join(" ")
            );
            if std::env::var_os("FIELD_DETAIL").is_some() {
                println!(
                    "       omitNorms={} payloads={} termVectors={} skipIndex={} dvGen={} pointIndexDims={} attrs={:?}",
                    f.omit_norms,
                    f.store_payloads,
                    f.store_term_vector,
                    f.doc_values_skip_index,
                    f.dv_gen,
                    f.point_index_dims,
                    f.attributes
                );
            }
        }

        // Stored fields: walk .fdt chunks sequentially, print every document.
        {
            let fdm = load_virtual_file(dir, &sci.name, ".fdm", si.is_compound_file, &sci.id)?;
            let chunk_size = stored_fields::read_meta(&fdm, &sci.id)?;
            let fdx = load_virtual_file(dir, &sci.name, ".fdx", si.is_compound_file, &sci.id)?;
            stored_fields::check_index_file(&fdx, &sci.id)?;
            let fdt = load_virtual_file(dir, &sci.name, ".fdt", si.is_compound_file, &sci.id)?;
            let docs = stored_fields::read_all_documents(&fdt, &sci.id, chunk_size, si.max_doc)?;
            println!("stored docs : {} (chunkSize {chunk_size})", docs.len());
            for (doc_id, doc) in docs.iter().enumerate() {
                let rendered: Vec<String> = doc
                    .iter()
                    .map(|sf| {
                        let name = fields
                            .iter()
                            .find(|f| f.number == sf.field_number)
                            .map(|f| f.name.as_str())
                            .unwrap_or("?");
                        let value = match &sf.value {
                            stored_fields::StoredValue::Str(s) => s.clone(),
                            stored_fields::StoredValue::Binary(b) => printable(b),
                            stored_fields::StoredValue::Int(v) => v.to_string(),
                            stored_fields::StoredValue::Long(v) => v.to_string(),
                            stored_fields::StoredValue::Float(v) => format!("{v:?}"),
                            stored_fields::StoredValue::Double(v) => format!("{v:?}"),
                        };
                        format!("{name}={value}")
                    })
                    .collect();
                println!("doc {doc_id}: {}", rendered.join(" "));
            }
        }

        // Term vectors: every document's fields, terms and occurrences
        if fields.iter().any(|f| f.store_term_vector) {
            let tvd = load_virtual_file(dir, &sci.name, ".tvd", si.is_compound_file, &sci.id)?;
            let tvx = load_virtual_file(dir, &sci.name, ".tvx", si.is_compound_file, &sci.id)?;
            let tvm = load_virtual_file(dir, &sci.name, ".tvm", si.is_compound_file, &sci.id)?;
            let view = core_codec_lucene::term_vectors::read_term_vectors(&tvd, &tvx, &tvm, &sci.id, si.max_doc)?;
            println!(
                "term vectors: {} docs in {} chunks ({} dirty, {} dirty docs)",
                view.docs.len(),
                view.num_chunks,
                view.num_dirty_chunks,
                view.num_dirty_docs
            );
            for (doc_id, doc) in view.docs.iter().enumerate().filter(|(_, d)| !d.is_empty()) {
                for f in doc {
                    let name = fields.iter().find(|x| x.number == f.number).map(|x| x.name.as_str()).unwrap_or("?");
                    let terms: Vec<String> = f
                        .terms
                        .iter()
                        .map(|t| {
                            let occ: Vec<String> = t
                                .occurrences
                                .iter()
                                .map(|o| format!("{}@{}-{}{}", o.position, o.start_offset, o.end_offset, printable(&o.payload)))
                                .collect();
                            format!("{}x{}[{}]", printable(&t.term), t.freq, occ.join(","))
                        })
                        .collect();
                    println!(
                        "tv {doc_id} {name} pos={} off={} pay={}: {}",
                        f.positions,
                        f.offsets,
                        f.payloads,
                        terms.join(" ")
                    );
                }
            }
        }

        // Points (BKD)
        if fields.iter().any(|f| f.point_data_dims > 0) {
            let kdm = load_virtual_file(dir, &sci.name, ".kdm", si.is_compound_file, &sci.id)?;
            let kdi = load_virtual_file(dir, &sci.name, ".kdi", si.is_compound_file, &sci.id)?;
            let kdd = load_virtual_file(dir, &sci.name, ".kdd", si.is_compound_file, &sci.id)?;
            points::check_data_file(&kdd, &sci.id, "")?;
            for meta in points::read_meta(&kdm, &kdi, &sci.id, "")? {
                let name = fields
                    .iter()
                    .find(|f| f.number == meta.field_number)
                    .map(|f| f.name.as_str())
                    .unwrap_or("?");
                for e in points::read_all_points(&kdd, &meta)? {
                    println!("point {name} doc {}: 0x{}", e.doc, hex(&e.value));
                }
            }
        }

        // Norms for fields that keep them
        if fields.iter().any(|f| {
            f.index_options != IndexOptions::None && !f.omit_norms
        }) {
            let nvm = load_virtual_file(dir, &sci.name, ".nvm", si.is_compound_file, &sci.id)?;
            let nvd = load_virtual_file(dir, &sci.name, ".nvd", si.is_compound_file, &sci.id)?;
            norms::check_data_file(&nvd, &sci.id)?;
            let entries = norms::read_meta(&nvm, &sci.id)?;
            for (field, e) in &entries {
                let name = fields
                    .iter()
                    .find(|f| f.number == *field)
                    .map(|f| f.name.as_str())
                    .unwrap_or("?");
                for (d, v) in norms::read_norms(&nvd, e, si.max_doc)? {
                    println!("norm {name} doc {d}: {v}");
                }
            }
        }

        // Doc values: group fields by (dvGen, per-field format, suffix).
        {
            let mut dv_groups: BTreeMap<(i64, String), Vec<&field_infos::FieldInfo>> =
                BTreeMap::new();
            let mut tsdb_fields: Vec<&field_infos::FieldInfo> = Vec::new();
            for f in &fields {
                if f.doc_values == field_infos::DocValuesType::None {
                    continue;
                }
                let fmt = f.attributes.get("PerFieldDocValuesFormat.format");
                let sfx = f.attributes.get("PerFieldDocValuesFormat.suffix");
                match (fmt, sfx) {
                    (Some(fmt), Some(sfx)) if fmt == "Lucene90" => {
                        dv_groups
                            .entry((f.dv_gen, format!("{fmt}_{sfx}")))
                            .or_default()
                            .push(f);
                    }
                    (Some(fmt), Some(_)) if tsdb_dv_reader::FORMAT_NAMES.contains(&fmt.as_str()) => {
                        tsdb_fields.push(f)
                    }
                    (Some(fmt), Some(sfx)) if fmt == es_codec::es94_bloom_dv::FORMAT_NAME => {
                        // the filter is the field's only content
                        let suffix = format!("{fmt}_{sfx}");
                        let meta = load_virtual_file(dir, &sci.name, &format!("_{suffix}.{}", es_codec::es94_bloom_dv::META_EXTENSION), si.is_compound_file, &sci.id)?;
                        let data = load_virtual_file(dir, &sci.name, &format!("_{suffix}.{}", es_codec::es94_bloom_dv::DATA_EXTENSION), si.is_compound_file, &sci.id)?;
                        let bloom = es_codec::es94_bloom_dv::BloomReader::read(&meta, &data, &sci.id, &suffix)?;
                        let set: u32 = bloom.bytes.iter().map(|b| b.count_ones()).sum();
                        println!(
                            "  dv field {}: bloom filter of {} bytes, {} hash functions, {} bits set{}",
                            f.name,
                            bloom.bytes.len(),
                            bloom.num_hash_functions,
                            set,
                            if bloom.always_matches { " (always matches)" } else { "" }
                        );
                    }
                    (Some(fmt), _) => println!(
                        "  (skipping dv field {}: format {} not implemented)",
                        f.name, fmt
                    ),
                    _ => println!("  (dv field {} has no per-field attributes)", f.name),
                }
            }
            for ((gen, suffix), dv_fields) in &dv_groups {
                // gen'd DV updates live outside the compound file, and their
                // index-header suffix is "<gen36>_<format>_<suffix>".
                let (dvm, dvd, header_suffix) = if *gen == -1 {
                    (
                        load_virtual_file(dir, &sci.name, &format!("_{suffix}.dvm"), si.is_compound_file, &sci.id)?,
                        load_virtual_file(dir, &sci.name, &format!("_{suffix}.dvd"), si.is_compound_file, &sci.id)?,
                        suffix.clone(),
                    )
                } else {
                    let g = to_base36(*gen as u64);
                    (
                        std::fs::read(dir.join(format!("{}_{g}_{suffix}.dvm", sci.name)))?,
                        std::fs::read(dir.join(format!("{}_{g}_{suffix}.dvd", sci.name)))?,
                        format!("{g}_{suffix}"),
                    )
                };
                let entries = doc_values::read_meta(&dvm, &sci.id, &header_suffix, &fields)?;
                doc_values::check_data_file(&dvd, &sci.id, &header_suffix)?;
                for f in dv_fields {
                    let entry = entries.get(&f.number).ok_or_else(|| {
                        format!("dv entry for field {} missing in _{suffix}", f.name)
                    })?;
                    dump_dv_field(&dvd, f, entry, si.max_doc)?;
                }
            }
            // the TSDB doc-values formats, read through the segment reader
            // (values per document, as the Lucene90 fields print)
            if !tsdb_fields.is_empty() {
                es_codec::register_formats();
                let seg = core_codec_lucene::reader::SegmentHandle::open(
                    dir, &sci.name, &sci.id, sci.del_gen, sci.field_infos_gen,
                ).map_err(|e| e.to_string())?;
                for f in tsdb_fields {
                    let emit = |doc: usize, vals: Vec<String>| {
                        if !vals.is_empty() {
                            println!("dv {} doc {}: {}", f.name, doc, vals.join(","));
                        }
                    };
                    match f.doc_values {
                        field_infos::DocValuesType::Sorted | field_infos::DocValuesType::SortedSet => {
                            let (ords, terms) = seg.ordinal_dv_by_doc(&f.name).map_err(|e| e.to_string())?.unwrap_or_default();
                            for (d, o) in ords.iter().enumerate() {
                                emit(d, o.iter().map(|&o| printable(&terms[o as usize])).collect());
                            }
                        }
                        _ => {
                            for (d, v) in seg.numeric_dv_by_doc(&f.name).map_err(|e| e.to_string())?.unwrap_or_default().iter().enumerate() {
                                emit(d, v.iter().map(|v| v.to_string()).collect());
                            }
                        }
                    }
                }
            }
        }

        // Terms + postings per indexed field, grouped by per-field format suffix.
        // Work items: (lucene104 suffix, fields, optional bloom (.bfi, filters)).
        let mut work: BTreeMap<String, (Vec<&field_infos::FieldInfo>, Option<BloomCheck>)> =
            BTreeMap::new();
        let mut bloom_suffixes: Vec<(String, Vec<&field_infos::FieldInfo>)> = Vec::new();
        let mut es812_suffixes: BTreeMap<String, Vec<&field_infos::FieldInfo>> = BTreeMap::new();
        let mut completion_suffixes: Vec<String> = Vec::new();
        for f in &fields {
            if f.index_options == IndexOptions::None {
                continue;
            }
            let format = f.attributes.get("PerFieldPostingsFormat.format");
            let suffix = f.attributes.get("PerFieldPostingsFormat.suffix");
            if let (Some(fmt), Some(sfx)) = (format, suffix) {
                match fmt.as_str() {
                    "Lucene104" => {
                        work.entry(format!("{fmt}_{sfx}")).or_default().0.push(f);
                    }
                    // the delegate's postings under the completion suffix,
                    // then the suggesters (.cmp / .lkp)
                    core_codec_lucene::completion::FORMAT_NAME => {
                        let key = format!("{fmt}_{sfx}");
                        work.entry(key.clone()).or_default().0.push(f);
                        if !completion_suffixes.contains(&key) {
                            completion_suffixes.push(key);
                        }
                    }
                    es_codec::synthetic_id::FORMAT_NAME => {
                        println!("  (field {}: postings format {} keeps no terms on disk)", f.name, fmt)
                    }
                    es_codec::es812_postings::CODEC_NAME => {
                        es812_suffixes.entry(format!("{fmt}_{sfx}")).or_default().push(f);
                    }
                    "ES87BloomFilter" => {
                        let key = format!("{fmt}_{sfx}");
                        match bloom_suffixes.iter_mut().find(|(k, _)| *k == key) {
                            Some((_, v)) => v.push(f),
                            None => bloom_suffixes.push((key, vec![f])),
                        }
                    }
                    other => println!(
                        "  (skipping field {}: postings format {} not implemented in spike)",
                        f.name, other
                    ),
                }
            } else {
                println!("  (field {} has no per-field postings attributes)", f.name);
            }
        }

        // Resolve bloom-wrapped fields to their delegate format/suffix.
        for (bloom_suffix, bloom_fields) in &bloom_suffixes {
            let bfm = load_virtual_file(dir, &sci.name, &format!("_{bloom_suffix}.bfm"), si.is_compound_file, &sci.id)?;
            let meta = bloom_filter::read_meta(&bfm, &sci.id, bloom_suffix)?;
            let bfi = load_virtual_file(dir, &sci.name, &format!("_{bloom_suffix}.bfi"), si.is_compound_file, &sci.id)?;
            bloom_filter::check_index_file(&bfi, &sci.id, bloom_suffix, meta.index_file_length)?;
            println!(
                "bloom [{}]: {} delegate group(s), {} filter(s)",
                bloom_suffix,
                meta.groups.len(),
                meta.filters.len()
            );
            for group in &meta.groups {
                if group.postings_format == es_codec::es812_postings::CODEC_NAME {
                    let entry = es812_suffixes.entry(group.suffix.clone()).or_default();
                    entry.extend(bloom_fields.iter().filter(|f| group.field_numbers.contains(&f.number)));
                    continue;
                }
                if group.postings_format != "Lucene104" {
                    println!(
                        "  (skipping bloom delegate format {}: not implemented)",
                        group.postings_format
                    );
                    continue;
                }
                let delegate_key = format!("Lucene104_bloom_{}", group.suffix);
                let entry = work.entry(delegate_key).or_default();
                for f in bloom_fields {
                    if group.field_numbers.contains(&f.number) {
                        entry.0.push(f);
                    }
                }
                entry.1 = Some(BloomCheck {
                    bfi: bfi.clone(),
                    filters: meta
                        .filters
                        .iter()
                        .map(|flt| bloom_filter::BloomFilterMeta {
                            field_number: flt.field_number,
                            start_fp: flt.start_fp,
                            size: flt.size,
                        })
                        .collect(),
                    raw_suffix: group.suffix.clone(),
                });
            }
        }

        for (key, (flds, bloom)) in &work {
            let suffix: &str = match bloom {
                Some(b) => &b.raw_suffix,
                None => key,
            };
            let tmd = load_virtual_file(dir, &sci.name, &format!("_{suffix}.tmd"), si.is_compound_file, &sci.id)?;
            let tim = load_virtual_file(dir, &sci.name, &format!("_{suffix}.tim"), si.is_compound_file, &sci.id)?;
            let tip = load_virtual_file(dir, &sci.name, &format!("_{suffix}.tip"), si.is_compound_file, &sci.id)?;
            let doc = load_virtual_file(dir, &sci.name, &format!("_{suffix}.doc"), si.is_compound_file, &sci.id)?;
            let doc_payload = postings::check_doc_file(&doc, &sci.id, suffix)?;
            let has_positional_field = flds.iter().any(|f| {
                matches!(
                    f.index_options,
                    IndexOptions::DocsAndFreqsAndPositions
                        | IndexOptions::DocsAndFreqsAndPositionsAndOffsets
                )
            });
            let pos = if has_positional_field {
                let p = load_virtual_file(dir, &sci.name, &format!("_{suffix}.pos"), si.is_compound_file, &sci.id)?;
                positions::check_pos_file(&p, &sci.id, suffix)?;
                Some(p)
            } else {
                None
            };
            let pay = if flds
                .iter()
                .any(|f| f.index_options == IndexOptions::DocsAndFreqsAndPositionsAndOffsets || f.store_payloads)
            {
                let p = load_virtual_file(dir, &sci.name, &format!("_{suffix}.pay"), si.is_compound_file, &sci.id)?;
                positions::check_pay_file(&p, &sci.id, suffix)?;
                Some(p)
            } else {
                None
            };

            let lookup = |num: i32| {
                fields.iter().find(|f| f.number == num).map(|f| f.index_options)
            };
            let metas = terms::read_terms_meta(&tmd, &sci.id, suffix, &lookup)?;

            for meta in &metas {
                let Some(info) = flds.iter().find(|f| f.number == meta.field_number) else {
                    continue; // field handled by this format but not selected
                };
                println!(
                    "\nterms of {:<12} [{}]: {} terms, sumDocFreq={}, sumTTF={}, docCount={}",
                    info.name, suffix, meta.num_terms, meta.sum_doc_freq,
                    meta.sum_total_term_freq, meta.doc_count
                );
                let root_fp = terms::trie_root_block_fp(&tip, meta)?;
                let mut entries = Vec::new();
                terms::enumerate_terms(&tim, root_fp, info, &mut entries)?;
                if entries.len() as i64 != meta.num_terms {
                    return Err(format!(
                        "term count mismatch for {}: enumerated {}, .tmd says {}",
                        info.name, entries.len(), meta.num_terms
                    ).into());
                }
                if let Some(b) = bloom {
                    if let Some(flt) =
                        b.filters.iter().find(|flt| flt.field_number == info.number)
                    {
                        let mut positive = 0usize;
                        for e in &entries {
                            if bloom_filter::may_contain(&b.bfi, flt, &e.term)? {
                                positive += 1;
                            }
                        }
                        println!(
                            "bloom check {}: {}/{} enumerated terms positive (false negatives would be a bug)",
                            info.name, positive, entries.len()
                        );
                        if positive != entries.len() {
                            return Err(format!(
                                "bloom filter false negative for field {}",
                                info.name
                            ).into());
                        }
                    }
                }
                for e in entries.iter() {
                    let plist = postings::read_postings(doc_payload, info, &e.state)?;
                    let is_positional = matches!(
                        info.index_options,
                        IndexOptions::DocsAndFreqsAndPositions
                            | IndexOptions::DocsAndFreqsAndPositionsAndOffsets
                    );
                    let pos_lists = if is_positional {
                        let pos_file = pos.as_deref().ok_or("positional field but no .pos file")?;
                        Some(positions::read_positions_full(pos_file, pay.as_deref(), info, &e.state, &plist)?)
                    } else {
                        None
                    };
                    let docs: Vec<String> = plist
                        .iter()
                        .enumerate()
                        .map(|(i, (d, f))| match &pos_lists {
                            // offsets as position[start-end], payloads as
                            // position<hex>
                            Some(tp) => {
                                let ps: Vec<String> = tp.positions[i]
                                    .iter()
                                    .enumerate()
                                    .map(|(k, p)| {
                                        let mut one = match tp.offsets.get(i).and_then(|o| o.get(k)) {
                                            Some((s, e)) => format!("{p}[{s}-{e}]"),
                                            None => p.to_string(),
                                        };
                                        if let Some(pl) = tp.payloads.get(i).and_then(|pl| pl.get(k)).filter(|pl| !pl.is_empty()) {
                                            one.push_str(&format!("<{}>", hex(pl)));
                                        }
                                        one
                                    })
                                    .collect();
                                format!("{d}:{f}@{}", ps.join(","))
                            }
                            None if info.index_options == IndexOptions::Docs => d.to_string(),
                            None => format!("{d}:{f}"),
                        })
                        .collect();
                    println!(
                        "  {:<24} df={:<3} ttf={:<4} -> [{}]",
                        printable(&e.term), e.doc_freq, e.total_term_freq, docs.join(" ")
                    );
                }
            }
        }
        for (suffix, flds) in &es812_suffixes {
            dump_es812_group(dir, &sci.name, &sci.id, si.is_compound_file, si.max_doc, suffix, flds, &fields)?;
        }
        for suffix in &completion_suffixes {
            dump_completion(dir, &sci.name, &sci.id, si.is_compound_file, suffix, &fields)?;
        }
    }
    println!("\nOK: all headers, ids, suffixes and CRC32 footers verified.");
    Ok(())
}

/// A completion group's index (.cmp) and each field's suggester (.lkp):
/// its parameters and the FST's entries, analyzed form -> (weight,
/// surface form and doc payload).
fn dump_completion(
    dir: &std::path::Path,
    seg: &str,
    id: &[u8; 16],
    compound: bool,
    suffix: &str,
    fields: &[field_infos::FieldInfo],
) -> Result<(), Box<dyn std::error::Error>> {
    use core_codec_lucene::completion;
    let cmp = load_virtual_file(dir, seg, &format!("_{suffix}.{}", completion::INDEX_EXTENSION), compound, id)?;
    let lkp = load_virtual_file(dir, seg, &format!("_{suffix}.{}", completion::DICT_EXTENSION), compound, id)?;
    let metas = completion::read_index(&cmp, id, suffix)?;
    println!("completion [{suffix}]: {} field(s)", metas.len());
    for m in &metas {
        let name = fields.iter().find(|f| f.number == m.number).map_or("?", |f| f.name.as_str());
        let s = completion::load_suggester(&lkp, id, suffix, m.file_pointer)?;
        println!(
            "  field {name}: weights [{}..{}] type {} max_analyzed_paths {} payload_sep {} fst {} bytes",
            m.min_weight, m.max_weight, m.field_type, s.max_analyzed_paths_per_output, s.payload_sep, s.fst.num_bytes
        );
        let meta = core_codec_lucene::fst::FstMetadata {
            version: 0,
            input_type: core_codec_lucene::fst::INPUT_TYPE_BYTE1,
            empty_output: s.fst.empty_output.clone(),
            start_node: s.fst.start_node,
            num_bytes: s.fst.num_bytes,
        };
        for (input, (weight, payload)) in
            core_codec_lucene::fst::entries_with::<completion::WeightPayloadOutputs>(&meta, &s.fst.bytes)?
        {
            println!("    {:<24} w={weight:<10} {}", printable(&input), hex(&payload));
        }
    }
    Ok(())
}

/// The terms and postings of an ES812Postings group, then the group
/// written anew from them (and the norms) by this node's writer, file by
/// file against the segment's: the format's byte-exactness check.
#[allow(clippy::too_many_arguments)]
fn dump_es812_group(
    dir: &Path,
    seg: &str,
    id: &[u8; 16],
    compound: bool,
    max_doc: i32,
    suffix: &str,
    flds: &[&field_infos::FieldInfo],
    fields: &[field_infos::FieldInfo],
) -> Result<(), Box<dyn std::error::Error>> {
    use core_codec_lucene::postings_writer::{IndexOpts, Posting};
    use core_codec_lucene::segment_writer::FieldPostingsIn;
    use es_codec::es812_postings;
    let load = |ext: &str| load_virtual_file(dir, seg, &format!("_{suffix}.{ext}"), compound, id);
    let (tmd, tim, tip, doc) = (load("tmd")?, load("tim")?, load("tip")?, load("doc")?);
    let has_prox = fields.iter().any(|f| {
        matches!(f.index_options, IndexOptions::DocsAndFreqsAndPositions | IndexOptions::DocsAndFreqsAndPositionsAndOffsets)
    });
    let pos = if has_prox { Some(load("pos")?) } else { None };
    let lookup = |num: i32| fields.iter().find(|f| f.number == num).map(|f| f.index_options);
    let norms_of = |f: &field_infos::FieldInfo| -> Result<BTreeMap<i32, i64>, Box<dyn std::error::Error>> {
        let mut out = BTreeMap::new();
        if f.omit_norms {
            return Ok(out);
        }
        let nvm = load_virtual_file(dir, seg, ".nvm", compound, id)?;
        let nvd = load_virtual_file(dir, seg, ".nvd", compound, id)?;
        let entries = norms::read_meta(&nvm, id)?;
        if let Some(e) = entries.get(&f.number) {
            out.extend(norms::read_norms(&nvd, e, max_doc)?);
        }
        Ok(out)
    };
    let mut sorted: Vec<&field_infos::FieldInfo> = flds.to_vec();
    sorted.sort_by(|a, b| a.name.encode_utf16().cmp(b.name.encode_utf16()));
    let mut rebuilt: Vec<(i32, FieldPostingsIn)> = Vec::new();
    for info in sorted {
        let Some((field, entries)) = es812_postings::read_terms(&tmd, &tim, &tip, id, suffix, max_doc, info, &lookup)? else {
            continue;
        };
        println!(
            "\nterms of {:<12} [{}]: {} terms, sumDocFreq={}, sumTTF={}, docCount={}",
            info.name, suffix, field.num_terms, field.sum_doc_freq, field.sum_total_term_freq, field.doc_count
        );
        if entries.len() as i64 != field.num_terms {
            return Err(format!("term count mismatch for {}: {} vs {}", info.name, entries.len(), field.num_terms).into());
        }
        let opts = match info.index_options {
            IndexOptions::Docs => IndexOpts::Docs,
            IndexOptions::DocsAndFreqs => IndexOpts::Freqs,
            _ => IndexOpts::Positions,
        };
        let norms = norms_of(info)?;
        let mut terms = BTreeMap::new();
        for e in &entries {
            let plist = es812_postings::read_postings(&doc, info, &e.state)?;
            let pos_lists = if opts == IndexOpts::Positions {
                let p = pos.as_deref().ok_or("positional field but no .pos file")?;
                Some(es812_postings::read_positions(p, info, &e.state, &plist)?)
            } else {
                None
            };
            let shown: Vec<String> = plist
                .iter()
                .enumerate()
                .map(|(i, (d, f))| match &pos_lists {
                    Some(pl) => format!("{d}:{f}@{}", pl[i].iter().map(|p| p.to_string()).collect::<Vec<_>>().join(",")),
                    None if opts == IndexOpts::Docs => d.to_string(),
                    None => format!("{d}:{f}"),
                })
                .collect();
            if shown.len() <= 64 {
                println!("  {:<24} df={:<3} ttf={:<4} -> [{}]", printable(&e.term), e.doc_freq, e.total_term_freq, shown.join(" "));
            } else {
                println!("  {:<24} df={:<3} ttf={:<4} -> [{} ...]", printable(&e.term), e.doc_freq, e.total_term_freq, shown[..64].join(" "));
            }
            let postings: Vec<Posting> = plist
                .iter()
                .enumerate()
                .map(|(i, (d, f))| Posting {
                    doc: *d,
                    freq: *f,
                    positions: pos_lists.as_ref().map(|pl| pl[i].clone()).unwrap_or_default(),
                    // ES812 offsets are refused by es812_postings::read_positions
                    offsets: Vec::new(),
                    norm: norms.get(d).copied().unwrap_or(1),
                    payloads: Vec::new(),
                })
                .collect();
            terms.insert(e.term.clone(), postings);
        }
        rebuilt.push((info.number, FieldPostingsIn { opts, payloads: info.store_payloads, terms }));
    }
    let has_pay = fields.iter().any(|f| f.index_options == IndexOptions::DocsAndFreqsAndPositionsAndOffsets || f.store_payloads);
    let group = es812_postings::write_group(id, suffix, max_doc, &rebuilt, has_prox, has_pay);
    let mut files: Vec<(&str, &[u8], &[u8])> = vec![("doc", &doc, &group.doc), ("tim", &tim, &group.tim), ("tip", &tip, &group.tip), ("tmd", &tmd, &group.tmd)];
    if let (Some(p), Some(g)) = (&pos, &group.pos) {
        files.push(("pos", p, g));
    }
    for (ext, theirs, ours) in files {
        match theirs.iter().zip(ours.iter()).position(|(a, b)| a != b) {
            None if theirs.len() == ours.len() => println!("ES812 rewrite [{suffix}] .{ext}: identical ({} bytes)", theirs.len()),
            at => println!(
                "ES812 rewrite [{suffix}] .{ext}: DIFFERS at byte {} (ours {} bytes, theirs {})",
                at.unwrap_or(theirs.len().min(ours.len())),
                ours.len(),
                theirs.len()
            ),
        }
    }
    Ok(())
}

/// Read `<segment><ext>` either directly or out of the compound file.
fn load_virtual_file(
    dir: &Path,
    segment: &str,
    ext: &str,
    compound: bool,
    seg_id: &[u8; 16],
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let direct = dir.join(format!("{segment}{ext}"));
    if direct.exists() {
        return Ok(std::fs::read(direct)?);
    }
    if !compound {
        return Err(format!("{segment}{ext}: not found and segment is not compound").into());
    }
    let cfe = std::fs::read(dir.join(format!("{segment}.cfe")))?;
    let entries: BTreeMap<String, compound::FileEntry> = compound::read_entries(&cfe, seg_id)?;
    let entry = entries
        .get(ext)
        .ok_or_else(|| format!("{ext} not in compound entries: {:?}", entries.keys()))?;
    let cfs = std::fs::read(dir.join(format!("{segment}.cfs")))?;
    let start = entry.offset as usize;
    let end = start + entry.length as usize;
    Ok(cfs.get(start..end).ok_or("cfs slice out of range")?.to_vec())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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

/// Print one doc-values field: "dv <name> doc <id>: v1,v2".
fn dump_dv_field(
    dvd: &[u8],
    f: &field_infos::FieldInfo,
    entry: &doc_values::DvEntry,
    max_doc: i32,
) -> Result<(), Box<dyn std::error::Error>> {
    use doc_values::{all_terms, docs_with_field, monotonic_get, DvEntry, NumericValues};

    let emit = |doc: i32, vals: Vec<String>| {
        println!("dv {} doc {}: {}", f.name, doc, vals.join(","));
    };
    // resolve the docID list; None = dense
    let dense_range: Vec<i32>;
    match entry {
        DvEntry::Numeric(e) => {
            let docs = docs_with_field(
                dvd, e.docs_with_field_offset, e.docs_with_field_length,
                e.dense_rank_power, e.num_values,
            )?;
            let docs = match &docs {
                None => { dense_range = (0..max_doc).collect(); &dense_range }
                Some(v) => v,
            };
            let mut values = NumericValues::new(dvd, e);
            for (j, d) in docs.iter().enumerate() {
                emit(*d, vec![values.get(j as u64)?.to_string()]);
            }
        }
        DvEntry::SortedNumeric(sn) => {
            dump_sorted_numeric(dvd, f, sn, max_doc, |doc, vals| {
                emit(doc, vals.iter().map(|v| v.to_string()).collect())
            })?;
        }
        DvEntry::Sorted(se) => {
            let terms = all_terms(dvd, &se.terms)?;
            let docs = docs_with_field(
                dvd, se.ords.docs_with_field_offset, se.ords.docs_with_field_length,
                se.ords.dense_rank_power, se.ords.num_values,
            )?;
            let docs = match &docs {
                None => { dense_range = (0..max_doc).collect(); &dense_range }
                Some(v) => v,
            };
            let mut ords = NumericValues::new(dvd, &se.ords);
            for (j, d) in docs.iter().enumerate() {
                let ord = ords.get(j as u64)?;
                emit(*d, vec![printable(&terms[ord as usize])]);
            }
        }
        DvEntry::SortedSet(ss) => {
            if let Some(se) = &ss.single {
                return dump_dv_field(dvd, f, &DvEntry::Sorted(se.clone()), max_doc);
            }
            let (sn, td) = ss.multi.as_ref().expect("single or multi");
            let terms = all_terms(dvd, td)?;
            dump_sorted_numeric(dvd, f, sn, max_doc, |doc, vals| {
                emit(doc, vals.iter().map(|o| printable(&terms[*o as usize])).collect())
            })?;
        }
        DvEntry::Binary(be) => {
            let docs = docs_with_field(
                dvd, be.docs_with_field_offset, be.docs_with_field_length,
                be.dense_rank_power, be.num_docs_with_field as u64,
            )?;
            let docs = match &docs {
                None => { dense_range = (0..max_doc).collect(); &dense_range }
                Some(v) => v,
            };
            for (j, d) in docs.iter().enumerate() {
                let (start, end) = match &be.addresses {
                    Some((off, meta)) => (
                        monotonic_get(meta, &dvd[*off as usize..], j as u64)? as usize,
                        monotonic_get(meta, &dvd[*off as usize..], j as u64 + 1)? as usize,
                    ),
                    None => {
                        let l = be.min_length as usize;
                        (j * l, (j + 1) * l)
                    }
                };
                let base = be.data_offset as usize;
                emit(*d, vec![printable(&dvd[base + start..base + end])]);
            }
        }
    }
    Ok(())
}

/// Shared SORTED_NUMERIC walk: calls sink(doc, values-as-i64).
fn dump_sorted_numeric(
    dvd: &[u8],
    _f: &field_infos::FieldInfo,
    sn: &doc_values::SortedNumericEntry,
    max_doc: i32,
    mut sink: impl FnMut(i32, &[i64]),
) -> Result<(), Box<dyn std::error::Error>> {
    use doc_values::{docs_with_field, monotonic_get, NumericValues};
    let docs = docs_with_field(
        dvd,
        sn.numeric.docs_with_field_offset,
        sn.numeric.docs_with_field_length,
        sn.numeric.dense_rank_power,
        sn.num_docs_with_field as u64,
    )?;
    let dense_range: Vec<i32>;
    let docs = match &docs {
        None => { dense_range = (0..max_doc).collect(); &dense_range }
        Some(v) => v,
    };
    let mut values = NumericValues::new(dvd, &sn.numeric);
    for (j, d) in docs.iter().enumerate() {
        let (start, end) = match &sn.addresses {
            Some((off, meta)) => (
                monotonic_get(meta, &dvd[*off as usize..], j as u64)? as u64,
                monotonic_get(meta, &dvd[*off as usize..], j as u64 + 1)? as u64,
            ),
            None => (j as u64, j as u64 + 1),
        };
        let mut vals = Vec::with_capacity((end - start) as usize);
        for k in start..end {
            vals.push(values.get(k)?);
        }
        sink(*d, &vals);
    }
    Ok(())
}

/// Terms are arbitrary bytes (_id is binary); print ASCII-safe.
fn printable(term: &[u8]) -> String {
    if term.iter().all(|b| (0x20..0x7f).contains(b)) {
        String::from_utf8_lossy(term).into_owned()
    } else {
        format!("0x{}", hex(term))
    }
}
