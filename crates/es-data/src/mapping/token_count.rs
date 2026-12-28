// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/TokenCountFieldMapper.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The `token_count` field type (mapper-extras): a string analyzed with the
// field's `analyzer`, the number of positions it takes indexed as an
// `integer` (points, doc values, stored value). Everywhere else the field
// is an integer field (TokenCountFieldType extends NumberFieldType with
// NumberType.INTEGER).

use core_analysis_lucene::Analyzed;

pub const TOKEN_COUNT: &str = "token_count";

/// TokenCountFieldMapper's own parameters (the analyzer is the field's
/// `analyzer`, kept with the other analyzer parameters)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenCount {
    /// `null_value`: the count indexed for a null
    pub null_value: Option<i32>,
    /// `enable_position_increments` (true by default)
    pub enable_position_increments: bool,
}

impl Default for TokenCount {
    fn default() -> Self {
        TokenCount { null_value: None, enable_position_increments: true }
    }
}

/// TokenCountFieldMapper.countPositions: the position increments of the
/// stream, the final one included, or the tokens that advance the
/// position when increments are disabled. Lucene keeps the sum in an int.
pub fn count_positions(analyzed: &Analyzed, enable_position_increments: bool) -> i32 {
    let mut count: i32 = 0;
    for t in &analyzed.tokens {
        let inc = t.position_increment as i32;
        count = count.wrapping_add(if enable_position_increments { inc } else { inc.min(1) });
    }
    if enable_position_increments {
        count = count.wrapping_add(analyzed.final_position_increment as i32);
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_analysis_lucene::{Token, TokenType};

    fn token(inc: u32) -> Token {
        Token {
            term: "t".into(),
            start_offset: 0,
            end_offset: 1,
            position_increment: inc,
            position_length: 1,
            token_type: TokenType::Alphanum,
            keyword: false,
            payload: None,
            morph: None,
        }
    }

    #[test]
    fn counts_positions() {
        let a = Analyzed { tokens: vec![token(1), token(2), token(0)], final_offset: 5, final_position_increment: 1, exhausted: None };
        assert_eq!(count_positions(&a, true), 4);
        assert_eq!(count_positions(&a, false), 2);
        let empty = Analyzed { tokens: vec![], final_offset: 0, final_position_increment: 0, exhausted: None };
        assert_eq!(count_positions(&empty, true), 0);
    }
}
