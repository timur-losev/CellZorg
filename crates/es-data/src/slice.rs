// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/SliceIndexing.java (FIELD_NAME, SLICE_ALL, SLICE_KEY_FIELD_NAME,
//     SLICE_HASH_FIELD_NAME, sliceHash, encodeSliceKey, sliceFromKey, isReservedFieldName, validateUserSliceValue,
//     validateSliceRoutingRequirement, parseSearchPathSlice, toSearchSlice, validateAndResolveSliceRoutingRequirement)
//   server/src/main/java/org/elasticsearch/index/SliceSelection.java (fromSearchSlice, of)
//   server/src/main/java/org/elasticsearch/index/mapper/SliceIdFieldMapper.java (searchTerm, encodeCompoundId,
//     decodeCompoundId, stripSlice); index/mapper/Uid.java (encodeCompoundId, fromTerm)
//   server/src/main/java/org/elasticsearch/cluster/routing/Murmur3HashFunction.java (hash(String))
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Slice indexing (the slice_indexing feature flag, index.slice.enabled): a
// document is named by its id and its slice. The slice is the document's
// routing; the engine's uid is `id#slice`, and the `_id` field holds both
// that compound term and a slice-free search term (`id#`), so an ids query
// finds a document in any slice.

/// SliceIndexing.FIELD_NAME: the request parameter, path segment and
/// response field
pub const FIELD_NAME: &str = "_slice";
/// SliceIndexing.SLICE_ALL: "do not restrict to a slice" in searches
pub const SLICE_ALL: &str = "_all";
/// SliceIndexing.SLICE_KEY_FIELD_NAME: the sorted doc values field of the
/// key `BE32(hash) ++ utf8(slice)`, the index's leading sort
pub const SLICE_KEY_FIELD_NAME: &str = "_slice_key";
/// SliceIndexing.SLICE_HASH_FIELD_NAME: reserved, never written
pub const SLICE_HASH_FIELD_NAME: &str = "_slice_hash";

const MAX_SLICE_VALUE_LENGTH: usize = 128;
const DELIMITER: char = '#';

/// SliceIndexing.sliceHash(String): Murmur3HashFunction.hash (each UTF-16
/// unit as two little-endian bytes, seed 0), as unsigned.
pub fn slice_hash(slice: &str) -> u32 {
    let mut bytes = Vec::with_capacity(slice.len() * 2);
    for unit in slice.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    core_codec_lucene::string_helper::murmurhash3_x86_32(&bytes, 0) as u32
}

/// SliceIndexing.encodeSliceKey(String): the hash big-endian, then the
/// slice in UTF-8, so bytewise order is (unsigned hash, slice) order.
pub fn encode_slice_key(slice: &str) -> Vec<u8> {
    let mut key = Vec::with_capacity(4 + slice.len());
    key.extend_from_slice(&slice_hash(slice).to_be_bytes());
    key.extend_from_slice(slice.as_bytes());
    key
}

/// SliceIndexing.sliceFromKey
pub fn slice_from_key(key: &[u8]) -> String {
    String::from_utf8_lossy(&key[4.min(key.len())..]).into_owned()
}

/// SliceIndexing.isReservedFieldName
pub fn is_reserved_field_name(name: &str) -> bool {
    name == FIELD_NAME || name == SLICE_KEY_FIELD_NAME || name == SLICE_HASH_FIELD_NAME
}

/// The engine uid string of a document: `id#slice` (Uid.encodeCompoundId
/// before encodeId).
pub fn compound_id(id: &str, slice: &str) -> String {
    format!("{id}{DELIMITER}{slice}")
}

/// SliceIdFieldMapper.encodeCompoundId (Uid.encodeCompoundId): the uid of
/// `id#slice`.
pub fn encode_compound_id(id: &str, slice: &str) -> Vec<u8> {
    es_codec::uid::encode_id(&compound_id(id, slice))
}

/// SliceIdFieldMapper.searchTerm: the slice-free term ids and term queries
/// look for, the uid of `id#`.
pub fn search_term(id: &str) -> Vec<u8> {
    es_codec::uid::encode_id(&format!("{id}{DELIMITER}"))
}

/// Uid.fromTerm(term, true): (id, slice) of a compound uid string (split
/// at its last `#`); the whole string and no slice without one.
pub fn split_compound(compound: &str) -> (&str, Option<&str>) {
    match compound.rfind(DELIMITER) {
        Some(i) => (&compound[..i], Some(&compound[i + 1..])),
        None => (compound, None),
    }
}

/// SliceIndexing.validateUserSliceValue
pub fn validate_user_slice_value(slice: &str) -> Result<(), String> {
    if slice.is_empty() {
        return Err(format!("invalid [{FIELD_NAME}] value: value must be non-empty"));
    }
    // String.length(): UTF-16 units
    let length = slice.encode_utf16().count();
    if length > MAX_SLICE_VALUE_LENGTH {
        return Err(format!("invalid [{FIELD_NAME}] value [{slice}]: length [{length}] exceeds max [{MAX_SLICE_VALUE_LENGTH}]"));
    }
    if slice == SLICE_ALL {
        return Err(format!("invalid [{FIELD_NAME}] value [{slice}]: value is reserved"));
    }
    // [a-zA-Z0-9](?:[a-zA-Z0-9._:-]*[a-zA-Z0-9])?
    let bytes = slice.as_bytes();
    let edge = |b: u8| b.is_ascii_alphanumeric();
    let inner = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-');
    let valid = slice.is_ascii() && edge(bytes[0]) && edge(bytes[bytes.len() - 1]) && bytes.iter().all(|&b| inner(b));
    if !valid {
        return Err(format!(
            "invalid [{FIELD_NAME}] value [{slice}]: only [a-zA-Z0-9._:-] are allowed and max length is [{MAX_SLICE_VALUE_LENGTH}]"
        ));
    }
    Ok(())
}

/// SliceIndexing.validateSliceRoutingRequirement: a slice-enabled target
/// takes `_slice` and no `routing`; another refuses `_slice`.
pub fn validate_slice_routing_requirement(
    slice_enabled: bool,
    routing_from_slice: bool,
    routing: Option<&str>,
    request_description: &str,
    target: &str,
) -> Result<(), String> {
    if !slice_enabled && routing_from_slice {
        return Err(format!(
            "[{FIELD_NAME}] is not allowed when [index.slice.enabled] is false for {request_description} targeting [{target}]"
        ));
    }
    if slice_enabled && !routing_from_slice {
        if routing.is_some() {
            return Err(format!(
                "[routing] is not allowed when [index.slice.enabled] is true for {request_description} targeting [{target}], \
                 use [{FIELD_NAME}] instead"
            ));
        }
        return Err(format!("[{FIELD_NAME}] is required when [index.slice.enabled] is true for {request_description} targeting [{target}]"));
    }
    Ok(())
}

/// SliceIndexing.validateAndResolveSliceRoutingRequirement: a routing (not
/// from a slice) is refused when a slice-enabled index is searched. A
/// `_slice` is accepted when none is: such an index holds no document of
/// any slice.
pub fn validate_and_resolve_slice_routing_requirement(
    any_slice_enabled: bool,
    routing_from_slice: bool,
    routing: Option<&str>,
    request_description: &str,
    target: &str,
) -> Result<(), String> {
    if any_slice_enabled && !routing_from_slice && routing.is_some() {
        return Err(format!(
            "[routing] is not allowed when [index.slice.enabled] is true for {request_description} targeting [{target}], \
             use [{FIELD_NAME}] instead"
        ));
    }
    Ok(())
}

/// SliceIndexing.toSearchSlice: the slice form a shard request carries
/// (None: no slice requested; `_all`: every slice; else the slices).
pub fn to_search_slice(routing: Option<&str>, routing_from_slice: bool) -> Option<String> {
    match routing_from_slice {
        false => None,
        true => Some(routing.unwrap_or(SLICE_ALL).to_string()),
    }
}

/// SliceSelection.fromSearchSlice, reduced to what a shard filters by: the
/// named slices (duplicates dropped, first occurrence kept), or None when
/// the request is not restricted to named slices.
pub fn restricted_slices(search_slice: Option<&str>) -> Result<Option<Vec<String>>, String> {
    let Some(value) = search_slice else {
        return Ok(None);
    };
    if value.trim() == SLICE_ALL {
        return Ok(None);
    }
    // SliceSelection.of over Strings.splitStringByCommaToArray
    let mut names: Vec<String> = Vec::new();
    for name in split_by_comma(value) {
        let name = name.trim();
        if name.is_empty() {
            return Err(format!("[{FIELD_NAME}] cannot be blank"));
        }
        if name == SLICE_ALL {
            return Err(format!("[{FIELD_NAME}] value [{SLICE_ALL}] cannot be combined with other slices"));
        }
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    if names.is_empty() {
        return Err(format!("[{FIELD_NAME}] cannot be blank"));
    }
    Ok(Some(names))
}

/// Strings.splitStringByCommaToArray: String.split(","), which keeps
/// leading and inner empty tokens, drops the trailing ones and trims none.
pub fn split_by_comma(value: &str) -> Vec<&str> {
    let mut tokens: Vec<&str> = value.split(',').collect();
    while tokens.last() == Some(&"") {
        tokens.pop();
    }
    tokens
}

/// SliceIndexing.parseSearchPathSlice: None for `_all` (no restriction),
/// else the slices joined by commas, each validated.
pub fn parse_search_slice(value: &str) -> Result<Option<String>, String> {
    if value == SLICE_ALL {
        return Ok(None);
    }
    let slices = split_by_comma(value);
    if slices.is_empty() {
        return Err(format!("invalid [{FIELD_NAME}] value: value must be non-empty"));
    }
    for s in &slices {
        validate_user_slice_value(s)?;
    }
    Ok(Some(slices.join(",")))
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn search_slices() {
        assert_eq!(to_search_slice(None, true).as_deref(), Some("_all"));
        assert_eq!(to_search_slice(Some("a"), false), None);
        assert_eq!(restricted_slices(Some("_all")), Ok(None));
        assert_eq!(restricted_slices(Some("a,b,a")), Ok(Some(vec!["a".to_string(), "b".to_string()])));
        assert!(restricted_slices(Some("a,_all")).is_err());
        assert_eq!(parse_search_slice("a,b,"), Ok(Some("a,b".to_string())));
        assert!(parse_search_slice(" ").unwrap_err().contains("only [a-zA-Z0-9._:-] are allowed"));
        assert!(parse_search_slice(",").unwrap_err().contains("must be non-empty"));
        assert!(validate_and_resolve_slice_routing_requirement(true, false, Some("r"), "search request", "i").is_err());
        assert!(validate_and_resolve_slice_routing_requirement(false, false, Some("r"), "search request", "i").is_ok());
    }

    #[test]
    fn slice_values_and_keys() {
        assert_eq!(validate_user_slice_value("a"), Ok(()));
        assert_eq!(validate_user_slice_value("a.b_c:d-e9"), Ok(()));
        assert_eq!(
            validate_user_slice_value("a#b").unwrap_err(),
            "invalid [_slice] value [a#b]: only [a-zA-Z0-9._:-] are allowed and max length is [128]"
        );
        assert!(validate_user_slice_value("-a").is_err());
        assert_eq!(validate_user_slice_value("_all").unwrap_err(), "invalid [_slice] value [_all]: value is reserved");
        assert_eq!(validate_user_slice_value("").unwrap_err(), "invalid [_slice] value: value must be non-empty");
        let long = "a".repeat(129);
        assert_eq!(validate_user_slice_value(&long).unwrap_err(), format!("invalid [_slice] value [{long}]: length [129] exceeds max [128]"));
        let key = encode_slice_key("a");
        assert_eq!(&key[4..], b"a");
        assert_eq!(slice_from_key(&key), "a");
        assert_eq!(split_compound("x#y#a"), ("x#y", Some("a")));
        assert_eq!(parse_search_slice("_all"), Ok(None));
        assert_eq!(parse_search_slice("a,b"), Ok(Some("a,b".into())));
        // String.split: the tokens are not trimmed
        assert!(parse_search_slice("a, b").is_err());
    }
}
