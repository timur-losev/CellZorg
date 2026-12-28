// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-io/crypto.md
// No Elastic source code consulted.
//
// SecretKeyFactory "PBKDF2WithHmacSHA512" over a PBEKeySpec, and
// Cipher "AES/GCM/NoPadding" with a 128-bit tag and associated data,
// written through CipherOutputStream and read through CipherInputStream
// (spec §1, §2). PBKDF2 is RFC 8018's over HMAC-SHA512 (RFC 2104), fed the
// UTF-8 bytes of the password (spec §1.2: a &str is always well formed, so
// the JDK's `?` for an unpaired surrogate never arises); GCM is NIST SP
// 800-38D's, its output the ciphertext followed by the 16-byte tag.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes128Gcm, Aes256Gcm, AesGcm, Nonce};

use crate::JavaException;

type Aes192Gcm = AesGcm<aes_gcm::aes::Aes192, aes_gcm::aead::consts::U12>;

const TAG_LENGTH: usize = 16;

/// PBEKeySpec(password, salt, iterations, keyBits) then generateSecret:
/// floor(keyBits / 8) bytes of PBKDF2-HMAC-SHA512. The empty password is
/// accepted (spec §1.3); the constructor's argument checks fail as the JDK
/// fails them (spec §1.5).
pub fn pbkdf2_hmac_sha512(password: &str, salt: &[u8], iterations: i32, key_bits: i32) -> Result<Vec<u8>, JavaException> {
    if salt.is_empty() {
        return Err(JavaException::new("IllegalArgumentException", "the salt parameter must not be empty"));
    }
    if iterations <= 0 {
        return Err(JavaException::new("IllegalArgumentException", "invalid iterationCount value"));
    }
    if key_bits <= 0 {
        return Err(JavaException::new("IllegalArgumentException", "invalid keyLength value"));
    }
    let mut key = vec![0u8; key_bits as usize / 8];
    pbkdf2::pbkdf2_hmac::<sha2::Sha512>(password.as_bytes(), salt, iterations as u32, &mut key);
    Ok(key)
}

/// Cipher.init with a SecretKeySpec(key, "AES"): an AES key of 16, 24 or
/// 32 bytes, else InvalidKeyException (spec §3).
fn check_key(key: &[u8]) -> Result<(), JavaException> {
    match key.len() {
        16 | 24 | 32 => Ok(()),
        n => Err(JavaException::new("InvalidKeyException", format!("Invalid key length ({n})."))),
    }
}

/// The GCM of a key, nonce and associated data: Ok(output), or Err(()) when
/// the tag does not verify.
fn gcm(key: &[u8], iv: &[u8], aad: &[u8], data: &[u8], encrypt: bool) -> Result<Vec<u8>, ()> {
    let nonce = Nonce::from_slice(iv);
    let payload = Payload { msg: data, aad };
    macro_rules! run {
        ($c:ty) => {{
            let c = <$c>::new_from_slice(key).expect("key length checked");
            if encrypt { c.encrypt(nonce, payload) } else { c.decrypt(nonce, payload) }.map_err(|_| ())
        }};
    }
    match key.len() {
        16 => run!(Aes128Gcm),
        24 => run!(Aes192Gcm),
        _ => run!(Aes256Gcm),
    }
}

/// Encryption with a 12-byte IV and the associated data (updateAAD), the
/// plaintext written through CipherOutputStream and the stream closed: the
/// ciphertext, as long as the plaintext, then the 16-byte tag (spec §2.1,
/// §2.3).
pub fn aes_gcm_encrypt(key: &[u8], iv: &[u8; 12], aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, JavaException> {
    check_key(key)?;
    Ok(gcm(key, iv, aad, plaintext, true).expect("encryption does not fail"))
}

/// The AEADBadTagException a failed verification throws, wrapped as
/// CipherInputStream reports it: an IOException whose message is the
/// cause's toString() (spec §2.4).
fn bad_tag(message: &str) -> JavaException {
    JavaException {
        class: "IOException",
        message: Some(format!("javax.crypto.AEADBadTagException: {message}")),
        cause: Some(Box::new(JavaException::new("AEADBadTagException", message))),
    }
}

/// Decryption read through CipherInputStream: the whole input is verified
/// before the first byte is delivered, so the plaintext comes whole, or
/// the first read fails with the IOException wrapping AEADBadTagException
/// (`Tag mismatch`, or the too-short message under 16 bytes); the last 16
/// bytes are always the tag (spec §2.4).
pub fn aes_gcm_decrypt_stream(key: &[u8], iv: &[u8], aad: &[u8], data: &[u8]) -> Result<Vec<u8>, JavaException> {
    check_key(key)?;
    if data.len() < TAG_LENGTH {
        return Err(bad_tag("Input data too short to contain an expected tag length of 16bytes"));
    }
    if iv.len() != 12 {
        // GCMParameterSpec takes any IV length; this node writes and reads
        // the 12-byte IVs the standard recommends and refuses others
        return Err(JavaException::new("InvalidAlgorithmParameterException", format!("unsupported GCM IV length ({})", iv.len())));
    }
    gcm(key, iv, aad, data, false).map_err(|()| bad_tag("Tag mismatch"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    const S16: &str = "000102030405060708090a0b0c0d0e0f";
    const S32: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90112233445566778899aabbccddeeff00";

    #[test]
    fn pbkdf2_vectors() {
        let cases = [
            ("", S16, 10000, 128, "bf51b75f40bfee926cb4f29c6cb9d0eb"),
            ("", S32, 210000, 256, "07890420219a28c0187ff2c7223dc6cf24c3f7e1be703e8eca06659b5d5364bf"),
            ("password", S16, 10000, 256, "5e5984ca905a5524238b359871c12dc2203693181c65804017e8c5ffc00735f3"),
            ("\u{e9}", S16, 10000, 128, "ab73d1b44cf4c6f5a65dc85edd62d102"),
            ("\u{43f}\u{430}\u{440}\u{43e}\u{43b}\u{44c}", S16, 210000, 128, "8745a140c049c334402624ffb175871f"),
            ("\u{1f600}", S16, 10000, 128, "481a6452386d69f9b884a3a103eadb84"),
            ("keystore-p@ss w0rd!", S32, 210000, 256, "fb6559c86910a362c290af1a916fc8b721dad3f1d84b421f91c5069fa3ad41b3"),
            ("password", "00", 1, 256, "f34ae8f27c765735d190a9781b8dd6e2ebdd22b5675207999b5664f3a28dd8f5"),
        ];
        for (password, salt, iterations, bits, expected) in cases {
            assert_eq!(pbkdf2_hmac_sha512(password, &hex(salt), iterations, bits).unwrap(), hex(expected), "{password:?}");
        }
        assert_eq!(pbkdf2_hmac_sha512("", &hex(S16), 10000, 7).unwrap(), Vec::<u8>::new());
        assert_eq!(pbkdf2_hmac_sha512("", &[], 1, 128).unwrap_err().message.unwrap(), "the salt parameter must not be empty");
    }

    #[test]
    fn gcm_vectors() {
        let k128 = hex("000102030405060708090a0b0c0d0e0f");
        let k256 = hex("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f");
        let iv: [u8; 12] = hex("cafebabefacedbaddecaf888").try_into().unwrap();
        let aad = hex(S32);
        let seq = hex("0000000300046bc3a97900010203040506070809fffffffe");
        assert_eq!(aes_gcm_encrypt(&k128, &iv, &aad, &[]).unwrap(), hex("679a677ce620cc650a836077b3e6e300"));
        assert_eq!(
            aes_gcm_encrypt(&k128, &iv, &aad, &seq).unwrap(),
            hex("8979c7b585f3eac20369c9895ff9a4e2800c302da4144f5b 85d5c186b3955560670bed1c65c68f75")
        );
        let out = aes_gcm_encrypt(&k256, &iv, &aad, &seq).unwrap();
        assert_eq!(out, hex("8aa3a025aa7e24d8ef725ddc791e8d3a0b27c85820e6958a cd618f5143c8b4bd68232ccaf16f0c06"));
        assert_eq!(aes_gcm_decrypt_stream(&k256, &iv, &aad, &out).unwrap(), seq);
        // a wrong key, a flipped byte, an appended byte: Tag mismatch
        let mut wrong = k256.clone();
        wrong[0] ^= 1;
        let mut flipped = out.clone();
        flipped[0] ^= 1;
        let mut longer = out.clone();
        longer.push(0);
        for (k, d) in [(&wrong, &out), (&k256, &flipped), (&k256, &longer), (&k128, &out)] {
            let e = aes_gcm_decrypt_stream(k, &iv, &aad, d).unwrap_err();
            assert_eq!(e.class, "IOException");
            assert_eq!(e.message.as_deref(), Some("javax.crypto.AEADBadTagException: Tag mismatch"));
            assert_eq!(*e.cause.unwrap(), JavaException::new("AEADBadTagException", "Tag mismatch"));
        }
        let e = aes_gcm_decrypt_stream(&k256, &iv, &aad, &out[..15]).unwrap_err();
        assert_eq!(e.cause.unwrap().message.unwrap(), "Input data too short to contain an expected tag length of 16bytes");
        assert_eq!(aes_gcm_encrypt(&k256[..20], &iv, &aad, &[]).unwrap_err().message.unwrap(), "Invalid key length (20).");
    }
}
