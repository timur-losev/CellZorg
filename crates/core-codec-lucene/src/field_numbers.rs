// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/index/FieldInfos.java (FieldNumbers)
//   lucene/core/src/java/org/apache/lucene/index/IndexWriter.java (getFieldNumberMap)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The global field-number map of one IndexWriter: a field keeps the number
// it first received in this index for every later segment, so a segment
// that lacks some fields has gaps in its numbering (visible in .fnm and in
// every per-field file entry). A writer opened on an existing commit seeds
// the map from the committed segments' field infos, each field preferring
// the number it already has. New fields take the lowest unassigned number.
//
// Not carried over: the per-field schema consistency checks across segments
// (FieldProperties). Elasticsearch's mapping layer never produces two
// schemas for one field name, so the checks are unreachable from this port.

use std::collections::HashMap;

#[derive(Debug, Clone, Default)]
pub struct FieldNumbers {
    name_to_number: HashMap<String, i32>,
    number_to_name: HashMap<i32, String>,
    lowest_unassigned: i32,
    soft_deletes_field: Option<String>,
    /// IndexWriterConfig.getParentField
    parent_field: Option<String>,
}

impl FieldNumbers {
    pub fn new(soft_deletes_field: Option<&str>) -> Self {
        FieldNumbers {
            name_to_number: HashMap::new(),
            number_to_name: HashMap::new(),
            lowest_unassigned: -1,
            soft_deletes_field: soft_deletes_field.map(str::to_string),
            parent_field: None,
        }
    }

    /// FieldNumbers with IndexWriterConfig.getParentField.
    pub fn with_parent_field(mut self, parent_field: Option<&str>) -> Self {
        self.parent_field = parent_field.map(str::to_string);
        self
    }

    /// addOrGet: the field's global number, assigning one on first sight
    /// (`preferred` when it is free, else the lowest unassigned number).
    pub fn add_or_get(&mut self, name: &str, preferred: i32) -> i32 {
        if let Some(n) = self.name_to_number.get(name) {
            return *n;
        }
        let number = if preferred != -1 && !self.number_to_name.contains_key(&preferred) {
            preferred
        } else {
            loop {
                self.lowest_unassigned += 1;
                if !self.number_to_name.contains_key(&self.lowest_unassigned) {
                    break self.lowest_unassigned;
                }
            }
        };
        self.number_to_name.insert(number, name.to_string());
        self.name_to_number.insert(name.to_string(), number);
        number
    }

    /// verifyOrCreateDvOnlyField (fieldMustExist = false): a doc-values
    /// update registers its field before the update is buffered.
    pub fn verify_or_create_dv_only_field(&mut self, name: &str) {
        if !self.name_to_number.contains_key(name) {
            self.add_or_get(name, -1);
        }
    }

    pub fn number(&self, name: &str) -> Option<i32> {
        self.name_to_number.get(name).copied()
    }

    pub fn is_soft_deletes_field(&self, name: &str) -> bool {
        self.soft_deletes_field.as_deref() == Some(name)
    }

    pub fn soft_deletes_field(&self) -> Option<&str> {
        self.soft_deletes_field.as_deref()
    }

    pub fn is_parent_field(&self, name: &str) -> bool {
        self.parent_field.as_deref() == Some(name)
    }

    pub fn parent_field(&self) -> Option<&str> {
        self.parent_field.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_global_and_fill_gaps() {
        let mut n = FieldNumbers::new(Some("__soft_deletes"));
        // seeded from an existing segment with a gap at 1
        assert_eq!(n.add_or_get("_id", 0), 0);
        assert_eq!(n.add_or_get("t", 2), 2);
        // new fields take the lowest free number
        assert_eq!(n.add_or_get("x", -1), 1);
        assert_eq!(n.add_or_get("y", -1), 3);
        // known fields keep theirs
        assert_eq!(n.add_or_get("t", -1), 2);
        // a taken preferred number falls back to the lowest free one
        assert_eq!(n.add_or_get("z", 0), 4);
        n.verify_or_create_dv_only_field("__soft_deletes");
        assert_eq!(n.number("__soft_deletes"), Some(5));
        assert!(n.is_soft_deletes_field("__soft_deletes"));
    }
}
