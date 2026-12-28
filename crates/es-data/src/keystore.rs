// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   common/settings/KeyStoreWrapper.java (the file format, load, decrypt,
//     encrypt, save, create, bootstrap, upgrade, the bootstrap seed, the
//     setting name pattern, the entries and their SHA-256 digests)
// and, of apache/lucene releases/lucene/10.5.2 (Apache-2.0, notice in
// THIRD_PARTY_LICENSES.md), the messages of CodecUtil.checkHeader and
// checkFooter, IndexFormatTooOldException and IndexFormatTooNewException,
// CorruptIndexException.
//
// The node's keystore, `<config>/elasticsearch.keystore`: a Lucene codec
// header ("elasticsearch.keystore", format version 3 to 7), a byte saying
// whether it has a password, the length of the data, the data, a codec
// footer. The data holds a salt, an IV and the encrypted entries; the key
// is PBKDF2-HMAC-SHA512 of the password over the salt (10,000 iterations
// before format 6, 210,000 since; 128-bit keys before format 7, 256-bit
// since), the cipher AES-GCM with a 128-bit tag and the salt as associated
// data. The entries are written by the JDK's data streams (cr-java-io):
// their count, then each setting's name and bytes. Formats before 5
// wrote the lengths of the data big-endian; format 3 also wrote each
// entry's type. A keystore is always saved in the current format.
//
// JVM artifacts: the SetOnce of the entries and the closed flag (a
// keystore is loaded, then owned); the char arrays zeroed after use
// (entries are zeroed when the keystore is dropped).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use cr_java_io::crypto;
use cr_java_io::data::{DataInput, DataOutput};
use cr_java_io::JavaException;

pub const KEYSTORE_FILENAME: &str = "elasticsearch.keystore";
/// The prompt for the keystore's password.
pub const PROMPT: &str = "Enter password for the elasticsearch keystore : ";

const MIN_FORMAT_VERSION: i32 = 3;
const V3_VERSION: i32 = 3;
/// The version where the Lucene directory API changed from BE to LE.
const LE_VERSION: i32 = 5;
const HIGHER_KDF_ITERATION_COUNT_VERSION: i32 = 6;
const CIPHER_KEY_BITS_256_VERSION: i32 = 7;
pub const CURRENT_VERSION: i32 = CIPHER_KEY_BITS_256_VERSION;
const KDF_ITERS: i32 = 210_000;
const CIPHER_KEY_BITS: i32 = 256;

/// The bootstrap seed every keystore holds (SEED_SETTING).
pub const SEED_SETTING: &str = "keystore.seed";
const SEED_CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789~!@#$%^&*-_=+?";

const CODEC_MAGIC: i32 = 0x3fd7_6c17;
const FOOTER_MAGIC: i32 = !CODEC_MAGIC;
const FOOTER_LENGTH: usize = 16;

/// A Java exception and its causes, as the REST layer renders a throwable:
/// the type in Elasticsearch's underscore case, the message (None for a
/// null one).
#[derive(Debug, Clone, PartialEq)]
pub struct KeystoreException {
    pub error_type: String,
    pub reason: Option<String>,
    pub cause: Option<Box<KeystoreException>>,
}

impl KeystoreException {
    fn new(error_type: &str, reason: impl Into<String>) -> Self {
        KeystoreException { error_type: error_type.to_string(), reason: Some(reason.into()), cause: None }
    }

    fn with_cause(mut self, cause: KeystoreException) -> Self {
        self.cause = Some(Box::new(cause));
        self
    }

    fn security(reason: &str) -> Self {
        Self::new("security_exception", reason)
    }

    fn corrupted() -> Self {
        Self::security("Keystore has been corrupted or tampered with")
    }

    /// A JDK exception (cr-java-io names its simple class).
    pub fn from_java(e: &JavaException) -> Self {
        KeystoreException {
            error_type: underscore_case(e.class),
            reason: e.message.clone(),
            cause: e.cause.as_deref().map(|c| Box::new(Self::from_java(c))),
        }
    }

    fn io(e: &std::io::Error, path: &Path) -> Self {
        let display = path.display().to_string();
        match e.kind() {
            // NoSuchFileException, AccessDeniedException: the path as their message
            std::io::ErrorKind::NotFound => Self::new("no_such_file_exception", display),
            std::io::ErrorKind::PermissionDenied => Self::new("access_denied_exception", display),
            _ => Self::new("i_o_exception", e.to_string()),
        }
    }
}

impl std::fmt::Display for KeystoreException {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.reason {
            Some(r) => write!(f, "{}: {r}", self.error_type),
            None => write!(f, "{}", self.error_type),
        }
    }
}

impl std::error::Error for KeystoreException {}

/// ElasticsearchException.getExceptionName of a JDK class: its simple name
/// in underscore case (an underscore before each upper-case letter but
/// the first).
fn underscore_case(simple_name: &str) -> String {
    let mut out = String::with_capacity(simple_name.len() + 8);
    for (i, c) in simple_name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// An entry: its bytes, opaque, and their SHA-256 digest.
struct Entry {
    bytes: Vec<u8>,
    sha256: [u8; 32],
}

impl Entry {
    fn new(bytes: Vec<u8>) -> Entry {
        let sha256 = crate::digest::sha256(&[&bytes]);
        Entry { bytes, sha256 }
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.bytes.iter_mut().for_each(|b| *b = 0);
    }
}

/// A keystore: read from its file and not yet decrypted, or decrypted
/// (or created) with its entries.
pub struct KeyStore {
    format_version: i32,
    has_password: bool,
    data_bytes: Option<Vec<u8>>,
    entries: Option<BTreeMap<String, Entry>>,
}

/// The keystore's path in a config directory.
pub fn keystore_path(config_dir: &Path) -> PathBuf {
    config_dir.join(KEYSTORE_FILENAME)
}

/// The resource a Lucene exception names: the checksum input over the
/// file the keystore was opened from.
fn resource(path: &Path) -> String {
    format!("BufferedChecksumIndexInput(NIOFSIndexInput(path=\"{}\"))", path.display())
}

fn corrupt_index(message: String, path: &Path) -> KeystoreException {
    KeystoreException::new("corrupt_index_exception", format!("{message} (resource={})", resource(path)))
}

fn read_past_eof(path: &Path) -> KeystoreException {
    KeystoreException::new("e_o_f_exception", format!("read past EOF: {}", resource(path)))
}

/// The file's bytes read in order, as the checksum input reads them.
struct FileInput<'a> {
    bytes: &'a [u8],
    pos: usize,
    path: &'a Path,
}

impl<'a> FileInput<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], KeystoreException> {
        if self.bytes.len() - self.pos < n {
            return Err(read_past_eof(self.path));
        }
        let out = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(out)
    }

    fn be_int(&mut self) -> Result<i32, KeystoreException> {
        Ok(i32::from_be_bytes(self.take(4)?.try_into().expect("four bytes")))
    }

    fn le_int(&mut self) -> Result<i32, KeystoreException> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().expect("four bytes")))
    }

    fn vint(&mut self) -> Result<i32, KeystoreException> {
        let mut v: u32 = 0;
        for shift in (0..35).step_by(7) {
            let b = self.take(1)?[0];
            v |= ((b & 0x7f) as u32) << shift;
            if b & 0x80 == 0 {
                return Ok(v as i32);
            }
        }
        Err(corrupt_index("Invalid vInt detected (too many bits)".to_string(), self.path))
    }

    /// DataInput.readString: a vint length, then UTF-8.
    fn string(&mut self) -> Result<String, KeystoreException> {
        let len = self.vint()?;
        if len < 0 {
            return Err(KeystoreException::new("negative_array_size_exception", len.to_string()));
        }
        Ok(String::from_utf8_lossy(self.take(len as usize)?).into_owned())
    }

    /// CodecUtil.checkHeader with the keystore's codec name, then the
    /// messages KeyStoreWrapper.load gives a too old or too new format.
    fn check_header(&mut self) -> Result<i32, KeystoreException> {
        let actual = self.be_int()?;
        if actual != CODEC_MAGIC {
            return Err(corrupt_index(
                format!("codec header mismatch: actual header={actual} vs expected header={CODEC_MAGIC}"),
                self.path,
            ));
        }
        let codec = self.string()?;
        if codec != KEYSTORE_FILENAME {
            return Err(corrupt_index(
                format!("codec mismatch: actual codec={codec} vs expected codec={KEYSTORE_FILENAME}"),
                self.path,
            ));
        }
        let version = self.be_int()?;
        let res = resource(self.path);
        if version < MIN_FORMAT_VERSION {
            let lucene = KeystoreException::new(
                "index_format_too_old_exception",
                format!(
                    "Format version is not supported (resource {res}): {version} (needs to be between \
                     {MIN_FORMAT_VERSION} and {CURRENT_VERSION}). This version of Lucene only supports indexes \
                     created with release 9.0 and later."
                ),
            );
            return Err(KeystoreException::new(
                "illegal_state_exception",
                format!(
                    "The Elasticsearch keystore [{}] format is too old. You should delete and recreate it in order to upgrade.",
                    self.path.display()
                ),
            )
            .with_cause(lucene));
        }
        if version > CURRENT_VERSION {
            let lucene = KeystoreException::new(
                "index_format_too_new_exception",
                format!(
                    "Format version is not supported (resource {res}): {version} (needs to be between \
                     {MIN_FORMAT_VERSION} and {CURRENT_VERSION})"
                ),
            );
            return Err(KeystoreException::new(
                "illegal_state_exception",
                format!(
                    "The Elasticsearch keystore [{}] format is too new. Are you trying to downgrade? You should delete \
                     and recreate it in order to downgrade.",
                    self.path.display()
                ),
            )
            .with_cause(lucene));
        }
        Ok(version)
    }

    /// CodecUtil.checkFooter: the footer right after what was read, its
    /// magic, algorithm and the CRC-32 of everything before the checksum.
    fn check_footer(&mut self) -> Result<(), KeystoreException> {
        let remaining = self.bytes.len() - self.pos;
        if remaining != FOOTER_LENGTH {
            let how = if remaining < FOOTER_LENGTH { "truncated" } else { "extended" };
            return Err(corrupt_index(
                format!(
                    "misplaced codec footer (file {how}?): remaining={remaining}, expected={FOOTER_LENGTH}, fp={}",
                    self.pos
                ),
                self.path,
            ));
        }
        let magic = self.be_int()?;
        if magic != FOOTER_MAGIC {
            return Err(corrupt_index(
                format!("codec footer mismatch (file truncated?): actual footer={magic} vs expected footer={FOOTER_MAGIC}"),
                self.path,
            ));
        }
        let algorithm = self.be_int()?;
        if algorithm != 0 {
            return Err(corrupt_index(format!("codec footer mismatch: unknown algorithmID: {algorithm}"), self.path));
        }
        let actual = crc32fast::hash(&self.bytes[..self.pos]) as i64;
        let expected = i64::from_be_bytes(self.take(8)?.try_into().expect("eight bytes"));
        if expected as u64 & 0xFFFF_FFFF_0000_0000 != 0 {
            return Err(corrupt_index(format!("Illegal CRC-32 checksum: {expected}"), self.path));
        }
        if expected != actual {
            return Err(corrupt_index(
                format!("checksum failed (hardware problem?) : expected={expected:x} actual={actual:x}"),
                self.path,
            ));
        }
        Ok(())
    }
}

/// The key derivation's iterations of a format (10,000 before format 6).
fn kdf_iteration_count(format_version: i32) -> i32 {
    if format_version < HIGHER_KDF_ITERATION_COUNT_VERSION {
        10_000
    } else {
        KDF_ITERS
    }
}

/// The cipher's key bits of a format (128 before format 7).
fn cipher_key_bits(format_version: i32) -> i32 {
    if format_version < CIPHER_KEY_BITS_256_VERSION {
        128
    } else {
        CIPHER_KEY_BITS
    }
}

/// The bytes of a secure random source.
fn secure_random(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("the operating system's random source");
    b
}

/// SecureRandom.nextInt(bound): uniform below a bound, by rejection.
fn secure_random_below(bound: u32) -> u32 {
    let zone = u32::MAX - (u32::MAX % bound);
    loop {
        let v = u32::from_le_bytes(secure_random(4).try_into().expect("four bytes"));
        if v < zone {
            return v % bound;
        }
    }
}

/// ALLOWED_SETTING_NAME: `[A-Za-z0-9_\-.]+`.
pub fn validate_setting_name(setting: &str) -> Result<(), KeystoreException> {
    let ok = !setting.is_empty() && setting.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    if ok {
        Ok(())
    } else {
        Err(KeystoreException::new(
            "illegal_argument_exception",
            format!("Setting name [{setting}] does not match the allowed setting name pattern [[A-Za-z0-9_\\-.]+]"),
        ))
    }
}

impl KeyStore {
    /// KeyStoreWrapper.create: a new keystore in the current format, with
    /// the bootstrap seed.
    pub fn create() -> KeyStore {
        let mut ks = KeyStore {
            format_version: CURRENT_VERSION,
            has_password: false,
            data_bytes: None,
            entries: Some(BTreeMap::new()),
        };
        ks.add_bootstrap_seed();
        ks
    }

    /// addBootstrapSeed: 20 characters drawn from the seed characters.
    fn add_bootstrap_seed(&mut self) {
        let seed: String =
            (0..20).map(|_| SEED_CHARS[secure_random_below(SEED_CHARS.len() as u32) as usize] as char).collect();
        self.set_string(SEED_SETTING, &seed).expect("the seed setting's name is allowed");
    }

    /// KeyStoreWrapper.load: the keystore of a config directory, None when
    /// it has none. Read, not decrypted.
    pub fn load(config_dir: &Path) -> Result<Option<KeyStore>, KeystoreException> {
        let path = keystore_path(config_dir);
        if !path.exists() {
            return Ok(None);
        }
        let bytes = std::fs::read(&path).map_err(|e| KeystoreException::io(&e, &path))?;
        Self::read(&bytes, &path).map(Some)
    }

    /// The keystore of a file's bytes (`path` names it in errors).
    pub fn read(bytes: &[u8], path: &Path) -> Result<KeyStore, KeystoreException> {
        let mut input = FileInput { bytes, pos: 0, path };
        let format_version = input.check_header()?;
        let has_password_byte = input.take(1)?[0];
        let has_password = has_password_byte == 1;
        if !has_password && has_password_byte != 0 {
            return Err(KeystoreException::new(
                "illegal_state_exception",
                format!("hasPassword boolean is corrupt: {has_password_byte:02x}"),
            ));
        }
        let data_bytes_len = if format_version < LE_VERSION { input.be_int()? } else { input.le_int()? };
        if data_bytes_len < 0 {
            return Err(KeystoreException::new("negative_array_size_exception", data_bytes_len.to_string()));
        }
        let data_bytes = input.take(data_bytes_len as usize)?.to_vec();
        input.check_footer()?;
        Ok(KeyStore { format_version, has_password, data_bytes: Some(data_bytes), entries: None })
    }

    pub fn format_version(&self) -> i32 {
        self.format_version
    }

    /// Whether decrypting it takes a non-empty password.
    pub fn has_password(&self) -> bool {
        self.has_password
    }

    pub fn is_loaded(&self) -> bool {
        self.entries.is_some()
    }

    /// KeyStoreWrapper.decrypt: the entries, with the password given.
    pub fn decrypt(&mut self, password: &str) -> Result<(), KeystoreException> {
        if self.entries.is_some() {
            return Err(KeystoreException::new("illegal_state_exception", "Keystore has already been decrypted"));
        }
        let data = self.data_bytes.as_deref().unwrap_or_default();
        // the salt, the IV and the encrypted bytes, their lengths big-endian
        // before format 5 (ByteArrayDataInput, reversed for old formats)
        let mut pos = 0usize;
        let big_endian = self.format_version < LE_VERSION;
        let mut read_array = || -> Result<Vec<u8>, KeystoreException> {
            let oob = |what: String| KeystoreException::corrupted().with_cause(KeystoreException::new("array_index_out_of_bounds_exception", what));
            if data.len() - pos < 4 {
                return Err(oob(format!("Index {} out of bounds for length {}", data.len(), data.len())));
            }
            let raw: [u8; 4] = data[pos..pos + 4].try_into().expect("four bytes");
            pos += 4;
            let len = if big_endian { i32::from_be_bytes(raw) } else { i32::from_le_bytes(raw) };
            if len < 0 {
                return Err(KeystoreException::new("negative_array_size_exception", len.to_string()));
            }
            let len = len as usize;
            if data.len() - pos < len {
                return Err(oob(format!(
                    "arraycopy: last source index {} out of bounds for byte[{}]",
                    pos + len,
                    data.len()
                )));
            }
            let out = data[pos..pos + len].to_vec();
            pos += len;
            Ok(out)
        };
        let salt = read_array()?;
        let iv = read_array()?;
        let encrypted = read_array()?;
        if pos != data.len() {
            return Err(KeystoreException::corrupted());
        }
        let key = crypto::pbkdf2_hmac_sha512(
            password,
            &salt,
            kdf_iteration_count(self.format_version),
            cipher_key_bits(self.format_version),
        )
        .map_err(|e| KeystoreException::from_java(&e))?;
        // the entries, read through the cipher's stream: a tag mismatch is
        // a wrong password, any other failure a corruption
        let plain = match crypto::aes_gcm_decrypt_stream(&key, &iv, &salt, &encrypted) {
            Ok(p) => p,
            Err(e) => {
                let base = if e.cause.as_deref().is_some_and(|c| c.class == "AEADBadTagException") {
                    KeystoreException::security("Provided keystore password was incorrect")
                } else {
                    KeystoreException::corrupted()
                };
                return Err(base.with_cause(KeystoreException::from_java(&e)));
            }
        };
        let mut input = DataInput::new(&plain);
        let corrupted = |e: JavaException| KeystoreException::corrupted().with_cause(KeystoreException::from_java(&e));
        let mut entries = BTreeMap::new();
        let mut num_entries = input.read_int().map_err(corrupted)?;
        while num_entries > 0 {
            num_entries -= 1;
            let setting = input.read_utf().map_err(corrupted)?;
            if self.format_version == V3_VERSION {
                // legacy: the entry's type
                input.read_utf().map_err(corrupted)?;
            }
            let entry_size = input.read_int().map_err(corrupted)?;
            if entry_size < 0 {
                return Err(KeystoreException::new("negative_array_size_exception", entry_size.to_string()));
            }
            let bytes = input.read_fully(entry_size as usize).map_err(corrupted)?.to_vec();
            entries.insert(setting, Entry::new(bytes));
        }
        if input.read().is_some() {
            return Err(KeystoreException::corrupted());
        }
        self.entries = Some(entries);
        Ok(())
    }

    /// KeyStoreWrapper.encrypt: the entries, encrypted.
    fn encrypt(&self, password: &str, salt: &[u8], iv: &[u8; 12]) -> Result<Vec<u8>, KeystoreException> {
        let entries = self.entries.as_ref().expect("a loaded keystore");
        let mut out = DataOutput::new();
        out.write_int(entries.len() as i32);
        for (name, entry) in entries {
            out.write_utf(name).map_err(|e| KeystoreException::from_java(&e))?;
            out.write_int(entry.bytes.len() as i32);
            out.write(&entry.bytes);
        }
        let key = crypto::pbkdf2_hmac_sha512(password, salt, kdf_iteration_count(CURRENT_VERSION), cipher_key_bits(CURRENT_VERSION))
            .map_err(|e| KeystoreException::from_java(&e))?;
        crypto::aes_gcm_encrypt(&key, iv, salt, &out.into_bytes()).map_err(|e| KeystoreException::from_java(&e))
    }

    /// The file's bytes in the current format, encrypted with a fresh
    /// 64-byte salt and 12-byte IV.
    pub fn to_file_bytes(&self, password: &str) -> Result<Vec<u8>, KeystoreException> {
        let salt = secure_random(64);
        let iv: [u8; 12] = secure_random(12).try_into().expect("twelve bytes");
        let encrypted = self.encrypt(password, &salt, &iv)?;
        let mut out = Vec::with_capacity(encrypted.len() + 128);
        // CodecUtil.writeHeader
        out.extend_from_slice(&CODEC_MAGIC.to_be_bytes());
        out.push(KEYSTORE_FILENAME.len() as u8);
        out.extend_from_slice(KEYSTORE_FILENAME.as_bytes());
        out.extend_from_slice(&CURRENT_VERSION.to_be_bytes());
        out.push(if password.is_empty() { 0 } else { 1 });
        let data_len = 4 + salt.len() + 4 + iv.len() + 4 + encrypted.len();
        out.extend_from_slice(&(data_len as i32).to_le_bytes());
        for part in [&salt[..], &iv[..], &encrypted[..]] {
            out.extend_from_slice(&(part.len() as i32).to_le_bytes());
            out.extend_from_slice(part);
        }
        // CodecUtil.writeFooter
        out.extend_from_slice(&FOOTER_MAGIC.to_be_bytes());
        out.extend_from_slice(&0i32.to_be_bytes());
        let crc = crc32fast::hash(&out) as i64;
        out.extend_from_slice(&crc.to_be_bytes());
        Ok(out)
    }

    /// KeyStoreWrapper.save: written to `elasticsearch.keystore.tmp`, then
    /// moved over the keystore. On Unix the file is made rw-rw---- and a
    /// keystore of another owner is not replaced.
    pub fn save(&self, config_dir: &Path, password: &str) -> Result<(), KeystoreException> {
        let tmp = config_dir.join(format!("{KEYSTORE_FILENAME}.tmp"));
        let target = keystore_path(config_dir);
        let bytes = self.to_file_bytes(password)?;
        if let Err(e) = std::fs::write(&tmp, &bytes) {
            let _ = std::fs::remove_file(&tmp);
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                return Err(KeystoreException::new(
                    "user_exception",
                    format!(
                        "unable to create temporary keystore at [{}], write permissions required for [{}] or run \
                         [elasticsearch-keystore upgrade]",
                        tmp.display(),
                        config_dir.display()
                    ),
                ));
            }
            return Err(KeystoreException::io(&e, &tmp));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            let check = (|| -> Result<(), KeystoreException> {
                if let (Ok(old), Ok(new)) = (std::fs::symlink_metadata(&target), std::fs::symlink_metadata(&tmp)) {
                    if old.uid() != new.uid() {
                        return Err(KeystoreException::new(
                            "user_exception",
                            format!(
                                "will not overwrite keystore at [{}], because this incurs changing the file owner",
                                target.display()
                            ),
                        ));
                    }
                }
                std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o660))
                    .map_err(|e| KeystoreException::io(&e, &tmp))
            })();
            if let Err(e) = check {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
        }
        if let Err(e) = std::fs::rename(&tmp, &target) {
            let _ = std::fs::remove_file(&tmp);
            return Err(KeystoreException::io(&e, &target));
        }
        Ok(())
    }

    /// KeyStoreWrapper.upgrade: saved again in the current format, or when
    /// it lacks the bootstrap seed (which it then gets).
    pub fn upgrade(&mut self, config_dir: &Path, password: &str) -> Result<(), KeystoreException> {
        let has_seed = self.entries.as_ref().is_some_and(|e| e.contains_key(SEED_SETTING));
        if self.format_version == CURRENT_VERSION && has_seed {
            return Ok(());
        }
        if !has_seed {
            self.add_bootstrap_seed();
        }
        self.save(config_dir, password)
    }

    /// KeyStoreWrapper.bootstrap: the config directory's keystore,
    /// decrypted (with the password `password` gives, when it has one) and
    /// upgraded; a new one, saved without a password, when there is none.
    pub fn bootstrap(
        config_dir: &Path,
        password: impl FnOnce() -> Result<String, KeystoreException>,
    ) -> Result<KeyStore, KeystoreException> {
        match Self::load(config_dir)? {
            None => {
                let ks = KeyStore::create();
                ks.save(config_dir, "")?;
                Ok(ks)
            }
            Some(mut ks) => {
                let password = if ks.has_password() { password()? } else { String::new() };
                ks.decrypt(&password)?;
                ks.upgrade(config_dir, &password)?;
                Ok(ks)
            }
        }
    }

    /// The settings it holds, sorted.
    pub fn setting_names(&self) -> Vec<&str> {
        self.entries.as_ref().map(|e| e.keys().map(String::as_str).collect()).unwrap_or_default()
    }

    /// getString: an entry's bytes decoded as UTF-8.
    pub fn get_string(&self, setting: &str) -> Option<String> {
        let entry = self.entries.as_ref()?.get(setting)?;
        Some(String::from_utf8_lossy(&entry.bytes).into_owned())
    }

    /// getFile: an entry's bytes.
    pub fn get_file(&self, setting: &str) -> Option<&[u8]> {
        self.entries.as_ref()?.get(setting).map(|e| e.bytes.as_slice())
    }

    /// getSHA256Digest: the digest of an entry's bytes.
    pub fn sha256_digest(&self, setting: &str) -> Option<[u8; 32]> {
        self.entries.as_ref()?.get(setting).map(|e| e.sha256)
    }

    /// setString: an entry of a string's UTF-8 bytes.
    pub fn set_string(&mut self, setting: &str, value: &str) -> Result<(), KeystoreException> {
        self.set_file(setting, value.as_bytes())
    }

    /// setFile: an entry of bytes.
    pub fn set_file(&mut self, setting: &str, bytes: &[u8]) -> Result<(), KeystoreException> {
        validate_setting_name(setting)?;
        let entries = self.entries.as_mut().expect("a loaded keystore");
        entries.insert(setting.to_string(), Entry::new(bytes.to_vec()));
        Ok(())
    }

    pub fn remove(&mut self, setting: &str) {
        if let Some(entries) = self.entries.as_mut() {
            entries.remove(setting);
        }
    }
}

// ------------------------------------------------------ validation

/// The secure settings of a keystore this node does not serve: all but
/// the bootstrap seed. Elasticsearch validates them against the settings
/// its server, modules and plugins register (AbstractScopedSettings
/// .validate): the server's cluster.remote.*.credentials, the modules'
/// reindex.ssl.*, repository client and telemetry secrets, and x-pack's,
/// and fails one none registers as an `unknown secure setting`. The
/// components that read them are not ported, and x-pack's registry is not
/// readable here, so every secure setting but the seed is refused as not
/// supported, as the node's other settings are (D-0134).
pub fn unsupported_secure_settings(ks: &KeyStore) -> Vec<&str> {
    ks.setting_names().into_iter().filter(|k| *k != SEED_SETTING).collect()
}

/// The message refusing a secure setting this node does not serve.
pub fn unsupported_message(setting: &str) -> String {
    format!("secure setting [{setting}] is not supported yet")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exception_names_are_underscored() {
        assert_eq!(underscore_case("AEADBadTagException"), "a_e_a_d_bad_tag_exception");
        assert_eq!(underscore_case("IOException"), "i_o_exception");
        assert_eq!(underscore_case("EOFException"), "e_o_f_exception");
    }

    #[test]
    fn setting_names_are_checked() {
        assert!(validate_setting_name("a.b-c_D9").is_ok());
        assert_eq!(
            validate_setting_name("a b").unwrap_err().reason.unwrap(),
            "Setting name [a b] does not match the allowed setting name pattern [[A-Za-z0-9_\\-.]+]"
        );
    }

    #[test]
    fn a_keystore_round_trips_with_and_without_password() {
        let path = Path::new("elasticsearch.keystore");
        for password in ["", "s3cr3t-пароль"] {
            let mut ks = KeyStore::create();
            ks.set_string("reindex.ssl.secure_key_passphrase", "x").unwrap();
            let bytes = ks.to_file_bytes(password).unwrap();
            let mut back = KeyStore::read(&bytes, path).unwrap();
            assert_eq!(back.has_password(), !password.is_empty());
            assert_eq!(back.format_version(), CURRENT_VERSION);
            let wrong = KeyStore::read(&bytes, path).unwrap().decrypt("wrong").unwrap_err();
            assert_eq!(wrong.error_type, "security_exception");
            assert_eq!(wrong.reason.as_deref(), Some("Provided keystore password was incorrect"));
            back.decrypt(password).unwrap();
            assert_eq!(back.setting_names(), vec!["keystore.seed", "reindex.ssl.secure_key_passphrase"]);
            assert_eq!(back.get_string("keystore.seed").unwrap().len(), 20);
            assert_eq!(unsupported_secure_settings(&back), vec!["reindex.ssl.secure_key_passphrase"]);
        }
    }

    #[test]
    fn a_damaged_file_fails_its_checks() {
        let path = Path::new("ks");
        let mut bytes = KeyStore::create().to_file_bytes("").unwrap();
        let n = bytes.len();
        bytes[n - 1] ^= 1;
        let e = KeyStore::read(&bytes, path).err().unwrap();
        assert_eq!(e.error_type, "corrupt_index_exception");
        assert!(e.reason.unwrap().starts_with("checksum failed (hardware problem?) : expected="));
        let e = KeyStore::read(&bytes[..10], path).err().unwrap();
        assert_eq!(e.error_type, "e_o_f_exception");
    }
}
