// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources, under lucene/core/src/java/org/apache/lucene/:
//   search/Sort.java (toString)
//   search/SortField.java (Type, readType, Provider, serialize, getIndexSorter, toString)
//   search/SortedNumericSortField.java (Provider, serialize, getIndexSorter, toString)
//   search/SortedSetSortField.java (Provider, serialize, getIndexSorter, toString)
//   search/SortedNumericSelector.java, search/SortedSetSelector.java
//   search/BinarySortField.java (Provider, serialize, comparator, getIndexSorter, toString)
//   index/SortFieldProvider.java, index/IndexSorter.java (Int/Long/Float/Double/String/BinarySorter)
//   index/Sorter.java (sort, sortAndLeaveUnpacked), index/MultiSorter.java
//   index/IndexWriter.java (isCongruentSort)
//
// Index sorting: the order IndexWriterConfig.setIndexSort imposes on the
// documents of every segment, written into each segment's .si (the sort
// field's SortFieldProvider name, then the provider's serialization).
// Elasticsearch sorts with SortedNumericSortField (numeric fields),
// SortedSetSortField (keyword-like fields) and a plain STRING SortField
// (the _tsid of a time_series index); those three providers are ported,
// with BinarySortField (fields that keep their values in BINARY doc
// values) and a registry for its subclasses' providers, which derive the
// key from the bytes as the codec family defining them encodes them.
//
// A flush sorts the buffered documents (Sorter.sort): every sort field
// gives each document a comparable key read from the buffer's doc values
// (missing documents take the field's missing value), a document of a
// block takes the keys of its parent (the block's last document), and
// equal keys keep the docID order. A merge interleaves its already sorted
// segments (MultiSorter.sort): a k-way merge on the same keys, global
// ordinals standing in for each segment's ordinals, ties broken by reader
// then docID; it reports no doc map when the segments do not interleave,
// and the merge then copies them one after another.
//
// JVM artifacts not carried over: TimSorter over an int[] with its
// save/restore scratch (any stable sort gives the same permutation, the
// comparator ending on the docID), PackedLongValues doc maps (plain
// vectors), the PriorityQueue of MultiSorter (a scan of the leaves' heads:
// the order is total, so the merged sequence is the same), the
// NumericDocValues views (keys are read into a vector per field, as
// getDocComparator does).

use std::cmp::Ordering;
use std::fmt;
use std::sync::RwLock;

use crate::input::ByteSliceInput;
use crate::numeric_points::{double_to_sortable_long, float_to_sortable_int};
use crate::output::Output;
use crate::{CorruptIndex, Result};

/// SortField.Type of a numeric sort field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumericType {
    Int,
    Long,
    Float,
    Double,
}

impl NumericType {
    /// Type.toString
    pub fn name(self) -> &'static str {
        match self {
            NumericType::Int => "INT",
            NumericType::Long => "LONG",
            NumericType::Float => "FLOAT",
            NumericType::Double => "DOUBLE",
        }
    }
}

/// SortedNumericSelector.Type (ordinal order)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumericSelector {
    Min,
    Max,
}

/// SortedSetSelector.Type (ordinal order)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetSelector {
    Min,
    Max,
    MiddleMin,
    MiddleMax,
}

/// The missing value of a SortedNumericSortField, of the field's type.
#[derive(Clone, Copy, Debug)]
pub enum NumericMissing {
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
}

impl PartialEq for NumericMissing {
    /// Objects.equals of the boxed values (Float.equals and Double.equals
    /// compare floatToIntBits / doubleToLongBits)
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (NumericMissing::Int(a), NumericMissing::Int(b)) => a == b,
            (NumericMissing::Long(a), NumericMissing::Long(b)) => a == b,
            (NumericMissing::Float(a), NumericMissing::Float(b)) => float_bits(*a) == float_bits(*b),
            (NumericMissing::Double(a), NumericMissing::Double(b)) => double_bits(*a) == double_bits(*b),
            _ => false,
        }
    }
}

fn float_bits(f: f32) -> u32 {
    if f.is_nan() {
        0x7fc0_0000
    } else {
        f.to_bits()
    }
}

fn double_bits(d: f64) -> u64 {
    if d.is_nan() {
        0x7ff8_0000_0000_0000
    } else {
        d.to_bits()
    }
}

/// SortField.STRING_FIRST / STRING_LAST
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StringMissing {
    First,
    Last,
}

/// The type and missing value of a plain SortField that can sort an index
/// (SortField.getIndexSorter: STRING over SORTED doc values, the numeric
/// types over NUMERIC doc values).
#[derive(Clone, Debug, PartialEq)]
pub enum PlainKind {
    String(Option<StringMissing>),
    Numeric(NumericType, Option<NumericMissing>),
}

impl PlainKind {
    /// Type.toString
    pub fn type_name(&self) -> &'static str {
        match self {
            PlainKind::String(_) => "STRING",
            PlainKind::Numeric(t, _) => t.name(),
        }
    }
}

/// A field of an index sort.
#[derive(Clone, Debug, PartialEq)]
pub enum SortField {
    /// SortedNumericSortField over SORTED_NUMERIC (or NUMERIC) doc values
    SortedNumeric {
        field: String,
        numeric_type: NumericType,
        reverse: bool,
        selector: NumericSelector,
        missing: Option<NumericMissing>,
    },
    /// SortedSetSortField over SORTED_SET (or SORTED) doc values
    SortedSet { field: String, reverse: bool, selector: SetSelector, missing: Option<StringMissing> },
    /// SortField over single-valued SORTED (STRING) or NUMERIC doc values
    Plain { field: String, kind: PlainKind, reverse: bool },
    /// BinarySortField over BINARY doc values: the unsigned byte order of
    /// each document's key, the bytes themselves or, for a subclass, what
    /// its registered provider derives from them
    Binary { field: String, reverse: bool, missing: Option<StringMissing>, subclass: Option<BinarySubclass> },
}

/// A BinarySortField subclass as a segment records it: the name of its
/// SortFieldProvider and the ints that provider writes after the missing
/// value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BinarySubclass {
    pub provider: String,
    pub params: Vec<i32>,
}

/// The SortFieldProvider of a BinarySortField subclass, registered by the
/// codec family that defines it (the provider SPI). Its serialization is
/// BinarySortField's followed by `params` ints.
#[derive(Clone, Copy)]
pub struct BinarySortProvider {
    pub name: &'static str,
    /// how many ints follow the missing value
    pub params: usize,
    /// readSortField's checks of those ints (the message of the
    /// CorruptIndexException it throws)
    pub check: fn(&[i32]) -> std::result::Result<(), String>,
    /// the NUMERIC doc values field getSortKeyDocValues reads beside the
    /// field's binary values, if any
    pub companion: fn(field: &str, params: &[i32]) -> Option<String>,
    /// getSortKeyDocValues: a document's key from its bytes and its
    /// companion value (None when the segment has no companion field);
    /// None sorts the document as missing
    pub key: fn(params: &[i32], blob: &[u8], companion: Option<i64>) -> std::result::Result<Option<Vec<u8>>, String>,
}

static BINARY_SORT_PROVIDERS: RwLock<Vec<BinarySortProvider>> = RwLock::new(Vec::new());

/// Registers a BinarySortField subclass's provider (idempotent by name).
pub fn register_binary_sort_provider(provider: BinarySortProvider) {
    let mut providers = BINARY_SORT_PROVIDERS.write().unwrap_or_else(|e| e.into_inner());
    if !providers.iter().any(|p| p.name == provider.name) {
        providers.push(provider);
    }
}

fn binary_sort_provider(name: &str) -> Option<BinarySortProvider> {
    BINARY_SORT_PROVIDERS.read().unwrap_or_else(|e| e.into_inner()).iter().find(|p| p.name == name).copied()
}

const SORTED_NUMERIC_PROVIDER: &str = "SortedNumericSortField";
const SORTED_SET_PROVIDER: &str = "SortedSetSortField";
const PLAIN_PROVIDER: &str = "SortField";
const BINARY_PROVIDER: &str = "BinarySortField";

impl SortField {
    pub fn field(&self) -> &str {
        match self {
            SortField::SortedNumeric { field, .. }
            | SortField::SortedSet { field, .. }
            | SortField::Plain { field, .. }
            | SortField::Binary { field, .. } => field,
        }
    }

    pub fn reverse(&self) -> bool {
        match self {
            SortField::SortedNumeric { reverse, .. }
            | SortField::SortedSet { reverse, .. }
            | SortField::Plain { reverse, .. }
            | SortField::Binary { reverse, .. } => *reverse,
        }
    }

    /// Whether the field's IndexSorter reads ordinals (a StringSorter), not
    /// numbers.
    pub fn reads_ordinals(&self) -> bool {
        matches!(self, SortField::SortedSet { .. } | SortField::Plain { kind: PlainKind::String(_), .. })
    }

    /// The doc values types (DocValuesType names) the field's IndexSorter
    /// reads: DocValues.getSortedNumeric / getSortedSet accept the single
    /// valued type too, getSorted / getNumeric only their own.
    pub fn doc_values_types(&self) -> &'static [&'static str] {
        match self {
            SortField::SortedNumeric { .. } => &["SORTED_NUMERIC", "NUMERIC"],
            SortField::SortedSet { .. } => &["SORTED", "SORTED_SET"],
            SortField::Plain { kind: PlainKind::String(_), .. } => &["SORTED"],
            SortField::Plain { kind: PlainKind::Numeric(..), .. } => &["NUMERIC"],
            SortField::Binary { .. } => &["BINARY"],
        }
    }

    /// DocValues.checkField: the error for a sort field whose field has
    /// doc values of the type `actual` the sorter cannot read.
    pub fn unexpected_doc_values(&self, actual: &str) -> String {
        let expected = self.doc_values_types();
        let expected = if expected.len() == 1 {
            format!("(expected={}", expected[0])
        } else {
            format!("(expected one of [{}]", expected.join(", "))
        };
        format!(
            "unexpected docvalues type {actual} for field '{}' {expected}). Re-index with correct docvalues type.",
            self.field()
        )
    }

    /// IndexSorter.getProviderName
    pub fn provider_name(&self) -> &str {
        match self {
            SortField::SortedNumeric { .. } => SORTED_NUMERIC_PROVIDER,
            SortField::SortedSet { .. } => SORTED_SET_PROVIDER,
            SortField::Plain { .. } => PLAIN_PROVIDER,
            SortField::Binary { subclass: None, .. } => BINARY_PROVIDER,
            SortField::Binary { subclass: Some(sub), .. } => &sub.provider,
        }
    }

    /// Lucene99SegmentInfoFormat.write of one sort field: the provider's
    /// name, then SortFieldProvider.write (the provider's serialize).
    pub fn write(&self, out: &mut Output) {
        out.write_string(self.provider_name());
        match self {
            SortField::SortedNumeric { field, numeric_type, reverse, selector, missing } => {
                out.write_string(field);
                out.write_string(numeric_type.name());
                out.write_le_i32(*reverse as i32);
                out.write_le_i32(*selector as i32);
                match missing {
                    None => out.write_le_i32(0),
                    Some(m) => {
                        out.write_le_i32(1);
                        write_numeric_missing(out, m);
                    }
                }
            }
            SortField::SortedSet { field, reverse, selector, missing } => {
                out.write_string(field);
                out.write_le_i32(*reverse as i32);
                out.write_le_i32(*selector as i32);
                out.write_le_i32(match missing {
                    None => 0,
                    Some(StringMissing::First) => 1,
                    Some(StringMissing::Last) => 2,
                });
            }
            // SortField.serialize
            SortField::Plain { field, kind, reverse } => {
                out.write_string(field);
                out.write_string(kind.type_name());
                out.write_le_i32(*reverse as i32);
                match kind {
                    PlainKind::String(None) | PlainKind::Numeric(_, None) => out.write_le_i32(0),
                    PlainKind::String(Some(m)) => {
                        out.write_le_i32(1);
                        out.write_le_i32(match m {
                            StringMissing::Last => 0,
                            StringMissing::First => 1,
                        });
                    }
                    PlainKind::Numeric(_, Some(m)) => {
                        out.write_le_i32(1);
                        write_numeric_missing(out, m);
                    }
                }
            }
            // BinarySortField.serialize, then a subclass's own ints
            SortField::Binary { field, reverse, missing, subclass } => {
                out.write_string(field);
                out.write_le_i32(*reverse as i32);
                out.write_le_i32(match missing {
                    None => 0,
                    Some(StringMissing::First) => 1,
                    Some(StringMissing::Last) => 2,
                });
                for p in subclass.iter().flat_map(|s| &s.params) {
                    out.write_le_i32(*p);
                }
            }
        }
    }

    /// Lucene99SegmentInfoFormat.read of one sort field
    /// (SortFieldProvider.forName(name).readSortField).
    pub fn read(input: &mut ByteSliceInput) -> Result<SortField> {
        let provider = input.read_string()?;
        match provider.as_str() {
            SORTED_NUMERIC_PROVIDER => {
                let field = input.read_string()?;
                let type_name = input.read_string()?;
                let numeric_type = match type_name.as_str() {
                    "INT" => NumericType::Int,
                    "LONG" => NumericType::Long,
                    "FLOAT" => NumericType::Float,
                    "DOUBLE" => NumericType::Double,
                    other => {
                        // SortField.readType (a type the numeric sort's
                        // getIndexSorter asserts away)
                        return Err(CorruptIndex::msg(
                            input.position(),
                            format!("Can't deserialize SortField - unknown type {other}"),
                        ));
                    }
                };
                let reverse = input.read_le_i32()? == 1;
                let selector = match input.read_le_i32()? {
                    0 => NumericSelector::Min,
                    1 => NumericSelector::Max,
                    other => {
                        return Err(CorruptIndex::msg(
                            input.position(),
                            format!("Can't deserialize SortedNumericSortField - unknown selector type {other}"),
                        ))
                    }
                };
                let missing = if input.read_le_i32()? == 1 { Some(read_numeric_missing(input, numeric_type)?) } else { None };
                Ok(SortField::SortedNumeric { field, numeric_type, reverse, selector, missing })
            }
            SORTED_SET_PROVIDER => {
                let field = input.read_string()?;
                let reverse = input.read_le_i32()? == 1;
                let selector = match input.read_le_i32()? {
                    0 => SetSelector::Min,
                    1 => SetSelector::Max,
                    2 => SetSelector::MiddleMin,
                    3 => SetSelector::MiddleMax,
                    other => {
                        return Err(CorruptIndex::msg(
                            input.position(),
                            format!("Cannot deserialize SortedSetSortField: unknown selector type {other}"),
                        ))
                    }
                };
                let missing = match input.read_le_i32()? {
                    1 => Some(StringMissing::First),
                    2 => Some(StringMissing::Last),
                    _ => None,
                };
                Ok(SortField::SortedSet { field, reverse, selector, missing })
            }
            // SortField.Provider.readSortField
            PLAIN_PROVIDER => {
                let field = input.read_string()?;
                let type_name = input.read_string()?;
                let reverse = input.read_le_i32()? == 1;
                let has_missing = input.read_le_i32()? == 1;
                let numeric_type = match type_name.as_str() {
                    "STRING" => {
                        let missing = if has_missing {
                            Some(if input.read_le_i32()? == 1 { StringMissing::First } else { StringMissing::Last })
                        } else {
                            None
                        };
                        return Ok(SortField::Plain { field, kind: PlainKind::String(missing), reverse });
                    }
                    "INT" => NumericType::Int,
                    "LONG" => NumericType::Long,
                    "FLOAT" => NumericType::Float,
                    "DOUBLE" => NumericType::Double,
                    // Type.valueOf: the types a sort can have but an index
                    // sort cannot (IndexWriterConfig.setIndexSort refuses
                    // them, so no segment carries one)
                    "SCORE" | "DOC" | "CUSTOM" | "STRING_VAL" | "REWRITEABLE" => {
                        let message = if has_missing {
                            format!("Cannot deserialize sort of type {type_name}")
                        } else {
                            format!("Cannot sort index with sort field of type {type_name}")
                        };
                        return Err(CorruptIndex::msg(input.position(), message));
                    }
                    other => {
                        return Err(CorruptIndex::msg(
                            input.position(),
                            format!("Can't deserialize SortField - unknown type {other}"),
                        ))
                    }
                };
                let missing = if has_missing { Some(read_numeric_missing(input, numeric_type)?) } else { None };
                Ok(SortField::Plain { field, kind: PlainKind::Numeric(numeric_type, missing), reverse })
            }
            // BinarySortField.Provider.readSortField, and a registered
            // subclass's provider
            name if name == BINARY_PROVIDER || binary_sort_provider(name).is_some() => {
                let field = input.read_string()?;
                let reverse = input.read_le_i32()? == 1;
                let missing = match input.read_le_i32()? {
                    1 => Some(StringMissing::First),
                    2 => Some(StringMissing::Last),
                    _ => None,
                };
                let subclass = match binary_sort_provider(name) {
                    Some(p) if name != BINARY_PROVIDER => {
                        let mut params = Vec::with_capacity(p.params);
                        for _ in 0..p.params {
                            params.push(input.read_le_i32()?);
                        }
                        (p.check)(&params).map_err(|m| CorruptIndex::msg(input.position(), m))?;
                        Some(BinarySubclass { provider: name.to_string(), params })
                    }
                    _ => None,
                };
                Ok(SortField::Binary { field, reverse, missing, subclass })
            }
            // NamedSPILoader.lookup: the providers this port knows
            other => Err(CorruptIndex::msg(
                input.position(),
                format!(
                    "An SPI class of type org.apache.lucene.index.SortFieldProvider with name '{other}' does not exist"
                ),
            )),
        }
    }

    /// IndexSorter.getDocComparator / getComparableProviders: the key of
    /// every document of a segment, for documents 0..max_doc. `values`
    /// yields (doc, values) in ascending doc order: for a numeric field the
    /// doc's values as the doc values store them (ascending; floating point
    /// values as NumericUtils sortable bits), for a string field its
    /// ordinals (ascending; segment ordinals at a flush, global ordinals at
    /// a merge). `merge`: the comparable-provider form (a merge), else the
    /// doc-comparator form (a flush); they differ only in the int sort's
    /// truncation.
    pub fn keys<'a>(&self, max_doc: usize, values: impl Iterator<Item = (i32, &'a [i64])>, merge: bool) -> Vec<i64> {
        match self {
            SortField::SortedNumeric { numeric_type, selector, missing, .. } => {
                let mut keys = vec![numeric_missing_key(*numeric_type, missing); max_doc];
                for (doc, vs) in values {
                    // SortedNumericSelector.wrap: a single value as it is,
                    // else the min (first) or max (last) of the sorted values
                    let Some(v) = (match selector {
                        NumericSelector::Min => vs.first(),
                        NumericSelector::Max => vs.last(),
                    }) else {
                        continue;
                    };
                    keys[doc as usize] = match numeric_type {
                        // IntSorter.getDocComparator casts to int
                        NumericType::Int if !merge => *v as i32 as i64,
                        // Float.compare / Double.compare order the values as
                        // their sortable bits do (which the doc values store)
                        NumericType::Float => *v as i32 as i64,
                        _ => *v,
                    };
                }
                keys
            }
            SortField::SortedSet { selector, missing, .. } => {
                // StringSorter: STRING_LAST sorts missing documents last,
                // anything else (STRING_FIRST, unset) first
                let missing_key = if *missing == Some(StringMissing::Last) { i32::MAX as i64 } else { i32::MIN as i64 };
                let mut keys = vec![missing_key; max_doc];
                for (doc, ords) in values {
                    if ords.is_empty() {
                        continue;
                    }
                    let n = ords.len();
                    keys[doc as usize] = match selector {
                        SetSelector::Min => ords[0],
                        SetSelector::Max => ords[n - 1],
                        SetSelector::MiddleMin => ords[(n - 1) / 2],
                        SetSelector::MiddleMax => ords[n / 2],
                    };
                }
                keys
            }
            // StringSorter over SORTED doc values: the document's ordinal
            SortField::Plain { kind: PlainKind::String(missing), .. } => {
                let missing_key = if *missing == Some(StringMissing::Last) { i32::MAX as i64 } else { i32::MIN as i64 };
                let mut keys = vec![missing_key; max_doc];
                for (doc, ords) in values {
                    if let Some(o) = ords.first() {
                        keys[doc as usize] = *o;
                    }
                }
                keys
            }
            // Int/Long/Float/DoubleSorter over NUMERIC doc values
            SortField::Plain { kind: PlainKind::Numeric(numeric_type, missing), .. } => {
                let mut keys = vec![numeric_missing_key(*numeric_type, missing); max_doc];
                for (doc, vs) in values {
                    let Some(v) = vs.first() else {
                        continue;
                    };
                    keys[doc as usize] = match numeric_type {
                        NumericType::Int if !merge => *v as i32 as i64,
                        NumericType::Int | NumericType::Long => *v,
                        // Float.intBitsToFloat / Double.longBitsToDouble of
                        // the stored bits, ordered by Float.compare /
                        // Double.compare: the order of the sortable bits of
                        // the value (all NaNs equal)
                        NumericType::Float => {
                            float_to_sortable_int(f32::from_bits(float_bits(f32::from_bits(*v as u32)))) as i64
                        }
                        NumericType::Double => {
                            double_to_sortable_long(f64::from_bits(double_bits(f64::from_bits(*v as u64))))
                        }
                    };
                }
                keys
            }
            // binary keys are bytes, ranked by binary_ranks; a field
            // without values leaves every document missing
            SortField::Binary { .. } => {
                debug_assert!(values.count() == 0, "binary sort keys come from binary_ranks");
                vec![self.binary_missing_key(); max_doc]
            }
        }
    }

    /// BinarySortField's comparator: a missing document sorts before every
    /// key, after every one with STRING_LAST (reverse then flips both).
    fn binary_missing_key(&self) -> i64 {
        match self {
            SortField::Binary { missing: Some(StringMissing::Last), .. } => i64::MAX,
            _ => i64::MIN,
        }
    }

    /// The NUMERIC doc values field a binary sort's getSortKeyDocValues
    /// reads beside the field's own values (a subclass's companion).
    pub fn binary_companion(&self) -> Option<String> {
        match self {
            SortField::Binary { field, subclass: Some(sub), .. } => {
                binary_sort_provider(&sub.provider).and_then(|p| (p.companion)(field, &sub.params))
            }
            _ => None,
        }
    }

    /// getSortKeyDocValues for one document of a binary sort: the bytes
    /// of its field (BinarySortField), or the key a subclass derives from
    /// them and its companion value (None when the segment has no
    /// companion field). None: the document sorts as missing.
    pub fn binary_key(&self, blob: &[u8], companion: Option<i64>) -> std::result::Result<Option<Vec<u8>>, String> {
        match self {
            SortField::Binary { subclass: None, .. } => Ok(Some(blob.to_vec())),
            SortField::Binary { subclass: Some(sub), .. } => match binary_sort_provider(&sub.provider) {
                Some(p) => (p.key)(&sub.params, blob, companion),
                None => Err(format!(
                    "An SPI class of type org.apache.lucene.index.SortFieldProvider with name '{}' does not exist",
                    sub.provider
                )),
            },
            _ => Err(format!("sort field {self} does not read binary doc values")),
        }
    }

    /// IndexSorter.BinarySorter: the documents' keys (per reader, per
    /// document; None for a document without one) as comparable numbers,
    /// their ranks in the unsigned byte order of the keys of all readers
    /// (equal keys, equal ranks), the missing documents first or last.
    pub fn binary_ranks(&self, per_reader: &[Vec<Option<Vec<u8>>>]) -> Vec<Vec<i64>> {
        let mut all: Vec<&Vec<u8>> = per_reader.iter().flatten().flatten().collect();
        all.sort();
        all.dedup();
        let missing = self.binary_missing_key();
        per_reader
            .iter()
            .map(|docs| {
                docs.iter()
                    .map(|k| match k {
                        Some(k) => all.binary_search(&k).expect("key in the union") as i64,
                        None => missing,
                    })
                    .collect()
            })
            .collect()
    }
}

/// The key of a document without a value: the missing value, or 0 when
/// unset (Int/Long/Float/DoubleSorter).
fn numeric_missing_key(numeric_type: NumericType, missing: &Option<NumericMissing>) -> i64 {
    match (numeric_type, missing) {
        (NumericType::Int, Some(NumericMissing::Int(v))) => *v as i64,
        (NumericType::Long, Some(NumericMissing::Long(v))) => *v,
        (NumericType::Float, Some(NumericMissing::Float(v))) => float_to_sortable_int(*v) as i64,
        (NumericType::Double, Some(NumericMissing::Double(v))) => double_to_sortable_long(*v),
        (NumericType::Float, _) => float_to_sortable_int(0.0) as i64,
        (NumericType::Double, _) => double_to_sortable_long(0.0),
        _ => 0,
    }
}

/// The missing value of a numeric sort field as SortedNumericSortField and
/// SortField serialize it (floating point values as their sortable bits).
fn write_numeric_missing(out: &mut Output, m: &NumericMissing) {
    match m {
        NumericMissing::Int(v) => out.write_le_i32(*v),
        NumericMissing::Long(v) => out.write_le_i64(*v),
        NumericMissing::Float(v) => out.write_le_i32(float_to_sortable_int(*v)),
        NumericMissing::Double(v) => out.write_le_i64(double_to_sortable_long(*v)),
    }
}

fn read_numeric_missing(input: &mut ByteSliceInput, numeric_type: NumericType) -> Result<NumericMissing> {
    Ok(match numeric_type {
        NumericType::Int => NumericMissing::Int(input.read_le_i32()?),
        NumericType::Long => NumericMissing::Long(input.read_le_i64()?),
        NumericType::Float => NumericMissing::Float(sortable_int_to_float(input.read_le_i32()?)),
        NumericType::Double => NumericMissing::Double(sortable_long_to_double(input.read_le_i64()?)),
    })
}

/// Integer/Long toString; floating point values in Rust's shortest form
/// (Java's Float.toString differs in notation for some values: error
/// messages only)
fn fmt_numeric_missing(f: &mut fmt::Formatter<'_>, m: &NumericMissing) -> fmt::Result {
    match m {
        NumericMissing::Int(v) => write!(f, " missingValue={v}"),
        NumericMissing::Long(v) => write!(f, " missingValue={v}"),
        NumericMissing::Float(v) => write!(f, " missingValue={}", java_float(*v as f64)),
        NumericMissing::Double(v) => write!(f, " missingValue={}", java_float(*v)),
    }
}

/// NumericUtils.sortableIntToFloat
fn sortable_int_to_float(i: i32) -> f32 {
    f32::from_bits((i ^ ((i >> 31) & 0x7fff_ffff)) as u32)
}

/// NumericUtils.sortableLongToDouble
fn sortable_long_to_double(l: i64) -> f64 {
    f64::from_bits((l ^ ((l >> 63) & 0x7fff_ffff_ffff_ffff)) as u64)
}

impl fmt::Display for SortField {
    /// SortedNumericSortField.toString / SortedSetSortField.toString
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SortField::SortedNumeric { field, numeric_type, reverse, selector, missing } => {
                write!(f, "<sortednumeric: \"{field}\">")?;
                if *reverse {
                    f.write_str("!")?;
                }
                if let Some(m) = missing {
                    fmt_numeric_missing(f, m)?;
                }
                let sel = match selector {
                    NumericSelector::Min => "MIN",
                    NumericSelector::Max => "MAX",
                };
                write!(f, " selector={sel} type={}", numeric_type.name())
            }
            SortField::SortedSet { field, reverse, selector, missing } => {
                write!(f, "<sortedset: \"{field}\">")?;
                if *reverse {
                    f.write_str("!")?;
                }
                match missing {
                    Some(StringMissing::First) => f.write_str(" missingValue=SortField.STRING_FIRST")?,
                    Some(StringMissing::Last) => f.write_str(" missingValue=SortField.STRING_LAST")?,
                    None => {}
                }
                let sel = match selector {
                    SetSelector::Min => "MIN",
                    SetSelector::Max => "MAX",
                    SetSelector::MiddleMin => "MIDDLE_MIN",
                    SetSelector::MiddleMax => "MIDDLE_MAX",
                };
                write!(f, " selector={sel}")
            }
            // SortField.toString
            SortField::Plain { field, kind, reverse } => {
                let tag = match kind {
                    PlainKind::String(_) => "string",
                    PlainKind::Numeric(NumericType::Int, _) => "int",
                    PlainKind::Numeric(NumericType::Long, _) => "long",
                    PlainKind::Numeric(NumericType::Float, _) => "float",
                    PlainKind::Numeric(NumericType::Double, _) => "double",
                };
                write!(f, "<{tag}: \"{field}\">")?;
                if *reverse {
                    f.write_str("!")?;
                }
                match kind {
                    PlainKind::String(Some(StringMissing::First)) => f.write_str(" missingValue=SortField.STRING_FIRST"),
                    PlainKind::String(Some(StringMissing::Last)) => f.write_str(" missingValue=SortField.STRING_LAST"),
                    PlainKind::Numeric(_, Some(m)) => fmt_numeric_missing(f, m),
                    _ => Ok(()),
                }
            }
            // BinarySortField.toString (its subclasses keep it)
            SortField::Binary { field, reverse, missing, .. } => {
                write!(f, "<binary: \"{field}\">")?;
                if *reverse {
                    f.write_str("!")?;
                }
                match missing {
                    Some(StringMissing::First) => f.write_str(" missingValue=SortField.STRING_FIRST"),
                    Some(StringMissing::Last) => f.write_str(" missingValue=SortField.STRING_LAST"),
                    None => Ok(()),
                }
            }
        }
    }
}

fn java_float(v: f64) -> String {
    if v.is_infinite() {
        if v > 0.0 { "Infinity" } else { "-Infinity" }.to_string()
    } else if v.is_nan() {
        "NaN".to_string()
    } else {
        format!("{v:?}")
    }
}

/// Sort.toString
pub fn sort_to_string(sort: &[SortField]) -> String {
    sort.iter().map(SortField::to_string).collect::<Vec<_>>().join(",")
}

/// IndexWriter.isCongruentSort: `index_sort` is a prefix of `other`.
pub fn is_congruent_sort(index_sort: &[SortField], other: &[SortField]) -> bool {
    index_sort.len() <= other.len() && index_sort == &other[..index_sort.len()]
}

/// For each document, the document whose keys it sorts by: itself, or with
/// blocks the next parent at or after it (BitSet.nextSetBit). A document
/// after the last parent keeps its own id (none occurs: blocks end on
/// their parent).
fn effective_docs(max_doc: usize, parents: Option<&[bool]>) -> Vec<usize> {
    let mut eff: Vec<usize> = (0..max_doc).collect();
    if let Some(p) = parents {
        let mut next = None;
        for d in (0..max_doc).rev() {
            if p[d] {
                next = Some(d);
            }
            if let Some(n) = next {
                eff[d] = n;
            }
        }
    }
    eff
}

/// Sorter.sort(maxDoc, comparators) over a flushed buffer: `keys[i]` are the
/// keys of sort field i (with its `reverse` flag), `parents` the parent
/// documents of the buffer's blocks (IndexingChain.maybeSortSegment's
/// comparator wrapper). The old-to-new doc map, or None when the documents
/// are already in order.
pub fn sort_doc_map(keys: &[(Vec<i64>, bool)], max_doc: usize, parents: Option<&[bool]>) -> Option<Vec<i32>> {
    let eff = effective_docs(max_doc, parents);
    let cmp = |a: usize, b: usize| -> Ordering {
        for (k, reverse) in keys {
            let c = k[eff[a]].cmp(&k[eff[b]]);
            if c != Ordering::Equal {
                return if *reverse { c.reverse() } else { c };
            }
        }
        a.cmp(&b) // docid order tiebreak
    };
    if (1..max_doc).all(|i| cmp(i - 1, i) != Ordering::Greater) {
        return None;
    }
    let mut new_to_old: Vec<usize> = (0..max_doc).collect();
    new_to_old.sort_by(|&a, &b| cmp(a, b));
    let mut old_to_new = vec![0i32; max_doc];
    for (new, &old) in new_to_old.iter().enumerate() {
        old_to_new[old] = new as i32;
    }
    Some(old_to_new)
}

/// One segment of a sorted merge, as MultiSorter reads it.
pub struct MergeSortInput<'a> {
    /// per sort field, the key of every document (`SortField::keys` with
    /// `merge` set, strings in global ordinals)
    pub keys: Vec<Vec<i64>>,
    /// the merge reader's live documents (None: all)
    pub live: Option<&'a [bool]>,
    /// the parent documents of its blocks (None: no blocks, or no parent
    /// field)
    pub parents: Option<Vec<bool>>,
    pub max_doc: usize,
}

/// MultiSorter.sort: per input, old doc -> merged doc (-1 for a deleted
/// document), or None when the inputs follow one another unchanged (no
/// merge sort needed).
pub fn merge_doc_maps(reverse: &[bool], inputs: &[MergeSortInput]) -> Option<Vec<Vec<i32>>> {
    let effs: Vec<Vec<usize>> = inputs.iter().map(|i| effective_docs(i.max_doc, i.parents.as_deref())).collect();
    // lessThan of the leaves' heads (reader index, docID)
    let less = |a: (usize, usize), b: (usize, usize)| -> bool {
        for (f, rev) in reverse.iter().enumerate() {
            let ka = inputs[a.0].keys[f][effs[a.0][a.1]];
            let kb = inputs[b.0].keys[f][effs[b.0][b.1]];
            let c = ka.cmp(&kb);
            if c != Ordering::Equal {
                return if *rev { c == Ordering::Greater } else { c == Ordering::Less };
            }
        }
        if a.0 != b.0 {
            a.0 < b.0
        } else {
            a.1 < b.1
        }
    };
    let mut heads: Vec<usize> = vec![0; inputs.len()];
    let mut maps: Vec<Vec<i32>> = inputs.iter().map(|i| Vec::with_capacity(i.max_doc)).collect();
    let mut mapped = 0i32;
    let mut last_reader = 0usize;
    let mut sorted = true;
    loop {
        let mut top: Option<usize> = None;
        for (r, input) in inputs.iter().enumerate() {
            if heads[r] >= input.max_doc {
                continue;
            }
            top = match top {
                Some(t) if !less((r, heads[r]), (t, heads[t])) => Some(t),
                _ => Some(r),
            };
        }
        let Some(r) = top else { break };
        if last_reader > r {
            sorted = false;
        }
        last_reader = r;
        let doc = heads[r];
        let live = inputs[r].live.is_none_or(|l| l[doc]);
        maps[r].push(if live { mapped } else { -1 });
        if live {
            mapped += 1;
        }
        heads[r] += 1;
    }
    (!sorted).then_some(maps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_sort_fields_serialize_rank_and_find_their_subclass() {
        let plain = SortField::Binary {
            field: "tag".into(),
            reverse: true,
            missing: Some(StringMissing::First),
            subclass: None,
        };
        let mut out = Output::new();
        plain.write(&mut out);
        // BinarySortField.serialize: name, field, reverse, missing (1 first)
        let mut expected = Output::new();
        expected.write_string("BinarySortField");
        expected.write_string("tag");
        expected.write_le_i32(1);
        expected.write_le_i32(1);
        assert_eq!(out.buf, expected.buf);
        assert_eq!(SortField::read(&mut ByteSliceInput::new(&out.buf)).unwrap(), plain);
        assert_eq!(plain.to_string(), "<binary: \"tag\">! missingValue=SortField.STRING_FIRST");
        assert_eq!(
            plain.unexpected_doc_values("SORTED_SET").split(" (").nth(1),
            Some("expected=BINARY). Re-index with correct docvalues type.")
        );
        // a subclass no codec registered cannot be read back
        let sub = SortField::Binary {
            field: "tag".into(),
            reverse: false,
            missing: None,
            subclass: Some(BinarySubclass { provider: "NoSuchBinarySort".into(), params: vec![1] }),
        };
        let mut out = Output::new();
        sub.write(&mut out);
        assert!(SortField::read(&mut ByteSliceInput::new(&out.buf)).is_err());
        // ranks across readers in unsigned byte order, missing last
        let last =
            SortField::Binary { field: "tag".into(), reverse: false, missing: Some(StringMissing::Last), subclass: None };
        let ranks = last.binary_ranks(&[
            vec![Some(b"b".to_vec()), None, Some(vec![0xC3])],
            vec![Some(b"a".to_vec()), Some(b"b".to_vec())],
        ]);
        assert_eq!(ranks, vec![vec![1, i64::MAX, 2], vec![0, 1]]);
        assert_eq!(last.binary_key(b"raw", None).unwrap(), Some(b"raw".to_vec()));
    }

    #[test]
    fn sort_fields_round_trip_through_their_providers() {
        let fields = vec![
            SortField::SortedNumeric {
                field: "rank".into(),
                numeric_type: NumericType::Int,
                reverse: false,
                selector: NumericSelector::Min,
                missing: Some(NumericMissing::Int(i32::MAX)),
            },
            SortField::SortedNumeric {
                field: "f".into(),
                numeric_type: NumericType::Float,
                reverse: true,
                selector: NumericSelector::Max,
                missing: Some(NumericMissing::Float(f32::NEG_INFINITY)),
            },
            SortField::SortedSet {
                field: "k".into(),
                reverse: true,
                selector: SetSelector::Max,
                missing: Some(StringMissing::First),
            },
        ];
        let mut out = Output::new();
        for f in &fields {
            f.write(&mut out);
        }
        // SortedNumericSortField: name, field, type, reverse, selector,
        // missing flag and value (little-endian ints)
        let mut expected = Output::new();
        expected.write_string("SortedNumericSortField");
        expected.write_string("rank");
        expected.write_string("INT");
        expected.write_le_i32(0);
        expected.write_le_i32(0);
        expected.write_le_i32(1);
        expected.write_le_i32(i32::MAX);
        assert_eq!(&out.buf[..expected.buf.len()], expected.buf.as_slice());
        let mut input = ByteSliceInput::new(&out.buf);
        let read: Vec<SortField> = (0..3).map(|_| SortField::read(&mut input).unwrap()).collect();
        assert_eq!(read, fields);
        assert_eq!(
            sort_to_string(&read),
            "<sortednumeric: \"rank\"> missingValue=2147483647 selector=MIN type=INT,\
             <sortednumeric: \"f\">! missingValue=-Infinity selector=MAX type=FLOAT,\
             <sortedset: \"k\">! missingValue=SortField.STRING_FIRST selector=MAX"
        );
        assert!(is_congruent_sort(&fields[..1], &fields));
        assert!(!is_congruent_sort(&fields, &fields[..1]));
    }

    #[test]
    fn plain_sort_fields_serialize_as_sort_field_provider_does() {
        // the index sort of a time_series index: _tsid (a plain STRING
        // SortField, missing last), then @timestamp descending
        let tsid = SortField::Plain {
            field: "_tsid".into(),
            kind: PlainKind::String(Some(StringMissing::Last)),
            reverse: false,
        };
        let mut out = Output::new();
        tsid.write(&mut out);
        let mut expected = Output::new();
        expected.write_string("SortField");
        expected.write_string("_tsid");
        expected.write_string("STRING");
        expected.write_le_i32(0); // reverse
        expected.write_le_i32(1); // a missing value
        expected.write_le_i32(0); // STRING_LAST
        assert_eq!(out.buf, expected.buf);
        let fields = vec![
            tsid,
            SortField::Plain {
                field: "d".into(),
                kind: PlainKind::Numeric(NumericType::Double, Some(NumericMissing::Double(-1.5))),
                reverse: true,
            },
            SortField::Plain { field: "i".into(), kind: PlainKind::Numeric(NumericType::Int, None), reverse: false },
        ];
        let mut out = Output::new();
        for f in &fields {
            f.write(&mut out);
        }
        let mut input = ByteSliceInput::new(&out.buf);
        let read: Vec<SortField> = (0..3).map(|_| SortField::read(&mut input).unwrap()).collect();
        assert_eq!(read, fields);
        assert_eq!(
            sort_to_string(&read),
            "<string: \"_tsid\"> missingValue=SortField.STRING_LAST,<double: \"d\">! missingValue=-1.5,<int: \"i\">"
        );
        // the sorter reads SORTED / NUMERIC doc values only
        assert!(fields[0].reads_ordinals());
        assert_eq!(fields[0].doc_values_types(), ["SORTED"]);
        assert_eq!(
            fields[0].unexpected_doc_values("SORTED_SET"),
            "unexpected docvalues type SORTED_SET for field '_tsid' (expected=SORTED). \
             Re-index with correct docvalues type."
        );
        // missing documents last; a document's key is its ordinal
        let ords: Vec<(i32, Vec<i64>)> = vec![(0, vec![1]), (2, vec![0])];
        assert_eq!(fields[0].keys(3, ords.iter().map(|(d, v)| (*d, v.as_slice())), false), [1, i32::MAX as i64, 0]);
        // DOUBLE stores the raw bits, ordered as Double.compare orders them
        let raw = |d: f64| d.to_bits() as i64;
        let vals: Vec<(i32, Vec<i64>)> = vec![(0, vec![raw(-2.0)]), (1, vec![raw(-0.0)]), (2, vec![raw(0.0)])];
        let keys = fields[1].keys(4, vals.iter().map(|(d, v)| (*d, v.as_slice())), false);
        assert!(keys[0] < keys[3] && keys[3] < keys[1] && keys[1] < keys[2]);
        // a type that cannot sort an index
        let mut out = Output::new();
        out.write_string("SortField");
        out.write_string("x");
        out.write_string("DOC");
        out.write_le_i32(0);
        out.write_le_i32(0);
        assert!(SortField::read(&mut ByteSliceInput::new(&out.buf)).is_err());
    }

    #[test]
    fn a_flush_sorts_stably_and_keeps_blocks_together() {
        let rank = SortField::SortedNumeric {
            field: "rank".into(),
            numeric_type: NumericType::Long,
            reverse: false,
            selector: NumericSelector::Min,
            missing: Some(NumericMissing::Long(i64::MAX)),
        };
        // doc 2 has no value: last; docs 0 and 3 tie: docID order
        let values: Vec<(i32, Vec<i64>)> = vec![(0, vec![5]), (1, vec![3, 9]), (3, vec![5])];
        let keys = rank.keys(4, values.iter().map(|(d, v)| (*d, v.as_slice())), false);
        assert_eq!(keys, [5, 3, i64::MAX, 5]);
        assert_eq!(sort_doc_map(&[(keys.clone(), false)], 4, None), Some(vec![1, 0, 3, 2]));
        // descending: the missing value still decides (it is a key)
        assert_eq!(sort_doc_map(&[(keys, true)], 4, None), Some(vec![1, 3, 0, 2]));
        // already sorted: no map
        assert_eq!(sort_doc_map(&[(vec![1, 2, 2, 3], false)], 4, None), None);
        // blocks [0,1] (parent 1) and [2] and [3,4] (parent 4): a block
        // sorts by its parent's key and stays together
        let parents = [false, true, true, false, true];
        let keys = vec![0, 9, 5, 0, 1];
        assert_eq!(sort_doc_map(&[(keys, false)], 5, Some(&parents)), Some(vec![3, 4, 2, 0, 1]));
    }

    #[test]
    fn a_merge_interleaves_sorted_segments() {
        let a = MergeSortInput { keys: vec![vec![1, 4, 6]], live: None, parents: None, max_doc: 3 };
        let live = [true, false, true];
        let b = MergeSortInput { keys: vec![vec![2, 4, 5]], live: Some(&live), parents: None, max_doc: 3 };
        // 1(a0) 2(b0) 4(a1) 4(b1, deleted) 5(b2) 6(a2); ties: reader order
        assert_eq!(merge_doc_maps(&[false], &[a, b]), Some(vec![vec![0, 2, 4], vec![1, -1, 3]]));
        let a = MergeSortInput { keys: vec![vec![1, 2]], live: None, parents: None, max_doc: 2 };
        let b = MergeSortInput { keys: vec![vec![2, 3]], live: None, parents: None, max_doc: 2 };
        assert_eq!(merge_doc_maps(&[false], &[a, b]), None, "no interleaving");
    }
}
