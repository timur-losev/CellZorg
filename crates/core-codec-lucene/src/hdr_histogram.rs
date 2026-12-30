// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: org.hdrhistogram:HdrHistogram:2.1.9 (the version Elasticsearch 9.6.0 bundles:
//   server/build.gradle), HdrHistogram-2.1.9-sources.jar:
//   org/HdrHistogram/{DoubleHistogram,AbstractHistogram,Histogram,ZigZagEncoding}.java
// Origin license: CC0-1.0 (the files' own headers: "Written by Gil Tene of Azul Systems, and released to
//   the public domain, as explained at http://creativecommons.org/publicdomain/zero/1.0/";
//   recorded in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// HdrHistogram's DoubleHistogram as Elasticsearch's hdr percentiles and
// percentile_ranks aggregations use it: an auto-ranging histogram of
// doubles over an integer histogram of long counts (Histogram), recorded
// one value at a time, added one histogram to another, and read by
// percentile and by the percentile at or below a value. The coordinated
// omission corrections, the iterators and the statistics Elasticsearch
// does not read are not ported, nor the decoding of encodings older than
// V2; the V2 encodings are, for the hdr results a data node sends
// (AbstractHistogram.encodeIntoByteBuffer, fillBufferFromCountsArray,
// ZigZagEncoding.putLong) and those a coordinator reads
// (DoubleHistogram.decodeFromCompressedByteBuffer,
// constructHistogramFromBuffer). The integer histogram also serves the
// cross-cluster search telemetry (LongMetric): auto-resizing, read by its
// maximum, mean and percentiles, sent and read in the compressed V2
// encoding (encodeIntoCompressedByteBuffer, decodeFromCompressedByteBuffer,
// decodeFromByteBuffer, establishInternalTackingValues,
// ZigZagEncoding.getLong) and added one to another (AbstractHistogram.add).
//
// Contract kept: the bucket layout, the auto-range shifts and resizes (with
// 2.1.9's double scaling of the covered range when a left shift moves
// recorded values), the exceptions' messages and the arithmetic of every
// value read back, Java's integer wrapping and (long) casts included.
// JVM artifacts not ported: the atomic field updaters and volatile fields
// (one owner mutates a histogram here), the reflective construction of the
// counts histogram class (only Histogram is used), the cached iterators and
// the intermediate encoding buffers.

use crate::explain::java_double;

/// The exceptions a histogram throws: their Java class and message.
#[derive(Clone, Debug, PartialEq)]
pub enum HdrError {
    /// java.lang.ArrayIndexOutOfBoundsException
    IndexOutOfBounds(String),
    /// java.lang.IllegalArgumentException
    IllegalArgument(String),
    /// java.lang.IllegalStateException
    IllegalState(String),
}

impl HdrError {
    pub fn class_name(&self) -> &'static str {
        match self {
            HdrError::IndexOutOfBounds(_) => "java.lang.ArrayIndexOutOfBoundsException",
            HdrError::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            HdrError::IllegalState(_) => "java.lang.IllegalStateException",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            HdrError::IndexOutOfBounds(m) | HdrError::IllegalArgument(m) | HdrError::IllegalState(m) => m,
        }
    }
}

/// Throwable.toString: the class name, then the message.
impl std::fmt::Display for HdrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.class_name(), self.message())
    }
}

fn aioobe(message: impl Into<String>) -> HdrError {
    HdrError::IndexOutOfBounds(message.into())
}

/// Math.ulp(double)
fn ulp(d: f64) -> f64 {
    if d.is_nan() {
        return f64::NAN;
    }
    if d.is_infinite() {
        return f64::INFINITY;
    }
    let exponent = ((d.to_bits() >> 52) & 0x7ff) as i32;
    if exponent == 0 {
        // subnormal or zero: Double.MIN_VALUE
        return f64::from_bits(1);
    }
    // 2^(exponent - 1023 - 52), itself subnormal for the smallest exponents
    let e = exponent - 1023 - 52;
    if e >= -1022 {
        f64::from_bits(((e + 1023) as u64) << 52)
    } else {
        f64::from_bits(1u64 << (e + 1074))
    }
}

/// Long.numberOfLeadingZeros
fn nlz(v: i64) -> i32 {
    (v as u64).leading_zeros() as i32
}

/// The integer histogram with long counts: AbstractHistogram and Histogram.
#[derive(Clone, Debug)]
pub struct Histogram {
    auto_resize: bool,
    highest_trackable_value: i64,
    lowest_discernible_value: i64,
    number_of_significant_value_digits: i32,
    bucket_count: i32,
    sub_bucket_count: i32,
    counts_array_length: i32,
    start_time_stamp_msec: i64,
    end_time_stamp_msec: i64,
    leading_zero_count_base: i32,
    sub_bucket_half_count_magnitude: i32,
    unit_magnitude: i32,
    sub_bucket_half_count: i32,
    sub_bucket_mask: i64,
    unit_magnitude_mask: i64,
    max_value: i64,
    min_non_zero_value: i64,
    total_count: i64,
    counts: Vec<i64>,
    normalizing_index_offset: i32,
}

impl Histogram {
    /// Histogram(lowestDiscernibleValue, highestTrackableValue, numberOfSignificantValueDigits)
    pub fn new(lowest_discernible_value: i64, highest_trackable_value: i64, number_of_significant_value_digits: i32) -> Result<Histogram, HdrError> {
        if lowest_discernible_value < 1 {
            return Err(HdrError::IllegalArgument("lowestDiscernibleValue must be >= 1".into()));
        }
        if highest_trackable_value < 2i64.wrapping_mul(lowest_discernible_value) {
            return Err(HdrError::IllegalArgument("highestTrackableValue must be >= 2 * lowestDiscernibleValue".into()));
        }
        if !(0..=5).contains(&number_of_significant_value_digits) {
            return Err(HdrError::IllegalArgument("numberOfSignificantValueDigits must be between 0 and 5".into()));
        }
        let mut h = Histogram {
            auto_resize: false,
            highest_trackable_value,
            lowest_discernible_value,
            number_of_significant_value_digits,
            bucket_count: 0,
            sub_bucket_count: 0,
            counts_array_length: 0,
            start_time_stamp_msec: i64::MAX,
            end_time_stamp_msec: 0,
            leading_zero_count_base: 0,
            sub_bucket_half_count_magnitude: 0,
            unit_magnitude: 0,
            sub_bucket_half_count: 0,
            sub_bucket_mask: 0,
            unit_magnitude_mask: 0,
            max_value: 0,
            min_non_zero_value: i64::MAX,
            total_count: 0,
            counts: Vec::new(),
            normalizing_index_offset: 0,
        };
        // init
        let largest_value_with_single_unit_resolution = 2 * 10f64.powi(number_of_significant_value_digits) as i64;
        h.unit_magnitude = ((lowest_discernible_value as f64).ln() / 2f64.ln()).floor() as i32;
        h.unit_magnitude_mask = (1i32.wrapping_shl(h.unit_magnitude as u32) - 1) as i64;
        let sub_bucket_count_magnitude = ((largest_value_with_single_unit_resolution as f64).ln() / 2f64.ln()).ceil() as i32;
        h.sub_bucket_half_count_magnitude = (if sub_bucket_count_magnitude > 1 { sub_bucket_count_magnitude } else { 1 }) - 1;
        h.sub_bucket_count = 2f64.powi(h.sub_bucket_half_count_magnitude + 1) as i32;
        h.sub_bucket_half_count = h.sub_bucket_count / 2;
        h.sub_bucket_mask = ((h.sub_bucket_count as i64) - 1).wrapping_shl(h.unit_magnitude as u32);
        h.establish_size(highest_trackable_value)?;
        h.leading_zero_count_base = 64 - h.unit_magnitude - h.sub_bucket_half_count_magnitude - 1;
        h.counts = vec![0; h.counts_array_length as usize];
        Ok(h)
    }

    /// Histogram(numberOfSignificantValueDigits), and ConcurrentHistogram's
    /// constructor of the same form: a histogram from 1 to 2 that resizes
    /// itself to whatever value it records.
    pub fn auto_resizing(number_of_significant_value_digits: i32) -> Result<Histogram, HdrError> {
        let mut h = Histogram::new(1, 2, number_of_significant_value_digits)?;
        h.auto_resize = true;
        Ok(h)
    }

    /// Histogram(AbstractHistogram source): the same shape, no counts.
    pub fn with_shape_of(source: &Histogram) -> Result<Histogram, HdrError> {
        let mut h = Histogram::new(source.lowest_discernible_value, source.highest_trackable_value, source.number_of_significant_value_digits)?;
        h.start_time_stamp_msec = source.start_time_stamp_msec;
        h.end_time_stamp_msec = source.end_time_stamp_msec;
        h.auto_resize = source.auto_resize;
        Ok(h)
    }

    fn establish_size(&mut self, new_highest_trackable_value: i64) -> Result<(), HdrError> {
        self.counts_array_length = self.determine_array_length_needed(new_highest_trackable_value)?;
        self.bucket_count = self.buckets_needed_to_cover_value(new_highest_trackable_value);
        self.highest_trackable_value = new_highest_trackable_value;
        Ok(())
    }

    fn determine_array_length_needed(&self, highest_trackable_value: i64) -> Result<i32, HdrError> {
        if highest_trackable_value < 2i64.wrapping_mul(self.lowest_discernible_value) {
            return Err(HdrError::IllegalArgument(format!(
                "highestTrackableValue ({highest_trackable_value}) cannot be < (2 * lowestDiscernibleValue)"
            )));
        }
        Ok(self.length_for_number_of_buckets(self.buckets_needed_to_cover_value(highest_trackable_value)))
    }

    pub fn total_count(&self) -> i64 {
        self.total_count
    }

    pub fn number_of_significant_value_digits(&self) -> i32 {
        self.number_of_significant_value_digits
    }

    pub fn highest_trackable_value(&self) -> i64 {
        self.highest_trackable_value
    }

    // -- the counts array (Histogram) --

    /// AbstractHistogram.normalizeIndex, then the array access's own bound
    fn slot(&self, index: i32) -> Result<usize, HdrError> {
        let normalized = normalize_index(index, self.normalizing_index_offset, self.counts_array_length)?;
        if normalized < 0 || normalized as usize >= self.counts.len() {
            return Err(aioobe(format!("Index {normalized} out of bounds for length {}", self.counts.len())));
        }
        Ok(normalized as usize)
    }

    fn count_at_index(&self, index: i32) -> Result<i64, HdrError> {
        Ok(self.counts[self.slot(index)?])
    }

    fn add_to_count_at_index(&mut self, index: i32, value: i64) -> Result<(), HdrError> {
        let s = self.slot(index)?;
        self.counts[s] = self.counts[s].wrapping_add(value);
        Ok(())
    }

    fn set_count_at_index(&mut self, index: i32, value: i64) -> Result<(), HdrError> {
        let s = self.slot(index)?;
        self.counts[s] = value;
        Ok(())
    }

    fn count_at_normalized_index(&self, index: i32) -> Result<i64, HdrError> {
        self.counts
            .get(index as usize)
            .copied()
            .ok_or_else(|| aioobe(format!("Index {index} out of bounds for length {}", self.counts.len())))
    }

    fn set_count_at_normalized_index(&mut self, index: i32, value: i64) -> Result<(), HdrError> {
        let len = self.counts.len();
        let slot = self.counts.get_mut(index as usize).ok_or_else(|| aioobe(format!("Index {index} out of bounds for length {len}")))?;
        *slot = value;
        Ok(())
    }

    /// Histogram.resize: the counts array grown, its wrapped part moved to
    /// the new end
    fn resize(&mut self, new_highest_trackable_value: i64) -> Result<(), HdrError> {
        let old_normalized_zero_index = normalize_index(0, self.normalizing_index_offset, self.counts_array_length)?;
        self.establish_size(new_highest_trackable_value)?;
        let counts_delta = self.counts_array_length - self.counts.len() as i32;
        self.counts.resize(self.counts_array_length as usize, 0);
        if old_normalized_zero_index != 0 {
            let new_normalized_zero_index = old_normalized_zero_index + counts_delta;
            let length_to_copy = (self.counts_array_length - counts_delta) - old_normalized_zero_index;
            let (from, to, len) = (old_normalized_zero_index as usize, new_normalized_zero_index as usize, length_to_copy as usize);
            self.counts.copy_within(from..from + len, to);
            self.counts[from..to].fill(0);
        }
        Ok(())
    }

    // -- recording --

    fn updated_max_value(&mut self, value: i64) {
        let internal_value = value | self.unit_magnitude_mask;
        if internal_value > self.max_value {
            self.max_value = internal_value;
        }
    }

    fn update_min_non_zero_value(&mut self, value: i64) {
        if value <= self.unit_magnitude_mask {
            return;
        }
        let internal_value = value & !self.unit_magnitude_mask;
        if internal_value < self.min_non_zero_value {
            self.min_non_zero_value = internal_value;
        }
    }

    fn update_min_and_max(&mut self, value: i64) {
        if value > self.max_value {
            self.updated_max_value(value);
        }
        if value < self.min_non_zero_value && value != 0 {
            self.update_min_non_zero_value(value);
        }
    }

    pub fn record_value(&mut self, value: i64) -> Result<(), HdrError> {
        self.record_count_at_value(1, value)
    }

    /// recordCountAtValue (and recordSingleValue, the same with a count of
    /// one): a value beyond the counts array resizes it when auto-resizing
    pub fn record_value_with_count(&mut self, value: i64, count: i64) -> Result<(), HdrError> {
        self.record_count_at_value(count, value)
    }

    fn record_count_at_value(&mut self, count: i64, value: i64) -> Result<(), HdrError> {
        let counts_index = self.counts_array_index(value)?;
        if let Err(ex) = self.add_to_count_at_index(counts_index, count) {
            self.handle_record_exception(count, value, &ex)?;
        }
        self.update_min_and_max(value);
        self.total_count = self.total_count.wrapping_add(count);
        Ok(())
    }

    fn handle_record_exception(&mut self, count: i64, value: i64, ex: &HdrError) -> Result<(), HdrError> {
        if !self.auto_resize {
            return Err(aioobe(format!("value outside of histogram covered range. Caused by: {ex}")));
        }
        self.resize(value)?;
        let counts_index = self.counts_array_index(value)?;
        self.add_to_count_at_index(counts_index, count)?;
        self.highest_trackable_value = self.highest_equivalent_value(self.value_from_index(self.counts_array_length - 1));
        Ok(())
    }

    // -- shifting --

    pub fn shift_values_left(&mut self, number_of_binary_orders_of_magnitude: i32) -> Result<(), HdrError> {
        if number_of_binary_orders_of_magnitude < 0 {
            return Err(HdrError::IllegalArgument("Cannot shift by a negative number of magnitudes".into()));
        }
        if number_of_binary_orders_of_magnitude == 0 {
            return Ok(());
        }
        if self.total_count == self.count_at_index(0)? {
            return Ok(());
        }
        let shift_amount = number_of_binary_orders_of_magnitude.wrapping_shl(self.sub_bucket_half_count_magnitude as u32);
        let max_value_index = self.counts_array_index(self.max_value())?;
        if max_value_index >= self.counts_array_length.wrapping_sub(shift_amount) {
            return Err(aioobe("Operation would overflow, would discard recorded value counts"));
        }
        let max_value_before_shift = std::mem::replace(&mut self.max_value, 0);
        let min_non_zero_value_before_shift = std::mem::replace(&mut self.min_non_zero_value, i64::MAX);
        let lowest_half_bucket_populated = min_non_zero_value_before_shift < self.sub_bucket_half_count as i64;
        self.non_concurrent_normalizing_index_shift(shift_amount, lowest_half_bucket_populated)?;
        let n = number_of_binary_orders_of_magnitude as u32;
        self.update_min_and_max(max_value_before_shift.wrapping_shl(n));
        if min_non_zero_value_before_shift < i64::MAX {
            self.update_min_and_max(min_non_zero_value_before_shift.wrapping_shl(n));
        }
        Ok(())
    }

    fn non_concurrent_normalizing_index_shift(&mut self, shift_amount: i32, lowest_half_bucket_populated: bool) -> Result<(), HdrError> {
        let zero_value_count = self.count_at_index(0)?;
        self.set_count_at_index(0, 0)?;
        self.normalizing_index_offset = self.normalizing_index_offset.wrapping_add(shift_amount);
        if lowest_half_bucket_populated {
            self.shift_lowest_half_bucket_contents_left(shift_amount)?;
        }
        self.set_count_at_index(0, zero_value_count)
    }

    fn shift_lowest_half_bucket_contents_left(&mut self, shift_amount: i32) -> Result<(), HdrError> {
        let number_of_binary_orders_of_magnitude = shift_amount >> self.sub_bucket_half_count_magnitude;
        for from_index in 1..self.sub_bucket_half_count {
            let to_value = self.value_from_index(from_index).wrapping_shl(number_of_binary_orders_of_magnitude as u32);
            let to_index = self.counts_array_index(to_value)?;
            let count_at_from_index = self.count_at_normalized_index(from_index)?;
            self.set_count_at_index(to_index, count_at_from_index)?;
            self.set_count_at_normalized_index(from_index, 0)?;
        }
        Ok(())
    }

    pub fn shift_values_right(&mut self, number_of_binary_orders_of_magnitude: i32) -> Result<(), HdrError> {
        if number_of_binary_orders_of_magnitude < 0 {
            return Err(HdrError::IllegalArgument("Cannot shift by a negative number of magnitudes".into()));
        }
        if number_of_binary_orders_of_magnitude == 0 {
            return Ok(());
        }
        if self.total_count == self.count_at_index(0)? {
            return Ok(());
        }
        let shift_amount = self.sub_bucket_half_count.wrapping_mul(number_of_binary_orders_of_magnitude);
        let min_non_zero_value_index = self.counts_array_index(self.min_non_zero_value())?;
        if min_non_zero_value_index < shift_amount.wrapping_add(self.sub_bucket_half_count) {
            return Err(aioobe("Operation would underflow and lose precision of already recorded value counts"));
        }
        let max_value_before_shift = std::mem::replace(&mut self.max_value, 0);
        let min_non_zero_value_before_shift = std::mem::replace(&mut self.min_non_zero_value, i64::MAX);
        self.non_concurrent_normalizing_index_shift(shift_amount.wrapping_neg(), false)?;
        let n = number_of_binary_orders_of_magnitude as u32;
        self.update_min_and_max(max_value_before_shift.wrapping_shr(n));
        if min_non_zero_value_before_shift < i64::MAX {
            self.update_min_and_max(min_non_zero_value_before_shift.wrapping_shr(n));
        }
        Ok(())
    }

    // -- values --

    pub fn size_of_equivalent_value_range(&self, value: i64) -> i64 {
        let bucket_index = self.bucket_index(value);
        let sub_bucket_index = self.sub_bucket_index(value, bucket_index);
        let shift = self.unit_magnitude + if sub_bucket_index >= self.sub_bucket_count { bucket_index + 1 } else { bucket_index };
        1i64.wrapping_shl(shift as u32)
    }

    pub fn lowest_equivalent_value(&self, value: i64) -> i64 {
        let bucket_index = self.bucket_index(value);
        let sub_bucket_index = self.sub_bucket_index(value, bucket_index);
        self.value_from_bucket(bucket_index, sub_bucket_index)
    }

    pub fn highest_equivalent_value(&self, value: i64) -> i64 {
        self.next_non_equivalent_value(value).wrapping_sub(1)
    }

    pub fn next_non_equivalent_value(&self, value: i64) -> i64 {
        self.lowest_equivalent_value(value).wrapping_add(self.size_of_equivalent_value_range(value))
    }

    pub fn max_value(&self) -> i64 {
        if self.max_value == 0 {
            0
        } else {
            self.highest_equivalent_value(self.max_value)
        }
    }

    /// medianEquivalentValue
    pub fn median_equivalent_value(&self, value: i64) -> i64 {
        self.lowest_equivalent_value(value).wrapping_add(self.size_of_equivalent_value_range(value) >> 1)
    }

    /// getMean: each recorded value's median equivalent value, weighted by
    /// its count, summed in index order (the recorded values iterator)
    pub fn mean(&self) -> Result<f64, HdrError> {
        if self.total_count == 0 {
            return Ok(0.0);
        }
        let mut total_value = 0f64;
        let mut seen = 0i64;
        for i in 0..self.counts_array_length {
            if seen >= self.total_count {
                break;
            }
            let count = self.count_at_index(i)?;
            if count != 0 {
                seen = seen.wrapping_add(count);
                // the value iterated to: the highest equivalent value of the index
                let value = self.highest_equivalent_value(self.value_from_index(i));
                total_value += self.median_equivalent_value(value).wrapping_mul(count) as f64;
            }
        }
        Ok(total_value / self.total_count as f64)
    }

    pub fn min_non_zero_value(&self) -> i64 {
        if self.min_non_zero_value == i64::MAX {
            i64::MAX
        } else {
            self.lowest_equivalent_value(self.min_non_zero_value)
        }
    }

    pub fn value_at_percentile(&self, percentile: f64) -> Result<i64, HdrError> {
        // Math.min: NaN stays NaN
        let requested_percentile = if percentile.is_nan() { f64::NAN } else { percentile.min(100.0) };
        let mut count_at_percentile = ((requested_percentile / 100.0) * self.total_count as f64 + 0.5) as i64;
        count_at_percentile = count_at_percentile.max(1);
        let mut total_to_current_index = 0i64;
        for i in 0..self.counts_array_length {
            total_to_current_index = total_to_current_index.wrapping_add(self.count_at_index(i)?);
            if total_to_current_index >= count_at_percentile {
                let value_at_index = self.value_from_index(i);
                return Ok(if percentile == 0.0 {
                    self.lowest_equivalent_value(value_at_index)
                } else {
                    self.highest_equivalent_value(value_at_index)
                });
            }
        }
        Ok(0)
    }

    pub fn percentile_at_or_below_value(&self, value: i64) -> Result<f64, HdrError> {
        if self.total_count == 0 {
            return Ok(100.0);
        }
        let target_index = self.counts_array_index(value)?.min(self.counts_array_length - 1);
        let mut total_to_current_index = 0i64;
        for i in 0..=target_index {
            total_to_current_index = total_to_current_index.wrapping_add(self.count_at_index(i)?);
        }
        Ok((100.0 * total_to_current_index as f64) / self.total_count as f64)
    }

    // -- the index arithmetic --

    fn buckets_needed_to_cover_value(&self, value: i64) -> i32 {
        let mut smallest_untrackable_value = (self.sub_bucket_count as i64).wrapping_shl(self.unit_magnitude as u32);
        let mut buckets_needed = 1;
        while smallest_untrackable_value <= value {
            if smallest_untrackable_value > i64::MAX / 2 {
                return buckets_needed + 1;
            }
            smallest_untrackable_value <<= 1;
            buckets_needed += 1;
        }
        buckets_needed
    }

    fn length_for_number_of_buckets(&self, number_of_buckets: i32) -> i32 {
        (number_of_buckets + 1).wrapping_mul(self.sub_bucket_count / 2)
    }

    fn counts_array_index(&self, value: i64) -> Result<i32, HdrError> {
        if value < 0 {
            return Err(aioobe("Histogram recorded value cannot be negative."));
        }
        let bucket_index = self.bucket_index(value);
        let sub_bucket_index = self.sub_bucket_index(value, bucket_index);
        let bucket_base_index = (bucket_index + 1).wrapping_shl(self.sub_bucket_half_count_magnitude as u32);
        let offset_in_bucket = sub_bucket_index.wrapping_sub(self.sub_bucket_half_count);
        Ok(bucket_base_index.wrapping_add(offset_in_bucket))
    }

    fn bucket_index(&self, value: i64) -> i32 {
        self.leading_zero_count_base - nlz(value | self.sub_bucket_mask)
    }

    fn sub_bucket_index(&self, value: i64, bucket_index: i32) -> i32 {
        // >>> with Java's shift distance mask, then (int)
        (value as u64).wrapping_shr((bucket_index + self.unit_magnitude) as u32) as i32
    }

    fn value_from_bucket(&self, bucket_index: i32, sub_bucket_index: i32) -> i64 {
        (sub_bucket_index as i64).wrapping_shl((bucket_index + self.unit_magnitude) as u32)
    }

    fn value_from_index(&self, index: i32) -> i64 {
        let mut bucket_index = (index >> self.sub_bucket_half_count_magnitude) - 1;
        let mut sub_bucket_index = (index & (self.sub_bucket_half_count - 1)) + self.sub_bucket_half_count;
        if bucket_index < 0 {
            sub_bucket_index -= self.sub_bucket_half_count;
            bucket_index = 0;
        }
        self.value_from_bucket(bucket_index, sub_bucket_index)
    }

    /// AbstractHistogram.numberOfSubbuckets
    fn number_of_subbuckets(number_of_significant_value_digits: i32) -> i64 {
        let largest_value_with_single_unit_resolution = 2 * 10f64.powi(number_of_significant_value_digits) as i64;
        let sub_bucket_count_magnitude = ((largest_value_with_single_unit_resolution as f64).ln() / 2f64.ln()).ceil() as i32;
        2f64.powi(sub_bucket_count_magnitude) as i32 as i64
    }
}

/// AbstractHistogram's V2 encoding cookies, with the TLZE bit of the word
/// size byte (getEncodingCookie, getCompressedEncodingCookie)
const ENCODING_COOKIE: i32 = 0x1c84_9303 | 0x10;
const COMPRESSED_ENCODING_COOKIE: i32 = 0x1c84_9304 | 0x10;
/// DoubleHistogram.DHIST_encodingCookie and DHIST_compressedEncodingCookie
const DHIST_ENCODING_COOKIE: i32 = 0x0c72_124e;
const DHIST_COMPRESSED_ENCODING_COOKIE: i32 = 0x0c72_124f;

/// ZigZagEncoding.putLong: ZigZag, then LEB128 of at most 9 bytes (the
/// ninth holds the 8 bits left)
fn put_zigzag_long(out: &mut Vec<u8>, value: i64) {
    let mut v = ((value << 1) ^ (value >> 63)) as u64;
    for _ in 0..8 {
        if v >> 7 == 0 {
            out.push(v as u8);
            return;
        }
        out.push(((v & 0x7f) | 0x80) as u8);
        v >>= 7;
    }
    out.push(v as u8);
}

impl Histogram {
    /// AbstractHistogram.encodeIntoByteBuffer: the header (cookie, payload
    /// length, normalizing index offset, digits, lowest discernible and
    /// highest trackable values, the conversion ratio the double histogram
    /// set) and fillBufferFromCountsArray's payload: the counts up to the
    /// maximum value's index, each as a ZigZag LEB128 long, a run of zero
    /// counts as its negated length
    fn encode_into_byte_buffer(&self, integer_to_double_value_conversion_ratio: f64) -> Result<Vec<u8>, HdrError> {
        let mut b = Vec::new();
        b.extend_from_slice(&ENCODING_COOKIE.to_be_bytes());
        b.extend_from_slice(&0i32.to_be_bytes());
        b.extend_from_slice(&self.normalizing_index_offset.to_be_bytes());
        b.extend_from_slice(&self.number_of_significant_value_digits.to_be_bytes());
        b.extend_from_slice(&self.lowest_discernible_value.to_be_bytes());
        b.extend_from_slice(&self.highest_trackable_value.to_be_bytes());
        b.extend_from_slice(&integer_to_double_value_conversion_ratio.to_be_bytes());
        let payload_start = b.len();
        let counts_limit = self.counts_array_index(self.max_value)? + 1;
        let mut src = 0;
        while src < counts_limit {
            let count = self.count_at_index(src)?;
            src += 1;
            if count < 0 {
                return Err(HdrError::IllegalArgument(format!(
                    "Cannot encode histogram containing negative counts ({count}) at index {src}"
                )));
            }
            let mut zeros = 0i64;
            if count == 0 {
                zeros = 1;
                while src < counts_limit && self.count_at_index(src)? == 0 {
                    zeros += 1;
                    src += 1;
                }
            }
            put_zigzag_long(&mut b, if zeros > 1 { -zeros } else { count });
        }
        let payload_length = (b.len() - payload_start) as i32;
        b[4..8].copy_from_slice(&payload_length.to_be_bytes());
        Ok(b)
    }
}

/// ZigZagEncoding.getLong: LEB128 of at most 9 bytes (the ninth holding
/// the 8 bits left), then ZigZag
fn get_zigzag_long(input: &[u8], at: &mut usize) -> Result<i64, HdrError> {
    let mut value: u64 = 0;
    for i in 0..9 {
        let v = *input.get(*at).ok_or_else(|| HdrError::IllegalArgument("buffer underflow".into()))?;
        *at += 1;
        if i == 8 {
            value |= u64::from(v) << 56;
            break;
        }
        value |= u64::from(v & 0x7f) << (7 * i);
        if v & 0x80 == 0 {
            break;
        }
    }
    Ok(((value >> 1) as i64) ^ -((value & 1) as i64))
}

/// AbstractHistogram.getCookieBase
fn cookie_base(cookie: i32) -> i32 {
    cookie & !0xf0
}

/// AbstractHistogram.V2EncodingCookieBase, V2CompressedEncodingCookieBase
const V2_ENCODING_COOKIE_BASE: i32 = 0x1c84_9303;
const V2_COMPRESSED_ENCODING_COOKIE_BASE: i32 = 0x1c84_9304;
/// AbstractHistogram.ENCODING_HEADER_SIZE
const ENCODING_HEADER_SIZE: usize = 40;

impl Histogram {
    /// Histogram.encodeIntoCompressedByteBuffer: the compressed cookie, the
    /// compressed length, then the encoding (its conversion ratio 1) through
    /// `deflate` (java.util.zip.Deflater at its default level, a zlib
    /// stream)
    pub fn encode_into_compressed_byte_buffer(&self, deflate: impl FnOnce(&[u8]) -> Vec<u8>) -> Result<Vec<u8>, HdrError> {
        let compressed = deflate(&self.encode_into_byte_buffer(1.0)?);
        let mut b = Vec::with_capacity(compressed.len() + 8);
        b.extend_from_slice(&COMPRESSED_ENCODING_COOKIE.to_be_bytes());
        b.extend_from_slice(&(compressed.len() as i32).to_be_bytes());
        b.extend(compressed);
        Ok(b)
    }

    /// Histogram.decodeFromCompressedByteBuffer: the compressed contents
    /// inflated by `inflate` (a zlib stream), then decodeFromByteBuffer:
    /// the header, a histogram of its shape (its highest trackable value at
    /// least `min_bar_for_highest_trackable_value`), the counts filled from
    /// the payload and the internal tracking values established. The
    /// encoding HdrHistogram 2.1.9 writes (V2) is read; the older V0 and V1
    /// encodings, which no Elasticsearch 9.6.0 node writes, are refused.
    /// The conversion ratio of the header is not kept: an integer
    /// histogram encodes 1.
    pub fn decode_from_compressed_byte_buffer(
        buffer: &[u8],
        min_bar_for_highest_trackable_value: i64,
        inflate: impl FnOnce(&[u8]) -> Result<Vec<u8>, String>,
    ) -> Result<Histogram, HdrError> {
        Histogram::decode_with_ratio(buffer, min_bar_for_highest_trackable_value, inflate).map(|(h, _)| h)
    }

    /// decodeFromCompressedByteBuffer with the header's
    /// integerToDoubleValueConversionRatio, which a DoubleHistogram's
    /// counts histogram carries
    fn decode_with_ratio(
        buffer: &[u8],
        min_bar_for_highest_trackable_value: i64,
        inflate: impl FnOnce(&[u8]) -> Result<Vec<u8>, String>,
    ) -> Result<(Histogram, f64), HdrError> {
        let int_at = |b: &[u8], at: usize| -> Result<i32, HdrError> {
            b.get(at..at + 4)
                .map(|x| i32::from_be_bytes(x.try_into().expect("four bytes")))
                .ok_or_else(|| HdrError::IllegalArgument("buffer underflow".into()))
        };
        let long_at = |b: &[u8], at: usize| -> Result<i64, HdrError> {
            b.get(at..at + 8)
                .map(|x| i64::from_be_bytes(x.try_into().expect("eight bytes")))
                .ok_or_else(|| HdrError::IllegalArgument("buffer underflow".into()))
        };
        let cookie = int_at(buffer, 0)?;
        if cookie_base(cookie) != V2_COMPRESSED_ENCODING_COOKIE_BASE {
            return Err(HdrError::IllegalArgument(if cookie_base(cookie) == 0x1c84_9302 || cookie_base(cookie) == 0x1c84_9309 {
                "a compressed Histogram of an encoding older than V2 is not supported yet".into()
            } else {
                "The buffer does not contain a compressed Histogram".into()
            }));
        }
        let length = int_at(buffer, 4)?;
        let contents = usize::try_from(length)
            .ok()
            .and_then(|n| buffer.get(8..8 + n))
            .ok_or_else(|| HdrError::IllegalArgument("buffer underflow".into()))?;
        let inflated = inflate(contents).map_err(|e| HdrError::IllegalArgument(format!("DataFormatException: {e}")))?;
        let cookie = int_at(&inflated, 0)?;
        // V2: its word size is the 9 bytes of a ZigZag LEB128 long
        if cookie_base(cookie) != V2_ENCODING_COOKIE_BASE || (cookie & 0xf0) >> 4 != 1 {
            return Err(HdrError::IllegalArgument("The buffer does not contain a Histogram (no valid cookie found)".into()));
        }
        let payload_length = int_at(&inflated, 4)?;
        let normalizing_index_offset = int_at(&inflated, 8)?;
        let digits = int_at(&inflated, 12)?;
        let lowest = long_at(&inflated, 16)?;
        let highest = long_at(&inflated, 24)?.max(min_bar_for_highest_trackable_value);
        let ratio = f64::from_bits(long_at(&inflated, 32)? as u64);
        let mut h = Histogram::new(lowest, highest, digits)?;
        h.normalizing_index_offset = normalizing_index_offset;
        // getNeededV0PayloadByteBufferCapacity: the counts at 8 bytes each
        let expected = (h.counts_array_length as usize * 8).min(usize::try_from(payload_length).unwrap_or(0));
        if inflated.len() - ENCODING_HEADER_SIZE.min(inflated.len()) < expected {
            return Err(HdrError::IllegalArgument("The buffer does not contain the indicated payload amount".into()));
        }
        let payload = &inflated[ENCODING_HEADER_SIZE..ENCODING_HEADER_SIZE + expected];
        // fillCountsArrayFromSourceBuffer
        let mut at = 0;
        let mut dst: i32 = 0;
        while at < payload.len() {
            let count = get_zigzag_long(payload, &mut at)?;
            if count < 0 {
                let zeros = -count;
                if zeros > i64::from(i32::MAX) {
                    return Err(HdrError::IllegalArgument(
                        "An encoded zero count of > Integer.MAX_VALUE was encountered in the source".into(),
                    ));
                }
                dst += zeros as i32;
            } else {
                h.set_count_at_index(dst, count)?;
                dst += 1;
            }
        }
        h.establish_internal_tracking_values(dst)?;
        Ok((h, ratio))
    }

    /// AbstractHistogram.establishInternalTackingValues(lengthToCover)
    fn establish_internal_tracking_values(&mut self, length_to_cover: i32) -> Result<(), HdrError> {
        // resetMaxValue(0), resetMinNonZeroValue(Long.MAX_VALUE)
        self.max_value = self.unit_magnitude_mask;
        self.min_non_zero_value = i64::MAX;
        let (mut max_index, mut min_non_zero_index) = (-1, -1);
        let mut observed_total_count = 0i64;
        for index in 0..length_to_cover {
            let count = self.count_at_index(index)?;
            if count > 0 {
                observed_total_count += count;
                max_index = index;
                if min_non_zero_index == -1 && index != 0 {
                    min_non_zero_index = index;
                }
            }
        }
        if max_index >= 0 {
            let v = self.highest_equivalent_value(self.value_from_index(max_index));
            self.updated_max_value(v);
        }
        if min_non_zero_index >= 0 {
            let v = self.value_from_index(min_non_zero_index);
            self.update_min_non_zero_value(v);
        }
        self.total_count = observed_total_count;
        Ok(())
    }

    /// AbstractHistogram.add: the other histogram's counts added, this one
    /// resized first when it auto-resizes and the other holds larger
    /// values; counts arrays of the same shape added index by index, others
    /// value by value (the other's maximum first)
    pub fn add(&mut self, other: &Histogram) -> Result<(), HdrError> {
        let highest_recordable_value = self.highest_equivalent_value(self.value_from_index(self.counts_array_length - 1));
        if highest_recordable_value < other.max_value() {
            if !self.auto_resize {
                return Err(aioobe("The other histogram includes values that do not fit in this histogram's range."));
            }
            self.resize(other.max_value())?;
        }
        if self.bucket_count == other.bucket_count
            && self.sub_bucket_count == other.sub_bucket_count
            && self.unit_magnitude == other.unit_magnitude
            && self.normalizing_index_offset == other.normalizing_index_offset
        {
            let mut observed_other_total_count = 0i64;
            for i in 0..other.counts_array_length {
                let other_count = other.count_at_index(i)?;
                if other_count > 0 {
                    self.add_to_count_at_index(i, other_count)?;
                    observed_other_total_count = observed_other_total_count.wrapping_add(other_count);
                }
            }
            self.total_count = self.total_count.wrapping_add(observed_other_total_count);
            let max = self.max_value().max(other.max_value());
            self.updated_max_value(max);
            let min = self.min_non_zero_value().min(other.min_non_zero_value());
            self.update_min_non_zero_value(min);
        } else {
            let other_max_index = other.counts_array_index(other.max_value())?;
            let other_count = other.count_at_index(other_max_index)?;
            self.record_value_with_count(other.value_from_index(other_max_index), other_count)?;
            for i in 0..other_max_index {
                let other_count = other.count_at_index(i)?;
                if other_count > 0 {
                    self.record_value_with_count(other.value_from_index(i), other_count)?;
                }
            }
        }
        self.start_time_stamp_msec = self.start_time_stamp_msec.min(other.start_time_stamp_msec);
        self.end_time_stamp_msec = self.end_time_stamp_msec.max(other.end_time_stamp_msec);
        Ok(())
    }

    /// LongMetric's histograms: setAutoResize(true) after decoding
    pub fn set_auto_resize(&mut self, auto_resize: bool) {
        self.auto_resize = auto_resize;
    }
}

/// AbstractHistogram.normalizeIndex
fn normalize_index(index: i32, normalizing_index_offset: i32, array_length: i32) -> Result<i32, HdrError> {
    if normalizing_index_offset == 0 {
        return Ok(index);
    }
    if index > array_length || index < 0 {
        return Err(aioobe("index out of covered value range"));
    }
    let mut normalized_index = index.wrapping_sub(normalizing_index_offset);
    if normalized_index < 0 {
        normalized_index += array_length;
    } else if normalized_index >= array_length {
        normalized_index -= array_length;
    }
    Ok(normalized_index)
}

/// DoubleHistogram: doubles recorded into the integer histogram through a
/// conversion ratio the covered range sets.
#[derive(Clone, Debug)]
pub struct DoubleHistogram {
    configured_highest_to_lowest_value_ratio: i64,
    current_lowest_value_in_auto_range: f64,
    current_highest_value_limit_in_auto_range: f64,
    integer_values_histogram: Histogram,
    double_to_integer_value_conversion_ratio: f64,
    integer_to_double_value_conversion_ratio: f64,
    auto_resize: bool,
}

/// DoubleHistogram.highestAllowedValueEver: the largest power of two at
/// most a quarter of Double.MAX_VALUE.
fn highest_allowed_value_ever() -> f64 {
    let mut value = 1.0f64;
    while value < f64::MAX / 4.0 {
        value *= 2.0;
    }
    value
}

impl DoubleHistogram {
    /// DoubleHistogram(numberOfSignificantValueDigits): a ratio of 2 that
    /// auto-resizes.
    pub fn new(number_of_significant_value_digits: i32) -> Result<DoubleHistogram, HdrError> {
        let mut h = DoubleHistogram::with_ratio(2, number_of_significant_value_digits, None)?;
        h.auto_resize = true;
        Ok(h)
    }

    /// The private constructor, with no counts histogram given or with one
    /// to mimic (its shape copied, its counts not).
    fn with_ratio(highest_to_lowest_value_ratio: i64, number_of_significant_value_digits: i32, mimic: Option<&Histogram>) -> Result<DoubleHistogram, HdrError> {
        if highest_to_lowest_value_ratio < 2 {
            return Err(HdrError::IllegalArgument("highestToLowestValueRatio must be >= 2".into()));
        }
        if highest_to_lowest_value_ratio as f64 * 10f64.powi(number_of_significant_value_digits) >= (1i64 << 61) as f64 {
            return Err(HdrError::IllegalArgument(
                "highestToLowestValueRatio * (10^numberOfSignificantValueDigits) must be < (1L << 61)".into(),
            ));
        }
        let integer_value_range = derive_integer_value_range(highest_to_lowest_value_ratio, number_of_significant_value_digits);
        let values_histogram = match mimic {
            None => Histogram::new(1, integer_value_range - 1, number_of_significant_value_digits)?,
            Some(source) => Histogram::with_shape_of(source)?,
        };
        let initial_lowest_value_in_auto_range = 2f64.powi(800);
        let mut h = DoubleHistogram {
            configured_highest_to_lowest_value_ratio: highest_to_lowest_value_ratio,
            current_lowest_value_in_auto_range: 0.0,
            current_highest_value_limit_in_auto_range: 0.0,
            integer_values_histogram: values_histogram,
            double_to_integer_value_conversion_ratio: 0.0,
            integer_to_double_value_conversion_ratio: 0.0,
            auto_resize: false,
        };
        // init
        let internal_highest_to_lowest_value_ratio = derive_internal_highest_to_lowest_value_ratio(highest_to_lowest_value_ratio);
        h.set_trackable_value_range(
            initial_lowest_value_in_auto_range,
            initial_lowest_value_in_auto_range * internal_highest_to_lowest_value_ratio as f64,
        );
        Ok(h)
    }

    /// DoubleHistogram(DoubleHistogram source): the source's shape and
    /// covered range, without its counts.
    pub fn with_shape_of(source: &DoubleHistogram) -> Result<DoubleHistogram, HdrError> {
        let mut h = DoubleHistogram::with_ratio(
            source.configured_highest_to_lowest_value_ratio,
            source.number_of_significant_value_digits(),
            Some(&source.integer_values_histogram),
        )?;
        h.auto_resize = source.auto_resize;
        h.set_trackable_value_range(source.current_lowest_value_in_auto_range, source.current_highest_value_limit_in_auto_range);
        Ok(h)
    }

    fn set_trackable_value_range(&mut self, lowest_value_in_auto_range: f64, highest_value_in_auto_range: f64) {
        self.current_lowest_value_in_auto_range = lowest_value_in_auto_range;
        self.current_highest_value_limit_in_auto_range = highest_value_in_auto_range;
        self.integer_to_double_value_conversion_ratio = lowest_value_in_auto_range / self.lowest_tracking_integer_value() as f64;
        self.double_to_integer_value_conversion_ratio = 1.0 / self.integer_to_double_value_conversion_ratio;
    }

    pub fn set_auto_resize(&mut self, auto_resize: bool) {
        self.auto_resize = auto_resize;
    }

    pub fn record_value(&mut self, value: f64) -> Result<(), HdrError> {
        self.record_value_with_count(value, 1)
    }

    /// recordCountAtValue (recordSingleValue is the same with a count of one)
    pub fn record_value_with_count(&mut self, value: f64, count: i64) -> Result<(), HdrError> {
        if value < self.current_lowest_value_in_auto_range || value >= self.current_highest_value_limit_in_auto_range {
            self.auto_adjust_range_for_value(value)?;
        }
        let integer_value = (value * self.double_to_integer_value_conversion_ratio) as i64;
        self.integer_values_histogram.record_value_with_count(integer_value, count)
    }

    fn auto_adjust_range_for_value(&mut self, value: f64) -> Result<(), HdrError> {
        if value == 0.0 {
            return Ok(());
        }
        self.auto_adjust_range_for_value_slow_path(value).map_err(|ex| {
            aioobe(format!(
                "The value {} is out of bounds for histogram, current covered range [{}, {}) cannot be extended any further.\nCaused by: {ex}",
                java_double(value),
                java_double(self.current_lowest_value_in_auto_range),
                java_double(self.current_highest_value_limit_in_auto_range),
            ))
        })
    }

    fn auto_adjust_range_for_value_slow_path(&mut self, value: f64) -> Result<(), HdrError> {
        if value < self.current_lowest_value_in_auto_range {
            if value < 0.0 {
                return Err(aioobe("Negative values cannot be recorded"));
            }
            loop {
                let shift_amount = self.find_capped_containing_binary_order_of_magnitude(
                    (self.current_lowest_value_in_auto_range / value).ceil() - 1.0,
                );
                self.shift_covered_range_to_the_right(shift_amount)?;
                if value >= self.current_lowest_value_in_auto_range {
                    break;
                }
            }
        } else if value >= self.current_highest_value_limit_in_auto_range {
            let highest = highest_allowed_value_ever();
            if value > highest {
                return Err(aioobe(format!("Values above {} cannot be recorded", java_double(highest))));
            }
            loop {
                let shift_amount = self.find_capped_containing_binary_order_of_magnitude(
                    ((value + ulp(value)) / self.current_highest_value_limit_in_auto_range).ceil() - 1.0,
                );
                self.shift_covered_range_to_the_left(shift_amount)?;
                if value < self.current_highest_value_limit_in_auto_range {
                    break;
                }
            }
        }
        Ok(())
    }

    /// The range shifted so lower values fit; the recorded values shifted
    /// left (up) in the integer histogram to keep their double values. The
    /// new range is set whatever happens (Java's finally).
    fn shift_covered_range_to_the_right(&mut self, number_of_binary_orders_of_magnitude: i32) -> Result<(), HdrError> {
        let mut new_lowest = self.current_lowest_value_in_auto_range;
        let mut new_highest = self.current_highest_value_limit_in_auto_range;
        let result = self.shift_right_steps(number_of_binary_orders_of_magnitude, &mut new_lowest, &mut new_highest);
        self.set_trackable_value_range(new_lowest, new_highest);
        result
    }

    fn shift_right_steps(&mut self, n: i32, new_lowest: &mut f64, new_highest: &mut f64) -> Result<(), HdrError> {
        let shift_multiplier = 1.0 / 1i64.wrapping_shl(n as u32) as f64;
        self.current_highest_value_limit_in_auto_range *= shift_multiplier;
        if self.total_count() > self.integer_values_histogram.count_at_index(0)? {
            if let Err(ex) = self.integer_values_histogram.shift_values_left(n) {
                if !matches!(ex, HdrError::IndexOutOfBounds(_)) {
                    return Err(ex);
                }
                self.handle_shift_values_exception(n, &ex)?;
                *new_highest /= shift_multiplier;
                self.integer_values_histogram.shift_values_left(n)?;
            }
        }
        *new_lowest *= shift_multiplier;
        *new_highest *= shift_multiplier;
        Ok(())
    }

    /// The range shifted so higher values fit; the recorded values shifted
    /// right (down). On a successful shift of recorded values the new range
    /// is scaled twice, as 2.1.9 does.
    fn shift_covered_range_to_the_left(&mut self, number_of_binary_orders_of_magnitude: i32) -> Result<(), HdrError> {
        let mut new_lowest = self.current_lowest_value_in_auto_range;
        let mut new_highest = self.current_highest_value_limit_in_auto_range;
        let result = self.shift_left_steps(number_of_binary_orders_of_magnitude, &mut new_lowest, &mut new_highest);
        self.set_trackable_value_range(new_lowest, new_highest);
        result
    }

    fn shift_left_steps(&mut self, n: i32, new_lowest: &mut f64, new_highest: &mut f64) -> Result<(), HdrError> {
        let shift_multiplier = 1.0 * 1i64.wrapping_shl(n as u32) as f64;
        self.current_lowest_value_in_auto_range *= shift_multiplier;
        if self.total_count() > self.integer_values_histogram.count_at_index(0)? {
            match self.integer_values_histogram.shift_values_right(n) {
                Ok(()) => {
                    *new_lowest *= shift_multiplier;
                    *new_highest *= shift_multiplier;
                }
                Err(ex @ HdrError::IndexOutOfBounds(_)) => {
                    self.handle_shift_values_exception(n, &ex)?;
                    *new_lowest /= shift_multiplier;
                }
                Err(ex) => return Err(ex),
            }
        }
        *new_lowest *= shift_multiplier;
        *new_highest *= shift_multiplier;
        Ok(())
    }

    fn handle_shift_values_exception(&mut self, n: i32, ex: &HdrError) -> Result<(), HdrError> {
        if !self.auto_resize {
            return Err(aioobe(format!("Value outside of histogram covered range.\nCaused by: {ex}")));
        }
        let highest_trackable_value = self.integer_values_histogram.highest_trackable_value;
        let current_containing_order_of_magnitude = find_containing_binary_order_of_magnitude(highest_trackable_value);
        let new_containing_order_of_magnitude = n + current_containing_order_of_magnitude;
        if new_containing_order_of_magnitude > 63 {
            return Err(aioobe(format!(
                "Cannot resize histogram covered range beyond (1L << 63) / (1L << {}) - 1.\nCaused by: {ex}",
                self.integer_values_histogram.sub_bucket_half_count_magnitude
            )));
        }
        let new_highest_trackable_value = 1i64.wrapping_shl(new_containing_order_of_magnitude as u32).wrapping_sub(1);
        self.integer_values_histogram.resize(new_highest_trackable_value)?;
        self.integer_values_histogram.highest_trackable_value = new_highest_trackable_value;
        self.configured_highest_to_lowest_value_ratio = self.configured_highest_to_lowest_value_ratio.wrapping_shl(n as u32);
        Ok(())
    }

    /// add: each recorded integer value of the other histogram, as the
    /// double it stands for, recorded with its count.
    pub fn add(&mut self, from: &DoubleHistogram) -> Result<(), HdrError> {
        let from_integer = &from.integer_values_histogram;
        for i in 0..from_integer.counts_array_length {
            let count = from_integer.count_at_index(i)?;
            if count > 0 {
                self.record_value_with_count(from_integer.value_from_index(i) as f64 * from.integer_to_double_value_conversion_ratio, count)?;
            }
        }
        Ok(())
    }

    pub fn total_count(&self) -> i64 {
        self.integer_values_histogram.total_count
    }

    pub fn number_of_significant_value_digits(&self) -> i32 {
        self.integer_values_histogram.number_of_significant_value_digits
    }

    pub fn highest_to_lowest_value_ratio(&self) -> i64 {
        self.configured_highest_to_lowest_value_ratio
    }

    /// DoubleHistogram.encodeIntoByteBuffer: its cookie, digits and
    /// configured ratio, then the integer histogram's encoding
    pub fn encode_into_byte_buffer(&self) -> Result<Vec<u8>, HdrError> {
        let mut b = Vec::new();
        b.extend_from_slice(&DHIST_ENCODING_COOKIE.to_be_bytes());
        b.extend_from_slice(&self.number_of_significant_value_digits().to_be_bytes());
        b.extend_from_slice(&self.configured_highest_to_lowest_value_ratio.to_be_bytes());
        b.extend(self.integer_values_histogram.encode_into_byte_buffer(self.integer_to_double_value_conversion_ratio)?);
        Ok(b)
    }

    /// DoubleHistogram.encodeIntoCompressedByteBuffer: its cookie, digits
    /// and configured ratio, then AbstractHistogram's compressed form: the
    /// compressed cookie, the compressed length and the integer encoding
    /// through `deflate` (java.util.zip.Deflater at its default level, a
    /// zlib stream, in Elasticsearch)
    pub fn encode_into_compressed_byte_buffer(&self, deflate: impl FnOnce(&[u8]) -> Vec<u8>) -> Result<Vec<u8>, HdrError> {
        let integer = self.integer_values_histogram.encode_into_byte_buffer(self.integer_to_double_value_conversion_ratio)?;
        let compressed = deflate(&integer);
        let mut b = Vec::with_capacity(compressed.len() + 24);
        b.extend_from_slice(&DHIST_COMPRESSED_ENCODING_COOKIE.to_be_bytes());
        b.extend_from_slice(&self.number_of_significant_value_digits().to_be_bytes());
        b.extend_from_slice(&self.configured_highest_to_lowest_value_ratio.to_be_bytes());
        b.extend_from_slice(&COMPRESSED_ENCODING_COOKIE.to_be_bytes());
        b.extend_from_slice(&(compressed.len() as i32).to_be_bytes());
        b.extend(compressed);
        Ok(b)
    }

    /// DoubleHistogram.decodeFromCompressedByteBuffer: its cookie, digits
    /// and configured ratio, then the counts histogram (its highest
    /// trackable value at least `min_bar_for_highest_to_lowest_value_ratio`)
    /// inflated by `inflate`; the histogram's covered range starts where
    /// the counts histogram's conversion ratio puts it
    pub fn decode_from_compressed_byte_buffer(
        buffer: &[u8],
        min_bar_for_highest_to_lowest_value_ratio: i64,
        inflate: impl FnOnce(&[u8]) -> Result<Vec<u8>, String>,
    ) -> Result<DoubleHistogram, HdrError> {
        let header = buffer.get(..16).ok_or_else(|| HdrError::IllegalArgument("buffer underflow".into()))?;
        let cookie = i32::from_be_bytes(header[..4].try_into().expect("four bytes"));
        if cookie != DHIST_COMPRESSED_ENCODING_COOKIE {
            return Err(HdrError::IllegalArgument("The buffer does not contain a compressed DoubleHistogram".into()));
        }
        let digits = i32::from_be_bytes(header[4..8].try_into().expect("four bytes"));
        let ratio = i64::from_be_bytes(header[8..16].try_into().expect("eight bytes"));
        let (values, conversion) = Histogram::decode_with_ratio(&buffer[16..], min_bar_for_highest_to_lowest_value_ratio, inflate)?;
        if ratio < 2 {
            return Err(HdrError::IllegalArgument("highestToLowestValueRatio must be >= 2".into()));
        }
        if ratio as f64 * 10f64.powi(digits) >= (1i64 << 61) as f64 {
            return Err(HdrError::IllegalArgument(
                "highestToLowestValueRatio * (10^numberOfSignificantValueDigits) must be < (1L << 61)".into(),
            ));
        }
        let integer_value_range = derive_integer_value_range(ratio, digits);
        if values.lowest_discernible_value != 1
            || values.highest_trackable_value != integer_value_range - 1
            || values.number_of_significant_value_digits != digits
        {
            return Err(HdrError::IllegalState("integer values histogram does not match stated parameters.".into()));
        }
        let initial_lowest_value_in_auto_range = conversion * values.sub_bucket_half_count as f64;
        let mut h = DoubleHistogram {
            configured_highest_to_lowest_value_ratio: ratio,
            current_lowest_value_in_auto_range: 0.0,
            current_highest_value_limit_in_auto_range: 0.0,
            integer_values_histogram: values,
            double_to_integer_value_conversion_ratio: 0.0,
            integer_to_double_value_conversion_ratio: 0.0,
            auto_resize: false,
        };
        let internal_highest_to_lowest_value_ratio = derive_internal_highest_to_lowest_value_ratio(ratio);
        h.set_trackable_value_range(
            initial_lowest_value_in_auto_range,
            initial_lowest_value_in_auto_range * internal_highest_to_lowest_value_ratio as f64,
        );
        Ok(h)
    }

    pub fn integer_to_double_value_conversion_ratio(&self) -> f64 {
        self.integer_to_double_value_conversion_ratio
    }

    pub fn value_at_percentile(&self, percentile: f64) -> Result<f64, HdrError> {
        Ok(self.integer_values_histogram.value_at_percentile(percentile)? as f64 * self.integer_to_double_value_conversion_ratio)
    }

    pub fn percentile_at_or_below_value(&self, value: f64) -> Result<f64, HdrError> {
        self.integer_values_histogram.percentile_at_or_below_value((value * self.double_to_integer_value_conversion_ratio) as i64)
    }

    fn lowest_tracking_integer_value(&self) -> i64 {
        self.integer_values_histogram.sub_bucket_half_count as i64
    }

    fn find_capped_containing_binary_order_of_magnitude(&self, double_number: f64) -> i32 {
        let ratio = self.configured_highest_to_lowest_value_ratio;
        if double_number > ratio as f64 {
            return ((ratio as f64).ln() / 2f64.ln()) as i32;
        }
        if double_number > 2f64.powi(50) {
            return 50;
        }
        find_containing_binary_order_of_magnitude(double_number.ceil() as i64)
    }
}

fn find_containing_binary_order_of_magnitude(long_number: i64) -> i32 {
    64 - nlz(long_number)
}

fn derive_internal_highest_to_lowest_value_ratio(external_highest_to_lowest_value_ratio: i64) -> i64 {
    1i64.wrapping_shl((find_containing_binary_order_of_magnitude(external_highest_to_lowest_value_ratio) + 1) as u32)
}

fn derive_integer_value_range(external_highest_to_lowest_value_ratio: i64, number_of_significant_value_digits: i32) -> i64 {
    let internal_highest_to_lowest_value_ratio = derive_internal_highest_to_lowest_value_ratio(external_highest_to_lowest_value_ratio);
    let lowest_tracking_integer_value = Histogram::number_of_subbuckets(number_of_significant_value_digits) / 2;
    lowest_tracking_integer_value.wrapping_mul(internal_highest_to_lowest_value_ratio)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_histograms_decode_what_they_encode_and_add() {
        // LongMetric: an auto-resizing histogram of 2 significant digits
        let mut h = Histogram::auto_resizing(2).unwrap();
        for v in [0, 1, 5, 5, 130, 7000, 123_456] {
            h.record_value(v).unwrap();
        }
        let plain = |b: &[u8]| b.to_vec();
        let bytes = h.encode_into_compressed_byte_buffer(plain).unwrap();
        let mut d = Histogram::decode_from_compressed_byte_buffer(&bytes, 1, |b| Ok(b.to_vec())).unwrap();
        d.set_auto_resize(true);
        assert_eq!(d.total_count(), 7);
        assert_eq!(d.max_value(), h.max_value());
        assert_eq!(d.min_non_zero_value(), h.min_non_zero_value());
        assert_eq!(d.value_at_percentile(90.0).unwrap(), h.value_at_percentile(90.0).unwrap());
        assert_eq!(d.encode_into_compressed_byte_buffer(plain).unwrap(), bytes);
        // added into an empty auto-resizing histogram: the same figures
        let mut sum = Histogram::auto_resizing(2).unwrap();
        sum.add(&d).unwrap();
        sum.add(&d).unwrap();
        assert_eq!(sum.total_count(), 14);
        assert_eq!(sum.max_value(), h.max_value());
        assert_eq!(sum.mean().unwrap(), h.mean().unwrap());
        assert!(Histogram::decode_from_compressed_byte_buffer(&[0, 0, 0, 1, 0, 0, 0, 0], 1, |b| Ok(b.to_vec())).is_err());
    }

    #[test]
    fn double_histograms_decode_what_they_encode() {
        let mut h = DoubleHistogram::new(3).unwrap();
        for v in [0.25, 1.5, 1.5, 42.0, 1e6, 7.125] {
            h.record_value(v).unwrap();
        }
        let plain = |b: &[u8]| b.to_vec();
        let bytes = h.encode_into_compressed_byte_buffer(plain).unwrap();
        let d = DoubleHistogram::decode_from_compressed_byte_buffer(&bytes, h.highest_to_lowest_value_ratio(), |b| Ok(b.to_vec())).unwrap();
        assert_eq!(d.total_count(), 6);
        assert_eq!(d.integer_to_double_value_conversion_ratio(), h.integer_to_double_value_conversion_ratio());
        for p in [10.0, 50.0, 99.0] {
            assert_eq!(d.value_at_percentile(p).unwrap(), h.value_at_percentile(p).unwrap());
        }
        assert_eq!(d.percentile_at_or_below_value(42.0).unwrap(), h.percentile_at_or_below_value(42.0).unwrap());
        assert_eq!(d.encode_into_compressed_byte_buffer(plain).unwrap(), bytes);
        // added into a histogram of the same shape, as a reducer does
        let mut sum = DoubleHistogram::with_shape_of(&d).unwrap();
        sum.set_auto_resize(true);
        sum.add(&d).unwrap();
        assert_eq!(sum.value_at_percentile(50.0).unwrap(), h.value_at_percentile(50.0).unwrap());
        assert!(DoubleHistogram::decode_from_compressed_byte_buffer(&bytes[4..], 2, |b| Ok(b.to_vec())).is_err());
    }

    #[test]
    fn ulp_matches_java() {
        assert_eq!(ulp(1.0), f64::EPSILON);
        assert_eq!(ulp(0.0), f64::from_bits(1));
        assert_eq!(ulp(f64::MAX), 2f64.powi(971));
        assert_eq!(ulp(2f64.powi(-1022)), f64::from_bits(1));
        assert_eq!(highest_allowed_value_ever(), 2f64.powi(1022));
    }

    #[test]
    fn auto_resizing_histograms_read_as_hdr_histogram_does() {
        // HdrHistogram 2.1.9, new ConcurrentHistogram(2): count, getMaxValue,
        // getMean and getValueAtPercentile(90) of each set
        let cases: [(&[i64], i64, i64, f64, i64); 5] = [
            (&[], 0, 0, 0.0, 0),
            (&[5], 1, 5, 5.0, 5),
            (&[3, 7, 120, 4500, 4500, 1], 6, 4511, 1520.5, 4511),
            (&[0, 0, 2], 3, 2, 0.6666666666666666, 2),
            (&[123456789, 17, 950, 951, 952, 3000000], 6, 123731967, 2.1079859833333332E7, 3014655),
        ];
        for (values, count, max, mean, p90) in cases {
            let mut h = Histogram::auto_resizing(2).unwrap();
            for &v in values {
                h.record_value(v).unwrap();
            }
            assert_eq!(h.total_count(), count);
            assert_eq!(h.max_value(), max);
            assert_eq!(h.mean().unwrap(), mean);
            assert_eq!(h.value_at_percentile(90.0).unwrap(), p90);
        }
    }

    #[test]
    fn the_counter_test_values() {
        // tsdb/120_counter_fields: 10, 20, 22, 28 at 2 significant digits
        let mut h = DoubleHistogram::new(2).unwrap();
        for v in [10.0, 20.0, 22.0, 28.0] {
            h.record_value(v).unwrap();
        }
        let p = |q| h.value_at_percentile(q).unwrap();
        assert!((p(1.0) - 10.0).abs() < 0.01, "{}", p(1.0));
        assert!((p(50.0) - 20.06).abs() < 0.01, "{}", p(50.0));
        assert!((p(75.0) - 22.06).abs() < 0.01, "{}", p(75.0));
        assert!((p(99.0) - 28.06).abs() < 0.01, "{}", p(99.0));
        assert_eq!(h.percentile_at_or_below_value(50.0).unwrap(), 100.0);
        assert_eq!(h.percentile_at_or_below_value(15.0).unwrap(), 25.0);
        // the reduction: an empty histogram of the same shape, then add
        let mut merged = DoubleHistogram::with_shape_of(&h).unwrap();
        merged.set_auto_resize(true);
        merged.add(&h).unwrap();
        assert_eq!(merged.total_count(), 4);
        assert_eq!(merged.value_at_percentile(50.0).unwrap(), h.value_at_percentile(50.0).unwrap());
    }

    #[test]
    fn the_module_test_values() {
        // aggregations/percentiles_hdr_metric: 1, 51, 101, 151 at 3 digits
        let mut h = DoubleHistogram::new(3).unwrap();
        for v in [1.0, 51.0, 101.0, 151.0] {
            h.record_value(v).unwrap();
        }
        assert_eq!(h.value_at_percentile(1.0).unwrap(), 1.0);
        assert_eq!(h.value_at_percentile(50.0).unwrap(), 51.0302734375);
        assert_eq!(h.value_at_percentile(75.0).unwrap(), 101.0615234375);
        assert_eq!(h.value_at_percentile(99.0).unwrap(), 151.1240234375);
    }

    #[test]
    fn wide_ranges_resize_and_errors_are_javas() {
        let mut h = DoubleHistogram::new(3).unwrap();
        for v in [0.0, 1e-3, 1.0, 1e6, 1e9, 3.5] {
            h.record_value(v).unwrap();
        }
        assert_eq!(h.total_count(), 6);
        let top = h.value_at_percentile(100.0).unwrap();
        assert!((top - 1e9).abs() / 1e9 < 1e-3, "{top}");
        // beyond the 2^53 integer range the covered range cannot reach
        let e = h.record_value(1e18).unwrap_err();
        assert!(e.message().contains("cannot be extended any further.\nCaused by: java.lang.ArrayIndexOutOfBoundsException: Cannot resize histogram covered range beyond (1L << 63) / (1L << 10) - 1."), "{e}");
        let e = h.record_value(-1.0).unwrap_err();
        assert!(e.message().starts_with("The value -1.0 is out of bounds for histogram, current covered range ["), "{e}");
        assert!(e.message().ends_with(") cannot be extended any further.\nCaused by: java.lang.ArrayIndexOutOfBoundsException: Negative values cannot be recorded"), "{e}");
        assert_eq!(
            h.percentile_at_or_below_value(-1.0).unwrap_err(),
            HdrError::IndexOutOfBounds("Histogram recorded value cannot be negative.".into())
        );
    }
}
