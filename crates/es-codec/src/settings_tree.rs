// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/common/settings/Settings.java
//     (getAsStructuredMap, processSetting, convertMapsToArrays, fromXContent)
//   server/src/main/java/org/elasticsearch/common/util/Maps.java (newMapWithExpectedSize, capacity)
//   server/src/main/java/org/elasticsearch/common/Numbers.java (isPositiveNumeric)
//
// The nested layout of a Settings instance, as Settings.toXContent writes
// it without flat_settings (responses and the gateway's template
// documents alike). Settings keep a sorted map of flat keys; the nested
// layout splits keys at each '.', building every level as a
// java.util.HashMap created for two entries, so members come out in
// HashMap iteration order (modelled by JavaHashSet), and a level whose keys
// are exactly 0..n-1 turns into an array. A null value (a setting given as
// null, kept by templates to unset it) prints as null.

use std::collections::{BTreeMap, HashMap};

use core_codec_lucene::java_hash::JavaHashSet;

use crate::index_metadata::SettingValue;

/// A level of the structured map, members in the order they print.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingsNode {
    Value(Option<SettingValue>),
    Map(Vec<(String, SettingsNode)>),
    Array(Vec<SettingsNode>),
}

/// Settings.getAsStructuredMap over flat keys (sorted, as Settings keeps
/// them); the members of the top level.
pub fn structured<'a>(settings: impl IntoIterator<Item = (&'a String, Option<&'a SettingValue>)>) -> Vec<(String, SettingsNode)> {
    let mut map = JMap::new();
    for (k, v) in settings {
        process_setting(&mut map, "", k, Node::Value(v.cloned()));
    }
    for k in map.ordered_keys() {
        if let Some(Node::Map(_)) = map.vals.get(&k) {
            let Some(Node::Map(m)) = map.vals.remove(&k) else { unreachable!() };
            map.vals.insert(k, convert_maps_to_arrays(m));
        }
    }
    map.into_members()
}

/// Settings.fromXContent's flattening of a nested settings object:
/// dotted keys, arrays as lists, null kept as a null value. Returns None
/// for a structure Settings would refuse (an array holding objects or
/// arrays).
pub fn flatten(v: &serde_json::Value) -> Option<BTreeMap<String, Option<SettingValue>>> {
    fn walk(prefix: &str, v: &serde_json::Value, out: &mut BTreeMap<String, Option<SettingValue>>) -> Option<()> {
        use serde_json::Value;
        let scalar = |v: &Value| match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            Value::Bool(b) => Some(b.to_string()),
            _ => None,
        };
        match v {
            Value::Object(m) => {
                for (k, x) in m {
                    let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                    walk(&key, x, out)?;
                }
            }
            Value::Null => {
                out.insert(prefix.to_string(), None);
            }
            Value::Array(items) => {
                let list = items.iter().map(scalar).collect::<Option<Vec<_>>>()?;
                out.insert(prefix.to_string(), Some(SettingValue::List(list)));
            }
            other => {
                out.insert(prefix.to_string(), Some(SettingValue::Str(scalar(other)?)));
            }
        }
        Some(())
    }
    let mut out = BTreeMap::new();
    walk("", v, &mut out)?;
    Some(out)
}

#[derive(Clone, Debug)]
enum Node {
    Value(Option<SettingValue>),
    Map(JMap),
    Array(Vec<Node>),
}

impl Node {
    fn into_tree(self) -> SettingsNode {
        match self {
            Node::Value(v) => SettingsNode::Value(v),
            Node::Map(m) => SettingsNode::Map(m.into_members()),
            Node::Array(items) => SettingsNode::Array(items.into_iter().map(Node::into_tree).collect()),
        }
    }
}

/// java.util.HashMap<String, Object>: values by key, iteration order from
/// the bucket model. Keys are never removed here.
#[derive(Clone, Debug)]
struct JMap {
    keys: JavaHashSet,
    vals: HashMap<String, Node>,
}

impl JMap {
    /// Maps.newMapWithExpectedSize(2): new HashMap<>(capacity(2)).
    fn new() -> JMap {
        JMap { keys: JavaHashSet::with_capacity(capacity(2)), vals: HashMap::new() }
    }

    /// HashMap.put: a new key takes its bucket position; an existing key
    /// keeps its position and gets the new value.
    fn put(&mut self, k: String, v: Node) {
        self.keys.insert(&k);
        self.vals.insert(k, v);
    }

    fn ordered_keys(&self) -> Vec<String> {
        self.keys.iter().map(str::to_string).collect()
    }

    fn into_members(mut self) -> Vec<(String, SettingsNode)> {
        let keys = self.ordered_keys();
        keys.into_iter()
            .map(|k| {
                let v = self.vals.remove(&k).expect("key of the map");
                (k, v.into_tree())
            })
            .collect()
    }
}

/// Maps.capacity(expectedSize)
fn capacity(expected: usize) -> usize {
    if expected < 2 {
        expected + 1
    } else {
        (expected as f64 / 0.75 + 1.0) as usize
    }
}

/// Settings.processSetting
fn process_setting(map: &mut JMap, prefix: &str, setting: &str, value: Node) {
    match setting.find('.') {
        None => {
            let key = format!("{prefix}{setting}");
            // a value where a map is stored: the map's entries move to
            // dotted keys
            if let Some(Node::Map(inner)) = map.vals.get(&key).cloned() {
                for k in inner.ordered_keys() {
                    map.put(format!("{key}.{k}"), inner.vals[&k].clone());
                }
            }
            map.put(key, value);
        }
        Some(i) => {
            let (key, rest) = (&setting[..i], &setting[i + 1..]);
            let full = format!("{prefix}{key}");
            match map.vals.get_mut(&full) {
                None => {
                    let mut inner = JMap::new();
                    process_setting(&mut inner, "", rest, value);
                    map.put(full, Node::Map(inner));
                }
                Some(Node::Map(inner)) => process_setting(inner, "", rest, value),
                // a map where a value is stored: fall back to dotted keys
                Some(_) => process_setting(map, &format!("{full}."), rest, value),
            }
        }
    }
}

/// Settings.convertMapsToArrays: a level whose keys are exactly "0".."n-1"
/// becomes a list; nested levels are converted either way.
fn convert_maps_to_arrays(mut map: JMap) -> Node {
    if map.vals.is_empty() {
        return Node::Map(map);
    }
    let mut is_array = true;
    let mut max_index: i64 = -1;
    for k in map.ordered_keys() {
        if is_array {
            // Numbers.isPositiveNumeric, then Integer.parseInt ("" fails)
            match (k.bytes().all(|b| b.is_ascii_digit()), k.parse::<i32>()) {
                (true, Ok(index)) => max_index = max_index.max(index as i64),
                _ => is_array = false,
            }
        }
        if let Some(Node::Map(_)) = map.vals.get(&k) {
            let Some(Node::Map(inner)) = map.vals.remove(&k) else { unreachable!() };
            map.vals.insert(k, convert_maps_to_arrays(inner));
        }
    }
    if is_array && max_index + 1 == map.vals.len() as i64 {
        let mut items = Vec::new();
        for i in 0..=max_index {
            match map.vals.get(&i.to_string()) {
                Some(v) => items.push(v.clone()),
                None => return Node::Map(map),
            }
        }
        return Node::Array(items);
    }
    Node::Map(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nulls_and_arrays() {
        let mut s: BTreeMap<String, Option<SettingValue>> = BTreeMap::new();
        s.insert("index.number_of_shards".into(), None);
        s.insert("index.a.0".into(), Some(SettingValue::Str("x".into())));
        s.insert("index.a.1".into(), Some(SettingValue::Str("y".into())));
        let tree = structured(s.iter().map(|(k, v)| (k, v.as_ref())));
        let SettingsNode::Map(index) = &tree[0].1 else { panic!() };
        assert!(index.contains(&("number_of_shards".to_string(), SettingsNode::Value(None))));
        assert!(index.iter().any(|(k, v)| k == "a" && matches!(v, SettingsNode::Array(items) if items.len() == 2)));
        let flat = flatten(&serde_json::json!({"index": {"number_of_shards": null, "a": ["x", 1]}})).unwrap();
        assert_eq!(flat["index.number_of_shards"], None);
        assert_eq!(flat["index.a"], Some(SettingValue::List(vec!["x".into(), "1".into()])));
        assert!(flatten(&serde_json::json!({"a": [{}]})).is_none());
    }
}
