// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/script/field/SourceMapField.java
//   server/src/main/java/org/elasticsearch/script/field/WriteField.java
//   server/src/main/java/org/elasticsearch/script/field/NestedDocument.java
//   server/src/main/java/org/elasticsearch/common/util/Maps.java
//     (newHashMapWithExpectedSize: capacity)
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/org.elasticsearch.script.update.txt
//     (WriteField, NestedDocument)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The field API of the write scripts (WriteScript.field(path)): a path
// into the source map, resolved as SourceMapField does (each dotted
// segment through a map, and where one is no map the rest of the path as
// a single key), whose value is read, set, appended to, transformed,
// deduplicated, filtered, moved and removed; doc() and docs() reach the
// maps below it as NestedDocuments, each with fields of its own.
//
// A field resolves its container and leaf when it is made and again when
// it writes; between, it reads the container it resolved, as Java does.
// The root is the source as the script holds it now (ctx._source may be
// replaced) or a nested document's map.
//
// JVM artifacts: the MISSING sentinel is an Option; Supplier<Map> is a
// Root. iterator() and the loops over a field and its docs() walk the
// list live and fail fast, as the JDK's iterators do (iterator.rs).

use std::cell::RefCell;
use std::rc::Rc;

use crate::error::Cause;
use crate::lookup::Sig;
use crate::types::{Prim, Ty, OBJECT};
use crate::value::{JMap, Value};

pub const WRITE_FIELD: &str = "org.elasticsearch.script.field.WriteField";
/// the read-only field of ingest conditionals (WriteField's superclass)
pub const SOURCE_MAP_FIELD: &str = "org.elasticsearch.script.field.SourceMapField";
pub const NESTED_DOCUMENT: &str = "org.elasticsearch.script.field.NestedDocument";
/// the Iterable docs() returns (a lambda of WriteField)
pub const DOCS: &str = "org.elasticsearch.script.field.WriteField$$Lambda";
const ITERABLE: &str = "java.lang.Iterable";

type MapRef = Rc<RefCell<JMap>>;

/// Where a field's path starts: the script's source, as it is when the
/// field resolves, or a nested document's map
#[derive(Clone)]
pub enum Root {
    Source(Rc<RefCell<Value>>),
    Map(MapRef),
}

impl Root {
    fn get(&self) -> Result<MapRef, Cause> {
        match self {
            Root::Map(m) => Ok(m.clone()),
            Root::Source(cell) => match &*cell.borrow() {
                Value::Map(m) => Ok(m.clone()),
                other => Err(unsupported(format!("the field API over a [{}] source", other.class_name()))),
            },
        }
    }
}

/// A WriteField: its path and root, and the container and leaf the path
/// resolved to (no leaf: the path names nothing yet)
pub struct WriteField {
    path: RefCell<String>,
    root: RefCell<Root>,
    container: RefCell<Option<MapRef>>,
    leaf: RefCell<Option<String>>,
    /// a SourceMapField: read only, its list iterated unmodifiable
    read_only: bool,
}

impl std::fmt::Debug for WriteField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WriteField({})", self.path.borrow())
    }
}

/// A NestedDocument: the field it was reached through and its map
pub struct NestedDocument {
    parent: Rc<WriteField>,
    doc: MapRef,
}

impl std::fmt::Debug for NestedDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "NestedDocument({:?})", self.parent)
    }
}

/// What docs() iterates: the field's value when it was called
pub struct Docs {
    parent: Rc<WriteField>,
    value: Option<Value>,
}

impl std::fmt::Debug for Docs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Docs({:?})", self.parent)
    }
}

fn unsupported(what: String) -> Cause {
    Cause::new("unsupported_operation_exception", format!("{what} is not supported yet"))
}

fn illegal(message: String) -> Cause {
    Cause::new("illegal_argument_exception", message)
}

const WF: &str = "org.elasticsearch.server@9.6.0/org.elasticsearch.script.field.WriteField";

/// A frame of WriteField's: its method's, or an inner class's (`$2.next`)
fn wf_frame(f: &str) -> String {
    match f.starts_with('$') {
        true => format!("{WF}{f}"),
        false => format!("{WF}.{f}"),
    }
}

/// A cause thrown in WriteField at `frames` (method:line, innermost
/// first)
fn thrown(mut c: Cause, frames: &[&str]) -> Cause {
    c.frames = frames.iter().map(|f| wf_frame(f)).collect();
    c
}

/// A failure from below, passing through the caller's frame (the
/// causes without frames are this port's own errors)
fn through(mut c: Cause, frame: &str) -> Cause {
    if !c.frames.is_empty() {
        c.frames.push(format!("{WF}.{frame}"));
    }
    c
}

/// typeName: getClass().getName(), "null" for null
fn type_name(v: &Value) -> String {
    if v.is_null() {
        "null".to_string()
    } else {
        v.class_name()
    }
}

fn key(s: &str) -> Value {
    Value::str(s)
}

/// Map.getOrDefault(key, MISSING): None when the key is absent
fn lookup(container: &MapRef, leaf: &str) -> Option<Value> {
    container.borrow().get(&key(leaf)).cloned()
}

fn remove_key(container: &MapRef, leaf: &str) {
    let mut m = container.borrow_mut();
    if let Some(i) = m.position(&key(leaf)) {
        m.remove(i);
    }
}

/// new HashMap<>() as a nested document's map
fn new_map() -> MapRef {
    Rc::new(RefCell::new(JMap::hash(Vec::new())))
}

/// new ArrayList<>(n)
fn new_list(items: Vec<Value>) -> Rc<RefCell<Vec<Value>>> {
    Rc::new(RefCell::new(items))
}

/// String.split("\\.") as createDepth splits a path: the trailing empty
/// segments dropped (an empty path is one empty segment)
fn split_path(path: &str) -> Vec<String> {
    if path.is_empty() {
        return vec![String::new()];
    }
    let mut segments: Vec<String> = path.split('.').map(str::to_string).collect();
    while segments.last().is_some_and(String::is_empty) {
        segments.pop();
    }
    segments
}

impl WriteField {
    /// new WriteField(path, rootSupplier): resolved at once
    pub fn new(path: &str, root: Root) -> Result<Rc<WriteField>, Cause> {
        let f = WriteField {
            path: RefCell::new(path.to_string()),
            root: RefCell::new(root),
            container: RefCell::new(None),
            leaf: RefCell::new(None),
            read_only: false,
        };
        f.resolve_depth_flat()?;
        Ok(Rc::new(f))
    }

    /// The class the field is: WriteField, or SourceMapField read only
    pub fn class_name(&self) -> &'static str {
        if self.read_only {
            SOURCE_MAP_FIELD
        } else {
            WRITE_FIELD
        }
    }

    /// Whether a method is one the field's class has: for a read-only
    /// field, SourceMapField's read methods, Field's and Object's only
    pub fn has_method(&self, name: &str, arity: usize) -> bool {
        !self.read_only
            || matches!(
                (name, arity),
                ("exists" | "iterator" | "getName" | "isEmpty" | "size" | "hashCode" | "toString" | "getClass", 0) | ("get" | "hasValue" | "equals", 1) | ("get", 2)
            )
    }

    fn path(&self) -> String {
        self.path.borrow().clone()
    }

    /// The resolved container and leaf, when the path names a leaf
    fn resolved(&self) -> Option<(MapRef, String)> {
        let leaf = self.leaf.borrow().clone()?;
        let container = self.container.borrow().clone()?;
        Some((container, leaf))
    }

    /// The leaf's value (None: no leaf, or the key absent)
    pub(crate) fn current(&self) -> Option<Value> {
        let (container, leaf) = self.resolved()?;
        lookup(&container, &leaf)
    }

    /// SourceMapField.resolveDepthFlat
    pub(crate) fn resolve_depth_flat(&self) -> Result<(), Cause> {
        let mut container = self.root.borrow().get()?;
        let path = self.path();
        let mut last = 0;
        while let Some(i) = path[last..].find('.').map(|i| i + last) {
            let segment = &path[last..i];
            match lookup(&container, segment) {
                Some(Value::Map(m)) => {
                    container = m;
                    last = i + 1;
                }
                _ => {
                    // the rest of the segments as a single key
                    let rest = &path[last..];
                    let found = container.borrow().position(&key(rest)).is_some();
                    *self.leaf.borrow_mut() = found.then(|| rest.to_string());
                    *self.container.borrow_mut() = Some(container);
                    return Ok(());
                }
            }
        }
        *self.leaf.borrow_mut() = Some(path[last..].to_string());
        *self.container.borrow_mut() = Some(container);
        Ok(())
    }

    fn set_path(&self, path: String) {
        *self.path.borrow_mut() = path;
        *self.leaf.borrow_mut() = None;
        *self.container.borrow_mut() = None;
    }

    /// WriteField.setLeaf: resolved, else the maps of the path made
    fn set_leaf(&self) -> Result<(MapRef, String), Cause> {
        if self.leaf.borrow().is_none() {
            self.resolve_depth_flat()?;
        }
        if self.leaf.borrow().is_none() {
            self.create_depth().map_err(|c| through(c, "setLeaf(WriteField.java:490)"))?;
        }
        Ok(self.resolved().expect("a leaf"))
    }

    /// WriteField.createDepth
    fn create_depth(&self) -> Result<(), Cause> {
        let mut container = self.root.borrow().get()?;
        let segments = split_path(&self.path());
        let Some(last) = segments.last().cloned() else {
            return Err(thrown(Cause::new("array_index_out_of_bounds_exception", "Index -1 out of bounds for length 0"), &["createDepth(WriteField.java:519)"]));
        };
        for (i, segment) in segments[..segments.len() - 1].iter().enumerate() {
            match lookup(&container, segment) {
                Some(Value::Map(m)) => container = m,
                None => {
                    // Maps.newHashMapWithExpectedSize(4)
                    let next = Rc::new(RefCell::new(JMap::hash_with_capacity(6)));
                    container.borrow_mut().put(key(segment), Value::Map(next.clone()));
                    container = next;
                }
                Some(value) => {
                    let c = illegal(format!(
                        "Segment [{i}:'{segment}'] has value [{}] of type [{}]",
                        value.to_java_string(),
                        type_name(&value)
                    ));
                    return Err(thrown(c, &["createDepth(WriteField.java:515)"]));
                }
            }
        }
        *self.container.borrow_mut() = Some(container);
        *self.leaf.borrow_mut() = Some(last);
        Ok(())
    }

    pub fn exists(&self) -> bool {
        self.resolved().is_some_and(|(c, leaf)| c.borrow().position(&key(&leaf)).is_some())
    }

    pub fn size(&self) -> usize {
        match self.current() {
            None => 0,
            Some(Value::List(l)) => l.borrow().len(),
            Some(_) => 1,
        }
    }

    /// The values the field iterates: a list's elements, else the value
    pub fn values(&self) -> Vec<Value> {
        match self.current() {
            None => Vec::new(),
            Some(Value::List(l)) => l.borrow().clone(),
            Some(v) => vec![v],
        }
    }

    fn get_index(&self, index: i32, default: Value) -> Value {
        match self.current() {
            Some(Value::List(l)) => {
                let l = l.borrow();
                if index < l.len() as i32 {
                    // a negative index fails in ArrayList.get
                    return l.get(index as usize).cloned().unwrap_or(default);
                }
                default
            }
            Some(v) if index == 0 => v,
            _ => default,
        }
    }

    /// WriteField.remove()
    pub fn remove(&self) -> Result<(), Cause> {
        self.resolve_depth_flat()?;
        if let Some((container, leaf)) = self.resolved() {
            remove_key(&container, &leaf);
        }
        Ok(())
    }

    /// WriteField.set
    pub fn set(&self, value: Value) -> Result<(), Cause> {
        let (container, leaf) = self.set_leaf().map_err(|c| through(c, "set(WriteField.java:168)"))?;
        if let Value::Obj(crate::time::Obj::NestedDocument(doc)) = &value {
            let c = illegal(format!(
                "cannot set NestedDocument [{}] as path [{}]",
                Value::Map(doc.doc.clone()).to_java_string(),
                self.path()
            ));
            return Err(thrown(c, &["set(WriteField.java:170)"]));
        }
        container.borrow_mut().put(key(&leaf), value);
        Ok(())
    }

    /// WriteField.append: the value added to the leaf's list (a list made
    /// of a single value, or a new one)
    pub fn append(&self, value: Value) -> Result<(), Cause> {
        let (container, leaf) = self.set_leaf().map_err(|c| through(c, "append(WriteField.java:181)"))?;
        let list = match lookup(&container, &leaf) {
            None | Some(Value::Null) => new_list(Vec::new()),
            Some(Value::List(l)) => l,
            Some(v) => new_list(vec![v]),
        };
        if let Value::Obj(crate::time::Obj::NestedDocument(doc)) = &value {
            let mut c = thrown(
                illegal(format!(
                    "cannot append NestedDocument [{}] to path [{}]",
                    Value::Map(doc.doc.clone()).to_java_string(),
                    self.path()
                )),
                &["lambda$append$0(WriteField.java:194)"],
            );
            c.frames.push("java.base/java.util.HashMap.compute(HashMap.java:1350)".to_string());
            c.frames.push(format!("{WF}.append(WriteField.java:183)"));
            return Err(c);
        }
        list.borrow_mut().push(value);
        crate::iterator::modified(&list);
        container.borrow_mut().put(key(&leaf), Value::List(list));
        Ok(())
    }

    /// WriteField.deduplicate: a list's elements through a HashSet
    fn deduplicate(&self) {
        let Some(Value::List(l)) = self.current() else { return };
        let items = l.borrow().clone();
        // new HashSet<>(list): a HashMap of max((int) (size / .75f) + 1, 16)
        let capacity = ((items.len() as f32 / 0.75f32) as usize + 1).max(16);
        let mut set = JMap::hash_with_capacity(capacity);
        for item in items {
            if set.position(&item).is_none() {
                set.put(item, Value::Null);
            }
        }
        let unique: Vec<Value> = set.ordered().into_iter().map(|(k, _)| k).collect();
        // list.clear() then addAll
        *l.borrow_mut() = unique;
        crate::iterator::modified(&l);
    }

    /// WriteField.removeValue(index)
    fn remove_value(&self, index: i32) -> Result<(), Cause> {
        let Some((container, leaf)) = self.resolved() else { return Ok(()) };
        match lookup(&container, &leaf) {
            None => {}
            Some(Value::List(l)) => {
                let len = l.borrow().len();
                if index < len as i32 {
                    if index < 0 {
                        // ArrayList.remove(int): Objects.checkIndex
                        let mut c = Cause::new("index_out_of_bounds_exception", format!("Index {index} out of bounds for length {len}"));
                        c.frames = [
                            "jdk.internal.util.Preconditions.outOfBounds(Preconditions.java:100)",
                            "jdk.internal.util.Preconditions.outOfBoundsCheckIndex(Preconditions.java:106)",
                            "jdk.internal.util.Preconditions.checkIndex(Preconditions.java:302)",
                            "java.util.Objects.checkIndex(Objects.java:365)",
                            "java.util.ArrayList.remove(ArrayList.java:552)",
                        ]
                        .iter()
                        .map(|f| format!("java.base/{f}"))
                        .collect();
                        c.frames.push(format!("{WF}.removeValue(WriteField.java:299)"));
                        return Err(c);
                    }
                    l.borrow_mut().remove(index as usize);
                    crate::iterator::modified(&l);
                }
            }
            Some(_) if index == 0 => remove_key(&container, &leaf),
            Some(_) => {}
        }
        Ok(())
    }

    /// WriteField.remove(Object): the value (or list element) that is
    /// this very map
    fn remove_identity(&self, doc: &MapRef) {
        let Some((container, leaf)) = self.resolved() else { return };
        match lookup(&container, &leaf) {
            None => {}
            Some(Value::List(l)) => {
                let i = l.borrow().iter().position(|v| matches!(v, Value::Map(m) if Rc::ptr_eq(m, doc)));
                if let Some(i) = i {
                    l.borrow_mut().remove(i);
                    crate::iterator::modified(&l);
                }
            }
            Some(Value::Map(m)) if Rc::ptr_eq(&m, doc) => remove_key(&container, &leaf),
            Some(_) => {}
        }
    }

    /// WriteField.getDocsAsList: the leaf's maps as a list (a single map
    /// put into a new list in its place)
    fn docs_as_list(&self) -> Result<Option<Rc<RefCell<Vec<Value>>>>, Cause> {
        match self.current() {
            None => Ok(None),
            Some(Value::List(l)) => Ok(Some(l)),
            Some(Value::Map(m)) => {
                let docs = new_list(vec![Value::Map(m)]);
                self.set(Value::List(docs.clone()))?;
                Ok(Some(docs))
            }
            Some(v) => Err(thrown(
                Cause::new(
                    "illegal_state_exception",
                    format!(
                        "Unexpected value [{}] of type [{}] at path [{}], expected Map or List of Map",
                        v.to_java_string(),
                        type_name(&v),
                        self.path()
                    ),
                ),
                &["getDocsAsList(WriteField.java:400)"],
            )),
        }
    }
}

fn nested(parent: &Rc<WriteField>, doc: MapRef) -> Value {
    Value::Obj(crate::time::Obj::NestedDocument(Rc::new(NestedDocument { parent: parent.clone(), doc })))
}

/// An element of the leaf's list as the map a NestedDocument needs
fn as_doc(v: &Value) -> Result<MapRef, Cause> {
    match v {
        Value::Map(m) => Ok(m.clone()),
        other => Err(unsupported(format!("a nested document of a [{}] list element", type_name(other)))),
    }
}

/// WriteField.doc()
fn doc(this: &Rc<WriteField>) -> Result<Value, Cause> {
    let map = new_map();
    match this.docs_as_list().map_err(|c| through(c, "doc(WriteField.java:335)"))? {
        None => this.set(Value::Map(map.clone()))?,
        Some(docs) => {
            docs.borrow_mut().push(Value::Map(map.clone()));
            crate::iterator::modified(&docs);
        }
    }
    Ok(nested(this, map))
}

/// WriteField.doc(index)
fn doc_at(this: &Rc<WriteField>, index: i32) -> Result<Value, Cause> {
    let docs = match this.docs_as_list().map_err(|c| through(c, "doc(WriteField.java:353)"))? {
        Some(docs) => docs,
        None => {
            if index == 0 {
                let map = new_map();
                this.set(Value::Map(map.clone()))?;
                return Ok(nested(this, map));
            }
            let docs = new_list(Vec::new());
            this.set(Value::List(docs.clone()))?;
            docs
        }
    };
    let len = docs.borrow().len();
    if index < len as i32 {
        if index < 0 {
            return Err(Cause::new("index_out_of_bounds_exception", format!("Index {index} out of bounds for length {len}")));
        }
        let element = docs.borrow()[index as usize].clone();
        return Ok(nested(this, as_doc(&element)?));
    }
    for _ in len..index as usize {
        docs.borrow_mut().push(Value::Map(new_map()));
        crate::iterator::modified(&docs);
    }
    let map = new_map();
    docs.borrow_mut().push(Value::Map(map.clone()));
    crate::iterator::modified(&docs);
    Ok(nested(this, map))
}

/// WriteField.docs(): the Iterable over the value as it is now
fn docs(this: &Rc<WriteField>) -> Result<Value, Cause> {
    let value = this.current();
    match &value {
        None | Some(Value::Map(_)) | Some(Value::List(_)) => {}
        Some(v) => {
            let c = Cause::new(
                "illegal_state_exception",
                format!("Unexpected value [{}] of type [{}] at [{}] for docs()", v.to_java_string(), type_name(v), this.path()),
            );
            return Err(thrown(c, &["docs(WriteField.java:479)"]));
        }
    }
    Ok(Value::Obj(crate::time::Obj::NestedDocs(Rc::new(Docs { parent: this.clone(), value }))))
}

/// The NestedDocuments docs() iterates
pub fn docs_items(d: &Docs) -> Result<Vec<Value>, Cause> {
    let mut walk = docs_walker(d);
    let mut out = Vec::new();
    while let Some(v) = walk.step()? {
        out.push(v);
    }
    Ok(out)
}

/// How a for-each loop walks docs(): a single map's document, or a list's
/// through the list's own iterator
pub fn docs_walker(d: &Docs) -> crate::iterator::Walk {
    use crate::iterator::Walk;
    match &d.value {
        None => Walk::Items(Vec::new().into_iter()),
        Some(Value::Map(m)) => Walk::Items(vec![nested(&d.parent, m.clone())].into_iter()),
        Some(Value::List(l)) => Walk::docs(d.parent.clone(), l.clone()),
        Some(_) => unreachable!("checked when docs() was called"),
    }
}

/// The docs() iterator's next: the element a NestedDocument when it is a
/// map (`index` counting the ones before it)
pub fn docs_element(parent: &Rc<WriteField>, v: Value, index: usize) -> Result<Value, Cause> {
    match v {
        Value::Map(m) => Ok(nested(parent, m)),
        other => Err(thrown(
            Cause::new(
                "illegal_state_exception",
                format!(
                    "Unexpected value [{}] of type [{}] at [{}] and index [{index}] for docs() iterator",
                    other.to_java_string(),
                    type_name(&other),
                    parent.path()
                ),
            ),
            &["$2.next(WriteField.java:463)", "$2.next(WriteField.java:441)"],
        )),
    }
}

/// A ConcurrentModificationException out of the list docs() walks
pub fn docs_cme() -> Cause {
    let mut c = crate::iterator::list_next_cme();
    c.frames.push(wf_frame("$2.next(WriteField.java:453)"));
    c.frames.push(wf_frame("$2.next(WriteField.java:441)"));
    c
}

/// WriteField.move and overwrite: the value moved to another path (a
/// String) or field (a WriteField)
fn relocate(this: &Rc<WriteField>, name: &str, target: &Value) -> Result<Value, Cause> {
    let check_empty = name == "move";
    // the frames of move(Object) or overwrite(Object) dispatching to the
    // String (or WriteField) overload, and of move's call of overwrite
    let (dispatch_string, dispatch_field) = match check_empty {
        true => ("move(WriteField.java:69)", "move(WriteField.java:71)"),
        false => ("overwrite(WriteField.java:135)", "overwrite(WriteField.java:137)"),
    };
    let outer = |c: Cause, inner: &str, via_move: &str, dispatch: &str| {
        let c = through(c, inner);
        let c = if check_empty { through(c, via_move) } else { c };
        through(c, dispatch)
    };
    match target {
        Value::Str(path) => {
            if check_empty {
                let dest = WriteField::new(path, this.root.borrow().clone())?;
                if dest.size() != 0 {
                    let c = illegal(format!("Cannot move to non-empty destination [{path}]"));
                    return Err(thrown(c, &["move(WriteField.java:43)", dispatch_string]));
                }
            }
            let value = this.current();
            this.remove()?;
            this.set_path(path.to_string());
            match value {
                None => this.remove()?,
                Some(v) => {
                    this.set_leaf().map_err(|c| outer(c, "overwrite(WriteField.java:97)", "move(WriteField.java:45)", dispatch_string))?;
                    this.set(v)?;
                }
            }
        }
        Value::Obj(crate::time::Obj::WriteField(other)) => {
            if check_empty && other.size() != 0 {
                let c = illegal(format!("Cannot move to non-empty destination [{}]", other.path()));
                return Err(thrown(c, &["move(WriteField.java:56)", dispatch_field]));
            }
            let value = this.current();
            this.remove()?;
            this.set_path(other.path());
            *this.root.borrow_mut() = other.root.borrow().clone();
            match value {
                None => this.remove()?,
                Some(v) => {
                    this.set_leaf().map_err(|c| outer(c, "overwrite(WriteField.java:119)", "move(WriteField.java:58)", dispatch_field))?;
                    this.set(v)?;
                }
            }
            other.resolve_depth_flat()?;
        }
        other => {
            let c = illegal(format!(
                "Cannot call {name} with [{}], must be String or WriteField, not [{}]",
                other.to_java_string(),
                type_name(other)
            ));
            // the throw's last line, as the JVM reports a multi-line throw
            return Err(thrown(c, &[if check_empty { "move(WriteField.java:78)" } else { "overwrite(WriteField.java:144)" }]));
        }
    }
    Ok(Value::Obj(crate::time::Obj::WriteField(this.clone())))
}

pub fn resolve_class(name: &str) -> Option<&'static str> {
    match name {
        "WriteField" | WRITE_FIELD => Some(WRITE_FIELD),
        "SourceMapField" | SOURCE_MAP_FIELD => Some(SOURCE_MAP_FIELD),
        "NestedDocument" | NESTED_DOCUMENT => Some(NESTED_DOCUMENT),
        _ => None,
    }
}

pub fn supertypes(class: &str) -> Option<&'static [&'static str]> {
    Some(match class {
        WRITE_FIELD => &[WRITE_FIELD, SOURCE_MAP_FIELD, crate::lookup::FIELD, ITERABLE, OBJECT],
        SOURCE_MAP_FIELD => &[SOURCE_MAP_FIELD, crate::lookup::FIELD, ITERABLE, OBJECT],
        NESTED_DOCUMENT => &[NESTED_DOCUMENT, OBJECT],
        DOCS => &[DOCS, ITERABLE, OBJECT],
        _ => return None,
    })
}

pub fn declared(class: &str, name: &str, arity: usize) -> Option<Sig> {
    let s = |params: Vec<Ty>, ret: Ty| Some(Sig { params, ret });
    let field = || Ty::class(WRITE_FIELD);
    let boolean = || Ty::Prim(Prim::Boolean);
    let int = || Ty::Prim(Prim::Int);
    match (class, name, arity) {
        // processor_conditional.txt's SourceMapField
        (SOURCE_MAP_FIELD, "exists", 0) => s(vec![], boolean()),
        (SOURCE_MAP_FIELD, "iterator", 0) => s(vec![], Ty::class("java.util.Iterator")),
        (SOURCE_MAP_FIELD, "get", 1) => s(vec![Ty::Def], Ty::Def),
        (SOURCE_MAP_FIELD, "get", 2) => s(vec![int(), Ty::Def], Ty::Def),
        (SOURCE_MAP_FIELD, "hasValue", 1) => s(vec![Ty::class("java.util.function.Predicate")], boolean()),
        (WRITE_FIELD, "exists", 0) => s(vec![], boolean()),
        (WRITE_FIELD, "move" | "overwrite" | "set" | "append", 1) => s(vec![Ty::Def], field()),
        (WRITE_FIELD, "remove", 0) => s(vec![], Ty::Void),
        (WRITE_FIELD, "iterator", 0) => s(vec![], Ty::class("java.util.Iterator")),
        (WRITE_FIELD, "get", 1) => s(vec![Ty::Def], Ty::Def),
        (WRITE_FIELD, "get", 2) => s(vec![int(), Ty::Def], Ty::Def),
        (WRITE_FIELD, "hasValue", 1) => s(vec![Ty::class("java.util.function.Predicate")], boolean()),
        (WRITE_FIELD, "transform", 1) => s(vec![Ty::class("java.util.function.Function")], field()),
        (WRITE_FIELD, "deduplicate", 0) => s(vec![], field()),
        (WRITE_FIELD, "removeValuesIf", 1) => s(vec![Ty::class("java.util.function.Predicate")], field()),
        (WRITE_FIELD, "removeValue", 1) => s(vec![int()], field()),
        (WRITE_FIELD, "doc", 0) => s(vec![], Ty::class(NESTED_DOCUMENT)),
        (WRITE_FIELD, "doc", 1) => s(vec![int()], Ty::class(NESTED_DOCUMENT)),
        (WRITE_FIELD, "docs", 0) => s(vec![], Ty::class(ITERABLE)),
        (NESTED_DOCUMENT, "field", 1) => s(vec![Ty::class(crate::types::STRING)], field()),
        (NESTED_DOCUMENT, "fields", 1) => s(vec![Ty::class(crate::types::STRING)], Ty::class("java.util.stream.Stream")),
        (NESTED_DOCUMENT, "isEmpty" | "exists", 0) => s(vec![], boolean()),
        (NESTED_DOCUMENT, "size", 0) => s(vec![], int()),
        (NESTED_DOCUMENT, "remove", 0) => s(vec![], Ty::Void),
        _ => None,
    }
}

/// IngestConditionalScript.field(path): a read-only SourceMapField of the
/// document's source
pub fn source_map_field(path: &Value, source: Rc<RefCell<Value>>) -> Result<Value, Cause> {
    let field = source_field(path, source)?;
    let Value::Obj(crate::time::Obj::WriteField(mut f)) = field else { return Ok(field) };
    Rc::get_mut(&mut f).expect("a new field").read_only = true;
    Ok(Value::Obj(crate::time::Obj::WriteField(f)))
}

/// WriteScript.field(path): a field of the script's source
pub fn source_field(path: &Value, source: Rc<RefCell<Value>>) -> Result<Value, Cause> {
    match path {
        Value::Str(p) => WriteField::new(p, Root::Source(source)).map(|f| Value::Obj(crate::time::Obj::WriteField(f))),
        other => Err(unsupported(format!("field({}) with a [{}] path", other.to_java_string(), type_name(other)))),
    }
}

/// Def.lookupMethod's failure for a method the field's class lacks
pub fn not_found(this: &WriteField, name: &str, arity: usize) -> Cause {
    Cause::new("illegal_argument_exception", format!("dynamic method [{}, {name}/{arity}] not found", this.class_name()))
}

fn this_value(this: &Rc<WriteField>) -> Value {
    Value::Obj(crate::time::Obj::WriteField(this.clone()))
}

/// The methods without a function argument
pub fn call(this: &Rc<WriteField>, name: &str, args: &[Value]) -> Result<Value, Cause> {
    if !this.has_method(name, args.len()) {
        return Err(not_found(this, name, args.len()));
    }
    Ok(match (name, args.len()) {
        ("getName", 0) => Value::str(&this.path()),
        ("exists", 0) => Value::Bool(this.exists()),
        ("isEmpty", 0) => Value::Bool(this.size() == 0),
        ("size", 0) => Value::Int(this.size() as i32),
        ("get", 1) => this.current().unwrap_or_else(|| args[0].clone()),
        ("get", 2) => this.get_index(args[0].as_i32().unwrap_or(0), args[1].clone()),
        ("move" | "overwrite", 1) => return relocate(this, name, &args[0]),
        ("remove", 0) => {
            this.remove()?;
            Value::Null
        }
        ("set", 1) => {
            this.set(args[0].clone())?;
            this_value(this)
        }
        ("append", 1) => {
            this.append(args[0].clone())?;
            this_value(this)
        }
        ("deduplicate", 0) => {
            this.deduplicate();
            this_value(this)
        }
        ("removeValue", 1) => {
            this.remove_value(args[0].as_i32().unwrap_or(0))?;
            this_value(this)
        }
        ("doc", 0) => return doc(this),
        ("doc", 1) => return doc_at(this, args[0].as_i32().unwrap_or(0)),
        ("docs", 0) => return docs(this),
        // SourceMapField.iterator: an empty one, a single value's or the
        // list's own (WriteField.getListIterator), which can remove
        ("iterator", 0) => {
            let source = match this.current() {
                None => crate::iterator::Source::Empty,
                Some(Value::List(l)) => crate::iterator::Source::List(l),
                Some(v) => crate::iterator::Source::Single(v),
            };
            // SourceMapField's own: through Collections.unmodifiableList
            if this.read_only {
                crate::iterator::Iter::read_only_value(source)
            } else {
                crate::iterator::Iter::value(source)
            }
        }
        ("hashCode", 0) => Value::Int(Rc::as_ptr(this) as usize as i32),
        (n, a) => return Err(unsupported(format!("the method [{WRITE_FIELD}, {n}/{a}]"))),
    })
}

pub fn nested_call(this: &NestedDocument, name: &str, args: &[Value]) -> Result<Value, Cause> {
    Ok(match (name, args.len()) {
        ("field", 1) => match &args[0] {
            Value::Str(p) => Value::Obj(crate::time::Obj::WriteField(WriteField::new(p, Root::Map(this.doc.clone()))?)),
            other => return Err(unsupported(format!("field({}) with a [{}] path", other.to_java_string(), type_name(other)))),
        },
        ("fields", 1) => {
            let mut c = Cause::new("unsupported_operation_exception", "unimplemented");
            c.frames = vec!["org.elasticsearch.server@9.6.0/org.elasticsearch.script.field.NestedDocument.fields(NestedDocument.java:36)".to_string()];
            return Err(c);
        }
        ("isEmpty", 0) => Value::Bool(this.doc.borrow().is_empty()),
        ("size", 0) => Value::Int(this.doc.borrow().len() as i32),
        ("exists", 0) => Value::Bool(this.parent.exists()),
        ("remove", 0) => {
            this.parent.remove_identity(&this.doc);
            Value::Null
        }
        (n, a) => return Err(unsupported(format!("the method [{NESTED_DOCUMENT}, {n}/{a}]"))),
    })
}

pub fn docs_call(_: &Docs, name: &str, args: &[Value]) -> Result<Value, Cause> {
    Err(unsupported(format!("the method [{ITERABLE}, {name}/{}] of docs()", args.len())))
}

impl crate::interp::Interp<'_> {
    /// The methods given a function: hasValue, transform and
    /// removeValuesIf, each applying it to the value or each element
    pub(crate) fn write_field_functional(&mut self, this: &Rc<WriteField>, name: &str, args: Vec<Value>) -> Result<Value, Cause> {
        let f = args.last().cloned().unwrap_or(Value::Null);
        let test = |interp: &mut Self, v: Value| -> Result<bool, Cause> {
            let r = interp.call_lambda(&f, vec![v])?;
            Ok(matches!(crate::augmentation::functional_result(r, Prim::Boolean)?, Value::Bool(true)))
        };
        match (name, args.len()) {
            ("hasValue", 1) => {
                let Some(value) = this.current() else { return Ok(Value::Bool(false)) };
                match value {
                    Value::List(l) => {
                        let items = l.borrow().clone();
                        for item in items {
                            if test(self, item)? {
                                return Ok(Value::Bool(true));
                            }
                        }
                        Ok(Value::Bool(false))
                    }
                    v => Ok(Value::Bool(test(self, v)?)),
                }
            }
            ("transform", 1) => {
                let Some((container, leaf)) = this.resolved() else { return Ok(this_value(this)) };
                match lookup(&container, &leaf) {
                    None => {}
                    // List.replaceAll: each element replaced in turn
                    Some(Value::List(l)) => {
                        let len = l.borrow().len();
                        for i in 0..len {
                            let Some(item) = l.borrow().get(i).cloned() else { break };
                            let v = self.call_lambda(&f, vec![item])?;
                            if let Some(slot) = l.borrow_mut().get_mut(i) {
                                *slot = v;
                            }
                        }
                        // List.replaceAll
                        crate::iterator::modified(&l);
                    }
                    Some(v) => {
                        let v = self.call_lambda(&f, vec![v])?;
                        container.borrow_mut().put(key(&leaf), v);
                    }
                }
                Ok(this_value(this))
            }
            ("removeValuesIf", 1) => {
                let Some((container, leaf)) = this.resolved() else { return Ok(this_value(this)) };
                match lookup(&container, &leaf) {
                    None => {}
                    // ArrayList.removeIf: every element tested, then the
                    // ones that passed removed
                    Some(Value::List(l)) => {
                        let items = l.borrow().clone();
                        let mut keep = Vec::with_capacity(items.len());
                        for item in items {
                            if !test(self, item.clone())? {
                                keep.push(item);
                            }
                        }
                        // removeIf changes the list when it removes any
                        if keep.len() != l.borrow().len() {
                            *l.borrow_mut() = keep;
                            crate::iterator::modified(&l);
                        }
                    }
                    Some(v) => {
                        if test(self, v)? {
                            remove_key(&container, &leaf);
                        }
                    }
                }
                Ok(this_value(this))
            }
            (n, a) => Err(unsupported(format!("the method [{WRITE_FIELD}, {n}/{a}]"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(entries: Vec<(&str, Value)>) -> Rc<RefCell<Value>> {
        let m = JMap::hash(entries.into_iter().map(|(k, v)| (Value::str(k), v)).collect());
        Rc::new(RefCell::new(Value::Map(Rc::new(RefCell::new(m)))))
    }

    fn field(src: &Rc<RefCell<Value>>, path: &str) -> Rc<WriteField> {
        let Value::Obj(crate::time::Obj::WriteField(f)) = source_field(&Value::str(path), src.clone()).unwrap() else { panic!() };
        f
    }

    #[test]
    fn paths_resolve_through_maps_then_as_one_key() {
        let src = source(vec![("a.b", Value::Int(1))]);
        assert!(matches!(field(&src, "a.b").current(), Some(Value::Int(1))));
        field(&src, "x.y.z").set(Value::Int(5)).unwrap();
        assert!(matches!(field(&src, "x.y.z").current(), Some(Value::Int(5))));
        // "x.y" is a map: "x.y.q" resolves below it, absent
        assert!(field(&src, "x.y.q").current().is_none());
        field(&src, "s").set(Value::str("bar")).unwrap();
        let e = field(&src, "s.t").set(Value::Int(2)).unwrap_err();
        assert_eq!(e.reason.as_deref(), Some("Segment [0:'s'] has value [bar] of type [java.lang.String]"));
    }

    #[test]
    fn nested_documents_and_appends() {
        let src = source(vec![("foo", Value::str("bar"))]);
        let f = field(&src, "nest");
        let Value::Obj(crate::time::Obj::NestedDocument(d)) = doc(&f).unwrap() else { panic!() };
        nested_call(&d, "field", &[Value::str("bar")]).unwrap();
        let Value::Obj(crate::time::Obj::WriteField(bar)) = nested_call(&d, "field", &[Value::str("bar")]).unwrap() else { panic!() };
        bar.set(Value::Int(200)).unwrap();
        field(&src, "foo").append(Value::str("baz")).unwrap();
        assert_eq!(field(&src, "nest.bar").current().map(|v| v.to_java_string()).as_deref(), Some("200"));
        assert_eq!(field(&src, "foo").values().len(), 2);
        let e = relocate(&field(&src, "foo"), "move", &Value::str("nest")).unwrap_err();
        assert_eq!(e.reason.as_deref(), Some("Cannot move to non-empty destination [nest]"));
    }
}
