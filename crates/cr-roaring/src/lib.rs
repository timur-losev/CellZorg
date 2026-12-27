// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/roaring/format.md, specs/roaring/errors.md
// No Elastic source code consulted. No RoaringBitmap library source code consulted.

//! The Roaring bitmap serialization formats as the reference node's
//! bitmap module reads and writes them: the 32-bit format and the 64-bit
//! "portable" format, what the reader accepts and the exact error of each
//! input it refuses, the structural validation of a 32-bit bitmap, and
//! the canonical bytes a run-optimized bitmap serializes to, including the
//! multi-shard OR fold whose run/array ties depend on the inputs' kinds.
//!
//! Written clean-room from the black-box specification in specs/roaring
//! (the public RoaringFormatSpec and probes of a reference node).

pub mod base64;

use std::collections::BTreeMap;

/// A failure as the reference node reports it: the exception type (as
/// its error JSON names it) and its reason (`None`: a JSON null).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JavaError {
    pub error_type: &'static str,
    pub reason: Option<String>,
}

impl JavaError {
    fn new(error_type: &'static str, reason: Option<String>) -> JavaError {
        JavaError { error_type, reason }
    }
}

const NO_RUN_COOKIE: u32 = 12346;
const RUN_COOKIE: u32 = 12347;
/// A container holding more values than this is not an array (format.md §2.2).
const MAX_ARRAY: usize = 4096;
const BITMAP_BYTES: usize = 8192;

/// A container's kind (format.md §2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Array,
    Bitmap,
    Run,
}

/// A container body as read or built.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Body {
    /// the low values, in the order stored
    Array(Vec<u16>),
    /// 1024 words; value j is bit j % 64 of word j / 64
    Bitmap(Box<[u64]>),
    /// (start, length - 1) pairs, in the order stored
    Run(Vec<(u16, u16)>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Container {
    key: u16,
    /// the descriptive header's cardinality (its stored value + 1)
    header_card: u32,
    body: Body,
}

impl Container {
    fn kind(&self) -> Kind {
        match self.body {
            Body::Array(_) => Kind::Array,
            Body::Bitmap(_) => Kind::Bitmap,
            Body::Run(_) => Kind::Run,
        }
    }

    /// The number of values the body describes: a run container's from its
    /// runs (the header value is ignored, format.md §2.3).
    fn cardinality(&self) -> u64 {
        match &self.body {
            Body::Array(v) => v.len() as u64,
            Body::Bitmap(w) => w.iter().map(|x| x.count_ones() as u64).sum(),
            Body::Run(r) => r.iter().map(|&(_, l)| l as u64 + 1).sum(),
        }
    }

    /// The low values as a sorted set (for the containers this crate
    /// builds, and validated ones).
    fn lows(&self) -> Vec<u16> {
        let mut out: Vec<u16> = match &self.body {
            Body::Array(v) => v.clone(),
            Body::Bitmap(w) => bitmap_values(w).collect(),
            Body::Run(r) => r.iter().flat_map(|&(s, l)| (s as u32..=(s as u32 + l as u32).min(0xFFFF)).map(|v| v as u16)).collect(),
        };
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The first and last values as the container stores them.
    fn first(&self) -> Option<u32> {
        let k = (self.key as u32) << 16;
        match &self.body {
            Body::Array(v) => v.first().map(|&x| k + x as u32),
            Body::Bitmap(w) => bitmap_values(w).next().map(|x| k + x as u32),
            Body::Run(r) => r.first().map(|&(s, _)| k + s as u32),
        }
    }

    fn last(&self) -> Option<u32> {
        let k = (self.key as u32) << 16;
        match &self.body {
            Body::Array(v) => v.last().map(|&x| k + x as u32),
            Body::Bitmap(w) => bitmap_values(w).last().map(|x| k + x as u32),
            Body::Run(r) => r.last().map(|&(s, l)| k.wrapping_add(s as u32 + l as u32)),
        }
    }
}

fn bitmap_values(words: &[u64]) -> impl Iterator<Item = u16> + '_ {
    words.iter().enumerate().flat_map(|(i, &w)| (0..64).filter(move |b| w >> b & 1 == 1).map(move |b| (i * 64 + b) as u16))
}

/// The maximal runs of a sorted set of lows, as (start, length - 1).
fn runs_of(lows: &[u16]) -> Vec<(u16, u16)> {
    let mut runs: Vec<(u16, u16)> = Vec::new();
    for &v in lows {
        match runs.last_mut() {
            Some((s, l)) if *s as u32 + *l as u32 + 1 == v as u32 => *l += 1,
            _ => runs.push((v, 0)),
        }
    }
    runs
}

/// The serialized size of the non-run kind a set of `c` lows takes.
fn non_run_size(c: usize) -> usize {
    if c <= MAX_ARRAY {
        2 * c
    } else {
        BITMAP_BYTES
    }
}

fn body_of(lows: &[u16], kind: Kind) -> Body {
    match kind {
        Kind::Array => Body::Array(lows.to_vec()),
        Kind::Run => Body::Run(runs_of(lows)),
        Kind::Bitmap => {
            let mut words = vec![0u64; 1024].into_boxed_slice();
            for &v in lows {
                words[v as usize / 64] |= 1 << (v % 64);
            }
            Body::Bitmap(words)
        }
    }
}

fn container_of(key: u16, lows: &[u16], kind: Kind) -> Container {
    Container { key, header_card: lows.len() as u32, body: body_of(lows, kind) }
}

/// The kind a set of lows serializes as on its own (format.md §4.1): run
/// when strictly smaller, a tie staying array.
fn canonical_kind(lows: &[u16]) -> Kind {
    let c = lows.len();
    let r = runs_of(lows).len();
    if 2 + 4 * r < non_run_size(c) {
        Kind::Run
    } else if c <= MAX_ARRAY {
        Kind::Array
    } else {
        Kind::Bitmap
    }
}

/// How a read reports running out of bytes: a buffer (the 32-bit reader)
/// or a stream (the 64-bit reader, errors.md §5).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Buffer,
    Stream,
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
    mode: Mode,
}

impl<'a> Cursor<'a> {
    fn short(&self) -> JavaError {
        match self.mode {
            Mode::Buffer => JavaError::new("buffer_underflow_exception", None),
            Mode::Stream => JavaError::new("e_o_f_exception", None),
        }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], JavaError> {
        if self.bytes.len() - self.pos < n {
            return Err(self.short());
        }
        let out = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(out)
    }

    fn u16(&mut self) -> Result<u16, JavaError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, JavaError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i64(&mut self) -> Result<i64, JavaError> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(i64::from_le_bytes(a))
    }

    /// Skips the offset header (errors.md R4: a buffer's limit check, a
    /// stream's end of file).
    fn skip_offsets(&mut self, n: usize) -> Result<(), JavaError> {
        let want = self.pos + 4 * n;
        if want > self.bytes.len() {
            return Err(match self.mode {
                Mode::Buffer => JavaError::new(
                    "illegal_argument_exception",
                    Some(format!("newPosition > limit: ({want} > {})", self.bytes.len())),
                ),
                Mode::Stream => self.short(),
            });
        }
        self.pos = want;
        Ok(())
    }
}

fn invalid_format(message: &str) -> JavaError {
    JavaError::new("i_o_exception", Some(format!("org.roaringbitmap.InvalidRoaringFormat: {message}")))
}

/// A 32-bit Roaring bitmap: its containers as read (not validated) or as
/// built.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bitmap32 {
    containers: Vec<Container>,
}

impl Bitmap32 {
    /// Reads the 32-bit format from the start of `bytes` (errors.md §3);
    /// the bytes after the bitmap are ignored.
    pub fn read(bytes: &[u8]) -> Result<Bitmap32, JavaError> {
        Bitmap32::read_from(&mut Cursor { bytes, pos: 0, mode: Mode::Buffer })
    }

    fn read_from(cur: &mut Cursor) -> Result<Bitmap32, JavaError> {
        let cookie = cur.u32()?;
        let (n, run_flags) = if cookie & 0xFFFF == RUN_COOKIE {
            let n = (cookie >> 16) as usize + 1;
            (n, Some(cur.take(n.div_ceil(8))?))
        } else if cookie == NO_RUN_COOKIE {
            let n = cur.u32()? as i32;
            if n > 65536 {
                return Err(invalid_format("Size too large"));
            }
            if n < 0 {
                return Err(JavaError::new("negative_array_size_exception", Some(n.to_string())));
            }
            (n as usize, None)
        } else {
            return Err(match cur.mode {
                Mode::Buffer => invalid_format(&format!("I failed to find one of the right cookies. {}", cookie as i32)),
                Mode::Stream => invalid_format("I failed to find a valid cookie."),
            });
        };
        let mut header = Vec::with_capacity(n);
        let raw = cur.take(4 * n)?;
        for pair in raw.chunks_exact(4) {
            header.push((u16::from_le_bytes([pair[0], pair[1]]), u16::from_le_bytes([pair[2], pair[3]]) as u32 + 1));
        }
        // the offsets are present for the no-run cookie, or four or more
        // containers; they are skipped, never checked (format.md §2.3)
        if run_flags.is_none() || n >= 4 {
            cur.skip_offsets(n)?;
        }
        let mut containers = Vec::with_capacity(n);
        for (i, &(key, header_card)) in header.iter().enumerate() {
            let is_run = run_flags.is_some_and(|f| f[i / 8] >> (i % 8) & 1 == 1);
            let body = if is_run {
                let runs = cur.u16()? as usize;
                let raw = cur.take(4 * runs)?;
                Body::Run(
                    raw.chunks_exact(4)
                        .map(|r| (u16::from_le_bytes([r[0], r[1]]), u16::from_le_bytes([r[2], r[3]])))
                        .collect(),
                )
            } else if header_card as usize <= MAX_ARRAY {
                let raw = cur.take(2 * header_card as usize)?;
                Body::Array(raw.chunks_exact(2).map(|v| u16::from_le_bytes([v[0], v[1]])).collect())
            } else {
                let raw = cur.take(BITMAP_BYTES)?;
                Body::Bitmap(
                    raw.chunks_exact(8)
                        .map(|w| {
                            let mut a = [0u8; 8];
                            a.copy_from_slice(w);
                            u64::from_le_bytes(a)
                        })
                        .collect(),
                )
            };
            containers.push(Container { key, header_card, body });
        }
        Ok(Bitmap32 { containers })
    }

    /// The structural validation of a 32-bit bitmap (errors.md §4, V1 to
    /// V7).
    pub fn validate(&self) -> bool {
        // V1
        if self.containers.windows(2).any(|w| w[0].key >= w[1].key) {
            return false;
        }
        self.containers.iter().all(|c| match &c.body {
            // V2
            Body::Array(v) => v.windows(2).all(|w| w[0] < w[1]),
            // V3
            Body::Bitmap(_) => c.cardinality() == c.header_card as u64,
            Body::Run(runs) => {
                let total: u64 = runs.iter().map(|&(_, l)| l as u64 + 1).sum();
                // V4, V6, V7
                !runs.is_empty()
                    && runs.len() <= 2047
                    && 2 * runs.len() as u64 <= total
                    // V5: separated by at least one missing value
                    && runs.windows(2).all(|w| w[1].0 as u32 >= w[0].0 as u32 + w[0].1 as u32 + 2)
            }
        })
    }

    pub fn is_empty(&self) -> bool {
        self.cardinality() == 0
    }

    /// The number of values (a run container's from its runs).
    pub fn cardinality(&self) -> u64 {
        self.containers.iter().map(Container::cardinality).sum()
    }

    /// The first value of the first container and the last of the last.
    pub fn first(&self) -> Option<u32> {
        self.containers.first().and_then(Container::first)
    }

    pub fn last(&self) -> Option<u32> {
        self.containers.last().and_then(Container::last)
    }

    /// The values a `bitmap_terms` query on an integer field matches, in
    /// ascending order, of a validated bitmap: a run past 65535 keeps only
    /// the values of its container (format.md §2.3).
    pub fn values(&self) -> Vec<u32> {
        let mut out = Vec::with_capacity(self.cardinality().min(1 << 24) as usize);
        for c in &self.containers {
            let k = (c.key as u32) << 16;
            out.extend(c.lows().into_iter().map(|v| k | v as u32));
        }
        out
    }

    /// The values in the order a 64-bit bucket's iteration gives them,
    /// unvalidated: as stored, a run's values spilling past its container
    /// (errors.md §6).
    fn raw_values(&self, mut each: impl FnMut(u32)) {
        for c in &self.containers {
            let k = (c.key as u32) << 16;
            match &c.body {
                Body::Array(v) => v.iter().for_each(|&x| each(k + x as u32)),
                Body::Bitmap(w) => bitmap_values(w).for_each(|x| each(k + x as u32)),
                Body::Run(r) => {
                    for &(s, l) in r {
                        for i in 0..=l as u32 {
                            each(k.wrapping_add(s as u32 + i));
                        }
                    }
                }
            }
        }
    }

    /// The canonical bitmap of a sorted set of distinct values (format.md
    /// §4.1).
    pub fn from_sorted(values: &[u32]) -> Bitmap32 {
        let mut containers = Vec::new();
        let mut i = 0;
        while i < values.len() {
            let key = (values[i] >> 16) as u16;
            let mut lows = Vec::new();
            while i < values.len() && (values[i] >> 16) as u16 == key {
                lows.push(values[i] as u16);
                i += 1;
            }
            containers.push(container_of(key, &lows, canonical_kind(&lows)));
        }
        Bitmap32 { containers }
    }

    /// ORs `other` into this bitmap as one step of the reduce's fold
    /// (format.md §4.5): a container on one side keeps its kind; on both,
    /// the union is a run when either was one and a run is no larger (a
    /// tie goes to run), else an array or a bitmap by its cardinality.
    pub fn or(&mut self, other: &Bitmap32) {
        let mut merged = Vec::with_capacity(self.containers.len() + other.containers.len());
        let mut a = std::mem::take(&mut self.containers).into_iter().peekable();
        let mut b = other.containers.iter().peekable();
        loop {
            match (a.peek(), b.peek()) {
                (Some(x), Some(y)) if x.key == y.key => {
                    let (x, y) = (a.next().expect("peeked"), b.next().expect("peeked"));
                    let mut lows = x.lows();
                    lows.extend(y.lows());
                    lows.sort_unstable();
                    lows.dedup();
                    let c = lows.len();
                    let kind = if (x.kind() == Kind::Run || y.kind() == Kind::Run) && 2 + 4 * runs_of(&lows).len() <= non_run_size(c) {
                        Kind::Run
                    } else if c <= MAX_ARRAY {
                        Kind::Array
                    } else {
                        Kind::Bitmap
                    };
                    merged.push(container_of(x.key, &lows, kind));
                }
                (Some(x), Some(y)) if x.key < y.key => merged.push(a.next().expect("peeked")),
                (Some(_), Some(_)) | (None, Some(_)) => merged.push(b.next().expect("peeked").clone()),
                (Some(_), None) => merged.push(a.next().expect("peeked")),
                (None, None) => break,
            }
        }
        self.containers = merged;
    }

    /// Run-optimizes and serializes (format.md §4.1, §4.2): a container
    /// that is a run stays one, any other takes its canonical kind.
    pub fn serialize(&self) -> Vec<u8> {
        let containers: Vec<Container> = self
            .containers
            .iter()
            .filter(|c| c.cardinality() > 0)
            .map(|c| {
                let lows = c.lows();
                let kind = if c.kind() == Kind::Run { Kind::Run } else { canonical_kind(&lows) };
                container_of(c.key, &lows, kind)
            })
            .collect();
        let mut out = Vec::new();
        write32(&containers, &mut out);
        out
    }
}

fn write32(containers: &[Container], out: &mut Vec<u8>) {
    let start = out.len();
    let n = containers.len();
    let has_run = containers.iter().any(|c| c.kind() == Kind::Run);
    if has_run {
        out.extend_from_slice(&(RUN_COOKIE | ((n as u32 - 1) << 16)).to_le_bytes());
        let mut flags = vec![0u8; n.div_ceil(8)];
        for (i, c) in containers.iter().enumerate() {
            if c.kind() == Kind::Run {
                flags[i / 8] |= 1 << (i % 8);
            }
        }
        out.extend_from_slice(&flags);
    } else {
        out.extend_from_slice(&NO_RUN_COOKIE.to_le_bytes());
        out.extend_from_slice(&(n as u32).to_le_bytes());
    }
    for c in containers {
        out.extend_from_slice(&c.key.to_le_bytes());
        out.extend_from_slice(&((c.header_card - 1) as u16).to_le_bytes());
    }
    let size = |c: &Container| match &c.body {
        Body::Array(v) => 2 * v.len(),
        Body::Bitmap(_) => BITMAP_BYTES,
        Body::Run(r) => 2 + 4 * r.len(),
    };
    if !has_run || n >= 4 {
        // offsets from the bitmap's own first byte
        let mut offset = out.len() - start + 4 * n;
        for c in containers {
            out.extend_from_slice(&(offset as u32).to_le_bytes());
            offset += size(c);
        }
    }
    for c in containers {
        match &c.body {
            Body::Array(v) => v.iter().for_each(|x| out.extend_from_slice(&x.to_le_bytes())),
            Body::Bitmap(w) => w.iter().for_each(|x| out.extend_from_slice(&x.to_le_bytes())),
            Body::Run(r) => {
                out.extend_from_slice(&(r.len() as u16).to_le_bytes());
                for &(s, l) in r {
                    out.extend_from_slice(&s.to_le_bytes());
                    out.extend_from_slice(&l.to_le_bytes());
                }
            }
        }
    }
}

/// A 64-bit Roaring bitmap: 32-bit bitmaps by the values' high halves
/// (format.md §3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bitmap64 {
    buckets: BTreeMap<u32, Bitmap32>,
}

impl Bitmap64 {
    /// Reads the portable format (errors.md §5): the bucket count is
    /// signed (none read when not positive), buckets are kept by key (a
    /// repeated key's later bucket replaces the earlier one), their 32-bit
    /// bitmaps are not validated. Returns the bitmap and the count of
    /// bytes after it.
    pub fn read_portable(bytes: &[u8]) -> Result<(Bitmap64, usize), JavaError> {
        let mut cur = Cursor { bytes, pos: 0, mode: Mode::Stream };
        let count = cur.i64()?;
        let mut buckets = BTreeMap::new();
        let mut i = 0i64;
        while i < count {
            let high = cur.u32()?;
            buckets.insert(high, Bitmap32::read_from(&mut cur)?);
            i += 1;
        }
        Ok((Bitmap64 { buckets }, bytes.len() - cur.pos))
    }

    fn non_empty(&self) -> impl DoubleEndedIterator<Item = (&u32, &Bitmap32)> {
        self.buckets.iter().filter(|(_, b)| !b.is_empty())
    }

    pub fn cardinality(&self) -> u64 {
        self.non_empty().map(|(_, b)| b.cardinality()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.cardinality() == 0
    }

    /// The first value: the lowest non-empty bucket's first container's
    /// first value; a zero-run container there fails (errors.md L8).
    pub fn first(&self) -> Result<Option<u64>, JavaError> {
        let Some((&high, b)) = self.non_empty().next() else { return Ok(None) };
        match b.containers.first() {
            Some(Container { body: Body::Run(r), .. }) if r.is_empty() => {
                Err(JavaError::new("no_such_element_exception", Some("Empty run".into())))
            }
            _ => Ok(b.first().map(|v| (high as u64) << 32 | v as u64)),
        }
    }

    /// The last value: the highest non-empty bucket's last value.
    pub fn last(&self) -> Option<u64> {
        let (&high, b) = self.non_empty().next_back()?;
        b.last().map(|v| (high as u64) << 32 | v as u64)
    }

    /// The values a `bitmap_terms` query on a long field matches, in
    /// ascending order: the buckets' values in iteration order, each kept
    /// only when above every value before it, the way a merge against the
    /// sorted index passes over the values of a malformed bucket
    /// (errors.md §6; a model of its observations, OPEN-1).
    pub fn values(&self) -> Vec<u64> {
        let mut out: Vec<u64> = Vec::new();
        for (&high, b) in self.non_empty() {
            b.raw_values(|low| {
                let v = (high as u64) << 32 | low as u64;
                if out.last().is_none_or(|&last| v > last) {
                    out.push(v);
                }
            });
        }
        out
    }

    /// The canonical bitmap of a sorted set of distinct values (format.md
    /// §4.3).
    pub fn from_sorted(values: &[u64]) -> Bitmap64 {
        let mut buckets = BTreeMap::new();
        let mut i = 0;
        while i < values.len() {
            let high = (values[i] >> 32) as u32;
            let start = i;
            while i < values.len() && (values[i] >> 32) as u32 == high {
                i += 1;
            }
            let lows: Vec<u32> = values[start..i].iter().map(|&v| v as u32).collect();
            buckets.insert(high, Bitmap32::from_sorted(&lows));
        }
        Bitmap64 { buckets }
    }

    /// ORs `other` in, bucket by bucket, as Bitmap32::or does.
    pub fn or(&mut self, other: &Bitmap64) {
        for (&high, b) in &other.buckets {
            match self.buckets.get_mut(&high) {
                Some(mine) => mine.or(b),
                None => {
                    self.buckets.insert(high, b.clone());
                }
            }
        }
    }

    /// Run-optimizes and serializes in the portable format (format.md
    /// §4.3): the non-empty buckets in ascending order.
    pub fn serialize_portable(&self) -> Vec<u8> {
        let buckets: Vec<(&u32, &Bitmap32)> = self.non_empty().collect();
        let mut out = (buckets.len() as u64).to_le_bytes().to_vec();
        for (high, b) in buckets {
            out.extend_from_slice(&high.to_le_bytes());
            out.extend_from_slice(&b.serialize());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(bytes: &[u8]) -> String {
        base64::encode(bytes)
    }

    #[test]
    fn canonical_32_bit_bytes() {
        // format.md §2.4 worked examples
        assert_eq!(b64(&Bitmap32::from_sorted(&[5, 10]).serialize()), "OjAAAAEAAAAAAAEAEAAAAAUACgA=");
        assert_eq!(b64(&Bitmap32::from_sorted(&[0, 1, 2, 3]).serialize()), "OzAAAAEAAAMAAQAAAAMA");
        let mut v = vec![5, 10, 1000];
        v.extend(131072..131172);
        assert_eq!(b64(&Bitmap32::from_sorted(&v).serialize()), "OzABAAIAAAIAAgBjAAUACgDoAwEAAABjAA==");
        assert_eq!(b64(&Bitmap32::from_sorted(&[]).serialize()), "OjAAAAAAAAA=");
        // a tie stays an array
        assert_eq!(Bitmap32::from_sorted(&[0, 1, 2]).containers[0].kind(), Kind::Array);
        let four: Vec<u32> = (0..4).flat_map(|k| (0..10).map(move |v| (k << 16) + v)).collect();
        let bytes = Bitmap32::from_sorted(&four).serialize();
        assert_eq!(&bytes[..5], &[0x3b, 0x30, 0x03, 0x00, 0x0f]);
        assert_eq!(&bytes[21..25], &[0x25, 0, 0, 0]);
    }

    #[test]
    fn canonical_64_bit_bytes() {
        let b = Bitmap64::from_sorted(&[1, 1 << 40, i64::MAX as u64]);
        assert_eq!(
            b64(&b.serialize_portable()),
            "AwAAAAAAAAAAAAAAOjAAAAEAAAAAAAAAEAAAAAEAAAEAADowAAABAAAAAAAAABAAAAAAAP///386MAAAAQAAAP//AAAQAAAA//8="
        );
        assert_eq!(b64(&Bitmap64::from_sorted(&[]).serialize_portable()), "AAAAAAAAAAA=");
    }

    #[test]
    fn reads_and_validates() {
        let b = Bitmap32::read(&base64::decode("OjAAAAIAAAAAAAAA//8AABgAAAAaAAAABQD//w==").unwrap()).unwrap();
        assert!(b.validate());
        assert_eq!(b.last(), Some(u32::MAX));
        let err = Bitmap32::read(&[0x3a, 0x30, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]).unwrap_err();
        assert_eq!(err.reason.as_deref(), Some("newPosition > limit: (16 > 12)"));
        let err = Bitmap32::read(&[0, 0, 0, 0]).unwrap_err();
        assert_eq!(err.reason.as_deref(), Some("org.roaringbitmap.InvalidRoaringFormat: I failed to find one of the right cookies. 0"));
        let err = Bitmap32::read(&[0x3a, 0x30, 0, 0, 0xff, 0xff, 0xff, 0xff]).unwrap_err();
        assert_eq!((err.error_type, err.reason.as_deref()), ("negative_array_size_exception", Some("-1")));
        // touching runs fail V5; a run tie passes V7
        let run = |runs: &[(u16, u16)]| Bitmap32 { containers: vec![Container { key: 0, header_card: 1, body: Body::Run(runs.to_vec()) }] };
        assert!(!run(&[(0, 4), (5, 4)]).validate());
        assert!(run(&[(100, 2)]).validate());
        assert!(!run(&[(1, 0), (5, 0), (9, 0)]).validate());
        assert_eq!(run(&[(65530, 9)]).values(), (65530..=65535).collect::<Vec<_>>());
    }

    #[test]
    fn reads_64_bit_malformed_buckets() {
        // the running-maximum model of errors.md §6
        let bucket = |b: &Bitmap32| {
            let mut out = Vec::new();
            write32(&b.containers, &mut out);
            out
        };
        let arr = Bitmap32 { containers: vec![Container { key: 0, header_card: 2, body: Body::Array(vec![10, 5]) }] };
        let mut bytes = 1u64.to_le_bytes().to_vec();
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&bucket(&arr));
        let (b, trailing) = Bitmap64::read_portable(&bytes).unwrap();
        assert_eq!((b.values(), trailing), (vec![10], 0));
        let (b, _) = Bitmap64::read_portable(&(-1i64).to_le_bytes()).unwrap();
        assert!(b.is_empty());
        let err = Bitmap64::read_portable(&[0; 7]).unwrap_err();
        assert_eq!(err.error_type, "e_o_f_exception");
    }

    #[test]
    fn the_reduce_fold() {
        // a run input ORed with an array: the union's kind by its size
        let mut a = Bitmap32::from_sorted(&[0, 1, 2, 3]);
        let b = Bitmap32::from_sorted(&[10, 20, 30]);
        a.or(&b);
        // c = 7, r = 4: run 18 vs array 14 -> array
        assert_eq!(a.containers[0].kind(), Kind::Array);
        let mut a = Bitmap32::from_sorted(&[0, 1, 2, 3]);
        a.or(&Bitmap32::from_sorted(&[10, 11, 20]));
        // c = 7, r = 3: a tie, with a run input -> run
        assert_eq!(a.containers[0].kind(), Kind::Run);
        assert_eq!(Bitmap32::read(&a.serialize()).unwrap().containers[0].kind(), Kind::Run);
    }
}
