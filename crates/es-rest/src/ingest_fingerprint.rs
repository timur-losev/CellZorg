// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/ingest-common/src/main/java/org/elasticsearch/ingest/common/FingerprintProcessor.java
//   server/src/main/java/org/elasticsearch/common/hash/Murmur3Hasher.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The fingerprint processor: a hash (MD5, SHA-1, SHA-256, SHA-512 or
// MurmurHash3) over a salt and the values of fields, walked in a
// consistent order, base64 encoded.
//
// JVM artifacts: the thread-local Hasher, reset and fed piece by piece,
// and Murmur3Hasher's 16-byte remainder buffer; here the bytes are
// gathered and hashed at once, the same digest.

use std::cmp::Ordering;

use es_data::digest;
use es_data::json::{JVal, Node as JNode};
use es_data::time_series::murmur3_x64_128;
use es_index::errors::EsException;

use crate::ingest::{configuration_exception, read_boolean, read_optional_string, ConfigMap};
use crate::ingest_doc::{class_name, string_node, IngestDoc};
use crate::ingest_parse::{read_optional_list, string_list};
use crate::ingest_pipeline::Kind;
use crate::rest::has_text;

const TYPE: &str = "fingerprint";
const DELIMITER: u8 = 0;
const TRUE_BYTE: u8 = 1;
const FALSE_BYTE: u8 = 2;
/// Factory.SUPPORTED_DIGESTS
const SUPPORTED_DIGESTS: [&str; 5] = ["MD5", "SHA-1", "SHA-256", "SHA-512", "MurmurHash3"];

/// String.compareTo: by UTF-16 code units
fn java_compare(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

#[derive(Debug)]
pub(crate) struct FingerprintProcessor {
    /// the fields, sorted
    fields: Vec<String>,
    target_field: String,
    salt: Vec<u8>,
    method: &'static str,
    ignore_missing: bool,
}

/// FingerprintProcessor.Factory.create
pub(crate) fn create_fingerprint(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    // ConfigurationUtils.readList: required
    let Some(items) = read_optional_list(TYPE, tag, config, "fields")? else {
        return Err(configuration_exception(Some(TYPE), tag, Some("fields"), "required property is missing"));
    };
    let mut fields = string_list("fields", items)?;
    if fields.is_empty() {
        return Err(configuration_exception(Some(TYPE), tag, Some("fields"), "must specify at least one field"));
    }
    fields.sort_by(|a, b| java_compare(a, b));
    let target_field = read_optional_string(Some(TYPE), tag, config, "target_field")?.unwrap_or_else(|| "fingerprint".into());
    let salt = read_optional_string(Some(TYPE), tag, config, "salt")?.unwrap_or_default();
    let salt = if has_text(&salt) { salt.into_bytes() } else { Vec::new() };
    let method = read_optional_string(Some(TYPE), tag, config, "method")?.unwrap_or_else(|| "SHA-1".into());
    let Some(method) = SUPPORTED_DIGESTS.iter().copied().find(|m| *m == method) else {
        return Err(configuration_exception(
            Some(TYPE),
            tag,
            Some("method"),
            &format!("[{method}] must be one of the supported hash methods [{}]", SUPPORTED_DIGESTS.join(",")),
        ));
    };
    let ignore_missing = read_boolean(Some(TYPE), tag, config, "ignore_missing", false)?;
    Ok(Kind::Fingerprint(Box::new(FingerprintProcessor { fields, target_field, salt, method, ignore_missing })))
}

/// What the walk holds: a value, or a map's entry
enum Item {
    Value(JNode),
    Entry(String, JNode),
}

/// FingerprintProcessor.toBytes of a value that is no container
fn to_bytes(value: &JNode, out: &mut Vec<u8>) -> Result<(), EsException> {
    match &value.val {
        JVal::Str(s) => out.extend_from_slice(s.as_bytes()),
        JVal::Null => {}
        JVal::Bool(b) => out.push(if *b { TRUE_BYTE } else { FALSE_BYTE }),
        JVal::Num { raw, is_int: true } => match raw.parse::<i64>() {
            Ok(v) => match i32::try_from(v) {
                Ok(i) => out.extend_from_slice(&i.to_le_bytes()),
                Err(_) => out.extend_from_slice(&v.to_le_bytes()),
            },
            Err(_) => return Err(cannot_convert(value)),
        },
        JVal::Num { raw, is_int: false } => match raw.parse::<f64>() {
            Ok(d) => out.extend_from_slice(&d.to_bits().to_le_bytes()),
            Err(_) => return Err(cannot_convert(value)),
        },
        JVal::Arr(_) | JVal::Obj(_) => unreachable!("containers are walked"),
    }
    Ok(())
}

fn cannot_convert(value: &JNode) -> EsException {
    EsException::illegal_argument(format!("cannot convert object of type [{}] to bytes", class_name(value)))
}

impl FingerprintProcessor {
    pub(crate) fn processor_type(&self) -> &'static str {
        TYPE
    }

    pub(crate) fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        let mut bytes: Vec<u8> = self.salt.clone();
        // a stack: the first field on top
        let mut values: Vec<Item> = Vec::new();
        for field in self.fields.iter().rev() {
            match doc.get_field_value(field, true)? {
                None | Some(JNode { val: JVal::Null, .. }) => {
                    if self.ignore_missing {
                        continue;
                    }
                    return Err(EsException::illegal_argument(format!("missing field [{field}] when calculating fingerprint")));
                }
                Some(value) => values.push(Item::Value(value)),
            }
        }
        if values.is_empty() {
            return Ok(());
        }
        while let Some(item) = values.pop() {
            match item {
                Item::Entry(key, value) => {
                    bytes.push(DELIMITER);
                    bytes.extend_from_slice(key.as_bytes());
                    values.push(Item::Value(value));
                }
                Item::Value(JNode { val: JVal::Arr(list), .. }) => {
                    values.extend(list.into_iter().rev().map(Item::Value));
                }
                Item::Value(JNode { val: JVal::Obj(entries), .. }) => {
                    // the entries in key order
                    let mut entries = entries;
                    entries.sort_by(|(a, _), (b, _)| java_compare(a, b));
                    values.extend(entries.into_iter().rev().map(|(k, v)| Item::Entry(k, v)));
                }
                Item::Value(value) => {
                    bytes.push(DELIMITER);
                    to_bytes(&value, &mut bytes)?;
                }
            }
        }
        let hash: Vec<u8> = match self.method {
            "MD5" => digest::md5(&[&bytes]).to_vec(),
            "SHA-1" => digest::sha1(&[&bytes]).to_vec(),
            "SHA-256" => digest::sha256(&[&bytes]).to_vec(),
            "SHA-512" => digest::sha512(&[&bytes]).to_vec(),
            _ => {
                // Murmur3Hasher(0).digest: Hash128.getBytes, h1 then h2
                // big-endian
                let (h1, h2) = murmur3_x64_128(&bytes, 0);
                [h1.to_be_bytes(), h2.to_be_bytes()].concat()
            }
        };
        doc.set_field_value(&self.target_field, string_node(&digest::base64(&hash)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fingerprint(method: &'static str, salt: &str, fields: &[&str], source: &str) -> Result<String, EsException> {
        let source = es_data::json::parse(source.as_bytes()).unwrap();
        let mut doc = IngestDoc::new("i", Some("1"), -3, None, es_index::version_type::VersionType::Internal, source);
        let mut fields: Vec<String> = fields.iter().map(|f| f.to_string()).collect();
        fields.sort_by(|a, b| java_compare(a, b));
        let p = FingerprintProcessor { fields, target_field: "fp".into(), salt: salt.as_bytes().to_vec(), method, ignore_missing: false };
        p.execute(&mut doc)?;
        doc.get_field_string("fp", false).map(|s| s.unwrap())
    }

    #[test]
    fn vectors() {
        // the expectations of FingerprintProcessorTests
        let doc = r#"{"foo":"fooValue","bar":"barValue"}"#;
        assert_eq!(fingerprint("SHA-1", "", &["foo", "bar"], doc).unwrap(), "IgxzmZVknx4+Og/eUpvIlqH9PdI=");
        assert_eq!(fingerprint("SHA-1", "salt", &["foo"], r#"{"foo":"foo"}"#).unwrap(), "rWTTCYvRPQAzKXydmKwyC+//dmM=");
        // a map's entries hash in key order, whatever the source's order
        assert_eq!(
            fingerprint("SHA-256", "", &["m"], r#"{"m":{"b":[1,true],"a":null}}"#).unwrap(),
            fingerprint("SHA-256", "", &["m"], r#"{"m":{"a":null,"b":[1,true]}}"#).unwrap()
        );
        assert!(fingerprint("MD5", "", &["x"], doc).is_err());
    }
}
