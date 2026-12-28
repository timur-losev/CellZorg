// SPDX-License-Identifier: AGPL-3.0-only
// Method: original.
// Fixtures: written by Elasticsearch 9.6.0's elasticsearch-keystore tool.
//
// Keystores Elasticsearch's own tool wrote (`create -p`, then `add` of a
// string setting; and `create`, then two `add`s) are read and decrypted;
// saved again, they read back with the same settings.

use std::path::Path;

use es_data::keystore::{KeyStore, CURRENT_VERSION};

const PASSWORD: &[u8] = include_bytes!("keystore/es-password.keystore.bin");
const PLAIN: &[u8] = include_bytes!("keystore/es-plain.keystore.bin");

#[test]
fn reads_a_password_protected_keystore_elasticsearch_wrote() {
    let path = Path::new("elasticsearch.keystore");
    let mut ks = KeyStore::read(PASSWORD, path).unwrap();
    assert!(ks.has_password());
    assert_eq!(ks.format_version(), CURRENT_VERSION);
    let e = KeyStore::read(PASSWORD, path).unwrap().decrypt("").unwrap_err();
    assert_eq!(e.error_type, "security_exception");
    assert_eq!(e.reason.as_deref(), Some("Provided keystore password was incorrect"));
    let cause = e.cause.unwrap();
    assert_eq!(cause.error_type, "i_o_exception");
    assert_eq!(cause.reason.as_deref(), Some("javax.crypto.AEADBadTagException: Tag mismatch"));
    assert_eq!(cause.cause.unwrap().error_type, "a_e_a_d_bad_tag_exception");
    ks.decrypt("pa55-word").unwrap();
    assert_eq!(ks.setting_names(), vec!["keystore.seed", "reindex.ssl.secure_key_passphrase"]);
    assert_eq!(ks.get_string("reindex.ssl.secure_key_passphrase").as_deref(), Some("hunter2"));
    assert_eq!(ks.get_string("keystore.seed").unwrap().len(), 20);
    // written again, with another password
    let bytes = ks.to_file_bytes("other").unwrap();
    let mut back = KeyStore::read(&bytes, path).unwrap();
    back.decrypt("other").unwrap();
    assert_eq!(back.get_string("reindex.ssl.secure_key_passphrase").as_deref(), Some("hunter2"));
    assert_eq!(back.sha256_digest("keystore.seed"), ks.sha256_digest("keystore.seed"));
}

#[test]
fn reads_a_keystore_without_password_elasticsearch_wrote() {
    let mut ks = KeyStore::read(PLAIN, Path::new("elasticsearch.keystore")).unwrap();
    assert!(!ks.has_password());
    ks.decrypt("").unwrap();
    assert_eq!(ks.setting_names(), vec!["cluster.remote.c1.credentials", "keystore.seed", "zz.unknown.thing"]);
    assert_eq!(ks.get_string("zz.unknown.thing").as_deref(), Some("v1"));
    assert_eq!(es_data::keystore::unsupported_secure_settings(&ks), vec!["cluster.remote.c1.credentials", "zz.unknown.thing"]);
}
