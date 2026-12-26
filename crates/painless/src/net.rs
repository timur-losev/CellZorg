// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/org.elasticsearch.net.txt
//   server/src/main/java/org/elasticsearch/script/field/IPAddress.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// IPAddress, the value an ip field's field API gives a script: built from
// an IP string literal (InetAddresses.forString, es-data's inet), printed
// as InetAddresses.toAddrString does. The class overrides neither equals
// nor hashCode: two addresses are equal only when they are the same object.

use std::rc::Rc;

use crate::error::Cause;
use crate::lookup::Sig;
use crate::types::{Prim, Ty, OBJECT, STRING};
use crate::value::Value;

pub const IP_ADDRESS: &str = "org.elasticsearch.script.field.IPAddress";

pub fn resolve_class(name: &str) -> Option<&'static str> {
    match name {
        "IPAddress" | "org.elasticsearch.script.field.IPAddress" => Some(IP_ADDRESS),
        _ => None,
    }
}

pub fn supertypes(class: &str) -> Option<&'static [&'static str]> {
    match class {
        IP_ADDRESS => Some(&[IP_ADDRESS, OBJECT]),
        _ => None,
    }
}

pub fn constructor(class: &str, arity: usize) -> Option<Sig> {
    match (class, arity) {
        (IP_ADDRESS, 1) => Some(Sig { params: vec![Ty::class(STRING)], ret: Ty::Void }),
        _ => None,
    }
}

pub fn declared(class: &str, name: &str, arity: usize) -> Option<Sig> {
    match (class, name, arity) {
        (IP_ADDRESS, "isV4" | "isV6", 0) => Some(Sig { params: Vec::new(), ret: Ty::Prim(Prim::Boolean) }),
        (IP_ADDRESS, "hashCode", 0) => Some(Sig { params: Vec::new(), ret: Ty::Prim(Prim::Int) }),
        _ => None,
    }
}

/// An address object, as the field API and the constructor make it
pub fn ip_value(addr: es_data::inet::Addr) -> Value {
    Value::Obj(crate::time::Obj::Ip(Rc::new(addr)))
}

/// new IPAddress(String)
pub fn construct(args: &[Value]) -> Result<Value, Cause> {
    match args {
        // InetAddresses.forString reads the string's bytes first
        [Value::Null] => Err(crate::value::npe("String.getBytes(java.nio.charset.Charset)", "ipString")),
        [text] => es_data::inet::for_string(&text.to_java_string())
            .map(ip_value)
            .map_err(|m| Cause::new("illegal_argument_exception", m)),
        _ => unreachable!("one constructor, of one argument"),
    }
}

pub fn to_java_string(addr: &es_data::inet::Addr) -> String {
    es_data::inet::to_addr_string(*addr)
}

pub fn call(this: &Rc<es_data::inet::Addr>, name: &str, args: &[Value]) -> Result<Value, Cause> {
    match (name, args.len()) {
        ("isV4", 0) => Ok(Value::Bool(matches!(**this, es_data::inet::Addr::V4(_)))),
        ("isV6", 0) => Ok(Value::Bool(matches!(**this, es_data::inet::Addr::V6(_)))),
        // Object.hashCode: the identity hash
        ("hashCode", 0) => Ok(Value::Int(Rc::as_ptr(this) as usize as i32)),
        (n, a) => Err(Cause::new("unsupported_operation_exception", format!("method [{IP_ADDRESS}, {n}/{a}] is not supported yet"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_parse_and_print_as_elasticsearch_does() {
        let Ok(Value::Obj(crate::time::Obj::Ip(a))) = construct(&[Value::str("2001:db8:0:0:0:0:2:1")]) else { panic!() };
        assert_eq!(to_java_string(&a), "2001:db8::2:1");
        assert!(matches!(call(&a, "isV6", &[]), Ok(Value::Bool(true))));
        let e = construct(&[Value::str("nope")]).unwrap_err();
        assert_eq!(e.reason.as_deref(), Some("'nope' is not an IP string literal."));
    }
}
