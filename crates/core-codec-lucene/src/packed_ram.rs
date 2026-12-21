// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/util/RamUsageEstimator.java (the HotSpot constants,
//   alignObjectSize, sizeOf, shallowSizeOf, shallowSizeOfInstance); util/PagedBytes.java
//   (copyUsingLengthPrefix, freeze, Reader.ramBytesUsed); util/packed/PackedInts.java
//   (fastestFormatAndBits, bitsRequired, NullReader.ramBytesUsed); util/packed/Packed64.java
//   (ramBytesUsed); util/packed/{PackedLongValues, DeltaPackedLongValues, MonotonicLongValues}.java
//   (Builder.pack and build's ramBytesUsed); util/packed/MonotonicBlockPackedReader.java (expected)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// What Lucene's in-heap structures report as their size (Accountable.
// ramBytesUsed), which Elasticsearch publishes as its field data memory.
// The numbers are a contract: they show in the stats APIs. The structures
// themselves are a JVM artifact (packed arrays and paged byte blocks keep
// the Java heap small): callers keep their data in plain Rust collections
// and feed the same values through these models, which reproduce each
// structure's layout decisions (pages, bits per value, block boundaries)
// and the sizes HotSpot gives them.

// ------------------------------------------------------ RamUsageEstimator

/// A reference under compressed oops (a 64-bit HotSpot whose heap is
/// under 32 GB, as Elasticsearch's default heap sizing makes it).
pub const NUM_BYTES_OBJECT_REF: i64 = 4;
/// 8 + NUM_BYTES_OBJECT_REF
pub const NUM_BYTES_OBJECT_HEADER: i64 = 12;
/// alignObjectSize(NUM_BYTES_OBJECT_HEADER + Integer.BYTES)
pub const NUM_BYTES_ARRAY_HEADER: i64 = 16;
pub const NUM_BYTES_OBJECT_ALIGNMENT: i64 = 8;

/// alignObjectSize: rounded up to the object alignment.
pub fn align_object_size(size: i64) -> i64 {
    let size = size + NUM_BYTES_OBJECT_ALIGNMENT - 1;
    size - size % NUM_BYTES_OBJECT_ALIGNMENT
}

/// sizeOf(byte[])
pub fn size_of_bytes(len: usize) -> i64 {
    align_object_size(NUM_BYTES_ARRAY_HEADER + len as i64)
}

/// sizeOf(long[])
pub fn size_of_longs(len: usize) -> i64 {
    align_object_size(NUM_BYTES_ARRAY_HEADER + 8 * len as i64)
}

/// sizeOf(float[])
pub fn size_of_floats(len: usize) -> i64 {
    align_object_size(NUM_BYTES_ARRAY_HEADER + 4 * len as i64)
}

/// shallowSizeOf(Object[]): the array of references alone.
pub fn shallow_size_of_refs(len: usize) -> i64 {
    align_object_size(NUM_BYTES_ARRAY_HEADER + NUM_BYTES_OBJECT_REF * len as i64)
}

/// shallowSizeOfInstance: the header and every instance field of the class
/// and its superclasses, summed unaligned, then aligned. `refs` reference
/// fields and `primitive_bytes` of primitive ones.
pub const fn shallow_size_of_instance(refs: i64, primitive_bytes: i64) -> i64 {
    let size = NUM_BYTES_OBJECT_HEADER + refs * NUM_BYTES_OBJECT_REF + primitive_bytes + NUM_BYTES_OBJECT_ALIGNMENT - 1;
    size - size % NUM_BYTES_OBJECT_ALIGNMENT
}

// ------------------------------------------------------------- PackedInts

/// No memory overhead at all, but the returned implementation may be slow.
pub const COMPACT: f32 = 0.0;
/// At most 25% memory overhead.
pub const DEFAULT: f32 = 0.25;
/// At most 50% memory overhead, always select a reasonably fast implementation.
pub const FAST: f32 = 0.5;
/// At most 700% memory overhead, always select a direct implementation.
pub const FASTEST: f32 = 7.0;

/// bitsRequired / unsignedBitsRequired: the bits to store values up to
/// `max_value` (at least 1).
pub fn bits_required(max_value: u64) -> u32 {
    (64 - max_value.leading_zeros()).max(1)
}

/// fastestFormatAndBits: the bits per value the PACKED format is given
/// for `bits_per_value`, rounded up to 8, 16, 32 or 64 when the overhead
/// ratio allows it.
pub fn fastest_bits_per_value(bits_per_value: u32, acceptable_overhead_ratio: f32) -> u32 {
    let ratio = acceptable_overhead_ratio.clamp(COMPACT, FASTEST);
    let acceptable_overhead_per_value = ratio * bits_per_value as f32; // in bits
    let max_bits_per_value = bits_per_value + acceptable_overhead_per_value as u32;
    for rounded in [8, 16, 32, 64] {
        if bits_per_value <= rounded && max_bits_per_value >= rounded {
            return rounded;
        }
    }
    bits_per_value
}

/// Packed64.ramBytesUsed: the instance (a header, three ints, a long and
/// the blocks reference) and its long[] of `ceil(valueCount * bpv / 64)`
/// blocks (Format.PACKED.longCount).
pub fn packed64_ram_bytes_used(value_count: usize, bits_per_value: u32) -> i64 {
    let byte_count = (value_count as u64 * bits_per_value as u64).div_ceil(8);
    let long_count = byte_count.div_ceil(8) as usize;
    align_object_size(NUM_BYTES_OBJECT_HEADER + 3 * 4 + 8 + NUM_BYTES_OBJECT_REF) + size_of_longs(long_count)
}

/// PackedInts.getMutable(valueCount, bitsPerValue, ratio).ramBytesUsed():
/// always a Packed64 in Lucene 10, with the fastest bits per value.
pub fn mutable_ram_bytes_used(value_count: usize, bits_per_value: u32, acceptable_overhead_ratio: f32) -> i64 {
    packed64_ram_bytes_used(value_count, fastest_bits_per_value(bits_per_value, acceptable_overhead_ratio))
}

/// NullReader.ramBytesUsed: the shared instance of a default page costs
/// nothing; any other is a header and its count.
fn null_reader_ram_bytes_used(value_count: usize) -> i64 {
    if value_count == PackedLongValues::DEFAULT_PAGE_SIZE {
        0
    } else {
        align_object_size(NUM_BYTES_OBJECT_HEADER + 4)
    }
}

// ------------------------------------------------------- PackedLongValues

/// Which PackedLongValues.Builder: values packed as they are, as deltas
/// from each page's minimum, or as deltas from each page's line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackedKind {
    Packed,
    Delta,
    Monotonic,
}

/// PackedLongValues.Builder, keeping only what the built instance's
/// ramBytesUsed needs: each page's reader size.
#[derive(Debug, Clone)]
pub struct PackedLongValues {
    kind: PackedKind,
    page_size: usize,
    acceptable_overhead_ratio: f32,
    pending: Vec<i64>,
    /// the ramBytesUsed of each packed page's reader
    readers: Vec<i64>,
}

impl PackedLongValues {
    pub const DEFAULT_PAGE_SIZE: usize = 256;
    const MIN_PAGE_SIZE: usize = 64;
    const MAX_PAGE_SIZE: usize = 1 << 20;

    /// PackedLongValues.{packed,deltaPacked,monotonic}Builder(pageSize, ratio)
    pub fn builder(kind: PackedKind, page_size: usize, acceptable_overhead_ratio: f32) -> Self {
        // checkBlockSize
        assert!(
            (Self::MIN_PAGE_SIZE..=Self::MAX_PAGE_SIZE).contains(&page_size) && page_size.is_power_of_two(),
            "blockSize must be a power of two between {} and {}, got {page_size}",
            Self::MIN_PAGE_SIZE,
            Self::MAX_PAGE_SIZE
        );
        PackedLongValues {
            kind,
            page_size,
            acceptable_overhead_ratio,
            pending: Vec::with_capacity(page_size),
            readers: Vec::new(),
        }
    }

    /// add(long): a full page is packed first.
    pub fn add(&mut self, value: i64) {
        if self.pending.len() == self.page_size {
            self.pack();
        }
        self.pending.push(value);
    }

    /// pack: the subclasses' transformations, then the page's reader.
    fn pack(&mut self) {
        let values = &mut self.pending;
        let n = values.len();
        if self.kind == PackedKind::Monotonic {
            let average = if n == 1 { 0.0 } else { values[n - 1].wrapping_sub(values[0]) as f32 / (n - 1) as f32 };
            for (i, v) in values.iter_mut().enumerate() {
                *v = v.wrapping_sub(expected(0, average, i));
            }
        }
        if self.kind != PackedKind::Packed {
            let min = values.iter().copied().min().expect("a page has values");
            for v in values.iter_mut() {
                *v = v.wrapping_sub(min);
            }
        }
        let min = values.iter().copied().min().expect("a page has values");
        let max = values.iter().copied().max().expect("a page has values");
        let ram = if min == 0 && max == 0 {
            null_reader_ram_bytes_used(n)
        } else {
            let bits = if min < 0 { 64 } else { bits_required(max as u64) };
            mutable_ram_bytes_used(n, bits, self.acceptable_overhead_ratio)
        };
        self.readers.push(ram);
        values.clear();
    }

    /// build().ramBytesUsed(): the instance, its array of page readers with
    /// each reader, and the per-page minimums and averages arrays of the
    /// delta and monotonic kinds.
    pub fn build_ram_bytes_used(mut self) -> i64 {
        if !self.pending.is_empty() {
            self.pack();
        }
        let pages = self.readers.len();
        let readers = shallow_size_of_refs(pages) + self.readers.iter().sum::<i64>();
        // PackedLongValues: values, pageShift, pageMask, size, ramBytesUsed;
        // DeltaPackedLongValues adds mins, MonotonicLongValues averages
        const PACKED: i64 = shallow_size_of_instance(1, 4 + 4 + 8 + 8);
        const DELTA: i64 = shallow_size_of_instance(2, 4 + 4 + 8 + 8);
        const MONOTONIC: i64 = shallow_size_of_instance(3, 4 + 4 + 8 + 8);
        match self.kind {
            PackedKind::Packed => PACKED + readers,
            PackedKind::Delta => DELTA + readers + size_of_longs(pages),
            PackedKind::Monotonic => MONOTONIC + readers + size_of_longs(pages) + size_of_floats(pages),
        }
    }
}

/// MonotonicBlockPackedReader.expected
fn expected(origin: i64, average: f32, index: usize) -> i64 {
    origin.wrapping_add((average * index as i64 as f32) as i64)
}

// -------------------------------------------------------------- PagedBytes

/// PagedBytes, keeping only its block layout: the pointers
/// copyUsingLengthPrefix returns and the frozen reader's size.
#[derive(Debug, Clone)]
pub struct PagedBytes {
    block_size: usize,
    num_blocks: usize,
    upto: usize,
    has_current_block: bool,
}

impl PagedBytes {
    /// new PagedBytes(blockBits)
    pub fn new(block_bits: u32) -> Self {
        assert!(block_bits > 0 && block_bits <= 31, "blockBits {block_bits}");
        let block_size = 1usize << block_bits;
        PagedBytes { block_size, num_blocks: 0, upto: block_size, has_current_block: false }
    }

    /// copyUsingLengthPrefix: where the bytes go (a 1-byte length prefix
    /// under 128 bytes, else 2), starting a new block when the bytes and a
    /// 2-byte prefix do not fit.
    pub fn copy_using_length_prefix(&mut self, len: usize) -> Result<i64, String> {
        if len >= 32768 {
            return Err(format!("max length is 32767 (got {len})"));
        }
        if self.upto + len + 2 > self.block_size {
            if len + 2 > self.block_size {
                return Err(format!("block size {} is too small to store length {len} bytes", self.block_size));
            }
            if self.has_current_block {
                self.num_blocks += 1; // addBlock
            }
            self.has_current_block = true;
            self.upto = 0;
        }
        let pointer = self.pointer();
        self.upto += if len < 128 { 1 } else { 2 } + len;
        Ok(pointer)
    }

    /// getPointer
    fn pointer(&self) -> i64 {
        if self.has_current_block {
            (self.num_blocks * self.block_size + self.upto) as i64
        } else {
            0
        }
    }

    /// freeze(trim).ramBytesUsed(): every block but the last at a full
    /// block's size, the last trimmed to its bytes (or the empty array).
    pub fn freeze_ram_bytes_used(self, trim: bool) -> i64 {
        let last_len = match (self.has_current_block, trim && self.upto < self.block_size) {
            (false, _) => 0,
            (true, true) => self.upto,
            (true, false) => self.block_size,
        };
        let num_blocks = self.num_blocks + 1;
        let bytes_used_per_block = align_object_size(self.block_size as i64 + NUM_BYTES_ARRAY_HEADER);
        // Reader: blocks, blockBits, blockMask, blockSize, bytesUsedPerBlock
        const READER: i64 = shallow_size_of_instance(1, 4 + 4 + 4 + 8);
        READER + shallow_size_of_refs(num_blocks) + (num_blocks as i64 - 1) * bytes_used_per_block + size_of_bytes(last_len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fastest_bits() {
        assert_eq!(fastest_bits_per_value(1, DEFAULT), 1);
        assert_eq!(fastest_bits_per_value(7, DEFAULT), 8);
        assert_eq!(fastest_bits_per_value(13, DEFAULT), 16);
        assert_eq!(fastest_bits_per_value(5, FAST), 5);
        assert_eq!(fastest_bits_per_value(6, FAST), 8);
        assert_eq!(fastest_bits_per_value(3, FASTEST), 8);
        assert_eq!(fastest_bits_per_value(9, COMPACT), 9);
    }

    #[test]
    fn packed_sizes() {
        // Packed64: 40 bytes of instance, the long[] aligned
        assert_eq!(packed64_ram_bytes_used(2, 2), 40 + 24);
        assert_eq!(packed64_ram_bytes_used(0, 1), 40 + 16);
        // one page of zeros: a NullReader of a non-default count
        let mut b = PackedLongValues::builder(PackedKind::Packed, 1024, DEFAULT);
        b.add(0);
        b.add(0);
        assert_eq!(b.build_ram_bytes_used(), 40 + 24 + 16);
        // a monotonic page of an exact line packs to zeros
        let mut b = PackedLongValues::builder(PackedKind::Monotonic, 1024, DEFAULT);
        for i in 0..10 {
            b.add(3 * i);
        }
        assert_eq!(b.build_ram_bytes_used(), 48 + 24 + 16 + 24 + 24);
        // two values 0 and 4: a reader of 3 bits (8 with the overhead allowed)
        let mut b = PackedLongValues::builder(PackedKind::Delta, 256, COMPACT);
        b.add(4);
        b.add(0);
        assert_eq!(b.build_ram_bytes_used(), 48 + 24 + (40 + 24) + 24);
    }

    #[test]
    fn paged_bytes() {
        let mut p = PagedBytes::new(15);
        assert_eq!(p.copy_using_length_prefix(3), Ok(0));
        assert_eq!(p.copy_using_length_prefix(200), Ok(4));
        // a reader of one block of 206 bytes
        assert_eq!(p.freeze_ram_bytes_used(true), 40 + 24 + 224);
        // no bytes at all: the empty array
        assert_eq!(PagedBytes::new(15).freeze_ram_bytes_used(true), 40 + 24 + 16);
        let mut p = PagedBytes::new(15);
        p.copy_using_length_prefix(32760).unwrap();
        assert_eq!(p.copy_using_length_prefix(10), Ok(32768));
        assert_eq!(p.freeze_ram_bytes_used(true), 40 + 24 + 32784 + 32);
    }
}
