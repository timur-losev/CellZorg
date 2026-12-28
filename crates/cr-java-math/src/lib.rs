// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-math/biginteger.md
// No Elastic source code consulted. No JDK source code consulted.

//! Arbitrary-precision numbers as the JDK's `java.math` classes behave
//! when Painless scripts use them: values, results, string forms, hash
//! codes and the exact exception messages.
//!
//! Written clean-room from the black-box specification in specs/jdk-math
//! (the public Javadoc and probes of the JDK bundled with the reference
//! distribution); the randomized golden files there are this crate's test
//! oracle.

pub mod bigint;
mod digit;

pub use bigint::BigInteger;

/// An exception a `java.math` operation throws: its class and its
/// `getMessage()` text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Exception {
    /// java.lang.ArithmeticException
    Arithmetic(String),
    /// java.lang.NumberFormatException
    NumberFormat(String),
}

impl Exception {
    pub(crate) fn arithmetic(message: &str) -> Exception {
        Exception::Arithmetic(message.to_string())
    }

    /// The exception's class, as `getClass().getName()` gives it
    pub fn class_name(&self) -> &'static str {
        match self {
            Exception::Arithmetic(_) => "java.lang.ArithmeticException",
            Exception::NumberFormat(_) => "java.lang.NumberFormatException",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Exception::Arithmetic(m) | Exception::NumberFormat(m) => m,
        }
    }
}
