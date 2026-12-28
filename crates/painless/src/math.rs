// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/java.math.txt
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The java.math classes of the Painless whitelist: BigInteger, BigDecimal,
// MathContext and RoundingMode, with the members a script reaches, bound
// to the JDK behaviour cr-java-math implements (clean-room from
// specs/jdk-math). Whitelist resolution is by name and arity, so
// BigDecimal.valueOf always takes a double.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use cr_java_math::{BigDecimal, BigInteger, Exception, MathContext, RoundingMode};

use crate::error::Cause;
use crate::lookup::Sig;
use crate::time::Obj;
use crate::types::{Prim, Ty, NUMBER, OBJECT, STRING};
use crate::value::Value;

pub const BIG_INTEGER: &str = "java.math.BigInteger";
pub const BIG_DECIMAL: &str = "java.math.BigDecimal";
pub const MATH_CONTEXT: &str = "java.math.MathContext";
pub const ROUNDING_MODE: &str = "java.math.RoundingMode";
const COMPARABLE: &str = "java.lang.Comparable";
const ENUM: &str = "java.lang.Enum";

pub fn resolve_class(name: &str) -> Option<&'static str> {
    match name {
        "BigInteger" | "java.math.BigInteger" => Some(BIG_INTEGER),
        "BigDecimal" | "java.math.BigDecimal" => Some(BIG_DECIMAL),
        "MathContext" | "java.math.MathContext" => Some(MATH_CONTEXT),
        "RoundingMode" | "java.math.RoundingMode" => Some(ROUNDING_MODE),
        _ => None,
    }
}

pub fn supertypes(class: &str) -> Option<&'static [&'static str]> {
    match class {
        BIG_INTEGER => Some(&[BIG_INTEGER, NUMBER, COMPARABLE, OBJECT]),
        BIG_DECIMAL => Some(&[BIG_DECIMAL, NUMBER, COMPARABLE, OBJECT]),
        MATH_CONTEXT => Some(&[MATH_CONTEXT, OBJECT]),
        ROUNDING_MODE => Some(&[ROUNDING_MODE, ENUM, COMPARABLE, OBJECT]),
        _ => None,
    }
}

/// The whitelist holds these classes whole
pub fn complete_class(class: &str) -> bool {
    matches!(class, BIG_INTEGER | BIG_DECIMAL | MATH_CONTEXT | ROUNDING_MODE)
}

/// A java.math constant (a static field), as the compiled script keeps it
#[derive(Clone, Debug, PartialEq)]
pub enum Constant {
    BigInteger(Arc<BigInteger>),
    BigDecimal(Arc<BigDecimal>),
    Context(MathContext),
    Mode(RoundingMode),
}

impl Constant {
    pub fn value(&self) -> Value {
        match self {
            Constant::BigInteger(v) => value((**v).clone()),
            Constant::BigDecimal(v) => decimal((**v).clone()),
            Constant::Context(c) => Value::Obj(Obj::MathContext(*c)),
            Constant::Mode(m) => Value::Obj(Obj::RoundingMode(*m)),
        }
    }

    pub fn of(v: &Value) -> Option<Constant> {
        Some(match v {
            Value::Obj(Obj::BigInteger(v)) => Constant::BigInteger(Arc::new((**v).clone())),
            Value::Obj(Obj::BigDecimal(v)) => Constant::BigDecimal(Arc::new((**v).clone())),
            Value::Obj(Obj::MathContext(c)) => Constant::Context(*c),
            Value::Obj(Obj::RoundingMode(m)) => Constant::Mode(*m),
            _ => return None,
        })
    }
}

fn class(name: &str) -> Ty {
    Ty::class(name)
}

fn int() -> Ty {
    Ty::Prim(Prim::Int)
}

fn sig(params: Vec<Ty>, ret: Ty) -> Option<Sig> {
    Some(Sig { params, ret })
}

pub fn constructor(class_name: &str, arity: usize) -> Option<Sig> {
    match (class_name, arity) {
        (BIG_INTEGER, 1) | (BIG_DECIMAL, 1) => sig(vec![class(STRING)], Ty::Void),
        (BIG_INTEGER, 2) => sig(vec![class(STRING), int()], Ty::Void),
        (BIG_DECIMAL, 2) => sig(vec![class(STRING), class(MATH_CONTEXT)], Ty::Void),
        (MATH_CONTEXT, 1) => sig(vec![int()], Ty::Void),
        (MATH_CONTEXT, 2) => sig(vec![int(), class(ROUNDING_MODE)], Ty::Void),
        _ => None,
    }
}

pub fn declared(class_name: &str, name: &str, arity: usize) -> Option<Sig> {
    match class_name {
        BIG_INTEGER => integer_declared(name, arity),
        BIG_DECIMAL => decimal_declared(name, arity),
        MATH_CONTEXT => match (name, arity) {
            ("getPrecision" | "hashCode", 0) => sig(vec![], int()),
            ("getRoundingMode", 0) => sig(vec![], class(ROUNDING_MODE)),
            _ => None,
        },
        ROUNDING_MODE => match (name, arity) {
            ("compareTo", 1) => sig(vec![class(ENUM)], int()),
            ("hashCode", 0) => sig(vec![], int()),
            _ => None,
        },
        _ => None,
    }
}

fn integer_declared(name: &str, arity: usize) -> Option<Sig> {
    let big = || class(BIG_INTEGER);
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
        ("divideAndRemainder", 1) => sig(vec![big()], class("java.math.BigInteger[]")),
        ("toByteArray", 0) => sig(vec![], class("byte[]")),
        ("toString", 1) => sig(vec![int()], class(STRING)),
        _ => None,
    }
}

fn decimal_declared(name: &str, arity: usize) -> Option<Sig> {
    let dec = || class(BIG_DECIMAL);
    let mc = || class(MATH_CONTEXT);
    match (name, arity) {
        ("abs" | "negate" | "plus" | "stripTrailingZeros" | "ulp", 0) => sig(vec![], dec()),
        ("abs" | "negate" | "plus" | "round", 1) => sig(vec![mc()], dec()),
        ("add" | "subtract" | "multiply" | "divide" | "divideToIntegralValue" | "remainder" | "max" | "min", 1) => sig(vec![dec()], dec()),
        ("add" | "subtract" | "multiply" | "divide" | "divideToIntegralValue" | "remainder", 2) => sig(vec![dec(), mc()], dec()),
        ("divideAndRemainder", 1) => sig(vec![dec()], class("java.math.BigDecimal[]")),
        ("divideAndRemainder", 2) => sig(vec![dec(), mc()], class("java.math.BigDecimal[]")),
        ("compareTo", 1) => sig(vec![dec()], int()),
        ("movePointLeft" | "movePointRight" | "scaleByPowerOfTen" | "setScale" | "pow", 1) => sig(vec![int()], dec()),
        ("setScale", 2) => sig(vec![int(), class(ROUNDING_MODE)], dec()),
        ("pow", 2) => sig(vec![int(), mc()], dec()),
        ("precision" | "scale" | "signum" | "intValueExact" | "hashCode", 0) => sig(vec![], int()),
        ("byteValueExact", 0) => sig(vec![], Ty::Prim(Prim::Byte)),
        ("shortValueExact", 0) => sig(vec![], Ty::Prim(Prim::Short)),
        ("longValueExact", 0) => sig(vec![], Ty::Prim(Prim::Long)),
        ("toBigInteger" | "toBigIntegerExact", 0) => sig(vec![], class(BIG_INTEGER)),
        ("toEngineeringString" | "toPlainString", 0) => sig(vec![], class(STRING)),
        _ => None,
    }
}

pub fn static_method(class_name: &str, name: &str, arity: usize) -> Option<Sig> {
    match (class_name, name, arity) {
        (BIG_INTEGER, "valueOf", 1) => sig(vec![Ty::Prim(Prim::Long)], class(BIG_INTEGER)),
        (BIG_DECIMAL, "valueOf", 1) => sig(vec![Ty::Prim(Prim::Double)], class(BIG_DECIMAL)),
        (ROUNDING_MODE, "valueOf", 1) => sig(vec![class(STRING)], class(ROUNDING_MODE)),
        (ROUNDING_MODE, "values", 0) => sig(vec![], class("java.math.RoundingMode[]")),
        _ => None,
    }
}

pub fn static_field(class_name: &str, name: &str) -> Option<(Ty, Value)> {
    let v = match (class_name, name) {
        (BIG_INTEGER, "ZERO") => value(BigInteger::zero()),
        (BIG_INTEGER, "ONE") => value(BigInteger::one()),
        (BIG_INTEGER, "TEN") => value(BigInteger::ten()),
        (BIG_DECIMAL, "ZERO") => decimal(BigDecimal::zero()),
        (BIG_DECIMAL, "ONE") => decimal(BigDecimal::one()),
        (BIG_DECIMAL, "TEN") => decimal(BigDecimal::ten()),
        (MATH_CONTEXT, "UNLIMITED") => Value::Obj(Obj::MathContext(MathContext::UNLIMITED)),
        (MATH_CONTEXT, "DECIMAL32") => Value::Obj(Obj::MathContext(MathContext::DECIMAL32)),
        (MATH_CONTEXT, "DECIMAL64") => Value::Obj(Obj::MathContext(MathContext::DECIMAL64)),
        (MATH_CONTEXT, "DECIMAL128") => Value::Obj(Obj::MathContext(MathContext::DECIMAL128)),
        (ROUNDING_MODE, n) => Value::Obj(Obj::RoundingMode(RoundingMode::value_of(n).ok()?)),
        _ => return None,
    };
    Some((class(class_name), v))
}

pub fn call_static(class_name: &str, name: &str, args: &[Value]) -> Option<Result<Value, Cause>> {
    Some(match (class_name, name, args) {
        (BIG_INTEGER, "valueOf", [v]) => Ok(value(BigInteger::from_i64(v.as_i64().unwrap_or(0)))),
        (BIG_DECIMAL, "valueOf", [v]) => {
            let d = v.as_f64().unwrap_or(0.0);
            BigDecimal::value_of_double(d, &Value::Double(d).to_java_string()).map(decimal).map_err(exception)
        }
        (ROUNDING_MODE, "valueOf", [Value::Null]) => Err(npe(cr_java_math::context::NULL_NAME)),
        (ROUNDING_MODE, "valueOf", [v]) => RoundingMode::value_of(&v.to_java_string()).map(mode).map_err(exception),
        (ROUNDING_MODE, "values", []) => {
            let modes = RoundingMode::VALUES.iter().map(|&m| mode(m)).collect();
            Ok(Value::RefArray(Rc::from(ROUNDING_MODE), Rc::new(RefCell::new(modes))))
        }
        _ => return None,
    })
}

/// A BigInteger value
pub fn value(v: BigInteger) -> Value {
    Value::Obj(Obj::BigInteger(Rc::new(v)))
}

/// A BigDecimal value
pub fn decimal(v: BigDecimal) -> Value {
    Value::Obj(Obj::BigDecimal(Rc::new(v)))
}

fn mode(m: RoundingMode) -> Value {
    Value::Obj(Obj::RoundingMode(m))
}

fn exception(e: Exception) -> Cause {
    let kind = match e {
        Exception::Arithmetic(_) => "arithmetic_exception",
        Exception::NumberFormat(_) | Exception::NumberFormatNull => "number_format_exception",
        Exception::IllegalArgument(_) => "illegal_argument_exception",
        Exception::OutOfMemory(_) => "out_of_memory_error",
    };
    match e.message() {
        Some(m) => Cause::new(kind, m),
        None => Cause::null_reason(kind),
    }
}

fn npe(message: &str) -> Cause {
    Cause::new("null_pointer_exception", message)
}

fn cast(from: &Value, to: &str) -> Cause {
    crate::value::class_cast(crate::value::jvm_cast_message(&from.class_name(), to))
}

/// The constructors: BigInteger(String[, int]), BigDecimal(String[,
/// MathContext]) and MathContext(int[, RoundingMode])
pub fn construct(class_name: &str, args: &[Value]) -> Result<Value, Cause> {
    match class_name {
        BIG_INTEGER => {
            let radix = args.get(1).map_or(10, |r| r.as_i32().unwrap_or(10));
            match &args[0] {
                Value::Null => Err(npe(cr_java_math::bigint::null_argument_message("<init>", 0).unwrap_or_default())),
                s => BigInteger::parse(&s.to_java_string(), radix).map(value).map_err(exception),
            }
        }
        BIG_DECIMAL => {
            let text = match &args[0] {
                Value::Null => return Err(npe(cr_java_math::bigdec::null_argument_message("<init>", false).unwrap_or_default())),
                s => s.to_java_string(),
            };
            let units: Vec<u16> = text.encode_utf16().collect();
            let (u, scale) = BigDecimal::parse_parts_utf16(&units).map_err(exception)?;
            let mc = match args.get(1) {
                None => MathContext::UNLIMITED,
                Some(_) => context_arg(args, 1)?,
            };
            BigDecimal::from_parsed(u, scale, &mc).map(decimal).map_err(exception)
        }
        MATH_CONTEXT => {
            let precision = args[0].as_i32().unwrap_or(0);
            let m = match args.get(1) {
                None => RoundingMode::HalfUp,
                Some(Value::Obj(Obj::RoundingMode(m))) => *m,
                Some(Value::Null) => {
                    // the precision is checked first
                    MathContext::new(precision, RoundingMode::HalfUp).map_err(exception)?;
                    return Err(npe(cr_java_math::context::NULL_MODE));
                }
                Some(other) => return Err(cast(other, ROUNDING_MODE)),
            };
            MathContext::new(precision, m).map(|c| Value::Obj(Obj::MathContext(c))).map_err(exception)
        }
        other => unreachable!("no java.math constructor of [{other}]"),
    }
}

/// A BigInteger argument: null and other classes refused as the JDK does
fn integer_arg<'a>(method: &str, args: &'a [Value], position: usize) -> Result<&'a BigInteger, Cause> {
    match &args[position] {
        Value::Obj(Obj::BigInteger(v)) => Ok(v),
        Value::Null => Err(npe(cr_java_math::bigint::null_argument_message(method, position).unwrap_or("a null argument"))),
        other => Err(cast(other, BIG_INTEGER)),
    }
}

/// A BigDecimal argument of a method, `with_context` for its MathContext
/// overload
fn decimal_arg<'a>(method: &str, args: &'a [Value], with_context: bool) -> Result<&'a BigDecimal, Cause> {
    match &args[0] {
        Value::Obj(Obj::BigDecimal(v)) => Ok(v),
        Value::Null => Err(npe(cr_java_math::bigdec::null_argument_message(method, with_context).unwrap_or("a null argument"))),
        other => Err(cast(other, BIG_DECIMAL)),
    }
}

fn context_arg(args: &[Value], position: usize) -> Result<MathContext, Cause> {
    match &args[position] {
        Value::Obj(Obj::MathContext(c)) => Ok(*c),
        Value::Null => Err(npe(cr_java_math::bigdec::NULL_CONTEXT)),
        other => Err(cast(other, MATH_CONTEXT)),
    }
}

fn int_arg(args: &[Value], position: usize) -> i32 {
    args[position].as_i32().unwrap_or(0)
}

fn not_found(class_name: &str, name: &str, arity: usize) -> Cause {
    Cause::new("illegal_argument_exception", format!("dynamic method [{class_name}, {name}/{arity}] not found"))
}

/// A method of a BigInteger
pub fn call(this: &BigInteger, name: &str, args: &[Value]) -> Result<Value, Cause> {
    let big = |r: Result<BigInteger, Exception>| r.map(value).map_err(exception);
    let arg = |position: usize| integer_arg(name, args, position);
    Ok(match (name, args.len()) {
        ("abs", 0) => value(this.abs()),
        ("negate", 0) => value(this.negate()),
        ("not", 0) => value(this.not()),
        ("signum", 0) => Value::Int(this.signum()),
        ("add", 1) => return big(this.add(arg(0)?)),
        ("subtract", 1) => return big(this.subtract(arg(0)?)),
        ("multiply", 1) => return big(this.multiply(arg(0)?)),
        ("divide", 1) => return big(this.divide(arg(0)?)),
        ("remainder", 1) => return big(this.remainder(arg(0)?)),
        ("divideAndRemainder", 1) => {
            let (q, r) = this.divide_and_remainder(arg(0)?).map_err(exception)?;
            Value::RefArray(Rc::from(BIG_INTEGER), Rc::new(RefCell::new(vec![value(q), value(r)])))
        }
        ("mod", 1) => return big(this.modulo(arg(0)?)),
        ("modInverse", 1) => return big(this.mod_inverse(arg(0)?)),
        ("modPow", 2) => {
            let exponent = arg(0)?;
            return big(this.mod_pow(exponent, arg(1)?));
        }
        ("gcd", 1) => value(this.gcd(arg(0)?)),
        ("pow", 1) => return big(this.pow(int_arg(args, 0))),
        ("min", 1) => value(this.min(arg(0)?)),
        ("max", 1) => value(this.max(arg(0)?)),
        ("compareTo", 1) => Value::Int(this.compare_to(arg(0)?)),
        ("and", 1) => value(this.and(arg(0)?)),
        ("or", 1) => value(this.or(arg(0)?)),
        ("xor", 1) => value(this.xor(arg(0)?)),
        ("andNot", 1) => value(this.and_not(arg(0)?)),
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
            Value::PrimArray(Prim::Byte, Rc::new(RefCell::new(bytes)))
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
        (n, a) => return Err(not_found(BIG_INTEGER, n, a)),
    })
}

/// A method of a BigDecimal
pub fn decimal_call(this: &BigDecimal, name: &str, args: &[Value]) -> Result<Value, Cause> {
    let dec = |r: Result<BigDecimal, Exception>| r.map(decimal).map_err(exception);
    let pair = |r: Result<(BigDecimal, BigDecimal), Exception>| {
        let (q, r) = r.map_err(exception)?;
        Ok(Value::RefArray(Rc::from(BIG_DECIMAL), Rc::new(RefCell::new(vec![decimal(q), decimal(r)]))))
    };
    // a method's (BigDecimal, MathContext) overload: the context read first
    let with_context = || -> Result<(MathContext, &BigDecimal), Cause> {
        let mc = context_arg(args, 1)?;
        Ok((mc, decimal_arg(name, args, true)?))
    };
    let arg = || decimal_arg(name, args, false);
    Ok(match (name, args.len()) {
        ("abs", 0) => decimal(this.abs()),
        ("negate", 0) => decimal(this.negate()),
        ("plus", 0) => decimal(this.clone()),
        ("abs", 1) => return dec(this.abs_mc(&context_arg(args, 0)?)),
        ("negate", 1) => return dec(this.negate_mc(&context_arg(args, 0)?)),
        ("plus" | "round", 1) => return dec(this.round(&context_arg(args, 0)?)),
        ("add", 1) => return dec(this.add(arg()?)),
        ("subtract", 1) => return dec(this.subtract(arg()?)),
        ("multiply", 1) => return dec(this.multiply(arg()?)),
        ("divide", 1) => return dec(this.divide(arg()?)),
        ("divideToIntegralValue", 1) => return dec(this.divide_to_integral_value(arg()?)),
        ("remainder", 1) => return dec(this.remainder(arg()?)),
        ("divideAndRemainder", 1) => return pair(this.divide_and_remainder(arg()?)),
        ("add", 2) => {
            let (mc, v) = with_context()?;
            return dec(this.add_mc(v, &mc));
        }
        ("subtract", 2) => {
            let (mc, v) = with_context()?;
            return dec(this.subtract_mc(v, &mc));
        }
        ("multiply", 2) => {
            let (mc, v) = with_context()?;
            return dec(this.multiply_mc(v, &mc));
        }
        ("divide", 2) => {
            let (mc, v) = with_context()?;
            return dec(this.divide_mc(v, &mc));
        }
        ("divideToIntegralValue", 2) => {
            let (mc, v) = with_context()?;
            return dec(this.divide_to_integral_value_mc(v, &mc));
        }
        ("remainder", 2) => {
            let (mc, v) = with_context()?;
            return dec(this.remainder_mc(v, &mc));
        }
        ("divideAndRemainder", 2) => {
            let (mc, v) = with_context()?;
            return pair(this.divide_and_remainder_mc(v, &mc));
        }
        ("max", 1) => decimal(this.max(arg()?)),
        ("min", 1) => decimal(this.min(arg()?)),
        ("compareTo", 1) => Value::Int(this.compare_to(arg()?)),
        ("movePointLeft", 1) => return dec(this.move_point_left(int_arg(args, 0))),
        ("movePointRight", 1) => return dec(this.move_point_right(int_arg(args, 0))),
        ("scaleByPowerOfTen", 1) => return dec(this.scale_by_power_of_ten(int_arg(args, 0))),
        ("setScale", 1) => return dec(this.set_scale(int_arg(args, 0), RoundingMode::Unnecessary)),
        ("setScale", 2) => {
            let m = match &args[1] {
                Value::Obj(Obj::RoundingMode(m)) => *m,
                Value::Null => return Err(npe(cr_java_math::bigdec::NULL_MODE)),
                other => return Err(cast(other, ROUNDING_MODE)),
            };
            return dec(this.set_scale(int_arg(args, 0), m));
        }
        ("pow", 1) => return dec(this.pow(int_arg(args, 0))),
        ("pow", 2) => return dec(this.pow_mc(int_arg(args, 0), &context_arg(args, 1)?)),
        ("stripTrailingZeros", 0) => return dec(this.strip_trailing_zeros()),
        ("ulp", 0) => decimal(this.ulp()),
        ("precision", 0) => Value::Int(this.precision()),
        ("scale", 0) => Value::Int(this.scale()),
        ("signum", 0) => Value::Int(this.signum()),
        ("hashCode", 0) => Value::Int(this.hash_code()),
        ("toBigInteger", 0) => return this.to_big_integer().map(value).map_err(exception),
        ("toBigIntegerExact", 0) => return this.to_big_integer_exact().map(value).map_err(exception),
        ("toEngineeringString", 0) => Value::str(&this.to_engineering_string()),
        ("toPlainString", 0) => Value::str(&this.to_plain_string().map_err(exception)?),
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
        (n, a) => return Err(not_found(BIG_DECIMAL, n, a)),
    })
}

/// A method of a MathContext
pub fn context_call(this: &MathContext, name: &str, args: &[Value]) -> Result<Value, Cause> {
    Ok(match (name, args.len()) {
        ("getPrecision", 0) => Value::Int(this.precision()),
        ("getRoundingMode", 0) => mode(this.rounding_mode()),
        ("hashCode", 0) => Value::Int(this.hash_code()),
        (n, a) => return Err(not_found(MATH_CONTEXT, n, a)),
    })
}

/// The identity hash of a RoundingMode constant: any value fixed for the
/// process (the JDK's differs from run to run)
pub fn mode_hash(m: RoundingMode) -> i32 {
    (m.ordinal() + 1).wrapping_mul(0x2f6b_3a1d)
}

/// A method of a RoundingMode
pub fn mode_call(this: RoundingMode, name: &str, args: &[Value]) -> Result<Value, Cause> {
    Ok(match (name, args) {
        ("name", []) => Value::str(this.name()),
        ("ordinal", []) => Value::Int(this.ordinal()),
        ("hashCode", []) => Value::Int(mode_hash(this)),
        ("compareTo", [Value::Obj(Obj::RoundingMode(other))]) => Value::Int(this.compare_to(*other)),
        ("compareTo", [Value::Null]) => return Err(npe(cr_java_math::context::NULL_COMPARED)),
        ("compareTo", [other]) => return Err(cast(other, ENUM)),
        (n, a) => return Err(not_found(ROUNDING_MODE, n, a.len())),
    })
}

/// toString of the java.math objects
pub fn to_java_string(o: &Obj) -> Option<String> {
    Some(match o {
        Obj::BigInteger(v) => v.to_string(),
        Obj::BigDecimal(v) => v.to_java_string(),
        Obj::MathContext(c) => c.to_java_string(),
        Obj::RoundingMode(m) => m.name().to_string(),
        _ => return None,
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

    fn text(script: &str) -> String {
        run(script).unwrap_or_else(|e| panic!("{script}: {e}")).to_java_string()
    }

    #[test]
    fn big_integers_in_scripts() {
        assert_eq!(text("new BigInteger(\"12345678900000000000\").divide(new java.math.BigInteger(\"10000000000\")).longValueExact()"), "1234567890");
        assert_eq!(text("BigInteger.valueOf(255).toString(16)"), "ff");
        assert_eq!(text("BigInteger.TEN.pow(30).toString()"), "1000000000000000000000000000000");
        assert_eq!(text("def x = BigInteger.ONE.shiftLeft(64); return x.subtract(BigInteger.ONE).bitCount()"), "64");
        assert_eq!(text("new BigInteger(\"7\").equals(new BigInteger(\"7\"))"), "true");
        assert_eq!(text("new BigInteger(\"7\").equals(7L)"), "false");
        assert_eq!(text("new BigInteger(\"-123456789012345678901234567890\").hashCode()"), "-1915528825");
        let e = run("new BigInteger(\"9223372036854775808\").longValueExact()").unwrap_err();
        assert!(e.contains("BigInteger out of long range"), "{e}");
        let e = run("new BigInteger(\"0x10\")").unwrap_err();
        assert!(e.contains("For input string: \\\"x10\\\""), "{e}");
    }

    #[test]
    fn big_decimals_in_scripts() {
        assert_eq!(text("new BigDecimal(\"1.10\").add(new BigDecimal(\"2.205\")).toString()"), "3.305");
        assert_eq!(text("BigDecimal.ONE.divide(new BigDecimal(\"3\"), MathContext.DECIMAL32)"), "0.3333333");
        assert_eq!(text("new BigDecimal(\"2.5\").setScale(0, RoundingMode.HALF_EVEN)"), "2");
        assert_eq!(text("BigDecimal.valueOf(0.1).scale()"), "1");
        assert_eq!(text("BigDecimal.valueOf(1).toString()"), "1.0");
        assert_eq!(text("new BigDecimal(\"2.0\").equals(new BigDecimal(\"2.00\"))"), "false");
        assert_eq!(text("new BigDecimal(\"2.0\").compareTo(new BigDecimal(\"2.00\"))"), "0");
        assert_eq!(text("new BigDecimal(\"123.456\", new MathContext(4))"), "123.5");
        assert_eq!(text("new BigDecimal(\"1E+3\").toPlainString()"), "1000");
        assert_eq!(text("new MathContext(7, RoundingMode.HALF_EVEN).equals(MathContext.DECIMAL32)"), "true");
        assert_eq!(text("MathContext.DECIMAL64"), "precision=16 roundingMode=HALF_EVEN");
        assert_eq!(text("RoundingMode.UP.compareTo(RoundingMode.UNNECESSARY)"), "-7");
        assert_eq!(text("RoundingMode.valueOf(\"FLOOR\").ordinal()"), "3");
        assert_eq!(text("RoundingMode.values().length"), "8");
        let e = run("new BigDecimal(\"1\").divide(new BigDecimal(\"3\"))").unwrap_err();
        assert!(e.contains("Non-terminating decimal expansion"), "{e}");
        let e = run("RoundingMode.valueOf(\"half_up\")").unwrap_err();
        assert!(e.contains("No enum constant java.math.RoundingMode.half_up"), "{e}");
        let e = run("new MathContext(-1)").unwrap_err();
        assert!(e.contains("Digits < 0"), "{e}");
    }
}
