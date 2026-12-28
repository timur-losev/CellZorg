// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/java.math.txt
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The java.math classes of the Painless whitelist: the members a script
// reaches, bound to the JDK behaviour cr-java-math implements (clean-room
// from specs/jdk-math). BigInteger so far; BigDecimal, MathContext and
// RoundingMode are not bound yet, so a script naming them does not
// compile ("cannot resolve type").

use std::rc::Rc;

use cr_java_math::{BigInteger, Exception};

use crate::error::Cause;
use crate::lookup::Sig;
use crate::time::Obj;
use crate::types::{Prim, Ty, NUMBER, OBJECT, STRING};
use crate::value::Value;

pub const BIG_INTEGER: &str = "java.math.BigInteger";
const COMPARABLE: &str = "java.lang.Comparable";

pub fn resolve_class(name: &str) -> Option<&'static str> {
    match name {
        "BigInteger" | "java.math.BigInteger" => Some(BIG_INTEGER),
        _ => None,
    }
}

pub fn supertypes(class: &str) -> Option<&'static [&'static str]> {
    match class {
        BIG_INTEGER => Some(&[BIG_INTEGER, NUMBER, COMPARABLE, OBJECT]),
        _ => None,
    }
}

/// The whitelist holds the class whole
pub fn complete_class(class: &str) -> bool {
    class == BIG_INTEGER
}

fn big() -> Ty {
    Ty::class(BIG_INTEGER)
}

fn int() -> Ty {
    Ty::Prim(Prim::Int)
}

fn sig(params: Vec<Ty>, ret: Ty) -> Option<Sig> {
    Some(Sig { params, ret })
}

pub fn constructor(class: &str, arity: usize) -> Option<Sig> {
    match (class, arity) {
        (BIG_INTEGER, 1) => sig(vec![Ty::class(STRING)], Ty::Void),
        (BIG_INTEGER, 2) => sig(vec![Ty::class(STRING), int()], Ty::Void),
        _ => None,
    }
}

pub fn declared(class: &str, name: &str, arity: usize) -> Option<Sig> {
    if class != BIG_INTEGER {
        return None;
    }
    match (name, arity) {
        ("abs" | "negate" | "not", 0) => sig(vec![], big()),
        ("add" | "and" | "andNot" | "divide" | "gcd" | "max" | "min" | "mod" | "modInverse" | "multiply" | "or" | "remainder" | "subtract" | "xor", 1) => {
            sig(vec![big()], big())
        }
        ("modPow", 2) => sig(vec![big(), big()], big()),
        ("bitCount" | "bitLength" | "getLowestSetBit" | "intValueExact" | "signum" | "hashCode", 0) => sig(vec![], int()),
        ("byteValueExact", 0) => sig(vec![], Ty::Prim(Prim::Byte)),
        ("shortValueExact", 0) => sig(vec![], Ty::Prim(Prim::Short)),
        ("longValueExact", 0) => sig(vec![], Ty::Prim(Prim::Long)),
        ("clearBit" | "flipBit" | "setBit" | "pow" | "shiftLeft" | "shiftRight", 1) => sig(vec![int()], big()),
        ("testBit", 1) => sig(vec![int()], Ty::Prim(Prim::Boolean)),
        ("compareTo", 1) => sig(vec![big()], int()),
        ("divideAndRemainder", 1) => sig(vec![big()], Ty::class("java.math.BigInteger[]")),
        ("toByteArray", 0) => sig(vec![], Ty::class("byte[]")),
        ("toString", 1) => sig(vec![int()], Ty::class(STRING)),
        _ => None,
    }
}

pub fn static_method(class: &str, name: &str, arity: usize) -> Option<Sig> {
    match (class, name, arity) {
        (BIG_INTEGER, "valueOf", 1) => sig(vec![Ty::Prim(Prim::Long)], big()),
        _ => None,
    }
}

pub fn static_field(class: &str, name: &str) -> Option<(Ty, Value)> {
    let v = match (class, name) {
        (BIG_INTEGER, "ZERO") => BigInteger::zero(),
        (BIG_INTEGER, "ONE") => BigInteger::one(),
        (BIG_INTEGER, "TEN") => BigInteger::ten(),
        _ => return None,
    };
    Some((big(), value(v)))
}

pub fn call_static(class: &str, name: &str, args: &[Value]) -> Option<Result<Value, Cause>> {
    match (class, name, args) {
        (BIG_INTEGER, "valueOf", [v]) => Some(Ok(value(BigInteger::from_i64(v.as_i64().unwrap_or(0))))),
        _ => None,
    }
}

/// A BigInteger value
pub fn value(v: BigInteger) -> Value {
    Value::Obj(Obj::BigInteger(Rc::new(v)))
}

fn exception(e: Exception) -> Cause {
    let kind = match e {
        Exception::Arithmetic(_) => "arithmetic_exception",
        Exception::NumberFormat(_) => "number_format_exception",
    };
    Cause::new(kind, e.message().to_string())
}

fn null_argument(method: &str, position: usize) -> Cause {
    let message = cr_java_math::bigint::null_argument_message(method, position).unwrap_or("a null argument");
    Cause::new("null_pointer_exception", message.to_string())
}

/// new BigInteger(String) and new BigInteger(String, int)
pub fn construct(args: &[Value]) -> Result<Value, Cause> {
    let radix = args.get(1).map_or(10, |r| r.as_i32().unwrap_or(10));
    match &args[0] {
        Value::Null => Err(null_argument("<init>", 0)),
        s => BigInteger::parse(&s.to_java_string(), radix).map(value).map_err(exception),
    }
}

/// A BigInteger argument: null and other classes refused as the JDK does
fn arg<'a>(method: &str, args: &'a [Value], position: usize) -> Result<&'a BigInteger, Cause> {
    match &args[position] {
        Value::Obj(Obj::BigInteger(v)) => Ok(v),
        Value::Null => Err(null_argument(method, position)),
        other => Err(crate::value::class_cast(crate::value::jvm_cast_message(&other.class_name(), BIG_INTEGER))),
    }
}

fn int_arg(args: &[Value], position: usize) -> i32 {
    args[position].as_i32().unwrap_or(0)
}

pub fn call(this: &BigInteger, name: &str, args: &[Value]) -> Result<Value, Cause> {
    let big = |r: Result<BigInteger, Exception>| r.map(value).map_err(exception);
    Ok(match (name, args.len()) {
        ("abs", 0) => value(this.abs()),
        ("negate", 0) => value(this.negate()),
        ("not", 0) => value(this.not()),
        ("signum", 0) => Value::Int(this.signum()),
        ("add", 1) => return big(this.add(arg(name, args, 0)?)),
        ("subtract", 1) => return big(this.subtract(arg(name, args, 0)?)),
        ("multiply", 1) => return big(this.multiply(arg(name, args, 0)?)),
        ("divide", 1) => return big(this.divide(arg(name, args, 0)?)),
        ("remainder", 1) => return big(this.remainder(arg(name, args, 0)?)),
        ("divideAndRemainder", 1) => {
            let (q, r) = this.divide_and_remainder(arg(name, args, 0)?).map_err(exception)?;
            Value::RefArray(Rc::from(BIG_INTEGER), Rc::new(std::cell::RefCell::new(vec![value(q), value(r)])))
        }
        ("mod", 1) => return big(this.modulo(arg(name, args, 0)?)),
        ("modInverse", 1) => return big(this.mod_inverse(arg(name, args, 0)?)),
        ("modPow", 2) => {
            let exponent = arg(name, args, 0)?;
            return big(this.mod_pow(exponent, arg(name, args, 1)?));
        }
        ("gcd", 1) => value(this.gcd(arg(name, args, 0)?)),
        ("pow", 1) => return big(this.pow(int_arg(args, 0))),
        ("min", 1) => value(this.min(arg(name, args, 0)?)),
        ("max", 1) => value(this.max(arg(name, args, 0)?)),
        ("compareTo", 1) => Value::Int(this.compare_to(arg(name, args, 0)?)),
        ("and", 1) => value(this.and(arg(name, args, 0)?)),
        ("or", 1) => value(this.or(arg(name, args, 0)?)),
        ("xor", 1) => value(this.xor(arg(name, args, 0)?)),
        ("andNot", 1) => value(this.and_not(arg(name, args, 0)?)),
        ("shiftLeft", 1) => return big(this.shift_left(int_arg(args, 0))),
        ("shiftRight", 1) => return big(this.shift_right(int_arg(args, 0))),
        ("testBit", 1) => Value::Bool(this.test_bit(int_arg(args, 0)).map_err(exception)?),
        ("setBit", 1) => return big(this.set_bit(int_arg(args, 0))),
        ("clearBit", 1) => return big(this.clear_bit(int_arg(args, 0))),
        ("flipBit", 1) => return big(this.flip_bit(int_arg(args, 0))),
        ("bitCount", 0) => Value::Int(this.bit_count()),
        ("bitLength", 0) => Value::Int(this.bit_length()),
        ("getLowestSetBit", 0) => Value::Int(this.lowest_set_bit()),
        ("toByteArray", 0) => {
            let bytes = this.to_byte_array().into_iter().map(|b| Value::Byte(b as i8)).collect();
            Value::PrimArray(Prim::Byte, Rc::new(std::cell::RefCell::new(bytes)))
        }
        ("toString", 1) => Value::str(&this.to_string_radix(int_arg(args, 0))),
        ("hashCode", 0) => Value::Int(this.hash_code()),
        ("intValue", 0) => Value::Int(this.int_value()),
        ("longValue", 0) => Value::Long(this.long_value()),
        ("shortValue", 0) => Value::Short(this.int_value() as i16),
        ("byteValue", 0) => Value::Byte(this.int_value() as i8),
        ("floatValue", 0) => Value::Float(this.float_value()),
        ("doubleValue", 0) => Value::Double(this.double_value()),
        ("intValueExact", 0) => Value::Int(this.int_value_exact().map_err(exception)?),
        ("longValueExact", 0) => Value::Long(this.long_value_exact().map_err(exception)?),
        ("shortValueExact", 0) => Value::Short(this.short_value_exact().map_err(exception)?),
        ("byteValueExact", 0) => Value::Byte(this.byte_value_exact().map_err(exception)?),
        (n, a) => return Err(Cause::new("illegal_argument_exception", format!("dynamic method [{BIG_INTEGER}, {n}/{a}] not found"))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoBindings;

    impl crate::interp::Bindings for NoBindings {
        fn call(&self, _: usize, _: &[Value]) -> Result<Value, Cause> {
            unreachable!()
        }

        fn host_call(&self, _: u64, _: &str, _: &[Value]) -> Option<Result<Value, Cause>> {
            None
        }
    }

    fn run(script: &str) -> Result<Value, String> {
        let ctx = crate::compile::Context {
            return_type: Some(Ty::Def),
            globals: Vec::new(),
            bindings: Vec::new(),
            classes: Vec::new(),
            compile_time: Vec::new(),
        };
        let compiled = crate::compile(script, &ctx).map_err(|e| format!("{e:?}"))?;
        compiled.execute(&[], &NoBindings).map_err(|e| format!("{e:?}"))
    }

    #[test]
    fn big_integers_in_scripts() {
        assert_eq!(
            run("new BigInteger(\"12345678900000000000\").divide(new java.math.BigInteger(\"10000000000\")).longValueExact()").unwrap().to_java_string(),
            "1234567890"
        );
        assert_eq!(run("BigInteger.valueOf(255).toString(16)").unwrap().to_java_string(), "ff");
        assert_eq!(run("BigInteger.TEN.pow(30).toString()").unwrap().to_java_string(), "1000000000000000000000000000000");
        assert_eq!(run("def x = BigInteger.ONE.shiftLeft(64); return x.subtract(BigInteger.ONE).bitCount()").unwrap().to_java_string(), "64");
        assert_eq!(run("new BigInteger(\"7\").equals(new BigInteger(\"7\"))").unwrap().to_java_string(), "true");
        assert_eq!(run("new BigInteger(\"7\").equals(7L)").unwrap().to_java_string(), "false");
        assert_eq!(run("new BigInteger(\"-123456789012345678901234567890\").hashCode()").unwrap().to_java_string(), "-1915528825");
        let e = run("new BigInteger(\"9223372036854775808\").longValueExact()").unwrap_err();
        assert!(e.contains("BigInteger out of long range"), "{e}");
        let e = run("new BigInteger(\"0x10\")").unwrap_err();
        assert!(e.contains("For input string: \\\"x10\\\""), "{e}");
    }
}
