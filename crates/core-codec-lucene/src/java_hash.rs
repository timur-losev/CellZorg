// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (reproduces the iteration order of java.util.HashMap and
// HashSet, a JVM behaviour that leaks into on-disk bytes: Lucene writes
// FieldInfo attribute maps, segment file sets and compound-file entry order
// from such collections, and ES renders some maps in that order)
//
// java.util.HashMap iterates its table bucket by bucket; a key's bucket is
// (h ^ (h >>> 16)) & (capacity - 1) with h = String.hashCode(), and keys
// sharing a bucket keep insertion order. The table starts at 16 buckets and
// doubles whenever the size exceeds 3/4 of the capacity. (Buckets that turn
// into trees after 8 collisions in a 64+ table are not modelled; maps that
// reach this code are far smaller.)

/// String.hashCode over UTF-16 code units.
pub fn string_hash_code(s: &str) -> i32 {
    let mut h: i32 = 0;
    for u in s.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(u as i32);
    }
    h
}

/// Indices of `keys` (distinct, in insertion order) in the order a
/// `new HashMap<>()` filled with them iterates.
pub fn hash_map_order(keys: &[&str]) -> Vec<usize> {
    let hashes: Vec<i32> = keys.iter().map(|k| string_hash_code(k)).collect();
    hash_code_order(&hashes)
}

/// Indices of distinct keys, given by their hashCode() in insertion order,
/// in the order a `new HashMap<>()` / `new HashSet<>()` filled with them
/// iterates.
pub fn hash_code_order(hashes: &[i32]) -> Vec<usize> {
    let mut capacity = 16usize;
    while hashes.len() * 4 > capacity * 3 {
        capacity *= 2;
    }
    let bucket = |h: i32| {
        let h = h as u32;
        (h ^ (h >> 16)) as usize & (capacity - 1)
    };
    let mut idx: Vec<usize> = (0..hashes.len()).collect();
    idx.sort_by_key(|&i| (bucket(hashes[i]), i));
    idx
}

/// Indices of `keys` (distinct, in insertion order) in the order a map
/// of Elasticsearch's Maps.newMapWithExpectedSize(keys.len()) filled with
/// them iterates: `new HashMap<>(capacity)` with capacity n + 1 below 2,
/// else n / 0.75 + 1, its table that rounded up to a power of two, never
/// resized.
pub fn expected_size_map_order(keys: &[&str]) -> Vec<usize> {
    let n = keys.len();
    let capacity = if n < 2 { n + 1 } else { (n as f64 / 0.75 + 1.0) as usize };
    // HashMap.tableSizeFor
    let table = capacity.max(1).next_power_of_two();
    let bucket = |k: &str| {
        let h = string_hash_code(k) as u32;
        (h ^ (h >> 16)) as usize & (table - 1)
    };
    let mut idx: Vec<usize> = (0..n).collect();
    idx.sort_by_key(|&i| (bucket(keys[i]), i));
    idx
}

/// Indices of `keys` (distinct, in the order they are added) in the order
/// a `new HashMap<>()` filled by computeIfAbsent iterates: a new key goes
/// to the head of its bucket (newNode(hash, key, v, first)), and the table
/// grows before an insertion that finds the size past the threshold (so
/// it ends one insertion later than with put).
pub fn compute_if_absent_order(keys: &[&str]) -> Vec<usize> {
    let hashes: Vec<i32> = keys.iter().map(|k| string_hash_code(k)).collect();
    compute_if_absent_hash_order(&hashes)
}

/// compute_if_absent_order of distinct keys given by their hashCode() (a
/// Long's, a Double's, a String's) in the order they are added.
pub fn compute_if_absent_hash_order(hashes: &[i32]) -> Vec<usize> {
    let mut capacity = 16usize;
    while hashes.len().saturating_sub(1) * 4 > capacity * 3 {
        capacity *= 2;
    }
    let bucket = |h: i32| {
        let h = h as u32;
        (h ^ (h >> 16)) as usize & (capacity - 1)
    };
    let mut idx: Vec<usize> = (0..hashes.len()).collect();
    idx.sort_by_key(|&i| (bucket(hashes[i]), std::cmp::Reverse(i)));
    idx
}

/// Indices of `keys` (distinct, in the source map's iteration order) in the
/// order `new HashMap<>(source)` iterates: JDK 19+ pre-sizes the table to
/// tableSizeFor(ceil(n / 0.75)) before inserting (the copy keeps fewer
/// buckets than a default map, so the order can differ from hash_map_order).
pub fn hash_map_copy_order(keys: &[&str]) -> Vec<usize> {
    if keys.is_empty() {
        return Vec::new();
    }
    let mut set = JavaHashSet::with_capacity((keys.len() as f64 / 0.75).ceil() as usize);
    for k in keys {
        set.insert(k);
    }
    set.iter().map(|k| keys.iter().position(|x| *x == k).expect("inserted key")).collect()
}

/// Indices of `keys` (distinct, in the order they are put) in the order a
/// map grown one `put` at a time on a fresh copy iterates, as
/// FieldInfo.putAttribute grows a field's attributes (`new
/// HashMap<>(attributes)`, then the put): the first put allocates the
/// default 16 buckets, every later copy is pre-sized for the map it copies,
/// so the table ends smaller than in a map filled in place (two attributes
/// end in 4 buckets, not 16).
pub fn put_attribute_order(keys: &[&str]) -> Vec<usize> {
    let mut order: Vec<usize> = Vec::new();
    for (i, k) in keys.iter().enumerate() {
        let mut set = if order.is_empty() {
            JavaHashSet::new()
        } else {
            JavaHashSet::with_capacity((order.len() as f64 / 0.75).ceil() as usize)
        };
        for &o in &order {
            set.insert(keys[o]);
        }
        set.insert(k);
        order = set
            .iter()
            .map(|x| if x == *k { i } else { *order.iter().find(|&&o| keys[o] == x).expect("copied key") })
            .collect();
    }
    order
}

/// Iteration-order model of a java.util.HashSet<String> (HashMap-backed).
/// Only the order is modelled: bucket by bucket, insertion order within a
/// bucket; a resize re-splits buckets preserving relative order, which is
/// the same as re-inserting in iteration order.
#[derive(Clone, Debug)]
pub struct JavaHashSet {
    capacity: usize,
    buckets: Vec<Vec<String>>,
    len: usize,
}

impl Default for JavaHashSet {
    fn default() -> Self {
        Self::new()
    }
}

impl JavaHashSet {
    /// `new HashSet<>()`: 16 buckets.
    pub fn new() -> Self {
        Self::with_table_size(16)
    }

    /// `new HashSet<>(int initialCapacity)`: tableSizeFor(initialCapacity).
    pub fn with_capacity(initial_capacity: usize) -> Self {
        Self::with_table_size(initial_capacity.max(1).next_power_of_two())
    }

    /// `new HashSet<>(Collection c)` as of JDK 19+ (ES bundles JDK 27):
    /// HashMap.newHashMap(max(c.size(), 12)), i.e. ceil(n / 0.75) slots
    /// rounded up to a power of two, then filled in c's iteration order.
    /// (Older JDKs sized it max(n/.75 + 1, 16), which differs at n = 12.)
    pub fn from_collection<'a>(items: impl IntoIterator<Item = &'a str>) -> Self {
        let items: Vec<&str> = items.into_iter().collect();
        let n = items.len().max(12) as f64;
        let mut set = Self::with_capacity((n / 0.75).ceil() as usize);
        for i in items {
            set.insert(i);
        }
        set
    }

    fn with_table_size(capacity: usize) -> Self {
        Self { capacity, buckets: vec![Vec::new(); capacity], len: 0 }
    }

    fn bucket(&self, k: &str) -> usize {
        let h = string_hash_code(k) as u32;
        (h ^ (h >> 16)) as usize & (self.capacity - 1)
    }

    pub fn insert(&mut self, k: &str) {
        let b = self.bucket(k);
        if self.buckets[b].iter().any(|x| x == k) {
            return;
        }
        self.buckets[b].push(k.to_string());
        self.len += 1;
        let bin_len = self.buckets[b].len();
        if bin_len > 8 {
            // HashMap.treeifyBin: resizes small tables instead of treeifying;
            // tree bins in 64+ tables iterate in an order not modelled here
            assert!(self.capacity < 64, "treeified HashMap bin: iteration order not modelled");
            self.resize();
        }
        if self.len > self.capacity * 3 / 4 {
            self.resize();
        }
    }

    /// `HashMap.computeIfAbsent` with this key: the table first grows when
    /// the size already exceeds the threshold (so a call for a present key
    /// can grow it), then an absent key goes to the head of its bucket,
    /// where put appends it to the tail.
    pub fn compute_if_absent(&mut self, k: &str) {
        if self.len > self.capacity * 3 / 4 {
            self.resize();
        }
        let b = self.bucket(k);
        if self.buckets[b].iter().any(|x| x == k) {
            return;
        }
        self.buckets[b].insert(0, k.to_string());
        self.len += 1;
        if self.buckets[b].len() >= 8 {
            // treeifyBin (binCount >= TREEIFY_THRESHOLD - 1): resizes small
            // tables instead of treeifying
            assert!(self.capacity < 64, "treeified HashMap bin: iteration order not modelled");
            self.resize();
        }
    }

    /// HashMap.putAll's growth into a table that exists: doubled while
    /// the incoming map's size exceeds the threshold (the puts that follow
    /// may grow it further).
    pub fn grow_for_put_all(&mut self, incoming: usize) {
        while incoming > self.capacity * 3 / 4 {
            self.resize();
        }
    }

    fn resize(&mut self) {
        let items = self.iter_owned();
        self.capacity *= 2;
        self.buckets = vec![Vec::new(); self.capacity];
        self.len = 0;
        for i in &items {
            let b = self.bucket(i);
            self.buckets[b].push(i.clone());
            self.len += 1;
        }
    }

    /// `new HashMap<>(Map m)` over this map's keys (JDK 19+): an empty
    /// source leaves the default 16 buckets; otherwise the table is
    /// pre-sized to tableSizeFor(ceil(n / 0.75)) and filled in this map's
    /// iteration order.
    pub fn copy_of_map(&self) -> JavaHashSet {
        let mut copy = if self.len == 0 {
            JavaHashSet::new()
        } else {
            JavaHashSet::with_capacity((self.len as f64 / 0.75).ceil() as usize)
        };
        for k in self.iter() {
            copy.insert(k);
        }
        copy
    }

    /// HashMap.remove: the others keep their places; the table never
    /// shrinks.
    pub fn remove(&mut self, k: &str) -> bool {
        let b = self.bucket(k);
        match self.buckets[b].iter().position(|x| x == k) {
            Some(i) => {
                self.buckets[b].remove(i);
                self.len -= 1;
                true
            }
            None => false,
        }
    }

    pub fn contains(&self, k: &str) -> bool {
        self.buckets[self.bucket(k)].iter().any(|x| x == k)
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.buckets.iter().flat_map(|b| b.iter().map(String::as_str))
    }

    fn iter_owned(&self) -> Vec<String> {
        self.iter().map(str::to_string).collect()
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn an_expected_size_map_sizes_its_table_from_the_size() {
        // two keys: a table of 4 buckets, not the default 16
        let keys = ["a", "e"];
        let four: Vec<usize> = keys.iter().map(|k| (super::string_hash_code(k) as usize) & 3).collect();
        let mut want = vec![0, 1];
        want.sort_by_key(|&i| (four[i], i));
        assert_eq!(super::expected_size_map_order(&keys), want);
    }
    #[test]
    fn put_attribute_copies_shrink_the_table() {
        // 16 buckets would put the suffix (bucket 3) before the format
        // (bucket 11); the copies end in 4 buckets, both keys in bucket 3
        let knn = ["PerFieldKnnVectorsFormat.format", "PerFieldKnnVectorsFormat.suffix"];
        assert_eq!(super::hash_map_order(&knn), vec![1, 0]);
        assert_eq!(super::put_attribute_order(&knn), vec![0, 1]);
        let four = [
            "PerFieldDocValuesFormat.format",
            "PerFieldDocValuesFormat.suffix",
            "PerFieldPostingsFormat.format",
            "PerFieldPostingsFormat.suffix",
        ];
        assert_eq!(super::put_attribute_order(&four), super::hash_map_order(&four));
    }

    use super::*;

    #[test]
    fn per_field_attribute_order() {
        // the order Lucene 10.5.2 writes a keyword field's attributes in
        let keys = [
            "PerFieldDocValuesFormat.format",
            "PerFieldDocValuesFormat.suffix",
            "PerFieldPostingsFormat.format",
            "PerFieldPostingsFormat.suffix",
        ];
        let order: Vec<&str> = hash_map_order(&keys).into_iter().map(|i| keys[i]).collect();
        assert_eq!(
            order,
            vec![
                "PerFieldPostingsFormat.format",
                "PerFieldDocValuesFormat.format",
                "PerFieldPostingsFormat.suffix",
                "PerFieldDocValuesFormat.suffix"
            ]
        );
        assert_eq!(string_hash_code("hello"), 99162322);
        assert_eq!(hash_map_order(&["b", "a", "c"]), vec![1, 0, 2]);
    }

    #[test]
    fn hash_set_capacity_semantics() {
        // "_0.nvm" and "_0.fnm" share bucket 63 of a 64-bucket table: the
        // earlier insertion iterates first
        let mut a = JavaHashSet::with_capacity(64);
        a.insert("_0.fnm");
        a.insert("_0.nvm");
        let order: Vec<&str> = a.iter().collect();
        assert_eq!(order, vec!["_0.fnm", "_0.nvm"]);
        // 12 items: both stay at 16 buckets on JDK 27 (checked against
        // `new HashSet<>(LinkedHashSet)` on the bundled JDK: same order)
        let names: Vec<String> = (0..12).map(|i| format!("_0_{i}.x")).collect();
        let mut d = JavaHashSet::new();
        for n in &names {
            d.insert(n);
        }
        let c = JavaHashSet::from_collection(names.iter().map(String::as_str));
        assert_eq!((d.capacity, c.capacity), (16, 16));
        let jdk = "_0_0.x _0_1.x _0_2.x _0_11.x _0_3.x _0_8.x _0_9.x _0_4.x _0_5.x _0_10.x _0_6.x _0_7.x";
        assert_eq!(c.iter().collect::<Vec<_>>().join(" "), jdk);
        assert_eq!(d.iter().collect::<Vec<_>>().join(" "), jdk);
        let c13 = JavaHashSet::from_collection(["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m"]);
        assert_eq!(c13.capacity, 32);
    }

    #[test]
    fn compute_if_absent_puts_new_keys_first_in_their_bucket() {
        // both keys in bucket 0: the later one iterates first
        let keys = ["composite_field.k10", "composite_field.k98", "composite_field.k11", "composite_field.k99"];
        assert_eq!(super::compute_if_absent_order(&keys), vec![1, 0, 3, 2]);
        assert_eq!(super::hash_map_order(&keys), vec![0, 1, 2, 3]);
    }

    #[test]
    fn hash_map_copy_presizes_the_table() {
        // two keys: a 4-bucket copy versus a 16-bucket default map
        let keys = ["PerFieldDocValuesFormat.format", "PerFieldDocValuesFormat.suffix"];
        let copy = hash_map_copy_order(&keys);
        let mut expect: Vec<usize> = vec![0, 1];
        let bucket = |k: &str| {
            let h = string_hash_code(k) as u32;
            (h ^ (h >> 16)) as usize & 3
        };
        expect.sort_by_key(|&i| (bucket(keys[i]), i));
        assert_eq!(copy, expect);
        assert!(hash_map_copy_order(&[]).is_empty());
    }

    #[test]
    fn map_copies_and_removals() {
        let names: Vec<String> = (0..13).map(|i| format!("t{i}")).collect();
        let mut m = JavaHashSet::new();
        for n in &names {
            m.insert(n);
        }
        assert_eq!(m.capacity, 32);
        // removing keeps the table; a copy of the 12 left pre-sizes to 16
        assert!(m.remove("t3") && !m.remove("t3") && !m.contains("t3"));
        assert_eq!(m.capacity, 32);
        let c = m.copy_of_map();
        assert_eq!((c.capacity, c.len()), (16, 12));
        let mut keys: Vec<&str> = m.iter().collect();
        let order = hash_map_copy_order(&keys);
        let expect: Vec<&str> = order.iter().map(|&i| keys[i]).collect();
        keys = c.iter().collect();
        assert_eq!(keys, expect);
        assert_eq!(JavaHashSet::new().copy_of_map().capacity, 16);
    }
}
