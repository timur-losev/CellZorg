// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/TSDBSyntheticIdPostingsFormat.java
//     (FORMAT_NAME, SUFFIX, fieldsConsumer)
//   server/src/main/java/org/elasticsearch/index/mapper/SyntheticIdField.java (TYPE's attributes,
//     hasSyntheticIdAttributes)
//   server/src/main/java/org/elasticsearch/index/mapper/TsidExtractingIdFieldMapper.java
//     (createSyntheticIdBytesRef, writeSyntheticId)
//   server/src/main/java/org/elasticsearch/index/codec/PerFieldFormatSupplier.java (useTSDBSyntheticId)
//
// The synthetic _id of a time_series index (index.mapping.synthetic_id, on
// by default for new ones): the id is not hashed but spelled out from the
// document's _tsid, @timestamp and routing hash, so the segment need not
// keep it. Its `_id` field is indexed (IndexOptions.DOCS, norms omitted)
// with an empty token stream and carries the id as a BINARY doc value; its
// field type names the postings format itself (attributes
// SyntheticIdField.enabled, PerFieldPostingsFormat.format and .suffix).
// The TSDBSyntheticId postings format writes no file: a reader derives the
// terms from the _tsid, @timestamp and _ts_routing_hash doc values. The
// doc value goes to ES94BloomFilterDocValuesFormat, which keeps a bloom
// filter of the ids and no values (es94_bloom_dv).

use core_codec_lucene::field_infos::FieldInfo;
use core_codec_lucene::reader::{BoxErr, ResolvedPostings, SegmentHandle};

/// TSDBSyntheticIdPostingsFormat.FORMAT_NAME
pub const FORMAT_NAME: &str = "TSDBSyntheticId";
/// TSDBSyntheticIdPostingsFormat.SUFFIX
pub const SUFFIX: &str = "0";
/// SyntheticIdField.ENABLED_ATTRIBUTE_KEY
pub const ENABLED_ATTRIBUTE_KEY: &str = "SyntheticIdField.enabled";
const POSTINGS_FORMAT_KEY: &str = "PerFieldPostingsFormat.format";
const POSTINGS_SUFFIX_KEY: &str = "PerFieldPostingsFormat.suffix";

/// The attributes SyntheticIdField's field type puts, in that order; a
/// new FieldInfo takes them from the first document's field.
pub const FIELD_TYPE_ATTRIBUTES: [(&str, &str); 3] =
    [(ENABLED_ATTRIBUTE_KEY, "true"), (POSTINGS_FORMAT_KEY, FORMAT_NAME), (POSTINGS_SUFFIX_KEY, SUFFIX)];

/// SyntheticIdField.hasSyntheticIdAttributes: the field infos say the
/// segment holds a synthetic id.
pub fn has_synthetic_id_attributes(info: &FieldInfo) -> bool {
    FIELD_TYPE_ATTRIBUTES.iter().all(|(k, v)| info.attributes.get(*k).map(String::as_str) == Some(*v))
}

/// TsidExtractingIdFieldMapper.createSyntheticIdBytesRef: the _tsid, then
/// Long.MAX_VALUE - timestamp and the routing hash, both big-endian (the
/// ids of a time series sort newest first).
pub fn synthetic_id(tsid: &[u8], timestamp: i64, routing_hash: i32) -> Vec<u8> {
    let mut id = Vec::with_capacity(tsid.len() + 12);
    id.extend_from_slice(tsid);
    id.extend_from_slice(&(i64::MAX - timestamp).to_be_bytes());
    id.extend_from_slice(&routing_hash.to_be_bytes());
    id
}

/// The postings formats of the Elasticsearch96 codec beside Lucene104, as
/// a reader of its files finds them: TSDBSyntheticId keeps no terms on
/// disk; ES87BloomFilter's are in its delegate's files.
pub fn postings_resolver(seg: &SegmentHandle, info: &FieldInfo) -> Result<Option<ResolvedPostings>, BoxErr> {
    if info.attributes.get(POSTINGS_FORMAT_KEY).map(String::as_str) == Some(FORMAT_NAME) {
        return Ok(Some(ResolvedPostings::NoTerms));
    }
    crate::bloom_filter::postings_resolver(seg, info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_spell_out_the_series_and_time() {
        let id = synthetic_id(b"ts", 1_619_635_804_467, 0x3c66_dea2u32 as i32);
        assert_eq!(&id[..2], b"ts");
        assert_eq!(i64::from_be_bytes(id[2..10].try_into().unwrap()), i64::MAX - 1_619_635_804_467);
        assert_eq!(&id[10..], &[0x3c, 0x66, 0xde, 0xa2]);
    }
}
