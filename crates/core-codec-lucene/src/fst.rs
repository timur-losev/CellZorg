// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/util/fst/FSTCompiler.java
//   lucene/core/src/java/org/apache/lucene/util/fst/FST.java (FSTMetadata.save, readMetadata, arc reading)
//   lucene/core/src/java/org/apache/lucene/util/fst/ByteSequenceOutputs.java
//   lucene/core/src/java/org/apache/lucene/util/fst/PositiveIntOutputs.java
//   lucene/core/src/java/org/apache/lucene/util/fst/PairOutputs.java
//   lucene/core/src/java/org/apache/lucene/util/fst/NodeHash.java (add, nodesEqual, the RAM estimate)
//   lucene/core/src/java/org/apache/lucene/util/fst/GrowableByteArrayDataOutput.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Finite state transducers over BYTE1 inputs: with byte-sequence outputs
// and no suffix sharing as the Lucene 9.0 BlockTree terms index builds them
// (Lucene90BlockTreeTermsWriter and the copy Elasticsearch ships for
// ES812Postings: suffixRAMLimitMB(0), no NodeHash), and with any outputs
// and suffix sharing as FSTCompiler.Builder's defaults build them (the
// completion suggester's pairs of weights and payloads); fixed-length arcs
// on busy nodes (binary search, direct addressing, continuous labels), the
// metadata and the node bytes as FST.save writes them, and a reader of the
// arcs of a node and of every (input, output) pair.
//
// NodeHash finds an equal frozen node by probing a hash table of node
// addresses and comparing arcs (label, output, target, final output,
// finality): the table's layout and hash function decide nothing written,
// so the port keys a map by the arcs. Lucene keeps that table exact until
// its RAM estimate reaches half of suffixRAMLimitMB (16 MB by default), and
// then starts dropping the least recently used suffixes: past that point
// the compiler reports an overflow, and its callers refuse to write.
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

// ---------------- outputs ----------------

/// Where outputs are written (the compiler's scratch, an Output).
pub trait FstSink {
    fn write_u8(&mut self, b: u8);
    fn write_bytes(&mut self, b: &[u8]);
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
}

impl FstSink for Output {
    fn write_u8(&mut self, b: u8) {
        Output::write_u8(self, b)
    }
    fn write_bytes(&mut self, b: &[u8]) {
        Output::write_bytes(self, b)
    }
}

/// The algebra of an FST's outputs (Outputs). An output equal to
/// `no_output()` is NO_OUTPUT: Lucene's identity comparisons with it hold
/// for equal values, as every implementation canonicalizes to it.
pub trait Outputs {
    type T: Clone + Eq + std::hash::Hash + std::fmt::Debug;
    fn no_output() -> Self::T;
    fn common(a: &Self::T, b: &Self::T) -> Self::T;
    /// `output` without `inc`
    fn subtract(output: &Self::T, inc: &Self::T) -> Self::T;
    fn add(prefix: &Self::T, output: &Self::T) -> Self::T;
    /// write and writeFinalOutput, the same for every outputs here
    fn write(o: &Self::T, out: &mut dyn FstSink);
    fn read(r: &mut ReverseReader) -> Result<Self::T>;
}

/// ByteSequenceOutputs: an empty sequence is NO_OUTPUT.
pub struct ByteSequenceOutputs;

impl Outputs for ByteSequenceOutputs {
    type T = Vec<u8>;
    fn no_output() -> Vec<u8> {
        Vec::new()
    }
    /// the longest common prefix
    fn common(a: &Vec<u8>, b: &Vec<u8>) -> Vec<u8> {
        let n = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        a[..n].to_vec()
    }
    fn subtract(output: &Vec<u8>, inc: &Vec<u8>) -> Vec<u8> {
        debug_assert!(output.starts_with(inc));
        output[inc.len()..].to_vec()
    }
    fn add(prefix: &Vec<u8>, output: &Vec<u8>) -> Vec<u8> {
        let mut v = Vec::with_capacity(prefix.len() + output.len());
        v.extend_from_slice(prefix);
        v.extend_from_slice(output);
        v
    }
    fn write(o: &Vec<u8>, out: &mut dyn FstSink) {
        out.write_vint(o.len() as u32);
        out.write_bytes(o);
    }
    fn read(r: &mut ReverseReader) -> Result<Vec<u8>> {
        let len = r.read_vint()? as usize;
        r.read_bytes(len)
    }
}

/// PositiveIntOutputs: non-negative longs, 0 is NO_OUTPUT.
pub struct PositiveIntOutputs;

impl Outputs for PositiveIntOutputs {
    type T = i64;
    fn no_output() -> i64 {
        0
    }
    fn common(a: &i64, b: &i64) -> i64 {
        if *a == 0 || *b == 0 {
            0
        } else {
            (*a).min(*b)
        }
    }
    fn subtract(output: &i64, inc: &i64) -> i64 {
        debug_assert!(output >= inc);
        output - inc
    }
    fn add(prefix: &i64, output: &i64) -> i64 {
        prefix + output
    }
    fn write(o: &i64, out: &mut dyn FstSink) {
        out.write_vlong(*o as u64);
    }
    fn read(r: &mut ReverseReader) -> Result<i64> {
        r.read_vlong()
    }
}

/// PairOutputs: both halves, each with its own algebra; the pair of two
/// NO_OUTPUTs is NO_OUTPUT.
pub struct PairOutputs<A, B>(std::marker::PhantomData<(A, B)>);

impl<A: Outputs, B: Outputs> Outputs for PairOutputs<A, B> {
    type T = (A::T, B::T);
    fn no_output() -> Self::T {
        (A::no_output(), B::no_output())
    }
    fn common(a: &Self::T, b: &Self::T) -> Self::T {
        (A::common(&a.0, &b.0), B::common(&a.1, &b.1))
    }
    fn subtract(output: &Self::T, inc: &Self::T) -> Self::T {
        (A::subtract(&output.0, &inc.0), B::subtract(&output.1, &inc.1))
    }
    fn add(prefix: &Self::T, output: &Self::T) -> Self::T {
        (A::add(&prefix.0, &output.0), B::add(&prefix.1, &output.1))
    }
    fn write(o: &Self::T, out: &mut dyn FstSink) {
        A::write(&o.0, out);
        B::write(&o.1, out);
    }
    fn read(r: &mut ReverseReader) -> Result<Self::T> {
        let a = A::read(r)?;
        let b = B::read(r)?;
        Ok((a, b))
    }
}

// ---------------- the reused buffers ----------------

/// GrowableByteArrayDataOutput: a position over a byte array that keeps
/// its content (stale bytes included) when it grows.
struct Scratch {
    bytes: Vec<u8>,
    pos: usize,
}

impl FstSink for Scratch {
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

struct Arc<T> {
    label: i32,
    /// the compiled target node; None while it is the next frontier node
    target: Option<i64>,
    is_final: bool,
    output: T,
    next_final_output: T,
}

struct UnCompiledNode<O: Outputs> {
    arcs: Vec<Arc<O::T>>,
    output: O::T,
    is_final: bool,
    depth: usize,
}

impl<O: Outputs> UnCompiledNode<O> {
    fn new(depth: usize) -> Self {
        Self { arcs: Vec::new(), output: O::no_output(), is_final: false, depth }
    }

    fn clear(&mut self) {
        self.arcs.clear();
        self.is_final = false;
        self.output = O::no_output();
    }

    fn add_arc(&mut self, label: i32) {
        debug_assert!(self.arcs.last().map_or(true, |a| label > a.label));
        self.arcs.push(Arc { label, target: None, is_final: false, output: O::no_output(), next_final_output: O::no_output() });
    }

    /// NodeHash's view of the node: its arcs
    fn key(&self) -> Vec<(i32, i64, bool, O::T, O::T)> {
        self.arcs
            .iter()
            .map(|a| (a.label, a.target.expect("compiled"), a.is_final, a.output.clone(), a.next_final_output.clone()))
            .collect()
    }

    fn replace_last(&mut self, label: i32, target: i64, next_final_output: O::T, is_final: bool) {
        let arc = self.arcs.last_mut().expect("an arc");
        debug_assert_eq!(arc.label, label);
        arc.target = Some(target);
        arc.next_final_output = next_final_output;
        arc.is_final = is_final;
    }

    fn set_last_output(&mut self, label: i32, output: O::T) {
        let arc = self.arcs.last_mut().expect("an arc");
        debug_assert_eq!(arc.label, label);
        arc.output = output;
    }

    fn prepend_output(&mut self, prefix: &O::T) {
        for arc in &mut self.arcs {
            arc.output = O::add(prefix, &arc.output);
        }
        if self.is_final {
            self.output = O::add(prefix, &self.output);
        }
    }
}

/// NodeHash while it is exact: the frozen nodes by their arcs, and what
/// Lucene's RAM estimate of its primary table counts.
struct NodeHash<T> {
    nodes: std::collections::HashMap<Vec<(i32, i64, bool, T, T)>, i64>,
    count: i64,
    copied_bytes: i64,
    ram_limit_bytes: i64,
    overflowed: bool,
}

/// PackedInts.bitsRequired
fn bits_required(max_value: i64) -> i64 {
    (64 - (max_value as u64).leading_zeros() as i64).max(1)
}

/// FSTCompiler over BYTE1 inputs, fixed-length arcs allowed, the default
/// direct-addressing oversizing factor; suffixes shared or not. Inputs must
/// be added in sorted order, each once.
pub struct FstCompiler<O: Outputs = ByteSequenceOutputs> {
    version: i32,
    frontier: Vec<UnCompiledNode<O>>,
    dedup: Option<NodeHash<O::T>>,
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
    empty_output: Option<O::T>,
}

/// A compiled FST: its metadata and node bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fst<T = Vec<u8>> {
    pub empty_output: Option<T>,
    pub start_node: i64,
    pub num_bytes: i64,
    pub bytes: Vec<u8>,
}

impl FstCompiler<ByteSequenceOutputs> {
    /// Byte-sequence outputs without suffix sharing. `version`:
    /// FST.VERSION_90 or VERSION_CONTINUOUS_ARCS (the latter writes nodes
    /// of consecutive labels as continuous arcs).
    pub fn new(version: i32) -> Self {
        Self::with_outputs(version, None)
    }
}

impl<O: Outputs> FstCompiler<O> {
    /// `suffix_ram_limit_mb`: FSTCompiler.Builder.suffixRAMLimitMB, None
    /// for 0 (no suffix sharing); the builder's default is 32.
    pub fn with_outputs(version: i32, suffix_ram_limit_mb: Option<f64>) -> Self {
        assert!((VERSION_90..=VERSION_CURRENT).contains(&version), "FST version {version}");
        Self {
            version,
            frontier: (0..10).map(UnCompiledNode::new).collect(),
            dedup: suffix_ram_limit_mb.map(|mb| NodeHash {
                nodes: std::collections::HashMap::new(),
                count: 0,
                copied_bytes: 0,
                ram_limit_bytes: (mb * 1024.0 * 1024.0) as i64,
                overflowed: false,
            }),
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

    /// Whether suffix sharing stopped being exact (NodeHash past half its
    /// RAM limit): what the compiler built is then not what Lucene builds.
    pub fn suffix_table_overflowed(&self) -> bool {
        self.dedup.as_ref().is_some_and(|d| d.overflowed)
    }

    fn compile_node(&mut self, idx: usize) -> i64 {
        let bytes_pos_start = self.num_bytes_written;
        let node = if self.dedup.is_some() {
            if self.frontier[idx].arcs.is_empty() {
                // an end node: no bytes, yet the last frozen node
                let node = self.add_node(idx);
                self.last_frozen_node = node;
                node
            } else {
                self.dedup_add(idx)
            }
        } else {
            self.add_node(idx)
        };
        if self.num_bytes_written != bytes_pos_start {
            self.last_frozen_node = node;
        }
        self.frontier[idx].clear();
        node
    }

    /// NodeHash.add: an equal frozen node, or the node written now.
    fn dedup_add(&mut self, idx: usize) -> i64 {
        let key = self.frontier[idx].key();
        if let Some(&address) = self.dedup.as_ref().expect("dedup").nodes.get(&key) {
            return address;
        }
        let address = self.add_node(idx);
        let node_len = self.scratch.pos as i64;
        let d = self.dedup.as_mut().expect("dedup");
        d.nodes.insert(key, address);
        d.count += 1;
        d.copied_bytes += node_len;
        let ram_bytes_used = d.count * 2 * bits_required(address) / 8
            + d.count * 2 * bits_required(d.copied_bytes) / 8
            + d.copied_bytes;
        if ram_bytes_used >= d.ram_limit_bytes / 2 {
            d.overflowed = true;
        }
        address
    }

    fn should_expand_node_with_fixed_length_arcs(node: &UnCompiledNode<O>) -> bool {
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

    fn write_node(&mut self, node_in: &UnCompiledNode<O>) -> i64 {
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
            let no_output = O::no_output();
            if arc.is_final {
                flags += BIT_FINAL_ARC;
                if arc.next_final_output != no_output {
                    flags += BIT_ARC_HAS_FINAL_OUTPUT;
                }
            } else {
                debug_assert!(arc.next_final_output == no_output);
            }
            let target_has_arcs = target > 0;
            if !target_has_arcs {
                flags += BIT_STOP_NODE;
            }
            if arc.output != no_output {
                flags += BIT_ARC_HAS_OUTPUT;
            }
            self.scratch.write_u8(flags);
            let label_start = self.scratch.pos;
            // INPUT_TYPE.BYTE1
            self.scratch.write_u8(arc.label as u8);
            let num_label_bytes = self.scratch.pos - label_start;
            if arc.output != no_output {
                O::write(&arc.output, &mut self.scratch);
            }
            if arc.next_final_output != no_output {
                O::write(&arc.next_final_output, &mut self.scratch);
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
        node_in: &UnCompiledNode<O>,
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

    fn write_presence_bits(&mut self, node_in: &UnCompiledNode<O>) {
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
    pub fn add(&mut self, input: &[u8], output: &O::T) {
        let mut output = output.clone();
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
        assert!(!same_input, "the outputs of an input added twice cannot be merged");
        let last = input.len();
        self.frontier[last].is_final = true;
        self.frontier[last].output = O::no_output();
        // push conflicting outputs forward, only as far as needed
        for idx in 1..prefix_len_plus1 {
            let label = input[idx - 1] as i32;
            let last_output = self.frontier[idx - 1].arcs.last().expect("an arc").output.clone();
            let common_output_prefix = if last_output != O::no_output() {
                let common_prefix = O::common(&output, &last_output);
                let word_suffix = O::subtract(&last_output, &common_prefix);
                self.frontier[idx - 1].set_last_output(label, common_prefix.clone());
                self.frontier[idx].prepend_output(&word_suffix);
                common_prefix
            } else {
                O::no_output()
            };
            output = O::subtract(&output, &common_output_prefix);
        }
        let label = input[prefix_len_plus1 - 1] as i32;
        self.frontier[prefix_len_plus1 - 1].set_last_output(label, output);
        self.last_input = input.to_vec();
    }

    /// FSTCompiler.compile: None for an FST that accepts nothing.
    pub fn compile(mut self) -> Option<Fst<O::T>> {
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

impl<T> Fst<T> {
    /// FST.save: the metadata to `meta_out` (FSTMetadata.save, whose
    /// header always names VERSION_CURRENT), the node bytes to `out`.
    pub fn save<O: Outputs<T = T>>(&self, meta_out: &mut Output, out: &mut Output) {
        meta_out.write_header(FILE_FORMAT_NAME, VERSION_CURRENT);
        match &self.empty_output {
            Some(empty) => {
                meta_out.write_u8(1);
                // the empty-string output (writeFinalOutput), reversed
                let mut ros = Output::new();
                O::write(empty, &mut ros);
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

    /// FST.save(out, out), as the completion dictionary stores it: the
    /// metadata, then the node bytes, in one output.
    pub fn save_to<O: Outputs<T = T>>(&self, out: &mut Output) {
        let mut meta = Output::new();
        let mut data = Output::new();
        self.save::<O>(&mut meta, &mut data);
        out.write_bytes(&meta.buf);
        out.write_bytes(&data.buf);
    }
}

// ---------------- reading ----------------

/// FST.INPUT_TYPE.BYTE1: one unsigned byte per label.
pub const INPUT_TYPE_BYTE1: u8 = 0;
/// FST.INPUT_TYPE.BYTE2: one unsigned short per label (UTF-16 code units).
pub const INPUT_TYPE_BYTE2: u8 = 1;
/// FST.VERSION_LITTLE_ENDIAN: BYTE2 labels before it are big-endian.
const VERSION_LITTLE_ENDIAN: i32 = 8;

/// FST.FSTMetadata as FST.readMetadata reads it (BYTE1 and BYTE2 inputs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FstMetadata<T = Vec<u8>> {
    pub version: i32,
    /// INPUT_TYPE_BYTE1 or INPUT_TYPE_BYTE2
    pub input_type: u8,
    pub empty_output: Option<T>,
    pub start_node: i64,
    pub num_bytes: i64,
}

/// FST.readMetadata over ByteSequenceOutputs.
pub fn read_metadata(input: &mut ByteSliceInput) -> Result<FstMetadata> {
    read_metadata_with::<ByteSequenceOutputs>(input)
}

/// FST.readMetadata
pub fn read_metadata_with<O: Outputs>(input: &mut ByteSliceInput) -> Result<FstMetadata<O::T>> {
    let version = crate::codec_util::check_header(input, FILE_FORMAT_NAME, VERSION_START, VERSION_CURRENT)?;
    let empty_output = if input.read_u8()? == 1 {
        let num_bytes = input.read_vint()? as usize;
        let stored = input.read_bytes(num_bytes)?;
        if num_bytes == 0 {
            Some(O::no_output())
        } else {
            // written reversed: read backwards from its end
            let mut reader = ReverseReader { data: stored, pos: num_bytes as i64 - 1 };
            Some(O::read(&mut reader)?)
        }
    } else {
        None
    };
    let input_type = input.read_u8()?;
    if input_type != INPUT_TYPE_BYTE1 && input_type != INPUT_TYPE_BYTE2 {
        // BYTE4 (vint labels): no FST read here uses it
        return Err(CorruptIndex::msg(input.position(), format!("FST input type {input_type} is not BYTE1 or BYTE2")));
    }
    let start_node = input.read_vlong()?;
    let num_bytes = input.read_vlong()?;
    Ok(FstMetadata { version, input_type, empty_output, start_node, num_bytes })
}

/// FST.BytesReader over the node bytes: reads backwards.
pub struct ReverseReader<'a> {
    data: &'a [u8],
    pos: i64,
}

impl ReverseReader<'_> {
    pub fn read_u8(&mut self) -> Result<u8> {
        let b = usize::try_from(self.pos)
            .ok()
            .and_then(|p| self.data.get(p))
            .copied()
            .ok_or_else(|| CorruptIndex::msg(0, format!("FST read at {} out of bounds", self.pos)))?;
        self.pos -= 1;
        Ok(b)
    }

    pub fn read_vint(&mut self) -> Result<i32> {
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

    pub fn read_vlong(&mut self) -> Result<i64> {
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

    pub fn read_bytes(&mut self, n: usize) -> Result<Vec<u8>> {
        (0..n).map(|_| self.read_u8()).collect()
    }
}

/// An arc as FST.readArc reads it.
#[derive(Debug, Clone)]
pub struct ReadArc<T> {
    pub label: u32,
    pub flags: u8,
    pub output: T,
    pub next_final_output: T,
    /// the target node: > 0 a node with arcs, FINAL_END_NODE (-1) or
    /// NON_FINAL_END_NODE (0) none
    pub target: i64,
}

impl<T> ReadArc<T> {
    pub fn is_final(&self) -> bool {
        self.flags & BIT_FINAL_ARC != 0
    }
}

/// FST.readArc after the flags (and the label, for linear and
/// binary-search nodes).
fn read_arc_rest<O: Outputs>(r: &mut ReverseReader, flags: u8, label: u32) -> Result<(ReadArc<O::T>, bool)> {
    let output = if flags & BIT_ARC_HAS_OUTPUT != 0 { O::read(r)? } else { O::no_output() };
    let next_final_output = if flags & BIT_ARC_HAS_FINAL_OUTPUT != 0 { O::read(r)? } else { O::no_output() };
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

/// How an FST's labels are stored: its input type and format version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabelFormat {
    pub input_type: u8,
    pub version: i32,
}

impl LabelFormat {
    pub const BYTE1: LabelFormat = LabelFormat { input_type: INPUT_TYPE_BYTE1, version: VERSION_CURRENT };

    pub fn of<T>(meta: &FstMetadata<T>) -> LabelFormat {
        LabelFormat { input_type: meta.input_type, version: meta.version }
    }

    /// FST.readLabel
    fn read(self, r: &mut ReverseReader) -> Result<u32> {
        if self.input_type == INPUT_TYPE_BYTE1 {
            return Ok(r.read_u8()? as u32);
        }
        // DataInput.readShort: little-endian; byte-reversed before
        // VERSION_LITTLE_ENDIAN
        let b1 = r.read_u8()? as u32;
        let b2 = r.read_u8()? as u32;
        Ok(if self.version < VERSION_LITTLE_ENDIAN { (b1 << 8) | b2 } else { (b2 << 8) | b1 })
    }
}

/// The arcs of the node at `address`, in label order (FST.readFirstRealTargetArc
/// and readNextRealArc over the four node layouts), of an FST over BYTE1
/// inputs.
pub fn read_node<O: Outputs>(data: &[u8], address: i64) -> Result<Vec<ReadArc<O::T>>> {
    read_node_with::<O>(data, address, LabelFormat::BYTE1)
}

/// The arcs of the node at `address`, in label order, its labels stored as
/// `labels` says.
pub fn read_node_with<O: Outputs>(data: &[u8], address: i64, labels: LabelFormat) -> Result<Vec<ReadArc<O::T>>> {
    let mut r = ReverseReader { data, pos: address };
    let node_flags = r.read_u8()?;
    let mut arcs = Vec::new();
    match node_flags {
        ARCS_FOR_BINARY_SEARCH | ARCS_FOR_DIRECT_ADDRESSING | ARCS_FOR_CONTINUOUS => {
            let num_arcs = r.read_vint()? as i64;
            let bytes_per_arc = r.read_vint()? as i64;
            let mut presence = Vec::new();
            let mut first_label = 0u32;
            if node_flags == ARCS_FOR_DIRECT_ADDRESSING {
                presence = r.read_bytes(num_presence_bytes(num_arcs as usize))?;
                first_label = labels.read(&mut r)?;
            } else if node_flags == ARCS_FOR_CONTINUOUS {
                first_label = labels.read(&mut r)?;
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
                    labels.read(&mut a)?
                } else {
                    first_label + range_index as u32
                };
                let (arc, target_next) = read_arc_rest::<O>(&mut a, flags, label)?;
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
                let label = labels.read(&mut r)?;
                let (arc, target_next) = read_arc_rest::<O>(&mut r, flags, label)?;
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

/// FST.findTargetArc: the arc of the node at `address` with `label`, if
/// any, found by its layout (binary search, direct addressing, continuous
/// labels, or a linear scan) without reading the node's other arcs.
pub fn find_target_arc_with<O: Outputs>(data: &[u8], address: i64, label: u32, labels: LabelFormat) -> Result<Option<ReadArc<O::T>>> {
    let mut r = ReverseReader { data, pos: address };
    let node_flags = r.read_u8()?;
    if node_flags != ARCS_FOR_BINARY_SEARCH && node_flags != ARCS_FOR_DIRECT_ADDRESSING && node_flags != ARCS_FOR_CONTINUOUS {
        // a linear node: few arcs
        return Ok(read_node_with::<O>(data, address, labels)?.into_iter().find(|a| a.label == label));
    }
    let num_arcs = r.read_vint()? as i64;
    let bytes_per_arc = r.read_vint()? as i64;
    let slot = if node_flags == ARCS_FOR_BINARY_SEARCH {
        let pos_arcs_start = r.pos;
        let (mut low, mut high) = (0i64, num_arcs - 1);
        let mut found = None;
        while low <= high {
            let mid = (low + high) >> 1;
            let mut a = ReverseReader { data, pos: pos_arcs_start - mid * bytes_per_arc - 1 };
            let mid_label = labels.read(&mut a)?;
            match mid_label.cmp(&label) {
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid - 1,
                std::cmp::Ordering::Equal => {
                    found = Some(mid);
                    break;
                }
            }
        }
        match found {
            Some(mid) => (pos_arcs_start, mid),
            None => return Ok(None),
        }
    } else {
        let presence = if node_flags == ARCS_FOR_DIRECT_ADDRESSING {
            r.read_bytes(num_presence_bytes(num_arcs as usize))?
        } else {
            Vec::new()
        };
        let first_label = labels.read(&mut r)?;
        let Some(index) = label.checked_sub(first_label).map(|i| i as i64).filter(|&i| i < num_arcs) else {
            return Ok(None);
        };
        if node_flags == ARCS_FOR_DIRECT_ADDRESSING {
            let byte = presence[(index >> 3) as usize];
            if byte & (1 << (index & 7)) == 0 {
                return Ok(None);
            }
            // the arc's slot: the labels present before it
            let whole: i64 = presence[..(index >> 3) as usize].iter().map(|b| b.count_ones() as i64).sum();
            let partial = (byte & ((1u16 << (index & 7)) - 1) as u8).count_ones() as i64;
            (r.pos, whole + partial)
        } else {
            (r.pos, index)
        }
    };
    let (pos_arcs_start, slot) = slot;
    let mut a = ReverseReader { data, pos: pos_arcs_start - slot * bytes_per_arc };
    let flags = a.read_u8()?;
    if node_flags == ARCS_FOR_BINARY_SEARCH {
        labels.read(&mut a)?;
    }
    let (arc, target_next) = read_arc_rest::<O>(&mut a, flags, label)?;
    if target_next {
        return Err(CorruptIndex::msg(0, "a fixed-length arc pointing to the next node"));
    }
    Ok(Some(arc))
}

/// Every (input, output) pair of an FST, in input order (BytesRefFSTEnum).
pub fn entries(meta: &FstMetadata, data: &[u8]) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    entries_with::<ByteSequenceOutputs>(meta, data)
}

/// Every (input, output) pair of an FST, in input order.
pub fn entries_with<O: Outputs>(meta: &FstMetadata<O::T>, data: &[u8]) -> Result<Vec<(Vec<u8>, O::T)>> {
    let mut out = Vec::new();
    if let Some(empty) = &meta.empty_output {
        out.push((Vec::new(), empty.clone()));
    }
    if meta.start_node > 0 {
        let mut prefix = Vec::new();
        collect::<O>(data, meta.start_node, &mut prefix, &O::no_output(), &mut out)?;
    }
    Ok(out)
}

fn collect<O: Outputs>(data: &[u8], node: i64, prefix: &mut Vec<u8>, acc: &O::T, out: &mut Vec<(Vec<u8>, O::T)>) -> Result<()> {
    for arc in read_node::<O>(data, node)? {
        // BYTE1 labels
        prefix.push(arc.label as u8);
        let output = O::add(acc, &arc.output);
        if arc.flags & BIT_FINAL_ARC != 0 {
            out.push((prefix.clone(), O::add(&output, &arc.next_final_output)));
        }
        if arc.target > 0 {
            collect::<O>(data, arc.target, prefix, &output, out)?;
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
            c.add(i, &o.to_vec());
        }
        c.compile().expect("non-empty")
    }

    fn round_trip(fst: &Fst) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut meta = Output::new();
        let mut data = Output::new();
        fst.save::<ByteSequenceOutputs>(&mut meta, &mut data);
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

    type WeightPayload = PairOutputs<PositiveIntOutputs, ByteSequenceOutputs>;

    #[test]
    fn shared_suffixes_and_pair_outputs_round_trip() {
        let mut pairs: Vec<(Vec<u8>, (i64, Vec<u8>))> = Vec::new();
        for (i, w) in ["abc", "abd", "xbc", "xbd", "ybc", "ybd"].iter().enumerate() {
            let mut input = w.as_bytes().to_vec();
            input.extend_from_slice(&[0, 0]);
            pairs.push((input, (100 - i as i64, vec![b'p', i as u8])));
        }
        let mut shared = FstCompiler::<WeightPayload>::with_outputs(VERSION_CURRENT, Some(32.0));
        let mut plain = FstCompiler::<WeightPayload>::with_outputs(VERSION_CURRENT, None);
        for (i, o) in &pairs {
            shared.add(i, o);
            plain.add(i, o);
        }
        assert!(!shared.suffix_table_overflowed());
        let shared = shared.compile().unwrap();
        let plain = plain.compile().unwrap();
        assert!(shared.bytes.len() < plain.bytes.len());
        let mut out = Output::new();
        shared.save_to::<WeightPayload>(&mut out);
        let mut input = ByteSliceInput::new(&out.buf);
        let meta = read_metadata_with::<WeightPayload>(&mut input).unwrap();
        let data = &out.buf[input.position()..];
        assert_eq!(meta.num_bytes as usize, data.len());
        assert_eq!(entries_with::<WeightPayload>(&meta, data).unwrap(), pairs);
    }

    #[test]
    fn an_arc_to_a_shared_end_node_compiled_last_targets_the_next_node() {
        // with suffix sharing, compiling an end node makes it the last
        // frozen node: the arc to it is written with BIT_TARGET_NEXT too
        let mut c = FstCompiler::<ByteSequenceOutputs>::with_outputs(VERSION_CURRENT, Some(32.0));
        c.add(b"a", &b"o".to_vec());
        let fst = c.compile().unwrap();
        let flags = BIT_LAST_ARC + BIT_FINAL_ARC + BIT_TARGET_NEXT + BIT_STOP_NODE + BIT_ARC_HAS_OUTPUT;
        assert_eq!(fst.bytes, vec![0, b'o', 1, b'a', flags]);
    }
}
