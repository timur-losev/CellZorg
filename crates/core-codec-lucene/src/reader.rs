// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90LiveDocsFormat.java
//   lucene/core/src/java/org/apache/lucene/index/SoftDeletesDirectoryReaderWrapper.java
//   lucene/core/src/java/org/apache/lucene/index/StandardDirectoryReader.java
//   lucene/core/src/java/org/apache/lucene/codecs/perfield/PerField{Postings,DocValues}Format.java (FieldsReader)
//   lucene/core/src/java/org/apache/lucene/search/FieldExistsQuery.java (norms, else vectors, else doc values)
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90DocValuesProducer.java (getBinary, getSkipper)
//   lucene/core/src/java/org/apache/lucene/index/CodecReader.java (getDocValuesSkipper)
//   lucene/core/src/java/org/apache/lucene/index/PointValues.java (getMin/MaxPackedValue of a reader)
//   lucene/core/src/java/org/apache/lucene/index/BaseCompositeReader.java (the subReadersSorter)
//   (composition over the ported format readers in this crate)
//
// Index reader for the search runtime: opens every segment of the latest
// commit, applies hard deletes (.liv) and soft deletes (docs carrying a
// value in the soft-deletes doc-values field, generation-aware), and — like
// SoftDeletesDirectoryReaderWrapper — DROPS segments whose live count is 0,
// which removes them from docID numbering AND from collection statistics.
// A writer's point-in-time view (open_view) keeps such segments instead: the
// writer already dropped every fully deleted segment its merge policy does
// not retain, and an NRT reader includes all the others.
//
// JVM artifact note: Lucene picks a sparse or dense in-memory bitset for live
// docs by deletion rate; the on-disk format is a plain LE-long bitset (bit
// set = live), so a Vec<bool> is the faithful representation here.

use std::any::Any;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::codec_util::{self, ID_LENGTH};
use crate::field_infos::{DocValuesType, FieldInfo, IndexOptions};
use crate::input::ByteSliceInput;
use crate::postings::IntBlockTermState;
use crate::segment_writer::to_base36;
use crate::{
    compound, doc_values, field_infos, norms, points, positions, postings, segment_info,
    segment_infos, terms,
};

pub type BoxErr = Box<dyn std::error::Error + Send + Sync>;

pub struct FieldSearchData {
    /// sorted term -> state
    pub terms: BTreeMap<Vec<u8>, IntBlockTermState>,
    /// per-doc norm (dense by local docID; 1 where absent/omitted)
    pub norms: Vec<i64>,
    pub doc_count: u64,
    pub sum_total_term_freq: u64,
    pub sum_doc_freq: u64,
}

/// Where a field's postings are, as a PostingsResolver finds them for a
/// per-field postings format other than Lucene104.
#[derive(Debug, Clone)]
pub enum ResolvedPostings {
    /// in the Lucene104 files of this suffix (a format wrapping Lucene104)
    Lucene104(String),
    /// nowhere on disk: the format's reader derives the terms from other
    /// data of the segment, as this function does
    Derived(TermsDeriver),
    /// in the files of this suffix, written by a postings format the codec
    /// layer above reads
    Codec(String, &'static dyn PostingsCodec),
}

/// The terms of a field as a postings format's reader gives them: every
/// term's state in term order, and the field's Terms statistics.
#[derive(Debug, Clone, Default)]
pub struct CodecTerms {
    pub terms: Vec<(Vec<u8>, IntBlockTermState)>,
    pub doc_count: u64,
    pub sum_total_term_freq: u64,
    pub sum_doc_freq: u64,
}

/// The reader of a postings format of another codec (its FieldsProducer):
/// the terms of a field from the format's files under `suffix`, and the
/// postings and positions of a term from its .doc and .pos files (which
/// the segment reader loads once and checks with `check_doc_file` and
/// `check_pos_file`).
pub trait PostingsCodec: Sync + std::fmt::Debug {
    fn read_field(&self, seg: &SegmentHandle, suffix: &str, info: &FieldInfo) -> Result<Option<CodecTerms>, BoxErr>;
    fn check_doc_file(&self, doc: &[u8], seg_id: &[u8; ID_LENGTH], suffix: &str) -> Result<(), BoxErr>;
    fn check_pos_file(&self, pos: &[u8], seg_id: &[u8; ID_LENGTH], suffix: &str) -> Result<(), BoxErr>;
    /// (doc, freq) of every document of the term, in doc order
    fn postings(&self, doc: &[u8], info: &FieldInfo, state: &IntBlockTermState) -> Result<Vec<(i32, i32)>, BoxErr>;
    /// the positions of the term in each document of `plist`
    fn positions(
        &self,
        pos: &[u8],
        info: &FieldInfo,
        state: &IntBlockTermState,
        plist: &[(i32, i32)],
    ) -> Result<Vec<Vec<i32>>, BoxErr>;
    /// checks the format's .pay file, which a field with offsets or
    /// payloads needs (a format without one refuses such fields)
    fn check_pay_file(&self, _pay: &[u8], _seg_id: &[u8; ID_LENGTH], _suffix: &str) -> Result<(), BoxErr> {
        Err("this postings format has no .pay file".into())
    }
    /// the positions of the term in each document of `plist` with their
    /// payloads and offsets (`pay`: the .pay file, loaded for a field with
    /// either); a format without them has positions only
    fn term_positions(
        &self,
        pos: &[u8],
        _pay: Option<&[u8]>,
        info: &FieldInfo,
        state: &IntBlockTermState,
        plist: &[(i32, i32)],
    ) -> Result<positions::TermPositions, BoxErr> {
        let positions = self.positions(pos, info, state, plist)?;
        let none = vec![Vec::new(); positions.len()];
        Ok(positions::TermPositions { positions, payloads: none.iter().map(|_| Vec::new()).collect(), offsets: none })
    }
}

/// Where the postings of a field with terms on disk are.
enum PostingsSource {
    Lucene104(String),
    Codec(String, &'static dyn PostingsCodec),
}

/// The terms of a field whose postings format derives them (its
/// FieldsProducer reads other data of the segment): every term with the
/// documents it matches, in term order, and the Terms statistics the
/// format reports.
#[derive(Debug, Clone, Default)]
pub struct DerivedTerms {
    pub terms: Vec<(Vec<u8>, Vec<i32>)>,
    pub doc_count: u64,
    pub sum_total_term_freq: u64,
    pub sum_doc_freq: u64,
}

/// Derives a field's terms (see ResolvedPostings::Derived).
pub type TermsDeriver = fn(&SegmentHandle, &FieldInfo) -> Result<DerivedTerms, BoxErr>;

/// Resolves where the postings of a field whose per-field postings format
/// is not Lucene104 (a format of another codec) are; None when the format
/// is unknown to the resolver.
pub type PostingsResolver = fn(&SegmentHandle, &FieldInfo) -> Result<Option<ResolvedPostings>, BoxErr>;

/// Reads the raw vectors of a field written by a vectors format the codec
/// layer above knows (PerFieldKnnVectorsFormat.FieldsReader dispatching to
/// the field's format); None for a format it does not know.
pub type KnnResolver = fn(&SegmentHandle, &FieldInfo) -> Result<Option<crate::vectors::FlatVectors>, BoxErr>;
/// The centroid a field's vectors reader exposes to a merge
/// (Lucene104ScalarQuantizedVectorsWriter.getCentroid): Some only when the
/// field's format reads through a Lucene104ScalarQuantizedVectorsReader and
/// the segment holds a vector of it.
pub type CentroidResolver = fn(&SegmentHandle, &FieldInfo) -> Result<Option<Vec<f32>>, BoxErr>;
/// The HNSW graph a field's vectors reader hands a merge
/// (HnswGraphProvider.getGraph): None when the field's format is not an
/// HNSW one or the segment holds no graph of it.
pub type GraphResolver = fn(&SegmentHandle, &FieldInfo) -> Result<Option<crate::hnsw::ReadHnswGraph>, BoxErr>;

/// A field's doc values as read by a doc-values format other than Lucene90,
/// one entry per document of the segment.
pub enum ResolvedDocValues {
    /// NUMERIC or SORTED_NUMERIC: each doc's values (empty: no value)
    Numeric(Vec<Vec<i64>>),
    /// SORTED or SORTED_SET: each doc's sorted, unique ordinals, and the
    /// terms by ordinal
    Ordinals(Vec<Vec<u64>>, Vec<Vec<u8>>),
    /// BINARY: each doc's value
    Binary(Vec<Option<Vec<u8>>>),
}

/// Reads the doc values of a field written by a doc-values format the codec
/// layer above knows (PerFieldDocValuesFormat.FieldsReader dispatching to
/// the field's format by name); None for a format it does not know.
pub type DocValuesResolver = fn(&SegmentHandle, &FieldInfo) -> Result<Option<ResolvedDocValues>, BoxErr>;

static DV_RESOLVER: std::sync::OnceLock<DocValuesResolver> = std::sync::OnceLock::new();

/// The DocValuesFormat SPI: the codec layer above registers, once per
/// process, how the doc-values formats it writes beside Lucene90 are read
/// (as Lucene finds formats on the class path by name); every segment
/// opened afterwards reads its fields of those formats through it. A second
/// registration keeps the first.
pub fn register_dv_resolver(resolver: DocValuesResolver) {
    let _ = DV_RESOLVER.set(resolver);
}

/// What the merge of a doc-values format the codec layer above knows reads
/// from an input segment's producer beside the field's values (a
/// DocValuesConsumer.merge is handed MergeState.docValuesProducers, and a
/// format may merge its producers' state instead of re-adding values): the
/// bytes its writer merges, None when the producer offers nothing of the
/// kind (the field is not of such a format, or its producer stands in for
/// one, such as a filter that matches everything).
pub type DvMergeStateResolver = fn(&SegmentHandle, &FieldInfo) -> Result<Option<Vec<u8>>, BoxErr>;

static DV_MERGE_STATE_RESOLVER: std::sync::OnceLock<DvMergeStateResolver> = std::sync::OnceLock::new();

/// register_dv_resolver's counterpart for the state a merge reads.
pub fn register_dv_merge_state_resolver(resolver: DvMergeStateResolver) {
    let _ = DV_MERGE_STATE_RESOLVER.set(resolver);
}

/// Reads the skipper of a field written by a doc-values format the codec
/// layer above knows (its DocValuesProducer.getSkipper); None for a format
/// it does not know.
pub type SkipperResolver = fn(&SegmentHandle, &FieldInfo) -> Result<Option<doc_values::SkipperEntry>, BoxErr>;

static SKIPPER_RESOLVER: std::sync::OnceLock<SkipperResolver> = std::sync::OnceLock::new();

/// register_dv_resolver's counterpart for doc-values skippers.
pub fn register_skipper_resolver(resolver: SkipperResolver) {
    let _ = SKIPPER_RESOLVER.set(resolver);
}

pub struct SegmentHandle {
    dir: PathBuf,
    /// a segment held in memory (its files by name) rather than in `dir`:
    /// the one-document segment an index-time script reads (DocumentLeafReader)
    memory: Option<std::sync::Arc<BTreeMap<String, Vec<u8>>>>,
    pub seg_name: String,
    pub seg_id: [u8; ID_LENGTH],
    pub max_doc: i32,
    pub is_compound: bool,
    /// SegmentInfo.hasBlocks
    pub has_blocks: bool,
    /// SegmentInfo.getIndexSort (empty: none)
    pub index_sort: Vec<crate::index_sort::SortField>,
    pub del_gen: i64,
    pub fields: Vec<FieldInfo>,
    /// LeafReaderContext.docBase: the segment's first document in the
    /// reader that holds it (0 until a reader places it)
    pub doc_base: i32,
    field_cache: BTreeMap<String, Option<FieldSearchData>>,
    doc_file_cache: BTreeMap<String, Vec<u8>>, // per postings suffix
    /// the postings of fields whose terms are derived, by field: the
    /// documents of each term, by the term state's doc_start_fp
    derived_postings: BTreeMap<String, Vec<Vec<i32>>>,
    pos_file_cache: BTreeMap<String, Vec<u8>>,
    /// the .pay files of the postings formats, by suffix (a segment whose
    /// fields index offsets)
    pay_file_cache: BTreeMap<String, Vec<u8>>,
    postings_resolver: Option<PostingsResolver>,
    knn_resolver: Option<KnnResolver>,
    centroid_resolver: Option<CentroidResolver>,
    graph_resolver: Option<GraphResolver>,
    dv_resolver: Option<DocValuesResolver>,
}

impl SegmentHandle {
    /// Open every segment of the latest commit in `dir`.
    pub fn open_all(dir: &Path) -> Result<Vec<SegmentHandle>, BoxErr> {
        let names: Vec<String> = std::fs::read_dir(dir)?
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect();
        let (segments_file, generation) =
            segment_infos::latest_segments_file(&names).ok_or("no segments_N")?;
        let commit =
            segment_infos::read_commit(&std::fs::read(dir.join(&segments_file))?, generation)?;
        commit
            .segments
            .iter()
            .map(|sci| Self::open(dir, &sci.name, &sci.id, sci.del_gen, sci.field_infos_gen))
            .collect()
    }

    /// Open one segment by name and id (as listed by a commit point or by
    /// a writer's in-memory segment list).
    pub fn open(
        dir: &Path,
        name: &str,
        id: &[u8; ID_LENGTH],
        del_gen: i64,
        field_infos_gen: i64,
    ) -> Result<SegmentHandle, BoxErr> {
        let si_bytes = std::fs::read(dir.join(format!("{name}.si")))?;
        let si = segment_info::read(&si_bytes, id, name)?;
        let (fnm, fnm_suffix) = if field_infos_gen != -1 {
            let g = to_base36(field_infos_gen as u64);
            (std::fs::read(dir.join(format!("{name}_{g}.fnm")))?, g)
        } else {
            (load_virtual(dir, name, ".fnm", si.is_compound_file, id)?, String::new())
        };
        let fields = field_infos::read(&fnm, id, &fnm_suffix)?;
        Ok(Self::opened(dir.to_path_buf(), None, name, id, si, del_gen, fields))
    }

    /// Open a segment whose files (not compound, no deletes, no doc
    /// values updates) are held in memory, by file name.
    pub fn open_in_memory(files: BTreeMap<String, Vec<u8>>, name: &str, id: &[u8; ID_LENGTH]) -> Result<SegmentHandle, BoxErr> {
        let read = |ext: &str| files.get(&format!("{name}{ext}")).cloned().ok_or_else(|| format!("{name}{ext}: not in memory"));
        let si = segment_info::read(&read(".si")?, id, name)?;
        if si.is_compound_file {
            return Err(format!("{name}: a compound segment is not read from memory").into());
        }
        let fields = field_infos::read(&read(".fnm")?, id, "")?;
        Ok(Self::opened(PathBuf::new(), Some(std::sync::Arc::new(files)), name, id, si, -1, fields))
    }

    fn opened(
        dir: PathBuf,
        memory: Option<std::sync::Arc<BTreeMap<String, Vec<u8>>>>,
        name: &str,
        id: &[u8; ID_LENGTH],
        si: segment_info::SegmentInfo,
        del_gen: i64,
        fields: Vec<FieldInfo>,
    ) -> SegmentHandle {
        SegmentHandle {
            dir,
            memory,
            seg_name: name.to_string(),
            seg_id: *id,
            max_doc: si.max_doc,
            is_compound: si.is_compound_file,
            has_blocks: si.has_blocks,
            index_sort: si.index_sort,
            del_gen,
            fields,
            doc_base: 0,
            field_cache: BTreeMap::new(),
            doc_file_cache: BTreeMap::new(),
            derived_postings: BTreeMap::new(),
            pos_file_cache: BTreeMap::new(),
            pay_file_cache: BTreeMap::new(),
            postings_resolver: None,
            knn_resolver: None,
            centroid_resolver: None,
            graph_resolver: None,
            dv_resolver: DV_RESOLVER.get().copied(),
        }
    }

    /// The same segment without the terms and postings read so far: a
    /// handle the caller may read through `&mut self` methods while the
    /// one it was made from is borrowed (the caches are a reading aid,
    /// not state)
    pub fn fresh(&self) -> SegmentHandle {
        SegmentHandle {
            dir: self.dir.clone(),
            memory: self.memory.clone(),
            seg_name: self.seg_name.clone(),
            seg_id: self.seg_id,
            max_doc: self.max_doc,
            is_compound: self.is_compound,
            has_blocks: self.has_blocks,
            index_sort: self.index_sort.clone(),
            del_gen: self.del_gen,
            fields: self.fields.clone(),
            doc_base: self.doc_base,
            field_cache: BTreeMap::new(),
            doc_file_cache: BTreeMap::new(),
            derived_postings: BTreeMap::new(),
            pos_file_cache: BTreeMap::new(),
            pay_file_cache: BTreeMap::new(),
            postings_resolver: self.postings_resolver,
            knn_resolver: self.knn_resolver,
            centroid_resolver: self.centroid_resolver,
            graph_resolver: self.graph_resolver,
            dv_resolver: self.dv_resolver,
        }
    }

    pub fn field(&self, name: &str) -> Option<&FieldInfo> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// Hard deletes: Lucene90LiveDocs bitset, bit set = live.
    pub fn hard_live_docs(&self) -> Result<Option<Vec<bool>>, BoxErr> {
        if self.del_gen == -1 {
            return Ok(None);
        }
        let g = to_base36(self.del_gen as u64);
        let bytes = self.read_file(&format!("{}_{g}.liv", self.seg_name))?;
        codec_util::check_footer(&bytes)?;
        let mut input = ByteSliceInput::new(&bytes);
        codec_util::check_index_header(&mut input, "Lucene90LiveDocs", 0, 0, Some(&self.seg_id), &g)?;
        let words = (self.max_doc as usize).div_ceil(64);
        let mut live = vec![false; self.max_doc as usize];
        for w in 0..words {
            let word = input.read_le_i64()? as u64;
            for bit in 0..64 {
                let doc = w * 64 + bit;
                if doc < live.len() {
                    live[doc] = word >> bit & 1 == 1;
                }
            }
        }
        Ok(Some(live))
    }

    /// Docs carrying a value in a NUMERIC doc-values field (generation-aware).
    pub fn numeric_dv_docs(&self, name: &str) -> Result<Option<Vec<i32>>, BoxErr> {
        let Some(info) = self.field(name) else {
            return Ok(None);
        };
        if info.doc_values != DocValuesType::Numeric {
            return Err(format!("field {name} is not NUMERIC doc values").into());
        }
        if let Some(resolved) = self.resolved_dv(name)? {
            let ResolvedDocValues::Numeric(per_doc) = resolved else {
                return Err(format!("field {name} is not NUMERIC doc values").into());
            };
            return Ok(Some(docs_with_values(&per_doc)));
        }
        let fmt = info.attributes.get("PerFieldDocValuesFormat.format").ok_or("no dv format")?;
        let sfx = info.attributes.get("PerFieldDocValuesFormat.suffix").ok_or("no dv suffix")?;
        if fmt != "Lucene90" {
            return Err(format!("dv format {fmt} unsupported").into());
        }
        let suffix = format!("{fmt}_{sfx}");
        let (dvm, dvd, header_suffix) = if info.dv_gen == -1 {
            (
                self.load(&format!("_{suffix}.dvm"))?,
                self.load(&format!("_{suffix}.dvd"))?,
                suffix.clone(),
            )
        } else {
            let g = to_base36(info.dv_gen as u64);
            (
                self.read_file(&format!("{}_{g}_{suffix}.dvm", self.seg_name))?,
                self.read_file(&format!("{}_{g}_{suffix}.dvd", self.seg_name))?,
                format!("{g}_{suffix}"),
            )
        };
        let entries = doc_values::read_meta(&dvm, &self.seg_id, &header_suffix, &self.fields)?;
        doc_values::check_data_file(&dvd, &self.seg_id, &header_suffix)?;
        let Some(doc_values::DvEntry::Numeric(e)) = entries.get(&info.number) else {
            return Err(format!("no numeric dv entry for {name}").into());
        };
        let docs = doc_values::docs_with_field(
            &dvd,
            e.docs_with_field_offset,
            e.docs_with_field_length,
            e.dense_rank_power,
            e.num_values,
        )?;
        Ok(Some(docs.unwrap_or_else(|| (0..self.max_doc).collect())))
    }

    /// FieldExistsQuery's iterator: the docs with norms when the field
    /// indexes norms, else with a vector when it indexes vectors, else with
    /// a doc value; None when the segment does not have the field.
    pub fn field_exists_docs(&self, name: &str) -> Result<Option<Vec<i32>>, BoxErr> {
        let Some(info) = self.field(name) else {
            return Ok(None);
        };
        if info.index_options != IndexOptions::None && !info.omit_norms {
            let nvm = self.load(".nvm")?;
            let nvd = self.load(".nvd")?;
            norms::check_data_file(&nvd, &self.seg_id)?;
            let entries = norms::read_meta(&nvm, &self.seg_id)?;
            return Ok(Some(match entries.get(&info.number) {
                Some(e) => norms::read_norms(&nvd, e, self.max_doc)?.into_iter().map(|(d, _)| d).collect(),
                None => Vec::new(),
            }));
        }
        if info.vector_dimension != 0 {
            // the field indexes vectors: the docs of its vector values
            return Ok(Some(self.knn_vectors(info)?.docs));
        }
        if info.doc_values == DocValuesType::None {
            return Err(format!(
                "FieldExistsQuery requires that the field indexes norms or doc values, but field '{name}' doesn't"
            )
            .into());
        }
        if let Some(resolved) = self.resolved_dv(name)? {
            return Ok(Some(match &resolved {
                ResolvedDocValues::Numeric(per_doc) => docs_with_values(per_doc),
                ResolvedDocValues::Ordinals(per_doc, _) => docs_with_values(per_doc),
                ResolvedDocValues::Binary(per_doc) => {
                    per_doc.iter().enumerate().filter(|(_, v)| v.is_some()).map(|(d, _)| d as i32).collect()
                }
            }));
        }
        let Some((entry, dvd)) = self.dv_entry(name)? else {
            return Ok(Some(Vec::new()));
        };
        let docs = |off: i64, len: i64, drp: i8, card: u64| doc_values::docs_with_field(&dvd, off, len, drp, card);
        let found = match &entry {
            doc_values::DvEntry::Numeric(e) => {
                docs(e.docs_with_field_offset, e.docs_with_field_length, e.dense_rank_power, e.num_values)?
            }
            doc_values::DvEntry::Binary(e) => docs(
                e.docs_with_field_offset,
                e.docs_with_field_length,
                e.dense_rank_power,
                e.num_docs_with_field as u64,
            )?,
            doc_values::DvEntry::Sorted(se) => docs(
                se.ords.docs_with_field_offset,
                se.ords.docs_with_field_length,
                se.ords.dense_rank_power,
                se.ords.num_values,
            )?,
            doc_values::DvEntry::SortedSet(ss) => match (&ss.single, &ss.multi) {
                (Some(se), _) => docs(
                    se.ords.docs_with_field_offset,
                    se.ords.docs_with_field_length,
                    se.ords.dense_rank_power,
                    se.ords.num_values,
                )?,
                (None, Some((sn, _))) => docs(
                    sn.numeric.docs_with_field_offset,
                    sn.numeric.docs_with_field_length,
                    sn.numeric.dense_rank_power,
                    sn.num_docs_with_field as u64,
                )?,
                _ => return Err("malformed sorted set entry".into()),
            },
            doc_values::DvEntry::SortedNumeric(sn) => docs(
                sn.numeric.docs_with_field_offset,
                sn.numeric.docs_with_field_length,
                sn.numeric.dense_rank_power,
                sn.num_docs_with_field as u64,
            )?,
        };
        Ok(Some(found.unwrap_or_else(|| (0..self.max_doc).collect())))
    }

    /// Resolve the Lucene104 postings suffix of a field; None when its
    /// format keeps no terms on disk.
    fn postings_source(&self, info: &FieldInfo) -> Result<Option<PostingsSource>, BoxErr> {
        let fmt = info
            .attributes
            .get("PerFieldPostingsFormat.format")
            .ok_or_else(|| format!("field {} has no postings format", info.name))?;
        let sfx = info.attributes.get("PerFieldPostingsFormat.suffix").ok_or("missing suffix")?;
        match fmt.as_str() {
            // CompletionPostingsFormat delegates the postings to Lucene104
            // under its own segment suffix
            "Lucene104" | "Completion104" => Ok(Some(PostingsSource::Lucene104(format!("{fmt}_{sfx}")))),
            other => match self.postings_resolver.map(|r| r(self, info)).transpose()?.flatten() {
                Some(ResolvedPostings::Lucene104(suffix)) => Ok(Some(PostingsSource::Lucene104(suffix))),
                Some(ResolvedPostings::Codec(suffix, codec)) => Ok(Some(PostingsSource::Codec(suffix, codec))),
                Some(ResolvedPostings::Derived(_)) => Ok(None),
                None => Err(format!("postings format {other} not supported by the search reader").into()),
            },
        }
    }

    /// The deriver of a field whose postings format derives its terms.
    fn terms_deriver(&self, info: &FieldInfo) -> Result<Option<TermsDeriver>, BoxErr> {
        let fmt = info.attributes.get("PerFieldPostingsFormat.format").map(String::as_str);
        if fmt.is_none() || fmt == Some("Lucene104") || fmt == Some("Completion104") {
            return Ok(None);
        }
        Ok(match self.postings_resolver.map(|r| r(self, info)).transpose()?.flatten() {
            Some(ResolvedPostings::Derived(deriver)) => Some(deriver),
            _ => None,
        })
    }

    /// A field's terms as another codec's postings format reads them, with
    /// the field's norms.
    fn load_codec_field(
        &mut self,
        info: &FieldInfo,
        suffix: &str,
        codec: &'static dyn PostingsCodec,
    ) -> Result<Option<FieldSearchData>, BoxErr> {
        let Some(read) = codec.read_field(self, suffix, info)? else {
            return Ok(None);
        };
        Ok(Some(FieldSearchData {
            terms: read.terms.into_iter().collect(),
            norms: self.norms_by_doc(info)?,
            doc_count: read.doc_count,
            sum_total_term_freq: read.sum_total_term_freq,
            sum_doc_freq: read.sum_doc_freq,
        }))
    }

    /// A field's norm per document (1 where it has none).
    fn norms_by_doc(&self, info: &FieldInfo) -> Result<Vec<i64>, BoxErr> {
        let mut norm_by_doc = vec![1i64; self.max_doc as usize];
        if !info.omit_norms {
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
        Ok(norm_by_doc)
    }

    /// A field's derived terms as the searcher reads terms: a term state
    /// per term (doc_start_fp: the term's index into derived_postings).
    fn load_derived_field(&mut self, info: &FieldInfo, deriver: TermsDeriver) -> Result<Option<FieldSearchData>, BoxErr> {
        let derived = deriver(self, info)?;
        let mut terms = BTreeMap::new();
        let mut postings = Vec::with_capacity(derived.terms.len());
        for (term, docs) in derived.terms {
            let state = IntBlockTermState {
                doc_freq: docs.len() as i32,
                total_term_freq: docs.len() as i64,
                doc_start_fp: postings.len() as i64,
                pos_start_fp: 0,
                pay_start_fp: 0,
                singleton_doc_id: -1,
                last_pos_block_offset: -1,
                skip_offset: -1,
            };
            postings.push(docs);
            terms.insert(term, state);
        }
        self.derived_postings.insert(info.name.clone(), postings);
        Ok(Some(FieldSearchData {
            terms,
            norms: vec![1; self.max_doc as usize],
            doc_count: derived.doc_count,
            sum_total_term_freq: derived.sum_total_term_freq,
            sum_doc_freq: derived.sum_doc_freq,
        }))
    }

    /// Where the postings of a field whose term states were read are.
    fn terms_source(&self, info: &FieldInfo) -> Result<PostingsSource, BoxErr> {
        self.postings_source(info)?.ok_or_else(|| format!("field {} keeps no postings", info.name).into())
    }

    pub fn set_postings_resolver(&mut self, resolver: PostingsResolver) {
        self.postings_resolver = Some(resolver);
    }

    pub fn set_knn_resolver(&mut self, resolver: KnnResolver) {
        self.knn_resolver = Some(resolver);
    }

    pub fn set_centroid_resolver(&mut self, resolver: CentroidResolver) {
        self.centroid_resolver = Some(resolver);
    }

    pub fn set_graph_resolver(&mut self, resolver: GraphResolver) {
        self.graph_resolver = Some(resolver);
    }

    pub fn set_dv_resolver(&mut self, resolver: DocValuesResolver) {
        self.dv_resolver = Some(resolver);
    }

    /// The doc values of a field whose per-field format is not Lucene90,
    /// through the resolver; None for a Lucene90 field or a field without
    /// doc values, an error for a format nobody reads.
    fn resolved_dv(&self, name: &str) -> Result<Option<ResolvedDocValues>, BoxErr> {
        let Some(info) = self.field(name) else {
            return Ok(None);
        };
        if info.doc_values == DocValuesType::None {
            return Ok(None);
        }
        let fmt = info.attributes.get("PerFieldDocValuesFormat.format").ok_or("no dv format")?;
        if fmt == "Lucene90" {
            return Ok(None);
        }
        match self.dv_resolver.map(|r| r(self, info)).transpose()?.flatten() {
            Some(values) => Ok(Some(values)),
            None => Err(format!("dv format {fmt} unsupported").into()),
        }
    }

    /// The state a merge of `info`'s doc values reads from this segment's
    /// producer (see DvMergeStateResolver); None without a resolver.
    pub fn dv_merge_state(&self, info: &FieldInfo) -> Result<Option<Vec<u8>>, BoxErr> {
        match DV_MERGE_STATE_RESOLVER.get() {
            Some(resolver) => resolver(self, info),
            None => Ok(None),
        }
    }

    /// The centroid this segment's reader exposes for a vector field (see
    /// CentroidResolver); None without a resolver.
    pub fn merge_centroid(&self, info: &FieldInfo) -> Result<Option<Vec<f32>>, BoxErr> {
        Ok(self.centroid_resolver.map(|r| r(self, info)).transpose()?.flatten())
    }

    /// The HNSW graph of a vector field (see GraphResolver); None without
    /// a resolver.
    pub fn knn_graph(&self, info: &FieldInfo) -> Result<Option<crate::hnsw::ReadHnswGraph>, BoxErr> {
        Ok(self.graph_resolver.map(|r| r(self, info)).transpose()?.flatten())
    }

    /// The raw vectors of a field that indexes vectors, read by its format.
    pub fn knn_vectors(&self, info: &FieldInfo) -> Result<crate::vectors::FlatVectors, BoxErr> {
        match self.knn_resolver.map(|r| r(self, info)).transpose()?.flatten() {
            Some(vectors) => Ok(vectors),
            None => {
                let format = info.attributes.get(crate::vectors::PER_FIELD_FORMAT_KEY).map_or("", String::as_str);
                Err(format!("vectors format {format} of field {} not supported by the search reader", info.name).into())
            }
        }
    }

    /// Terms + stats + norms of one field; None when this segment has no
    /// indexed data for the field.
    pub fn field_data(&mut self, name: &str) -> Result<Option<&FieldSearchData>, BoxErr> {
        if !self.field_cache.contains_key(name) {
            let data = self.load_field(name)?;
            self.field_cache.insert(name.to_string(), data);
        }
        Ok(self.field_cache[name].as_ref())
    }

    fn load_field(&mut self, name: &str) -> Result<Option<FieldSearchData>, BoxErr> {
        let Some(info) = self.field(name).cloned() else {
            return Ok(None);
        };
        if info.index_options == IndexOptions::None {
            return Ok(None);
        }
        // PerFieldPostingsFormat.FieldsReader skips an indexed field without
        // a format attribute: it had no terms when the segment was written
        // (e.g. only empty strings), so it has no postings here
        if !info.attributes.contains_key("PerFieldPostingsFormat.format") {
            return Ok(None);
        }
        let suffix = match self.postings_source(&info)? {
            Some(PostingsSource::Lucene104(suffix)) => suffix,
            Some(PostingsSource::Codec(suffix, codec)) => return self.load_codec_field(&info, &suffix, codec),
            None => {
                return match self.terms_deriver(&info)? {
                    Some(deriver) => self.load_derived_field(&info, deriver),
                    None => Ok(None),
                };
            }
        };
        let tmd = self.load(&format!("_{suffix}.tmd"))?;
        let tim = self.load(&format!("_{suffix}.tim"))?;
        let tip = self.load(&format!("_{suffix}.tip"))?;
        let fields = self.fields.clone();
        let lookup = |num: i32| fields.iter().find(|f| f.number == num).map(|f| f.index_options);
        let metas = terms::read_terms_meta(&tmd, &self.seg_id, &suffix, &lookup)?;
        let Some(meta) = metas.iter().find(|m| m.field_number == info.number) else {
            return Ok(None);
        };
        let root_fp = terms::trie_root_block_fp(&tip, meta)?;
        let mut entries = Vec::new();
        terms::enumerate_terms(&tim, root_fp, &info, &mut entries)?;
        let terms_map: BTreeMap<Vec<u8>, IntBlockTermState> =
            entries.into_iter().map(|e| (e.term, e.state)).collect();
        Ok(Some(FieldSearchData {
            terms: terms_map,
            norms: self.norms_by_doc(&info)?,
            doc_count: meta.doc_count as u64,
            sum_total_term_freq: meta.sum_total_term_freq as u64,
            sum_doc_freq: meta.sum_doc_freq as u64,
        }))
    }

    /// Postings (doc, freq) for one term state of a field.
    pub fn postings(&mut self, name: &str, state: &IntBlockTermState) -> Result<Vec<(i32, i32)>, BoxErr> {
        if let Some(postings) = self.derived_postings.get(name) {
            let docs = postings.get(state.doc_start_fp as usize).ok_or("no such derived term")?;
            return Ok(docs.iter().map(|&d| (d, 1)).collect());
        }
        let info = self.field(name).ok_or("unknown field")?.clone();
        let (suffix, codec) = match self.terms_source(&info)? {
            PostingsSource::Lucene104(suffix) => (suffix, None),
            PostingsSource::Codec(suffix, codec) => (suffix, Some(codec)),
        };
        if !self.doc_file_cache.contains_key(&suffix) {
            let doc = self.load(&format!("_{suffix}.doc"))?;
            match codec {
                Some(c) => c.check_doc_file(&doc, &self.seg_id, &suffix)?,
                None => {
                    postings::check_doc_file(&doc, &self.seg_id, &suffix)?;
                }
            }
            self.doc_file_cache.insert(suffix.clone(), doc);
        }
        match codec {
            Some(c) => c.postings(&self.doc_file_cache[&suffix], &info, state),
            None => Ok(postings::read_postings(&self.doc_file_cache[&suffix], &info, state)?),
        }
    }

    /// Positions aligned with `plist` for a positional field.
    pub fn positions(
        &mut self,
        name: &str,
        state: &IntBlockTermState,
        plist: &[(i32, i32)],
    ) -> Result<Vec<Vec<i32>>, BoxErr> {
        Ok(self.positions_offsets(name, state, plist)?.0)
    }

    /// The positions of each posting of a term and, for a field indexing
    /// offsets, their (start, end) offsets (empty lists otherwise).
    #[allow(clippy::type_complexity)]
    pub fn positions_offsets(
        &mut self,
        name: &str,
        state: &IntBlockTermState,
        plist: &[(i32, i32)],
    ) -> Result<(Vec<Vec<i32>>, Vec<Vec<(i32, i32)>>), BoxErr> {
        let p = self.term_positions(name, state, plist)?;
        Ok((p.positions, p.offsets))
    }

    /// The positions of each posting of a term with their payloads and
    /// offsets (empty lists for a field without them).
    pub fn term_positions(
        &mut self,
        name: &str,
        state: &IntBlockTermState,
        plist: &[(i32, i32)],
    ) -> Result<positions::TermPositions, BoxErr> {
        let info = self.field(name).ok_or("unknown field")?.clone();
        let (suffix, codec) = match self.terms_source(&info)? {
            PostingsSource::Lucene104(suffix) => (suffix, None),
            PostingsSource::Codec(suffix, codec) => (suffix, Some(codec)),
        };
        if !self.pos_file_cache.contains_key(&suffix) {
            let pos = self.load(&format!("_{suffix}.pos"))?;
            match codec {
                Some(c) => c.check_pos_file(&pos, &self.seg_id, &suffix)?,
                None => {
                    positions::check_pos_file(&pos, &self.seg_id, &suffix)?;
                }
            }
            self.pos_file_cache.insert(suffix.clone(), pos);
        }
        let offsets = info.index_options == IndexOptions::DocsAndFreqsAndPositionsAndOffsets;
        match codec {
            Some(c) => {
                if (offsets || info.store_payloads) && !self.pay_file_cache.contains_key(&suffix) {
                    let pay = self.load(&format!("_{suffix}.pay"))?;
                    c.check_pay_file(&pay, &self.seg_id, &suffix)?;
                    self.pay_file_cache.insert(suffix.clone(), pay);
                }
                let pay = self.pay_file_cache.get(&suffix).map(Vec::as_slice);
                c.term_positions(&self.pos_file_cache[&suffix], pay, &info, state, plist)
            }
            None => {
                if (offsets || info.store_payloads) && !self.pay_file_cache.contains_key(&suffix) {
                    let pay = self.load(&format!("_{suffix}.pay"))?;
                    positions::check_pay_file(&pay, &self.seg_id, &suffix)?;
                    self.pay_file_cache.insert(suffix.clone(), pay);
                }
                let pay = self.pay_file_cache.get(&suffix).map(Vec::as_slice);
                Ok(positions::read_positions_full(&self.pos_file_cache[&suffix], pay, &info, state, plist)?)
            }
        }
    }

    /// The norms of a field for the docs that have one (NormsProducer);
    /// None when the field has no norms in this segment.
    pub fn norms(&self, name: &str) -> Result<Option<Vec<(i32, i64)>>, BoxErr> {
        let Some(info) = self.field(name) else {
            return Ok(None);
        };
        if info.index_options == IndexOptions::None || info.omit_norms {
            return Ok(None);
        }
        let nvm = self.load(".nvm")?;
        let nvd = self.load(".nvd")?;
        norms::check_data_file(&nvd, &self.seg_id)?;
        let entries = norms::read_meta(&nvm, &self.seg_id)?;
        Ok(Some(match entries.get(&info.number) {
            Some(e) => norms::read_norms(&nvd, e, self.max_doc)?,
            None => Vec::new(),
        }))
    }

    /// Every term of a field with its postings: (doc, freq, positions) in
    /// doc order, positions only for a positional field. None when the
    /// segment holds no postings for the field (the field is not among the
    /// postings format's fields).
    #[allow(clippy::type_complexity)]
    pub fn all_postings(&mut self, name: &str) -> Result<Option<Vec<(Vec<u8>, Vec<(i32, i32, Vec<i32>, Vec<(i32, i32)>)>)>>, BoxErr> {
        Ok(self.all_postings_full(name)?.map(|terms| {
            terms
                .into_iter()
                .map(|(t, ps)| (t, ps.into_iter().map(|p| (p.doc, p.freq, p.positions, p.offsets)).collect()))
                .collect()
        }))
    }

    /// Every term of a field with its postings as a merge reads them:
    /// positions, payloads and offsets, norms left at 1.
    #[allow(clippy::type_complexity)]
    pub fn all_postings_full(&mut self, name: &str) -> Result<Option<Vec<(Vec<u8>, Vec<crate::postings_writer::Posting>)>>, BoxErr> {
        let Some(info) = self.field(name).cloned() else {
            return Ok(None);
        };
        // terms a format derives are not on disk: a merge writes none
        if self.terms_deriver(&info)?.is_some() {
            return Ok(None);
        }
        let states: Vec<(Vec<u8>, IntBlockTermState)> = match self.field_data(name)? {
            Some(data) => data.terms.iter().map(|(t, s)| (t.clone(), s.clone())).collect(),
            None => return Ok(None),
        };
        let positional = matches!(
            info.index_options,
            IndexOptions::DocsAndFreqsAndPositions | IndexOptions::DocsAndFreqsAndPositionsAndOffsets
        );
        let mut out = Vec::with_capacity(states.len());
        for (term, state) in states {
            let plist = self.postings(name, &state)?;
            let tp = if positional {
                self.term_positions(name, &state, &plist)?
            } else {
                positions::TermPositions {
                    positions: vec![Vec::new(); plist.len()],
                    payloads: vec![Vec::new(); plist.len()],
                    offsets: vec![Vec::new(); plist.len()],
                }
            };
            let entries = plist
                .into_iter()
                .zip(tp.positions)
                .zip(tp.payloads)
                .zip(tp.offsets)
                .map(|((((doc, freq), positions), payloads), offsets)| crate::postings_writer::Posting {
                    doc,
                    freq,
                    positions,
                    offsets,
                    norm: 1,
                    payloads,
                })
                .collect();
            out.push((term, entries));
        }
        Ok(Some(out))
    }

    /// The stored fields as a merge reads them: raw chunks and serialized
    /// documents.
    pub fn stored_merge_view(&self) -> Result<crate::stored_fields::MergeView, BoxErr> {
        let fdm = self.load(".fdm")?;
        let chunk_size = crate::stored_fields::read_meta(&fdm, &self.seg_id)?;
        let fdx = self.load(".fdx")?;
        crate::stored_fields::check_index_file(&fdx, &self.seg_id)?;
        let fdt = self.load(".fdt")?;
        Ok(crate::stored_fields::read_merge_view(&fdt, &self.seg_id, chunk_size, self.max_doc)?)
    }

    /// The term vectors of every document (the .tvd, .tvx, .tvm files);
    /// None when no field of the segment stores term vectors.
    pub fn term_vectors_view(&self) -> Result<Option<crate::term_vectors::TvView>, BoxErr> {
        if !self.fields.iter().any(|f| f.store_term_vector) {
            return Ok(None);
        }
        let tvd = self.load(".tvd")?;
        let tvx = self.load(".tvx")?;
        let tvm = self.load(".tvm")?;
        Ok(Some(crate::term_vectors::read_term_vectors(&tvd, &tvx, &tvm, &self.seg_id, self.max_doc)?))
    }

    /// All (packed value, local doc) points of a field; None if absent.
    pub fn points(&self, name: &str) -> Result<Option<Vec<(Vec<u8>, i32)>>, BoxErr> {
        let Some(info) = self.field(name) else {
            return Ok(None);
        };
        if info.point_data_dims == 0 {
            return Ok(None);
        }
        let kdm = self.load(".kdm")?;
        let kdi = self.load(".kdi")?;
        let kdd = self.load(".kdd")?;
        points::check_data_file(&kdd, &self.seg_id, "")?;
        for meta in points::read_meta(&kdm, &kdi, &self.seg_id, "")? {
            if meta.field_number == info.number {
                let pts = points::read_all_points(&kdd, &meta)?;
                return Ok(Some(pts.into_iter().map(|p| (p.value, p.doc)).collect()));
            }
        }
        Ok(None)
    }

    /// PointValues.getMinPackedValue / getMaxPackedValue of this segment's
    /// points of a field (the BKD tree's metadata, deleted documents
    /// included); None if the segment has no points for it.
    pub fn point_bounds(&self, name: &str) -> Result<Option<(Vec<u8>, Vec<u8>)>, BoxErr> {
        Ok(self.point_meta(name)?.map(|meta| (meta.min_packed, meta.max_packed)))
    }

    /// The BKD metadata of this segment's points of a field (None if the
    /// segment has none).
    pub fn point_meta(&self, name: &str) -> Result<Option<points::PointsFieldMeta>, BoxErr> {
        let Some(info) = self.field(name) else {
            return Ok(None);
        };
        if info.point_data_dims == 0 {
            return Ok(None);
        }
        let kdm = self.load(".kdm")?;
        let kdi = self.load(".kdi")?;
        for meta in points::read_meta(&kdm, &kdi, &self.seg_id, "")? {
            if meta.field_number == info.number {
                return Ok(Some(meta));
            }
        }
        Ok(None)
    }

    /// CodecReader.getDocValuesSkipper: the skipper of a field with a
    /// skip index (None for a field this segment lacks, or one without a
    /// skip index).
    pub fn dv_skipper(&self, name: &str) -> Result<Option<doc_values::SkipperEntry>, BoxErr> {
        let Some(info) = self.field(name) else {
            return Ok(None);
        };
        if info.doc_values == DocValuesType::None || info.doc_values_skip_index == 0 {
            return Ok(None);
        }
        let fmt = info.attributes.get("PerFieldDocValuesFormat.format").ok_or("no dv format")?;
        if fmt != "Lucene90" {
            return match SKIPPER_RESOLVER.get().map(|r| r(self, info)).transpose()?.flatten() {
                Some(entry) => Ok(Some(entry)),
                None => Err(format!("dv format {fmt} unsupported").into()),
            };
        }
        let (dvm, header_suffix) = self.dv_file(info, "dvm")?;
        let (_, mut skippers) = doc_values::read_meta_and_skippers(&dvm, &self.seg_id, &header_suffix, &self.fields)?;
        Ok(skippers.remove(&info.number))
    }

    /// A Lucene90 doc-values file of a field (generation-aware) and the
    /// suffix its header carries.
    fn dv_file(&self, info: &FieldInfo, ext: &str) -> Result<(Vec<u8>, String), BoxErr> {
        let fmt = info.attributes.get("PerFieldDocValuesFormat.format").ok_or("no dv format")?;
        let sfx = info.attributes.get("PerFieldDocValuesFormat.suffix").ok_or("no dv suffix")?;
        let suffix = format!("{fmt}_{sfx}");
        if info.dv_gen == -1 {
            return Ok((self.load(&format!("_{suffix}.{ext}"))?, suffix));
        }
        let g = to_base36(info.dv_gen as u64);
        let file = format!("{}_{g}_{suffix}.{ext}", self.seg_name);
        let bytes = self.read_file(&file)?;
        crate::input::observe::loaded(&file, &bytes);
        Ok((bytes, format!("{g}_{suffix}")))
    }

    /// Load the doc-values entry of a field (generation-aware). Returns the
    /// entry and the .dvd bytes it points into; None if the field has no dv.
    fn dv_entry(&self, name: &str) -> Result<Option<(doc_values::DvEntry, Vec<u8>)>, BoxErr> {
        let Some(info) = self.field(name) else {
            return Ok(None);
        };
        if info.doc_values == DocValuesType::None {
            return Ok(None);
        }
        let fmt = info.attributes.get("PerFieldDocValuesFormat.format").ok_or("no dv format")?;
        if fmt != "Lucene90" {
            return Err(format!("dv format {fmt} unsupported").into());
        }
        let (dvm, header_suffix) = self.dv_file(info, "dvm")?;
        let (dvd, _) = self.dv_file(info, "dvd")?;
        let mut entries = doc_values::read_meta(&dvm, &self.seg_id, &header_suffix, &self.fields)?;
        doc_values::check_data_file(&dvd, &self.seg_id, &header_suffix)?;
        Ok(entries.remove(&info.number).map(|e| (e, dvd)))
    }

    /// Whether a field's numeric doc values hold at most one value a
    /// document (DocValues.unwrapSingleton finds a NumericDocValues):
    /// NUMERIC, or SORTED_NUMERIC without addresses. None when the
    /// segment has no numeric doc values of the field, or keeps them in a
    /// format other than Lucene90.
    pub fn numeric_dv_singleton(&self, name: &str) -> Result<Option<bool>, BoxErr> {
        let Some(info) = self.field(name) else { return Ok(None) };
        if info.attributes.get("PerFieldDocValuesFormat.format").map(String::as_str) != Some("Lucene90") {
            return Ok(None);
        }
        Ok(match self.dv_entry(name)? {
            Some((doc_values::DvEntry::Numeric(_), _)) => Some(true),
            Some((doc_values::DvEntry::SortedNumeric(sn), _)) => Some(sn.addresses.is_none()),
            _ => None,
        })
    }

    /// Numeric doc values per doc (NUMERIC or SORTED_NUMERIC), dense by docID.
    pub fn numeric_dv_by_doc(&self, name: &str) -> Result<Option<Vec<Vec<i64>>>, BoxErr> {
        if let Some(resolved) = self.resolved_dv(name)? {
            return match resolved {
                ResolvedDocValues::Numeric(per_doc) => Ok(Some(per_doc)),
                _ => Err(format!("field {name} is not numeric doc values").into()),
            };
        }
        let Some((entry, dvd)) = self.dv_entry(name)? else {
            return Ok(None);
        };
        let max_doc = self.max_doc as usize;
        let mut out = vec![Vec::new(); max_doc];
        match &entry {
            doc_values::DvEntry::Numeric(e) => {
                let docs = doc_values::docs_with_field(
                    &dvd, e.docs_with_field_offset, e.docs_with_field_length, e.dense_rank_power, e.num_values,
                )?
                .unwrap_or_else(|| (0..self.max_doc).collect());
                let mut values = doc_values::NumericValues::new(&dvd, e);
                for (j, d) in docs.iter().enumerate() {
                    out[*d as usize].push(values.get(j as u64)?);
                }
            }
            doc_values::DvEntry::SortedNumeric(sn) => {
                let docs = doc_values::docs_with_field(
                    &dvd,
                    sn.numeric.docs_with_field_offset,
                    sn.numeric.docs_with_field_length,
                    sn.numeric.dense_rank_power,
                    sn.num_docs_with_field as u64,
                )?
                .unwrap_or_else(|| (0..self.max_doc).collect());
                let mut values = doc_values::NumericValues::new(&dvd, &sn.numeric);
                for (j, d) in docs.iter().enumerate() {
                    let (start, end) = match &sn.addresses {
                        Some((off, meta)) => (
                            doc_values::monotonic_get(meta, &dvd[*off as usize..], j as u64)? as u64,
                            doc_values::monotonic_get(meta, &dvd[*off as usize..], j as u64 + 1)? as u64,
                        ),
                        None => (j as u64, j as u64 + 1),
                    };
                    for k in start..end {
                        out[*d as usize].push(values.get(k)?);
                    }
                }
            }
            _ => return Err(format!("field {name} is not numeric doc values").into()),
        }
        Ok(Some(out))
    }

    /// BINARY doc values per doc, dense by docID (None for a doc without a
    /// value): Lucene90DocValuesProducer's binary entry, the values back to
    /// back in the data file, fixed-length when the entry's minimum and
    /// maximum lengths agree, else delimited by the monotonic addresses.
    pub fn binary_dv_by_doc(&self, name: &str) -> Result<Option<Vec<Option<Vec<u8>>>>, BoxErr> {
        if let Some(resolved) = self.resolved_dv(name)? {
            return match resolved {
                ResolvedDocValues::Binary(per_doc) => Ok(Some(per_doc)),
                _ => Err(format!("field {name} is not binary doc values").into()),
            };
        }
        let Some((entry, dvd)) = self.dv_entry(name)? else {
            return Ok(None);
        };
        let doc_values::DvEntry::Binary(e) = &entry else {
            return Err(format!("field {name} is not binary doc values").into());
        };
        let docs = doc_values::docs_with_field(
            &dvd,
            e.docs_with_field_offset,
            e.docs_with_field_length,
            e.dense_rank_power,
            e.num_docs_with_field as u64,
        )?
        .unwrap_or_else(|| (0..self.max_doc).collect());
        let data = dvd
            .get(e.data_offset as usize..(e.data_offset + e.data_length) as usize)
            .ok_or_else(|| format!("binary doc values of {name} past the data file"))?;
        let mut out = vec![None; self.max_doc as usize];
        for (j, d) in docs.iter().enumerate() {
            let (start, end) = match &e.addresses {
                Some((off, meta)) => {
                    let addresses = &dvd[*off as usize..];
                    (
                        doc_values::monotonic_get(meta, addresses, j as u64)? as usize,
                        doc_values::monotonic_get(meta, addresses, j as u64 + 1)? as usize,
                    )
                }
                None => {
                    let len = e.max_length as usize;
                    (j * len, (j + 1) * len)
                }
            };
            let value = data.get(start..end).ok_or_else(|| format!("binary doc value of {name} past its data"))?;
            crate::input::observe::read(value);
            out[*d as usize] = Some(value.to_vec());
        }
        Ok(Some(out))
    }

    /// Keyword-like doc values per doc (SORTED or SORTED_SET): sorted, unique
    /// ordinals per doc plus the ord -> term dictionary.
    pub fn ordinal_dv_by_doc(&self, name: &str) -> Result<Option<(Vec<Vec<u64>>, Vec<Vec<u8>>)>, BoxErr> {
        if let Some(resolved) = self.resolved_dv(name)? {
            return match resolved {
                ResolvedDocValues::Ordinals(per_doc, terms) => Ok(Some((per_doc, terms))),
                _ => Err(format!("field {name} is not sorted doc values").into()),
            };
        }
        let Some((entry, dvd)) = self.dv_entry(name)? else {
            return Ok(None);
        };
        let max_doc = self.max_doc as usize;
        let mut out = vec![Vec::new(); max_doc];
        let sorted_single = |se: &doc_values::SortedEntry, out: &mut Vec<Vec<u64>>| -> Result<Vec<Vec<u8>>, BoxErr> {
            let terms = doc_values::all_terms(&dvd, &se.terms)?;
            let docs = doc_values::docs_with_field(
                &dvd, se.ords.docs_with_field_offset, se.ords.docs_with_field_length,
                se.ords.dense_rank_power, se.ords.num_values,
            )?
            .unwrap_or_else(|| (0..self.max_doc).collect());
            let mut ords = doc_values::NumericValues::new(&dvd, &se.ords);
            for (j, d) in docs.iter().enumerate() {
                out[*d as usize].push(ords.get(j as u64)? as u64);
            }
            Ok(terms)
        };
        let terms = match &entry {
            doc_values::DvEntry::Sorted(se) => sorted_single(se, &mut out)?,
            doc_values::DvEntry::SortedSet(ss) => match (&ss.single, &ss.multi) {
                (Some(se), _) => sorted_single(se, &mut out)?,
                (None, Some((sn, td))) => {
                    let terms = doc_values::all_terms(&dvd, td)?;
                    let docs = doc_values::docs_with_field(
                        &dvd,
                        sn.numeric.docs_with_field_offset,
                        sn.numeric.docs_with_field_length,
                        sn.numeric.dense_rank_power,
                        sn.num_docs_with_field as u64,
                    )?
                    .unwrap_or_else(|| (0..self.max_doc).collect());
                    let mut values = doc_values::NumericValues::new(&dvd, &sn.numeric);
                    for (j, d) in docs.iter().enumerate() {
                        let (start, end) = match &sn.addresses {
                            Some((off, meta)) => (
                                doc_values::monotonic_get(meta, &dvd[*off as usize..], j as u64)? as u64,
                                doc_values::monotonic_get(meta, &dvd[*off as usize..], j as u64 + 1)? as u64,
                            ),
                            None => (j as u64, j as u64 + 1),
                        };
                        for k in start..end {
                            out[*d as usize].push(values.get(k)? as u64);
                        }
                    }
                    terms
                }
                _ => return Err("malformed sorted set entry".into()),
            },
            _ => return Err(format!("field {name} is not keyword doc values").into()),
        };
        Ok(Some((out, terms)))
    }

    /// Decode every stored document of the segment (spike: no per-doc seek).
    pub fn stored_documents(&self) -> Result<Vec<Vec<crate::stored_fields::StoredField>>, BoxErr> {
        let fdm = self.load(".fdm")?;
        let chunk_size = crate::stored_fields::read_meta(&fdm, &self.seg_id)?;
        let fdx = self.load(".fdx")?;
        crate::stored_fields::check_index_file(&fdx, &self.seg_id)?;
        let fdt = self.load(".fdt")?;
        Ok(crate::stored_fields::read_all_documents(&fdt, &self.seg_id, chunk_size, self.max_doc)?)
    }

    pub fn load(&self, ext: &str) -> Result<Vec<u8>, BoxErr> {
        if self.memory.is_some() {
            return self.read_file(&format!("{}{ext}", self.seg_name));
        }
        load_virtual(&self.dir, &self.seg_name, ext, self.is_compound, &self.seg_id)
    }

    /// One file of the segment's directory (or of its files in memory).
    fn read_file(&self, file: &str) -> Result<Vec<u8>, BoxErr> {
        match &self.memory {
            Some(files) => files.get(file).cloned().ok_or_else(|| format!("{file}: not found").into()),
            None => Ok(std::fs::read(self.dir.join(file))?),
        }
    }

    /// The fields of the Completion104 postings format that have terms
    /// (CompletionFieldsProducer.terms: a CompletionTerms), in field-info
    /// order, each with its entry in the format's index (.cmp), None when
    /// no suggester was stored for it.
    pub fn completion_fields(&self) -> Result<Vec<(String, Option<crate::completion::CompletionFieldMeta>)>, BoxErr> {
        let mut by_suffix: BTreeMap<String, Vec<crate::completion::CompletionFieldMeta>> = BTreeMap::new();
        let mut out = Vec::new();
        for info in &self.fields {
            if info.attributes.get("PerFieldPostingsFormat.format").map(String::as_str) != Some(crate::completion::FORMAT_NAME) {
                continue;
            }
            let sfx = info.attributes.get("PerFieldPostingsFormat.suffix").ok_or("missing suffix")?;
            let suffix = format!("{}_{sfx}", crate::completion::FORMAT_NAME);
            if !by_suffix.contains_key(&suffix) {
                let cmp = self.load(&format!("_{suffix}.{}", crate::completion::INDEX_EXTENSION))?;
                by_suffix.insert(suffix.clone(), crate::completion::read_index(&cmp, &self.seg_id, &suffix)?);
            }
            let meta = by_suffix[&suffix].iter().find(|m| m.number == info.number).cloned();
            out.push((info.name.clone(), meta));
        }
        Ok(out)
    }

    /// CompletionWeight.bulkScorer's suggester of `field`: None when the
    /// segment has no terms for it (no field, or no suggester stored); an
    /// indexed field of another postings format is not a suggest field.
    pub fn completion_suggester(&self, field: &str) -> Result<Option<crate::completion::Suggester>, BoxErr> {
        let Some(info) = self.fields.iter().find(|f| f.name == field) else {
            return Ok(None);
        };
        if info.attributes.get("PerFieldPostingsFormat.format").map(String::as_str) != Some(crate::completion::FORMAT_NAME) {
            return Err(format!("{field} is not a SuggestField").into());
        }
        let Some(meta) = self.completion_fields()?.into_iter().find(|(name, _)| name == field).and_then(|(_, m)| m) else {
            return Ok(None);
        };
        let sfx = info.attributes.get("PerFieldPostingsFormat.suffix").ok_or("missing suffix")?;
        let suffix = format!("{}_{sfx}", crate::completion::FORMAT_NAME);
        let lkp = self.load(&format!("_{suffix}.{}", crate::completion::DICT_EXTENSION))?;
        Ok(Some(crate::completion::load_suggester(&lkp, &self.seg_id, &suffix, meta.file_pointer)?))
    }
}

/// One searchable leaf: segment + global doc base + live docs (None = all live).
pub struct Leaf {
    pub seg: SegmentHandle,
    pub doc_base: i32,
    pub live: Option<Vec<bool>>,
}

pub struct IndexReader {
    pub leaves: Vec<Leaf>,
    /// held for the reader's lifetime: a writer keeps the files of the view
    /// alive while any reader of it exists (IndexFileDeleter reference)
    pub keep_alive: Option<Arc<dyn Any + Send + Sync>>,
    /// the statistics its searcher reports instead of the reader's, and
    /// those it notes (IndexSearcher.termStatistics and
    /// collectionStatistics overridden)
    pub statistics: crate::statistics::StatisticsHooks,
    /// its searcher's similarity (IndexSearcher.setSimilarity), when not
    /// the BM25 a search passes (search::Similarity::field)
    pub similarity: Option<Arc<crate::search::PerFieldSimilarity>>,
}

/// One segment of a writer's point-in-time view (SegmentCommitInfo state
/// needed to read it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentRef {
    pub name: String,
    pub id: [u8; ID_LENGTH],
    pub del_gen: i64,
    pub field_infos_gen: i64,
}

impl IndexReader {
    /// Open the latest commit like Elasticsearch does: hard deletes plus
    /// soft deletes via `soft_deletes_field`, dropping fully-deleted segments.
    pub fn open(dir: &Path, soft_deletes_field: Option<&str>) -> Result<IndexReader, BoxErr> {
        Self::from_segments(SegmentHandle::open_all(dir)?, soft_deletes_field, true)
    }

    /// A writer's NRT view (StandardDirectoryReader.open(IndexWriter, ...)):
    /// every listed segment becomes a leaf, fully deleted ones included.
    pub fn open_view(
        dir: &Path,
        segments: &[SegmentRef],
        soft_deletes_field: Option<&str>,
        keep_alive: Option<Arc<dyn Any + Send + Sync>>,
    ) -> Result<IndexReader, BoxErr> {
        let handles = segments
            .iter()
            .map(|s| SegmentHandle::open(dir, &s.name, &s.id, s.del_gen, s.field_infos_gen))
            .collect::<Result<Vec<_>, _>>()?;
        let mut reader = Self::from_segments(handles, soft_deletes_field, false)?;
        reader.keep_alive = keep_alive;
        Ok(reader)
    }

    fn from_segments(
        segments: Vec<SegmentHandle>,
        soft_deletes_field: Option<&str>,
        drop_fully_deleted: bool,
    ) -> Result<IndexReader, BoxErr> {
        let mut leaves = Vec::new();
        let mut doc_base = 0i32;
        for mut seg in segments {
            let mut live = seg.hard_live_docs()?;
            if let Some(field) = soft_deletes_field {
                if let Some(deleted) = seg.numeric_dv_docs(field)? {
                    let bits = live.get_or_insert_with(|| vec![true; seg.max_doc as usize]);
                    for d in deleted {
                        bits[d as usize] = false;
                    }
                }
            }
            let num_live = match &live {
                None => seg.max_doc as usize,
                Some(bits) => bits.iter().filter(|b| **b).count(),
            };
            if num_live == 0 && drop_fully_deleted {
                continue; // SoftDeletesDirectoryReaderWrapper drops numDocs()==0 leaves
            }
            let max_doc = seg.max_doc;
            seg.doc_base = doc_base;
            leaves.push(Leaf { seg, doc_base, live });
            doc_base += max_doc;
        }
        Ok(IndexReader { leaves, keep_alive: None, statistics: Default::default(), similarity: None })
    }

    /// BaseCompositeReader's subReadersSorter (a DirectoryReader opened
    /// with a leaf sorter): the leaves in the order of their keys, a
    /// stable sort (Arrays.sort) keeping equal ones in segment order, the
    /// doc bases following the new order.
    pub fn sort_leaves<K: Ord>(&mut self, mut key: impl FnMut(&SegmentHandle) -> Result<K, BoxErr>) -> Result<(), BoxErr> {
        let mut keyed = Vec::with_capacity(self.leaves.len());
        for leaf in self.leaves.drain(..) {
            keyed.push((key(&leaf.seg)?, leaf));
        }
        keyed.sort_by(|a, b| a.0.cmp(&b.0));
        let mut doc_base = 0i32;
        for (_, mut leaf) in keyed {
            leaf.doc_base = doc_base;
            leaf.seg.doc_base = doc_base;
            doc_base += leaf.seg.max_doc;
            self.leaves.push(leaf);
        }
        Ok(())
    }

    /// Let every leaf resolve wrapped postings formats with `resolver`.
    pub fn set_postings_resolver(&mut self, resolver: PostingsResolver) {
        for leaf in &mut self.leaves {
            leaf.seg.set_postings_resolver(resolver);
        }
    }

    /// Let every leaf read vectors formats with `resolver`.
    pub fn set_knn_resolver(&mut self, resolver: KnnResolver) {
        for leaf in &mut self.leaves {
            leaf.seg.set_knn_resolver(resolver);
        }
    }

    /// PointValues.getMinPackedValue and getMaxPackedValue(IndexReader,
    /// field): each index dimension's lowest and highest value (unsigned
    /// byte order) over the leaves that have points for the field; None if
    /// none has.
    pub fn point_bounds(&self, name: &str) -> Result<Option<(Vec<u8>, Vec<u8>)>, BoxErr> {
        let mut out: Option<(Vec<u8>, Vec<u8>)> = None;
        for leaf in &self.leaves {
            let Some((min, max)) = leaf.seg.point_bounds(name)? else {
                continue;
            };
            let Some((lo, hi)) = out.as_mut() else {
                out = Some((min, max));
                continue;
            };
            let info = leaf.seg.field(name).expect("a field with points");
            let bytes = info.point_num_bytes as usize;
            for dim in 0..info.point_index_dims as usize {
                let r = dim * bytes..(dim + 1) * bytes;
                if min[r.clone()] < lo[r.clone()] {
                    lo[r.clone()].copy_from_slice(&min[r.clone()]);
                }
                if max[r.clone()] > hi[r.clone()] {
                    hi[r.clone()].copy_from_slice(&max[r]);
                }
            }
        }
        Ok(out)
    }

    pub fn num_docs(&self) -> usize {
        self.leaves
            .iter()
            .map(|l| match &l.live {
                None => l.seg.max_doc as usize,
                Some(bits) => bits.iter().filter(|b| **b).count(),
            })
            .sum()
    }
}

fn load_virtual(
    dir: &Path,
    segment: &str,
    ext: &str,
    is_compound: bool,
    seg_id: &[u8; ID_LENGTH],
) -> Result<Vec<u8>, BoxErr> {
    let direct = dir.join(format!("{segment}{ext}"));
    if direct.exists() {
        let bytes = std::fs::read(direct)?;
        crate::input::observe::loaded(&format!("{segment}{ext}"), &bytes);
        return Ok(bytes);
    }
    if !is_compound {
        return Err(format!("{segment}{ext}: not found and segment is not compound").into());
    }
    let cfe = std::fs::read(dir.join(format!("{segment}.cfe")))?;
    let entries = compound::read_entries(&cfe, seg_id)?;
    let entry = entries.get(ext).ok_or_else(|| format!("{ext} not in compound entries"))?;
    let cfs = std::fs::read(dir.join(format!("{segment}.cfs")))?;
    let start = entry.offset as usize;
    let end = start + entry.length as usize;
    let bytes = cfs.get(start..end).ok_or("cfs slice out of range")?.to_vec();
    crate::input::observe::loaded(&format!("{segment}{ext}"), &bytes);
    Ok(bytes)
}

/// The docs of a per-doc table that hold at least one value.
fn docs_with_values<T>(per_doc: &[Vec<T>]) -> Vec<i32> {
    per_doc.iter().enumerate().filter(|(_, v)| !v.is_empty()).map(|(d, _)| d as i32).collect()
}
