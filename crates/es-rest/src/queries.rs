// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/common/lucene/search/Queries.java
//     (applyMinimumShouldMatch, maybeApplyMinimumShouldMatch,
//     calculateMinShouldMatch)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The `minimum_should_match` option: how many of a boolean query's SHOULD
// clauses a document must match, given as a count, a percentage (either
// negative: that many fewer than all), or conditions ("3<90%": up to 3
// clauses all of them, above that 90%).
//
// Not modeled: Integer.parseInt reads any Unicode decimal digit; ASCII
// digits are read here and a specification with others is refused.

use core_codec_lucene::search::Query;

use crate::dsl::{err, unsupported, DslError};

/// Integer.parseInt: an optional sign and decimal digits within the int
/// range, else a NumberFormatException.
fn parse_int(s: &str) -> Result<i32, DslError> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.chars().any(|c| c.is_numeric() && !c.is_ascii_digit()) {
        return Err(unsupported(format!("a [minimum_should_match] of [{s}] is not supported yet")));
    }
    let number_format = || err("number_format_exception", format!("For input string: \"{s}\""));
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(number_format());
    }
    s.strip_prefix('+').unwrap_or(s).parse::<i32>().map_err(|_| number_format())
}

/// String.trim: the characters up to U+0020 off both ends.
fn java_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c <= ' ')
}

/// The pattern `(\s+<\s*)|(\s*<\s+)` replaced by `<`: whitespace (Java's
/// \s: space, \t, \n, \x0B, \f, \r) around a `<` that has some on either
/// side goes.
fn tighten_less_than(spec: &str) -> String {
    let ws = |c: char| matches!(c, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r');
    let chars: Vec<char> = spec.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        // a match starts at the first position the pattern matches from
        let mut j = i;
        while j < chars.len() && ws(chars[j]) {
            j += 1;
        }
        if j < chars.len() && chars[j] == '<' {
            let mut k = j + 1;
            while k < chars.len() && ws(chars[k]) {
                k += 1;
            }
            if j > i || k > j + 1 {
                out.push('<');
                i = k;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Pattern.split with limit 0: the pieces between the separators, the
/// trailing empty ones dropped.
fn java_split(s: &str, sep: char) -> Vec<&str> {
    let mut parts: Vec<&str> = s.split(sep).collect();
    while parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    if parts == [""] && !s.is_empty() {
        parts.clear();
    }
    parts
}

/// calculateMinShouldMatch
pub(crate) fn calculate_min_should_match(optional_clause_count: i32, spec: &str) -> Result<i32, DslError> {
    let mut result = optional_clause_count;
    let spec = java_trim(spec);
    if spec.contains('<') {
        // conditional specs
        let spec = tighten_less_than(spec);
        for s in java_split(&spec, ' ') {
            let parts = java_split(s, '<');
            let Some(first) = parts.first() else {
                return Err(err("array_index_out_of_bounds_exception", "Index 0 out of bounds for length 0"));
            };
            let upper_bound = parse_int(first)?;
            if optional_clause_count <= upper_bound {
                return Ok(result);
            }
            let Some(second) = parts.get(1) else {
                return Err(err(
                    "array_index_out_of_bounds_exception",
                    format!("Index 1 out of bounds for length {}", parts.len()),
                ));
            };
            result = calculate_min_should_match(optional_clause_count, second)?;
        }
        return Ok(result);
    }
    // a simple expression
    if spec.contains('%') {
        // the % assumed last: whatever else is there fails parseInt
        let mut chars = spec.chars();
        chars.next_back();
        let percent = parse_int(chars.as_str())?;
        // (result * percent) in int arithmetic, then times (1 / 100f)
        let calc = result.wrapping_mul(percent) as f32 * (1.0f32 / 100.0f32);
        result = if calc < 0.0 { result.wrapping_add(calc as i32) } else { calc as i32 };
    } else {
        let calc = parse_int(spec)?;
        result = if calc < 0 { result.wrapping_add(calc) } else { calc };
    }
    Ok(result.max(0))
}

/// applyMinimumShouldMatch over a boolean query: the minimum, of its SHOULD
/// clauses, when it is above 0.
pub(crate) fn apply_minimum_should_match(query: Query, minimum_should_match: Option<&str>) -> Result<Query, DslError> {
    let Some(spec) = minimum_should_match else { return Ok(query) };
    match query {
        Query::Bool { must, should, must_not, filter, minimum_should_match } => {
            let msm = calculate_min_should_match(should.len() as i32, spec)?;
            let minimum_should_match = if msm > 0 { msm } else { minimum_should_match };
            Ok(Query::Bool { must, should, must_not, filter, minimum_should_match })
        }
        q => Ok(q),
    }
}

/// maybeApplyMinimumShouldMatch: a boolean query takes the minimum, any
/// other query stays as it is.
pub(crate) fn maybe_apply_minimum_should_match(query: Query, minimum_should_match: Option<&str>) -> Result<Query, DslError> {
    apply_minimum_should_match(query, minimum_should_match)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calc(n: i32, spec: &str) -> Result<i32, String> {
        calculate_min_should_match(n, spec).map_err(|e| format!("{}: {}", e.kind, e.reason))
    }

    #[test]
    fn minimum_should_match_specs() {
        // from QueriesTests / the documented forms
        assert_eq!(calc(10, "3"), Ok(3));
        assert_eq!(calc(10, "-3"), Ok(7));
        assert_eq!(calc(10, "75%"), Ok(7));
        assert_eq!(calc(10, "-25%"), Ok(8));
        assert_eq!(calc(3, "2<75%"), Ok(2));
        assert_eq!(calc(2, "2<75%"), Ok(2));
        assert_eq!(calc(5, "2<-25% 9<-3"), Ok(4));
        assert_eq!(calc(10, "2<-25% 9<-3"), Ok(7));
        assert_eq!(calc(10, " 2 < -25% 9<-3 "), Ok(7));
        // the conditions are split on single spaces: two make an empty one
        assert_eq!(calc(10, "2<-25%  9<-3"), Err("number_format_exception: For input string: \"\"".into()));
        assert_eq!(calc(3, "5"), Ok(5));
        assert_eq!(calc(3, "-5"), Ok(0));
        assert_eq!(calc(7, "+2"), Ok(2));
        // 7 * 33 = 231, * 0.01f = 2.31
        assert_eq!(calc(7, "33%"), Ok(2));
        assert_eq!(calc(7, "-33%"), Ok(5));
        assert_eq!(calc(3, "x"), Err("number_format_exception: For input string: \"x\"".into()));
        assert_eq!(calc(3, "%"), Err("number_format_exception: For input string: \"\"".into()));
        assert_eq!(calc(3, "50%%"), Err("number_format_exception: For input string: \"50%\"".into()));
        assert_eq!(calc(3, "2<"), Err("array_index_out_of_bounds_exception: Index 1 out of bounds for length 1".into()));
        assert_eq!(calc(1, "2<"), Ok(1));
    }
}
