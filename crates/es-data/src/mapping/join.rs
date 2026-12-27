// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/parent-join/src/main/java/org/elasticsearch/join/mapper/:
//   ParentJoinFieldMapper.java (Builder: eager_global_ordinals, relations, meta;
//     checkObjectOrNested, checkRelationsConflicts, doXContentBody, doValidate)
//   ParentIdFieldMapper.java, Joiner.java (the relation maps, canMerge), Relations.java (parse)
//
// The `join` field: the relations of a parent-join (each parent with its
// children), and a `parent` field per parent (`<join>#<parent>`), where a
// parent document indexes its own id and a child document its parent's.

use serde_json::{Map, Value};

use super::{
    bool_param, builder_param, failed, iae, java_class_name, java_text, mpe, parse_meta, Echo, FieldMapping, LeafKind, MappingError,
    Pending,
};

pub const JOIN: &str = "join";
/// ParentIdFieldMapper.CONTENT_TYPE
pub const PARENT: &str = "parent";

/// Relations: a parent and its children (a HashSet's iteration order when
/// given as an array, else the one child)
#[derive(Clone, Debug, PartialEq)]
pub struct Relation {
    pub parent: String,
    pub children: Vec<String>,
}

/// The join field's own parameters and its parent id fields.
#[derive(Clone, Debug)]
pub struct Join {
    pub eager_global_ordinals: bool,
    pub relations: Vec<Relation>,
    /// a ParentIdFieldMapper per parent, in the order the HashMap keyed by
    /// their full paths iterates
    pub parent_ids: Vec<FieldMapping>,
}

impl Join {
    /// Joiner.parentsToChildren.get
    pub fn children_of(&self, parent: &str) -> Option<&[String]> {
        self.relations.iter().find(|r| r.parent == parent).map(|r| r.children.as_slice())
    }

    /// Joiner.childrenToParents.get
    pub fn parent_of(&self, child: &str) -> Option<&str> {
        self.relations.iter().find(|r| r.children.iter().any(|c| c == child)).map(|r| r.parent.as_str())
    }

    pub fn parent_type_exists(&self, ty: &str) -> bool {
        self.children_of(ty).is_some()
    }

    pub fn child_type_exists(&self, ty: &str) -> bool {
        self.parent_of(ty).is_some()
    }

    pub fn known_relation(&self, ty: &str) -> bool {
        self.parent_type_exists(ty) || self.child_type_exists(ty)
    }
}

/// Joiner.parentJoinField / childJoinField: `<join>#<parent>`
pub fn parent_id_field(join_field: &str, parent: &str) -> String {
    format!("{join_field}#{parent}")
}

fn hash_set_order(items: Vec<String>) -> Vec<String> {
    let mut unique: Vec<String> = Vec::new();
    for i in items {
        if !unique.contains(&i) {
            unique.push(i);
        }
    }
    let keys: Vec<&str> = unique.iter().map(String::as_str).collect();
    core_codec_lucene::java_hash::hash_map_order(&keys).into_iter().map(|i| unique[i].clone()).collect()
}

/// Relations.parse: XContentMapValues.nodeMapValue (an
/// ElasticsearchParseException, which Parameter.parse lets through), then
/// each entry's children (an array's strings, else the value's text,
/// Object.toString).
fn parse_relations(v: &Value) -> Result<Vec<Relation>, MappingError> {
    let Value::Object(map) = v else {
        return Err(failed("parse_exception", format!("relations should be a map but was of type: class {}", java_class_name(v))));
    };
    let mut out = Vec::new();
    for (parent, children) in map {
        let children = match children {
            Value::Array(items) => hash_set_order(items.iter().map(java_text).collect()),
            other => vec![java_text(other)],
        };
        out.push(Relation { parent: parent.clone(), children });
    }
    Ok(out)
}

/// The Joiner constructor's check: a child has one parent
fn check_single_parents(relations: &[Relation]) -> Result<(), String> {
    let mut seen: Vec<&str> = Vec::new();
    for r in relations {
        for c in &r.children {
            if seen.contains(&c.as_str()) {
                return Err(format!("[{c}] cannot have multiple parents"));
            }
            seen.push(c);
        }
    }
    Ok(())
}

fn parent_id_mapping(full: &str, eager_global_ordinals: bool, seq: u32) -> FieldMapping {
    FieldMapping {
        full_path: full.to_string(),
        kind: LeafKind::ParentId { eager_global_ordinals },
        index: true,
        doc_values: true,
        store: false,
        time_series_dimension: false,
        time_series_metric: None,
        multi_fields: Vec::new(),
        echo: Echo::default(),
        source_keep: None,
        copy_to: Vec::new(),
        seq,
        script: None,
    }
}

/// The parent id fields of `relations` (ParentJoinFieldMapper.Builder.build)
pub fn parent_id_fields(join_field: &str, relations: &[Relation], eager_global_ordinals: bool, seq: u32) -> Vec<FieldMapping> {
    let mut names: Vec<String> = Vec::new();
    for r in relations {
        let name = parent_id_field(join_field, &r.parent);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    hash_set_order(names).into_iter().map(|n| parent_id_mapping(&n, eager_global_ordinals, seq)).collect()
}

/// FieldMapper.Builder.parse with the join builder's parameters, then
/// build(): checkObjectOrNested and the Joiner's checks.
pub(super) fn parse(
    full: &str,
    name: &str,
    obj: &Map<String, Value>,
    in_multi_field: bool,
    pending: &mut Pending,
) -> Result<FieldMapping, MappingError> {
    let seq = pending.next_seq();
    let mut multi_fields = Vec::new();
    let mut source_keep = None;
    let mut copy_to = Vec::new();
    let mut eager = true;
    let mut relations = Vec::new();
    for (k, v) in obj {
        if builder_param(k, v, full, name, in_multi_field, &mut multi_fields, &mut source_keep, &mut copy_to, pending)? {
            continue;
        }
        let k = k.as_str();
        if !["eager_global_ordinals", "relations", "meta"].contains(&k) {
            return Err(mpe(format!("unknown parameter [{k}] on mapper [{name}] of type [{JOIN}]")));
        }
        if v.is_null() {
            return Err(mpe(format!("[{k}] on mapper [{name}] of type [{JOIN}] must not have a [null] value")));
        }
        match k {
            "eager_global_ordinals" => eager = bool_param(v, k)?,
            "relations" => relations = parse_relations(v)?,
            // validated, but not kept: doXContentBody leaves it out of
            // the mapping the index stores, so the index's field type
            // never sees it
            _ => drop(parse_meta(name, v)?),
        }
    }
    if !multi_fields.is_empty() {
        crate::header_warning::add_warning("Adding multifields to [join] mappers has no effect and will be forbidden in future");
    }
    // Builder.build: checkObjectOrNested (the join field sits at the root,
    // outside any multi-field), then the Joiner's checks
    let built = |pending: &mut Pending, m: String| {
        pending.build(if pending.update { MappingError::built("illegal_argument_exception", m) } else { iae(m) })
    };
    if full != name || in_multi_field {
        built(pending, format!("join field [{full}] cannot be added inside an object or in a multi-field"));
    } else if let Err(m) = check_single_parents(&relations) {
        built(pending, m);
    }
    let parent_ids = parent_id_fields(full, &relations, eager, seq);
    Ok(FieldMapping {
        full_path: full.to_string(),
        kind: LeafKind::Join(Box::new(Join { eager_global_ordinals: eager, relations, parent_ids })),
        index: true,
        doc_values: true,
        store: false,
        time_series_dimension: false,
        time_series_metric: None,
        // the multi-fields of a join field have no effect
        multi_fields: Vec::new(),
        echo: Echo::default(),
        source_keep,
        copy_to,
        seq,
        script: None,
    })
}

/// ParentJoinFieldMapper.doValidate: at most one join field (they all sit
/// at the root), named in the order of MappingLookup's field name set
pub fn more_than_one_join_field(m: &super::Mapping) -> Option<String> {
    let names: Vec<&str> = m
        .root
        .properties
        .iter()
        .filter_map(|(_, mapper)| match mapper {
            super::Mapper::Leaf(f) if matches!(f.kind, LeafKind::Join(_)) => Some(f.full_path.as_str()),
            _ => None,
        })
        .collect();
    if names.len() < 2 {
        return None;
    }
    let ordered: Vec<&str> = core_codec_lucene::java_hash::hash_map_order(&names).into_iter().map(|i| names[i]).collect();
    Some(format!("Only one [parent-join] field can be defined per index, got [{}]", ordered.join(", ")))
}

/// ParentJoinFieldMapper.doXContentBody: type, eager_global_ordinals and
/// the relations (one child as a string, several as an array), nothing
/// else.
pub fn render(j: &Join) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("type".into(), JOIN.into());
    out.insert("eager_global_ordinals".into(), j.eager_global_ordinals.into());
    let mut rel = Map::new();
    for r in &j.relations {
        let v = match r.children.as_slice() {
            [one] => Value::String(one.clone()),
            many => Value::Array(many.iter().map(|c| Value::String(c.clone())).collect()),
        };
        rel.insert(r.parent.clone(), v);
    }
    out.insert("relations".into(), Value::Object(rel));
    out
}

/// checkRelationsConflicts (Joiner.canMerge): the conflicts of merging
/// `incoming` relations into `existing` ones, in canMerge's order
pub fn relation_conflicts(existing: &Join, incoming: &Join) -> Vec<String> {
    let mut out = Vec::new();
    let mut add = |s: String| out.push(format!("Conflict in parameter [relations]: {s}"));
    // the HashMap key sets of the two joiners
    let parents = |j: &Join| hash_set_order(j.relations.iter().map(|r| r.parent.clone()).collect());
    let children = |j: &Join| hash_set_order(j.relations.iter().flat_map(|r| r.children.iter().cloned()).collect());
    for p in parents(existing) {
        if !incoming.parent_type_exists(&p) {
            add(format!("Cannot remove parent [{p}]"));
        }
    }
    for c in children(existing) {
        if !incoming.child_type_exists(&c) {
            add(format!("Cannot remove child [{c}]"));
        }
    }
    for p in parents(incoming) {
        if existing.child_type_exists(&p) && !existing.parent_type_exists(&p) {
            add(format!("Cannot create parent [{p}] from an existing child"));
        }
    }
    for c in children(incoming) {
        if existing.child_type_exists(&c) && existing.parent_of(&c) != incoming.parent_of(&c) {
            add(format!("Cannot change parent of [{c}]"));
        }
        if existing.parent_type_exists(&c) && existing.parent_of(&c) != incoming.parent_of(&c) {
            add(format!("Cannot create child [{c}] from an existing root"));
        }
    }
    // Parameter.mergeValue: a refused merge, then the values themselves
    // (Objects.toString of the lists of Relations records)
    if !out.is_empty() {
        out.push(format!(
            "Cannot update parameter [relations] from [{}] to [{}]",
            relations_to_string(&existing.relations),
            relations_to_string(&incoming.relations)
        ));
    }
    out
}

/// List.toString of Relations records (their children a Set)
fn relations_to_string(relations: &[Relation]) -> String {
    let each: Vec<String> =
        relations.iter().map(|r| format!("Relations[parent={}, children=[{}]]", r.parent, r.children.join(", "))).collect();
    format!("[{}]", each.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapping::{Mapper, Mapping};
    use serde_json::json;

    fn join_of(m: &Mapping) -> Join {
        match m.lookup("j").map(|f| &f.kind) {
            Some(LeafKind::Join(j)) => (**j).clone(),
            other => panic!("not a join field: {other:?}"),
        }
    }

    #[test]
    fn relations_and_parent_id_fields() {
        let m = Mapping::parse(&json!({"properties": {"j": {"type": "join", "relations": {"p": ["c1", "c2"], "c1": "g"}}}})).unwrap();
        let j = join_of(&m);
        assert!(j.eager_global_ordinals);
        assert_eq!(j.parent_of("g"), Some("c1"));
        assert_eq!(j.parent_of("c2"), Some("p"));
        assert!(j.parent_type_exists("c1") && j.child_type_exists("c1") && !j.known_relation("x"));
        let names: Vec<&str> = j.parent_ids.iter().map(|f| f.full_path.as_str()).collect();
        assert!(names.contains(&"j#p") && names.contains(&"j#c1") && names.len() == 2);
        assert!(m.lookup("j#p").is_some());
        assert!(matches!(m.root.properties.get("j"), Some(Mapper::Leaf(_))));
        assert_eq!(more_than_one_join_field(&m), None);
        let two = Mapping::parse(&json!({"properties": {"j": {"type": "join"}, "k": {"type": "join"}}})).unwrap();
        assert!(more_than_one_join_field(&two).unwrap().starts_with("Only one [parent-join] field can be defined per index, got ["));
    }

    #[test]
    fn misplaced_or_conflicting_relations_are_refused() {
        let e = Mapping::parse(&json!({"properties": {"o": {"properties": {"j": {"type": "join"}}}}})).unwrap_err();
        assert!(e.reason.contains("join field [o.j] cannot be added inside an object or in a multi-field"), "{e:?}");
        let e = Mapping::parse(&json!({"properties": {"j": {"type": "join", "relations": {"a": "b", "c": "b"}}}})).unwrap_err();
        assert!(e.reason.contains("[b] cannot have multiple parents"), "{e:?}");
    }

    #[test]
    fn relation_merges_report_conflicts() {
        let a = Join { eager_global_ordinals: true, relations: vec![Relation { parent: "p".into(), children: vec!["c".into()] }], parent_ids: vec![] };
        let b = Join { eager_global_ordinals: true, relations: vec![Relation { parent: "q".into(), children: vec!["c".into()] }], parent_ids: vec![] };
        assert_eq!(
            relation_conflicts(&a, &b),
            vec![
                "Conflict in parameter [relations]: Cannot remove parent [p]".to_string(),
                "Conflict in parameter [relations]: Cannot change parent of [c]".to_string(),
                "Cannot update parameter [relations] from [[Relations[parent=p, children=[c]]]] to [[Relations[parent=q, children=[c]]]]"
                    .to_string()
            ]
        );
        assert!(relation_conflicts(&a, &a).is_empty());
    }
}
