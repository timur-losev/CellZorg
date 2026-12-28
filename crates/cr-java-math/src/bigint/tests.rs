// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-math/biginteger.md
// No Elastic source code consulted. No JDK source code consulted.

use super::*;

fn bi(s: &str) -> BigInteger {
    BigInteger::parse(s, 10).unwrap()
}

fn nfe(s: &str, radix: i32) -> String {
    match BigInteger::parse(s, radix) {
        Err(Exception::NumberFormat(m)) => m,
        other => panic!("{s}: {other:?}"),
    }
}

fn ae<T: std::fmt::Debug>(r: Result<T, Exception>) -> String {
    match r {
        Err(Exception::Arithmetic(m)) => m,
        other => panic!("{other:?}"),
    }
}

#[test]
fn parse_errors_in_the_spec_order() {
    assert_eq!(nfe("", 1), "Radix out of range");
    assert_eq!(nfe("+", 37), "Radix out of range");
    assert_eq!(nfe("", 10), "Zero length BigInteger");
    assert_eq!(nfe("-", 10), "Zero length BigInteger");
    for s in ["+-1", "--1", "1-", "12+3", "0-", "+-"] {
        assert_eq!(nfe(s, 10), "Illegal embedded sign character", "{s}");
    }
}

#[test]
fn parse_error_fragments() {
    assert_eq!(nfe(" 1", 10), "For input string: \" 1\"");
    assert_eq!(nfe("1.0", 10), "For input string: \"1.0\"");
    assert_eq!(nfe("0x10", 10), "For input string: \"x10\"");
    assert_eq!(nfe("12345678901234567890x", 10), "For input string: \"34567890x\"");
    assert_eq!(nfe("x12345678901234567890", 10), "For input string: \"x12\"");
    let s = format!("{}!{}", "1".repeat(13), "1".repeat(13));
    assert_eq!(nfe(&s, 10), "For input string: \"1111!1111\"");
    assert_eq!(nfe("\u{660}\u{660}\u{661}!", 10), "For input string: \"\u{661}!\"");
    assert_eq!(nfe("102", 2), "For input string: \"102\" under radix 2");
    assert_eq!(nfe("g", 16), "For input string: \"g\" under radix 16");
    let s = format!("{}!", "7".repeat(20000));
    assert_eq!(nfe(&s, 16), "For input string: \"777777!\" under radix 16");
    assert_eq!(nfe("\u{1d7ce}", 10), "For input string: \"\u{1d7ce}\"");
}

#[test]
fn group_sizes_match_the_measured_table() {
    let expected = [(2, 30), (3, 19), (4, 15), (5, 13), (6, 11), (7, 11), (8, 10), (9, 9), (10, 9), (11, 8), (14, 8), (15, 7), (21, 7), (22, 6), (35, 6), (36, 5)];
    for (radix, g) in expected {
        assert_eq!(group_size(radix), g, "{radix}");
    }
}

#[test]
fn parse_and_print() {
    assert_eq!(bi("000123").to_string(), "123");
    assert_eq!(bi("-0").to_string(), "0");
    assert_eq!(bi("\u{663}\u{664}").to_string(), "34");
    assert_eq!(bi("\u{ff11}\u{ff12}").to_string(), "12");
    assert_eq!(BigInteger::parse("\u{ff21}", 16).unwrap().to_string(), "10");
    assert_eq!(bi("255").to_string_radix(16), "ff");
    assert_eq!(bi("-255").to_string_radix(2), "-11111111");
    assert_eq!(bi("-1295").to_string_radix(36), "-zz");
    assert_eq!(bi("255").to_string_radix(37), "255");
    let big = BigInteger::one().shift_left(200).unwrap().subtract(&BigInteger::one()).unwrap();
    assert_eq!(big.to_string_radix(32), "v".repeat(40));
    let digits = "98765432109876543210".repeat(1000);
    assert_eq!(bi(&digits).to_string(), digits);
}

#[test]
fn supported_range() {
    let max = i32::MAX;
    assert_eq!(ae(bi("2").pow(max)), OVERFLOW);
    assert_eq!(ae(bi("1").shift_left(max)), OVERFLOW);
    assert_eq!(ae(bi("-1").shift_left(max)), OVERFLOW);
    assert_eq!(ae(bi("3").pow(max)), OVERFLOW);
    assert_eq!(ae(bi("10").pow(1_000_000_000)), OVERFLOW);
    assert_eq!(ae(bi("5").set_bit(max)), OVERFLOW);
    assert_eq!(ae(bi("5").flip_bit(max)), OVERFLOW);
    assert_eq!(ae(bi("-5").clear_bit(max)), OVERFLOW);
    assert_eq!(bi("-5").set_bit(max).unwrap(), bi("-5"));
    assert_eq!(bi("5").clear_bit(max).unwrap(), bi("5"));
    assert!(!bi("5").test_bit(max).unwrap());
    assert!(bi("-5").test_bit(max).unwrap());
}

#[test]
fn modular_arithmetic() {
    assert_eq!(bi("4").mod_pow(&bi("13"), &bi("497")).unwrap(), bi("445"));
    assert_eq!(bi("3").mod_pow(&bi("-1"), &bi("7")).unwrap(), bi("5"));
    assert_eq!(bi("3").mod_pow(&bi("-2"), &bi("7")).unwrap(), bi("4"));
    assert_eq!(bi("-4").mod_pow(&bi("13"), &bi("497")).unwrap(), bi("52"));
    assert_eq!(bi("-5").mod_pow(&bi("-3"), &bi("11")).unwrap(), bi("8"));
    assert_eq!(bi("123456789").mod_pow(&bi("987654321987654321"), &bi("1000000007")).unwrap(), bi("689051811"));
    assert_eq!(ae(bi("0").mod_pow(&bi("-1"), &bi("0"))), MODULUS_NOT_POSITIVE);
    assert_eq!(bi("2").mod_pow(&bi("-1"), &bi("1")).unwrap(), bi("0"));
    assert_eq!(bi("0").mod_pow(&bi("0"), &bi("497")).unwrap(), bi("1"));
    assert_eq!(ae(bi("2").mod_pow(&bi("-1"), &bi("4"))), NOT_INVERTIBLE);
    assert_eq!(bi("-3").mod_inverse(&bi("7")).unwrap(), bi("2"));
    assert_eq!(ae(bi("0").mod_inverse(&bi("0"))), MODULUS_NOT_POSITIVE);
    assert_eq!(bi("0").mod_inverse(&bi("1")).unwrap(), bi("0"));
    assert_eq!(ae(bi("6").mod_inverse(&bi("1000000000000000000000000000000"))), NOT_INVERTIBLE);
    assert_eq!(bi("-7").modulo(&bi("3")).unwrap(), bi("2"));
    assert_eq!(bi("-7").remainder(&bi("-3")).unwrap(), bi("-1"));
}

#[test]
fn hash_codes() {
    for (x, h) in [
        ("0", 0),
        ("-1", -1),
        ("4294967295", -1),
        ("4294967296", 31),
        ("-4294967296", -31),
        ("2147483648", -2147483648),
        ("9223372036854775807", 2147483616),
        ("-9223372036854775808", -2147483648),
        ("18446744073709551616", 961),
        ("123456789012345678901234567890", 1915528825),
        ("-123456789012345678901234567890", -1915528825),
    ] {
        assert_eq!(bi(x).hash_code(), h, "{x}");
    }
}

#[test]
fn bits_and_bytes() {
    let rows = [
        ("0", 0, 0, -1, "00"),
        ("-1", 0, 0, 0, "ff"),
        ("255", 8, 8, 0, "00 ff"),
        ("-256", 8, 8, 8, "ff 00"),
        ("-255", 7, 8, 0, "ff 01"),
        ("2147483648", 1, 32, 31, "00 80 00 00 00"),
        ("-2147483648", 31, 31, 31, "80 00 00 00"),
        ("-9223372036854775808", 63, 63, 63, "80 00 00 00 00 00 00 00"),
    ];
    for (x, count, length, lowest, bytes) in rows {
        let v = bi(x);
        assert_eq!((v.bit_count(), v.bit_length(), v.lowest_set_bit()), (count, length, lowest), "{x}");
        assert_eq!(hex(&v.to_byte_array()), bytes, "{x}");
    }
    assert_eq!(bi("-5").shift_right(1).unwrap(), bi("-3"));
    assert_eq!(bi("-5").shift_right(3).unwrap(), bi("-1"));
    assert_eq!(bi("-5").shift_left(-1).unwrap(), bi("-3"));
    assert_eq!(bi("-5").shift_right(-1).unwrap(), bi("-10"));
    assert_eq!(bi("-12345").shift_right(i32::MAX).unwrap(), bi("-1"));
    assert_eq!(bi("1").shift_left(i32::MIN).unwrap(), bi("0"));
    assert_eq!(bi("-1").shift_left(i32::MIN).unwrap(), bi("-1"));
    assert_eq!(ae(bi("1").shift_right(i32::MIN)), OVERFLOW);
    assert_eq!(bi("0").shift_right(i32::MIN).unwrap(), bi("0"));
    assert_eq!(bi("-256").set_bit(7).unwrap(), bi("-128"));
    assert_eq!(bi("-5").clear_bit(64).unwrap(), bi("-18446744073709551621"));
    assert_eq!(ae(bi("1").test_bit(-1)), NEGATIVE_BIT_ADDRESS);
}

#[test]
fn conversions() {
    assert_eq!(bi("9007199254740993").double_value(), 9.007199254740992E15);
    assert_eq!(bi("9007199254740995").double_value(), 9.007199254740996E15);
    assert_eq!(bi("16777217").float_value(), 1.6777216E7);
    let two_1024 = BigInteger::one().shift_left(1024).unwrap();
    let two_970 = BigInteger::one().shift_left(970).unwrap();
    let edge = two_1024.subtract(&two_970).unwrap();
    assert_eq!(edge.subtract(&BigInteger::one()).unwrap().double_value(), f64::MAX);
    assert_eq!(edge.double_value(), f64::INFINITY);
    assert_eq!(edge.negate().double_value(), f64::NEG_INFINITY);
    assert_eq!(bi("123456789012345678901234567890").int_value(), 1312754386);
    assert_eq!(bi("18446744073709551615").long_value(), -1);
    assert_eq!(ae(bi("9223372036854775808").long_value_exact()), "BigInteger out of long range");
    assert_eq!(bi("-9223372036854775808").long_value_exact().unwrap(), i64::MIN);
    assert_eq!(ae(bi("128").byte_value_exact()), "BigInteger out of byte range");
    assert_eq!(bi("-32768").short_value_exact().unwrap(), i16::MIN);
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}

/// The randomized golden file of the spec (1600 cases from the JDK)
#[test]
fn golden_random_cases() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../specs/jdk-math/probes/bi-random.out.txt");
    let text = std::fs::read_to_string(path).unwrap();
    let mut checked = 0;
    for line in text.lines() {
        let (call, expected) = line.split_once("\t=> ").unwrap();
        let mut parts = call.split('\t');
        let op = parts.next().unwrap();
        let args: Vec<&str> = parts.collect();
        let a = || bi(args[0]);
        let b = || bi(args[1]);
        let n = || args[1].parse::<i32>().unwrap();
        let big = |r: Result<BigInteger, Exception>| r.map(|v| v.to_string());
        let actual: Result<String, Exception> = match op {
            "add" => big(a().add(&b())),
            "subtract" => big(a().subtract(&b())),
            "multiply" => big(a().multiply(&b())),
            "divide" => big(a().divide(&b())),
            "remainder" => big(a().remainder(&b())),
            "mod" => big(a().modulo(&b())),
            "divideAndRemainder" => a().divide_and_remainder(&b()).map(|(q, r)| format!("[{q}, {r}]")),
            "gcd" => Ok(a().gcd(&b()).to_string()),
            "pow" => big(a().pow(n())),
            "modPow" => big(a().mod_pow(&b(), &bi(args[2]))),
            "modInverse" => big(a().mod_inverse(&b())),
            "and" => Ok(a().and(&b()).to_string()),
            "or" => Ok(a().or(&b()).to_string()),
            "xor" => Ok(a().xor(&b()).to_string()),
            "andNot" => Ok(a().and_not(&b()).to_string()),
            "not" => Ok(a().not().to_string()),
            "negate" => Ok(a().negate().to_string()),
            "abs" => Ok(a().abs().to_string()),
            "min" => Ok(a().min(&b()).to_string()),
            "max" => Ok(a().max(&b()).to_string()),
            "shiftLeft" => big(a().shift_left(n())),
            "shiftRight" => big(a().shift_right(n())),
            "testBit" => a().test_bit(n()).map(|v| v.to_string()),
            "setBit" => big(a().set_bit(n())),
            "clearBit" => big(a().clear_bit(n())),
            "flipBit" => big(a().flip_bit(n())),
            "bitCount" => Ok(a().bit_count().to_string()),
            "bitLength" => Ok(a().bit_length().to_string()),
            "getLowestSetBit" => Ok(a().lowest_set_bit().to_string()),
            "signum" => Ok(a().signum().to_string()),
            "hashCode" => Ok(a().hash_code().to_string()),
            "compareTo" => Ok(a().compare_to(&b()).to_string()),
            "intValue" => Ok(a().int_value().to_string()),
            "longValue" => Ok(format!("{}L", a().long_value())),
            "toByteArray" => Ok(format!("bytes[{}]", hex(&a().to_byte_array()))),
            "toString(radix)" => Ok(format!("\"{}\"", a().to_string_radix(n()))),
            "floatValue" => {
                let want: f32 = expected.trim_end_matches('f').parse().unwrap();
                assert_eq!(a().float_value(), want, "{line}");
                checked += 1;
                continue;
            }
            "doubleValue" => {
                let want: f64 = expected.trim_end_matches('d').parse().unwrap();
                assert_eq!(a().double_value(), want, "{line}");
                checked += 1;
                continue;
            }
            other => panic!("an operation the golden file has: {other}"),
        };
        let actual = match actual {
            Ok(v) => v,
            Err(e) => format!("EX {}: {}", e.class_name(), e.message().unwrap_or("null")),
        };
        assert_eq!(actual, expected, "{line}");
        checked += 1;
    }
    assert_eq!(checked, 1600);
}
