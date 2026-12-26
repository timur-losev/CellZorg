// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/lang-painless/src/main/resources/org/elasticsearch/painless/:
//   org.elasticsearch.script.ingest.txt, org.elasticsearch.script.update.txt,
//   org.elasticsearch.script.reindex.txt, org.elasticsearch.script.update_by_query.txt
//   (their org.elasticsearch.script.Metadata class)
// and server/src/main/java/org/elasticsearch/script/Metadata.java (the
//   signatures).
//
// The Metadata class the write and ingest scripts reach through
// metadata(): its name, so a script may declare `Metadata m`, and its
// methods, so `m.index` and `m.version = 5` resolve to getIndex and
// setVersion as Painless's getter and setter shortcuts do. The lookup is
// the union of the contexts' whitelists: a method a context's Metadata
// does not serve fails when it is called (the host refuses it), not when
// the script compiles.

use crate::lookup::Sig;
use crate::types::{Prim, Ty};

pub const METADATA: &str = "org.elasticsearch.script.Metadata";

const OBJECT: &str = "java.lang.Object";
const STRING: &str = "java.lang.String";

pub fn resolve_class(name: &str) -> Option<&'static str> {
    match name {
        "Metadata" | METADATA => Some(METADATA),
        _ => None,
    }
}

pub fn supertypes(class: &str) -> Option<&'static [&'static str]> {
    match class {
        METADATA => Some(&[METADATA, OBJECT]),
        _ => None,
    }
}

pub fn declared(class: &str, name: &str, arity: usize) -> Option<Sig> {
    if class != METADATA {
        return None;
    }
    let s = |params: Vec<Ty>, ret: Ty| Some(Sig { params, ret });
    let string = || Ty::class(STRING);
    match (name, arity) {
        ("getIndex" | "getId" | "getRouting" | "getVersionType" | "getOp", 0) => s(vec![], string()),
        ("setIndex" | "setId" | "setRouting" | "setVersionType" | "setOp", 1) => s(vec![string()], Ty::Void),
        ("getVersion", 0) => s(vec![], Ty::Prim(Prim::Long)),
        ("setVersion", 1) => s(vec![Ty::Prim(Prim::Long)], Ty::Void),
        ("isVersionInternal", 0) => s(vec![], Ty::Prim(Prim::Boolean)),
        ("setVersionToInternal", 0) => s(vec![], Ty::Void),
        ("getNow", 0) => s(vec![], Ty::class("java.time.ZonedDateTime")),
        _ => None,
    }
}
