// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/expressions/src/java/org/apache/lucene/expressions/js/Javascript.g4
//     (the grammar: tokens, precedence, associativity)
//   lucene/expressions/src/java/org/apache/lucene/expressions/js/JavascriptCompiler.java
//     (compileExpression and its visitor: the typed evaluation, the function
//     calls and their errors, normalizeQuotes, the externals in order)
//   lucene/expressions/src/java/org/apache/lucene/expressions/js/JavascriptLexer.java
//     (the vocabulary's literal and symbolic names)
//   lucene/expressions/src/java/org/apache/lucene/expressions/js/JavascriptErrorHandlingLexer.java
//   lucene/expressions/src/java/org/apache/lucene/expressions/js/JavascriptParserErrorStrategy.java
//     (the error messages)
//   lucene/expressions/src/java/org/apache/lucene/expressions/js/VariableContext.java
//   lucene/expressions/src/java/org/apache/lucene/expressions/js/ExpressionMath.java
//   lucene/expressions/src/resources/org/apache/lucene/expressions/js/JavascriptCompiler.properties
//     (the default functions)
//   lucene/core/src/java/org/apache/lucene/util/MathUtil.java (acosh, asinh, atanh, log)
//   lucene/expressions/src/java/org/apache/lucene/expressions/ExpressionValueSource.java
//     (zeroWhenUnpositioned: an external without a value reads 0)
//
// Lucene's JavaScript expressions: a source text compiles to an
// expression over named external values (its variables, in the order
// they first appear) that evaluates to a double. JVM artifact: the
// compiler generates a hidden class whose bytecode carries each
// subexpression in the type its parent expects (double, int for the
// boolean tests, long for the bitwise operators) and casts between them
// as the JVM does; the evaluator here walks the tree with that expected
// type instead, with the same casts (d2i and d2l saturate, NaN to 0; l2i
// wraps). ANTLR's parser is replaced by a precedence parser over the
// grammar; its error messages are kept for the errors it reports.

use std::fmt;

/// A failure to compile: a ParseException (its message, its error offset
/// and the ANTLR exception it was initialized with, by its class name, as
/// ElasticsearchException renders it: a RecognitionException has no
/// message) or the NumberFormatException of a hex or octal literal too
/// large for a long, which the compiler does not wrap.
#[derive(Debug, Clone, PartialEq)]
pub enum CompileError {
    Parse { message: String, offset: usize, cause: Option<&'static str> },
    NumberFormat(String),
}

/// The cause of a parser's NoViableAltException (recover)
const NO_VIABLE_ALT: &str = "no_viable_alt_exception";
/// The cause of the lexer's LexerNoViableAltException
const LEXER_NO_VIABLE_ALT: &str = "lexer_no_viable_alt_exception";

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CompileError::Parse { message, .. } => f.write_str(message),
            CompileError::NumberFormat(m) => f.write_str(m),
        }
    }
}

/// A compiled expression: its source, its variables (the externals, by
/// first appearance, their quotes normalized) and its tree.
#[derive(Debug, Clone, PartialEq)]
pub struct Expression {
    pub source: String,
    pub variables: Vec<String>,
    root: Node,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Func {
    Abs,
    Acos,
    Acosh,
    Asin,
    Asinh,
    Atan,
    Atan2,
    Atanh,
    Ceil,
    Cos,
    Cosh,
    Exp,
    Floor,
    Haversin,
    HaversinMeters,
    Ln,
    Log10,
    Logn,
    Max,
    Min,
    Pow,
    Sin,
    Sinh,
    Sqrt,
    Tan,
    Tanh,
}

/// JavascriptCompiler.DEFAULT_FUNCTIONS: name, function, arity
const FUNCTIONS: [(&str, Func, usize); 26] = [
    ("abs", Func::Abs, 1),
    ("acos", Func::Acos, 1),
    ("acosh", Func::Acosh, 1),
    ("asin", Func::Asin, 1),
    ("asinh", Func::Asinh, 1),
    ("atan", Func::Atan, 1),
    ("atan2", Func::Atan2, 2),
    ("atanh", Func::Atanh, 1),
    ("ceil", Func::Ceil, 1),
    ("cos", Func::Cos, 1),
    ("cosh", Func::Cosh, 1),
    ("exp", Func::Exp, 1),
    ("floor", Func::Floor, 1),
    ("haversin", Func::Haversin, 4),
    ("haversinMeters", Func::HaversinMeters, 4),
    ("ln", Func::Ln, 1),
    ("log10", Func::Log10, 1),
    ("logn", Func::Logn, 2),
    ("max", Func::Max, 2),
    ("min", Func::Min, 2),
    ("pow", Func::Pow, 2),
    ("sin", Func::Sin, 1),
    ("sinh", Func::Sinh, 1),
    ("sqrt", Func::Sqrt, 1),
    ("tan", Func::Tan, 1),
    ("tanh", Func::Tanh, 1),
];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Unary {
    Not,
    BwNot,
    Plus,
    Neg,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Binary {
    Mul,
    Div,
    Rem,
    Add,
    Sub,
    Lsh,
    Rsh,
    Ush,
    Lt,
    Lte,
    Gt,
    Gte,
    Eq,
    Ne,
    BwAnd,
    BwXor,
    BwOr,
    And,
    Or,
}

#[derive(Debug, Clone, PartialEq)]
enum Node {
    /// a hex or octal literal (pushLong)
    Long(i64),
    /// a decimal literal
    Double(f64),
    /// an external, by its index
    Var(usize),
    Call(Func, Vec<Node>),
    Unary(Unary, Box<Node>),
    Binary(Binary, Box<Node>, Box<Node>),
    Cond(Box<Node>, Box<Node>, Box<Node>),
}

/// The type the generated code expects of a subexpression
#[derive(Debug, Clone, Copy, PartialEq)]
enum Ty {
    Int,
    Long,
    Double,
}

#[derive(Debug, Clone, Copy)]
enum V {
    I(i32),
    L(i64),
    D(f64),
}

impl V {
    fn int(self) -> i32 {
        match self {
            V::I(i) => i,
            _ => unreachable!("an int was expected"),
        }
    }

    fn long(self) -> i64 {
        match self {
            V::L(l) => l,
            _ => unreachable!("a long was expected"),
        }
    }

    fn double(self) -> f64 {
        match self {
            V::D(d) => d,
            _ => unreachable!("a double was expected"),
        }
    }
}

/// GeneratorAdapter.cast from double
fn from_double(d: f64, ty: Ty) -> V {
    match ty {
        Ty::Int => V::I(d as i32),
        Ty::Long => V::L(d as i64),
        Ty::Double => V::D(d),
    }
}

/// GeneratorAdapter.cast from long (pushLong too)
fn from_long(l: i64, ty: Ty) -> V {
    match ty {
        Ty::Int => V::I(l as i32),
        Ty::Long => V::L(l),
        Ty::Double => V::D(l as f64),
    }
}

/// pushBoolean
fn from_bool(b: bool, ty: Ty) -> V {
    match ty {
        Ty::Int => V::I(b as i32),
        Ty::Long => V::L(b as i64),
        Ty::Double => V::D(if b { 1.0 } else { 0.0 }),
    }
}

impl Expression {
    /// Expression.evaluate over the values of the variables, in order
    pub fn evaluate(&self, values: &[f64]) -> f64 {
        eval(&self.root, Ty::Double, values).double()
    }

    /// Expression.evaluate over the externals' values for a document,
    /// None where an external has no value (its advanceExact is false),
    /// which ExpressionValueSource.zeroWhenUnpositioned reads as 0
    pub fn evaluate_positioned(&self, values: &[Option<f64>]) -> f64 {
        let values: Vec<f64> = values.iter().map(|v| v.unwrap_or(0.0)).collect();
        self.evaluate(&values)
    }

    /// Whether a variable of this name is among the externals
    pub fn uses(&self, variable: &str) -> bool {
        self.variables.iter().any(|v| v == variable)
    }
}

fn eval(node: &Node, ty: Ty, values: &[f64]) -> V {
    match node {
        Node::Long(l) => from_long(*l, ty),
        Node::Double(d) => from_double(*d, ty),
        Node::Var(i) => from_double(values[*i], ty),
        Node::Call(f, args) => {
            let a: Vec<f64> = args.iter().map(|a| eval(a, Ty::Double, values).double()).collect();
            from_double(call(*f, &a), ty)
        }
        Node::Unary(op, e) => match op {
            Unary::Not => from_bool(eval(e, Ty::Int, values).int() == 0, ty),
            Unary::BwNot => from_long(eval(e, Ty::Long, values).long() ^ -1, ty),
            Unary::Plus => eval(e, ty, values),
            Unary::Neg => from_double(-eval(e, Ty::Double, values).double(), ty),
        },
        Node::Binary(op, a, b) => match op {
            Binary::Mul | Binary::Div | Binary::Rem | Binary::Add | Binary::Sub => {
                let (x, y) = (eval(a, Ty::Double, values).double(), eval(b, Ty::Double, values).double());
                let r = match op {
                    Binary::Mul => x * y,
                    Binary::Div => x / y,
                    // DREM: the remainder of truncated division, as fmod
                    Binary::Rem => x % y,
                    Binary::Add => x + y,
                    _ => x - y,
                };
                from_double(r, ty)
            }
            Binary::Lsh | Binary::Rsh | Binary::Ush => {
                let (x, n) = (eval(a, Ty::Long, values).long(), eval(b, Ty::Int, values).int());
                // LSHL, LSHR, LUSHR take the shift distance modulo 64
                let n = (n & 63) as u32;
                let r = match op {
                    Binary::Lsh => x.wrapping_shl(n),
                    Binary::Rsh => x >> n,
                    _ => ((x as u64) >> n) as i64,
                };
                from_long(r, ty)
            }
            Binary::BwAnd | Binary::BwXor | Binary::BwOr => {
                let (x, y) = (eval(a, Ty::Long, values).long(), eval(b, Ty::Long, values).long());
                let r = match op {
                    Binary::BwAnd => x & y,
                    Binary::BwXor => x ^ y,
                    _ => x | y,
                };
                from_long(r, ty)
            }
            Binary::Lt | Binary::Lte | Binary::Gt | Binary::Gte | Binary::Eq | Binary::Ne => {
                let (x, y) = (eval(a, Ty::Double, values).double(), eval(b, Ty::Double, values).double());
                // ifCmp on doubles: a NaN compares false, but for !=
                let r = match op {
                    Binary::Lt => x < y,
                    Binary::Lte => x <= y,
                    Binary::Gt => x > y,
                    Binary::Gte => x >= y,
                    Binary::Eq => x == y,
                    _ => x != y,
                };
                from_bool(r, ty)
            }
            Binary::And => {
                let r = eval(a, Ty::Int, values).int() != 0 && eval(b, Ty::Int, values).int() != 0;
                from_bool(r, ty)
            }
            Binary::Or => {
                let r = eval(a, Ty::Int, values).int() != 0 || eval(b, Ty::Int, values).int() != 0;
                from_bool(r, ty)
            }
        },
        Node::Cond(c, t, f) => {
            if eval(c, Ty::Int, values).int() != 0 {
                eval(t, ty, values)
            } else {
                eval(f, ty, values)
            }
        }
    }
}

/// Math.max: NaN when either is, and 0.0 over -0.0
pub fn java_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_negative() { b } else { a };
    }
    if a >= b {
        a
    } else {
        b
    }
}

/// Math.min: NaN when either is, and -0.0 under 0.0
pub fn java_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if a == 0.0 && b == 0.0 {
        return if b.is_sign_negative() { b } else { a };
    }
    if a <= b {
        a
    } else {
        b
    }
}

/// Math.pow, whose special cases differ from C's pow: a NaN exponent
/// gives NaN, and so does a base of magnitude 1 to an infinite power
pub fn java_pow(x: f64, y: f64) -> f64 {
    if y == 0.0 {
        return 1.0;
    }
    if y.is_nan() {
        return f64::NAN;
    }
    if y.is_infinite() && x.abs() == 1.0 {
        return f64::NAN;
    }
    if x.is_nan() {
        return f64::NAN;
    }
    x.powf(y)
}

fn call(f: Func, a: &[f64]) -> f64 {
    match f {
        Func::Abs => a[0].abs(),
        Func::Acos => a[0].acos(),
        Func::Acosh => (a[0] * a[0] - 1.0).sqrt().add_ln(a[0]),
        Func::Asin => a[0].asin(),
        Func::Asinh => {
            // MathUtil.asinh: the sign of the raw bits, -0 included
            let (x, sign) = if a[0].to_bits() >> 63 == 1 { (a[0].abs(), -1.0) } else { (a[0], 1.0) };
            sign * ((x * x + 1.0).sqrt() + x).ln()
        }
        Func::Atan => a[0].atan(),
        Func::Atan2 => a[0].atan2(a[1]),
        Func::Atanh => {
            let (x, mult) = if a[0].to_bits() >> 63 == 1 { (a[0].abs(), -0.5) } else { (a[0], 0.5) };
            mult * ((1.0 + x) / (1.0 - x)).ln()
        }
        Func::Ceil => a[0].ceil(),
        Func::Cos => a[0].cos(),
        Func::Cosh => a[0].cosh(),
        Func::Exp => a[0].exp(),
        Func::Floor => a[0].floor(),
        // ExpressionMath.haversinKilometers
        Func::Haversin => {
            crate::sloppy_math::haversin_meters_of_sort_key(crate::sloppy_math::haversin_sort_key(a[0], a[1], a[2], a[3])) * (1.0 / 1000.0)
        }
        Func::HaversinMeters => crate::sloppy_math::haversin_meters(a[0], a[1], a[2], a[3]),
        Func::Ln => a[0].ln(),
        Func::Log10 => a[0].log10(),
        // MathUtil.log(base, x)
        Func::Logn => a[1].ln() / a[0].ln(),
        Func::Max => java_max(a[0], a[1]),
        Func::Min => java_min(a[0], a[1]),
        Func::Pow => java_pow(a[0], a[1]),
        Func::Sin => a[0].sin(),
        Func::Sinh => a[0].sinh(),
        Func::Sqrt => a[0].sqrt(),
        Func::Tan => a[0].tan(),
        Func::Tanh => a[0].tanh(),
    }
}

/// MathUtil.acosh: log(sqrt(a * a - 1) + a)
trait AddLn {
    fn add_ln(self, a: f64) -> f64;
}

impl AddLn for f64 {
    fn add_ln(self, a: f64) -> f64 {
        (self + a).ln()
    }
}

// ---------------------------------------------------------------- lexer

/// The token types, numbered as the grammar defines them
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum T {
    Lp = 1,
    Rp,
    Comma,
    BoolNot,
    BwNot,
    Mul,
    Div,
    Rem,
    Add,
    Sub,
    Lsh,
    Rsh,
    Ush,
    Lt,
    Lte,
    Gt,
    Gte,
    Eq,
    Ne,
    BwAnd,
    BwXor,
    BwOr,
    BoolAnd,
    BoolOr,
    Cond,
    Colon,
    Variable = 28,
    Octal,
    Hex,
    Decimal,
    Eof,
}

/// Vocabulary.getDisplayName: the literal name, else the symbolic one
fn display_name(t: T) -> &'static str {
    match t {
        T::Lp => "LP",
        T::Rp => "RP",
        T::Comma => "COMMA",
        T::BoolNot => "BOOLNOT",
        T::BwNot => "BWNOT",
        T::Mul => "MUL",
        T::Div => "DIV",
        T::Rem => "REM",
        T::Add => "ADD",
        T::Sub => "SUB",
        T::Lsh => "'<<'",
        T::Rsh => "'>>'",
        T::Ush => "'>>>'",
        T::Lt => "LT",
        T::Lte => "'<='",
        T::Gt => "GT",
        T::Gte => "'>='",
        T::Eq => "'=='",
        T::Ne => "'!='",
        T::BwAnd => "BWAND",
        T::BwXor => "BWXOR",
        T::BwOr => "BWOR",
        T::BoolAnd => "'&&'",
        T::BoolOr => "'||'",
        T::Cond => "COND",
        T::Colon => "COLON",
        T::Variable => "VARIABLE",
        T::Octal => "OCTAL",
        T::Hex => "HEX",
        T::Decimal => "DECIMAL",
        T::Eof => "<EOF>",
    }
}

#[derive(Debug, Clone)]
struct Token {
    t: T,
    text: String,
    /// the start, in characters
    start: usize,
    line: usize,
    /// the start within its line
    column: usize,
}

/// DefaultErrorStrategy.getTokenErrorDisplay: the text quoted, with its
/// line breaks and tabs escaped
fn token_display(tok: &Token) -> String {
    let text = if tok.t == T::Eof { "<EOF>".to_string() } else { tok.text.clone() };
    format!("'{}'", escape(&text))
}

fn escape(s: &str) -> String {
    s.replace('\n', "\\n").replace('\r', "\\r").replace('\t', "\\t")
}

/// The length of the longest prefix of `s` a rule matches
fn match_variable(s: &[char]) -> usize {
    let id = |i: usize| -> Option<usize> {
        let first = *s.get(i)?;
        if !(first == '_' || first == '$' || first.is_ascii_alphabetic()) {
            return None;
        }
        let mut j = i + 1;
        while s.get(j).is_some_and(|c| *c == '_' || *c == '$' || c.is_ascii_alphanumeric()) {
            j += 1;
        }
        Some(j)
    };
    // ARRAY: [ STRING or INTEGER ]
    let array = |i: usize| -> Option<usize> {
        if s.get(i) != Some(&'[') {
            return None;
        }
        let mut j = i + 1;
        match s.get(j)? {
            q @ ('\'' | '"') => {
                let q = *q;
                j += 1;
                loop {
                    match s.get(j)? {
                        '\\' if matches!(s.get(j + 1), Some(c) if *c == q || *c == '\\') => j += 2,
                        '\\' => return None,
                        c if *c == q => {
                            j += 1;
                            break;
                        }
                        _ => j += 1,
                    }
                }
            }
            '0' => j += 1,
            c if c.is_ascii_digit() => {
                while s.get(j).is_some_and(char::is_ascii_digit) {
                    j += 1;
                }
            }
            _ => return None,
        }
        (s.get(j) == Some(&']')).then_some(j + 1)
    };
    let segment = |i: usize| -> Option<usize> {
        let mut j = id(i)?;
        while let Some(k) = array(j) {
            j = k;
        }
        Some(j)
    };
    let Some(mut end) = segment(0) else { return 0 };
    while s.get(end) == Some(&'.') {
        match segment(end + 1) {
            Some(k) => end = k,
            None => break,
        }
    }
    end
}

fn digits(s: &[char], mut i: usize, ok: impl Fn(char) -> bool) -> usize {
    while s.get(i).is_some_and(|c| ok(*c)) {
        i += 1;
    }
    i
}

/// OCTAL, HEX and DECIMAL: the longest of the three (the first defined
/// on a tie), 0 for none
fn match_number(s: &[char]) -> (usize, T) {
    let mut best = (0, T::Decimal);
    let mut consider = |len: usize, t: T| {
        if len > best.0 {
            best = (len, t);
        }
    };
    if s.first() == Some(&'0') {
        let end = digits(s, 1, |c| ('0'..='7').contains(&c));
        if end > 1 {
            consider(end, T::Octal);
        }
        if matches!(s.get(1), Some('x' | 'X')) {
            let end = digits(s, 2, |c| c.is_ascii_hexdigit());
            if end > 2 {
                consider(end, T::Hex);
            }
        }
    }
    // DECIMAL: (INTEGER ('.' [0-9]*)? | '.' [0-9]+) exponent?
    let mantissa = match s.first() {
        Some('0') => Some(1),
        Some(c) if c.is_ascii_digit() => Some(digits(s, 1, |c| c.is_ascii_digit())),
        _ => None,
    };
    let mantissa = match mantissa {
        Some(i) if s.get(i) == Some(&'.') => Some(digits(s, i + 1, |c| c.is_ascii_digit())),
        Some(i) => Some(i),
        None if s.first() == Some(&'.') => {
            let end = digits(s, 1, |c| c.is_ascii_digit());
            (end > 1).then_some(end)
        }
        None => None,
    };
    if let Some(i) = mantissa {
        let mut end = i;
        if matches!(s.get(i), Some('e' | 'E')) {
            let mut j = i + 1;
            if matches!(s.get(j), Some('+' | '-')) {
                j += 1;
            }
            let k = digits(s, j, |c| c.is_ascii_digit());
            if k > j {
                end = k;
            }
        }
        consider(end, T::Decimal);
    }
    best
}

fn lex(source: &str) -> Result<Vec<Token>, CompileError> {
    let s: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let (mut i, mut line, mut line_start) = (0usize, 1usize, 0usize);
    while i < s.len() {
        let c = s[i];
        if matches!(c, ' ' | '\t' | '\n' | '\r') {
            if c == '\n' {
                line += 1;
                line_start = i + 1;
            }
            i += 1;
            continue;
        }
        let rest = &s[i..];
        let starts = |p: &str| rest.len() >= p.len() && p.chars().zip(rest.iter()).all(|(a, b)| a == *b);
        let (len, t) = if starts(">>>") {
            (3, T::Ush)
        } else if starts("<<") {
            (2, T::Lsh)
        } else if starts(">>") {
            (2, T::Rsh)
        } else if starts("<=") {
            (2, T::Lte)
        } else if starts(">=") {
            (2, T::Gte)
        } else if starts("==") {
            (2, T::Eq)
        } else if starts("!=") {
            (2, T::Ne)
        } else if starts("&&") {
            (2, T::BoolAnd)
        } else if starts("||") {
            (2, T::BoolOr)
        } else {
            match c {
                '(' => (1, T::Lp),
                ')' => (1, T::Rp),
                ',' => (1, T::Comma),
                '!' => (1, T::BoolNot),
                '~' => (1, T::BwNot),
                '*' => (1, T::Mul),
                '/' => (1, T::Div),
                '%' => (1, T::Rem),
                '+' => (1, T::Add),
                '-' => (1, T::Sub),
                '<' => (1, T::Lt),
                '>' => (1, T::Gt),
                '&' => (1, T::BwAnd),
                '^' => (1, T::BwXor),
                '|' => (1, T::BwOr),
                '?' => (1, T::Cond),
                ':' => (1, T::Colon),
                _ => {
                    let v = match_variable(rest);
                    let (n, nt) = match_number(rest);
                    if v > 0 && v >= n {
                        (v, T::Variable)
                    } else if n > 0 {
                        (n, nt)
                    } else {
                        // JavascriptErrorHandlingLexer.recover: the text
                        // from the token's start to the character the
                        // lexer stopped at, past the prefix of a token
                        // it had read ('=' of '==', '.' of '.5')
                        let read = usize::from(matches!(c, '=' | '.'));
                        let end = (i + read).min(s.len() - 1);
                        let text: String = s[i..=end].iter().collect();
                        return Err(CompileError::Parse {
                            message: format!("unexpected character '{}' on line ({line}) position ({})", escape(&text), i - line_start),
                            offset: i,
                            cause: Some(LEXER_NO_VIABLE_ALT),
                        });
                    }
                }
            }
        };
        tokens.push(Token { t, text: s[i..i + len].iter().collect(), start: i, line, column: i - line_start });
        i += len;
    }
    tokens.push(Token { t: T::Eof, text: String::new(), start: s.len(), line, column: s.len() - line_start });
    Ok(tokens)
}

// --------------------------------------------------------------- parser

/// The binary operators by precedence, loosest first (the grammar lists
/// its alternatives tightest first); the conditional is looser still
const LEVELS: [&[T]; 10] = [
    &[T::BoolOr],
    &[T::BoolAnd],
    &[T::BwOr],
    &[T::BwXor],
    &[T::BwAnd],
    &[T::Eq, T::Ne],
    &[T::Lt, T::Lte, T::Gt, T::Gte],
    &[T::Lsh, T::Rsh, T::Ush],
    &[T::Add, T::Sub],
    &[T::Mul, T::Div, T::Rem],
];

/// An external's text and position, kept to build the call or variable
/// once the tree is parsed (the compiler's visitor runs after the parse)
#[derive(Debug, Clone)]
enum Raw {
    Long(String, u32),
    Double(f64),
    External { name: String, start: usize, args: Option<Vec<Raw>> },
    Unary(Unary, Box<Raw>),
    Binary(Binary, Box<Raw>, Box<Raw>),
    Cond(Box<Raw>, Box<Raw>, Box<Raw>),
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &Token {
        &self.tokens[self.pos]
    }

    fn next(&mut self) -> Token {
        let t = self.tokens[self.pos].clone();
        if t.t != T::Eof {
            self.pos += 1;
        }
        t
    }

    /// recoverInline: the token where another was required (the rule's
    /// follow: the operator loops' predictions have already exited)
    fn mismatch(&self, expected: T) -> CompileError {
        let tok = self.peek();
        CompileError::Parse {
            message: format!(
                "unexpected token {} on line ({}) position ({}) was expecting one of {}",
                token_display(tok),
                tok.line,
                tok.column,
                display_name(expected)
            ),
            offset: tok.start,
            cause: None,
        }
    }

    /// NoViableAltException: no expression can start here
    fn no_viable(&self) -> CompileError {
        let tok = self.peek();
        let message = if tok.t == T::Eof {
            "unexpected end of expression".to_string()
        } else {
            format!("invalid sequence of tokens near {} on line ({}) position ({})", token_display(tok), tok.line, tok.column)
        };
        CompileError::Parse { message, offset: tok.start, cause: Some(NO_VIABLE_ALT) }
    }

    fn expression(&mut self) -> Result<Raw, CompileError> {
        let test = self.binary(0)?;
        if self.peek().t == T::Cond {
            self.next();
            let then = self.expression()?;
            if self.peek().t != T::Colon {
                return Err(self.mismatch(T::Colon));
            }
            self.next();
            // right associative
            let otherwise = self.expression()?;
            return Ok(Raw::Cond(Box::new(test), Box::new(then), Box::new(otherwise)));
        }
        Ok(test)
    }

    fn binary(&mut self, level: usize) -> Result<Raw, CompileError> {
        if level == LEVELS.len() {
            return self.unary();
        }
        let mut left = self.binary(level + 1)?;
        while LEVELS[level].contains(&self.peek().t) {
            let op = match self.next().t {
                T::BoolOr => Binary::Or,
                T::BoolAnd => Binary::And,
                T::BwOr => Binary::BwOr,
                T::BwXor => Binary::BwXor,
                T::BwAnd => Binary::BwAnd,
                T::Eq => Binary::Eq,
                T::Ne => Binary::Ne,
                T::Lt => Binary::Lt,
                T::Lte => Binary::Lte,
                T::Gt => Binary::Gt,
                T::Gte => Binary::Gte,
                T::Lsh => Binary::Lsh,
                T::Rsh => Binary::Rsh,
                T::Ush => Binary::Ush,
                T::Add => Binary::Add,
                T::Sub => Binary::Sub,
                T::Mul => Binary::Mul,
                T::Div => Binary::Div,
                _ => Binary::Rem,
            };
            let right = self.binary(level + 1)?;
            left = Raw::Binary(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Raw, CompileError> {
        let op = match self.peek().t {
            T::BoolNot => Some(Unary::Not),
            T::BwNot => Some(Unary::BwNot),
            T::Add => Some(Unary::Plus),
            T::Sub => Some(Unary::Neg),
            _ => None,
        };
        if let Some(op) = op {
            self.next();
            return Ok(Raw::Unary(op, Box::new(self.unary()?)));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Raw, CompileError> {
        let tok = self.peek().clone();
        match tok.t {
            T::Lp => {
                self.next();
                let e = self.expression()?;
                if self.peek().t != T::Rp {
                    return Err(self.mismatch(T::Rp));
                }
                self.next();
                Ok(e)
            }
            T::Octal => {
                self.next();
                Ok(Raw::Long(tok.text[1..].to_string(), 8))
            }
            T::Hex => {
                self.next();
                Ok(Raw::Long(tok.text[2..].to_string(), 16))
            }
            T::Decimal => {
                self.next();
                Ok(Raw::Double(tok.text.parse::<f64>().unwrap_or(f64::NAN)))
            }
            T::Variable => {
                self.next();
                let args = if self.peek().t == T::Lp {
                    self.next();
                    let mut args = Vec::new();
                    if self.peek().t != T::Rp {
                        loop {
                            args.push(self.expression()?);
                            match self.peek().t {
                                T::Comma => {
                                    self.next();
                                }
                                T::Rp => break,
                                _ => return Err(self.mismatch(T::Rp)),
                            }
                        }
                    }
                    self.next();
                    Some(args)
                } else {
                    None
                };
                Ok(Raw::External { name: tok.text, start: tok.start, args })
            }
            _ => Err(self.no_viable()),
        }
    }
}

/// JavascriptCompiler.normalizeQuotes: double quotes become single ones,
/// a single quote inside double quotes is escaped, an escaped double
/// quote loses its backslash
pub fn normalize_quotes(text: &str) -> String {
    let t: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut in_double = false;
    let mut i = 0;
    while i < t.len() {
        let mut c = t[i];
        if c == '\\' {
            i += 1;
            c = t[i];
            if c == '\\' {
                out.push('\\');
            }
        } else if c == '\'' {
            if in_double {
                out.push('\\');
            } else {
                // findSingleQuoteStringEnd: up to the closing quote
                let mut j = i + 1;
                while t[j] != '\'' {
                    if t[j] == '\\' {
                        j += 1;
                    }
                    j += 1;
                }
                out.extend(&t[i..j]);
                i = j;
                c = t[i];
            }
        } else if c == '"' {
            c = '\'';
            in_double = !in_double;
        }
        out.push(c);
        i += 1;
    }
    out
}

struct Builder<'a> {
    source: &'a str,
    externals: Vec<String>,
}

impl Builder<'_> {
    /// The compiler's visitor, depth first: the functions resolved, the
    /// externals numbered as met
    fn build(&mut self, raw: Raw) -> Result<Node, CompileError> {
        Ok(match raw {
            Raw::Long(digits, radix) => match i64::from_str_radix(&digits, radix) {
                Ok(l) => Node::Long(l),
                // Long.parseLong's NumberFormatException.forInputString
                Err(_) => return Err(CompileError::NumberFormat(format!("For input string: \"{digits}\" under radix {radix}"))),
            },
            Raw::Double(d) => Node::Double(d),
            Raw::External { name, start, args } => {
                let parens = args.is_some();
                let arguments = args.as_ref().map_or(0, Vec::len);
                let function = if parens { FUNCTIONS.iter().find(|(n, ..)| *n == name) } else { None };
                if let Some(&(_, f, arity)) = function {
                    if arguments != arity {
                        return Err(CompileError::Parse {
                            message: format!(
                                "Invalid expression '{}': Expected ({arity}) arguments for function call ({name}), but found ({arguments}).",
                                self.source
                            ),
                            offset: start,
                            cause: None,
                        });
                    }
                    let mut built = Vec::with_capacity(arguments);
                    for a in args.expect("parens") {
                        built.push(self.build(a)?);
                    }
                    Node::Call(f, built)
                } else if !parens || (arguments == 0 && name.contains('.')) {
                    // the context's text: the tokens without whitespace
                    let text = if parens { format!("{name}()") } else { name };
                    let text = normalize_quotes(&text);
                    let index = match self.externals.iter().position(|e| *e == text) {
                        Some(i) => i,
                        None => {
                            self.externals.push(text);
                            self.externals.len() - 1
                        }
                    };
                    Node::Var(index)
                } else {
                    return Err(CompileError::Parse {
                        message: format!("Invalid expression '{}': Unrecognized function call ({name}).", self.source),
                        offset: start,
                        cause: None,
                    });
                }
            }
            Raw::Unary(op, e) => Node::Unary(op, Box::new(self.build(*e)?)),
            Raw::Binary(op, a, b) => {
                let a = self.build(*a)?;
                Node::Binary(op, Box::new(a), Box::new(self.build(*b)?))
            }
            Raw::Cond(c, t, f) => {
                let c = self.build(*c)?;
                let t = self.build(*t)?;
                Node::Cond(Box::new(c), Box::new(t), Box::new(self.build(*f)?))
            }
        })
    }
}

/// JavascriptCompiler.compile(sourceText, DEFAULT_FUNCTIONS)
pub fn compile(source: &str) -> Result<Expression, CompileError> {
    let tokens = lex(source)?;
    let mut parser = Parser { tokens, pos: 0 };
    let raw = parser.expression()?;
    if parser.peek().t != T::Eof {
        return Err(parser.mismatch(T::Eof));
    }
    let mut builder = Builder { source, externals: Vec::new() };
    let root = builder.build(raw)?;
    Ok(Expression { source: source.to_string(), variables: builder.externals, root })
}

/// VariableContext.Type
#[derive(Debug, Clone, PartialEq)]
pub enum VariablePart {
    Member(String),
    StrIndex(String),
    IntIndex(i32),
    Method(String),
}

/// VariableContext.parse: a variable's members, indices and method calls
pub fn parse_variable(variable: &str) -> Vec<VariablePart> {
    let t: Vec<char> = variable.chars().collect();
    let mut parts = Vec::new();
    let mut i = add_member(&t, 0, &mut parts);
    while i < t.len() {
        if t[i] == '[' {
            i += 1;
            if t.get(i) == Some(&'\'') {
                // a single quoted index, unescaped
                let start = i + 1;
                let mut j = start;
                while j < t.len() && t[j] != '\'' {
                    if t[j] == '\\' {
                        j += 1;
                    }
                    j += 1;
                }
                let mut text = String::new();
                let mut k = start;
                while k < j.min(t.len()) {
                    if t[k] == '\\' {
                        k += 1;
                    }
                    if let Some(c) = t.get(k) {
                        text.push(*c);
                    }
                    k += 1;
                }
                parts.push(VariablePart::StrIndex(text));
                i = j + 1;
            } else {
                let mut j = i;
                while j < t.len() && t[j] != ']' {
                    j += 1;
                }
                let digits: String = t[i..j].iter().collect();
                parts.push(VariablePart::IntIndex(digits.parse().unwrap_or(0)));
                i = j;
            }
            i += 1;
        } else {
            i = add_member(&t, i + 1, &mut parts);
        }
    }
    parts
}

fn add_member(t: &[char], i: usize, parts: &mut Vec<VariablePart>) -> usize {
    let mut j = i + 1;
    while j < t.len() && t[j] != '[' && t[j] != '.' && t[j] != '(' {
        j += 1;
    }
    let name: String = t[i.min(t.len())..j.min(t.len())].iter().collect();
    if j + 1 < t.len() && t[j] == '(' && t[j + 1] == ')' {
        parts.push(VariablePart::Method(name));
        j + 2
    } else {
        parts.push(VariablePart::Member(name));
        j
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval_src(src: &str, values: &[f64]) -> f64 {
        compile(src).unwrap().evaluate(values)
    }

    #[test]
    fn evaluates_with_the_bytecode_types() {
        assert_eq!(eval_src("1 + 2 * 3", &[]), 7.0);
        assert_eq!(eval_src("-2 * 3", &[]), -6.0);
        assert_eq!(eval_src("7 % 3", &[]), 1.0);
        assert_eq!(eval_src("1 < 2", &[]), 1.0);
        assert_eq!(eval_src("1 == 2", &[]), 0.0);
        // a boolean test reads its operand as an int: 0.5 is false
        assert_eq!(eval_src("!0.5", &[]), 1.0);
        assert_eq!(eval_src("0.5 ? 1 : 2", &[]), 2.0);
        assert_eq!(eval_src("1.5 && 2", &[]), 1.0);
        // bitwise operators on longs, shifts modulo 64
        assert_eq!(eval_src("5 & 3", &[]), 1.0);
        assert_eq!(eval_src("1 << 65", &[]), 2.0);
        assert_eq!(eval_src("-1 >>> 60", &[]), 15.0);
        assert_eq!(eval_src("~0", &[]), -1.0);
        assert_eq!(eval_src("0x1F + 010", &[]), 39.0);
        assert_eq!(eval_src("1 ? 2 : 0 ? 3 : 4", &[]), 2.0);
        assert_eq!(eval_src("max(1, 2) + pow(2, 3) + abs(-1)", &[]), 11.0);
        let e = compile("doc['a'].value + doc[\"a\"].value * x + x").unwrap();
        assert_eq!(e.variables, vec!["doc['a'].value".to_string(), "x".to_string()]);
        assert_eq!(e.evaluate(&[2.0, 3.0]), 2.0 + 2.0 * 3.0 + 3.0);
        assert_eq!(compile("doc['a'].empty ( )").unwrap().variables, vec!["doc['a'].empty()".to_string()]);
    }

    #[test]
    fn java_math_special_cases() {
        assert!(java_pow(1.0, f64::NAN).is_nan());
        assert!(java_max(f64::NAN, 1.0).is_nan());
        assert!(java_min(0.0, -0.0).is_sign_negative());
        assert!(java_max(-0.0, 0.0).is_sign_positive());
    }

    #[test]
    fn reports_the_compilers_errors() {
        let err = |s: &str| match compile(s) {
            Err(CompileError::Parse { message, offset, .. }) => (message, offset),
            other => panic!("{other:?}"),
        };
        assert_eq!(err("1 +").0, "unexpected end of expression");
        assert_eq!(err("1 = 2"), ("unexpected character '= ' on line (1) position (2)".into(), 2));
        assert_eq!(err("1 #"), ("unexpected character '#' on line (1) position (2)".into(), 2));
        assert_eq!(err("1 =").0, "unexpected character '=' on line (1) position (2)");
        assert_eq!(err("1 2").0, "unexpected token '2' on line (1) position (2) was expecting one of <EOF>");
        assert_eq!(err("max(1 2)").0, "unexpected token '2' on line (1) position (6) was expecting one of RP");
        assert_eq!(err("foo(1)").0, "Invalid expression 'foo(1)': Unrecognized function call (foo).");
        assert_eq!(err("pow(1)").0, "Invalid expression 'pow(1)': Expected (2) arguments for function call (pow), but found (1).");
        assert_eq!(compile("0x10000000000000000"), Err(CompileError::NumberFormat("For input string: \"10000000000000000\" under radix 16".into())));
    }

    #[test]
    fn parses_variables_as_variable_context_does() {
        assert_eq!(
            parse_variable("doc['f'].date.getYear()"),
            vec![
                VariablePart::Member("doc".into()),
                VariablePart::StrIndex("f".into()),
                VariablePart::Member("date".into()),
                VariablePart::Method("getYear".into())
            ]
        );
        assert_eq!(parse_variable("a[2]"), vec![VariablePart::Member("a".into()), VariablePart::IntIndex(2)]);
    }
}
