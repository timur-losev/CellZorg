// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/suggest/src/java/org/apache/lucene/search/suggest/document/: CompletionPostingsFormat,
//   Completion104PostingsFormat, CompletionFieldsConsumer, CompletionFieldsProducer,
//   CompletionsTermsReader, NRTSuggesterBuilder, NRTSuggester (load, encode, decode,
//   PayLoadProcessor), SuggestField (buildSuggestPayload, the reserved characters),
//   ContextSuggestField (TYPE, validate), ContextQuery (addContext's check)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The completion postings format: the postings of its fields go to the
// delegate (Lucene104, under the format's own segment suffix), and each
// field's terms become an FST in the dictionary (.lkp), from the analyzed
// form (with an end byte and dedup bytes) to the pair of the encoded
// weight and the payload (surface form, separator, doc id); the index
// (.cmp) names the delegate and, per field, where its FST starts and its
// weight range.
//
// Contract quirks kept: NRTSuggesterBuilder iterates a term's entries in
// java.util.PriorityQueue's array order (a binary heap filled by add, not
// sorted), which decides each entry's dedup byte; the index lists the
// fields in java.util.HashMap order of their names; FST.save writes the
// metadata and the nodes to the one dictionary output.

use std::collections::BTreeMap;

use crate::codec_util::ID_LENGTH;
use crate::fst::{self, ByteSequenceOutputs, Fst, FstCompiler, PairOutputs, PositiveIntOutputs};
use crate::input::ByteSliceInput;
use crate::output::Output;
use crate::postings_writer::Posting;
use crate::{CorruptIndex, Result};

pub const FORMAT_NAME: &str = "Completion104";
pub const DELEGATE_FORMAT_NAME: &str = "Lucene104";
pub const COMPLETION_CODEC_VERSION: i32 = 1;
pub const INDEX_EXTENSION: &str = "cmp";
pub const DICT_EXTENSION: &str = "lkp";

/// ConcatenateGraphFilter.SEP_LABEL (TokenStreamToAutomaton.POS_SEP)
pub const SEP_LABEL: u8 = 0x1f;
/// CompletionAnalyzer.HOLE_CHARACTER (TokenStreamToAutomaton.HOLE)
pub const HOLE_CHARACTER: u8 = 0x1e;
/// NRTSuggesterBuilder.END_BYTE
pub const END_BYTE: u8 = 0x0;
/// NRTSuggesterBuilder.PAYLOAD_SEP
pub const PAYLOAD_SEP: u8 = SEP_LABEL;
/// SuggestField.TYPE
pub const SUGGEST_FIELD_TYPE: u8 = 0;
/// ContextSuggestField.TYPE
pub const CONTEXT_FIELD_TYPE: u8 = 1;

pub type WeightPayloadOutputs = PairOutputs<PositiveIntOutputs, ByteSequenceOutputs>;

/// SuggestField's check of its value: the first reserved UTF-16 unit
/// (separator, hole, end byte), as the error message SuggestField throws.
pub fn check_reserved(value: &str) -> std::result::Result<(), String> {
    for (i, c) in value.encode_utf16().enumerate() {
        if c == SEP_LABEL as u16 || c == HOLE_CHARACTER as u16 || c == END_BYTE as u16 {
            return Err(format!(
                "Illegal input [{value}] UTF-16 codepoint [0x{c:x}] at position {i} is a reserved character"
            ));
        }
    }
    Ok(())
}

/// ContextSuggestField.validate (and ContextQuery.addContext's same
/// check of a query context): the context separator is reserved.
pub fn validate_context(context: &str) -> std::result::Result<(), String> {
    match context.encode_utf16().position(|u| u == 0x1d) {
        Some(i) => Err(format!("Illegal value [{context}] UTF-16 codepoint [0x1d] at position {i} is a reserved character")),
        None => Ok(()),
    }
}

/// SuggestField.buildSuggestPayload: the surface form, the weight + 1 and
/// the field's type, the payload of every token of the value.
pub fn suggest_payload(surface: &str, weight: i32, field_type: u8) -> Vec<u8> {
    let mut out = Output::new();
    out.write_vint(surface.len() as u32);
    out.write_bytes(surface.as_bytes());
    out.write_vint((weight as u32).wrapping_add(1));
    out.write_u8(field_type);
    out.buf
}

/// NRTSuggester.encode
pub fn encode(weight: i64) -> Result<i64> {
    if !(0..=i32::MAX as i64).contains(&weight) {
        return Err(CorruptIndex::msg(0, format!("cannot encode value: {weight}")));
    }
    Ok(i32::MAX as i64 - weight)
}

/// NRTSuggester.decode
pub fn decode(output: i64) -> i64 {
    i32::MAX as i64 - output
}

/// One entry of a term: its payload (NRTSuggester.PayLoadProcessor.make)
/// and its encoded weight; ordered by the weight (Entry.compareTo).
#[derive(Clone)]
struct Entry {
    payload: Vec<u8>,
    weight: i64,
}

/// java.util.PriorityQueue.add over Comparable entries: siftUp in the
/// heap array, whose order iteration follows.
fn priority_queue_add(queue: &mut Vec<Entry>, entry: Entry) {
    let mut k = queue.len();
    queue.push(entry.clone());
    while k > 0 {
        let parent = (k - 1) >> 1;
        if entry.weight >= queue[parent].weight {
            break;
        }
        queue[k] = queue[parent].clone();
        k = parent;
    }
    queue[k] = entry;
}

/// NRTSuggesterBuilder.maxNumArcsForDedupByte
fn max_num_arcs_for_dedup_byte(current_num_dedup_bytes: i64) -> i64 {
    let mut max_arcs = 2 * current_num_dedup_bytes + 1;
    if max_arcs >= 255 {
        return 255;
    }
    if current_num_dedup_bytes > 5 {
        max_arcs *= current_num_dedup_bytes;
    }
    max_arcs.min(255)
}

/// NRTSuggesterBuilder: the FST of one field.
struct SuggesterBuilder {
    compiler: FstCompiler<WeightPayloadOutputs>,
    analyzed: Vec<u8>,
    entries: Vec<Entry>,
    max_analyzed_paths_per_output: usize,
}

impl SuggesterBuilder {
    fn new() -> Self {
        // FSTCompiler.Builder's defaults: the current version, suffixes
        // shared within 32 MB
        Self {
            compiler: FstCompiler::with_outputs(fst::VERSION_CURRENT, Some(32.0)),
            analyzed: Vec::new(),
            entries: Vec::new(),
            max_analyzed_paths_per_output: 0,
        }
    }

    fn start_term(&mut self, analyzed: &[u8]) {
        self.analyzed.clear();
        self.analyzed.extend_from_slice(analyzed);
        self.analyzed.push(END_BYTE);
    }

    fn add_entry(&mut self, doc: i32, surface: &[u8], weight: i64) -> Result<()> {
        // PayLoadProcessor.make: surface, separator, the doc as a vint
        let mut payload = Output::new();
        payload.write_bytes(surface);
        payload.write_u8(PAYLOAD_SEP);
        payload.write_vint(doc as u32);
        priority_queue_add(&mut self.entries, Entry { payload: payload.buf, weight: encode(weight)? });
        Ok(())
    }

    fn finish_term(&mut self) {
        let mut num_arcs: i64 = 0;
        let mut num_dedup_bytes: i64 = 1;
        self.max_analyzed_paths_per_output = self.max_analyzed_paths_per_output.max(self.entries.len());
        self.analyzed.push(0);
        for entry in std::mem::take(&mut self.entries).iter() {
            if num_arcs == max_num_arcs_for_dedup_byte(num_dedup_bytes) {
                *self.analyzed.last_mut().expect("a byte") = num_arcs as u8;
                self.analyzed.push(0);
                num_arcs = 0;
                num_dedup_bytes += 1;
            }
            *self.analyzed.last_mut().expect("a byte") = num_arcs as u8;
            num_arcs += 1;
            self.compiler.add(&self.analyzed, &(entry.weight, entry.payload.clone()));
        }
    }

    /// store: the FST, then maxAnalyzedPathsPerOutput, END_BYTE and
    /// PAYLOAD_SEP; false (nothing written) for an empty FST.
    fn store(self, out: &mut Output) -> Result<bool> {
        if self.compiler.suffix_table_overflowed() {
            return Err(CorruptIndex::msg(
                0,
                "a completion field whose suggester outgrows the exact suffix table of the FST compiler is not supported yet",
            ));
        }
        let max_paths = self.max_analyzed_paths_per_output;
        let Some(fst) = self.compiler.compile() else {
            return Ok(false);
        };
        fst.save_to::<WeightPayloadOutputs>(out);
        out.write_vint(max_paths as u32);
        out.write_vint(END_BYTE as u32);
        out.write_vint(PAYLOAD_SEP as u32);
        Ok(true)
    }
}

/// CompletionMetaData: where a field's FST starts in the dictionary, its
/// weights and its type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionFieldMeta {
    pub number: i32,
    pub file_pointer: u64,
    pub min_weight: i64,
    pub max_weight: i64,
    pub field_type: u8,
}

/// A completion field as the consumer receives it: its number, name and
/// terms with their postings (each position's payload a SuggestField
/// payload).
pub struct CompletionFieldIn<'a> {
    pub number: i32,
    pub name: &'a str,
    pub terms: &'a BTreeMap<Vec<u8>, Vec<Posting>>,
}

/// CompletionFieldsConsumer.write and close for one segment: the index
/// (.cmp) and dictionary (.lkp) files of `fields` (in the order the
/// per-field format hands them over: by name). The delegate's postings
/// are written apart, under the same suffix.
pub fn write_files(seg_id: &[u8; ID_LENGTH], suffix: &str, fields: &[CompletionFieldIn]) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut dict = Output::new();
    dict.write_index_header(FORMAT_NAME, COMPLETION_CODEC_VERSION, seg_id, suffix);
    let mut seen: Vec<(String, CompletionFieldMeta)> = Vec::new();
    for field in fields {
        let mut builder = SuggesterBuilder::new();
        let mut max_weight: i64 = 0;
        let mut min_weight: i64 = i64::MAX;
        let mut field_type: Option<u8> = None;
        let mut doc_count = 0usize;
        for (term, postings) in field.terms {
            builder.start_term(term);
            for (doc_freq, posting) in postings.iter().enumerate() {
                for k in 0..posting.freq as usize {
                    let payload = posting.payloads.get(k).filter(|p| !p.is_empty()).ok_or_else(|| {
                        CorruptIndex::msg(0, format!("a position of completion field [{}] without its payload", field.name))
                    })?;
                    let mut input = ByteSliceInput::new(payload);
                    let len = input.read_vint()? as usize;
                    let surface = input.read_bytes(len)?;
                    // int arithmetic: weight + 1 wrapped for Integer.MAX_VALUE
                    let weight = input.read_vint()?.wrapping_sub(1) as i64;
                    max_weight = max_weight.max(weight);
                    min_weight = min_weight.min(weight);
                    let t = input.read_u8()?;
                    match field_type {
                        None => field_type = Some(t),
                        Some(first) if first != t => {
                            return Err(CorruptIndex::msg(0, "single field name has mixed types"));
                        }
                        Some(_) => {}
                    }
                    builder.add_entry(posting.doc, surface, weight)?;
                }
                doc_count = doc_count.max(doc_freq + 2);
            }
            builder.finish_term();
        }
        let file_pointer = dict.len();
        if builder.store(&mut dict)? {
            if doc_count == 0 {
                min_weight = 0;
            }
            seen.push((
                field.name.to_string(),
                CompletionFieldMeta {
                    number: field.number,
                    file_pointer,
                    min_weight,
                    max_weight,
                    field_type: field_type.unwrap_or(0),
                },
            ));
        }
    }
    let mut index = Output::new();
    index.write_index_header(FORMAT_NAME, COMPLETION_CODEC_VERSION, seg_id, suffix);
    index.write_string(DELEGATE_FORMAT_NAME);
    index.write_vint(seen.len() as u32);
    let names: Vec<&str> = seen.iter().map(|(n, _)| n.as_str()).collect();
    for i in crate::java_hash::hash_map_order(&names) {
        let meta = &seen[i].1;
        index.write_vint(meta.number as u32);
        index.write_vlong(meta.file_pointer);
        index.write_vlong(meta.min_weight as u64);
        index.write_vlong(meta.max_weight as u64);
        index.write_u8(meta.field_type);
    }
    index.write_footer();
    dict.write_footer();
    Ok((index.buf, dict.buf))
}

/// The index (.cmp) as CompletionFieldsProducer reads it: per field
/// number, its metadata.
pub fn read_index(cmp: &[u8], seg_id: &[u8; ID_LENGTH], suffix: &str) -> Result<Vec<CompletionFieldMeta>> {
    crate::codec_util::check_footer(cmp)?;
    let mut input = ByteSliceInput::new(cmp);
    crate::codec_util::check_index_header(&mut input, FORMAT_NAME, COMPLETION_CODEC_VERSION, COMPLETION_CODEC_VERSION, Some(seg_id), suffix)?;
    let delegate = input.read_string()?;
    if delegate != DELEGATE_FORMAT_NAME {
        return Err(CorruptIndex::msg(input.position(), format!("completion postings delegated to [{delegate}]")));
    }
    let n = input.read_vint()? as usize;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        out.push(CompletionFieldMeta {
            number: input.read_vint()?,
            file_pointer: input.read_vlong()? as u64,
            min_weight: input.read_vlong()?,
            max_weight: input.read_vlong()?,
            field_type: input.read_u8()?,
        });
    }
    Ok(out)
}

/// A field's suggester as NRTSuggester.load reads it from the dictionary.
pub struct Suggester {
    pub fst: Fst<(i64, Vec<u8>)>,
    pub max_analyzed_paths_per_output: i32,
    pub payload_sep: i32,
}

/// NRTSuggester.load at `file_pointer` of the dictionary (.lkp).
pub fn load_suggester(lkp: &[u8], seg_id: &[u8; ID_LENGTH], suffix: &str, file_pointer: u64) -> Result<Suggester> {
    crate::codec_util::check_footer(lkp)?;
    let mut header = ByteSliceInput::new(lkp);
    crate::codec_util::check_index_header(&mut header, FORMAT_NAME, COMPLETION_CODEC_VERSION, COMPLETION_CODEC_VERSION, Some(seg_id), suffix)?;
    let mut input = ByteSliceInput::new(lkp);
    input.seek(file_pointer as usize)?;
    let meta = fst::read_metadata_with::<WeightPayloadOutputs>(&mut input)?;
    let bytes = input.read_bytes(meta.num_bytes as usize)?.to_vec();
    let max_analyzed_paths_per_output = input.read_vint()?;
    let _end_byte = input.read_vint()?;
    let payload_sep = input.read_vint()?;
    Ok(Suggester {
        fst: Fst { empty_output: meta.empty_output, start_node: meta.start_node, num_bytes: meta.num_bytes, bytes },
        max_analyzed_paths_per_output,
        payload_sep,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn posting(doc: i32, payloads: Vec<Vec<u8>>) -> Posting {
        Posting {
            doc,
            freq: payloads.len() as i32,
            positions: (0..payloads.len() as i32).collect(),
            offsets: Vec::new(),
            norm: 1,
            payloads,
        }
    }

    #[test]
    fn priority_queue_iterates_in_heap_order() {
        let mut q = Vec::new();
        for w in [5, 3, 4, 1, 2] {
            priority_queue_add(&mut q, Entry { payload: Vec::new(), weight: w });
        }
        // java.util.PriorityQueue: [1, 2, 4, 5, 3]
        assert_eq!(q.iter().map(|e| e.weight).collect::<Vec<_>>(), vec![1, 2, 4, 5, 3]);
    }

    #[test]
    fn dedup_bytes_grow_as_lucene_counts_them() {
        assert_eq!(max_num_arcs_for_dedup_byte(1), 3);
        assert_eq!(max_num_arcs_for_dedup_byte(5), 11);
        assert_eq!(max_num_arcs_for_dedup_byte(6), 78);
        assert_eq!(max_num_arcs_for_dedup_byte(20), 255);
        assert_eq!(max_num_arcs_for_dedup_byte(200), 255);
    }

    #[test]
    fn a_field_round_trips_through_its_files() {
        let id = [7u8; ID_LENGTH];
        let mut terms = BTreeMap::new();
        terms.insert(
            b"foo".to_vec(),
            vec![posting(0, vec![suggest_payload("Foo", 3, 0)]), posting(2, vec![suggest_payload("foo", 10, 0)])],
        );
        terms.insert(b"bar".to_vec(), vec![posting(1, vec![suggest_payload("Bar", 1, 0)])]);
        let fields = [CompletionFieldIn { number: 3, name: "s", terms: &terms }];
        let (cmp, lkp) = write_files(&id, "Completion104_0", &fields).unwrap();
        let index = read_index(&cmp, &id, "Completion104_0").unwrap();
        assert_eq!(index.len(), 1);
        assert_eq!((index[0].number, index[0].min_weight, index[0].max_weight), (3, 1, 10));
        let s = load_suggester(&lkp, &id, "Completion104_0", index[0].file_pointer).unwrap();
        assert_eq!(s.max_analyzed_paths_per_output, 2);
        assert_eq!(s.payload_sep, PAYLOAD_SEP as i32);
        let meta = fst::FstMetadata { version: fst::VERSION_CURRENT, input_type: fst::INPUT_TYPE_BYTE1, empty_output: None, start_node: s.fst.start_node, num_bytes: s.fst.num_bytes };
        let entries = fst::entries_with::<WeightPayloadOutputs>(&meta, &s.fst.bytes).unwrap();
        // the heavier "foo" first (the heap's root), then the lighter one
        assert_eq!(
            entries,
            vec![
                (b"bar\0\0".to_vec(), (encode(1).unwrap(), b"Bar\x1f\x01".to_vec())),
                (b"foo\0\0".to_vec(), (encode(10).unwrap(), b"foo\x1f\x02".to_vec())),
                (b"foo\0\x01".to_vec(), (encode(3).unwrap(), b"Foo\x1f\x00".to_vec())),
            ]
        );
    }

    #[test]
    fn reserved_characters_are_refused() {
        assert!(check_reserved("a b").is_ok());
        assert_eq!(
            check_reserved("a\u{1f}b").unwrap_err(),
            "Illegal input [a\u{1f}b] UTF-16 codepoint [0x1f] at position 1 is a reserved character"
        );
    }
}
