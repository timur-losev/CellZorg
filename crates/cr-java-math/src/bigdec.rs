// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-math/bigdecimal.md, specs/jdk-math/mathcontext-roundingmode.md
// No Elastic source code consulted. No JDK source code consulted.

//! `java.math.BigDecimal`: an unscaled BigInteger u and an int scale s,
//! the value u × 10^−s. Every operation has an exact result and a
//! preferred scale; the exact operations (R0) and those under a context
//! (R1, spec §6) choose the representation as the spec lays out, and the
//! scale limits give the JDK's messages (§10).

use std::cmp::Ordering;

use crate::context::{MathContext, RoundingMode};
use crate::{BigInteger, Exception};

const MAX: i64 = i32::MAX as i64;
const MIN: i64 = i32::MIN as i64;

const OVERFLOW: &str = "Overflow";
const UNDERFLOW: &str = "Underflow";
const ROUNDING_NECESSARY: &str = "Rounding necessary";
const DIVISION_BY_ZERO: &str = "Division by zero";
const DIVISION_UNDEFINED: &str = "Division undefined";
const DIVISION_IMPOSSIBLE: &str = "Division impossible";
const NON_TERMINATING: &str = "Non-terminating decimal expansion; no exact representable decimal result.";
const INVALID_OPERATION: &str = "Invalid operation";
const BIG_OVERFLOW: &str = "BigInteger would overflow supported range";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BigDecimal {
    unscaled: BigInteger,
    scale: i32,
}

// ---- integer helpers ----

/// 10^n, refused beyond BigInteger's range before any work
fn pow10(n: u64) -> Result<BigInteger, Exception> {
    // 10^n has floor(n log2 10) + 1 bits
    if n as f64 * std::f64::consts::LOG2_10 >= MAX as f64 {
        return Err(Exception::arithmetic(BIG_OVERFLOW));
    }
    if n < 20 {
        return Ok(BigInteger::from_u64(10u64.pow(n as u32)));
    }
    BigInteger::ten().pow(n as i32)
}

fn ten() -> BigInteger {
    BigInteger::ten()
}

/// The number of decimal digits of |v| (1 for zero)
fn digits(v: &BigInteger) -> u64 {
    let mag = v.magnitude();
    if mag.len() <= 2 {
        let x = mag.first().map_or(0, |&l| u64::from(l)) | mag.get(1).map_or(0, |&h| u64::from(h) << 32);
        return if x == 0 { 1 } else { u64::from(x.ilog10()) + 1 };
    }
    let abs = v.abs();
    let bits = abs.bit_length() as u64;
    // floor((bits - 1) log10 2) + 1, never above the true count
    let mut d = ((bits - 1) as u128 * 30_102_999_566_398 / 100_000_000_000_000) as u64 + 1;
    while pow10(d).is_ok_and(|p| abs.compare(&p) != Ordering::Less) {
        d += 1;
    }
    d
}

/// v without its trailing decimal zeros (its sign kept), and how many
/// there were
fn strip_zeros(v: &BigInteger) -> (BigInteger, u64) {
    if v.is_zero() {
        return (v.clone(), 0);
    }
    let mut v = v.clone();
    let mut zeros = 0u64;
    let chunk = BigInteger::from_u64(10_000_000_000_000_000);
    loop {
        let (q, r) = v.divide_and_remainder(&chunk).expect("a nonzero divisor");
        if !r.is_zero() {
            break;
        }
        v = q;
        zeros += 16;
    }
    loop {
        let (q, r) = v.divide_and_remainder(&ten()).expect("a nonzero divisor");
        if !r.is_zero() {
            break;
        }
        v = q;
        zeros += 1;
    }
    (v, zeros)
}

/// n / d rounded by the mode, and whether a nonzero part was discarded
fn div_round(n: &BigInteger, d: &BigInteger, mode: RoundingMode) -> Result<(BigInteger, bool), Exception> {
    let (q, r) = n.divide_and_remainder(d)?;
    if r.is_zero() {
        return Ok((q, false));
    }
    let negative = n.is_negative() != d.is_negative();
    let half = r.abs().shift_left(1)?.compare(&d.abs());
    let odd = q.test_bit(0)?;
    let increment = match mode {
        RoundingMode::Up => true,
        RoundingMode::Down => false,
        RoundingMode::Ceiling => !negative,
        RoundingMode::Floor => negative,
        RoundingMode::HalfUp => half != Ordering::Less,
        RoundingMode::HalfDown => half == Ordering::Greater,
        RoundingMode::HalfEven => half == Ordering::Greater || (half == Ordering::Equal && odd),
        RoundingMode::Unnecessary => return Err(Exception::arithmetic(ROUNDING_NECESSARY)),
    };
    let q = if increment { q.add(&BigInteger::from_i64(if negative { -1 } else { 1 }))? } else { q };
    Ok((q, true))
}

/// R1 for a value exact at its own scale (the preferred one): rounded to
/// p digits when it has more, keeping exactly p digits (spec §6)
fn round_to(u: BigInteger, scale: i64, mc: &MathContext) -> Result<(BigInteger, i64), Exception> {
    if mc.precision() == 0 || u.is_zero() {
        return Ok((u, scale));
    }
    let p = mc.precision() as u64;
    let d = digits(&u);
    if d <= p {
        return Ok((u, scale));
    }
    let drop = d - p;
    let (mut q, _) = div_round(&u, &pow10(drop)?, mc.rounding_mode())?;
    let mut s = scale - drop as i64;
    if digits(&q) > p {
        // a carry into a (p+1)-th digit: 10^p, kept as p digits
        q = q.divide(&ten())?;
        s -= 1;
    }
    Ok((q, s))
}

/// The scale of a zero result: its preferred scale clamped to the int range
fn saturate(scale: i64) -> i32 {
    scale.clamp(MIN, MAX) as i32
}

/// An exact operation's scale: above the range `Underflow`, below `Overflow`
fn exact_scale(scale: i64) -> Result<i32, Exception> {
    if scale > MAX {
        Err(Exception::arithmetic(UNDERFLOW))
    } else if scale < MIN {
        Err(Exception::arithmetic(OVERFLOW))
    } else {
        Ok(scale as i32)
    }
}

/// A context operation's scale: out of range either way is `Underflow`
fn context_scale(scale: i64) -> Result<i32, Exception> {
    if (MIN..=MAX).contains(&scale) {
        Ok(scale as i32)
    } else {
        Err(Exception::arithmetic(UNDERFLOW))
    }
}

impl BigDecimal {
    pub fn new(unscaled: BigInteger, scale: i32) -> BigDecimal {
        BigDecimal { unscaled, scale }
    }

    pub fn zero() -> BigDecimal {
        BigDecimal::new(BigInteger::zero(), 0)
    }

    pub fn one() -> BigDecimal {
        BigDecimal::new(BigInteger::one(), 0)
    }

    pub fn ten() -> BigDecimal {
        BigDecimal::new(BigInteger::ten(), 0)
    }

    pub fn unscaled(&self) -> &BigInteger {
        &self.unscaled
    }

    pub fn scale(&self) -> i32 {
        self.scale
    }

    pub fn signum(&self) -> i32 {
        self.unscaled.signum()
    }

    pub fn is_zero(&self) -> bool {
        self.unscaled.is_zero()
    }

    /// precision(): the digits of the unscaled value (1 for zero)
    pub fn precision(&self) -> i32 {
        digits(&self.unscaled) as i32
    }

    /// The exponent of the most significant digit
    fn adjusted(&self) -> i64 {
        digits(&self.unscaled) as i64 - 1 - i64::from(self.scale)
    }

    // ---- parsing (spec §3) ----

    /// new BigDecimal(String): the digits and the scale, before the scale
    /// is checked against the int range (the null check is the caller's)
    pub fn parse_parts_utf16(s: &[u16]) -> Result<(BigInteger, i64), Exception> {
        if s.is_empty() {
            return Err(Exception::NumberFormatNull);
        }
        let mut i = 0;
        let negative = match s[0] {
            0x2d => {
                i = 1;
                true
            }
            0x2b => {
                i = 1;
                false
            }
            _ => false,
        };
        let n = s.len() - i;
        let mut values: Vec<u32> = Vec::new();
        let mut fraction = 0i64;
        let mut dot = false;
        let mut exponent = 0i64;
        while i < s.len() {
            let c = s[i];
            if let Some(d) = crate::digit::digit(c, 10) {
                values.push(d);
                if dot {
                    fraction += 1;
                }
            } else if c == u16::from(b'.') {
                if dot {
                    return Err(Exception::number_format("Character array contains more than one decimal point."));
                }
                dot = true;
            } else if c == u16::from(b'e') || c == u16::from(b'E') {
                exponent = parse_exponent(&s[i + 1..])?;
                break;
            } else if n <= 18 {
                let shown = char::from_u32(u32::from(c)).unwrap_or('\u{fffd}');
                return Err(Exception::NumberFormat(format!(
                    "Character {shown} is neither a decimal digit number, decimal point, nor \"e\" notation exponential mark."
                )));
            } else {
                return Err(Exception::number_format("Character array is missing \"e\" notation exponential mark."));
            }
            i += 1;
        }
        if values.is_empty() {
            return Err(Exception::number_format("No digits found."));
        }
        let mut text = String::with_capacity(values.len() + 1);
        if negative {
            text.push('-');
        }
        text.extend(values.iter().map(|&d| char::from_digit(d, 10).expect("a decimal digit")));
        let unscaled = BigInteger::parse(&text, 10)?;
        Ok((unscaled, fraction - exponent))
    }

    /// new BigDecimal(String)
    pub fn parse(s: &str) -> Result<BigDecimal, Exception> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let (u, scale) = BigDecimal::parse_parts_utf16(&units)?;
        BigDecimal::from_parsed(u, scale, &MathContext::UNLIMITED)
    }

    /// new BigDecimal(String, MathContext) after the parse: the value
    /// rounded, then its scale checked (spec §3.3)
    pub fn from_parsed(u: BigInteger, scale: i64, mc: &MathContext) -> Result<BigDecimal, Exception> {
        let (u, scale) = round_to(u, scale, mc)?;
        if !(MIN..=MAX).contains(&scale) {
            return Err(Exception::number_format("Exponent overflow."));
        }
        Ok(BigDecimal::new(u, scale as i32))
    }

    /// BigDecimal.valueOf(double): the BigDecimal of Double.toString's text
    pub fn value_of_double(d: f64, java_string: &str) -> Result<BigDecimal, Exception> {
        if !d.is_finite() {
            return Err(Exception::number_format("Infinite or NaN"));
        }
        BigDecimal::parse(java_string)
    }

    // ---- string forms (spec §5) ----

    fn layout(&self, engineering: bool) -> String {
        let c = self.unscaled.abs().to_string();
        let sign = if self.unscaled.is_negative() { "-" } else { "" };
        let s = i64::from(self.scale);
        let l = c.len() as i64;
        let adj = -s + (l - 1);
        if s >= 0 && adj >= -6 {
            return format!("{sign}{}", plain_fraction(&c, s));
        }
        if !engineering {
            let mut out = String::from(sign);
            out.push_str(&c[..1]);
            if l > 1 {
                out.push('.');
                out.push_str(&c[1..]);
            }
            out.push_str(&format!("E{}{}", if adj >= 0 { "+" } else { "-" }, adj.abs()));
            return out;
        }
        let k = adj.rem_euclid(3);
        if self.unscaled.is_zero() {
            return match k {
                0 => format!("0E{}", exponent_text(adj)),
                1 => format!("0.00E{}", exponent_text(adj + 2)),
                _ => format!("0.0E{}", exponent_text(adj + 1)),
            };
        }
        let int_len = (k + 1) as usize;
        let mut out = String::from(sign);
        if c.len() <= int_len {
            out.push_str(&c);
            out.extend(std::iter::repeat_n('0', int_len - c.len()));
        } else {
            out.push_str(&c[..int_len]);
            out.push('.');
            out.push_str(&c[int_len..]);
        }
        let e = adj - k;
        if e != 0 {
            out.push('E');
            out.push_str(&exponent_text(e));
        }
        out
    }

    /// toString()
    pub fn to_java_string(&self) -> String {
        self.layout(false)
    }

    /// toEngineeringString()
    pub fn to_engineering_string(&self) -> String {
        self.layout(true)
    }

    /// toPlainString(): refused where Java cannot build so long a String
    pub fn to_plain_string(&self) -> Result<String, Exception> {
        let s = i64::from(self.scale);
        let c = self.unscaled.abs().to_string();
        let sign = if self.unscaled.is_negative() { "-" } else { "" };
        let length = if s <= 0 {
            if self.unscaled.is_zero() {
                1
            } else {
                c.len() as i64 - s
            }
        } else {
            (c.len() as i64).max(s + 1) + 1
        };
        if length + sign.len() as i64 > MAX {
            return Err(Exception::OutOfMemory("too large to fit in a String".to_string()));
        }
        if length > 1 << 28 {
            return Err(Exception::OutOfMemory("Java heap space".to_string()));
        }
        Ok(if s <= 0 {
            if self.unscaled.is_zero() {
                "0".to_string()
            } else {
                format!("{sign}{c}{}", "0".repeat((-s) as usize))
            }
        } else {
            format!("{sign}{}", plain_fraction(&c, s))
        })
    }

    // ---- arithmetic (spec §7) ----

    /// The two unscaled values at the larger scale
    fn aligned(&self, other: &BigDecimal) -> Result<(BigInteger, BigInteger, i32), Exception> {
        let (sa, sb) = (i64::from(self.scale), i64::from(other.scale));
        if sa == sb {
            return Ok((self.unscaled.clone(), other.unscaled.clone(), self.scale));
        }
        if (sa - sb).abs() > MAX {
            return Err(Exception::arithmetic(UNDERFLOW));
        }
        if sa > sb {
            let b = other.unscaled.multiply(&pow10((sa - sb) as u64)?)?;
            Ok((self.unscaled.clone(), b, self.scale))
        } else {
            let a = self.unscaled.multiply(&pow10((sb - sa) as u64)?)?;
            Ok((a, other.unscaled.clone(), other.scale))
        }
    }

    pub fn add(&self, other: &BigDecimal) -> Result<BigDecimal, Exception> {
        let (a, b, scale) = self.aligned(other)?;
        Ok(BigDecimal::new(a.add(&b)?, scale))
    }

    pub fn subtract(&self, other: &BigDecimal) -> Result<BigDecimal, Exception> {
        self.add(&other.negate())
    }

    pub fn add_mc(&self, other: &BigDecimal, mc: &MathContext) -> Result<BigDecimal, Exception> {
        if mc.precision() == 0 {
            return self.add(other);
        }
        let (sa, sb) = (i64::from(self.scale), i64::from(other.scale));
        if (sa - sb).abs() > MAX {
            return Err(Exception::arithmetic(UNDERFLOW));
        }
        if !self.is_zero() && !other.is_zero() {
            if let Some(sum) = self.add_far(other, mc)? {
                return Ok(sum);
            }
        }
        let (a, b, scale) = self.aligned(other)?;
        let sum = a.add(&b)?;
        if sum.is_zero() {
            return Ok(BigDecimal::new(sum, scale));
        }
        let (u, s) = round_to(sum, i64::from(scale), mc)?;
        Ok(BigDecimal::new(u, context_scale(s)?))
    }

    /// A sum whose smaller operand lies wholly below every digit the
    /// rounded result can keep and below the larger operand's last digit:
    /// that operand only decides the rounding, as a nonzero digit far
    /// below (the far-away operand of spec §7.1)
    fn add_far(&self, other: &BigDecimal, mc: &MathContext) -> Result<Option<BigDecimal>, Exception> {
        let (big, small) = if self.adjusted() >= other.adjusted() { (self, other) } else { (other, self) };
        let k = big.adjusted() - i64::from(mc.precision());
        let j = k.min(-i64::from(big.scale)) - 1;
        if small.adjusted() >= j {
            return Ok(None);
        }
        let sticky_scale = 1 - j;
        let sticky = BigInteger::from_i64(if small.unscaled.is_negative() { -1 } else { 1 });
        let up = big.unscaled.multiply(&pow10((sticky_scale - i64::from(big.scale)) as u64)?)?;
        let sum = up.add(&sticky)?;
        let (u, s) = round_to(sum, sticky_scale, mc)?;
        Ok(Some(BigDecimal::new(u, context_scale(s)?)))
    }

    pub fn subtract_mc(&self, other: &BigDecimal, mc: &MathContext) -> Result<BigDecimal, Exception> {
        self.add_mc(&other.negate(), mc)
    }

    pub fn multiply(&self, other: &BigDecimal) -> Result<BigDecimal, Exception> {
        let ps = i64::from(self.scale) + i64::from(other.scale);
        if self.is_zero() || other.is_zero() {
            return Ok(BigDecimal::new(BigInteger::zero(), saturate(ps)));
        }
        let scale = exact_scale(ps)?;
        Ok(BigDecimal::new(self.unscaled.multiply(&other.unscaled)?, scale))
    }

    pub fn multiply_mc(&self, other: &BigDecimal, mc: &MathContext) -> Result<BigDecimal, Exception> {
        if mc.precision() == 0 {
            return self.multiply(other);
        }
        let ps = i64::from(self.scale) + i64::from(other.scale);
        if self.is_zero() || other.is_zero() {
            return Ok(BigDecimal::new(BigInteger::zero(), saturate(ps)));
        }
        context_scale(ps)?;
        let (u, s) = round_to(self.unscaled.multiply(&other.unscaled)?, ps, mc)?;
        Ok(BigDecimal::new(u, context_scale(s)?))
    }

    fn check_divisor(&self, divisor: &BigDecimal) -> Result<(), Exception> {
        if divisor.is_zero() {
            return Err(Exception::arithmetic(if self.is_zero() { DIVISION_UNDEFINED } else { DIVISION_BY_ZERO }));
        }
        Ok(())
    }

    /// divide(BigDecimal): the exact quotient, if it terminates (§7.3)
    pub fn divide(&self, divisor: &BigDecimal) -> Result<BigDecimal, Exception> {
        self.check_divisor(divisor)?;
        let ps = i64::from(self.scale) - i64::from(divisor.scale);
        if self.is_zero() {
            return Ok(BigDecimal::new(BigInteger::zero(), saturate(ps)));
        }
        let g = self.unscaled.gcd(&divisor.unscaled);
        let a = self.unscaled.divide(&g)?;
        let mut b = divisor.unscaled.divide(&g)?;
        if b.is_negative() {
            b = b.negate();
        }
        let a = if divisor.unscaled.is_negative() { a.negate() } else { a };
        // the reduced divisor must be 2^i 5^j
        let twos = b.lowest_set_bit().max(0) as u64;
        let mut rest = b.shift_right(twos as i32)?;
        let mut fives = 0u64;
        let five = BigInteger::from_i64(5);
        loop {
            let (q, r) = rest.divide_and_remainder(&five)?;
            if !r.is_zero() {
                break;
            }
            rest = q;
            fives += 1;
        }
        if rest != BigInteger::one() {
            return Err(Exception::arithmetic(NON_TERMINATING));
        }
        let k = twos.max(fives);
        let q = a.multiply(&pow10(k)?.divide(&b)?)?;
        let (stripped, zeros) = strip_zeros(&q);
        let s_star = ps + k as i64 - zeros as i64;
        let scale = ps.max(s_star);
        if scale > MAX {
            return Err(Exception::arithmetic(NON_TERMINATING));
        }
        if scale < MIN {
            return Err(Exception::arithmetic(OVERFLOW));
        }
        let u = stripped.multiply(&pow10((scale - s_star) as u64)?)?;
        Ok(BigDecimal::new(u, scale as i32))
    }

    /// divide(BigDecimal, MathContext) (§7.4, §10.3)
    pub fn divide_mc(&self, divisor: &BigDecimal, mc: &MathContext) -> Result<BigDecimal, Exception> {
        self.check_divisor(divisor)?;
        if mc.precision() == 0 {
            return self.divide(divisor);
        }
        let ps = i64::from(self.scale) - i64::from(divisor.scale);
        if self.is_zero() {
            return Ok(BigDecimal::new(BigInteger::zero(), saturate(ps)));
        }
        if ps < MIN {
            return Err(Exception::arithmetic(UNDERFLOW));
        }
        let p = i64::from(mc.precision());
        let (ua, ub) = (self.unscaled.abs(), divisor.unscaled.abs());
        // e = floor(log10(|ua| / |ub|))
        let e0 = digits(&ua) as i64 - digits(&ub) as i64;
        let below = if e0 >= 0 {
            ua.compare(&ub.multiply(&pow10(e0 as u64)?)?) == Ordering::Less
        } else {
            ua.multiply(&pow10((-e0) as u64)?)?.compare(&ub) == Ordering::Less
        };
        let e = if below { e0 - 1 } else { e0 };
        let mut t = ps + p - 1 - e;
        if t > MAX {
            return Err(Exception::arithmetic(OVERFLOW));
        }
        let shift = t - ps;
        let (n, d) = if shift >= 0 {
            (self.unscaled.multiply(&pow10(shift as u64)?)?, divisor.unscaled.clone())
        } else {
            (self.unscaled.clone(), divisor.unscaled.multiply(&pow10((-shift) as u64)?)?)
        };
        let (mut q, inexact) = div_round(&n, &d, mc.rounding_mode())?;
        if digits(&q) as i64 > p {
            q = q.divide(&ten())?;
            t -= 1;
        }
        if inexact {
            return Ok(BigDecimal::new(q, context_scale(t)?));
        }
        // an exact quotient: the scale closest to ps within p digits
        let (stripped, zeros) = strip_zeros(&q);
        let s_star = t - zeros as i64;
        let d_star = digits(&stripped) as i64;
        let scale = ps.clamp(s_star, s_star + p - d_star);
        let u = stripped.multiply(&pow10((scale - s_star) as u64)?)?;
        Ok(BigDecimal::new(u, context_scale(scale)?))
    }

    /// divideToIntegralValue, with or without a context (§7.5)
    fn integral(&self, divisor: &BigDecimal, mc: &MathContext) -> Result<BigDecimal, Exception> {
        self.check_divisor(divisor)?;
        let ps = i64::from(self.scale) - i64::from(divisor.scale);
        let p = i64::from(mc.precision());
        let zero = || Ok(BigDecimal::new(BigInteger::zero(), saturate(ps)));
        if self.is_zero() || self.adjusted() < divisor.adjusted() {
            return zero();
        }
        let k = i64::from(divisor.scale) - i64::from(self.scale);
        let q = if k >= 0 {
            self.unscaled.multiply(&pow10(k as u64)?)?.divide(&divisor.unscaled)?
        } else {
            self.unscaled.divide(&divisor.unscaled.multiply(&pow10((-k) as u64)?)?)?
        };
        if q.is_zero() {
            return zero();
        }
        let (stripped, zeros) = strip_zeros(&q);
        let s_star = -(zeros as i64);
        let d = digits(&stripped) as i64;
        let scale = if p > 0 {
            if d > p {
                return Err(Exception::arithmetic(DIVISION_IMPOSSIBLE));
            }
            ps.clamp(s_star, s_star + p - d)
        } else {
            ps.max(s_star)
        };
        let u = stripped.multiply(&pow10((scale - s_star) as u64)?)?;
        Ok(BigDecimal::new(u, exact_scale(scale)?))
    }

    pub fn divide_to_integral_value(&self, divisor: &BigDecimal) -> Result<BigDecimal, Exception> {
        self.integral(divisor, &MathContext::UNLIMITED)
    }

    pub fn divide_to_integral_value_mc(&self, divisor: &BigDecimal, mc: &MathContext) -> Result<BigDecimal, Exception> {
        self.integral(divisor, mc)
    }

    /// divideAndRemainder (§7.6, §7.7): the integral quotient and
    /// this − quotient × divisor, exact
    pub fn divide_and_remainder_mc(&self, divisor: &BigDecimal, mc: &MathContext) -> Result<(BigDecimal, BigDecimal), Exception> {
        let q = self.integral(divisor, mc)?;
        let r = self.subtract(&q.multiply(divisor)?)?;
        Ok((q, r))
    }

    pub fn divide_and_remainder(&self, divisor: &BigDecimal) -> Result<(BigDecimal, BigDecimal), Exception> {
        self.divide_and_remainder_mc(divisor, &MathContext::UNLIMITED)
    }

    pub fn remainder(&self, divisor: &BigDecimal) -> Result<BigDecimal, Exception> {
        self.divide_and_remainder(divisor).map(|(_, r)| r)
    }

    pub fn remainder_mc(&self, divisor: &BigDecimal, mc: &MathContext) -> Result<BigDecimal, Exception> {
        self.divide_and_remainder_mc(divisor, mc).map(|(_, r)| r)
    }

    /// pow(n), exact (§7.8)
    pub fn pow(&self, n: i32) -> Result<BigDecimal, Exception> {
        if !(0..=999_999_999).contains(&n) {
            return Err(Exception::arithmetic(INVALID_OPERATION));
        }
        if n == 0 {
            return Ok(BigDecimal::one());
        }
        let ps = i64::from(self.scale) * i64::from(n);
        if self.is_zero() {
            return Ok(BigDecimal::new(BigInteger::zero(), saturate(ps)));
        }
        let scale = exact_scale(ps)?;
        Ok(BigDecimal::new(self.unscaled.pow(n)?, scale))
    }

    /// pow(n, MathContext): the X3.274 procedure (§7.9)
    pub fn pow_mc(&self, n: i32, mc: &MathContext) -> Result<BigDecimal, Exception> {
        let p = mc.precision();
        let magnitude = n.unsigned_abs();
        if magnitude > 999_999_999 || (p == 0 && n < 0) {
            return Err(Exception::arithmetic(INVALID_OPERATION));
        }
        let elength = magnitude.checked_ilog10().map_or(1, |l| l + 1) as i32;
        if p > 0 && elength > p {
            return Err(Exception::arithmetic(INVALID_OPERATION));
        }
        if n == 0 {
            return Ok(BigDecimal::one());
        }
        if p == 0 {
            return self.pow(n);
        }
        let work_precision = i64::from(p) + i64::from(elength) + 1;
        if work_precision > MAX {
            return Err(Exception::IllegalArgument("Digits < 0".to_string()));
        }
        let work = MathContext::new(work_precision as i32, mc.rounding_mode())?;
        let top = 31 - magnitude.leading_zeros();
        let mut acc = BigDecimal::one();
        for bit in (0..=top).rev() {
            if bit != top {
                acc = acc.multiply_mc(&acc, &work)?;
            }
            if magnitude >> bit & 1 == 1 {
                acc = acc.multiply_mc(self, &work)?;
            }
        }
        if n < 0 {
            acc = BigDecimal::one().divide_mc(&acc, &work)?;
        }
        acc.round(mc)
    }

    /// round(mc) and plus(mc) (§7.10)
    pub fn round(&self, mc: &MathContext) -> Result<BigDecimal, Exception> {
        if mc.precision() == 0 || self.is_zero() {
            return Ok(self.clone());
        }
        let (u, s) = round_to(self.unscaled.clone(), i64::from(self.scale), mc)?;
        Ok(BigDecimal::new(u, context_scale(s)?))
    }

    pub fn negate(&self) -> BigDecimal {
        BigDecimal::new(self.unscaled.negate(), self.scale)
    }

    pub fn abs(&self) -> BigDecimal {
        BigDecimal::new(self.unscaled.abs(), self.scale)
    }

    pub fn negate_mc(&self, mc: &MathContext) -> Result<BigDecimal, Exception> {
        self.negate().round(mc)
    }

    pub fn abs_mc(&self, mc: &MathContext) -> Result<BigDecimal, Exception> {
        self.abs().round(mc)
    }

    /// setScale(newScale, mode) (§7.11)
    pub fn set_scale(&self, new_scale: i32, mode: RoundingMode) -> Result<BigDecimal, Exception> {
        if new_scale == self.scale {
            return Ok(self.clone());
        }
        if self.is_zero() {
            return Ok(BigDecimal::new(BigInteger::zero(), new_scale));
        }
        let diff = i64::from(self.scale) - i64::from(new_scale);
        if diff < 0 {
            let u = self.unscaled.multiply(&pow10((-diff) as u64)?)?;
            return Ok(BigDecimal::new(u, new_scale));
        }
        if diff > MAX {
            return Err(Exception::arithmetic(UNDERFLOW));
        }
        let (q, _) = div_round(&self.unscaled, &pow10(diff as u64)?, mode)?;
        Ok(BigDecimal::new(q, new_scale))
    }

    /// stripTrailingZeros (§7.12)
    pub fn strip_trailing_zeros(&self) -> Result<BigDecimal, Exception> {
        if self.is_zero() {
            return Ok(BigDecimal::zero());
        }
        let (stripped, zeros) = strip_zeros(&self.unscaled);
        let scale = i64::from(self.scale) - zeros as i64;
        if scale < MIN {
            return Err(Exception::arithmetic(OVERFLOW));
        }
        Ok(BigDecimal::new(stripped, scale as i32))
    }

    /// movePointRight(n): this × 10^n with a scale never below zero
    pub fn move_point_right(&self, n: i32) -> Result<BigDecimal, Exception> {
        let scale = i64::from(self.scale) - i64::from(n);
        if self.is_zero() {
            return Ok(BigDecimal::new(BigInteger::zero(), saturate(scale).max(0)));
        }
        let scale = exact_scale(scale)?;
        let moved = BigDecimal::new(self.unscaled.clone(), scale);
        if scale < 0 {
            moved.set_scale(0, RoundingMode::Unnecessary)
        } else {
            Ok(moved)
        }
    }

    /// movePointLeft(n): movePointRight of n negated as an int
    pub fn move_point_left(&self, n: i32) -> Result<BigDecimal, Exception> {
        self.move_point_right(n.wrapping_neg())
    }

    /// scaleByPowerOfTen(n): the digits kept, the scale lowered by n
    pub fn scale_by_power_of_ten(&self, n: i32) -> Result<BigDecimal, Exception> {
        let scale = i64::from(self.scale) - i64::from(n);
        if self.is_zero() {
            return Ok(BigDecimal::new(BigInteger::zero(), saturate(scale)));
        }
        Ok(BigDecimal::new(self.unscaled.clone(), exact_scale(scale)?))
    }

    /// ulp(): one unit in the last place
    pub fn ulp(&self) -> BigDecimal {
        BigDecimal::new(BigInteger::one(), self.scale)
    }

    // ---- comparison (spec §8) ----

    pub fn compare(&self, other: &BigDecimal) -> Ordering {
        let (a, b) = (self.signum(), other.signum());
        if a != b {
            return a.cmp(&b);
        }
        if a == 0 {
            return Ordering::Equal;
        }
        let magnitude = match self.adjusted().cmp(&other.adjusted()) {
            Ordering::Equal => {
                // equal adjusted exponents: the scales differ by no more
                // than the digit counts
                let (x, y) = (self.unscaled.abs(), other.unscaled.abs());
                let diff = i64::from(self.scale) - i64::from(other.scale);
                let scaled = |v: BigInteger, by: i64| v.multiply(&pow10(by as u64).expect("a small power")).expect("a small product");
                if diff >= 0 {
                    x.compare(&scaled(y, diff))
                } else {
                    scaled(x, -diff).compare(&y)
                }
            }
            other => other,
        };
        if a < 0 {
            magnitude.reverse()
        } else {
            magnitude
        }
    }

    /// compareTo: exactly -1, 0 or 1
    pub fn compare_to(&self, other: &BigDecimal) -> i32 {
        self.compare(other) as i32
    }

    /// max: the receiver when they compare equal
    pub fn max(&self, other: &BigDecimal) -> BigDecimal {
        if self.compare(other) == Ordering::Less {
            other.clone()
        } else {
            self.clone()
        }
    }

    /// min: the receiver when they compare equal
    pub fn min(&self, other: &BigDecimal) -> BigDecimal {
        if self.compare(other) == Ordering::Greater {
            other.clone()
        } else {
            self.clone()
        }
    }

    /// hashCode: 31 × the unscaled value's hash + the scale
    pub fn hash_code(&self) -> i32 {
        self.unscaled.hash_code().wrapping_mul(31).wrapping_add(self.scale)
    }

    // ---- conversions (spec §9) ----

    /// toBigInteger: the integer part, truncated toward zero
    pub fn to_big_integer(&self) -> Result<BigInteger, Exception> {
        if self.scale <= 0 {
            self.unscaled.multiply(&pow10(u64::from(self.scale.unsigned_abs()))?)
        } else {
            self.unscaled.divide(&pow10(self.scale as u64)?)
        }
    }

    /// toBigIntegerExact: a nonzero fraction is `Rounding necessary`
    pub fn to_big_integer_exact(&self) -> Result<BigInteger, Exception> {
        if self.scale <= 0 {
            return self.to_big_integer();
        }
        let (q, r) = self.unscaled.divide_and_remainder(&pow10(self.scale as u64)?)?;
        if !r.is_zero() {
            return Err(Exception::arithmetic(ROUNDING_NECESSARY));
        }
        Ok(q)
    }

    /// The low 64 bits of the truncated integer part (10^k has k trailing
    /// zero bits, so a scale of −64 or less leaves none)
    pub fn long_value(&self) -> i64 {
        if self.is_zero() || self.scale <= -64 || (self.scale > 0 && self.adjusted() < 0) {
            return 0;
        }
        self.to_big_integer().map_or(0, |v| v.long_value())
    }

    pub fn int_value(&self) -> i32 {
        self.long_value() as i32
    }

    /// The integer value for the *ValueExact methods: a value of 10^19 or
    /// more is `Overflow` at once, then a fraction is `Rounding necessary`,
    /// then the range is checked (the golden file's order)
    fn exact_integer(&self, min: i64, max: i64) -> Result<i64, Exception> {
        if self.is_zero() {
            return Ok(0);
        }
        if self.adjusted() >= 19 {
            return Err(Exception::arithmetic(OVERFLOW));
        }
        if self.scale > 0 {
            if self.adjusted() < 0 {
                return Err(Exception::arithmetic(ROUNDING_NECESSARY));
            }
            let (_, r) = self.unscaled.divide_and_remainder(&pow10(self.scale as u64)?)?;
            if !r.is_zero() {
                return Err(Exception::arithmetic(ROUNDING_NECESSARY));
            }
        }
        let v = self.to_big_integer()?;
        let in_range = v.compare(&BigInteger::from_i64(min)) != Ordering::Less && v.compare(&BigInteger::from_i64(max)) != Ordering::Greater;
        if in_range {
            Ok(v.long_value())
        } else {
            Err(Exception::arithmetic(OVERFLOW))
        }
    }

    pub fn long_value_exact(&self) -> Result<i64, Exception> {
        self.exact_integer(i64::MIN, i64::MAX)
    }

    pub fn int_value_exact(&self) -> Result<i32, Exception> {
        self.exact_integer(i64::from(i32::MIN), i64::from(i32::MAX)).map(|v| v as i32)
    }

    pub fn short_value_exact(&self) -> Result<i16, Exception> {
        self.exact_integer(i64::from(i16::MIN), i64::from(i16::MAX)).map(|v| v as i16)
    }

    pub fn byte_value_exact(&self) -> Result<i8, Exception> {
        self.exact_integer(i64::from(i8::MIN), i64::from(i8::MAX)).map(|v| v as i8)
    }

    /// The value as a positive integer q and a binary exponent e with
    /// |value| ≈ q × 2^e, q holding at least `bits` bits, and whether a
    /// nonzero remainder was dropped: None for a value too far out to
    /// matter (with whether it is too large, rather than too small)
    fn binary(&self, bits: u64) -> Result<(BigInteger, i64, bool), bool> {
        let adj = self.adjusted();
        if adj > 400 {
            return Err(true);
        }
        if adj < -400 {
            return Err(false);
        }
        let u = self.unscaled.abs();
        if self.scale <= 0 {
            let v = u.multiply(&pow10(u64::from(self.scale.unsigned_abs())).expect("a small power")).expect("a small product");
            return Ok((v, 0, false));
        }
        let d = pow10(self.scale as u64).expect("a power below the adjusted exponent's range");
        let shift = (bits as i64 + d.bit_length() as i64 - u.bit_length() as i64).max(0);
        let (q, r) = u.shift_left(shift as i32).expect("a bounded shift").divide_and_remainder(&d).expect("a nonzero divisor");
        Ok((q, -shift, !r.is_zero()))
    }

    /// doubleValue: correctly rounded, ties to even
    pub fn double_value(&self) -> f64 {
        if self.is_zero() {
            return 0.0;
        }
        let magnitude = match self.binary(64) {
            Ok((q, e, sticky)) => f64::from_bits(round_binary(&q, e, sticky, 53, 1022, 11)),
            Err(true) => f64::INFINITY,
            Err(false) => 0.0,
        };
        if self.unscaled.is_negative() {
            -magnitude
        } else {
            magnitude
        }
    }

    /// floatValue: correctly rounded, ties to even
    pub fn float_value(&self) -> f32 {
        if self.is_zero() {
            return 0.0;
        }
        let magnitude = match self.binary(64) {
            Ok((q, e, sticky)) => f32::from_bits(round_binary(&q, e, sticky, 24, 126, 8) as u32),
            Err(true) => f32::INFINITY,
            Err(false) => 0.0,
        };
        if self.unscaled.is_negative() {
            -magnitude
        } else {
            magnitude
        }
    }
}

/// The NullPointerException message of a method given a null BigDecimal
/// argument (spec §12), `with_context` for its MathContext overload; a
/// null MathContext is `NULL_CONTEXT`, a null RoundingMode `NULL_MODE`.
pub fn null_argument_message(method: &str, with_context: bool) -> Option<&'static str> {
    Some(match (method, with_context) {
        ("<init>", _) => "Cannot invoke \"String.toCharArray()\" because \"val\" is null",
        ("add", false) => "Cannot read field \"intCompact\" because \"augend\" is null",
        ("add", true) => "Cannot invoke \"java.math.BigDecimal.signum()\" because \"augend\" is null",
        ("subtract", false) => "Cannot read field \"intCompact\" because \"subtrahend\" is null",
        ("subtract", true) => "Cannot invoke \"java.math.BigDecimal.negate()\" because \"subtrahend\" is null",
        ("multiply", _) => "Cannot read field \"scale\" because \"multiplicand\" is null",
        ("divide", false) => "Cannot invoke \"java.math.BigDecimal.signum()\" because \"divisor\" is null",
        ("divide", true) | ("divideToIntegralValue" | "remainder" | "divideAndRemainder", false) => {
            "Cannot read field \"scale\" because \"divisor\" is null"
        }
        ("divideToIntegralValue" | "remainder" | "divideAndRemainder", true) => "Cannot read field \"intCompact\" because \"val\" is null",
        ("compareTo" | "max" | "min", _) => "Cannot read field \"scale\" because \"val\" is null",
        _ => return None,
    })
}

/// A null MathContext argument's NullPointerException message
pub const NULL_CONTEXT: &str = "Cannot read field \"precision\" because \"mc\" is null";

/// setScale given a null RoundingMode
pub const NULL_MODE: &str = "Cannot read field \"oldMode\" because \"roundingMode\" is null";

/// The IEEE bits of q × 2^e (q > 0, `sticky` for a dropped nonzero
/// remainder below it) rounded to nearest even, in a format of `p`
/// significand bits, minimum normal exponent −`emin` and `ebits` exponent
/// bits; subnormals and overflow to infinity included.
fn round_binary(q: &BigInteger, e: i64, sticky: bool, p: i64, emin: i64, ebits: u32) -> u64 {
    let b = q.bit_length() as i64;
    let top = b - 1 + e;
    let max_exp = (1i64 << (ebits - 1)) - 1;
    if top > max_exp {
        return infinity_bits(p, ebits);
    }
    // the significand bits kept: p for a normal value, fewer below
    let keep = if top < -emin { p - (-emin - top) } else { p };
    if keep < 0 {
        return 0;
    }
    let drop = b - keep;
    let (mut m, round_up) = if drop > 0 {
        let m = q.shift_right(drop as i32).expect("a bounded shift");
        let half = q.test_bit((drop - 1) as i32).expect("a bit");
        let rest = sticky || (drop > 1 && q.lowest_set_bit() < (drop - 1) as i32);
        let odd = m.test_bit(0).expect("a bit");
        (m.long_value() as u64, half && (rest || odd))
    } else {
        ((q.long_value() as u64) << (-drop) as u32, false)
    };
    if round_up {
        m += 1;
    }
    let mut exponent = top;
    if keep == p {
        if m >> p == 1 {
            // a carry into a new bit
            m >>= 1;
            exponent += 1;
            if exponent > max_exp {
                return infinity_bits(p, ebits);
            }
        }
        let biased = (exponent + max_exp) as u64;
        (biased << (p - 1)) | (m & ((1u64 << (p - 1)) - 1))
    } else {
        // subnormal: m units of the smallest subnormal (a carry to 2^(p-1)
        // is the smallest normal)
        m
    }
}

fn infinity_bits(p: i64, ebits: u32) -> u64 {
    ((1u64 << ebits) - 1) << (p - 1)
}

/// digits with a point s places from the right, zero-padded (plain form)
fn plain_fraction(c: &str, s: i64) -> String {
    if s == 0 {
        return c.to_string();
    }
    let l = c.len() as i64;
    if l > s {
        let point = (l - s) as usize;
        format!("{}.{}", &c[..point], &c[point..])
    } else {
        format!("0.{}{}", "0".repeat((s - l) as usize), c)
    }
}

fn exponent_text(e: i64) -> String {
    if e >= 0 {
        format!("+{e}")
    } else {
        format!("-{}", -e)
    }
}

/// The exponent after `e`/`E`: an optional sign and at most 10 digits
/// after leading zeros (§3.2)
fn parse_exponent(s: &[u16]) -> Result<i64, Exception> {
    let (negative, digits) = match s.first() {
        Some(&0x2d) => (true, &s[1..]),
        Some(&0x2b) => (false, &s[1..]),
        _ => (false, s),
    };
    if digits.is_empty() {
        return Err(Exception::NumberFormatNull);
    }
    let mut value = 0i64;
    let mut count = 0;
    for &c in digits {
        let Some(d) = crate::digit::digit(c, 10) else {
            return Err(Exception::number_format("Not a digit."));
        };
        if count == 0 && d == 0 {
            continue;
        }
        count += 1;
        if count > 10 {
            return Err(Exception::number_format("Too many nonzero exponent digits."));
        }
        value = value * 10 + i64::from(d);
    }
    Ok(if negative { -value } else { value })
}

#[cfg(test)]
mod tests;
