// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-math/biginteger.md
// No Elastic source code consulted. No JDK source code consulted.

//! `java.math.BigInteger`: an arbitrary-precision signed integer, its
//! arithmetic, its two's-complement bit operations (infinite sign
//! extension), its conversions and string forms, with the JDK's messages.
//!
//! The value is a sign and a magnitude of 32-bit limbs, least significant
//! first, without high zero limbs; zero has no limbs and is never
//! negative. Magnitudes below 2^2147483647 are supported (spec §2).

use std::cmp::Ordering;

use crate::Exception;

/// Integer.MAX_VALUE: a magnitude has at most this many bits
const MAX_BITS: u64 = i32::MAX as u64;

const OVERFLOW: &str = "BigInteger would overflow supported range";
const DIVIDE_BY_ZERO: &str = "BigInteger divide by zero";
const MODULUS_NOT_POSITIVE: &str = "BigInteger: modulus not positive";
const NOT_INVERTIBLE: &str = "BigInteger not invertible.";
const NEGATIVE_BIT_ADDRESS: &str = "Negative bit address";

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct BigInteger {
    negative: bool,
    mag: Vec<u32>,
}

// ---- magnitudes: little-endian limbs without high zeros ----

fn trim(v: &mut Vec<u32>) {
    while v.last() == Some(&0) {
        v.pop();
    }
}

fn mag_cmp(a: &[u32], b: &[u32]) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.iter().rev().cmp(b.iter().rev()))
}

fn mag_bits(a: &[u32]) -> u64 {
    match a.last() {
        None => 0,
        Some(top) => (a.len() as u64 - 1) * 32 + u64::from(32 - top.leading_zeros()),
    }
}

fn mag_add(a: &[u32], b: &[u32]) -> Vec<u32> {
    let (long, short) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let mut out = Vec::with_capacity(long.len() + 1);
    let mut carry = 0u64;
    for (i, &x) in long.iter().enumerate() {
        let s = u64::from(x) + u64::from(short.get(i).copied().unwrap_or(0)) + carry;
        out.push(s as u32);
        carry = s >> 32;
    }
    if carry != 0 {
        out.push(carry as u32);
    }
    out
}

/// a - b, for a >= b
fn mag_sub(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len());
    let mut borrow = 0i64;
    for (i, &x) in a.iter().enumerate() {
        let d = i64::from(x) - i64::from(b.get(i).copied().unwrap_or(0)) - borrow;
        out.push(d as u32);
        borrow = i64::from(d < 0);
    }
    trim(&mut out);
    out
}

fn mag_mul(a: &[u32], b: &[u32]) -> Vec<u32> {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let mut out = vec![0u32; a.len() + b.len()];
    for (i, &x) in a.iter().enumerate() {
        let mut carry = 0u64;
        for (j, &y) in b.iter().enumerate() {
            let t = u64::from(x) * u64::from(y) + u64::from(out[i + j]) + carry;
            out[i + j] = t as u32;
            carry = t >> 32;
        }
        out[i + b.len()] = carry as u32;
    }
    trim(&mut out);
    out
}

fn mag_mul_small(a: &[u32], m: u32, add: u32) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len() + 1);
    let mut carry = u64::from(add);
    for &x in a {
        let t = u64::from(x) * u64::from(m) + carry;
        out.push(t as u32);
        carry = t >> 32;
    }
    if carry != 0 {
        out.push(carry as u32);
    }
    out
}

fn mag_divrem_small(a: &[u32], d: u32) -> (Vec<u32>, u32) {
    let mut q = vec![0u32; a.len()];
    let mut r = 0u64;
    for i in (0..a.len()).rev() {
        let cur = (r << 32) | u64::from(a[i]);
        q[i] = (cur / u64::from(d)) as u32;
        r = cur % u64::from(d);
    }
    trim(&mut q);
    (q, r as u32)
}

fn shl_bits(a: &[u32], s: u32) -> Vec<u32> {
    if s == 0 {
        return a.to_vec();
    }
    let mut out = Vec::with_capacity(a.len() + 1);
    let mut carry = 0u32;
    for &x in a {
        out.push((x << s) | carry);
        carry = x >> (32 - s);
    }
    out.push(carry);
    out
}

/// Long division (Knuth's algorithm D): the quotient and the remainder.
fn mag_divrem(u: &[u32], v: &[u32]) -> (Vec<u32>, Vec<u32>) {
    assert!(!v.is_empty(), "division by a zero magnitude");
    if mag_cmp(u, v) == Ordering::Less {
        return (Vec::new(), u.to_vec());
    }
    if v.len() == 1 {
        let (q, r) = mag_divrem_small(u, v[0]);
        return (q, if r == 0 { Vec::new() } else { vec![r] });
    }
    let n = v.len();
    let m = u.len() - n;
    let s = v[n - 1].leading_zeros();
    let mut vn = shl_bits(v, s);
    vn.truncate(n);
    let mut un = shl_bits(u, s);
    if un.len() == u.len() {
        un.push(0);
    }
    let mut q = vec![0u32; m + 1];
    let base = 1u64 << 32;
    for j in (0..=m).rev() {
        let num = (u64::from(un[j + n]) << 32) | u64::from(un[j + n - 1]);
        let mut qhat = num / u64::from(vn[n - 1]);
        let mut rhat = num % u64::from(vn[n - 1]);
        while qhat >= base || qhat * u64::from(vn[n - 2]) > ((rhat << 32) | u64::from(un[j + n - 2])) {
            qhat -= 1;
            rhat += u64::from(vn[n - 1]);
            if rhat >= base {
                break;
            }
        }
        let mut borrow = 0i64;
        let mut carry = 0u64;
        for i in 0..n {
            let p = qhat * u64::from(vn[i]) + carry;
            carry = p >> 32;
            let t = i64::from(un[i + j]) - borrow - (p & 0xffff_ffff) as i64;
            un[i + j] = t as u32;
            borrow = i64::from(t < 0);
        }
        let t = i64::from(un[j + n]) - borrow - carry as i64;
        un[j + n] = t as u32;
        if t < 0 {
            qhat -= 1;
            let mut c = 0u64;
            for i in 0..n {
                let sum = u64::from(un[i + j]) + u64::from(vn[i]) + c;
                un[i + j] = sum as u32;
                c = sum >> 32;
            }
            un[j + n] = un[j + n].wrapping_add(c as u32);
        }
        q[j] = qhat as u32;
    }
    trim(&mut q);
    un.truncate(n);
    let mut r = mag_shr(&un, u64::from(s));
    trim(&mut r);
    (q, r)
}

fn mag_shl(a: &[u32], n: u64) -> Vec<u32> {
    if a.is_empty() {
        return Vec::new();
    }
    let limbs = (n / 32) as usize;
    let mut out = vec![0u32; limbs];
    out.extend(shl_bits(a, (n % 32) as u32));
    trim(&mut out);
    out
}

fn mag_shr(a: &[u32], n: u64) -> Vec<u32> {
    let limbs = n / 32;
    if limbs >= a.len() as u64 {
        return Vec::new();
    }
    let a = &a[limbs as usize..];
    let s = (n % 32) as u32;
    let mut out: Vec<u32> = if s == 0 {
        a.to_vec()
    } else {
        (0..a.len()).map(|i| (a[i] >> s) | a.get(i + 1).map_or(0, |&h| h << (32 - s))).collect()
    };
    trim(&mut out);
    out
}

/// Whether any of the low n bits is set
fn mag_low_bits_set(a: &[u32], n: u64) -> bool {
    let limbs = (n / 32) as usize;
    if a.iter().take(limbs).any(|&x| x != 0) {
        return true;
    }
    let s = (n % 32) as u32;
    s != 0 && a.get(limbs).is_some_and(|&x| x & ((1u32 << s) - 1) != 0)
}

fn mag_from_u64(v: u64) -> Vec<u32> {
    let mut out = vec![v as u32, (v >> 32) as u32];
    trim(&mut out);
    out
}

fn mag_one() -> Vec<u32> {
    vec![1]
}

impl BigInteger {
    pub fn zero() -> BigInteger {
        BigInteger::default()
    }

    pub fn one() -> BigInteger {
        BigInteger::from_i64(1)
    }

    pub fn ten() -> BigInteger {
        BigInteger::from_i64(10)
    }

    /// BigInteger.valueOf(long)
    pub fn from_i64(v: i64) -> BigInteger {
        BigInteger { negative: v < 0, mag: mag_from_u64(v.unsigned_abs()) }
    }

    pub fn from_u64(v: u64) -> BigInteger {
        BigInteger { negative: false, mag: mag_from_u64(v) }
    }

    fn new(negative: bool, mut mag: Vec<u32>) -> BigInteger {
        trim(&mut mag);
        let negative = negative && !mag.is_empty();
        BigInteger { negative, mag }
    }

    /// A result, refused beyond the supported range
    fn checked(negative: bool, mag: Vec<u32>) -> Result<BigInteger, Exception> {
        let v = BigInteger::new(negative, mag);
        if mag_bits(&v.mag) > MAX_BITS {
            return Err(Exception::arithmetic(OVERFLOW));
        }
        Ok(v)
    }

    pub fn is_zero(&self) -> bool {
        self.mag.is_empty()
    }

    pub fn is_negative(&self) -> bool {
        self.negative
    }

    /// The magnitude's limbs, least significant first
    pub fn magnitude(&self) -> &[u32] {
        &self.mag
    }

    /// A value from a sign and limbs (least significant first)
    pub fn from_parts(negative: bool, mag: Vec<u32>) -> Result<BigInteger, Exception> {
        BigInteger::checked(negative, mag)
    }

    // ---- parsing and printing (spec §3, §4) ----

    /// new BigInteger(String, radix), the string as UTF-16 units; the
    /// null check (the caller's) comes first.
    pub fn parse_utf16(s: &[u16], radix: i32) -> Result<BigInteger, Exception> {
        if !(2..=36).contains(&radix) {
            return Err(Exception::NumberFormat("Radix out of range".to_string()));
        }
        let radix = radix as u32;
        let (negative, rest) = match s.first() {
            Some(&c) if c == u16::from(b'-') => (true, &s[1..]),
            Some(&c) if c == u16::from(b'+') => (false, &s[1..]),
            _ => (false, s),
        };
        if rest.is_empty() {
            return Err(Exception::NumberFormat("Zero length BigInteger".to_string()));
        }
        if rest.iter().any(|&c| c == u16::from(b'-') || c == u16::from(b'+')) {
            return Err(Exception::NumberFormat("Illegal embedded sign character".to_string()));
        }
        let start = rest.iter().position(|&c| crate::digit::digit(c, radix) != Some(0)).unwrap_or(rest.len());
        let body = &rest[start..];
        let group = group_size(radix);
        let first = match body.len() % group {
            0 => group,
            r => r,
        };
        let mut mag: Vec<u32> = Vec::new();
        let mut at = 0;
        while at < body.len() {
            let end = if at == 0 { first.min(body.len()) } else { at + group };
            let chunk = &body[at..end];
            let mut value = 0u32;
            let mut scale = 1u32;
            for &c in chunk {
                let Some(d) = crate::digit::digit(c, radix) else {
                    let fragment = String::from_utf16_lossy(chunk);
                    return Err(Exception::NumberFormat(if radix == 10 {
                        format!("For input string: \"{fragment}\"")
                    } else {
                        format!("For input string: \"{fragment}\" under radix {radix}")
                    }));
                };
                value = value * radix + d;
                scale *= radix;
            }
            mag = mag_mul_small(&mag, scale, value);
            trim(&mut mag);
            at = end;
        }
        BigInteger::checked(negative, mag)
    }

    /// new BigInteger(String, radix)
    pub fn parse(s: &str, radix: i32) -> Result<BigInteger, Exception> {
        let units: Vec<u16> = s.encode_utf16().collect();
        BigInteger::parse_utf16(&units, radix)
    }

    /// toString(radix): a radix outside 2..=36 prints in base 10
    pub fn to_string_radix(&self, radix: i32) -> String {
        let radix = if (2..=36).contains(&radix) { radix as u32 } else { 10 };
        if self.mag.is_empty() {
            return "0".to_string();
        }
        let group = group_size(radix);
        let chunk_base = radix.pow(group as u32);
        let mut chunks = Vec::new();
        let mut rest = self.mag.clone();
        while !rest.is_empty() {
            let (q, r) = mag_divrem_small(&rest, chunk_base);
            chunks.push(r);
            rest = q;
        }
        let mut out = String::new();
        if self.negative {
            out.push('-');
        }
        for (i, &chunk) in chunks.iter().rev().enumerate() {
            let digits = radix_digits(chunk, radix);
            if i > 0 {
                out.extend(std::iter::repeat_n('0', group - digits.len()));
            }
            out.push_str(&digits);
        }
        out
    }

    // ---- arithmetic (spec §5) ----

    pub fn signum(&self) -> i32 {
        if self.mag.is_empty() {
            0
        } else if self.negative {
            -1
        } else {
            1
        }
    }

    pub fn negate(&self) -> BigInteger {
        BigInteger::new(!self.negative, self.mag.clone())
    }

    pub fn abs(&self) -> BigInteger {
        BigInteger::new(false, self.mag.clone())
    }

    pub fn add(&self, v: &BigInteger) -> Result<BigInteger, Exception> {
        if self.negative == v.negative {
            return BigInteger::checked(self.negative, mag_add(&self.mag, &v.mag));
        }
        Ok(match mag_cmp(&self.mag, &v.mag) {
            Ordering::Equal => BigInteger::zero(),
            Ordering::Greater => BigInteger::new(self.negative, mag_sub(&self.mag, &v.mag)),
            Ordering::Less => BigInteger::new(v.negative, mag_sub(&v.mag, &self.mag)),
        })
    }

    pub fn subtract(&self, v: &BigInteger) -> Result<BigInteger, Exception> {
        self.add(&v.negate())
    }

    pub fn multiply(&self, v: &BigInteger) -> Result<BigInteger, Exception> {
        if mag_bits(&self.mag) + mag_bits(&v.mag) > MAX_BITS + 1 {
            return Err(Exception::arithmetic(OVERFLOW));
        }
        BigInteger::checked(self.negative != v.negative, mag_mul(&self.mag, &v.mag))
    }

    /// divideAndRemainder: the quotient truncated toward zero, and the
    /// remainder of the dividend's sign
    pub fn divide_and_remainder(&self, v: &BigInteger) -> Result<(BigInteger, BigInteger), Exception> {
        if v.mag.is_empty() {
            return Err(Exception::arithmetic(DIVIDE_BY_ZERO));
        }
        let (q, r) = mag_divrem(&self.mag, &v.mag);
        Ok((BigInteger::new(self.negative != v.negative, q), BigInteger::new(self.negative, r)))
    }

    pub fn divide(&self, v: &BigInteger) -> Result<BigInteger, Exception> {
        self.divide_and_remainder(v).map(|(q, _)| q)
    }

    pub fn remainder(&self, v: &BigInteger) -> Result<BigInteger, Exception> {
        self.divide_and_remainder(v).map(|(_, r)| r)
    }

    /// mod(m): the result in [0, m)
    pub fn modulo(&self, m: &BigInteger) -> Result<BigInteger, Exception> {
        if m.signum() <= 0 {
            return Err(Exception::arithmetic(MODULUS_NOT_POSITIVE));
        }
        let r = self.remainder(m)?;
        if r.negative {
            r.add(m)
        } else {
            Ok(r)
        }
    }

    pub fn gcd(&self, v: &BigInteger) -> BigInteger {
        let mut a = self.mag.clone();
        let mut b = v.mag.clone();
        while !b.is_empty() {
            let (_, r) = mag_divrem(&a, &b);
            a = b;
            b = r;
        }
        BigInteger::new(false, a)
    }

    pub fn pow(&self, exponent: i32) -> Result<BigInteger, Exception> {
        if exponent < 0 {
            return Err(Exception::arithmetic("Negative exponent"));
        }
        let e = exponent as u64;
        let negative = self.negative && e % 2 == 1;
        if e == 0 {
            return Ok(BigInteger::one());
        }
        let bits = mag_bits(&self.mag);
        if bits <= 1 {
            // 0, 1 and -1
            return Ok(BigInteger::new(negative, self.mag.clone()));
        }
        // the result has at least (bits - 1) * e + 1 bits
        if (bits - 1).saturating_mul(e) + 1 > MAX_BITS {
            return Err(Exception::arithmetic(OVERFLOW));
        }
        let zeros = mag_trailing_zeros(&self.mag);
        if zeros + 1 == bits {
            // a power of two: one shift
            return BigInteger::checked(negative, mag_shl(&mag_one(), zeros * e));
        }
        let mut result = mag_one();
        let mut base = self.mag.clone();
        let mut e = e;
        loop {
            if e & 1 == 1 {
                result = mag_mul(&result, &base);
                if mag_bits(&result) > MAX_BITS {
                    return Err(Exception::arithmetic(OVERFLOW));
                }
            }
            e >>= 1;
            if e == 0 {
                break;
            }
            base = mag_mul(&base, &base);
        }
        BigInteger::checked(negative, result)
    }

    /// modPow(exponent, m), its checks in the spec's order (§5.2)
    pub fn mod_pow(&self, exponent: &BigInteger, m: &BigInteger) -> Result<BigInteger, Exception> {
        if m.signum() <= 0 {
            return Err(Exception::arithmetic(MODULUS_NOT_POSITIVE));
        }
        if m.mag == mag_one() {
            return Ok(BigInteger::zero());
        }
        if exponent.is_zero() {
            return Ok(BigInteger::one());
        }
        let base = if exponent.negative { self.mod_inverse(m)? } else { self.modulo(m)? };
        let mut result = mag_one();
        let mut b = base.mag;
        let e = &exponent.mag;
        let total = mag_bits(e);
        for i in 0..total {
            if e[(i / 32) as usize] >> (i % 32) & 1 == 1 {
                result = mag_divrem(&mag_mul(&result, &b), &m.mag).1;
            }
            if i + 1 < total {
                b = mag_divrem(&mag_mul(&b, &b), &m.mag).1;
            }
        }
        Ok(BigInteger::new(false, result))
    }

    /// modInverse(m) (§5.3)
    pub fn mod_inverse(&self, m: &BigInteger) -> Result<BigInteger, Exception> {
        if m.signum() <= 0 {
            return Err(Exception::arithmetic(MODULUS_NOT_POSITIVE));
        }
        if m.mag == mag_one() {
            return Ok(BigInteger::zero());
        }
        // the extended Euclidean algorithm on (this mod m, m)
        let a = self.modulo(m)?;
        let (mut r0, mut r1) = (m.clone(), a);
        let (mut t0, mut t1) = (BigInteger::zero(), BigInteger::one());
        while !r1.is_zero() {
            let (q, r) = r0.divide_and_remainder(&r1)?;
            let t = t0.subtract(&q.multiply(&t1)?)?;
            r0 = std::mem::replace(&mut r1, r);
            t0 = std::mem::replace(&mut t1, t);
        }
        if r0.mag != mag_one() {
            return Err(Exception::arithmetic(NOT_INVERTIBLE));
        }
        t0.modulo(m)
    }

    pub fn compare(&self, v: &BigInteger) -> Ordering {
        match (self.negative, v.negative) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => mag_cmp(&self.mag, &v.mag),
            (true, true) => mag_cmp(&v.mag, &self.mag),
        }
    }

    /// compareTo: exactly -1, 0 or 1
    pub fn compare_to(&self, v: &BigInteger) -> i32 {
        self.compare(v) as i32
    }

    pub fn min(&self, v: &BigInteger) -> BigInteger {
        if self.compare(v) == Ordering::Greater {
            v.clone()
        } else {
            self.clone()
        }
    }

    pub fn max(&self, v: &BigInteger) -> BigInteger {
        if self.compare(v) == Ordering::Less {
            v.clone()
        } else {
            self.clone()
        }
    }

    /// hashCode (§6.1): over the magnitude's limbs, most significant first,
    /// times the sign
    pub fn hash_code(&self) -> i32 {
        let mut h = 0i32;
        for &w in self.mag.iter().rev() {
            h = h.wrapping_mul(31).wrapping_add(w as i32);
        }
        h.wrapping_mul(self.signum())
    }

    // ---- bits (spec §7) ----

    /// The two's-complement form in `len` limbs (len above the magnitude's)
    fn twos(&self, len: usize) -> Vec<u32> {
        let mut out = self.mag.clone();
        out.resize(len, 0);
        if self.negative {
            let mut carry = true;
            for x in out.iter_mut() {
                let (v, c) = (!*x).overflowing_add(u32::from(carry));
                *x = v;
                carry = c;
            }
        }
        out
    }

    fn from_twos(mut limbs: Vec<u32>) -> Result<BigInteger, Exception> {
        let negative = limbs.last().is_some_and(|&top| top >> 31 == 1);
        if negative {
            let mut carry = true;
            for x in limbs.iter_mut() {
                let (v, c) = (!*x).overflowing_add(u32::from(carry));
                *x = v;
                carry = c;
            }
        }
        BigInteger::checked(negative, limbs)
    }

    fn bitwise(&self, v: &BigInteger, op: impl Fn(u32, u32) -> u32) -> BigInteger {
        let len = self.mag.len().max(v.mag.len()) + 1;
        let (a, b) = (self.twos(len), v.twos(len));
        let limbs = a.iter().zip(&b).map(|(&x, &y)| op(x, y)).collect();
        BigInteger::from_twos(limbs).expect("a bitwise result is no larger than its operands")
    }

    pub fn and(&self, v: &BigInteger) -> BigInteger {
        self.bitwise(v, |x, y| x & y)
    }

    pub fn or(&self, v: &BigInteger) -> BigInteger {
        self.bitwise(v, |x, y| x | y)
    }

    pub fn xor(&self, v: &BigInteger) -> BigInteger {
        self.bitwise(v, |x, y| x ^ y)
    }

    pub fn and_not(&self, v: &BigInteger) -> BigInteger {
        self.bitwise(v, |x, y| x & !y)
    }

    /// not(): -this - 1
    pub fn not(&self) -> BigInteger {
        if self.negative {
            BigInteger::new(false, mag_sub(&self.mag, &mag_one()))
        } else {
            BigInteger::new(true, mag_add(&self.mag, &mag_one()))
        }
    }

    pub fn shift_left(&self, n: i32) -> Result<BigInteger, Exception> {
        if self.is_zero() {
            return Ok(BigInteger::zero());
        }
        match n {
            // a right shift by 2^31
            i32::MIN => Ok(if self.negative { BigInteger::from_i64(-1) } else { BigInteger::zero() }),
            n if n < 0 => self.shift_right(-n),
            n => {
                if mag_bits(&self.mag) + n as u64 > MAX_BITS {
                    return Err(Exception::arithmetic(OVERFLOW));
                }
                BigInteger::checked(self.negative, mag_shl(&self.mag, n as u64))
            }
        }
    }

    /// shiftRight: floor(this / 2^n)
    pub fn shift_right(&self, n: i32) -> Result<BigInteger, Exception> {
        if self.is_zero() {
            return Ok(BigInteger::zero());
        }
        match n {
            i32::MIN => Err(Exception::arithmetic(OVERFLOW)),
            n if n < 0 => self.shift_left(-n),
            n => {
                let n = n as u64;
                let mut mag = mag_shr(&self.mag, n);
                if self.negative && mag_low_bits_set(&self.mag, n) {
                    mag = mag_add(&mag, &mag_one());
                }
                Ok(BigInteger::new(self.negative, mag))
            }
        }
    }

    pub fn test_bit(&self, n: i32) -> Result<bool, Exception> {
        if n < 0 {
            return Err(Exception::arithmetic(NEGATIVE_BIT_ADDRESS));
        }
        let n = n as u64;
        let bit = |m: &[u32]| m.get((n / 32) as usize).is_some_and(|&x| x >> (n % 32) & 1 == 1);
        Ok(if self.negative {
            // ~(|x| - 1)
            !bit(&mag_sub(&self.mag, &mag_one()))
        } else {
            bit(&self.mag)
        })
    }

    fn with_bit(&self, n: i32, op: fn(bool) -> bool) -> Result<BigInteger, Exception> {
        let current = self.test_bit(n)?;
        let wanted = op(current);
        if wanted == current {
            return Ok(self.clone());
        }
        let n = n as u64;
        if n >= MAX_BITS {
            return Err(Exception::arithmetic(OVERFLOW));
        }
        let len = self.mag.len().max((n / 32) as usize + 1) + 1;
        let mut limbs = self.twos(len);
        limbs[(n / 32) as usize] ^= 1 << (n % 32);
        BigInteger::from_twos(limbs)
    }

    pub fn set_bit(&self, n: i32) -> Result<BigInteger, Exception> {
        self.with_bit(n, |_| true)
    }

    pub fn clear_bit(&self, n: i32) -> Result<BigInteger, Exception> {
        self.with_bit(n, |_| false)
    }

    pub fn flip_bit(&self, n: i32) -> Result<BigInteger, Exception> {
        self.with_bit(n, |b| !b)
    }

    /// bitLength: the minimal two's-complement width without the sign bit
    pub fn bit_length(&self) -> i32 {
        let bits = if self.negative { mag_bits(&mag_sub(&self.mag, &mag_one())) } else { mag_bits(&self.mag) };
        bits as i32
    }

    /// bitCount: the bits that differ from the sign bit
    pub fn bit_count(&self) -> i32 {
        let m = if self.negative { mag_sub(&self.mag, &mag_one()) } else { self.mag.clone() };
        m.iter().map(|x| x.count_ones()).sum::<u32>() as i32
    }

    pub fn lowest_set_bit(&self) -> i32 {
        if self.is_zero() {
            -1
        } else {
            mag_trailing_zeros(&self.mag) as i32
        }
    }

    /// toByteArray: big-endian, minimal two's complement with a sign bit
    pub fn to_byte_array(&self) -> Vec<u8> {
        let len = self.bit_length() as usize / 8 + 1;
        let limbs = self.twos(len.div_ceil(4) + 1);
        (0..len).rev().map(|i| (limbs[i / 4] >> (8 * (i % 4))) as u8).collect()
    }

    // ---- conversions (spec §8) ----

    /// The low 64 bits of the two's-complement form
    pub fn long_value(&self) -> i64 {
        let low = self.mag.first().copied().map_or(0, u64::from) | self.mag.get(1).copied().map_or(0, |h| u64::from(h) << 32);
        let v = low as i64;
        if self.negative {
            v.wrapping_neg()
        } else {
            v
        }
    }

    pub fn int_value(&self) -> i32 {
        self.long_value() as i32
    }

    /// The magnitude's top 64 bits, the lowest of them or-ed with whether
    /// any lower bit is set (enough for a correctly rounded float), and
    /// the shift that scales them back.
    fn top_bits(&self) -> (u64, i32) {
        let bits = mag_bits(&self.mag);
        if bits <= 64 {
            return (self.long_value().unsigned_abs(), 0);
        }
        let shift = bits - 64;
        let top = mag_shr(&self.mag, shift);
        let mut v = u64::from(top[0]) | (u64::from(top.get(1).copied().unwrap_or(0)) << 32);
        if mag_low_bits_set(&self.mag, shift) {
            v |= 1;
        }
        (v, shift.min(4096) as i32)
    }

    /// doubleValue: correctly rounded, ties to even
    pub fn double_value(&self) -> f64 {
        let (top, shift) = self.top_bits();
        let magnitude = if shift > 1023 { f64::INFINITY } else { top as f64 * f64::from_bits(((shift + 1023) as u64) << 52) };
        if self.negative {
            -magnitude
        } else {
            magnitude
        }
    }

    /// floatValue: correctly rounded, ties to even
    pub fn float_value(&self) -> f32 {
        let (top, shift) = self.top_bits();
        let magnitude = if shift > 127 { f32::INFINITY } else { top as f32 * f32::from_bits(((shift + 127) as u32) << 23) };
        if self.negative {
            -magnitude
        } else {
            magnitude
        }
    }

    fn exact(&self, min: i64, max: i64, what: &str) -> Result<i64, Exception> {
        let in_range = mag_bits(&self.mag) <= 64 && {
            let v = i128::from(self.long_value().unsigned_abs());
            let v = if self.negative { -v } else { v };
            (i128::from(min)..=i128::from(max)).contains(&v)
        };
        if in_range {
            Ok(self.long_value())
        } else {
            Err(Exception::Arithmetic(format!("BigInteger out of {what} range")))
        }
    }

    pub fn long_value_exact(&self) -> Result<i64, Exception> {
        self.exact(i64::MIN, i64::MAX, "long")
    }

    pub fn int_value_exact(&self) -> Result<i32, Exception> {
        self.exact(i64::from(i32::MIN), i64::from(i32::MAX), "int").map(|v| v as i32)
    }

    pub fn short_value_exact(&self) -> Result<i16, Exception> {
        self.exact(i64::from(i16::MIN), i64::from(i16::MAX), "short").map(|v| v as i16)
    }

    pub fn byte_value_exact(&self) -> Result<i8, Exception> {
        self.exact(i64::from(i8::MIN), i64::from(i8::MAX), "byte").map(|v| v as i8)
    }
}

/// The NullPointerException message of a method given a null argument
/// (spec §9: the JVM's helpful message, by the parameter the method reads
/// first); None where a null is no error (`equals`).
pub fn null_argument_message(method: &str, position: usize) -> Option<&'static str> {
    Some(match (method, position) {
        ("<init>", 0) => "Cannot invoke \"String.length()\" because \"val\" is null",
        ("add" | "subtract" | "multiply" | "gcd" | "compareTo" | "min" | "max", 0) => "Cannot read field \"signum\" because \"val\" is null",
        ("divide" | "remainder" | "divideAndRemainder", 0) => "Cannot read field \"mag\" because \"val\" is null",
        ("and" | "or" | "xor" | "andNot", 0) => "Cannot invoke \"java.math.BigInteger.intLength()\" because \"val\" is null",
        ("mod" | "modInverse", 0) | ("modPow", 1) => "Cannot read field \"signum\" because \"m\" is null",
        ("modPow", 0) => "Cannot read field \"signum\" because \"exponent\" is null",
        _ => return None,
    })
}

impl std::fmt::Display for BigInteger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_string_radix(10))
    }
}

fn mag_trailing_zeros(a: &[u32]) -> u64 {
    let mut n = 0u64;
    for &x in a {
        if x == 0 {
            n += 32;
        } else {
            return n + u64::from(x.trailing_zeros());
        }
    }
    n
}

/// The digits a group of a parsed string holds: the largest k with
/// radix^k < 2^31 (spec §3.2)
fn group_size(radix: u32) -> usize {
    let mut k = 0;
    let mut p = 1u64;
    while p * u64::from(radix) < 1 << 31 {
        p *= u64::from(radix);
        k += 1;
    }
    k
}

fn radix_digits(mut v: u32, radix: u32) -> String {
    if v == 0 {
        return "0".to_string();
    }
    let mut digits = Vec::new();
    while v > 0 {
        digits.push(char::from_digit(v % radix, radix).expect("a digit below the radix"));
        v /= radix;
    }
    digits.iter().rev().collect()
}

#[cfg(test)]
mod tests;
