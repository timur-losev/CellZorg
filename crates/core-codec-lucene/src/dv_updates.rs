// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/index/ReadersAndUpdates.java
//     (writeFieldUpdates, handleDVUpdates, writeFieldInfosGen, MergedDocValues)
//   lucene/core/src/java/org/apache/lucene/index/FieldInfos.java (constructFieldInfo)
//   lucene/core/src/java/org/apache/lucene/codecs/perfield/PerFieldDocValuesFormat.java
//     (FieldsWriter.getInstance: format and suffix of an updated field)
//   lucene/core/src/java/org/apache/lucene/store/DataInput.java (readMapOfStrings map types)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Writes one generation of NUMERIC doc-values updates for one field of a
// flushed segment: a gen'd doc-values file set `_N_<gen>_<format>_<suffix>`
// holding only that field (its on-disk values merged with the updates, the
// update winning), and a gen'd field-infos file `_N_<gen>.fnm` listing every
// field of the segment with the updated field's dvGen advanced. A field the
// segment never had is added under the next local number (max + 1).
//
// Attribute maps are written in java.util iteration order: Lucene reads
// field infos into TreeMaps (2..10 entries) or singleton maps, clones each
// into `new HashMap<>(map)` (pre-sized table), and a field new to the
// segment starts from `new HashMap<>()` before the per-field format records
// its format and suffix.

use crate::codec_util::ID_LENGTH;
use crate::dv_writer::{self, DvColumn, DvOutputs};
use crate::field_infos::{self, DocValuesType, FieldInfo, IndexOptions};
use crate::java_hash::{hash_map_copy_order, hash_map_order};
use crate::segment_writer::to_base36;

pub const PER_FIELD_DV_FORMAT_KEY: &str = "PerFieldDocValuesFormat.format";
pub const PER_FIELD_DV_SUFFIX_KEY: &str = "PerFieldDocValuesFormat.suffix";

/// The files and metadata of one written update generation.
#[derive(Debug, Clone)]
pub struct WrittenUpdate {
    /// (file name, bytes): the doc-values files, then the field infos
    pub files: Vec<(String, Vec<u8>)>,
    /// the gen'd .fnm (SegmentCommitInfo.fieldInfosFiles)
    pub field_infos_file: String,
    /// the gen'd doc-values files of the field (dvUpdatesFiles entry)
    pub dv_files: Vec<String>,
    /// the field's number within this segment
    pub field_number: i32,
    /// the segment's field infos after the update
    pub fields: Vec<FieldInfo>,
}

/// Attribute order of a field info read from disk and cloned by
/// cloneFieldInfo (singleton map, TreeMap for 2..10 entries; larger maps
/// were HashMaps in file order, approximated by key order here).
///
/// Not a contract: readers load attributes into a map. Elasticsearch's
/// field-infos wrapper re-interns maps of up to 10 entries as Map.copyOf,
/// whose iteration order follows a per-JVM random salt. Two keys that share a
/// HashMap bucket (e.g. a field's postings format and suffix) are written in
/// either order by Elasticsearch, varying with each node start. This order
/// (plain Lucene) is one of those.
fn cloned_attribute_order(fi: &FieldInfo) -> Vec<(&str, &str)> {
    let source: Vec<(&str, &str)> = fi.attributes.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let source = if source.len() > 10 {
        let keys: Vec<&str> = source.iter().map(|(k, _)| *k).collect();
        hash_map_order(&keys).into_iter().map(|i| source[i]).collect()
    } else {
        source
    };
    let keys: Vec<&str> = source.iter().map(|(k, _)| *k).collect();
    hash_map_copy_order(&keys).into_iter().map(|i| source[i]).collect()
}

/// ReadersAndUpdates.writeFieldUpdates for one NUMERIC doc-values-only
/// field. `current` are the segment's latest field infos, `merged` the
/// field's values after applying the updates (sorted by doc, one value per
/// doc), `dv_gen` / `fi_gen` the segment's next doc-values and field-infos
/// generations (equal unless an earlier write failed).
#[allow(clippy::too_many_arguments)]
pub fn write_numeric_update(
    seg_name: &str,
    seg_id: &[u8; ID_LENGTH],
    max_doc: i32,
    current: &[FieldInfo],
    field: &str,
    soft_deletes_field: bool,
    merged: &[(i32, i64)],
    dv_gen: i64,
    fi_gen: i64,
) -> WrittenUpdate {
    let mut fields: Vec<FieldInfo> = current.to_vec();
    let existed = fields.iter().any(|f| f.name == field);
    if !existed {
        // constructFieldInfo: the global field cloned under a local number
        let number = fields.iter().map(|f| f.number).max().unwrap_or(-1) + 1;
        fields.push(FieldInfo {
            name: field.to_string(),
            number,
            store_term_vector: false,
            omit_norms: false,
            store_payloads: false,
            soft_deletes: soft_deletes_field,
            parent_field: false,
            index_options: IndexOptions::None,
            doc_values: DocValuesType::Numeric,
            doc_values_skip_index: 0,
            dv_gen: -1,
            attributes: Default::default(),
            point_data_dims: 0,
            point_index_dims: 0,
            point_num_bytes: 0,
            vector_dimension: 0,
            vector_encoding: 1, // FLOAT32
            vector_similarity: 0,
        });
    }
    fields.sort_by_key(|f| f.number);
    let dv36 = to_base36(dv_gen as u64);
    let fi36 = to_base36(fi_gen as u64);

    let fi = fields.iter_mut().find(|f| f.name == field).expect("field present");
    fi.dv_gen = dv_gen;
    // PerFieldDocValuesFormat: an existing field keeps its recorded format
    // and suffix; a new one gets the codec's format and suffix 0
    let format = fi.attributes.get(PER_FIELD_DV_FORMAT_KEY).cloned().unwrap_or_else(|| "Lucene90".to_string());
    let suffix = fi.attributes.get(PER_FIELD_DV_SUFFIX_KEY).cloned().unwrap_or_else(|| "0".to_string());
    fi.attributes.insert(PER_FIELD_DV_FORMAT_KEY.into(), format.clone());
    fi.attributes.insert(PER_FIELD_DV_SUFFIX_KEY.into(), suffix.clone());
    let field_number = fi.number;
    assert_eq!(format, "Lucene90", "doc-values updates are written with the Lucene90 format only");

    // handleDVUpdates: the field alone, values merged
    let dv_suffix = format!("{dv36}_{format}_{suffix}");
    let mut dv = DvOutputs::new(seg_id, &dv_suffix);
    let docs: Vec<i32> = merged.iter().map(|(d, _)| *d).collect();
    let values: Vec<i64> = merged.iter().map(|(_, v)| *v).collect();
    dv_writer::add_numeric(&mut dv.meta, &mut dv.data, field_number, max_doc, &DvColumn::single(&docs, &values));
    let (dvm, dvd, dvs) = dv.finish();
    let mut files = vec![
        (format!("{seg_name}_{dv_suffix}.dvm"), dvm),
        (format!("{seg_name}_{dv_suffix}.dvd"), dvd),
        (format!("{seg_name}_{dv_suffix}.dvs"), dvs),
    ];
    let dv_files: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();

    // writeFieldInfosGen
    let ordered: Vec<(&FieldInfo, Vec<(&str, &str)>)> = fields
        .iter()
        .map(|f| {
            let attrs = if f.name == field && !existed {
                // a fresh HashMap that received format, then suffix
                let src = [
                    (PER_FIELD_DV_FORMAT_KEY, f.attributes[PER_FIELD_DV_FORMAT_KEY].as_str()),
                    (PER_FIELD_DV_SUFFIX_KEY, f.attributes[PER_FIELD_DV_SUFFIX_KEY].as_str()),
                ];
                hash_map_order(&[src[0].0, src[1].0]).into_iter().map(|i| src[i]).collect()
            } else {
                cloned_attribute_order(f)
            };
            (f, attrs)
        })
        .collect();
    let fnm = field_infos::write(&ordered, seg_id, &fi36);
    let field_infos_file = format!("{seg_name}_{fi36}.fnm");
    files.push((field_infos_file.clone(), fnm));
    WrittenUpdate { files, field_infos_file, dv_files, field_number, fields }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_fields() -> Vec<FieldInfo> {
        let mut id = FieldInfo {
            name: "_id".into(),
            number: 0,
            store_term_vector: false,
            omit_norms: true,
            store_payloads: false,
            soft_deletes: false,
            parent_field: false,
            index_options: IndexOptions::Docs,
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
        id.attributes.insert("PerFieldPostingsFormat.format".into(), "ES87BloomFilter".into());
        id.attributes.insert("PerFieldPostingsFormat.suffix".into(), "0".into());
        let mut seq = id.clone();
        seq.name = "_seq_no".into();
        seq.number = 3;
        seq.omit_norms = false;
        seq.index_options = IndexOptions::None;
        seq.doc_values = DocValuesType::Numeric;
        seq.attributes.clear();
        seq.attributes.insert(PER_FIELD_DV_FORMAT_KEY.into(), "Lucene90".into());
        seq.attributes.insert(PER_FIELD_DV_SUFFIX_KEY.into(), "0".into());
        vec![id, seq]
    }

    #[test]
    fn new_field_gets_next_local_number_and_round_trips() {
        let id = [7u8; ID_LENGTH];
        let w = write_numeric_update("_0", &id, 5, &base_fields(), "__soft_deletes", true, &[(1, 1), (3, 1)], 1, 1);
        assert_eq!(w.field_number, 4);
        assert_eq!(w.field_infos_file, "_0_1.fnm");
        assert_eq!(w.dv_files, ["_0_1_Lucene90_0.dvm", "_0_1_Lucene90_0.dvd", "_0_1_Lucene90_0.dvs"]);
        let fnm = &w.files.iter().find(|(n, _)| n == "_0_1.fnm").unwrap().1;
        let read = field_infos::read(fnm, &id, "1").unwrap();
        assert_eq!(read.iter().map(|f| (f.name.as_str(), f.number)).collect::<Vec<_>>(), [
            ("_id", 0),
            ("_seq_no", 3),
            ("__soft_deletes", 4)
        ]);
        let sd = &read[2];
        assert!(sd.soft_deletes);
        assert_eq!((sd.dv_gen, sd.doc_values), (1, DocValuesType::Numeric));
        assert_eq!(read[1].dv_gen, -1);
        let dvm = &w.files[0].1;
        let entries = crate::doc_values::read_meta(dvm, &id, "1_Lucene90_0", &read).unwrap();
        assert!(entries.contains_key(&4));
    }
}
