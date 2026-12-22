// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/lang-painless/src/main/java/org/elasticsearch/painless/:
//   node/{SClass,SFunction,SBlock,SDeclBlock,SDeclaration,SExpression,
//     SReturn,SIf,SIfElse,SWhile,SDo,SFor,SEach,STry,SCatch,SThrow,
//     SBreak,SContinue}.java
//   node/{EAssignment,EBinary,EBooleanComp,EBooleanConstant,EBrace,ECall,
//     ECallLocal,EComp,EConditional,EDecimal,EDot,EElvis,EExplicit,
//     EFunctionRef,EInstanceof,ELambda,EListInit,EMapInit,ENewArray,
//     ENewObj,ENull,ENumeric,ERegex,EString,ESymbol,EUnary}.java
//   Operation.java
//
// The user tree the Walker builds from the parse: each node keeps the
// byte offset of the start of the grammar rule it came from (the
// Location Painless reports errors at).

/// Operation: the operators of binary, unary, comparison and compound
/// assignment nodes
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Mul,
    Div,
    Rem,
    Add,
    Sub,
    Find,
    Match,
    Lsh,
    Rsh,
    Ush,
    BwNot,
    BwAnd,
    Xor,
    BwOr,
    Not,
    And,
    Or,
    Lt,
    Lte,
    Gt,
    Gte,
    Eq,
    Eqr,
    Ne,
    Ner,
}

impl Op {
    /// Operation.symbol
    pub fn symbol(self) -> &'static str {
        match self {
            Op::Mul => "*",
            Op::Div => "/",
            Op::Rem => "%",
            Op::Add => "+",
            Op::Sub => "-",
            Op::Find => "=~",
            Op::Match => "==~",
            Op::Lsh => "<<",
            Op::Rsh => ">>",
            Op::Ush => ">>>",
            Op::BwNot => "~",
            Op::BwAnd => "&",
            Op::Xor => "^",
            Op::BwOr => "|",
            Op::Not => "!",
            Op::And => "&&",
            Op::Or => "||",
            Op::Lt => "<",
            Op::Lte => "<=",
            Op::Gt => ">",
            Op::Gte => ">=",
            Op::Eq => "==",
            Op::Eqr => "===",
            Op::Ne => "!=",
            Op::Ner => "!==",
        }
    }

    /// Operation.name
    pub fn name(self) -> &'static str {
        match self {
            Op::Mul => "multiplication",
            Op::Div => "division",
            Op::Rem => "remainder",
            Op::Add => "addition",
            Op::Sub => "subtraction",
            Op::Find => "find",
            Op::Match => "match",
            Op::Lsh => "left shift",
            Op::Rsh => "right shift",
            Op::Ush => "unsigned shift",
            Op::BwNot => "bitwise not",
            Op::BwAnd => "bitwise and",
            Op::Xor => "bitwise xor",
            Op::BwOr => "boolean or",
            Op::Not => "boolean not",
            Op::And => "boolean and",
            Op::Or => "boolean or",
            Op::Lt => "less than",
            Op::Lte => "less than or equals",
            Op::Gt => "greater than",
            Op::Gte => "greater than or equals",
            Op::Eq => "equals",
            Op::Eqr => "reference equals",
            Op::Ne => "not equals",
            Op::Ner => "reference not equals",
        }
    }
}

/// A declared type as written: a (possibly dotted) name and its array
/// dimensions
#[derive(Clone, Debug, PartialEq)]
pub struct TypeName {
    pub at: usize,
    pub name: String,
    pub dims: usize,
}

impl TypeName {
    /// the canonical text Painless looks the type up by (name, then []s)
    pub fn canonical(&self) -> String {
        format!("{}{}", self.name, "[]".repeat(self.dims))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub at: usize,
    pub functions: Vec<Function>,
    pub statements: Vec<Stmt>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    pub at: usize,
    pub ret: TypeName,
    pub name: String,
    pub params: Vec<(TypeName, String)>,
    pub body: Block,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub at: usize,
    pub statements: Vec<Stmt>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Trap {
    pub at: usize,
    pub ty: TypeName,
    pub name: String,
    pub block: Block,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeclVar {
    pub at: usize,
    pub name: String,
    pub value: Option<Expr>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    If { at: usize, cond: Expr, then: Block, otherwise: Option<Block> },
    While { at: usize, cond: Expr, body: Option<Block> },
    Do { at: usize, body: Block, cond: Expr },
    For { at: usize, init: Option<Box<Stmt>>, cond: Option<Expr>, after: Option<Expr>, body: Option<Block> },
    Each { at: usize, ty: TypeName, name: String, iterable: Expr, body: Block },
    /// `for (x in e)`: the variable is def
    InEach { at: usize, name: String, iterable: Expr, body: Block },
    Try { at: usize, block: Block, traps: Vec<Trap> },
    /// SDeclBlock: a declaration of one type, each variable its own
    Decl { at: usize, ty: TypeName, vars: Vec<DeclVar> },
    Continue { at: usize },
    Break { at: usize },
    Return { at: usize, value: Option<Expr> },
    Throw { at: usize, value: Expr },
    Expr { at: usize, expr: Expr },
}

impl Stmt {
    pub fn at(&self) -> usize {
        match self {
            Stmt::If { at, .. }
            | Stmt::While { at, .. }
            | Stmt::Do { at, .. }
            | Stmt::For { at, .. }
            | Stmt::Each { at, .. }
            | Stmt::InEach { at, .. }
            | Stmt::Try { at, .. }
            | Stmt::Decl { at, .. }
            | Stmt::Continue { at }
            | Stmt::Break { at }
            | Stmt::Return { at, .. }
            | Stmt::Throw { at, .. }
            | Stmt::Expr { at, .. } => *at,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LambdaBody {
    Block(Block),
    Expr(Box<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    /// EAssignment: `lhs = rhs`, a compound `lhs op= rhs`, or ++/-- (the
    /// rhs the constant 1, post for the postfix forms)
    Assign { at: usize, lhs: Box<Expr>, rhs: Box<Expr>, post: bool, op: Option<Op> },
    Binary { at: usize, op: Op, left: Box<Expr>, right: Box<Expr> },
    BoolComp { at: usize, op: Op, left: Box<Expr>, right: Box<Expr> },
    Comp { at: usize, op: Op, left: Box<Expr>, right: Box<Expr> },
    Conditional { at: usize, cond: Box<Expr>, then: Box<Expr>, otherwise: Box<Expr> },
    Elvis { at: usize, left: Box<Expr>, right: Box<Expr> },
    Instanceof { at: usize, expr: Box<Expr>, ty: TypeName },
    Unary { at: usize, op: Op, expr: Box<Expr> },
    /// EExplicit: `(type) expr`
    Cast { at: usize, ty: TypeName, expr: Box<Expr> },
    Bool { at: usize, value: bool },
    Null { at: usize },
    /// ENumeric: the digits (without a radix prefix) and the radix
    Numeric { at: usize, text: String, radix: u32 },
    Decimal { at: usize, text: String },
    Str { at: usize, value: String },
    Regex { at: usize, pattern: String, flags: String },
    ListInit { at: usize, values: Vec<Expr> },
    MapInit { at: usize, keys: Vec<Expr>, values: Vec<Expr> },
    NewArray { at: usize, ty: String, values: Vec<Expr>, initialize: bool },
    NewObj { at: usize, ty: String, args: Vec<Expr> },
    /// ESymbol: a variable or a type
    Symbol { at: usize, name: String },
    CallLocal { at: usize, name: String, args: Vec<Expr> },
    Call { at: usize, prefix: Box<Expr>, name: String, args: Vec<Expr>, null_safe: bool },
    Dot { at: usize, prefix: Box<Expr>, name: String, null_safe: bool },
    Brace { at: usize, prefix: Box<Expr>, index: Box<Expr> },
    Lambda { at: usize, params: Vec<(Option<TypeName>, String)>, body: LambdaBody },
    /// EFunctionRef: `Type::method`, `Type::new`, `this::method`
    FunctionRef { at: usize, ty: String, method: String },
}

impl Expr {
    pub fn at(&self) -> usize {
        match self {
            Expr::Assign { at, .. }
            | Expr::Binary { at, .. }
            | Expr::BoolComp { at, .. }
            | Expr::Comp { at, .. }
            | Expr::Conditional { at, .. }
            | Expr::Elvis { at, .. }
            | Expr::Instanceof { at, .. }
            | Expr::Unary { at, .. }
            | Expr::Cast { at, .. }
            | Expr::Bool { at, .. }
            | Expr::Null { at }
            | Expr::Numeric { at, .. }
            | Expr::Decimal { at, .. }
            | Expr::Str { at, .. }
            | Expr::Regex { at, .. }
            | Expr::ListInit { at, .. }
            | Expr::MapInit { at, .. }
            | Expr::NewArray { at, .. }
            | Expr::NewObj { at, .. }
            | Expr::Symbol { at, .. }
            | Expr::CallLocal { at, .. }
            | Expr::Call { at, .. }
            | Expr::Dot { at, .. }
            | Expr::Brace { at, .. }
            | Expr::Lambda { at, .. }
            | Expr::FunctionRef { at, .. } => *at,
        }
    }
}
