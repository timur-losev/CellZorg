// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/fielddata/plain/MultiValuedBinaryDocValuesSortField.java (Provider, getSortKeyDocValues, decodeExtreme)
//   index/mapper/MultiValuedBinaryDocValuesField.java (SeparateCount and ArrayOrderInlineNull decodeExtreme)
//   index/mapper/BinaryDocValuesFormat.java
// and libs/columnar/src/main/java/org/elasticsearch/columnar/string/StringBinaryPayload.java (Decoder.extreme)
//
// MultiValuedBinaryDocValuesSortField: the index sort of a keyword or ip
// field that keeps its values in binary doc values. A document sorts on the
// minimum or maximum of its values, which the field's framing hides in its
// bytes; the provider records the framing (the BinaryDocValuesFormat
// ordinal) because a merge rebuilds the sort with no mapping in reach.
//
// JVM artifact: the iterator wrappers (FilterBinaryDocValues stepping a
// companion NumericDocValues with nextDoc, the column's own extreme over
// ordinals, the whole-segment single-valued skip via the counts' skipper)
// are replaced by a key function of a document's bytes and count; every
// path gives the same key.

use core_codec_lucene::index_sort::{register_binary_sort_provider, BinarySortProvider};

/// MultiValuedBinaryDocValuesSortField.PROVIDER_NAME
pub const PROVIDER_NAME: &str = "MultiValuedBinaryDocValuesSortField";

/// MultiValuedBinaryDocValuesField.SeparateCount.COUNT_FIELD_SUFFIX
const COUNT_FIELD_SUFFIX: &str = ".counts";

/// BinaryDocValuesFormat, by ordinal (persisted; never reordered).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryDocValuesFormat {
    SeparateCount = 0,
    ArrayOrderInlineNull = 1,
    ColumnarPayload = 2,
    Plain = 3,
}

impl BinaryDocValuesFormat {
    fn of(ordinal: i32) -> Option<Self> {
        Some(match ordinal {
            0 => Self::SeparateCount,
            1 => Self::ArrayOrderInlineNull,
            2 => Self::ColumnarPayload,
            3 => Self::Plain,
            _ => return None,
        })
    }
}

/// The ints the provider writes after BinarySortField's: maxMode, then the
/// format's ordinal.
pub fn params(max_mode: bool, format: BinaryDocValuesFormat) -> Vec<i32> {
    vec![max_mode as i32, format as i32]
}

/// Registers the provider with the segment reader (the SortFieldProvider
/// SPI; idempotent).
pub fn register() {
    register_binary_sort_provider(BinarySortProvider { name: PROVIDER_NAME, params: 2, check, companion, key });
}

/// Provider.readSortField's check of the format ordinal.
fn check(params: &[i32]) -> Result<(), String> {
    match BinaryDocValuesFormat::of(params[1]) {
        Some(_) => Ok(()),
        None => Err(format!("unknown binary doc values format ordinal [{}]", params[1])),
    }
}

/// getSortKeyDocValues: the `.counts` companion of the two formats that
/// keep their count beside the bytes.
fn companion(field: &str, params: &[i32]) -> Option<String> {
    match BinaryDocValuesFormat::of(params[1])? {
        BinaryDocValuesFormat::SeparateCount | BinaryDocValuesFormat::ArrayOrderInlineNull => {
            Some(format!("{field}{COUNT_FIELD_SUFFIX}"))
        }
        BinaryDocValuesFormat::ColumnarPayload | BinaryDocValuesFormat::Plain => None,
    }
}

/// getSortKeyDocValues / decodeExtreme for one document: without a
/// companion field the bytes are the key (a single-valued field writes
/// none), a count of at most one means a lone value stored raw, else the
/// minimum or maximum of the values. A payload carries its own count, and
/// one holding no value sorts as missing.
fn key(params: &[i32], blob: &[u8], count: Option<i64>) -> Result<Option<Vec<u8>>, String> {
    let max_mode = params[0] == 1;
    let format = BinaryDocValuesFormat::of(params[1]).ok_or("unknown binary doc values format")?;
    match format {
        BinaryDocValuesFormat::ColumnarPayload => {
            let slots = crate::columnar_string::decode_payload(blob)?;
            Ok(extreme(slots.iter().flatten().map(Vec::as_slice), max_mode).map(<[u8]>::to_vec))
        }
        BinaryDocValuesFormat::Plain => {
            Err("PLAIN fields use a plain BinarySortField, not MultiValuedBinaryDocValuesSortField".into())
        }
        _ => match count {
            None => Ok(Some(blob.to_vec())),
            Some(c) if c <= 1 => Ok(Some(blob.to_vec())),
            Some(c) if format == BinaryDocValuesFormat::ArrayOrderInlineNull => {
                // ArrayOrderInlineNull.decodeExtreme: every slot scanned,
                // nulls (a zero length) skipped
                let mut at = 0;
                let mut values = Vec::with_capacity(c as usize);
                for _ in 0..c {
                    let encoded = read_vint(blob, &mut at)? as usize;
                    if encoded == 0 {
                        continue;
                    }
                    values.push(take(blob, &mut at, encoded - 1)?);
                }
                Ok(extreme(values.into_iter(), max_mode).map(<[u8]>::to_vec))
            }
            // SeparateCount.decodeExtreme: the values sorted, the first the
            // minimum, the last the maximum
            Some(_) => {
                let mut at = 0;
                let len = read_vint(blob, &mut at)? as usize;
                let mut value = take(blob, &mut at, len)?;
                if max_mode {
                    while at < blob.len() {
                        let len = read_vint(blob, &mut at)? as usize;
                        value = take(blob, &mut at, len)?;
                    }
                }
                Ok(Some(value.to_vec()))
            }
        },
    }
}

/// The first minimum (or maximum) in unsigned byte order.
fn extreme<'a>(values: impl Iterator<Item = &'a [u8]>, max_mode: bool) -> Option<&'a [u8]> {
    let mut best: Option<&[u8]> = None;
    for v in values {
        let wins = match best {
            None => true,
            Some(b) if max_mode => v > b,
            Some(b) => v < b,
        };
        if wins {
            best = Some(v);
        }
    }
    best
}

fn take<'a>(blob: &'a [u8], at: &mut usize, len: usize) -> Result<&'a [u8], String> {
    let v = blob.get(*at..*at + len).ok_or("truncated binary doc values")?;
    *at += len;
    Ok(v)
}

fn read_vint(blob: &[u8], at: &mut usize) -> Result<u32, String> {
    let mut value = 0u32;
    let mut shift = 0;
    loop {
        let b = *blob.get(*at).ok_or("truncated binary doc values")?;
        *at += 1;
        value |= ((b & 0x7F) as u32) << shift;
        if b & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
        if shift > 28 {
            return Err("a malformed vint in binary doc values".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::columnar_string::encode_payload;

    #[test]
    fn keys_follow_each_framing() {
        let payload = params(false, BinaryDocValuesFormat::ColumnarPayload);
        let blob = encode_payload(&[Some(b"m"), None, Some(b"b"), Some(b"z")]);
        assert_eq!(key(&payload, &blob, None).unwrap(), Some(b"b".to_vec()));
        let max = params(true, BinaryDocValuesFormat::ColumnarPayload);
        assert_eq!(key(&max, &blob, None).unwrap(), Some(b"z".to_vec()));
        // no value at all: missing
        assert_eq!(key(&payload, &encode_payload(&[None, None]), None).unwrap(), None);
        // array order: [vint len+1][bytes] or a zero null, raw when alone
        let in_order = params(true, BinaryDocValuesFormat::ArrayOrderInlineNull);
        let blob = [3, b'q', b'r', 0, 2, b'a'];
        assert_eq!(key(&in_order, &blob, Some(3)).unwrap(), Some(b"qr".to_vec()));
        let min = params(false, BinaryDocValuesFormat::ArrayOrderInlineNull);
        assert_eq!(key(&min, &blob, Some(3)).unwrap(), Some(b"a".to_vec()));
        assert_eq!(key(&min, b"raw", Some(1)).unwrap(), Some(b"raw".to_vec()));
        assert_eq!(key(&min, b"raw", None).unwrap(), Some(b"raw".to_vec()));
        // separate count: [vint len][bytes] sorted
        let sep = params(true, BinaryDocValuesFormat::SeparateCount);
        assert_eq!(key(&sep, &[1, b'a', 2, b'b', b'c'], Some(2)).unwrap(), Some(b"bc".to_vec()));
        assert!(check(&[0, 4]).unwrap_err().contains("ordinal [4]"));
        assert_eq!(companion("f", &in_order).as_deref(), Some("f.counts"));
        assert_eq!(companion("f", &payload), None);
    }
}
