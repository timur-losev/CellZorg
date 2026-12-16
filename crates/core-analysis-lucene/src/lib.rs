// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/analysis/ (package layout)
//   lucene/suggest/src/java/org/apache/lucene/search/spell/ (string_distance.rs)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Lucene text analysis. Tokens carry Lucene's observable attributes: term
// text, UTF-16 start/end offsets, position increment and type.

pub mod standard;
mod standard_tables;
pub mod string_distance;

pub use standard::{standard_analyze, Analyzed, StandardTokenizer, Token, TokenType};
