// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-io/
// No Elastic source code consulted.
//
// The java.io data streams and the javax.crypto conventions a Java server
// writes its files with, as the JDK bundled with it (specs/jdk-io/README.md
// pins it) behaves: DataOutputStream / DataInputStream (big-endian ints,
// modified UTF-8 strings) and PBKDF2WithHmacSHA512 and AES/GCM/NoPadding
// read through a cipher stream, with the exceptions they throw.

pub mod crypto;
pub mod data;

/// A JDK exception: its simple class name, its message (None for a null
/// one) and its cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaException {
    pub class: &'static str,
    pub message: Option<String>,
    pub cause: Option<Box<JavaException>>,
}

impl JavaException {
    pub fn new(class: &'static str, message: impl Into<String>) -> Self {
        JavaException { class, message: Some(message.into()), cause: None }
    }

    /// An exception without a message.
    pub fn bare(class: &'static str) -> Self {
        JavaException { class, message: None, cause: None }
    }
}

impl std::fmt::Display for JavaException {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.message {
            Some(m) => write!(f, "{}: {m}", self.class),
            None => write!(f, "{}", self.class),
        }
    }
}

impl std::error::Error for JavaException {}
