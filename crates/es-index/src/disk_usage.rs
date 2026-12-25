// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/action/admin/indices/diskusage/:
//   IndexDiskUsageAnalyzer.java, IndexDiskUsageStats.java,
//   TransportAnalyzeIndexDiskUsageAction.java (shardOperation)
//
// The disk usage of each field of a shard's last commit, estimated as
// Elasticsearch estimates it: each part of each field is read through a
// directory that tracks, per file, the lowest and highest position read
// (BytesReadTracker), and what lies between counts as that part's bytes.
// Stored fields and term vectors, kept document by document, are shared
// out over the fields in proportion to the bytes each field's values take.
//
// JVM artifact: TrackingReadBytesDirectory wraps every IndexInput the
// readers open. Here the readers load files into buffers and read slices
// of them; core_codec_lucene's read observer maps each read back to its
// file and position (ReadPositions), and the tracking is the same. The
// readers here also decode the meta files Lucene reads once when it opens
// a segment (before the analyzer resets the tracking), and some read more
// of a format than Lucene's lazy readers do; each part therefore counts
// only the reads of its own format's data files.

use std::collections::BTreeMap;
use std::path::Path;

use core_codec_lucene::field_infos::{DocValuesType, FieldInfo, IndexOptions};
use core_codec_lucene::input::observe::{observe, ReadPositions};
use core_codec_lucene::reader::SegmentHandle;
use core_codec_lucene::stored_fields::StoredValue;

type BoxErr = Box<dyn std::error::Error + Send + Sync>;

/// The data files of the postings formats: the terms dictionary and its
/// index, the postings, positions and payloads, the _id bloom filter
/// (ES87BloomFilterPostingsFormat) and the completion suggester's files.
const INVERTED_INDEX_FILES: &[&str] = &["tim", "tip", "doc", "pos", "pay", "bfi", "cmp", "lkp"];
/// Lucene90CompressingStoredFieldsFormat's data and index files.
const STORED_FIELDS_FILES: &[&str] = &["fdt", "fdx"];
/// The doc-values data files (Lucene90 and the time-series formats share
/// the extension; the columnar format has its own).
const DOC_VALUES_FILES: &[&str] = &["dvd", "cnd", "cns", "cna", "cnl", "cnn"];
/// Lucene90PointsFormat's data and index files.
const POINTS_FILES: &[&str] = &["kdd", "kdi"];
/// Lucene90NormsFormat's data file.
const NORMS_FILES: &[&str] = &["nvd"];
/// Lucene90CompressingTermVectorsFormat's data and index files.
const TERM_VECTORS_FILES: &[&str] = &["tvd", "tvx"];

/// IndexDiskUsageStats.PerFieldDiskUsage
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PerFieldDiskUsage {
    pub inverted_index: u64,
    pub stored_fields: u64,
    pub doc_values: u64,
    pub points: u64,
    pub norms: u64,
    pub term_vectors: u64,
    pub knn_vectors: u64,
    pub bloom_filter: u64,
}

impl PerFieldDiskUsage {
    fn add(&mut self, o: &PerFieldDiskUsage) {
        self.inverted_index += o.inverted_index;
        self.stored_fields += o.stored_fields;
        self.doc_values += o.doc_values;
        self.points += o.points;
        self.norms += o.norms;
        self.term_vectors += o.term_vectors;
        self.knn_vectors += o.knn_vectors;
        self.bloom_filter += o.bloom_filter;
    }

    /// totalBytes
    pub fn total(&self) -> u64 {
        self.inverted_index
            + self.stored_fields
            + self.doc_values
            + self.points
            + self.norms
            + self.term_vectors
            + self.knn_vectors
            + self.bloom_filter
    }
}

/// IndexDiskUsageStats: the size of the commit's files and the usage of
/// each field.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IndexDiskUsageStats {
    pub fields: BTreeMap<String, PerFieldDiskUsage>,
    pub index_size_in_bytes: u64,
}

impl IndexDiskUsageStats {
    fn get_or_add(&mut self, field: &str) -> &mut PerFieldDiskUsage {
        self.fields.entry(field.to_string()).or_default()
    }

    /// total(): the usage of all fields
    pub fn total(&self) -> PerFieldDiskUsage {
        let mut total = PerFieldDiskUsage::default();
        for v in self.fields.values() {
            total.add(v);
        }
        total
    }

    /// add: another shard's usage
    pub fn add(&mut self, other: &IndexDiskUsageStats) {
        for (k, v) in &other.fields {
            self.get_or_add(k).add(v);
        }
        self.index_size_in_bytes += other.index_size_in_bytes;
    }

    /// The fields in the order the response lists them
    /// (Map.Entry.comparingByKey over Strings: UTF-16 code units).
    pub fn sorted_fields(&self) -> Vec<(&String, &PerFieldDiskUsage)> {
        let mut out: Vec<_> = self.fields.iter().collect();
        out.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
        out
    }
}

/// The bytes between the lowest and highest positions read
/// (BytesReadTracker.getBytesRead), summed over the files with one of the
/// extensions given.
fn bytes_read(positions: &ReadPositions, extensions: &[&str]) -> u64 {
    positions
        .files()
        .filter(|(name, _, _)| name.rsplit_once('.').is_some_and(|(_, ext)| extensions.contains(&ext)))
        .map(|(_, lo, hi)| hi - lo + 1)
        .sum()
}

/// IndexDiskUsageAnalyzer.getIndexSize: the length of every file of the
/// commit.
fn index_size(index_dir: &Path) -> Result<u64, BoxErr> {
    let mut total = 0;
    for file in crate::recovery_state::commit_files(index_dir)? {
        total += std::fs::metadata(index_dir.join(&file))?.len();
    }
    Ok(total)
}

/// IndexDiskUsageAnalyzer.analyze over the last commit in `index_dir`.
pub fn analyze(index_dir: &Path) -> Result<IndexDiskUsageStats, BoxErr> {
    let mut stats = IndexDiskUsageStats { fields: BTreeMap::new(), index_size_in_bytes: index_size(index_dir)? };
    let mut segments = SegmentHandle::open_all(index_dir)?;
    let mut positions = ReadPositions::default();
    for seg in &mut segments {
        seg.set_postings_resolver(es_codec::synthetic_id::postings_resolver);
        seg.set_knn_resolver(es_codec::flat_vectors::knn_resolver);
        analyze_inverted_index(seg, &mut positions, &mut stats)?;
        analyze_stored_fields(seg, &mut positions, &mut stats)?;
        analyze_doc_values(seg, &mut positions, &mut stats)?;
        analyze_points(seg, &mut positions, &mut stats)?;
        analyze_norms(seg, &mut positions, &mut stats)?;
        analyze_term_vectors(seg, &mut positions, &mut stats)?;
        analyze_knn_vectors(seg, &mut stats)?;
        analyze_bloom_filter(seg, &mut stats)?;
    }
    Ok(stats)
}

/// SyntheticIdField.hasSyntheticIdAttributes: the synthetic _id field
/// keeps no stored value and no inverted index on disk.
fn synthetic_id(info: &FieldInfo) -> bool {
    es_codec::synthetic_id::has_synthetic_id_attributes(info)
}

/// analyzeInvertedIndex: each indexed field's terms and postings are
/// read. Elasticsearch reads the two ends of each field's partition only
/// (the min and max terms' postings, then the terms until a read moves
/// the tracked range) and adds the distance between the two ends' block
/// term states; the readers here read a field's terms and postings whole,
/// which covers the same partition.
fn analyze_inverted_index(seg: &mut SegmentHandle, positions: &mut ReadPositions, stats: &mut IndexDiskUsageStats) -> Result<(), BoxErr> {
    let fields: Vec<FieldInfo> = seg.fields.clone();
    for field in &fields {
        if field.index_options == IndexOptions::None {
            continue;
        }
        positions.reset();
        if synthetic_id(field) {
            continue;
        }
        let read = observe(positions, || seg.all_postings_full(&field.name))?;
        if read.is_none() {
            // postingsReader.terms(field) == null
            continue;
        }
        stats.get_or_add(&field.name).inverted_index += bytes_read(positions, INVERTED_INDEX_FILES);
    }
    Ok(())
}

/// TrackingSizeStoredFieldVisitor.trackField: a value's bytes and a long
/// of bitsAndInfo.
fn stored_value_size(value: &StoredValue) -> u64 {
    let length = match value {
        StoredValue::Binary(b) => 4 + b.len(),
        StoredValue::Str(s) => 4 + s.len(),
        StoredValue::Int(_) => 4,
        StoredValue::Long(_) => 8,
        StoredValue::Float(_) => 4,
        StoredValue::Double(_) => 8,
    };
    (length + 8) as u64
}

/// analyzeStoredFields: the documents visited (all of the first 512, then
/// one of every 5120 beyond, always both ends), each field's share of
/// their values' bytes applied to the bytes read.
fn analyze_stored_fields(seg: &mut SegmentHandle, positions: &mut ReadPositions, stats: &mut IndexDiskUsageStats) -> Result<(), BoxErr> {
    positions.reset();
    let documents = observe(positions, || seg.stored_documents())?;
    let max_doc = seg.max_doc as i64;
    let mut visited: BTreeMap<i32, u64> = BTreeMap::new();
    let skip_mask = 0x1FF;
    let mut doc_id: i64 = 0;
    while doc_id < max_doc {
        if let Some(document) = documents.get(doc_id as usize) {
            for f in document {
                let Some(info) = seg.fields.iter().find(|i| i.number == f.field_number) else { continue };
                // needsField: the synthetic _id's pretended values are skipped
                if synthetic_id(info) {
                    continue;
                }
                *visited.entry(f.field_number).or_default() += stored_value_size(&f.value);
            }
        }
        if (doc_id & skip_mask) == skip_mask && doc_id < max_doc - 512 {
            doc_id = (doc_id + 5120).min(max_doc - 512);
        } else {
            doc_id += 1;
        }
    }
    if !visited.is_empty() {
        let total: u64 = visited.values().sum();
        let ratio = bytes_read(positions, STORED_FIELDS_FILES) as f64 / total as f64;
        for (number, size) in visited {
            let name = seg.fields.iter().find(|i| i.number == number).map(|i| i.name.clone()).ok_or("a stored field without field info")?;
            stats.get_or_add(&name).stored_fields += (size as f64 * ratio).ceil() as u64;
        }
    }
    Ok(())
}

/// analyzeDocValues: each field's values (Elasticsearch visits the first
/// and the last values, and both ends of the ordinals' terms), then its
/// skip index.
fn analyze_doc_values(seg: &mut SegmentHandle, positions: &mut ReadPositions, stats: &mut IndexDiskUsageStats) -> Result<(), BoxErr> {
    let fields: Vec<FieldInfo> = seg.fields.clone();
    for field in &fields {
        if field.doc_values == DocValuesType::None {
            continue;
        }
        positions.reset();
        let name = field.name.as_str();
        let seg_ref: &SegmentHandle = seg;
        observe(positions, || -> Result<(), BoxErr> {
            match field.doc_values {
                DocValuesType::Numeric | DocValuesType::SortedNumeric => {
                    seg_ref.numeric_dv_by_doc(name)?;
                }
                DocValuesType::Binary => {
                    seg_ref.binary_dv_by_doc(name)?;
                }
                DocValuesType::Sorted | DocValuesType::SortedSet => {
                    seg_ref.ordinal_dv_by_doc(name)?;
                }
                DocValuesType::None => {}
            }
            if field.doc_values_skip_index != 0 {
                seg_ref.dv_skipper(name)?;
            }
            Ok(())
        })?;
        stats.get_or_add(name).doc_values += bytes_read(positions, DOC_VALUES_FILES);
    }
    Ok(())
}

/// analyzePoints: each field's tree visited whole (every cell crosses the
/// visitor's query).
fn analyze_points(seg: &mut SegmentHandle, positions: &mut ReadPositions, stats: &mut IndexDiskUsageStats) -> Result<(), BoxErr> {
    let fields: Vec<FieldInfo> = seg.fields.clone();
    for field in &fields {
        positions.reset();
        if field.point_data_dims > 0 {
            let seg_ref: &SegmentHandle = seg;
            if observe(positions, || seg_ref.points(&field.name))?.is_some() {
                stats.get_or_add(&field.name).points += bytes_read(positions, POINTS_FILES);
            }
        }
    }
    Ok(())
}

/// analyzeNorms: each field with norms, its first and last norms visited.
fn analyze_norms(seg: &mut SegmentHandle, positions: &mut ReadPositions, stats: &mut IndexDiskUsageStats) -> Result<(), BoxErr> {
    let fields: Vec<FieldInfo> = seg.fields.clone();
    for field in &fields {
        // FieldInfo.hasNorms
        if field.index_options != IndexOptions::None && !field.omit_norms {
            positions.reset();
            let seg_ref: &SegmentHandle = seg;
            observe(positions, || seg_ref.norms(&field.name))?;
            stats.get_or_add(&field.name).norms += bytes_read(positions, NORMS_FILES);
        }
    }
    Ok(())
}

/// analyzeTermVectors: the documents' term vectors (the first numDocs
/// documents), each field's share of the visited sizes applied to the
/// bytes read.
fn analyze_term_vectors(seg: &mut SegmentHandle, positions: &mut ReadPositions, stats: &mut IndexDiskUsageStats) -> Result<(), BoxErr> {
    positions.reset();
    let seg_ref: &SegmentHandle = seg;
    let Some(view) = observe(positions, || seg_ref.term_vectors_view())? else {
        return Ok(());
    };
    let num_docs = (seg.max_doc as usize).saturating_sub(deleted_docs(seg)?);
    let mut visited: BTreeMap<String, u64> = BTreeMap::new();
    for doc in view.docs.iter().take(num_docs) {
        for field in doc {
            let Some(info) = seg.fields.iter().find(|i| i.number == field.number) else { continue };
            // TermVectorsVisitor.visitField
            let mut length: u64 = 1; // flags
            for term in &field.terms {
                length += 4 + term.term.len() as u64; // term
                length += 4; // freq
                if field.positions || field.offsets {
                    for occurrence in term.occurrences.iter().take(term.freq as usize) {
                        length += 4 + 4 + 4; // position, start and end offsets
                        if !occurrence.payload.is_empty() {
                            length += 4 + occurrence.payload.len() as u64;
                        }
                    }
                }
            }
            *visited.entry(info.name.clone()).or_default() += length;
        }
    }
    if !visited.is_empty() {
        let total: u64 = visited.values().sum();
        let ratio = bytes_read(positions, TERM_VECTORS_FILES) as f64 / total as f64;
        for (name, size) in visited {
            stats.get_or_add(&name).term_vectors += (size as f64 * ratio).ceil() as u64;
        }
    }
    Ok(())
}

/// The hard-deleted documents of a segment (numDocs = maxDoc - deletions).
fn deleted_docs(seg: &SegmentHandle) -> Result<usize, BoxErr> {
    Ok(seg.hard_live_docs()?.map_or(0, |live| live.iter().filter(|l| !**l).count()))
}

/// analyzeKnnVectors: each vector field's off-heap sizes
/// (KnnVectorsReader.getOffHeapByteSize), summed.
fn analyze_knn_vectors(seg: &mut SegmentHandle, stats: &mut IndexDiskUsageStats) -> Result<(), BoxErr> {
    let fields: Vec<FieldInfo> = seg.fields.clone();
    for field in &fields {
        if field.vector_dimension > 0 {
            let off_heap = es_codec::flat_vectors::off_heap_byte_size(seg, field)?;
            let mut total: i64 = off_heap.values().sum();
            if off_heap.get("vec").copied().unwrap_or(0) == 0 {
                // the .vec opened with direct IO: one vector's size
                let byte_size = if field.vector_encoding == 0 { 1 } else { 4 };
                total += field.vector_dimension as i64 * byte_size;
            }
            stats.get_or_add(&field.name).knn_vectors += total.max(0) as u64;
        }
    }
    Ok(())
}

/// analyzeBloomFilter: the binary doc values that are a BloomFilter (the
/// synthetic _id's ES94BloomFilterDocValuesFormat), by their size.
fn analyze_bloom_filter(seg: &mut SegmentHandle, stats: &mut IndexDiskUsageStats) -> Result<(), BoxErr> {
    let fields: Vec<FieldInfo> = seg.fields.clone();
    for field in &fields {
        if field.doc_values != DocValuesType::Binary {
            continue;
        }
        if let Some(size) = es_codec::es94_bloom_dv::filter_size_in_bytes(seg, field)? {
            stats.get_or_add(&field.name).bloom_filter += size;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_sort_by_utf16_code_units() {
        let mut s = IndexDiskUsageStats::default();
        s.get_or_add("\u{FF5E}");
        s.get_or_add("\u{1F600}");
        s.get_or_add("a");
        let names: Vec<&str> = s.sorted_fields().into_iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["a", "\u{1F600}", "\u{FF5E}"]);
    }

    #[test]
    fn stored_values_count_their_bytes_and_a_long() {
        assert_eq!(stored_value_size(&StoredValue::Str("héllo".into())), 4 + 6 + 8);
        assert_eq!(stored_value_size(&StoredValue::Binary(vec![1, 2, 3])), 4 + 3 + 8);
        assert_eq!(stored_value_size(&StoredValue::Long(1)), 16);
        assert_eq!(stored_value_size(&StoredValue::Float(1.0)), 12);
    }
}
