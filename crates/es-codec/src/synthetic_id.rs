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
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/TSDBSyntheticIdFieldsProducer.java
//     (terms: the Terms statistics, SyntheticIdTermsEnum.next and postings, SyntheticIdPostingsEnum)
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/TSDBSyntheticIdDocValuesHolder.java
//     (docSyntheticId, hasTsIdDocValue)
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
use core_codec_lucene::reader::{BoxErr, DerivedTerms, ResolvedPostings, SegmentHandle};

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
/// disk, its reader derives them (derived_terms); ES812Postings is read by
/// its own reader; ES87BloomFilter's are in its delegate's files.
pub fn postings_resolver(seg: &SegmentHandle, info: &FieldInfo) -> Result<Option<ResolvedPostings>, BoxErr> {
    match info.attributes.get(POSTINGS_FORMAT_KEY).map(String::as_str) {
        Some(FORMAT_NAME) => return Ok(Some(ResolvedPostings::Derived(derived_terms))),
        Some(crate::es812_postings::CODEC_NAME) => {
            let sfx = info.attributes.get("PerFieldPostingsFormat.suffix").ok_or("a postings format without a suffix")?;
            let suffix = format!("{}_{sfx}", crate::es812_postings::CODEC_NAME);
            return Ok(Some(ResolvedPostings::Codec(suffix, &crate::es812_postings::READER)));
        }
        _ => {}
    }
    crate::bloom_filter::postings_resolver(seg, info)
}

/// Uid.BASE64_ESCAPE
const BASE64_ESCAPE: u8 = 0xfd;

/// TSDBSyntheticIdDocValuesHolder.docSyntheticId: the _tsid (a 0xfd escape
/// first when its first byte could read as an id encoding prefix), then
/// Long.MAX_VALUE - timestamp and the routing hash big-endian, the hash
/// taken from its Uid-encoded doc value (little-endian bytes, possibly
/// escaped) as writeSyntheticId does.
fn doc_synthetic_id(tsid: &[u8], timestamp: i64, routing_hash: &[u8]) -> Result<Vec<u8>, BoxErr> {
    let hash = match routing_hash.first() {
        Some(&b) if b >= BASE64_ESCAPE => &routing_hash[1..],
        _ => routing_hash,
    };
    let hash: [u8; 4] = hash.get(..4).and_then(|h| h.try_into().ok()).ok_or("a routing hash of fewer than 4 bytes")?;
    let mut id = Vec::with_capacity(tsid.len() + 13);
    if tsid.first().is_some_and(|&b| b >= BASE64_ESCAPE) {
        id.push(BASE64_ESCAPE);
    }
    id.extend_from_slice(tsid);
    id.extend_from_slice(&(i64::MAX - timestamp).to_be_bytes());
    id.extend_from_slice(&[hash[3], hash[2], hash[1], hash[0]]);
    Ok(id)
}

/// TSDBSyntheticIdFieldsProducer.terms: a document's term is its synthetic
/// _id, built from its _tsid, @timestamp and _ts_routing_hash doc values;
/// documents without a _tsid (no-op tombstones) have none. The postings of
/// a term are the documents holding it (SyntheticIdPostingsEnum: the
/// documents of the same _tsid and @timestamp that follow the first, in
/// the index sort's order). The Terms report every document of the segment
/// (getDocCount and getSumDocFreq maxDoc, getSumTotalTermFreq 0).
pub fn derived_terms(seg: &SegmentHandle, _info: &FieldInfo) -> Result<DerivedTerms, BoxErr> {
    let (Some((tsid_ords, tsids)), Some((hash_ords, hashes)), Some(timestamps)) = (
        seg.ordinal_dv_by_doc("_tsid")?,
        seg.ordinal_dv_by_doc("_ts_routing_hash")?,
        seg.numeric_dv_by_doc("@timestamp")?,
    ) else {
        return Ok(DerivedTerms { doc_count: seg.max_doc as u64, sum_doc_freq: seg.max_doc as u64, ..Default::default() });
    };
    let mut by_term: std::collections::BTreeMap<Vec<u8>, Vec<i32>> = std::collections::BTreeMap::new();
    for doc in 0..tsid_ords.len() {
        let Some(&tsid) = tsid_ords[doc].first() else { continue };
        let (Some(&hash), Some(&timestamp)) = (hash_ords[doc].first(), timestamps[doc].first()) else {
            return Err(format!("document [{doc}] has a _tsid but no _ts_routing_hash or @timestamp").into());
        };
        let id = doc_synthetic_id(&tsids[tsid as usize], timestamp, &hashes[hash as usize])?;
        by_term.entry(id).or_default().push(doc as i32);
    }
    Ok(DerivedTerms {
        terms: by_term.into_iter().collect(),
        doc_count: seg.max_doc as u64,
        sum_total_term_freq: 0,
        sum_doc_freq: seg.max_doc as u64,
    })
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

    #[test]
    fn derived_terms_are_the_ids_as_queries_encode_them() {
        // the term a query looks up: Uid.encodeId of the _id's text
        let query_term = |tsid: &[u8], ts: i64, hash: i32| {
            crate::uid::encode_id(&crate::uid::base64_url_nopad(&synthetic_id(tsid, ts, hash)))
        };
        // the routing hash doc value: Uid.encodeId of its text (the hash
        // little-endian, escaped when its first byte is 0xfd or more)
        let hash_dv = |hash: i32| crate::uid::encode_id(&crate::uid::base64_url_nopad(&hash.to_le_bytes()));
        for (tsid, hash) in [
            (&b"ts"[..], 0x3c66_dea2u32 as i32),
            // both escaped: a _tsid and a routing hash starting with 0xfe
            (&[0xfe, 1, 2][..], 0x0102_03feu32 as i32),
        ] {
            let dv = hash_dv(hash);
            assert_eq!(dv.len(), if hash as u8 >= BASE64_ESCAPE { 5 } else { 4 });
            assert_eq!(doc_synthetic_id(tsid, 42, &dv).unwrap(), query_term(tsid, 42, hash));
        }
    }
}
