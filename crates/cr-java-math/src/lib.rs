// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-math/biginteger.md, specs/jdk-math/bigdecimal.md, specs/jdk-math/mathcontext-roundingmode.md
// No Elastic source code consulted. No JDK source code consulted.

//! Arbitrary-precision numbers as the JDK's `java.math` classes behave
//! when Painless scripts use them: values, results, string forms, hash
//! codes and the exact exception messages.
//!
//! Written clean-room from the black-box specification in specs/jdk-math
//! (the public Javadoc and probes of the JDK bundled with the reference
//! distribution); the randomized golden files there are this crate's test
//! oracle.

pub mod bigdec;
pub mod bigint;
pub mod context;
mod digit;

pub use bigdec::BigDecimal;
pub use bigint::BigInteger;
pub use context::{MathContext, RoundingMode};

/// An exception a `java.math` operation throws: its class and its
/// `getMessage()` text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Exception {
    /// java.lang.ArithmeticException
    Arithmetic(String),
    /// java.lang.NumberFormatException
    NumberFormat(String),
    /// java.lang.NumberFormatException with a null message
    NumberFormatNull,
    /// java.lang.IllegalArgumentException
    IllegalArgument(String),
    /// java.lang.OutOfMemoryError (a string too long to build)
    OutOfMemory(String),
}

impl Exception {
    pub(crate) fn arithmetic(message: &str) -> Exception {
        Exception::Arithmetic(message.to_string())
    }

    pub(crate) fn number_format(message: &str) -> Exception {
        Exception::NumberFormat(message.to_string())
    }

    /// The exception's class, as `getClass().getName()` gives it
    pub fn class_name(&self) -> &'static str {
        match self {
            Exception::Arithmetic(_) => "java.lang.ArithmeticException",
            Exception::NumberFormat(_) | Exception::NumberFormatNull => "java.lang.NumberFormatException",
            Exception::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Exception::OutOfMemory(_) => "java.lang.OutOfMemoryError",
        }
    }

    /// getMessage(), which may be null
    pub fn message(&self) -> Option<&str> {
        match self {
            Exception::Arithmetic(m) | Exception::NumberFormat(m) | Exception::IllegalArgument(m) | Exception::OutOfMemory(m) => Some(m),
            Exception::NumberFormatNull => None,
        }
    }
}
