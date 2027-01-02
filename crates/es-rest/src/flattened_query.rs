// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/mapper/flattened/FlattenedFieldMapper.java (KeyedFlattenedFieldType and
//     RootFlattenedFieldType: termQuery, termsQuery, existsQuery, rangeQuery, prefixQuery,
//     termQueryCaseInsensitive, keyedQuery, fuzzy/regexp/wildcardQuery, indexedValueForSearch)
//   index/mapper/flattened/FlattenedFieldParser.java (createKeyedValue)
//   index/mapper/flattened/KeyedFlattenedLeafFieldData.java (getKeyFilteredSortedSetDocValues:
//     a key's values for sorting and aggregations)
//   index/mapper/flattened/BinaryKeyedFlattenedLeafFieldData.java, RootFlattenedFromKeyedFieldData.java
//     (KeyStrippingDeduplicatingDocValues: the root's values read from the keyed ones)
//   index/fielddata/KeyFilteredSortingArrayOrderBinaryDocValues.java (forKey and allKeys)
//   lucene/queries/{KeyedArrayOrderInlineNullTermQuery,KeyedArrayOrderInlineNullPrefixQuery,
//     KeyedArrayOrderInlineNullAutomatonQuery,ScanningBinaryDocValuesTermQuery,
//     ScanningBinaryDocValuesPrefixQuery}.java (the keyed queries over binary doc values)
//   index/mapper/{StringFieldType,TermBasedFieldType,MappedFieldType}.java (rangeQuery,
//     prefixQuery, termQuery, termsQuery, failIfNotIndexed,
//     failIfNotIndexedNorDocValuesFallback)
//
// The queries of a flattened field. The root field (`root`) holds every
// leaf value as a term; its keyed field (`root._keyed`) holds each value
// prefixed with its key and a \0 (`key\0value`). A query on `root.key`
// (a key, resolved as FieldTypeLookup.getDynamicField does) runs against
// the keyed field, its bounds and patterns confined to that key's slice of
// the terms. A field with doc values only (`index: false`) answers term,
// exists, prefix and case-insensitive term queries from the keyed field's
// doc values: SORTED_SET ones, or the binary doc values of an index using
// the time series doc values format (SeparateCount values, or the
// KeyedArrayOrderInlineNull slots of a strictly columnar index, a null
// slot matching nothing).
//

use std::sync::Arc;

use core_codec_lucene::automaton::{self as ops, Automaton, DEFAULT_DETERMINIZE_WORK_LIMIT};
use core_codec_lucene::reader::{BoxErr, SegmentHandle};
use core_codec_lucene::search::{AutomatonText, BinarySplit, DvMatcher, Query};
use es_data::mapping::FlattenedLayout;

use crate::dsl::DslError;
use crate::multi_term::failed;

/// FlattenedFieldMapper.KEYED_FIELD_SUFFIX
pub(crate) const KEYED_FIELD_SUFFIX: &str = "._keyed";

/// KeyedFlattenedLeafFieldData.getKeyFilteredSortedSetDocValues over a
/// segment's keyed ordinals (`key\0value` terms, sorted): the ordinals
/// of the terms whose key is `key` (a contiguous run, as \0 sorts first),
/// renumbered from 0, with the key and separator stripped from the terms
/// (KeyedFlattenedDocValues.lookupOrd).
pub(crate) fn key_filtered_ordinals(ords: Vec<Vec<u64>>, terms: Vec<Vec<u8>>, key: &str) -> (Vec<Vec<u64>>, Vec<Vec<u8>>) {
    let prefix_len = key.len() + 1;
    let of_key = |t: &[u8]| t.len() >= prefix_len && t[..key.len()] == *key.as_bytes() && t[key.len()] == 0;
    let Some(min) = terms.iter().position(|t| of_key(t)) else {
        return (vec![Vec::new(); ords.len()], Vec::new());
    };
    let max = min + terms[min..].iter().take_while(|t| of_key(t)).count() - 1;
    let ords = ords
        .into_iter()
        .map(|doc| doc.into_iter().filter(|&o| o as usize >= min && o as usize <= max).map(|o| o - min as u64).collect())
        .collect();
    let terms = terms[min..=max].iter().map(|t| t[prefix_len..].to_vec()).collect();
    (ords, terms)
}

/// A key of a flattened field and how its root field is indexed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct KeyedField<'a> {
    pub root: &'a str,
    pub key: &'a str,
    /// the root indexes terms (`index`)
    pub indexed: bool,
    pub doc_values: bool,
    /// how the keyed field's binary doc values read as its keyed values
    /// (None: SORTED_SET doc values)
    pub split: Option<BinarySplit>,
    /// search.allow_expensive_queries is false (the context's
    /// allowExpensiveQueries; FieldTypes::check_expensive)
    pub expensive_refused: bool,
}

/// How a flattened field's keyed binary doc values read as its keyed
/// values: SeparateCount values, or KeyedArrayOrderInlineNull slots in
/// document order (a null slot None); None for SORTED_SET doc values.
pub(crate) fn keyed_split(layout: FlattenedLayout) -> Option<BinarySplit> {
    match (layout.binary, layout.array_order) {
        (false, _) => None,
        (true, false) => Some(crate::dsl::separate_count_split()),
        (true, true) => Some(BinarySplit(|blob, _| es_data::synthetic::keyed_in_order_values(blob), false)),
    }
}

/// The doc values of a flattened field in a segment, each document's
/// distinct values as ordinals into the segment's sorted values: the
/// root's (`key` None) or one key's (its keyed values under the key, the
/// key stripped: KeyedFlattenedLeafFieldData,
/// KeyFilteredSortingArrayOrderBinaryDocValues.forKey). The root reads its
/// own doc values where it keeps them (hasRootDocValues: SORTED_SET, or
/// SeparateCount values), else every keyed value with its key stripped
/// (RootFlattenedFromKeyedFieldData). None when the segment has no such
/// field.
#[allow(clippy::type_complexity)]
pub(crate) fn ordinals(
    seg: &SegmentHandle,
    root: &str,
    layout: FlattenedLayout,
    key: Option<&str>,
) -> Result<Option<(Vec<Vec<u64>>, Vec<Vec<u8>>)>, BoxErr> {
    if key.is_none() && layout.root_doc_values {
        return match layout.binary {
            false => seg.ordinal_dv_by_doc(root),
            true => Ok(crate::dsl::separate_count_split().values_by_doc(seg, root)?.map(crate::sort::binary_ordinals)),
        };
    }
    let keyed = format!("{root}{KEYED_FIELD_SUFFIX}");
    let docs: Vec<Vec<Option<Vec<u8>>>> = match keyed_split(layout) {
        Some(split) => match split.values_by_doc(seg, &keyed)? {
            Some(docs) => docs,
            None => return Ok(None),
        },
        None => match seg.ordinal_dv_by_doc(&keyed)? {
            Some((ords, terms)) => match key {
                Some(key) => return Ok(Some(key_filtered_ordinals(ords, terms, key))),
                None => ords.iter().map(|doc| doc.iter().map(|&o| Some(terms[o as usize].clone())).collect()).collect(),
            },
            None => return Ok(None),
        },
    };
    let stripped = docs
        .into_iter()
        .map(|values| values.into_iter().map(|v| v.and_then(|kv| strip_key(&kv, key))).collect())
        .collect();
    Ok(Some(crate::sort::binary_ordinals(stripped)))
}

/// The value of a keyed value (`key\0value`) under `key` (any key when
/// None).
fn strip_key(kv: &[u8], key: Option<&str>) -> Option<Vec<u8>> {
    let at = kv.iter().position(|&b| b == 0)?;
    match key {
        Some(k) if kv[..at] != *k.as_bytes() => None,
        _ => Some(kv[at + 1..].to_vec()),
    }
}

/// FlattenedFieldParser.createKeyedValue
fn keyed_value(key: &str, value: &str) -> String {
    format!("{key}\0{value}")
}

/// An automaton over a term's code points: the term's terms' (a
/// non-binary AutomatonQuery), or the doc values' (DOC_VALUES_REWRITE).
fn automaton_query(field: String, automaton: Automaton, doc_values: bool, binary: bool, text: Option<AutomatonText>) -> Query {
    let automaton = Arc::new(automaton);
    if doc_values {
        Query::DocValues { field, matcher: DvMatcher::Automaton { automaton, binary, text: None } }
    } else {
        Query::Automaton { field, automaton, binary, text }
    }
}

fn automaton_failure(e: ops::AutomatonError) -> DslError {
    failed(e.message())
}

impl KeyedField<'_> {
    /// the keyed field's name (MappedFieldType.name)
    fn name(&self) -> String {
        format!("{}{KEYED_FIELD_SUFFIX}", self.root)
    }

    /// IndexType.hasOnlyDocValues
    fn only_doc_values(&self) -> bool {
        !self.indexed && self.doc_values
    }

    /// A query over the keyed field's doc values: SORTED_SET ones, or the
    /// binary doc values each blob of which `split` reads
    fn doc_values_query(&self, matcher: DvMatcher) -> Query {
        match self.split {
            Some(split) => Query::BinaryDocValues { field: self.name(), matcher, split },
            None => Query::DocValues { field: self.name(), matcher },
        }
    }

    /// MappedFieldType.failIfNotIndexed
    fn fail_if_not_indexed(&self) -> Result<(), DslError> {
        if self.indexed {
            return Ok(());
        }
        Err(failed(format!("Cannot search on field [{}] since it is not indexed.", self.name())))
    }

    /// KeyedFlattenedFieldType.indexedValueForSearch
    pub fn indexed_value_for_search(&self, value: &str) -> Vec<u8> {
        keyed_value(self.key, value).into_bytes()
    }

    /// termQuery: a term of the keyed field, or an exact doc values query
    pub fn term(&self, value: &str) -> Result<Query, DslError> {
        let term = self.indexed_value_for_search(value);
        if self.only_doc_values() {
            return Ok(self.doc_values_query(DvMatcher::Terms(vec![term])));
        }
        self.fail_if_not_indexed()?;
        Ok(Query::Term { field: self.name(), term })
    }

    /// termsQuery: a TermInSetQuery, or (doc values only) the disjunction
    /// of the values' term queries under a constant score
    pub fn terms(&self, values: &[String]) -> Result<Query, DslError> {
        let terms: Vec<Vec<u8>> = values.iter().map(|v| self.indexed_value_for_search(v)).collect();
        if self.only_doc_values() {
            return Ok(self.doc_values_query(DvMatcher::Terms(terms)));
        }
        self.fail_if_not_indexed()?;
        Ok(Query::TermSet { field: self.name(), terms })
    }

    /// existsQuery: the values that start with `key\0`
    pub fn exists(&self) -> Query {
        let prefix = ops::prefix_automaton(keyed_value(self.key, "").as_bytes());
        // a doc values range over [key\0, key\1) holds the same values
        if self.only_doc_values() {
            return self.doc_values_query(DvMatcher::Automaton { automaton: Arc::new(prefix), binary: true, text: None });
        }
        // PrefixQuery of `key\0`
        automaton_query(self.name(), prefix, false, true, crate::multi_term::plain_text(format!("{}*", keyed_value(self.key, ""))))
    }

    /// rangeQuery: both bounds open is refused (RangeQueryBuilder makes an
    /// exists query of it first); an open bound is the edge of the key's
    /// slice of the terms, `key\0` inclusive or `key\1` exclusive.
    pub fn range(&self, lower: Option<&str>, upper: Option<&str>, include_lower: bool, include_upper: bool) -> Result<Query, DslError> {
        if lower.is_none() && upper.is_none() {
            return Err(failed(
                "[range] queries on keyed [flattened] fields must specify at least one of the upper or lower bounds.",
            ));
        }
        // KeyedFlattenedFieldType.rangeQuery: a range reads the key's
        // whole slice of the terms
        self.check_expensive(crate::dsl::expensive::range)?;
        self.fail_if_not_indexed()?;
        let (lower, include_lower) = match lower {
            Some(l) => (self.indexed_value_for_search(l), include_lower),
            None => (format!("{}\0", self.key).into_bytes(), true),
        };
        let (upper, include_upper) = match upper {
            Some(u) => (self.indexed_value_for_search(u), include_upper),
            None => (format!("{}\u{1}", self.key).into_bytes(), false),
        };
        let automaton = ops::term_range_automaton(Some(&lower), Some(&upper), include_lower, include_upper);
        let text = crate::multi_term::term_range_text(Some(&lower), Some(&upper), include_lower, include_upper);
        Ok(automaton_query(self.name(), automaton, false, true, text))
    }

    /// prefixQuery: StringFieldType's PrefixQuery over the keyed value,
    /// unless case-insensitive or over doc values only: then the key, then
    /// the prefix (any case), then anything
    pub fn prefix(&self, value: &str, case_insensitive: bool) -> Result<Query, DslError> {
        // StringFieldType's refusal on the indexed path, the keyed type's
        // own (the same message) on the other
        self.check_expensive(crate::dsl::expensive::prefix)?;
        if !case_insensitive && !self.only_doc_values() {
            self.fail_if_not_indexed()?;
            let keyed = self.indexed_value_for_search(value);
            let text = crate::multi_term::plain_text(format!("{}*", String::from_utf8_lossy(&keyed)));
            return Ok(automaton_query(self.name(), ops::prefix_automaton(&keyed), false, true, text));
        }
        if !self.indexed && !self.doc_values {
            return Err(failed(format!(
                "Cannot search on field [{}] since it is not indexed nor has doc values.",
                self.name()
            )));
        }
        let code_points: Vec<i32> = value.chars().map(|c| c as i32).collect();
        let prefix = if case_insensitive {
            // AutomatonQueries.caseInsensitivePrefix
            let chars: Vec<Automaton> = code_points.iter().map(|&c| ops::make_case_insensitive_char(c)).collect();
            let mut list: Vec<&Automaton> = chars.iter().collect();
            let any = ops::make_any_string();
            list.push(&any);
            ops::concatenate(&list).map_err(automaton_failure)?
        } else {
            ops::concatenate(&[&ops::make_string(&code_points), &ops::make_any_string()]).map_err(automaton_failure)?
        };
        self.keyed_query(prefix)
    }

    fn check_expensive(&self, refusal: fn() -> String) -> Result<(), DslError> {
        if self.expensive_refused {
            return Err(crate::dsl::expensive::refused(refusal()));
        }
        Ok(())
    }

    /// termQueryCaseInsensitive: the key, then the value in any case
    pub fn term_case_insensitive(&self, value: &str) -> Result<Query, DslError> {
        let chars: Vec<Automaton> = value.chars().map(|c| ops::make_case_insensitive_char(c as i32)).collect();
        let list: Vec<&Automaton> = chars.iter().collect();
        let automaton = ops::concatenate(&list).map_err(automaton_failure)?;
        self.keyed_query(automaton)
    }

    /// keyedQuery: `key\0` exactly, then what `value` accepts, determinized;
    /// over the terms, else (doc values only) over the doc values
    fn keyed_query(&self, value: Automaton) -> Result<Query, DslError> {
        let key: Vec<i32> = keyed_value(self.key, "").chars().map(|c| c as i32).collect();
        let keyed = ops::concatenate(&[&ops::make_string(&key), &value]).map_err(automaton_failure)?;
        let automaton = ops::determinize(keyed, DEFAULT_DETERMINIZE_WORK_LIMIT).map_err(automaton_failure)?;
        if self.only_doc_values() {
            return Ok(self.doc_values_query(DvMatcher::Automaton { automaton: Arc::new(automaton), binary: false, text: None }));
        }
        Ok(automaton_query(self.name(), automaton, false, false, None))
    }
}

/// fuzzyQuery, regexpQuery and wildcardQuery of a key.
pub(crate) fn unsupported_on_keyed(query: &str) -> DslError {
    failed(format!("[{query}] queries are not currently supported on keyed [flattened] fields."))
}

/// StringFieldType.rangeQuery on the root field: a TermRangeQuery over
/// its terms.
pub(crate) fn root_range(
    field: &str,
    indexed: bool,
    lower: Option<&str>,
    upper: Option<&str>,
    include_lower: bool,
    include_upper: bool,
) -> Result<Query, DslError> {
    if !indexed {
        return Err(failed(format!("Cannot search on field [{field}] since it is not indexed.")));
    }
    let (lower, upper) = (lower.map(str::as_bytes), upper.map(str::as_bytes));
    let automaton = ops::term_range_automaton(lower, upper, include_lower, include_upper);
    let text = crate::multi_term::term_range_text(lower, upper, include_lower, include_upper);
    Ok(automaton_query(field.to_string(), automaton, false, true, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: KeyedField = KeyedField { root: "f", key: "k", indexed: true, doc_values: true, split: None, expensive_refused: false };

    fn accepts(q: &Query, term: &str) -> bool {
        match q {
            Query::Automaton { automaton, binary, .. } => automaton.accepts_term(term.as_bytes(), *binary),
            Query::DocValues { matcher: DvMatcher::Automaton { automaton, binary, .. }, .. } => {
                automaton.accepts_term(term.as_bytes(), *binary)
            }
            other => panic!("not an automaton: {other:?}"),
        }
    }

    #[test]
    fn keyed_queries_stay_within_their_key() {
        assert_eq!(K.term("v").unwrap(), Query::Term { field: "f._keyed".into(), term: b"k\0v".to_vec() });
        let exists = K.exists();
        assert!(accepts(&exists, "k\0") && accepts(&exists, "k\0v") && !accepts(&exists, "kk\0v"));
        // one open bound: the key's slice
        let r = K.range(Some("b"), None, true, false).unwrap();
        assert!(accepts(&r, "k\0b") && accepts(&r, "k\0zz") && !accepts(&r, "k\0a") && !accepts(&r, "l\0c"));
        let r = K.range(None, Some("b"), false, false).unwrap();
        assert!(accepts(&r, "k\0") && accepts(&r, "k\0a") && !accepts(&r, "k\0b") && !accepts(&r, "j\0a"));
        assert!(K.range(None, None, true, true).is_err());
        // a case-insensitive term matches the key exactly
        let ci = K.term_case_insensitive("FOO").unwrap();
        assert!(accepts(&ci, "k\0foo") && accepts(&ci, "k\0Foo") && !accepts(&ci, "K\0foo") && !accepts(&ci, "k\0foox"));
        let p = K.prefix("fO", true).unwrap();
        assert!(accepts(&p, "k\0Foo") && !accepts(&p, "K\0foo"));
        let dv = KeyedField { indexed: false, ..K };
        assert!(matches!(dv.prefix("Fo", false).unwrap(), Query::DocValues { .. }));
        assert!(dv.range(Some("a"), None, true, true).is_err());
        // binary doc values in document order: the slots' keyed values
        let layout = FlattenedLayout {
            binary: true,
            array_order: true,
            root_doc_values: false,
            exact: true,
            ignored_binary: true,
            ignore_above: None,
            max_keyed_value_length: 8,
        };
        let binary = KeyedField { indexed: false, split: keyed_split(layout), ..K };
        let Query::BinaryDocValues { split, matcher, .. } = binary.term("v").unwrap() else { panic!("a binary doc values query") };
        let blob = es_data::synthetic::encode_keyed_in_order(&[(b"k\0v".to_vec(), false), (b"k\0".to_vec(), true)]);
        assert_eq!((split.0)(&blob, Some(2)).unwrap(), vec![Some(b"k\0v".to_vec()), None]);
        assert!(matcher.accepts(b"k\0v") && !matcher.accepts(b"k\0"));
    }

    #[test]
    fn keys_strip_to_their_values() {
        assert_eq!(strip_key(b"a.b\0x", Some("a.b")), Some(b"x".to_vec()));
        assert_eq!(strip_key(b"a.b\0x", Some("a")), None);
        assert_eq!(strip_key(b"a.b\0x", None), Some(b"x".to_vec()));
    }
}
