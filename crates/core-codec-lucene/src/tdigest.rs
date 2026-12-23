// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   libs/tdigest/src/main/java/org/elasticsearch/tdigest/{TDigest,AbstractTDigest,SortingDigest,
//   MergingDigest,HybridDigest,AVLTreeDigest,AVLGroupTree,IntAVLTree,Sort,Dist,ScaleFunction,Centroid}.java
// Origin license: Apache-2.0 (the files' own headers; notices preserved below and in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The files' notices, preserved as they ask:
//   Licensed to Elasticsearch B.V. under one or more contributor license
//   agreements. Elasticsearch B.V. licenses this file to you under the Apache
//   License, Version 2.0; you may obtain a copy of the License at
//   http://www.apache.org/licenses/LICENSE-2.0
//   This project is based on a modification of https://github.com/tdunning/t-digest
//   which is licensed under the Apache 2.0 License.
//
// Elasticsearch's t-digest: the quantile sketch behind the percentiles,
// percentile_ranks and median_absolute_deviation aggregations. Four kinds:
//
// - sorting: every sample kept, sorted when read; exact quantiles by linear
//   interpolation between neighbouring samples.
// - merging: samples buffered, then sorted and merged into weighted centroids
//   under the K_2 scale function's weight limit (Dunning's merging digest,
//   with the two-level compression and alternating merge direction).
// - hybrid (Elasticsearch's default): sorting until round(compression) * 20
//   samples, then merging, fed the samples in the order they were kept.
// - AVL tree (the `high_accuracy` hint): centroids kept ordered, each sample
//   merged into a random one of its nearest centroids that has room.
//
// Every value that decides a result is kept as Elasticsearch keeps it: the
// order samples reach the merge, the stable sort by (mean, arrival), the
// weight-limit test, the reversal of every other merge, and the quantile and
// cdf interpolations. The digest's results depend on that order, so callers
// feed values in the order Elasticsearch's collectors do.
//
// JVM artifacts replaced: the breaker-tracked primitive arrays
// (TDigestArrays) are Vecs; the randomized three-way quicksort plus insertion
// sort of Sort.stableSort is a stable sort on (mean, index), which is the
// total order that pair of sorts produces whatever pivots they draw; the AVL
// tree of int-indexed nodes (IntAVLTree, AVLGroupTree) is a Vec kept sorted,
// which holds the same in-order sequence: a new centroid goes after the ones
// with an equal mean, and an update that leaves a centroid between its
// neighbours keeps its place, otherwise it is removed and inserted again.
// The AVL digest draws from an unseeded java.util.Random in Elasticsearch,
// so its results are not reproducible there either: this port draws from the
// same generator, seeded from the clock.

use std::time::{SystemTime, UNIX_EPOCH};

/// One centroid: a mean and the number of samples merged into it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Centroid {
    pub mean: f64,
    pub count: u64,
}

/// TDigest.checkValue: NaN and infinities are refused.
fn check_value(x: f64) -> Result<(), String> {
    if x.is_nan() || x.is_infinite() {
        return Err(format!("Invalid value: {}", java_double_string(x)));
    }
    Ok(())
}

fn java_double_string(x: f64) -> String {
    if x.is_nan() {
        "NaN".into()
    } else if x == f64::INFINITY {
        "Infinity".into()
    } else if x == f64::NEG_INFINITY {
        "-Infinity".into()
    } else {
        crate::explain::java_double(x)
    }
}

/// AbstractTDigest.weightedAverage: clamped to the two points.
fn weighted_average(x1: f64, w1: f64, x2: f64, w2: f64) -> f64 {
    if x1 <= x2 {
        weighted_average_sorted(x1, w1, x2, w2)
    } else {
        weighted_average_sorted(x2, w2, x1, w1)
    }
}

fn weighted_average_sorted(x1: f64, w1: f64, x2: f64, w2: f64) -> f64 {
    let x = (x1 * w1 + x2 * w2) / (w1 + w2);
    x1.max(x.min(x2))
}

fn interpolate(x: f64, x0: f64, x1: f64) -> f64 {
    (x - x0) / (x1 - x0)
}

/// Java's Math.min/Math.max on doubles (NaN never reaches them here).
fn jmin(a: f64, b: f64) -> f64 {
    if a <= b {
        a
    } else {
        b
    }
}

fn jmax(a: f64, b: f64) -> f64 {
    if a >= b {
        a
    } else {
        b
    }
}

/// Dist.cdf over sorted samples.
fn dist_cdf(x: f64, data: &[f64]) -> f64 {
    let length = data.len();
    if length == 0 {
        return f64::NAN;
    }
    if length == 1 {
        let value = data[0];
        if x < value {
            return 0.0;
        }
        if x > value {
            return 1.0;
        }
        return 0.5;
    }
    if x.total_cmp(&data[0]).is_lt() {
        return 0.0;
    }
    if x.total_cmp(&data[0]).is_eq() {
        let dw = data.iter().take_while(|v| v.total_cmp(&x).is_eq()).count() as f64;
        return dw / 2.0 / length as f64;
    }
    if x > data[length - 1] {
        return 1.0;
    }
    if x == data[length - 1] {
        let dw = data.iter().rev().take_while(|v| v.total_cmp(&x).is_eq()).count() as f64;
        return (length as f64 - dw / 2.0) / length as f64;
    }
    let mut left = (data[1] - data[0]) / 2.0;
    let mut weight_so_far = 0.0;
    for i in 0..length - 1 {
        let right = (data[i + 1] - data[i]) / 2.0;
        if x < data[i] + right {
            let value = (weight_so_far + interpolate(x, data[i] - left, data[i] + right)) / length as f64;
            return value.max(0.0);
        }
        weight_so_far += 1.0;
        left = right;
    }
    let last = length - 1;
    let right = (data[last] - data[last - 1]) / 2.0;
    if x < data[last] + right {
        return (weight_so_far + interpolate(x, data[last] - right, data[last] + right)) / length as f64;
    }
    1.0
}

/// Dist.quantile over sorted samples: linear interpolation at q * (n - 1).
fn dist_quantile(q: f64, data: &[f64]) -> f64 {
    let length = data.len();
    if length == 0 {
        return f64::NAN;
    }
    let index = q * (length - 1) as f64;
    let mut low_index = index.floor() as i64;
    let mut high_index = low_index + 1;
    let mut weight = index - low_index as f64;
    if index <= 0.0 {
        low_index = 0;
        high_index = 0;
        weight = 0.0;
    }
    if index >= (length - 1) as f64 {
        low_index = length as i64 - 1;
        high_index = length as i64 - 1;
        weight = 0.0;
    }
    let low_value = data[low_index as usize];
    let high_value = data[high_index as usize];
    low_value + weight * (high_value - low_value)
}

/// The digest that keeps every sample.
#[derive(Clone, Debug, Default)]
pub struct SortingDigest {
    values: Vec<f64>,
    is_sorted: bool,
    min: f64,
    max: f64,
}

impl SortingDigest {
    pub fn new() -> Self {
        SortingDigest { values: Vec::new(), is_sorted: true, min: f64::INFINITY, max: f64::NEG_INFINITY }
    }

    fn add(&mut self, x: f64, w: u64) -> Result<(), String> {
        check_value(x)?;
        self.is_sorted = self.is_sorted && (self.values.is_empty() || *self.values.last().unwrap() <= x);
        for _ in 0..w {
            self.values.push(x);
        }
        self.max = jmax(self.max, x);
        self.min = jmin(self.min, x);
        Ok(())
    }

    fn compress(&mut self) {
        if !self.is_sorted {
            // Arrays.sort(double[]): -0.0 before 0.0
            self.values.sort_by(|a, b| a.total_cmp(b));
            self.is_sorted = true;
        }
    }

    fn centroids(&mut self) -> Vec<Centroid> {
        self.compress();
        self.values.iter().map(|&mean| Centroid { mean, count: 1 }).collect()
    }
}

/// The merging digest, with the K_2 scale function and its weight limit.
#[derive(Clone, Debug)]
pub struct MergingDigest {
    merge_count: u64,
    public_compression: f64,
    compression: f64,
    last_used_cell: usize,
    total_weight: f64,
    weight: Vec<f64>,
    mean: Vec<f64>,
    unmerged_weight: f64,
    temp_used: usize,
    temp_weight: Vec<f64>,
    temp_mean: Vec<f64>,
    min: f64,
    max: f64,
}

/// ScaleFunction.K_2.normalizer.
fn k2_normalizer(compression: f64, n: f64) -> f64 {
    compression / (4.0 * (n / compression).ln() + 24.0)
}

/// ScaleFunction.K_2.max(q, normalizer).
fn k2_max(q: f64, normalizer: f64) -> f64 {
    q * (1.0 - q) / normalizer
}

impl MergingDigest {
    pub fn new(compression: f64) -> Self {
        let mut compression = compression;
        if compression < 10.0 {
            compression = 10.0;
        }
        // useWeightLimit's fudge
        let size_fudge = 10.0;
        let mut size = jmax(compression + size_fudge, -1.0) as i32;
        let mut buffer_size = 5 * size;
        // integer division, as Java computes bufferSize / size
        let scale = jmax(1.0, (buffer_size / size - 1) as f64);
        let public_compression = compression;
        let compression = scale.sqrt() * public_compression;
        if (size as f64) < compression + size_fudge {
            size = (compression + size_fudge).ceil() as i32;
        }
        if buffer_size <= 2 * size {
            buffer_size = 2 * size;
        }
        MergingDigest {
            merge_count: 0,
            public_compression,
            compression,
            last_used_cell: 0,
            total_weight: 0.0,
            weight: vec![0.0; size as usize],
            mean: vec![0.0; size as usize],
            unmerged_weight: 0.0,
            temp_used: 0,
            temp_weight: vec![0.0; buffer_size as usize],
            temp_mean: vec![0.0; buffer_size as usize],
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
        }
    }

    /// The compression asked for (the merges run at twice it).
    pub fn public_compression(&self) -> f64 {
        self.public_compression
    }

    fn add(&mut self, x: f64, w: u64) -> Result<(), String> {
        check_value(x)?;
        if self.temp_used as i64 >= self.temp_weight.len() as i64 - self.last_used_cell as i64 - 1 {
            self.merge_new_values(self.compression);
        }
        let at = self.temp_used;
        self.temp_used += 1;
        self.temp_weight[at] = w as f64;
        self.temp_mean[at] = x;
        self.unmerged_weight += w as f64;
        if x < self.min {
            self.min = x;
        }
        if x > self.max {
            self.max = x;
        }
        Ok(())
    }

    fn merge_new_values(&mut self, compression: f64) {
        if self.total_weight == 0.0 && self.unmerged_weight == 0.0 {
            return;
        }
        if self.unmerged_weight > 0.0 {
            // every other merge runs backwards, against left-to-right bias
            let backwards = self.merge_count % 2 == 1;
            self.merge(backwards, compression);
            self.merge_count += 1;
            self.temp_used = 0;
            self.unmerged_weight = 0.0;
        }
    }

    fn merge(&mut self, run_backwards: bool, compression: f64) {
        let last = self.last_used_cell;
        let mut incoming_count = self.temp_used;
        self.temp_mean[incoming_count..incoming_count + last].copy_from_slice(&self.mean[..last]);
        self.temp_weight[incoming_count..incoming_count + last].copy_from_slice(&self.weight[..last]);
        incoming_count += last;

        // Sort.stableSort: ordered by mean, ties by position
        let mut order: Vec<usize> = (0..incoming_count).collect();
        let means = &self.temp_mean;
        order.sort_by(|&a, &b| means[a].total_cmp(&means[b]).then(a.cmp(&b)));

        self.total_weight += self.unmerged_weight;
        if run_backwards {
            order.reverse();
        }

        let total = self.total_weight;
        let mut cell = 0usize;
        self.mean[cell] = self.temp_mean[order[0]];
        self.weight[cell] = self.temp_weight[order[0]];
        let mut w_so_far = 0.0;
        let normalizer = k2_normalizer(compression, total);
        for (i, &ix) in order.iter().enumerate().skip(1) {
            let proposed_weight = self.weight[cell] + self.temp_weight[ix];
            let q0 = w_so_far / total;
            let q2 = (w_so_far + proposed_weight) / total;
            let mut add_this = proposed_weight <= total * jmin(k2_max(q0, normalizer), k2_max(q2, normalizer));
            if i == 1 || i == incoming_count - 1 {
                // the first and last centroids never merge
                add_this = false;
            }
            if cell == self.mean.len() - 1 {
                // no centroid left: use the last
                add_this = true;
            }
            if add_this {
                let new_mean = weighted_average(self.mean[cell], self.weight[cell], self.temp_mean[ix], self.temp_weight[ix]);
                self.weight[cell] += self.temp_weight[ix];
                self.mean[cell] = new_mean;
                self.temp_weight[ix] = 0.0;
            } else {
                w_so_far += self.weight[cell];
                cell += 1;
                self.mean[cell] = self.temp_mean[ix];
                self.weight[cell] = self.temp_weight[ix];
                self.temp_weight[ix] = 0.0;
            }
        }
        cell += 1;
        self.last_used_cell = cell;
        if run_backwards {
            self.mean[..cell].reverse();
            self.weight[..cell].reverse();
        }
        if total > 0.0 {
            self.min = jmin(self.min, self.mean[0]);
            self.max = jmax(self.max, self.mean[cell - 1]);
        }
    }

    fn compress(&mut self) {
        self.merge_new_values(self.public_compression);
    }

    fn size(&self) -> u64 {
        (self.total_weight + self.unmerged_weight) as u64
    }

    fn cdf(&mut self, x: f64) -> Result<f64, String> {
        check_value(x)?;
        self.merge_new_values(self.compression);
        let n = self.last_used_cell;
        let size = self.size() as f64;
        let (mean, weight) = (&self.mean, &self.weight);
        if n == 0 {
            return Ok(f64::NAN);
        }
        if n == 1 {
            return Ok(if x < self.min {
                0.0
            } else if x > self.max {
                1.0
            } else {
                0.5
            });
        }
        if x < self.min {
            return Ok(0.0);
        }
        if x.total_cmp(&self.min).is_eq() {
            let mut dw = 0.0;
            for i in 0..n {
                if mean[i].total_cmp(&x).is_ne() {
                    break;
                }
                dw += weight[i];
            }
            return Ok(dw / 2.0 / size);
        }
        if x > self.max {
            return Ok(1.0);
        }
        if x == self.max {
            let mut dw = 0.0;
            for i in (0..n).rev() {
                if mean[i].total_cmp(&x).is_ne() {
                    break;
                }
                dw += weight[i];
            }
            return Ok((size - dw / 2.0) / size);
        }
        let left_width = (mean[1] - mean[0]) / 2.0;
        if x < mean[0] {
            let factor = interpolate(x, mean[0] - left_width, mean[0] + left_width);
            return Ok((weight[0] * factor / size).max(0.0));
        }
        let mut weight_so_far = 0.0;
        for i in 0..n - 1 {
            let (left_mean, right_mean) = (mean[i], mean[i + 1]);
            if left_mean <= x && x < right_mean {
                let half_left = weight[i] / 2.0;
                let half_right = weight[i + 1] / 2.0;
                let between = half_left + half_right;
                let rank = weight_so_far + half_left + between * interpolate(x, left_mean, right_mean);
                return Ok(rank / size);
            }
            weight_so_far += weight[i];
        }
        let last = n - 1;
        let right = (mean[last] - mean[last - 1]) / 2.0;
        if x < mean[last] + right {
            return Ok((weight_so_far + weight[last] * interpolate(x, mean[last] - right, mean[last] + right)) / size);
        }
        Ok(1.0)
    }

    fn quantile(&mut self, q: f64) -> f64 {
        self.merge_new_values(self.compression);
        let n = self.last_used_cell;
        let (mean, weight, total) = (&self.mean, &self.weight, self.total_weight);
        if n == 0 {
            return f64::NAN;
        } else if n == 1 {
            return mean[0];
        }
        let index = q * total;
        if index < 0.0 {
            return self.min;
        }
        if index >= total {
            return self.max;
        }
        let mut weight_so_far = weight[0] / 2.0;
        if weight[0] > 1.0 && index < weight_so_far {
            return weighted_average(self.min, weight_so_far - index, mean[0], index);
        }
        if weight[n - 1] > 1.0 && total - index <= weight[n - 1] / 2.0 {
            return self.max - (total - index - 1.0) / (weight[n - 1] / 2.0 - 1.0) * (self.max - mean[n - 1]);
        }
        for i in 0..n - 1 {
            let dw = (weight[i] + weight[i + 1]) / 2.0;
            if weight_so_far + dw > index {
                let z1 = index - weight_so_far;
                let z2 = weight_so_far + dw - index;
                return weighted_average(mean[i], z2, mean[i + 1], z1);
            }
            weight_so_far += dw;
        }
        let z1 = index - weight_so_far;
        let z2 = weight[n - 1] / 2.0 - z1;
        weighted_average(mean[n - 1], z1, self.max, z2)
    }

    fn centroids(&mut self) -> Vec<Centroid> {
        self.merge_new_values(self.compression);
        (0..self.last_used_cell).map(|i| Centroid { mean: self.mean[i], count: self.weight[i] as u64 }).collect()
    }
}

/// The hybrid digest: sorting up to a size, then merging.
#[derive(Clone, Debug)]
pub struct HybridDigest {
    compression: f64,
    max_sorting_size: u64,
    sorting: Option<SortingDigest>,
    merging: Option<MergingDigest>,
}

impl HybridDigest {
    pub fn new(compression: f64) -> Self {
        // Math.round(compression) * 20
        let max_sorting_size = (java_round(compression) as u64).saturating_mul(20);
        HybridDigest { compression, max_sorting_size, sorting: Some(SortingDigest::new()), merging: None }
    }

    /// The compression its merging digest takes.
    pub fn compression(&self) -> f64 {
        self.compression
    }

    fn reserve(&mut self, size: u64) {
        if self.merging.is_some() {
            return;
        }
        let sorting = self.sorting.as_ref().expect("a hybrid digest holds one of its two digests");
        if sorting.values.len() as u64 + size >= self.max_sorting_size {
            let mut merging = MergingDigest::new(self.compression);
            for &v in &sorting.values {
                merging.add(v, 1).expect("kept samples are finite");
            }
            self.merging = Some(merging);
            self.sorting = None;
        }
    }
}

/// Math.round(double) for the positive values compression takes.
fn java_round(x: f64) -> i64 {
    (x + 0.5).floor() as i64
}

/// A centroid sequence kept sorted by mean (AVLGroupTree's in-order walk).
#[derive(Clone, Debug)]
pub struct AvlTreeDigest {
    compression: f64,
    summary: Vec<Centroid>,
    count: u64,
    needs_compression: bool,
    gen: JavaRandom,
    min: f64,
    max: f64,
}

impl AvlTreeDigest {
    pub fn new(compression: f64) -> Self {
        let seed = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as i64).unwrap_or(0);
        Self::with_seed(compression, seed)
    }

    pub fn with_seed(compression: f64, seed: i64) -> Self {
        AvlTreeDigest {
            compression,
            summary: Vec::new(),
            count: 0,
            needs_compression: false,
            gen: JavaRandom::new(seed),
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
        }
    }

    pub fn compression(&self) -> f64 {
        self.compression
    }

    /// AVLGroupTree.add: after every centroid of an equal mean.
    fn insert(&mut self, c: Centroid) {
        let at = self.summary.partition_point(|n| !(c.mean < n.mean));
        self.summary.insert(at, c);
    }

    /// IntAVLTree.update: in place while the centroid stays between its
    /// neighbours, otherwise removed and added again.
    fn update(&mut self, node: usize, c: Centroid) {
        let prev_ok = node == 0 || !(c.mean < self.summary[node - 1].mean);
        let next_ok = node + 1 == self.summary.len() || c.mean < self.summary[node + 1].mean;
        if prev_ok && next_ok {
            self.summary[node] = c;
        } else {
            self.summary.remove(node);
            self.insert(c);
        }
    }

    fn add(&mut self, x: f64, w: u64) -> Result<(), String> {
        check_value(x)?;
        self.needs_compression = true;
        if x < self.min {
            self.min = x;
        }
        if x > self.max {
            self.max = x;
        }
        if self.summary.is_empty() {
            self.summary.push(Centroid { mean: x, count: w });
            self.count = w;
            return Ok(());
        }
        // floor: the last centroid whose mean is below x, else the first
        let floor = self.summary.partition_point(|n| n.mean.total_cmp(&x).is_lt());
        let mut start = floor.saturating_sub(1);
        let mut min_distance = f64::MAX;
        let mut last_neighbor = self.summary.len();
        for neighbor in start..self.summary.len() {
            let z = (self.summary[neighbor].mean - x).abs();
            if z < min_distance {
                start = neighbor;
                min_distance = z;
            } else if z > min_distance {
                last_neighbor = neighbor;
                break;
            }
        }
        let mut closest = None;
        let mut n = 0.0;
        let mut sum: u64 = self.summary[..start].iter().map(|c| c.count).sum();
        let count = self.count;
        for neighbor in start..last_neighbor {
            let c = self.summary[neighbor].count;
            let q = if count == 1 { 0.5 } else { (sum as f64 + (c as f64 - 1.0) / 2.0) / (count as f64 - 1.0) };
            let k = 4.0 * count as f64 * q * (1.0 - q) / self.compression;
            if (c + w) as f64 <= k {
                n += 1.0;
                if self.gen.next_double() < 1.0 / n {
                    closest = Some(neighbor);
                }
            }
            sum += c;
        }
        match closest {
            None => self.insert(Centroid { mean: x, count: w }),
            Some(at) => {
                let old = self.summary[at];
                let mean = weighted_average(old.mean, old.count as f64, x, w as f64);
                self.update(at, Centroid { mean, count: old.count + w });
            }
        }
        self.count += w;
        if self.summary.len() as f64 > 20.0 * self.compression {
            self.compress()?;
        }
        Ok(())
    }

    fn compress(&mut self) -> Result<(), String> {
        if !self.needs_compression {
            return Ok(());
        }
        self.needs_compression = false;
        let mut nodes = std::mem::take(&mut self.summary);
        self.count = 0;
        for i in (1..nodes.len()).rev() {
            let other = self.gen.next_int(i as i32 + 1) as usize;
            nodes.swap(other, i);
        }
        for c in nodes {
            self.add(c.mean, c.count)?;
        }
        Ok(())
    }

    fn cdf(&self, x: f64) -> f64 {
        let values = &self.summary;
        if values.is_empty() {
            return f64::NAN;
        }
        if values.len() == 1 {
            return if x < values[0].mean {
                0.0
            } else if x > values[0].mean {
                1.0
            } else {
                0.5
            };
        }
        let size = self.count as f64;
        if x < self.min {
            return 0.0;
        }
        if x.total_cmp(&self.min).is_eq() {
            let dw: u64 = values.iter().take_while(|c| c.mean.total_cmp(&x).is_eq()).map(|c| c.count).sum();
            return dw as f64 / 2.0 / size;
        }
        if x > self.max {
            return 1.0;
        }
        if x.total_cmp(&self.max).is_eq() {
            let dw: u64 = values.iter().rev().take_while(|c| c.mean.total_cmp(&x).is_eq()).map(|c| c.count).sum();
            return (size - dw as f64 / 2.0) / size;
        }
        let (mut a, mut b) = (values[0], values[1]);
        let left_width = (b.mean - a.mean) / 2.0;
        if x < a.mean {
            let factor = interpolate(x, a.mean - left_width, a.mean + left_width);
            return (a.count as f64 * factor / size).max(0.0);
        }
        let mut weight_so_far = 0.0;
        let mut next = 2;
        loop {
            if a.mean <= x && x < b.mean {
                let half_left = a.count as f64 / 2.0;
                let half_right = b.count as f64 / 2.0;
                let rank = weight_so_far + half_left + (half_left + half_right) * interpolate(x, a.mean, b.mean);
                return rank / size;
            }
            weight_so_far += a.count as f64;
            if next == values.len() {
                break;
            }
            a = b;
            b = values[next];
            next += 1;
        }
        let right = (b.mean - a.mean) / 2.0;
        if x < b.mean + right {
            return (weight_so_far + b.count as f64 * interpolate(x, b.mean - right, b.mean + right)) / size;
        }
        1.0
    }

    fn quantile(&self, q: f64) -> f64 {
        let values = &self.summary;
        if values.is_empty() {
            return f64::NAN;
        } else if values.len() == 1 {
            return values[0].mean;
        }
        let count = self.count as f64;
        let index = q * count;
        if index <= 0.0 {
            return self.min;
        }
        if index >= count {
            return self.max;
        }
        let mut current = 0;
        let mut current_weight = values[0].count;
        let mut weight_so_far = current_weight as f64 / 2.0;
        if index <= weight_so_far && weight_so_far > 1.0 {
            return weighted_average(self.min, weight_so_far - index, values[0].mean, index);
        }
        for _ in 0..values.len() - 1 {
            let next = current + 1;
            let next_weight = values[next].count;
            let dw = (current_weight + next_weight) as f64 / 2.0;
            if index < weight_so_far + dw {
                let w1 = index - weight_so_far;
                let w2 = weight_so_far + dw - index;
                return weighted_average(values[current].mean, w2, values[next].mean, w1);
            }
            weight_so_far += dw;
            current = next;
            current_weight = next_weight;
        }
        let w1 = index - weight_so_far;
        let w2 = current_weight as f64 / 2.0 - w1;
        weighted_average(values[current].mean, w2, self.max, w1)
    }
}

/// java.util.Random's generator, as its specification gives it.
#[derive(Clone, Debug)]
struct JavaRandom {
    seed: i64,
}

impl JavaRandom {
    const MULTIPLIER: i64 = 0x5DEECE66D;
    const MASK: i64 = (1 << 48) - 1;

    fn new(seed: i64) -> Self {
        JavaRandom { seed: (seed ^ Self::MULTIPLIER) & Self::MASK }
    }

    fn next(&mut self, bits: u32) -> i32 {
        self.seed = (self.seed.wrapping_mul(Self::MULTIPLIER).wrapping_add(0xB)) & Self::MASK;
        (self.seed >> (48 - bits)) as i32
    }

    fn next_double(&mut self) -> f64 {
        let hi = (self.next(26) as i64) << 27;
        (hi + self.next(27) as i64) as f64 * (1.0 / (1i64 << 53) as f64)
    }

    fn next_int(&mut self, bound: i32) -> i32 {
        let m = bound - 1;
        let mut r = self.next(31);
        if bound & m == 0 {
            return ((bound as i64 * r as i64) >> 31) as i32;
        }
        let mut u = r;
        loop {
            r = u % bound;
            if u.wrapping_sub(r).wrapping_add(m) >= 0 {
                return r;
            }
            u = self.next(31);
        }
    }
}

/// A t-digest of one of the four kinds.
#[derive(Clone, Debug)]
pub enum TDigest {
    Sorting(SortingDigest),
    Merging(MergingDigest),
    Hybrid(HybridDigest),
    AvlTree(AvlTreeDigest),
}

impl TDigest {
    pub fn hybrid(compression: f64) -> Self {
        TDigest::Hybrid(HybridDigest::new(compression))
    }

    pub fn merging(compression: f64) -> Self {
        TDigest::Merging(MergingDigest::new(compression))
    }

    pub fn sorting() -> Self {
        TDigest::Sorting(SortingDigest::new())
    }

    pub fn avl_tree(compression: f64) -> Self {
        TDigest::AvlTree(AvlTreeDigest::new(compression))
    }

    /// Adds `w` samples of value `x`; NaN and infinities are refused.
    pub fn add(&mut self, x: f64, w: u64) -> Result<(), String> {
        match self {
            TDigest::Sorting(d) => d.add(x, w),
            TDigest::Merging(d) => d.add(x, w),
            TDigest::AvlTree(d) => d.add(x, w),
            TDigest::Hybrid(h) => {
                h.reserve(w);
                match (&mut h.merging, &mut h.sorting) {
                    (Some(m), _) => m.add(x, w),
                    (None, Some(s)) => s.add(x, w),
                    (None, None) => unreachable!("a hybrid digest holds one of its two digests"),
                }
            }
        }
    }

    /// Adds another digest's centroids (AbstractTDigest.add(TDigestReadView)).
    pub fn add_digest(&mut self, other: &mut TDigest) -> Result<(), String> {
        let size = other.size();
        let centroids = other.centroids();
        if let TDigest::Hybrid(h) = self {
            // one reservation for the whole digest, then the inner digest takes every centroid
            h.reserve(size);
            for c in centroids {
                match (&mut h.merging, &mut h.sorting) {
                    (Some(m), _) => m.add(c.mean, c.count)?,
                    (None, Some(s)) => s.add(c.mean, c.count)?,
                    (None, None) => unreachable!("a hybrid digest holds one of its two digests"),
                }
            }
            return Ok(());
        }
        for c in centroids {
            self.add(c.mean, c.count)?;
        }
        Ok(())
    }

    /// TDigest.reserve: lets a hybrid digest switch before a known number of samples.
    pub fn reserve(&mut self, size: u64) {
        if let TDigest::Hybrid(h) = self {
            h.reserve(size);
        }
    }

    pub fn compress(&mut self) -> Result<(), String> {
        match self {
            TDigest::Sorting(d) => d.compress(),
            TDigest::Merging(d) => d.compress(),
            TDigest::AvlTree(d) => d.compress()?,
            TDigest::Hybrid(h) => match (&mut h.merging, &mut h.sorting) {
                (Some(m), _) => m.compress(),
                (None, Some(s)) => s.compress(),
                (None, None) => unreachable!("a hybrid digest holds one of its two digests"),
            },
        }
        Ok(())
    }

    pub fn size(&self) -> u64 {
        match self {
            TDigest::Sorting(d) => d.values.len() as u64,
            TDigest::Merging(d) => d.size(),
            TDigest::AvlTree(d) => d.count,
            TDigest::Hybrid(h) => match (&h.merging, &h.sorting) {
                (Some(m), _) => m.size(),
                (None, Some(s)) => s.values.len() as u64,
                (None, None) => unreachable!("a hybrid digest holds one of its two digests"),
            },
        }
    }

    /// The fraction of samples at or below `x` (interpolated).
    pub fn cdf(&mut self, x: f64) -> Result<f64, String> {
        match self {
            TDigest::Sorting(d) => {
                d.compress();
                Ok(dist_cdf(x, &d.values))
            }
            TDigest::Merging(d) => d.cdf(x),
            TDigest::AvlTree(d) => Ok(d.cdf(x)),
            TDigest::Hybrid(h) => match (&mut h.merging, &mut h.sorting) {
                (Some(m), _) => m.cdf(x),
                (None, Some(s)) => {
                    s.compress();
                    Ok(dist_cdf(x, &s.values))
                }
                (None, None) => unreachable!("a hybrid digest holds one of its two digests"),
            },
        }
    }

    /// The value at quantile `q` in [0, 1].
    pub fn quantile(&mut self, q: f64) -> Result<f64, String> {
        if !(0.0..=1.0).contains(&q) {
            return Err(format!("q should be in [0,1], got {}", java_double_string(q)));
        }
        Ok(match self {
            TDigest::Sorting(d) => {
                d.compress();
                dist_quantile(q, &d.values)
            }
            TDigest::Merging(d) => d.quantile(q),
            TDigest::AvlTree(d) => d.quantile(q),
            TDigest::Hybrid(h) => match (&mut h.merging, &mut h.sorting) {
                (Some(m), _) => m.quantile(q),
                (None, Some(s)) => {
                    s.compress();
                    dist_quantile(q, &s.values)
                }
                (None, None) => unreachable!("a hybrid digest holds one of its two digests"),
            },
        })
    }

    pub fn centroids(&mut self) -> Vec<Centroid> {
        match self {
            TDigest::Sorting(d) => d.centroids(),
            TDigest::Merging(d) => d.centroids(),
            TDigest::AvlTree(d) => d.summary.clone(),
            TDigest::Hybrid(h) => match (&mut h.merging, &mut h.sorting) {
                (Some(m), _) => m.centroids(),
                (None, Some(s)) => s.centroids(),
                (None, None) => unreachable!("a hybrid digest holds one of its two digests"),
            },
        }
    }

    pub fn min(&self) -> f64 {
        match self {
            TDigest::Sorting(d) => d.min,
            TDigest::Merging(d) => d.min,
            TDigest::AvlTree(d) => d.min,
            TDigest::Hybrid(h) => h.merging.as_ref().map(|m| m.min).or(h.sorting.as_ref().map(|s| s.min)).unwrap(),
        }
    }

    pub fn max(&self) -> f64 {
        match self {
            TDigest::Sorting(d) => d.max,
            TDigest::Merging(d) => d.max,
            TDigest::AvlTree(d) => d.max,
            TDigest::Hybrid(h) => h.merging.as_ref().map(|m| m.max).or(h.sorting.as_ref().map(|s| s.max)).unwrap(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorting_quantiles_interpolate_between_samples() {
        let mut d = TDigest::hybrid(100.0);
        for v in [28.0, 10.0, 22.0, 20.0] {
            d.add(v, 1).unwrap();
        }
        // the tsdb counter test's expectations
        let q: Vec<f64> = [0.01, 0.05, 0.25, 0.5, 0.75, 0.95, 0.99].iter().map(|&q| d.quantile(q).unwrap()).collect();
        let want = [10.3, 11.5, 17.5, 21.0, 23.5, 27.1, 27.82];
        for (a, b) in q.iter().zip(want) {
            assert!((a - b).abs() < 1e-9, "{a} vs {b}");
        }
        assert_eq!(d.cdf(20.0).unwrap(), dist_cdf(20.0, &[10.0, 20.0, 22.0, 28.0]));
    }

    #[test]
    fn hybrid_switches_to_merging_at_its_limit() {
        let mut d = TDigest::hybrid(10.0);
        for i in 0..199 {
            d.add(i as f64, 1).unwrap();
        }
        assert!(matches!(&d, TDigest::Hybrid(h) if h.merging.is_none()));
        d.add(199.0, 1).unwrap();
        assert!(matches!(&d, TDigest::Hybrid(h) if h.merging.is_some()));
        assert_eq!(d.size(), 200);
        let median = d.quantile(0.5).unwrap();
        assert!((median - 99.5).abs() < 2.0, "{median}");
        assert_eq!(d.quantile(0.0).unwrap(), 0.0);
        assert_eq!(d.quantile(1.0).unwrap(), 199.0);
    }

    #[test]
    fn merging_digest_bounds_its_centroids() {
        let mut d = TDigest::merging(100.0);
        for i in 0..100_000 {
            d.add(((i * 7919) % 100_000) as f64, 1).unwrap();
        }
        d.compress().unwrap();
        let n = d.centroids().len();
        assert!(n > 50 && n <= 210, "{n}");
        let p99 = d.quantile(0.99).unwrap();
        assert!((p99 - 99_000.0).abs() < 200.0, "{p99}");
        assert!(d.add(f64::NAN, 1).is_err());
    }

    #[test]
    fn avl_digest_keeps_small_samples_apart() {
        let mut d = TDigest::AvlTree(AvlTreeDigest::with_seed(100.0, 42));
        for v in [28.0, 10.0, 22.0, 20.0] {
            d.add(v, 1).unwrap();
        }
        assert_eq!(d.centroids().len(), 4);
        assert_eq!(d.quantile(0.5).unwrap(), 21.0);
    }

    #[test]
    fn java_random_matches_its_specification() {
        // new Random(42).nextInt(10) and nextDouble()
        let mut r = JavaRandom::new(42);
        assert_eq!(r.next_int(10), 0);
        let mut r = JavaRandom::new(42);
        assert_eq!(r.next_double(), 0.7275636800328681);
    }
}
