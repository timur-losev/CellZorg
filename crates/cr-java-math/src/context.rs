// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-math/mathcontext-roundingmode.md
// No Elastic source code consulted. No JDK source code consulted.

//! `java.math.RoundingMode` and `java.math.MathContext`.

use crate::Exception;

/// new MathContext(p, null), for p >= 0: the NullPointerException message
pub const NULL_MODE: &str = "null RoundingMode";

/// RoundingMode.valueOf(null)
pub const NULL_NAME: &str = "Name is null";

/// RoundingMode.compareTo(null)
pub const NULL_COMPARED: &str = "Cannot invoke \"Object.getClass()\" because \"other\" is null";

/// The rounding modes, in ordinal order (spec §3.1)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RoundingMode {
    Up,
    Down,
    Ceiling,
    Floor,
    HalfUp,
    HalfDown,
    HalfEven,
    Unnecessary,
}

impl RoundingMode {
    /// values(): the constants in ordinal order
    pub const VALUES: [RoundingMode; 8] = [
        RoundingMode::Up,
        RoundingMode::Down,
        RoundingMode::Ceiling,
        RoundingMode::Floor,
        RoundingMode::HalfUp,
        RoundingMode::HalfDown,
        RoundingMode::HalfEven,
        RoundingMode::Unnecessary,
    ];

    pub fn ordinal(self) -> i32 {
        self as i32
    }

    /// name() and toString()
    pub fn name(self) -> &'static str {
        match self {
            RoundingMode::Up => "UP",
            RoundingMode::Down => "DOWN",
            RoundingMode::Ceiling => "CEILING",
            RoundingMode::Floor => "FLOOR",
            RoundingMode::HalfUp => "HALF_UP",
            RoundingMode::HalfDown => "HALF_DOWN",
            RoundingMode::HalfEven => "HALF_EVEN",
            RoundingMode::Unnecessary => "UNNECESSARY",
        }
    }

    /// valueOf(String): the constant of exactly that name (the null check
    /// is the caller's: `Name is null`)
    pub fn value_of(name: &str) -> Result<RoundingMode, Exception> {
        RoundingMode::VALUES
            .iter()
            .copied()
            .find(|m| m.name() == name)
            .ok_or_else(|| Exception::IllegalArgument(format!("No enum constant java.math.RoundingMode.{name}")))
    }

    /// compareTo: the difference of the ordinals, not clamped
    pub fn compare_to(self, other: RoundingMode) -> i32 {
        self.ordinal() - other.ordinal()
    }
}

/// A precision (0 = unlimited) and a rounding mode
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MathContext {
    precision: i32,
    mode: RoundingMode,
}

impl MathContext {
    pub const UNLIMITED: MathContext = MathContext { precision: 0, mode: RoundingMode::HalfUp };
    pub const DECIMAL32: MathContext = MathContext { precision: 7, mode: RoundingMode::HalfEven };
    pub const DECIMAL64: MathContext = MathContext { precision: 16, mode: RoundingMode::HalfEven };
    pub const DECIMAL128: MathContext = MathContext { precision: 34, mode: RoundingMode::HalfEven };

    /// new MathContext(precision, mode); the precision is checked before
    /// a null mode (the caller's `null RoundingMode`)
    pub fn new(precision: i32, mode: RoundingMode) -> Result<MathContext, Exception> {
        if precision < 0 {
            return Err(Exception::IllegalArgument("Digits < 0".to_string()));
        }
        Ok(MathContext { precision, mode })
    }

    pub fn precision(&self) -> i32 {
        self.precision
    }

    pub fn rounding_mode(&self) -> RoundingMode {
        self.mode
    }

    /// toString
    pub fn to_java_string(&self) -> String {
        format!("precision={} roundingMode={}", self.precision, self.mode.name())
    }

    /// hashCode: the JDK's differs per process (spec §2.5); this one
    /// agrees with equals and is deterministic
    pub fn hash_code(&self) -> i32 {
        self.precision.wrapping_add(31 * self.mode.ordinal())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contexts_and_modes() {
        assert_eq!(MathContext::DECIMAL64.to_java_string(), "precision=16 roundingMode=HALF_EVEN");
        assert_eq!(MathContext::new(7, RoundingMode::HalfEven).unwrap(), MathContext::DECIMAL32);
        assert_ne!(MathContext::new(7, RoundingMode::HalfUp).unwrap(), MathContext::DECIMAL32);
        assert_eq!(MathContext::new(-1, RoundingMode::Up), Err(Exception::IllegalArgument("Digits < 0".into())));
        assert_eq!(RoundingMode::Up.compare_to(RoundingMode::Unnecessary), -7);
        assert_eq!(RoundingMode::HalfUp.compare_to(RoundingMode::Down), 3);
        assert_eq!(RoundingMode::value_of("HALF_EVEN"), Ok(RoundingMode::HalfEven));
        assert_eq!(
            RoundingMode::value_of(" HALF_UP"),
            Err(Exception::IllegalArgument("No enum constant java.math.RoundingMode. HALF_UP".into()))
        );
    }
}
