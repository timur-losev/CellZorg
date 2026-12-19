// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/util/fst/FSTCompiler.java
//   lucene/core/src/java/org/apache/lucene/util/fst/FST.java (FSTMetadata.save, readMetadata, arc reading)
//   lucene/core/src/java/org/apache/lucene/util/fst/ByteSequenceOutputs.java
//   lucene/core/src/java/org/apache/lucene/util/fst/GrowableByteArrayDataOutput.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Finite state transducers with byte-sequence outputs over BYTE1 inputs, as
// the Lucene 9.0 BlockTree terms index builds them (Lucene90BlockTreeTermsWriter
// and the copy Elasticsearch ships for ES812Postings): a compiler without
// suffix sharing (suffixRAMLimitMB(0): no NodeHash), fixed-length arcs on
// busy nodes (binary search, direct addressing, continuous labels), the
// metadata and the node bytes as FST.save writes them, and a reader that
// enumerates every (input, output) pair.
//
// The bytes of a node are written forward into a scratch buffer, reversed,
// and appended; a node's address is the position of its last byte, read
// backwards. Fixed-length arcs leave gaps in their slots, and those gaps
// keep whatever an earlier node left in the reused scratch buffers: the
// gaps are on disk, so both buffers keep Lucene's reuse semantics (the
// scratch keeps its content when it grows, as ArrayUtil.grow copies it;
// the fixed-length arcs buffer starts over zeroed when it grows, at
// ArrayUtil.oversize). Everything else Java keeps for the JVM (the paged
// ReadWriteDataOutput, its page size estimate, object reuse) is a plain Vec
// here.

use crate::input::ByteSliceInput;
use crate::output::Output;
use crate::{CorruptIndex, Result};

pub const BIT_FINAL_ARC: u8 = 1 << 0;
pub const BIT_LAST_ARC: u8 = 1 << 1;
pub const BIT_TARGET_NEXT: u8 = 1 << 2;
pub const BIT_STOP_NODE: u8 = 1 << 3;
pub const BIT_ARC_HAS_OUTPUT: u8 = 1 << 4;
pub const BIT_ARC_HAS_FINAL_OUTPUT: u8 = 1 << 5;
pub const ARCS_FOR_BINARY_SEARCH: u8 = BIT_ARC_HAS_FINAL_OUTPUT;
pub const ARCS_FOR_DIRECT_ADDRESSING: u8 = 1 << 6;
pub const ARCS_FOR_CONTINUOUS: u8 = ARCS_FOR_DIRECT_ADDRESSING + ARCS_FOR_BINARY_SEARCH;

const FILE_FORMAT_NAME: &str = "FST";
pub const VERSION_START: i32 = 6;
pub const VERSION_90: i32 = 8;
pub const VERSION_CONTINUOUS_ARCS: i32 = 9;
pub const VERSION_CURRENT: i32 = VERSION_CONTINUOUS_ARCS;

const FINAL_END_NODE: i64 = -1;
const NON_FINAL_END_NODE: i64 = 0;

const FIXED_LENGTH_ARC_SHALLOW_DEPTH: usize = 3;
const FIXED_LENGTH_ARC_SHALLOW_NUM_ARCS: usize = 5;
const FIXED_LENGTH_ARC_DEEP_NUM_ARCS: usize = 10;
const DIRECT_ADDRESSING_MAX_OVERSIZING_FACTOR: f32 = 1.0;
const DIRECT_ADDRESSING_MAX_OVERSIZE_WITH_CREDIT_FACTOR: f32 = 1.66;

/// FST.getNumPresenceBytes
fn num_presence_bytes(label_range: usize) -> usize {
    (label_range + 7) >> 3
}

// ---------------- ByteSequenceOutputs (an empty output is NO_OUTPUT) ----------------

/// ByteSequenceOutputs.common: the longest common prefix.
fn common(a: &[u8], b: &[u8]) -> Vec<u8> {
    let n = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    a[..n].to_vec()
}

/// ByteSequenceOutputs.subtract: `output` without its prefix `inc`.
fn subtract(output: &[u8], inc: &[u8]) -> Vec<u8> {
    debug_assert!(output.starts_with(inc));
    output[inc.len()..].to_vec()
}

/// ByteSequenceOutputs.add
fn add(prefix: &[u8], output: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(prefix.len() + output.len());
    v.extend_from_slice(prefix);
    v.extend_from_slice(output);
    v
}

/// ByteSequenceOutputs.write (writeFinalOutput is the same)
fn write_output(out: &[u8], scratch: &mut Scratch) {
    scratch.write_vint(out.len() as u32);
    scratch.write_bytes(out);
}

// ---------------- the reused buffers ----------------

/// GrowableByteArrayDataOutput: a position over a byte array that keeps
/// its content (stale bytes included) when it grows.
struct Scratch {
    bytes: Vec<u8>,
    pos: usize,
}

impl Scratch {
    fn new() -> Self {
        Self { bytes: vec![0; 1 << 8], pos: 0 }
    }

    fn ensure(&mut self, len: usize) {
        if self.bytes.len() < len {
            self.bytes.resize(len, 0);
        }
    }

    fn write_u8(&mut self, b: u8) {
        self.ensure(self.pos + 1);
        self.bytes[self.pos] = b;
        self.pos += 1;
    }

    fn write_bytes(&mut self, b: &[u8]) {
        if b.is_empty() {
            return;
        }
        self.ensure(self.pos + b.len());
        self.bytes[self.pos..self.pos + b.len()].copy_from_slice(b);
        self.pos += b.len();
    }

    fn write_vint(&mut self, mut v: u32) {
        while v & !0x7F != 0 {
            self.write_u8(((v & 0x7F) | 0x80) as u8);
            v >>= 7;
        }
        self.write_u8(v as u8);
    }

    fn write_vlong(&mut self, mut v: u64) {
        while v & !0x7F != 0 {
            self.write_u8(((v & 0x7F) | 0x80) as u8);
            v >>= 7;
        }
        self.write_u8(v as u8);
    }

    fn set_position(&mut self, new_len: usize) {
        if new_len > self.pos {
            self.ensure(new_len);
        }
        self.pos = new_len;
    }
}

/// FSTCompiler.FixedLengthArcsBuffer: a byte array written from its start;
/// when it must grow it is replaced by a zeroed one of ArrayUtil.oversize.
struct FixedLengthArcsBuffer {
    bytes: Vec<u8>,
    pos: usize,
}

impl FixedLengthArcsBuffer {
    fn new() -> Self {
        Self { bytes: vec![0; 11], pos: 0 }
    }

    fn ensure_capacity(&mut self, capacity: usize) {
        if self.bytes.len() < capacity {
            let size = crate::array_util::oversize(capacity, 1).expect("FST node size");
            self.bytes = vec![0; size];
        }
    }

    fn reset_position(&mut self) {
        self.pos = 0;
    }

    fn write_u8(&mut self, b: u8) {
        self.bytes[self.pos] = b;
        self.pos += 1;
    }

    fn write_vint(&mut self, mut v: u32) {
        while v & !0x7F != 0 {
            self.write_u8(((v & 0x7F) | 0x80) as u8);
            v >>= 7;
        }
        self.write_u8(v as u8);
    }
}

// ---------------- the compiler ----------------

struct Arc {
    label: i32,
    /// the compiled target node; None while it is the next frontier node
    target: Option<i64>,
    is_final: bool,
    output: Vec<u8>,
    next_final_output: Vec<u8>,
}

struct UnCompiledNode {
    arcs: Vec<Arc>,
    output: Vec<u8>,
    is_final: bool,
    depth: usize,
}

impl UnCompiledNode {
    fn new(depth: usize) -> Self {
        Self { arcs: Vec::new(), output: Vec::new(), is_final: false, depth }
    }

    fn clear(&mut self) {
        self.arcs.clear();
        self.is_final = false;
        self.output.clear();
    }

    fn add_arc(&mut self, label: i32) {
        debug_assert!(self.arcs.last().map_or(true, |a| label > a.label));
        self.arcs.push(Arc { label, target: None, is_final: false, output: Vec::new(), next_final_output: Vec::new() });
    }

    fn replace_last(&mut self, label: i32, target: i64, next_final_output: Vec<u8>, is_final: bool) {
        let arc = self.arcs.last_mut().expect("an arc");
        debug_assert_eq!(arc.label, label);
        arc.target = Some(target);
        arc.next_final_output = next_final_output;
        arc.is_final = is_final;
    }

    fn set_last_output(&mut self, label: i32, output: Vec<u8>) {
        let arc = self.arcs.last_mut().expect("an arc");
        debug_assert_eq!(arc.label, label);
        arc.output = output;
    }

    fn prepend_output(&mut self, prefix: &[u8]) {
        for arc in &mut self.arcs {
            arc.output = add(prefix, &arc.output);
        }
        if self.is_final {
            self.output = add(prefix, &self.output);
        }
    }
}

/// FSTCompiler over BYTE1 inputs and ByteSequenceOutputs, without suffix
/// sharing, fixed-length arcs allowed, the default direct-addressing
/// oversizing factor. Inputs must be added in sorted order, each once.
pub struct FstCompiler {
    version: i32,
    frontier: Vec<UnCompiledNode>,
    last_input: Vec<u8>,
    padding_byte_pending: bool,
    last_frozen_node: i64,
    num_bytes_per_arc: Vec<usize>,
    num_label_bytes_per_arc: Vec<usize>,
    fixed_length_arcs_buffer: FixedLengthArcsBuffer,
    direct_addressing_expansion_credit: i64,
    scratch: Scratch,
    /// the FST bytes (the ReadWriteDataOutput)
    data: Vec<u8>,
    num_bytes_written: i64,
    empty_output: Option<Vec<u8>>,
}

/// A compiled FST: its metadata and node bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fst {
    pub empty_output: Option<Vec<u8>>,
    pub start_node: i64,
    pub num_bytes: i64,
    pub bytes: Vec<u8>,
}

impl FstCompiler {
    /// `version`: FST.VERSION_90 or VERSION_CONTINUOUS_ARCS (the latter
    /// writes nodes of consecutive labels as continuous arcs).
    pub fn new(version: i32) -> Self {
        assert!((VERSION_90..=VERSION_CURRENT).contains(&version), "FST version {version}");
        Self {
            version,
            frontier: (0..10).map(UnCompiledNode::new).collect(),
            last_input: Vec::new(),
            padding_byte_pending: true,
            last_frozen_node: 0,
            num_bytes_per_arc: vec![0; 4],
            num_label_bytes_per_arc: vec![0; 4],
            fixed_length_arcs_buffer: FixedLengthArcsBuffer::new(),
            direct_addressing_expansion_credit: 0,
            scratch: Scratch::new(),
            data: Vec::new(),
            // the padding byte to come
            num_bytes_written: 1,
            empty_output: None,
        }
    }

    fn compile_node(&mut self, idx: usize) -> i64 {
        let bytes_pos_start = self.num_bytes_written;
        let node = self.add_node(idx);
        if self.num_bytes_written != bytes_pos_start {
            self.last_frozen_node = node;
        }
        self.frontier[idx].clear();
        node
    }

    fn should_expand_node_with_fixed_length_arcs(node: &UnCompiledNode) -> bool {
        (node.depth <= FIXED_LENGTH_ARC_SHALLOW_DEPTH && node.arcs.len() >= FIXED_LENGTH_ARC_SHALLOW_NUM_ARCS)
            || node.arcs.len() >= FIXED_LENGTH_ARC_DEEP_NUM_ARCS
    }

    /// FSTCompiler.addNode: serializes the node at frontier[idx] after the
    /// bytes written so far; its address.
    fn add_node(&mut self, idx: usize) -> i64 {
        let node = std::mem::replace(&mut self.frontier[idx], UnCompiledNode::new(idx));
        let address = self.write_node(&node);
        self.frontier[idx] = node;
        address
    }

    fn write_node(&mut self, node_in: &UnCompiledNode) -> i64 {
        let num_arcs = node_in.arcs.len();
        if num_arcs == 0 {
            return if node_in.is_final { FINAL_END_NODE } else { NON_FINAL_END_NODE };
        }
        self.scratch.set_position(0);
        let do_fixed_length_arcs = Self::should_expand_node_with_fixed_length_arcs(node_in);
        if do_fixed_length_arcs && self.num_bytes_per_arc.len() < num_arcs {
            let size = crate::array_util::oversize(num_arcs, 4).expect("arcs");
            self.num_bytes_per_arc = vec![0; size];
            self.num_label_bytes_per_arc = vec![0; size];
        }
        let last_arc = num_arcs - 1;
        let mut last_arc_start = 0usize;
        let mut max_bytes_per_arc = 0usize;
        let mut max_bytes_per_arc_without_label = 0usize;
        for (arc_idx, arc) in node_in.arcs.iter().enumerate() {
            let target = arc.target.expect("arcs are compiled before their node");
            let mut flags = 0u8;
            if arc_idx == last_arc {
                flags += BIT_LAST_ARC;
            }
            if self.last_frozen_node == target && !do_fixed_length_arcs {
                flags += BIT_TARGET_NEXT;
            }
            if arc.is_final {
                flags += BIT_FINAL_ARC;
                if !arc.next_final_output.is_empty() {
                    flags += BIT_ARC_HAS_FINAL_OUTPUT;
                }
            } else {
                debug_assert!(arc.next_final_output.is_empty());
            }
            let target_has_arcs = target > 0;
            if !target_has_arcs {
                flags += BIT_STOP_NODE;
            }
            if !arc.output.is_empty() {
                flags += BIT_ARC_HAS_OUTPUT;
            }
            self.scratch.write_u8(flags);
            let label_start = self.scratch.pos;
            // INPUT_TYPE.BYTE1
            self.scratch.write_u8(arc.label as u8);
            let num_label_bytes = self.scratch.pos - label_start;
            if !arc.output.is_empty() {
                write_output(&arc.output, &mut self.scratch);
            }
            if !arc.next_final_output.is_empty() {
                write_output(&arc.next_final_output, &mut self.scratch);
            }
            if target_has_arcs && flags & BIT_TARGET_NEXT == 0 {
                self.scratch.write_vlong(target as u64);
            }
            if do_fixed_length_arcs {
                let num_arc_bytes = self.scratch.pos - last_arc_start;
                self.num_bytes_per_arc[arc_idx] = num_arc_bytes;
                self.num_label_bytes_per_arc[arc_idx] = num_label_bytes;
                last_arc_start = self.scratch.pos;
                max_bytes_per_arc = max_bytes_per_arc.max(num_arc_bytes);
                max_bytes_per_arc_without_label = max_bytes_per_arc_without_label.max(num_arc_bytes - num_label_bytes);
            }
        }

        if do_fixed_length_arcs {
            let label_range = (node_in.arcs[last_arc].label - node_in.arcs[0].label + 1) as usize;
            let continuous_label = label_range == num_arcs;
            if continuous_label && self.version >= VERSION_CONTINUOUS_ARCS {
                self.write_node_for_direct_addressing_or_continuous(node_in, max_bytes_per_arc_without_label, label_range, true);
            } else if self.should_expand_node_with_direct_addressing(
                num_arcs,
                max_bytes_per_arc,
                max_bytes_per_arc_without_label,
                label_range,
            ) {
                self.write_node_for_direct_addressing_or_continuous(node_in, max_bytes_per_arc_without_label, label_range, false);
            } else {
                self.write_node_for_binary_search(num_arcs, max_bytes_per_arc);
            }
        }

        // reverseScratchBytes
        let pos = self.scratch.pos;
        self.scratch.bytes[..pos].reverse();
        if self.padding_byte_pending {
            self.write_padding_byte();
        }
        self.data.extend_from_slice(&self.scratch.bytes[..pos]);
        self.num_bytes_written += pos as i64;
        self.num_bytes_written - 1
    }

    fn write_padding_byte(&mut self) {
        debug_assert!(self.padding_byte_pending);
        self.data.push(0);
        self.padding_byte_pending = false;
    }

    fn should_expand_node_with_direct_addressing(
        &mut self,
        num_arcs: usize,
        num_bytes_per_arc: usize,
        max_bytes_per_arc_without_label: usize,
        label_range: usize,
    ) -> bool {
        // Java's int and float arithmetic
        let size_for_binary_search = (num_bytes_per_arc * num_arcs) as i32;
        let size_for_direct_addressing = (num_presence_bytes(label_range)
            + self.num_label_bytes_per_arc[0]
            + max_bytes_per_arc_without_label * num_arcs) as i32;
        let allowed_oversize = (size_for_binary_search as f32 * DIRECT_ADDRESSING_MAX_OVERSIZING_FACTOR) as i32;
        let expansion_cost = size_for_direct_addressing - allowed_oversize;
        if expansion_cost <= 0
            || (self.direct_addressing_expansion_credit >= expansion_cost as i64
                && size_for_direct_addressing as f32
                    <= allowed_oversize as f32 * DIRECT_ADDRESSING_MAX_OVERSIZE_WITH_CREDIT_FACTOR)
        {
            self.direct_addressing_expansion_credit -= expansion_cost as i64;
            return true;
        }
        false
    }

    fn write_node_for_binary_search(&mut self, num_arcs: usize, max_bytes_per_arc: usize) {
        let buf = &mut self.fixed_length_arcs_buffer;
        buf.reset_position();
        buf.write_u8(ARCS_FOR_BINARY_SEARCH);
        buf.write_vint(num_arcs as u32);
        buf.write_vint(max_bytes_per_arc as u32);
        let header_len = buf.pos;
        let mut src_pos = self.scratch.pos;
        let mut dest_pos = header_len + num_arcs * max_bytes_per_arc;
        debug_assert!(dest_pos >= src_pos);
        if dest_pos > src_pos {
            self.scratch.set_position(dest_pos);
            for arc_idx in (0..num_arcs).rev() {
                dest_pos -= max_bytes_per_arc;
                let arc_len = self.num_bytes_per_arc[arc_idx];
                src_pos -= arc_len;
                if src_pos != dest_pos {
                    self.scratch.bytes.copy_within(src_pos..src_pos + arc_len, dest_pos);
                }
            }
        }
        self.scratch.bytes[..header_len].copy_from_slice(&self.fixed_length_arcs_buffer.bytes[..header_len]);
    }

    fn write_node_for_direct_addressing_or_continuous(
        &mut self,
        node_in: &UnCompiledNode,
        max_bytes_per_arc_without_label: usize,
        label_range: usize,
        continuous: bool,
    ) {
        let header_max_len = 11;
        let presence_bytes = if continuous { 0 } else { num_presence_bytes(label_range) };
        let num_arcs = node_in.arcs.len();
        let mut src_pos = self.scratch.pos;
        let total_arc_bytes = self.num_label_bytes_per_arc[0] + num_arcs * max_bytes_per_arc_without_label;
        let mut buffer_offset = header_max_len + presence_bytes + total_arc_bytes;
        self.fixed_length_arcs_buffer.ensure_capacity(buffer_offset);
        let buffer = &mut self.fixed_length_arcs_buffer.bytes;
        for arc_idx in (0..num_arcs).rev() {
            buffer_offset -= max_bytes_per_arc_without_label;
            let src_arc_len = self.num_bytes_per_arc[arc_idx];
            src_pos -= src_arc_len;
            let label_len = self.num_label_bytes_per_arc[arc_idx];
            // the flags
            buffer[buffer_offset] = self.scratch.bytes[src_pos];
            // the rest of the arc, without its label
            let remaining_arc_len = src_arc_len - 1 - label_len;
            if remaining_arc_len != 0 {
                buffer[buffer_offset + 1..buffer_offset + 1 + remaining_arc_len]
                    .copy_from_slice(&self.scratch.bytes[src_pos + 1 + label_len..src_pos + 1 + label_len + remaining_arc_len]);
            }
            // the first label, the only one kept, before the first arc
            if arc_idx == 0 {
                buffer_offset -= label_len;
                buffer[buffer_offset..buffer_offset + label_len]
                    .copy_from_slice(&self.scratch.bytes[src_pos + 1..src_pos + 1 + label_len]);
            }
        }
        debug_assert_eq!(buffer_offset, header_max_len + presence_bytes);
        let buf = &mut self.fixed_length_arcs_buffer;
        buf.reset_position();
        buf.write_u8(if continuous { ARCS_FOR_CONTINUOUS } else { ARCS_FOR_DIRECT_ADDRESSING });
        // the label range instead of the number of arcs
        buf.write_vint(label_range as u32);
        // the bytes per arc without the label
        buf.write_vint(max_bytes_per_arc_without_label as u32);
        let header_len = buf.pos;
        self.scratch.set_position(0);
        let header: Vec<u8> = self.fixed_length_arcs_buffer.bytes[..header_len].to_vec();
        self.scratch.write_bytes(&header);
        if !continuous {
            self.write_presence_bits(node_in);
            debug_assert_eq!(self.scratch.pos, header_len + presence_bytes);
        }
        let arcs: Vec<u8> = self.fixed_length_arcs_buffer.bytes[buffer_offset..buffer_offset + total_arc_bytes].to_vec();
        self.scratch.write_bytes(&arcs);
    }

    fn write_presence_bits(&mut self, node_in: &UnCompiledNode) {
        // the first arc is always present
        let mut presence_bits: u8 = 1;
        let mut presence_index = 0i32;
        let mut previous_label = node_in.arcs[0].label;
        for arc in &node_in.arcs[1..] {
            presence_index += arc.label - previous_label;
            while presence_index >= 8 {
                self.scratch.write_u8(presence_bits);
                presence_bits = 0;
                presence_index -= 8;
            }
            presence_bits |= 1 << presence_index;
            previous_label = arc.label;
        }
        self.scratch.write_u8(presence_bits);
    }

    fn freeze_tail(&mut self, prefix_len_plus1: usize) {
        let down_to = prefix_len_plus1.max(1);
        let mut idx = self.last_input.len();
        while idx >= down_to {
            let prev_idx = idx - 1;
            let next_final_output = self.frontier[idx].output.clone();
            let is_final = self.frontier[idx].is_final;
            let compiled = self.compile_node(idx);
            let label = self.last_input[prev_idx] as i32;
            self.frontier[prev_idx].replace_last(label, compiled, next_final_output, is_final);
            idx -= 1;
        }
    }

    /// FSTCompiler.add: inputs in sorted order, each once.
    pub fn add(&mut self, input: &[u8], output: &[u8]) {
        let mut output = output.to_vec();
        debug_assert!(self.last_input.is_empty() || input >= self.last_input.as_slice(), "inputs out of order");
        if input.is_empty() {
            // the empty input: a final root, its output kept apart
            self.frontier[0].is_final = true;
            assert!(self.empty_output.is_none(), "the empty input added twice");
            self.empty_output = Some(output);
            return;
        }
        let pos1_stop = self.last_input.len().min(input.len());
        let pos1 = self.last_input[..pos1_stop].iter().zip(input).take_while(|(a, b)| a == b).count();
        let prefix_len_plus1 = pos1 + 1;
        while self.frontier.len() < input.len() + 1 {
            let depth = self.frontier.len();
            self.frontier.push(UnCompiledNode::new(depth));
        }
        // minimize the nodes of the previous input not shared with this one
        self.freeze_tail(prefix_len_plus1);
        // the new suffix
        for idx in prefix_len_plus1..=input.len() {
            self.frontier[idx - 1].add_arc(input[idx - 1] as i32);
        }
        let same_input = self.last_input.len() == input.len() && prefix_len_plus1 == input.len() + 1;
        assert!(!same_input, "ByteSequenceOutputs cannot merge the outputs of an input added twice");
        let last = input.len();
        self.frontier[last].is_final = true;
        self.frontier[last].output = Vec::new();
        // push conflicting outputs forward, only as far as needed
        for idx in 1..prefix_len_plus1 {
            let label = input[idx - 1] as i32;
            let last_output = self.frontier[idx - 1].arcs.last().expect("an arc").output.clone();
            let common_output_prefix = if !last_output.is_empty() {
                let common_prefix = common(&output, &last_output);
                let word_suffix = subtract(&last_output, &common_prefix);
                self.frontier[idx - 1].set_last_output(label, common_prefix.clone());
                self.frontier[idx].prepend_output(&word_suffix);
                common_prefix
            } else {
                Vec::new()
            };
            output = subtract(&output, &common_output_prefix);
        }
        let label = input[prefix_len_plus1 - 1] as i32;
        self.frontier[prefix_len_plus1 - 1].set_last_output(label, output);
        self.last_input = input.to_vec();
    }

    /// FSTCompiler.compile: None for an FST that accepts nothing.
    pub fn compile(mut self) -> Option<Fst> {
        self.freeze_tail(0);
        if self.frontier[0].arcs.is_empty() {
            self.empty_output.as_ref()?;
            self.write_padding_byte();
        }
        let mut start_node = self.compile_node(0);
        if start_node == FINAL_END_NODE && self.empty_output.is_some() {
            start_node = 0;
        }
        Some(Fst { empty_output: self.empty_output, start_node, num_bytes: self.num_bytes_written, bytes: self.data })
    }
}

impl Fst {
    /// FST.save: the metadata to `meta_out` (FSTMetadata.save, whose
    /// header always names VERSION_CURRENT), the node bytes to `out`.
    pub fn save(&self, meta_out: &mut Output, out: &mut Output) {
        meta_out.write_header(FILE_FORMAT_NAME, VERSION_CURRENT);
        match &self.empty_output {
            Some(empty) => {
                meta_out.write_u8(1);
                // the empty-string output, reversed
                let mut ros = Output::new();
                ros.write_vint(empty.len() as u32);
                ros.write_bytes(empty);
                let mut bytes = ros.buf;
                bytes.reverse();
                meta_out.write_vint(bytes.len() as u32);
                meta_out.write_bytes(&bytes);
            }
            None => meta_out.write_u8(0),
        }
        // INPUT_TYPE.BYTE1
        meta_out.write_u8(0);
        meta_out.write_vlong(self.start_node as u64);
        meta_out.write_vlong(self.num_bytes as u64);
        out.write_bytes(&self.bytes);
    }
}

// ---------------- reading ----------------

/// FST.FSTMetadata as FST.readMetadata reads it (BYTE1 inputs only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FstMetadata {
    pub version: i32,
    pub empty_output: Option<Vec<u8>>,
    pub start_node: i64,
    pub num_bytes: i64,
}

/// FST.readMetadata over ByteSequenceOutputs.
pub fn read_metadata(input: &mut ByteSliceInput) -> Result<FstMetadata> {
    let version = crate::codec_util::check_header(input, FILE_FORMAT_NAME, VERSION_START, VERSION_CURRENT)?;
    let empty_output = if input.read_u8()? == 1 {
        let num_bytes = input.read_vint()? as usize;
        let stored = input.read_bytes(num_bytes)?;
        if num_bytes == 0 {
            Some(Vec::new())
        } else {
            // written reversed: read backwards from its end
            let mut reader = ReverseReader { data: stored, pos: num_bytes as i64 - 1 };
            let len = reader.read_vint()? as usize;
            Some(reader.read_bytes(len)?)
        }
    } else {
        None
    };
    let input_type = input.read_u8()?;
    if input_type != 0 {
        return Err(CorruptIndex::msg(input.position(), format!("FST input type {input_type} is not BYTE1")));
    }
    let start_node = input.read_vlong()?;
    let num_bytes = input.read_vlong()?;
    Ok(FstMetadata { version, empty_output, start_node, num_bytes })
}

/// FST.BytesReader over the node bytes: reads backwards.
struct ReverseReader<'a> {
    data: &'a [u8],
    pos: i64,
}

impl ReverseReader<'_> {
    fn read_u8(&mut self) -> Result<u8> {
        let b = usize::try_from(self.pos)
            .ok()
            .and_then(|p| self.data.get(p))
            .copied()
            .ok_or_else(|| CorruptIndex::msg(0, format!("FST read at {} out of bounds", self.pos)))?;
        self.pos -= 1;
        Ok(b)
    }

    fn read_vint(&mut self) -> Result<i32> {
        let mut v = 0u32;
        for shift in (0..35).step_by(7) {
            let b = self.read_u8()?;
            v |= ((b & 0x7F) as u32) << shift;
            if b & 0x80 == 0 {
                return Ok(v as i32);
            }
        }
        Err(CorruptIndex::msg(0, "FST vint too long"))
    }

    fn read_vlong(&mut self) -> Result<i64> {
        let mut v = 0u64;
        for shift in (0..63).step_by(7) {
            let b = self.read_u8()?;
            v |= ((b & 0x7F) as u64) << shift;
            if b & 0x80 == 0 {
                return Ok(v as i64);
            }
        }
        Err(CorruptIndex::msg(0, "FST vlong too long"))
    }

    fn read_bytes(&mut self, n: usize) -> Result<Vec<u8>> {
        (0..n).map(|_| self.read_u8()).collect()
    }

    fn read_output(&mut self) -> Result<Vec<u8>> {
        let len = self.read_vint()? as usize;
        self.read_bytes(len)
    }
}

struct ReadArc {
    label: u8,
    flags: u8,
    output: Vec<u8>,
    next_final_output: Vec<u8>,
    target: i64,
}

/// FST.readArc after the flags (and the label, for linear and
/// binary-search nodes).
fn read_arc_rest(r: &mut ReverseReader, flags: u8, label: u8) -> Result<(ReadArc, bool)> {
    let output = if flags & BIT_ARC_HAS_OUTPUT != 0 { r.read_output()? } else { Vec::new() };
    let next_final_output = if flags & BIT_ARC_HAS_FINAL_OUTPUT != 0 { r.read_output()? } else { Vec::new() };
    let mut target_next = false;
    let target = if flags & BIT_STOP_NODE != 0 {
        if flags & BIT_FINAL_ARC != 0 {
            FINAL_END_NODE
        } else {
            NON_FINAL_END_NODE
        }
    } else if flags & BIT_TARGET_NEXT != 0 {
        // the node written just before this one: known once this node is read
        target_next = true;
        0
    } else {
        r.read_vlong()?
    };
    Ok((ReadArc { label, flags, output, next_final_output, target }, target_next))
}

/// The arcs of the node at `address`, in label order (FST.readFirstRealTargetArc
/// and readNextRealArc over the four node layouts).
fn read_node(data: &[u8], address: i64) -> Result<Vec<ReadArc>> {
    let mut r = ReverseReader { data, pos: address };
    let node_flags = r.read_u8()?;
    let mut arcs = Vec::new();
    match node_flags {
        ARCS_FOR_BINARY_SEARCH | ARCS_FOR_DIRECT_ADDRESSING | ARCS_FOR_CONTINUOUS => {
            let num_arcs = r.read_vint()? as i64;
            let bytes_per_arc = r.read_vint()? as i64;
            let mut presence = Vec::new();
            let mut first_label = 0u8;
            if node_flags == ARCS_FOR_DIRECT_ADDRESSING {
                presence = r.read_bytes(num_presence_bytes(num_arcs as usize))?;
                first_label = r.read_u8()?;
            } else if node_flags == ARCS_FOR_CONTINUOUS {
                first_label = r.read_u8()?;
            }
            let pos_arcs_start = r.pos;
            let mut slot = 0i64;
            for range_index in 0..num_arcs {
                if node_flags == ARCS_FOR_DIRECT_ADDRESSING {
                    let byte = presence[(range_index >> 3) as usize];
                    if byte & (1 << (range_index & 7)) == 0 {
                        continue;
                    }
                }
                let mut a = ReverseReader { data, pos: pos_arcs_start - slot * bytes_per_arc };
                slot += 1;
                let flags = a.read_u8()?;
                let label = if node_flags == ARCS_FOR_BINARY_SEARCH {
                    a.read_u8()?
                } else {
                    first_label.wrapping_add(range_index as u8)
                };
                let (arc, target_next) = read_arc_rest(&mut a, flags, label)?;
                if target_next {
                    return Err(CorruptIndex::msg(0, "a fixed-length arc pointing to the next node"));
                }
                arcs.push(arc);
            }
        }
        _ => {
            r.pos = address;
            let mut pending_next = Vec::new();
            loop {
                let flags = r.read_u8()?;
                let label = r.read_u8()?;
                let (arc, target_next) = read_arc_rest(&mut r, flags, label)?;
                if target_next {
                    pending_next.push(arcs.len());
                }
                let last = flags & BIT_LAST_ARC != 0;
                arcs.push(arc);
                if last {
                    break;
                }
            }
            for i in pending_next {
                arcs[i].target = r.pos;
            }
        }
    }
    Ok(arcs)
}

/// Every (input, output) pair of an FST, in input order (BytesRefFSTEnum).
pub fn entries(meta: &FstMetadata, data: &[u8]) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    let mut out = Vec::new();
    if let Some(empty) = &meta.empty_output {
        out.push((Vec::new(), empty.clone()));
    }
    if meta.start_node > 0 {
        let mut prefix = Vec::new();
        collect(data, meta.start_node, &mut prefix, &[], &mut out)?;
    }
    Ok(out)
}

fn collect(data: &[u8], node: i64, prefix: &mut Vec<u8>, acc: &[u8], out: &mut Vec<(Vec<u8>, Vec<u8>)>) -> Result<()> {
    for arc in read_node(data, node)? {
        prefix.push(arc.label);
        let output = add(acc, &arc.output);
        if arc.flags & BIT_FINAL_ARC != 0 {
            out.push((prefix.clone(), add(&output, &arc.next_final_output)));
        }
        if arc.target > 0 {
            collect(data, arc.target, prefix, &output, out)?;
        }
        prefix.pop();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(version: i32, pairs: &[(&[u8], &[u8])]) -> Fst {
        let mut c = FstCompiler::new(version);
        for (i, o) in pairs {
            c.add(i, o);
        }
        c.compile().expect("non-empty")
    }

    fn round_trip(fst: &Fst) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut meta = Output::new();
        let mut data = Output::new();
        fst.save(&mut meta, &mut data);
        let m = read_metadata(&mut ByteSliceInput::new(&meta.buf)).unwrap();
        assert_eq!(m.start_node, fst.start_node);
        assert_eq!(m.num_bytes as usize, data.buf.len());
        entries(&m, &data.buf).unwrap()
    }

    fn owned(pairs: &[(&[u8], &[u8])]) -> Vec<(Vec<u8>, Vec<u8>)> {
        pairs.iter().map(|(i, o)| (i.to_vec(), o.to_vec())).collect()
    }

    #[test]
    fn only_the_empty_input() {
        let fst = build(VERSION_CURRENT, &[(b"", b"\x05\x01")]);
        assert_eq!(fst.bytes, vec![0]);
        assert_eq!(fst.start_node, 0);
        assert_eq!(fst.num_bytes, 1);
        assert_eq!(round_trip(&fst), owned(&[(b"", b"\x05\x01")]));
    }

    #[test]
    fn shared_prefixes_push_outputs_toward_the_root() {
        let pairs: &[(&[u8], &[u8])] = &[(b"", b"root"), (b"ab", b"abc1"), (b"abd", b"abc2"), (b"b", b"x")];
        let fst = build(VERSION_CURRENT, pairs);
        assert_eq!(round_trip(&fst), owned(pairs));
    }

    #[test]
    fn a_single_arc_node_by_hand() {
        // "a" -> "o": the root's one arc, final, stop node; flags
        // LAST | FINAL | STOP | HAS_OUTPUT, label, output, reversed after
        // the padding byte
        let fst = build(VERSION_CURRENT, &[(b"a", b"o")]);
        let flags = BIT_LAST_ARC + BIT_FINAL_ARC + BIT_STOP_NODE + BIT_ARC_HAS_OUTPUT;
        assert_eq!(fst.bytes, vec![0, b'o', 1, b'a', flags]);
        assert_eq!(fst.start_node, 4);
    }

    #[test]
    fn fixed_length_layouts_round_trip() {
        // continuous labels (a..e at the root), gaps (direct addressing or
        // binary search), and a deep node of 10 arcs
        for version in [VERSION_90, VERSION_CURRENT] {
            let mut pairs: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
            for c in b'a'..=b'e' {
                pairs.push((vec![c], vec![c, 1]));
            }
            for c in [b'f', b'h', b'k', b'p', b'z'] {
                pairs.push((vec![c, b'q'], vec![c, 2, 3]));
            }
            for c in 0..10u8 {
                pairs.push((vec![b'z', b'z', b'z', b'z', c * 3], vec![9; (c as usize) + 1]));
            }
            pairs.sort();
            let mut c = FstCompiler::new(version);
            for (i, o) in &pairs {
                c.add(i, o);
            }
            let fst = c.compile().unwrap();
            assert_eq!(round_trip(&fst), pairs, "version {version}");
        }
    }

    #[test]
    fn continuous_arcs_only_from_their_version() {
        let pairs: Vec<(Vec<u8>, Vec<u8>)> = (b'a'..=b'f').map(|c| (vec![c], vec![1])).collect();
        let node_flags = |version| {
            let mut c = FstCompiler::new(version);
            for (i, o) in &pairs {
                c.add(i, o);
            }
            let fst = c.compile().unwrap();
            fst.bytes[fst.start_node as usize]
        };
        assert_eq!(node_flags(VERSION_CURRENT), ARCS_FOR_CONTINUOUS);
        assert_ne!(node_flags(VERSION_90), ARCS_FOR_CONTINUOUS);
    }
}
