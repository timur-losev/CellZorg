// SPDX-License-Identifier: AGPL-3.0-only
// Method: original composition over the ported readers in this crate.
//
// Minimal reusable index reader: opens a (single-segment, non-deleted)
// index directory and exposes per-field terms, postings, norms and stats
// for the search runtime. Explicit limits are panics/errors, not silence.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::codec_util::ID_LENGTH;
use crate::field_infos::{FieldInfo, IndexOptions};
use crate::postings::IntBlockTermState;
use crate::{compound, field_infos, norms, positions, postings, segment_info, segment_infos, terms};

pub struct FieldSearchData {
    pub info_index: usize,
    /// sorted term -> state
    pub terms: BTreeMap<Vec<u8>, IntBlockTermState>,
    /// per-doc norm (dense by docID; 1 where absent/omitted)
    pub norms: Vec<i64>,
    pub doc_count: u32,
    pub sum_total_term_freq: u64,
    pub sum_doc_freq: u64,
}

pub struct SegmentHandle {
    dir: PathBuf,
    pub seg_name: String,
    pub seg_id: [u8; ID_LENGTH],
    pub max_doc: i32,
    pub is_compound: bool,
    pub fields: Vec<FieldInfo>,
    doc_file_cache: BTreeMap<String, Vec<u8>>, // per postings suffix
    pos_file_cache: BTreeMap<String, Vec<u8>>,
}

impl SegmentHandle {
    /// Open the single segment of the latest commit in `dir`.
    pub fn open(dir: &Path) -> Result<SegmentHandle, Box<dyn std::error::Error>> {
        let names: Vec<String> = std::fs::read_dir(dir)?
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect();
        let (segments_file, generation) =
            segment_infos::latest_segments_file(&names).ok_or("no segments_N")?;
        let commit =
            segment_infos::read_commit(&std::fs::read(dir.join(&segments_file))?, generation)?;
        if commit.segments.len() != 1 {
            return Err(format!("expected 1 segment, found {}", commit.segments.len()).into());
        }
        let sci = &commit.segments[0];
        if sci.del_gen != -1 {
            return Err("segments with deletions not supported yet".into());
        }
        let si_bytes = std::fs::read(dir.join(format!("{}.si", sci.name)))?;
        let si = segment_info::read(&si_bytes, &sci.id)?;
        let (fnm, fnm_suffix) = if sci.field_infos_gen != -1 {
            let g = crate::segment_writer::to_base36(sci.field_infos_gen as u64);
            (std::fs::read(dir.join(format!("{}_{g}.fnm", sci.name)))?, g)
        } else {
            (
                load_virtual(dir, &sci.name, ".fnm", si.is_compound_file, &sci.id)?,
                String::new(),
            )
        };
        let fields = field_infos::read(&fnm, &sci.id, &fnm_suffix)?;
        Ok(SegmentHandle {
            dir: dir.to_path_buf(),
            seg_name: sci.name.clone(),
            seg_id: sci.id,
            max_doc: si.max_doc,
            is_compound: si.is_compound_file,
            fields,
            doc_file_cache: BTreeMap::new(),
            pos_file_cache: BTreeMap::new(),
        })
    }

    pub fn field(&self, name: &str) -> Option<&FieldInfo> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// Resolve the Lucene104 postings suffix for a field (following the
    /// ES87BloomFilter wrapper to its delegate when needed).
    fn postings_suffix(&self, info: &FieldInfo) -> Result<String, Box<dyn std::error::Error>> {
        let fmt = info
            .attributes
            .get("PerFieldPostingsFormat.format")
            .ok_or_else(|| format!("field {} has no postings format", info.name))?;
        let sfx = info
            .attributes
            .get("PerFieldPostingsFormat.suffix")
            .ok_or("missing postings suffix")?;
        match fmt.as_str() {
            "Lucene104" => Ok(format!("{fmt}_{sfx}")),
            other => Err(format!("postings format {other} not supported by the search reader").into()),
        }
    }

    /// Load all terms + states + stats of one field.
    pub fn load_field(&mut self, name: &str) -> Result<FieldSearchData, Box<dyn std::error::Error>> {
        let info_index = self
            .fields
            .iter()
            .position(|f| f.name == name)
            .ok_or_else(|| format!("unknown field {name}"))?;
        let info = self.fields[info_index].clone();
        if info.index_options == IndexOptions::None {
            return Err(format!("field {name} is not indexed").into());
        }
        let suffix = self.postings_suffix(&info)?;
        let tmd = self.load(&format!("_{suffix}.tmd"))?;
        let tim = self.load(&format!("_{suffix}.tim"))?;
        let tip = self.load(&format!("_{suffix}.tip"))?;
        let fields = self.fields.clone();
        let lookup = |num: i32| fields.iter().find(|f| f.number == num).map(|f| f.index_options);
        let metas = terms::read_terms_meta(&tmd, &self.seg_id, &suffix, &lookup)?;
        let meta = metas
            .iter()
            .find(|m| m.field_number == info.number)
            .ok_or_else(|| format!("field {name} missing from terms meta"))?;
        let root_fp = terms::trie_root_block_fp(&tip, meta)?;
        let mut entries = Vec::new();
        terms::enumerate_terms(&tim, root_fp, &info, &mut entries)?;
        let mut map = BTreeMap::new();
        for e in entries {
            map.insert(e.term, e.state);
        }

        // norms: dense by docID, defaulting to 1 (omitted norms / absent docs)
        let mut norm_by_doc = vec![1i64; self.max_doc as usize];
        if !info.omit_norms && info.index_options != IndexOptions::None {
            let nvm = self.load(".nvm")?;
            let nvd = self.load(".nvd")?;
            norms::check_data_file(&nvd, &self.seg_id)?;
            let entries = norms::read_meta(&nvm, &self.seg_id)?;
            if let Some(e) = entries.get(&info.number) {
                for (doc, v) in norms::read_norms(&nvd, e, self.max_doc)? {
                    norm_by_doc[doc as usize] = v;
                }
            }
        }

        Ok(FieldSearchData {
            info_index,
            terms: map,
            norms: norm_by_doc,
            doc_count: meta.doc_count as u32,
            sum_total_term_freq: meta.sum_total_term_freq as u64,
            sum_doc_freq: meta.sum_doc_freq as u64,
        })
    }

    /// Postings (doc, freq) for one term state of a field.
    pub fn postings(
        &mut self,
        name: &str,
        state: &IntBlockTermState,
    ) -> Result<Vec<(i32, i32)>, Box<dyn std::error::Error>> {
        let info = self.field(name).ok_or("unknown field")?.clone();
        let suffix = self.postings_suffix(&info)?;
        if !self.doc_file_cache.contains_key(&suffix) {
            let doc = self.load(&format!("_{suffix}.doc"))?;
            postings::check_doc_file(&doc, &self.seg_id, &suffix)?;
            self.doc_file_cache.insert(suffix.clone(), doc);
        }
        let doc_file = &self.doc_file_cache[&suffix];
        Ok(postings::read_postings(doc_file, &info, state)?)
    }

    /// Positions aligned with `postings` for a positional field.
    pub fn positions(
        &mut self,
        name: &str,
        state: &IntBlockTermState,
        plist: &[(i32, i32)],
    ) -> Result<Vec<Vec<i32>>, Box<dyn std::error::Error>> {
        let info = self.field(name).ok_or("unknown field")?.clone();
        let suffix = self.postings_suffix(&info)?;
        if !self.pos_file_cache.contains_key(&suffix) {
            let pos = self.load(&format!("_{suffix}.pos"))?;
            positions::check_pos_file(&pos, &self.seg_id, &suffix)?;
            self.pos_file_cache.insert(suffix.clone(), pos);
        }
        let pos_file = &self.pos_file_cache[&suffix];
        Ok(positions::read_positions(pos_file, &info, state, plist)?)
    }

    pub fn load(&self, ext: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        load_virtual(&self.dir, &self.seg_name, ext, self.is_compound, &self.seg_id)
    }
}

fn load_virtual(
    dir: &Path,
    segment: &str,
    ext: &str,
    is_compound: bool,
    seg_id: &[u8; ID_LENGTH],
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let direct = dir.join(format!("{segment}{ext}"));
    if direct.exists() {
        return Ok(std::fs::read(direct)?);
    }
    if !is_compound {
        return Err(format!("{segment}{ext}: not found and segment is not compound").into());
    }
    let cfe = std::fs::read(dir.join(format!("{segment}.cfe")))?;
    let entries = compound::read_entries(&cfe, seg_id)?;
    let entry = entries
        .get(ext)
        .ok_or_else(|| format!("{ext} not in compound entries"))?;
    let cfs = std::fs::read(dir.join(format!("{segment}.cfs")))?;
    let start = entry.offset as usize;
    let end = start + entry.length as usize;
    Ok(cfs.get(start..end).ok_or("cfs slice out of range")?.to_vec())
}
