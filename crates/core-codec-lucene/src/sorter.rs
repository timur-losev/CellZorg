// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/util/Sorter.java
//   lucene/core/src/java/org/apache/lucene/util/IntroSorter.java
//   lucene/core/src/java/org/apache/lucene/util/Selector.java
//   lucene/core/src/java/org/apache/lucene/util/IntroSelector.java
//   lucene/core/src/java/org/apache/lucene/util/RadixSelector.java
//   lucene/core/src/java/org/apache/lucene/util/MathUtil.java (log base 2)
//   lucene/core/src/java/org/apache/lucene/util/CollectionUtil.java (introSort, ListIntroSorter)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Lucene's in-place sort/select algorithms over an abstract "swap + compare"
// sequence. The exact sequence of swaps is a contract here: the BKD writer
// sorts/partitions buffered points with these algorithms and the resulting
// permutation decides leaf contents and leaf order on disk, including the
// order of ties that the comparators do not break. So the pivot choice,
// Bentley-McIlroy partitioning, insertion/heap sort fallbacks and the radix
// histogram/partition steps are transcribed exactly. Indices are signed
// internally because the partition loops step one slot below `from`.
//
// One deliberate deviation: IntroSelector shuffles a sub-range with an
// unseeded java.util.SplittableRandom once its depth budget is exhausted,
// which makes Lucene itself non-deterministic on such (adversarial) inputs;
// that shuffle uses a fixed-seed SplitMix64 here.

use std::cmp::Ordering;

/// Sorter.INSERTION_SORT_THRESHOLD
const INSERTION_SORT_THRESHOLD: isize = 16;
/// IntroSorter.SINGLE_MEDIAN_THRESHOLD
const SINGLE_MEDIAN_THRESHOLD: isize = 40;

/// MathUtil.log(x, 2): floor(log2(x)), 0 for x <= 0.
pub(crate) fn log2(x: i64) -> i32 {
    if x <= 0 {
        0
    } else {
        63 - x.leading_zeros() as i32
    }
}

/// The callbacks Sorter / IntroSorter / IntroSelector subclasses provide.
/// `compare_pivot(j)` compares the saved pivot (by value) with slot `j`.
pub(crate) trait PivotOps {
    fn swap(&mut self, i: usize, j: usize);
    fn set_pivot(&mut self, i: usize);
    fn compare_pivot(&mut self, j: usize) -> Ordering;
    /// IntroSorter/IntroSelector.compare: setPivot(i) then comparePivot(j)
    /// (overwrites the saved pivot, exactly like Lucene).
    fn compare(&mut self, i: usize, j: usize) -> Ordering {
        self.set_pivot(i);
        self.compare_pivot(j)
    }
}

fn sw<S: PivotOps>(s: &mut S, i: isize, j: isize) {
    s.swap(i as usize, j as usize);
}

fn cmp<S: PivotOps>(s: &mut S, i: isize, j: isize) -> Ordering {
    s.compare(i as usize, j as usize)
}

/// IntroSorter.median / IntroSelector.median
fn median<S: PivotOps>(s: &mut S, i: isize, j: isize, k: isize) -> isize {
    if cmp(s, i, j) == Ordering::Less {
        if cmp(s, j, k) != Ordering::Greater {
            return j;
        }
        return if cmp(s, i, k) == Ordering::Less { k } else { i };
    }
    if cmp(s, j, k) != Ordering::Less {
        return j;
    }
    if cmp(s, i, k) == Ordering::Less {
        i
    } else {
        k
    }
}

/// Bentley-McIlroy 3-way partitioning around the element at `pivot`, shared
/// verbatim by IntroSorter.sort and IntroSelector.select. Returns (j, i):
/// [from, j] < pivot, (j, i) == pivot, [i, to) > pivot.
fn partition3<S: PivotOps>(s: &mut S, from: isize, to: isize, pivot: isize) -> (isize, isize) {
    let last = to - 1;
    s.set_pivot(pivot as usize);
    sw(s, from, pivot);
    let mut i = from;
    let mut j = to;
    let mut p = from + 1;
    let mut q = last;
    loop {
        let left_cmp = loop {
            i += 1;
            let c = s.compare_pivot(i as usize);
            if c != Ordering::Greater {
                break c;
            }
        };
        let right_cmp = loop {
            j -= 1;
            let c = s.compare_pivot(j as usize);
            if c != Ordering::Less {
                break c;
            }
        };
        if i >= j {
            if i == j && right_cmp == Ordering::Equal {
                sw(s, i, p);
            }
            break;
        }
        sw(s, i, j);
        if right_cmp == Ordering::Equal {
            sw(s, i, p);
            p += 1;
        }
        if left_cmp == Ordering::Equal {
            sw(s, j, q);
            q -= 1;
        }
    }
    i = j + 1;
    let mut k = from;
    while k < p {
        sw(s, k, j);
        k += 1;
        j -= 1;
    }
    let mut k = last;
    while k > q {
        sw(s, k, i);
        k -= 1;
        i += 1;
    }
    (j, i)
}

/// IntroSorter.sort(from, to)
/// CollectionUtil.introSort(list, comparator): ListIntroSorter over the
/// slice (not stable beyond the insertion sort of short runs).
pub fn intro_sort_slice<T: Clone>(v: &mut [T], cmp: impl Fn(&T, &T) -> Ordering) {
    struct ListSorter<'a, T, F> {
        v: &'a mut [T],
        cmp: F,
        pivot: Option<T>,
    }
    impl<T: Clone, F: Fn(&T, &T) -> Ordering> PivotOps for ListSorter<'_, T, F> {
        fn swap(&mut self, i: usize, j: usize) {
            self.v.swap(i, j);
        }
        fn set_pivot(&mut self, i: usize) {
            self.pivot = Some(self.v[i].clone());
        }
        fn compare_pivot(&mut self, j: usize) -> Ordering {
            (self.cmp)(self.pivot.as_ref().expect("a pivot"), &self.v[j])
        }
        // ListIntroSorter.compare: the two elements, the pivot untouched
        fn compare(&mut self, i: usize, j: usize) -> Ordering {
            (self.cmp)(&self.v[i], &self.v[j])
        }
    }
    if v.len() <= 1 {
        return;
    }
    let len = v.len();
    intro_sort(&mut ListSorter { v, cmp, pivot: None }, 0, len);
}

pub(crate) fn intro_sort<S: PivotOps>(s: &mut S, from: usize, to: usize) {
    assert!(to >= from, "'to' must be >= 'from'");
    let max_depth = 2 * log2((to - from) as i64);
    intro_sort_rec(s, from as isize, to as isize, max_depth);
}

fn intro_sort_rec<S: PivotOps>(s: &mut S, mut from: isize, mut to: isize, mut max_depth: i32) {
    loop {
        let size = to - from;
        if size <= INSERTION_SORT_THRESHOLD {
            break;
        }
        max_depth -= 1;
        if max_depth < 0 {
            heap_sort(s, from, to);
            return;
        }
        let last = to - 1;
        let mid = (from + last) >> 1;
        let pivot = if size <= SINGLE_MEDIAN_THRESHOLD {
            let range = size >> 2;
            median(s, mid - range, mid, mid + range)
        } else {
            let range = size >> 3;
            let double_range = range << 1;
            let median_first = median(s, from, from + range, from + double_range);
            let median_middle = median(s, mid - range, mid, mid + range);
            let median_last = median(s, last - double_range, last - range, last);
            median(s, median_first, median_middle, median_last)
        };
        let (j, i) = partition3(s, from, to, pivot);
        // recurse on the smallest partition, loop on the other
        if j - from < last - i {
            intro_sort_rec(s, from, j + 1, max_depth);
            from = i;
        } else {
            intro_sort_rec(s, i, to, max_depth);
            to = j + 1;
        }
    }
    insertion_sort(s, from, to);
}

/// Sorter.insertionSort
fn insertion_sort<S: PivotOps>(s: &mut S, from: isize, to: isize) {
    let mut i = from + 1;
    while i < to {
        let mut current = i;
        i += 1;
        loop {
            let previous = current - 1;
            if cmp(s, previous, current) != Ordering::Greater {
                break;
            }
            sw(s, previous, current);
            if previous == from {
                break;
            }
            current = previous;
        }
    }
}

/// Sorter.heapSort
fn heap_sort<S: PivotOps>(s: &mut S, from: isize, to: isize) {
    if to - from <= 1 {
        return;
    }
    // heapify
    let mut i = heap_parent(from, to - 1);
    while i >= from {
        sift_down(s, i, from, to);
        i -= 1;
    }
    let mut end = to - 1;
    while end > from {
        sw(s, from, end);
        sift_down(s, from, from, end);
        end -= 1;
    }
}

/// Sorter.siftDown
fn sift_down<S: PivotOps>(s: &mut S, mut i: isize, from: isize, to: isize) {
    let mut left_child = heap_child(from, i);
    while left_child < to {
        let right_child = left_child + 1;
        if cmp(s, i, left_child) == Ordering::Less {
            if right_child < to && cmp(s, left_child, right_child) == Ordering::Less {
                sw(s, i, right_child);
                i = right_child;
            } else {
                sw(s, i, left_child);
                i = left_child;
            }
        } else if right_child < to && cmp(s, i, right_child) == Ordering::Less {
            sw(s, i, right_child);
            i = right_child;
        } else {
            break;
        }
        left_child = heap_child(from, i);
    }
}

fn heap_parent(from: isize, i: isize) -> isize {
    ((i - 1 - from) >> 1) + from
}

fn heap_child(from: isize, i: isize) -> isize {
    ((i - from) << 1) + 1 + from
}

/// IntroSelector.select(from, to, k)
pub(crate) fn intro_select<S: PivotOps>(s: &mut S, from: usize, to: usize, k: usize) {
    assert!(k >= from && k < to, "k must be in [from, to)");
    let max_depth = 2 * log2((to - from) as i64);
    intro_select_rec(s, from as isize, to as isize, k as isize, max_depth);
}

fn intro_select_rec<S: PivotOps>(s: &mut S, mut from: isize, mut to: isize, k: isize, mut max_depth: i32) {
    let mut size;
    loop {
        size = to - from;
        if size <= 3 {
            break;
        }
        max_depth -= 1;
        if max_depth == -1 {
            shuffle(s, from, to);
        }
        let last = to - 1;
        let mid = (from + last) >> 1;
        let pivot = if size <= SINGLE_MEDIAN_THRESHOLD {
            let range = size >> 2;
            median(s, mid - range, mid, mid + range)
        } else {
            // Tukey's ninther, biased to the lowest/highest median when k is
            // close to a boundary
            let range = size >> 3;
            let double_range = range << 1;
            let median_first = median(s, from, from + range, from + double_range);
            let median_middle = median(s, mid - range, mid, mid + range);
            let median_last = median(s, last - double_range, last - range, last);
            if k - from < range {
                min3(s, median_first, median_middle, median_last)
            } else if to - k <= range {
                max3(s, median_first, median_middle, median_last)
            } else {
                median(s, median_first, median_middle, median_last)
            }
        };
        let (j, i) = partition3(s, from, to, pivot);
        if k <= j {
            to = j + 1;
        } else if k >= i {
            from = i;
        } else {
            return;
        }
    }
    match size {
        2 => {
            if cmp(s, from, from + 1) == Ordering::Greater {
                sw(s, from, from + 1);
            }
        }
        3 => sort3(s, from),
        _ => {}
    }
}

/// IntroSelector.min
fn min3<S: PivotOps>(s: &mut S, i: isize, j: isize, k: isize) -> isize {
    if cmp(s, i, j) != Ordering::Greater {
        return if cmp(s, i, k) != Ordering::Greater { i } else { k };
    }
    if cmp(s, j, k) != Ordering::Greater {
        j
    } else {
        k
    }
}

/// IntroSelector.max
fn max3<S: PivotOps>(s: &mut S, i: isize, j: isize, k: isize) -> isize {
    if cmp(s, i, j) != Ordering::Greater {
        return if cmp(s, j, k) == Ordering::Less { k } else { j };
    }
    if cmp(s, i, k) == Ordering::Less {
        k
    } else {
        i
    }
}

/// IntroSelector.sort3
fn sort3<S: PivotOps>(s: &mut S, from: isize) {
    let mid = from + 1;
    let last = from + 2;
    if cmp(s, from, mid) != Ordering::Greater {
        if cmp(s, mid, last) == Ordering::Greater {
            sw(s, mid, last);
            if cmp(s, from, mid) == Ordering::Greater {
                sw(s, from, mid);
            }
        }
    } else if cmp(s, mid, last) != Ordering::Less {
        sw(s, from, last);
    } else {
        sw(s, from, mid);
        if cmp(s, mid, last) == Ordering::Greater {
            sw(s, mid, last);
        }
    }
}

/// IntroSelector.shuffle (Durstenfeld). Lucene draws from an unseeded
/// SplittableRandom; a fixed-seed SplitMix64 keeps this port deterministic.
fn shuffle<S: PivotOps>(s: &mut S, from: isize, to: isize) {
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };
    let mut i = to - 1;
    while i > from {
        let bound = (i - from + 1) as u64;
        let r = from + (next() % bound) as isize;
        sw(s, i, r);
        i -= 1;
    }
}

/// RadixSelector.LEVEL_THRESHOLD
const LEVEL_THRESHOLD: usize = 8;
/// RadixSelector.HISTOGRAM_SIZE
const HISTOGRAM_SIZE: usize = 257;
/// RadixSelector.LENGTH_THRESHOLD
const LENGTH_THRESHOLD: usize = 100;
/// RadixSelector's commonPrefix scratch is min(24, maxLength) long, which caps
/// how far one common-prefix skip can jump.
const COMMON_PREFIX_CAP: usize = 24;

/// The callbacks a RadixSelector subclass provides.
pub(crate) trait RadixSelect {
    /// Maximum key length in bytes (constructor argument).
    fn max_length(&self) -> usize;
    /// k-th byte of the key at slot i (0..=255), or -1 if the key is shorter.
    fn byte_at(&self, i: usize, k: usize) -> i32;
    fn swap(&mut self, i: usize, j: usize);
    /// getFallbackSelector(d).select(from, to, k)
    fn fallback_select(&mut self, from: usize, to: usize, k: usize, d: usize);
}

/// RadixSelector.select(from, to, k)
pub(crate) fn radix_select<S: RadixSelect>(s: &mut S, from: usize, to: usize, k: usize) {
    assert!(k >= from && k < to, "k must be in [from, to)");
    radix_select_rec(s, from, to, k, 0, 0);
}

fn radix_select_rec<S: RadixSelect>(s: &mut S, from: usize, to: usize, k: usize, d: usize, l: usize) {
    if to - from <= LENGTH_THRESHOLD || l >= LEVEL_THRESHOLD {
        s.fallback_select(from, to, k, d);
    } else {
        radix_select_level(s, from, to, k, d, l);
    }
}

/// RadixSelector.radixSelect
fn radix_select_level<S: RadixSelect>(s: &mut S, from: usize, to: usize, k: usize, d: usize, l: usize) {
    let mut histogram = [0usize; HISTOGRAM_SIZE];
    let common_prefix_length = common_prefix_length_and_histogram(s, from, to, d, &mut histogram);
    if common_prefix_length > 0 {
        // all entries share bytes [d, d + cpl): skip them unless there is
        // nothing left to compare or every key already ended
        if d + common_prefix_length < s.max_length() && histogram[0] < to - from {
            radix_select_level(s, from, to, k, d + common_prefix_length, l);
        }
        return;
    }
    let mut bucket_from = from;
    for (bucket, &count) in histogram.iter().enumerate() {
        let bucket_to = bucket_from + count;
        if bucket_to > k {
            radix_partition(s, from, to, bucket, bucket_from, bucket_to, d);
            if bucket != 0 && d + 1 < s.max_length() {
                // keys in bucket 0 ended: they are all equal
                radix_select_rec(s, bucket_from, bucket_to, k, d + 1, l + 1);
            }
            return;
        }
        bucket_from = bucket_to;
    }
    unreachable!("radix select: k outside every bucket");
}

fn bucket_of<S: RadixSelect>(s: &S, i: usize, k: usize) -> usize {
    (s.byte_at(i, k) + 1) as usize
}

/// RadixSelector.computeCommonPrefixLengthAndBuildHistogram (and its parts):
/// the common prefix of all keys from byte k (capped), or 0 with the
/// histogram of byte k filled in.
fn common_prefix_length_and_histogram<S: RadixSelect>(
    s: &S,
    from: usize,
    to: usize,
    k: usize,
    histogram: &mut [usize; HISTOGRAM_SIZE],
) -> usize {
    let cap = COMMON_PREFIX_CAP.min(s.max_length());
    let mut common_prefix = [0i32; COMMON_PREFIX_CAP];
    let mut common_prefix_length = cap.min(s.max_length() - k);
    for j in 0..common_prefix_length {
        let b = s.byte_at(from, k + j);
        common_prefix[j] = b;
        if b == -1 {
            common_prefix_length = j + 1;
            break;
        }
    }
    let mut i = from + 1;
    'outer: while i < to {
        for j in 0..common_prefix_length {
            let b = s.byte_at(i, k + j);
            if b != common_prefix[j] {
                common_prefix_length = j;
                if common_prefix_length == 0 {
                    // no common prefix: entries [from, i) share byte k
                    histogram[(common_prefix[0] + 1) as usize] = i - from;
                    histogram[(b + 1) as usize] = 1;
                    break 'outer;
                }
                break;
            }
        }
        i += 1;
    }
    if i < to {
        for e in i + 1..to {
            histogram[bucket_of(s, e, k)] += 1;
        }
    } else {
        histogram[(common_prefix[0] + 1) as usize] = to - from;
    }
    common_prefix_length
}

/// RadixSelector.partition: move every entry of `bucket` into
/// [bucket_from, bucket_to), smaller buckets before, larger after.
fn radix_partition<S: RadixSelect>(
    s: &mut S,
    from: usize,
    to: usize,
    bucket: usize,
    bucket_from: usize,
    bucket_to: usize,
    d: usize,
) {
    let mut left = from;
    let mut right = to - 1;
    let mut slot = bucket_from;
    loop {
        let mut left_bucket = bucket_of(s, left, d);
        let mut right_bucket = bucket_of(s, right, d);

        while left_bucket <= bucket && left < bucket_from {
            if left_bucket == bucket {
                s.swap(left, slot);
                slot += 1;
            } else {
                left += 1;
            }
            left_bucket = bucket_of(s, left, d);
        }

        while right_bucket >= bucket && right >= bucket_to {
            if right_bucket == bucket {
                s.swap(right, slot);
                slot += 1;
            } else {
                right -= 1;
            }
            right_bucket = bucket_of(s, right, d);
        }

        if left < bucket_from && right >= bucket_to {
            s.swap(left, right);
            left += 1;
            right -= 1;
        } else {
            debug_assert_eq!(left, bucket_from);
            debug_assert_eq!(right + 1, bucket_to);
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sorts/selects a Vec<(key, tag)> by key only, so ties are observable.
    struct VecOps {
        v: Vec<(u32, u32)>,
        pivot: (u32, u32),
    }

    impl PivotOps for VecOps {
        fn swap(&mut self, i: usize, j: usize) {
            self.v.swap(i, j);
        }
        fn set_pivot(&mut self, i: usize) {
            self.pivot = self.v[i];
        }
        fn compare_pivot(&mut self, j: usize) -> Ordering {
            self.pivot.0.cmp(&self.v[j].0)
        }
    }

    fn pseudo_random(n: usize, modulo: u32) -> Vec<(u32, u32)> {
        let mut x: u64 = 12345;
        (0..n)
            .map(|i| {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                (((x >> 33) as u32) % modulo, i as u32)
            })
            .collect()
    }

    #[test]
    fn intro_sort_sorts() {
        for n in [0usize, 1, 2, 3, 16, 17, 40, 41, 100, 1000, 5000] {
            for modulo in [1u32, 3, 50, 1_000_000] {
                let mut ops = VecOps { v: pseudo_random(n, modulo), pivot: (0, 0) };
                let mut expected: Vec<u32> = ops.v.iter().map(|p| p.0).collect();
                expected.sort();
                intro_sort(&mut ops, 0, n);
                let got: Vec<u32> = ops.v.iter().map(|p| p.0).collect();
                assert_eq!(got, expected, "n={n} modulo={modulo}");
                let mut tags: Vec<u32> = ops.v.iter().map(|p| p.1).collect();
                tags.sort();
                assert_eq!(tags, (0..n as u32).collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn heap_sort_sorts() {
        let mut ops = VecOps { v: pseudo_random(300, 40), pivot: (0, 0) };
        let mut expected: Vec<u32> = ops.v.iter().map(|p| p.0).collect();
        expected.sort();
        heap_sort(&mut ops, 0, 300);
        assert_eq!(ops.v.iter().map(|p| p.0).collect::<Vec<_>>(), expected);
    }

    #[test]
    fn intro_select_partitions() {
        for n in [1usize, 2, 3, 4, 10, 41, 200, 3000] {
            for modulo in [2u32, 7, 1_000_000] {
                for k in [0, n / 3, n / 2, n - 1] {
                    let mut ops = VecOps { v: pseudo_random(n, modulo), pivot: (0, 0) };
                    let mut sorted: Vec<u32> = ops.v.iter().map(|p| p.0).collect();
                    sorted.sort();
                    intro_select(&mut ops, 0, n, k);
                    assert_eq!(ops.v[k].0, sorted[k]);
                    assert!(ops.v[..k].iter().all(|p| p.0 <= sorted[k]));
                    assert!(ops.v[k + 1..].iter().all(|p| p.0 >= sorted[k]));
                }
            }
        }
    }

    /// Radix-selects 3-byte big-endian keys; fallback = intro select on keys.
    struct RadixOps {
        v: Vec<(u32, u32)>,
        pivot: (u32, u32),
    }

    impl PivotOps for RadixOps {
        fn swap(&mut self, i: usize, j: usize) {
            self.v.swap(i, j);
        }
        fn set_pivot(&mut self, i: usize) {
            self.pivot = self.v[i];
        }
        fn compare_pivot(&mut self, j: usize) -> Ordering {
            self.pivot.0.cmp(&self.v[j].0)
        }
    }

    impl RadixSelect for RadixOps {
        fn max_length(&self) -> usize {
            3
        }
        fn byte_at(&self, i: usize, k: usize) -> i32 {
            ((self.v[i].0 >> (8 * (2 - k))) & 0xFF) as i32
        }
        fn swap(&mut self, i: usize, j: usize) {
            self.v.swap(i, j);
        }
        fn fallback_select(&mut self, from: usize, to: usize, k: usize, _d: usize) {
            intro_select(self, from, to, k);
        }
    }

    #[test]
    fn radix_select_partitions() {
        for n in [1usize, 50, 101, 500, 4000] {
            for modulo in [1u32, 300, 70_000, 16_000_000] {
                for k in [0, n / 2, n - 1] {
                    let mut ops = RadixOps { v: pseudo_random(n, modulo), pivot: (0, 0) };
                    let mut sorted: Vec<u32> = ops.v.iter().map(|p| p.0).collect();
                    sorted.sort();
                    radix_select(&mut ops, 0, n, k);
                    assert_eq!(ops.v[k].0, sorted[k], "n={n} modulo={modulo} k={k}");
                    assert!(ops.v[..k].iter().all(|p| p.0 <= sorted[k]));
                    assert!(ops.v[k + 1..].iter().all(|p| p.0 >= sorted[k]));
                }
            }
        }
    }
}
