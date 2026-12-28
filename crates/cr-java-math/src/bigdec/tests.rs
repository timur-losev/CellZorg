// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-math/bigdecimal.md
// No Elastic source code consulted. No JDK source code consulted.

use super::*;

fn d(s: &str) -> BigDecimal {
    BigDecimal::parse(s).unwrap_or_else(|e| panic!("{s}: {e:?}"))
}

fn shown(v: &BigDecimal) -> String {
    format!("{} (scale {})", v.to_java_string(), v.scale())
}

fn mc(p: i32, mode: RoundingMode) -> MathContext {
    MathContext::new(p, mode).unwrap()
}

fn err<T: std::fmt::Debug>(r: Result<T, Exception>) -> String {
    match r {
        Err(e) => e.message().unwrap_or("null").to_string(),
        Ok(v) => panic!("no error: {v:?}"),
    }
}

#[test]
fn parse_grammar_and_scale() {
    assert_eq!(shown(&d("0001.2300")), "1.2300 (scale 4)");
    assert_eq!(shown(&d("-0.00")), "0.00 (scale 2)");
    assert_eq!(shown(&d("1.23e+3")), "1.23E+3 (scale -1)");
    assert_eq!(shown(&d("1234.5E-4")), "0.12345 (scale 5)");
    assert_eq!(shown(&d("-0E-7")), "0E-7 (scale 7)");
    assert_eq!(shown(&d("+.5")), "0.5 (scale 1)");
    assert_eq!(shown(&d("5.E3")), "5E+3 (scale -3)");
    assert_eq!(shown(&d("1E2147483648")), "1E+2147483648 (scale -2147483648)");
    assert_eq!(shown(&d("1E00000000000000000000000000003")), "1E+3 (scale -3)");
    assert_eq!(shown(&d("\u{663}.\u{661}\u{664}")), "3.14 (scale 2)");
    assert_eq!(shown(&d("\u{ff11}\u{ff12}E\u{ff13}")), "1.2E+4 (scale -3)");
}

#[test]
fn parse_errors() {
    let e = |s: &str| err(BigDecimal::parse(s));
    assert_eq!(e(""), "null");
    assert_eq!(e("1E"), "null");
    assert_eq!(e("1E+"), "null");
    assert_eq!(e("+"), "No digits found.");
    assert_eq!(e(".E5"), "No digits found.");
    assert_eq!(e("1.2.x"), "Character array contains more than one decimal point.");
    assert_eq!(e("1x.2.3"), "Character x is neither a decimal digit number, decimal point, nor \"e\" notation exponential mark.");
    assert_eq!(e(&format!("{}x", "1".repeat(17))), "Character x is neither a decimal digit number, decimal point, nor \"e\" notation exponential mark.");
    assert_eq!(e(&format!("{}x", "1".repeat(18))), "Character array is missing \"e\" notation exponential mark.");
    assert_eq!(e(&format!("-{}x", "1".repeat(17))), "Character x is neither a decimal digit number, decimal point, nor \"e\" notation exponential mark.");
    assert_eq!(e("1E+-3"), "Not a digit.");
    assert_eq!(e("1E3.5"), "Not a digit.");
    assert_eq!(e("1E99999999999"), "Too many nonzero exponent digits.");
    assert_eq!(e("1E99999999999.1.1"), "Too many nonzero exponent digits.");
    assert_eq!(e(&format!("E{}", "1".repeat(20))), "Too many nonzero exponent digits.");
    assert_eq!(e("1E9999999999"), "Exponent overflow.");
    assert_eq!(e("1E-2147483648"), "Exponent overflow.");
    assert_eq!(e("\u{ff25}"), "Character \u{ff25} is neither a decimal digit number, decimal point, nor \"e\" notation exponential mark.");
}

#[test]
fn parse_with_a_context() {
    let parsed = |s: &str, c: MathContext| {
        let units: Vec<u16> = s.encode_utf16().collect();
        let (u, scale) = BigDecimal::parse_parts_utf16(&units).unwrap();
        BigDecimal::from_parsed(u, scale, &c)
    };
    assert_eq!(shown(&parsed("123.456", mc(2, RoundingMode::HalfUp)).unwrap()), "1.2E+2 (scale -1)");
    assert_eq!(shown(&parsed("999.99", mc(3, RoundingMode::HalfUp)).unwrap()), "1.00E+3 (scale -1)");
    assert_eq!(shown(&parsed("15E-2147483648", mc(1, RoundingMode::HalfUp)).unwrap()), "2E-2147483647 (scale 2147483647)");
    assert_eq!(err(parsed("99E+2147483647", mc(1, RoundingMode::HalfUp))), "Exponent overflow.");
    assert_eq!(err(parsed("1.25", mc(2, RoundingMode::Unnecessary))), "Rounding necessary");
}

#[test]
fn string_forms() {
    let rows = [
        ("123", -10, "1.23E+12", "1230000000000", "1.23E+12"),
        ("123", -6, "1.23E+8", "123000000", "123E+6"),
        ("123", -5, "1.23E+7", "12300000", "12.3E+6"),
        ("123", 9, "1.23E-7", "0.000000123", "123E-9"),
        ("-10", -1, "-1.0E+2", "-100", "-100"),
        ("-10", -4, "-1.0E+5", "-100000", "-100E+3"),
        ("-10", 8, "-1.0E-7", "-0.00000010", "-100E-9"),
        ("0", -1, "0E+1", "0", "0.00E+3"),
        ("0", -2, "0E+2", "0", "0.0E+3"),
        ("0", 7, "0E-7", "0.0000000", "0.0E-6"),
        ("0", 8, "0E-8", "0.00000000", "0.00E-6"),
        ("0", i32::MIN, "0E+2147483648", "0", "0.0E+2147483649"),
    ];
    for (u, s, plain_sci, plain, eng) in rows {
        let v = BigDecimal::new(BigInteger::parse(u, 10).unwrap(), s);
        assert_eq!(v.to_java_string(), plain_sci, "{u} {s}");
        assert_eq!(v.to_plain_string().unwrap(), plain, "{u} {s}");
        assert_eq!(v.to_engineering_string(), eng, "{u} {s}");
    }
    let huge = BigDecimal::new(BigInteger::one(), -2147483647);
    assert_eq!(err(huge.to_plain_string()), "too large to fit in a String");
}

#[test]
fn context_framework() {
    let up = |p| mc(p, RoundingMode::Up);
    let half = |p| mc(p, RoundingMode::HalfUp);
    assert_eq!(shown(&d("1000").add_mc(&d("0.00"), &half(10)).unwrap()), "1000.00 (scale 2)");
    assert_eq!(shown(&d("1000").add_mc(&d("0.00"), &half(2)).unwrap()), "1.0E+3 (scale -2)");
    assert_eq!(shown(&d("21").divide_mc(&d("110"), &mc(3, RoundingMode::Floor)).unwrap()), "0.190 (scale 3)");
    assert_eq!(shown(&d("19").divide_mc(&d("100"), &mc(3, RoundingMode::Floor)).unwrap()), "0.19 (scale 2)");
    assert_eq!(shown(&d("120").round(&mc(2, RoundingMode::Unnecessary)).unwrap()), "1.2E+2 (scale -1)");
    assert_eq!(shown(&d("1").add_mc(&d("1E-2147483647"), &up(5)).unwrap()), "1.0001 (scale 4)");
    assert_eq!(shown(&d("1").subtract_mc(&d("1E-20"), &mc(5, RoundingMode::Floor)).unwrap()), "0.99999 (scale 5)");
    assert_eq!(shown(&d("1").subtract_mc(&d("1E-20"), &half(5)).unwrap()), "1.0000 (scale 4)");
    assert_eq!(shown(&d("0.000").subtract_mc(&d("5"), &half(3)).unwrap()), "-5.00 (scale 2)");
    assert_eq!(shown(&d("1.234").subtract_mc(&d("1.23400"), &half(2)).unwrap()), "0.00000 (scale 5)");
    assert_eq!(err(d("95E+2147483647").round(&half(1))), "Underflow");
    assert_eq!(err(d("1E+2147483647").add(&d("1E-1"))), "Underflow");
    assert_eq!(err(d("1E-2147483647").add(&d("1"))), BIG_OVERFLOW);
}

#[test]
fn division() {
    assert_eq!(err(d("0").divide(&d("0E+5"))), DIVISION_UNDEFINED);
    assert_eq!(err(d("1").divide(&d("0"))), DIVISION_BY_ZERO);
    assert_eq!(shown(&d("0.00").divide(&d("7.000")).unwrap()), "0E+1 (scale -1)");
    assert_eq!(shown(&d("12").divide(&d("0.0016")).unwrap()), "7.5E+3 (scale -2)");
    assert_eq!(shown(&d("6.00").divide(&d("2.0")).unwrap()), "3.0 (scale 1)");
    assert_eq!(err(d("1").divide(&d("3"))), NON_TERMINATING);
    assert_eq!(shown(&d("1").divide_mc(&d("3"), &MathContext::DECIMAL32).unwrap()), "0.3333333 (scale 7)");
    assert_eq!(shown(&d("600").divide_mc(&d("2.00"), &mc(5, RoundingMode::HalfUp)).unwrap()), "3E+2 (scale -2)");
    assert_eq!(shown(&d("995").divide_mc(&d("1"), &mc(2, RoundingMode::HalfUp)).unwrap()), "1.0E+3 (scale -2)");
    assert_eq!(shown(&d("1E-2147483644").divide_mc(&d("3"), &mc(3, RoundingMode::HalfUp)).unwrap()), "3.33E-2147483645 (scale 2147483647)");
    assert_eq!(err(d("1").divide_mc(&d("1E+2147483646"), &mc(3, RoundingMode::HalfUp))), OVERFLOW);
    assert_eq!(err(d("1").divide_mc(&d("3"), &mc(i32::MAX, RoundingMode::HalfUp))), BIG_OVERFLOW);
    assert_eq!(shown(&d("1E+3").divide_to_integral_value_mc(&d("1"), &mc(1, RoundingMode::HalfUp)).unwrap()), "1E+3 (scale -3)");
    assert_eq!(err(d("70").divide_to_integral_value_mc(&d("2"), &mc(1, RoundingMode::HalfUp))), DIVISION_IMPOSSIBLE);
    assert_eq!(shown(&d("0").remainder(&d("2.0")).unwrap()), "0 (scale 0)");
    assert_eq!(shown(&d("1E+3").remainder(&d("1E+4")).unwrap()), "1E+3 (scale -3)");
}

#[test]
fn powers() {
    assert_eq!(shown(&d("0.00").pow(3).unwrap()), "0.000000 (scale 6)");
    assert_eq!(err(d("1").pow(-1)), INVALID_OPERATION);
    assert_eq!(err(d("1E-1000000").pow(3000)), UNDERFLOW);
    assert_eq!(err(d("1E+1000").pow(3000000)), OVERFLOW);
    assert_eq!(shown(&d("0E-1000").pow(3000000).unwrap()), "0E-2147483647 (scale 2147483647)");
    let half = |p| mc(p, RoundingMode::HalfUp);
    assert_eq!(shown(&d("-2545.4262").pow_mc(7, &mc(1, RoundingMode::Up)).unwrap()), "-8E+23 (scale -23)");
    assert_eq!(shown(&d("2.00").pow_mc(10, &half(10)).unwrap()), "1024.000000 (scale 6)");
    assert_eq!(shown(&d("1.5").pow_mc(-1, &half(5)).unwrap()), "0.66667 (scale 5)");
    assert_eq!(err(d("1.5").pow_mc(3, &half(i32::MAX - 1))), "Digits < 0");
    assert_eq!(err(d("1.1").pow_mc(2, &mc(2, RoundingMode::Unnecessary))), ROUNDING_NECESSARY);
}

#[test]
fn conversions_and_extremes() {
    assert_eq!(d("1E+10").int_value(), 1410065408);
    assert_eq!(d("300.7").to_big_integer().unwrap().int_value() as i8, 44);
    assert_eq!(d("1E+2147483647").int_value(), 0);
    assert_eq!(d("1E-2147483647").int_value(), 0);
    assert_eq!(d("9007199254740993.000000000000000000001").double_value(), 9.007199254740994E15);
    assert_eq!(d("2.4703282292062327E-324").double_value(), 0.0);
    assert_eq!(d("2.4703282292062328E-324").double_value(), 4.9E-324);
    assert_eq!(d("-1E-400").double_value().to_bits(), (-0.0f64).to_bits());
    assert_eq!(d("1E+2147483647").double_value(), f64::INFINITY);
    assert_eq!(err(d("2147483648.5").int_value_exact()), ROUNDING_NECESSARY);
    assert_eq!(err(d("1E+2147483647").long_value_exact()), OVERFLOW);
    assert_eq!(err(d("1E-2147483647").to_big_integer()), BIG_OVERFLOW);
    assert_eq!(d("123.456").hash_code(), 3827139);
    assert_eq!(d("1E-2147483647").hash_code(), -2147483618);
    assert_eq!(shown(&d("2.0").max(&d("2.00"))), "2.0 (scale 1)");
    assert_eq!(d("1E+2147483647").compare_to(&d("9E+2147483646")), 1);
    assert_eq!(err(d("1").move_point_left(i32::MIN)), UNDERFLOW);
    assert_eq!(err(d("1E+5").move_point_right(i32::MAX)), OVERFLOW);
    assert_eq!(shown(&d("0.00").move_point_right(5).unwrap()), "0 (scale 0)");
    assert_eq!(err(d("100E+2147483647").strip_trailing_zeros()), OVERFLOW);
    assert_eq!(err(d("1").set_scale(i32::MIN, RoundingMode::Down)), UNDERFLOW);
    assert_eq!(err(d("1").set_scale(i32::MIN + 1, RoundingMode::Down)), BIG_OVERFLOW);
}

fn context(text: &str) -> MathContext {
    let (p, m) = text.split_once(" roundingMode=").unwrap();
    let p = p.strip_prefix("precision=").unwrap().parse().unwrap();
    MathContext::new(p, RoundingMode::value_of(m).unwrap()).unwrap()
}

/// The randomized golden file of the spec (2520 cases from the JDK)
#[test]
fn golden_random_cases() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../specs/jdk-math/probes/bd-random.out.txt");
    let text = std::fs::read_to_string(path).unwrap();
    let mut checked = 0;
    let mut failures = Vec::new();
    for line in text.lines() {
        let (call, expected) = line.split_once("\t=> ").unwrap();
        let mut parts = call.split('\t');
        let op = parts.next().unwrap();
        let args: Vec<&str> = parts.collect();
        let a = || d(args[0]);
        let b = || d(args[1]);
        let int = |i: usize| args[i].parse::<i32>().unwrap();
        let one = |r: Result<BigDecimal, Exception>| r.map(|v| shown(&v));
        let pair = |r: Result<(BigDecimal, BigDecimal), Exception>| r.map(|(q, r)| format!("[{}, {}]", shown(&q), shown(&r)));
        let actual: Result<String, Exception> = match op {
            "add" => one(a().add(&b())),
            "subtract" => one(a().subtract(&b())),
            "multiply" => one(a().multiply(&b())),
            "divide" => one(a().divide(&b())),
            "remainder" => one(a().remainder(&b())),
            "divideToIntegralValue" => one(a().divide_to_integral_value(&b())),
            "divideAndRemainder" => pair(a().divide_and_remainder(&b())),
            "add(mc)" => one(a().add_mc(&b(), &context(args[2]))),
            "subtract(mc)" => one(a().subtract_mc(&b(), &context(args[2]))),
            "multiply(mc)" => one(a().multiply_mc(&b(), &context(args[2]))),
            "divide(mc)" => one(a().divide_mc(&b(), &context(args[2]))),
            "remainder(mc)" => one(a().remainder_mc(&b(), &context(args[2]))),
            "divideToIntegralValue(mc)" => one(a().divide_to_integral_value_mc(&b(), &context(args[2]))),
            "divideAndRemainder(mc)" => pair(a().divide_and_remainder_mc(&b(), &context(args[2]))),
            "round" => one(a().round(&context(args[1]))),
            "plus(mc)" => one(a().round(&context(args[1]))),
            "negate(mc)" => one(a().negate_mc(&context(args[1]))),
            "abs(mc)" => one(a().abs_mc(&context(args[1]))),
            "new(String,mc)" => {
                let units: Vec<u16> = args[0].encode_utf16().collect();
                BigDecimal::parse_parts_utf16(&units).and_then(|(u, s)| BigDecimal::from_parsed(u, s, &context(args[1]))).map(|v| shown(&v))
            }
            "pow" => one(a().pow(int(1))),
            "pow(mc)" => one(a().pow_mc(int(1), &context(args[2]))),
            "setScale" => one(a().set_scale(int(1), RoundingMode::Unnecessary)),
            "setScale(rm)" => one(a().set_scale(int(1), RoundingMode::value_of(args[2]).unwrap())),
            "stripTrailingZeros" => one(a().strip_trailing_zeros()),
            "movePointLeft" => one(a().move_point_left(int(1))),
            "movePointRight" => one(a().move_point_right(int(1))),
            "scaleByPowerOfTen" => one(a().scale_by_power_of_ten(int(1))),
            "ulp" => Ok(shown(&a().ulp())),
            "precision" => Ok(a().precision().to_string()),
            "compareTo" => Ok(a().compare_to(&b()).to_string()),
            "equals" => Ok((a() == b()).to_string()),
            "max" => Ok(shown(&a().max(&b()))),
            "min" => Ok(shown(&a().min(&b()))),
            "hashCode" => Ok(a().hash_code().to_string()),
            "intValue" => Ok(a().int_value().to_string()),
            "longValue" => Ok(format!("{}L", a().long_value())),
            "intValueExact" => a().int_value_exact().map(|v| v.to_string()),
            "longValueExact" => a().long_value_exact().map(|v| format!("{v}L")),
            "toBigInteger" => a().to_big_integer().map(|v| v.to_string()),
            "strings" => a().to_plain_string().map(|plain| format!("\"{} | {} | {}\"", a().to_java_string(), plain, a().to_engineering_string())),
            "floatValue" => {
                let want: f32 = expected.trim_end_matches('f').parse().unwrap();
                Ok(if a().float_value() == want { expected.to_string() } else { format!("{}f", a().float_value()) })
            }
            "doubleValue" => {
                let want: f64 = expected.trim_end_matches('d').parse().unwrap();
                Ok(if a().double_value() == want { expected.to_string() } else { format!("{}d", a().double_value()) })
            }
            other => panic!("an operation the golden file has: {other}"),
        };
        let actual = match actual {
            Ok(v) => v,
            Err(e) => format!("EX {}: {}", e.class_name(), e.message().unwrap_or("null")),
        };
        if actual != expected {
            failures.push(format!("{line}\n    got {actual}"));
        }
        checked += 1;
    }
    assert!(failures.is_empty(), "{} of {checked} differ:\n{}", failures.len(), failures.iter().take(40).cloned().collect::<Vec<_>>().join("\n"));
    assert_eq!(checked, 2520);
}
