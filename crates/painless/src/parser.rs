// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/lang-painless/src/main/:
//   antlr/PainlessParser.g4 (the grammar)
//   java/org/elasticsearch/painless/antlr/Walker.java (the user tree each
//     rule builds, and the location each node keeps)
//   java/org/elasticsearch/painless/antlr/ParserErrorStrategy.java (the
//     messages of a syntax error)
//
// A recursive-descent parser of PainlessParser.g4 building Walker's
// tree. ANTLR's adaptive prediction picks among a rule's alternatives by
// looking ahead as far as needed; here a declaration, a cast, a lambda or
// a function reference is tried first and the parser backtracks to the
// next alternative when it does not fit (JVM artifact: the generated ATN
// interpreter, replaced by these explicit choices). A syntax error is
// reported as ANTLR's no-viable-alternative message at the offending
// token; where ANTLR would list the expected tokens instead ("unexpected
// token [x] was expecting one of [...]"), the message differs.

use crate::ast::*;
use crate::error::{Cause, CompileError};
use crate::lexer::{display, lex, Token, T};

pub fn parse(source: &str) -> Result<Source, CompileError> {
    let tokens = lex(source)?;
    let mut p = Parser { source, tokens, pos: 0 };
    p.source()
}

struct Parser<'s> {
    source: &'s str,
    tokens: Vec<Token>,
    pos: usize,
}

type R<T> = Result<T, CompileError>;

impl<'s> Parser<'s> {
    fn peek(&self) -> T {
        self.tokens[self.pos].t
    }

    fn peek_at(&self, n: usize) -> T {
        self.tokens.get(self.pos + n).map_or(T::Eof, |t| t.t)
    }

    fn tok(&self) -> Token {
        self.tokens[self.pos]
    }

    fn at(&self) -> usize {
        self.tokens[self.pos].start
    }

    fn bump(&mut self) -> Token {
        let t = self.tokens[self.pos];
        if t.t != T::Eof {
            self.pos += 1;
        }
        t
    }

    fn eat(&mut self, t: T) -> bool {
        if self.peek() == t {
            self.bump();
            true
        } else {
            false
        }
    }

    /// ParserErrorStrategy.recover on a NoViableAltException
    fn error(&self) -> CompileError {
        let token = self.tok();
        let reason = if token.t == T::Eof {
            "unexpected end of script.".to_string()
        } else {
            format!("invalid sequence of tokens near ['{}'].", display(token.text(self.source)))
        };
        CompileError {
            offset: token.start,
            cause: Cause::new("illegal_argument_exception", reason)
                .with_cause(Cause { kind: "no_viable_alt_exception".into(), reason: None, caused_by: None, frames: Vec::new() }),
        }
    }

    fn expect(&mut self, t: T) -> R<Token> {
        if self.peek() == t {
            Ok(self.bump())
        } else {
            Err(self.error())
        }
    }

    /// source: function* statement* EOF
    fn source(&mut self) -> R<Source> {
        let at = self.at();
        let mut functions = Vec::new();
        loop {
            let save = self.pos;
            match self.function()? {
                Some(f) => functions.push(f),
                None => {
                    self.pos = save;
                    break;
                }
            }
        }
        let mut statements = Vec::new();
        while self.peek() != T::Eof {
            statements.push(self.statement()?);
        }
        Ok(Source { at, functions, statements })
    }

    /// function: decltype ID parameters block
    fn function(&mut self) -> R<Option<Function>> {
        let at = self.at();
        let Some(ret) = self.decltype() else { return Ok(None) };
        if self.peek() != T::Id || self.peek_at(1) != T::Lp {
            return Ok(None);
        }
        let name = self.bump().text(self.source).to_string();
        // parameters: LP ( decltype ID ( COMMA decltype ID )* )? RP
        self.expect(T::Lp)?;
        let mut params = Vec::new();
        if self.peek() != T::Rp {
            loop {
                let Some(ty) = self.decltype() else { return Ok(None) };
                if self.peek() != T::Id {
                    return Ok(None);
                }
                params.push((ty, self.bump().text(self.source).to_string()));
                if !self.eat(T::Comma) {
                    break;
                }
            }
        }
        if !self.eat(T::Rp) || self.peek() != T::LBrack {
            return Ok(None);
        }
        let body = self.block()?;
        Ok(Some(Function { at, ret, name, params, body }))
    }

    /// statement: rstatement | dstatement ( SEMICOLON | EOF )
    fn statement(&mut self) -> R<Stmt> {
        if let Some(s) = self.rstatement()? {
            return Ok(s);
        }
        let s = self.dstatement()?;
        if !self.eat(T::Semicolon) && self.peek() != T::Eof {
            return Err(self.error());
        }
        Ok(s)
    }

    fn rstatement(&mut self) -> R<Option<Stmt>> {
        let at = self.at();
        Ok(Some(match self.peek() {
            T::If => {
                self.bump();
                self.expect(T::Lp)?;
                let cond = self.expression()?;
                self.expect(T::Rp)?;
                let then = self.trailer()?;
                let otherwise = if self.eat(T::Else) { Some(self.trailer()?) } else { None };
                Stmt::If { at, cond, then, otherwise }
            }
            T::While => {
                self.bump();
                self.expect(T::Lp)?;
                let cond = self.expression()?;
                self.expect(T::Rp)?;
                let body = if self.eat(T::Semicolon) { None } else { Some(self.trailer()?) };
                Stmt::While { at, cond, body }
            }
            T::For => {
                self.bump();
                self.expect(T::Lp)?;
                // each: decltype ID COLON expression; ineach: ID IN expression
                if self.peek() == T::Id && self.peek_at(1) == T::In {
                    let name = self.bump().text(self.source).to_string();
                    self.bump();
                    let iterable = self.expression()?;
                    self.expect(T::Rp)?;
                    let body = self.trailer()?;
                    return Ok(Some(Stmt::InEach { at, name, iterable, body }));
                }
                let save = self.pos;
                if let Some(ty) = self.decltype() {
                    if self.peek() == T::Id && self.peek_at(1) == T::Colon {
                        let name = self.bump().text(self.source).to_string();
                        self.bump();
                        let iterable = self.expression()?;
                        self.expect(T::Rp)?;
                        let body = self.trailer()?;
                        return Ok(Some(Stmt::Each { at, ty, name, iterable, body }));
                    }
                }
                self.pos = save;
                // initializer: declaration | expression
                let init = if self.peek() == T::Semicolon {
                    None
                } else {
                    let init_at = self.at();
                    Some(Box::new(match self.declaration()? {
                        Some(d) => d,
                        None => Stmt::Expr { at: init_at, expr: self.expression()? },
                    }))
                };
                self.expect(T::Semicolon)?;
                let cond = if self.peek() == T::Semicolon { None } else { Some(self.expression()?) };
                self.expect(T::Semicolon)?;
                let after = if self.peek() == T::Rp { None } else { Some(self.expression()?) };
                self.expect(T::Rp)?;
                let body = if self.eat(T::Semicolon) { None } else { Some(self.trailer()?) };
                Stmt::For { at, init, cond, after, body }
            }
            T::Try => {
                self.bump();
                let block = self.block()?;
                let mut traps = Vec::new();
                while self.peek() == T::Catch {
                    let trap_at = self.at();
                    self.bump();
                    self.expect(T::Lp)?;
                    let ty = self.type_name().ok_or_else(|| self.error())?;
                    let name = self.expect(T::Id)?.text(self.source).to_string();
                    self.expect(T::Rp)?;
                    let block = self.block()?;
                    traps.push(Trap { at: trap_at, ty, name, block });
                }
                if traps.is_empty() {
                    return Err(self.error());
                }
                Stmt::Try { at, block, traps }
            }
            _ => return Ok(None),
        }))
    }

    fn dstatement(&mut self) -> R<Stmt> {
        let at = self.at();
        Ok(match self.peek() {
            T::Do => {
                self.bump();
                let body = self.block()?;
                self.expect(T::While)?;
                self.expect(T::Lp)?;
                let cond = self.expression()?;
                self.expect(T::Rp)?;
                Stmt::Do { at, body, cond }
            }
            T::Continue => {
                self.bump();
                Stmt::Continue { at }
            }
            T::Break => {
                self.bump();
                Stmt::Break { at }
            }
            T::Return => {
                self.bump();
                let value = if matches!(self.peek(), T::Semicolon | T::Eof | T::RBrack) { None } else { Some(self.expression()?) };
                Stmt::Return { at, value }
            }
            T::Throw => {
                self.bump();
                Stmt::Throw { at, value: self.expression()? }
            }
            _ => match self.declaration()? {
                Some(d) => d,
                None => Stmt::Expr { at, expr: self.expression()? },
            },
        })
    }

    /// trailer: block | statement (a statement becomes a block of one)
    fn trailer(&mut self) -> R<Block> {
        if self.peek() == T::LBrack {
            return self.block();
        }
        let at = self.at();
        Ok(Block { at, statements: vec![self.statement()?] })
    }

    /// block: LBRACK statement* dstatement? RBRACK
    fn block(&mut self) -> R<Block> {
        let at = self.at();
        self.expect(T::LBrack)?;
        let mut statements = Vec::new();
        while self.peek() != T::RBrack {
            if self.peek() == T::Eof {
                return Err(self.error());
            }
            if let Some(s) = self.rstatement()? {
                statements.push(s);
                continue;
            }
            let s = self.dstatement()?;
            statements.push(s);
            if !self.eat(T::Semicolon) {
                if self.peek() != T::RBrack {
                    return Err(self.error());
                }
                break;
            }
        }
        self.expect(T::RBrack)?;
        Ok(Block { at, statements })
    }

    /// declaration: decltype declvar (COMMA declvar)*, when a decltype is
    /// followed by an ID; else None (the position restored)
    fn declaration(&mut self) -> R<Option<Stmt>> {
        let save = self.pos;
        let at = self.at();
        let Some(ty) = self.decltype() else {
            self.pos = save;
            return Ok(None);
        };
        if self.peek() != T::Id {
            self.pos = save;
            return Ok(None);
        }
        let mut vars = Vec::new();
        loop {
            let var_at = self.at();
            let name = self.expect(T::Id)?.text(self.source).to_string();
            let value = if self.eat(T::Assign) { Some(self.expression()?) } else { None };
            vars.push(DeclVar { at: var_at, name, value });
            if !self.eat(T::Comma) {
                break;
            }
        }
        Ok(Some(Stmt::Decl { at, ty, vars }))
    }

    /// type: DEF | PRIMITIVE | ID (DOT DOTID)*
    fn type_name(&mut self) -> Option<TypeName> {
        let at = self.at();
        match self.peek() {
            T::Def | T::Primitive => {
                let name = self.bump().text(self.source).to_string();
                Some(TypeName { at, name, dims: 0 })
            }
            T::Id => {
                let mut name = self.bump().text(self.source).to_string();
                while self.peek() == T::Dot && self.peek_at(1) == T::DotId {
                    self.bump();
                    name.push('.');
                    name.push_str(self.bump().text(self.source));
                }
                Some(TypeName { at, name, dims: 0 })
            }
            _ => None,
        }
    }

    /// decltype: type (LBRACE RBRACE)*
    fn decltype(&mut self) -> Option<TypeName> {
        let save = self.pos;
        let Some(mut ty) = self.type_name() else {
            self.pos = save;
            return None;
        };
        while self.peek() == T::LBrace && self.peek_at(1) == T::RBrace {
            self.bump();
            self.bump();
            ty.dims += 1;
        }
        Some(ty)
    }

    /// expression: noncondexpression, `? :`, or an assignment
    fn expression(&mut self) -> R<Expr> {
        let at = self.at();
        let left = self.noncond(0)?;
        if self.peek() == T::Cond {
            self.bump();
            let then = self.expression()?;
            self.expect(T::Colon)?;
            let otherwise = self.expression()?;
            return Ok(Expr::Conditional { at, cond: Box::new(left), then: Box::new(then), otherwise: Box::new(otherwise) });
        }
        let op = match self.peek() {
            T::Assign => Some(None),
            T::AMul => Some(Some(Op::Mul)),
            T::ADiv => Some(Some(Op::Div)),
            T::ARem => Some(Some(Op::Rem)),
            T::AAdd => Some(Some(Op::Add)),
            T::ASub => Some(Some(Op::Sub)),
            T::ALsh => Some(Some(Op::Lsh)),
            T::ARsh => Some(Some(Op::Rsh)),
            T::AUsh => Some(Some(Op::Ush)),
            T::AAnd => Some(Some(Op::BwAnd)),
            T::AXor => Some(Some(Op::Xor)),
            T::AOr => Some(Some(Op::BwOr)),
            _ => None,
        };
        if let Some(op) = op {
            self.bump();
            let rhs = self.expression()?;
            return Ok(Expr::Assign { at, lhs: Box::new(left), rhs: Box::new(rhs), post: false, op });
        }
        Ok(left)
    }

    /// noncondexpression by precedence climbing; the levels from the
    /// grammar's alternatives (an earlier alternative binds tighter)
    fn noncond(&mut self, min: u8) -> R<Expr> {
        let at = self.at();
        let mut left = self.unary()?;
        loop {
            let level = match self.peek() {
                T::Mul | T::Div | T::Rem => 13,
                T::Add | T::Sub => 12,
                T::Find | T::Match => 11,
                T::Lsh | T::Rsh | T::Ush => 10,
                T::Lt | T::Lte | T::Gt | T::Gte => 9,
                T::Instanceof => 8,
                T::Eq | T::Eqr | T::Ne | T::Ner => 7,
                T::BwAnd => 6,
                T::Xor => 5,
                T::BwOr => 4,
                T::BoolAnd => 3,
                T::BoolOr => 2,
                T::Elvis => 1,
                _ => break,
            };
            if level < min {
                break;
            }
            let t = self.bump().t;
            if t == T::Instanceof {
                let ty = self.decltype().ok_or_else(|| self.error())?;
                left = Expr::Instanceof { at, expr: Box::new(left), ty };
                continue;
            }
            // left associative but ELVIS (right)
            let right = if t == T::Elvis { self.noncond(level)? } else { self.noncond(level + 1)? };
            let (l, r) = (Box::new(left), Box::new(right));
            left = match t {
                T::Mul => Expr::Binary { at, op: Op::Mul, left: l, right: r },
                T::Div => Expr::Binary { at, op: Op::Div, left: l, right: r },
                T::Rem => Expr::Binary { at, op: Op::Rem, left: l, right: r },
                T::Add => Expr::Binary { at, op: Op::Add, left: l, right: r },
                T::Sub => Expr::Binary { at, op: Op::Sub, left: l, right: r },
                T::Find => Expr::Binary { at, op: Op::Find, left: l, right: r },
                T::Match => Expr::Binary { at, op: Op::Match, left: l, right: r },
                T::Lsh => Expr::Binary { at, op: Op::Lsh, left: l, right: r },
                T::Rsh => Expr::Binary { at, op: Op::Rsh, left: l, right: r },
                T::Ush => Expr::Binary { at, op: Op::Ush, left: l, right: r },
                T::BwAnd => Expr::Binary { at, op: Op::BwAnd, left: l, right: r },
                T::Xor => Expr::Binary { at, op: Op::Xor, left: l, right: r },
                T::BwOr => Expr::Binary { at, op: Op::BwOr, left: l, right: r },
                T::Lt => Expr::Comp { at, op: Op::Lt, left: l, right: r },
                T::Lte => Expr::Comp { at, op: Op::Lte, left: l, right: r },
                T::Gt => Expr::Comp { at, op: Op::Gt, left: l, right: r },
                T::Gte => Expr::Comp { at, op: Op::Gte, left: l, right: r },
                T::Eq => Expr::Comp { at, op: Op::Eq, left: l, right: r },
                T::Eqr => Expr::Comp { at, op: Op::Eqr, left: l, right: r },
                T::Ne => Expr::Comp { at, op: Op::Ne, left: l, right: r },
                T::Ner => Expr::Comp { at, op: Op::Ner, left: l, right: r },
                T::BoolAnd => Expr::BoolComp { at, op: Op::And, left: l, right: r },
                T::BoolOr => Expr::BoolComp { at, op: Op::Or, left: l, right: r },
                _ => Expr::Elvis { at, left: l, right: r },
            };
        }
        Ok(left)
    }

    /// unary: (INCR | DECR) chain | (ADD | SUB) unary | unarynotaddsub
    fn unary(&mut self) -> R<Expr> {
        let at = self.at();
        match self.peek() {
            T::Incr | T::Decr => {
                let op = if self.bump().t == T::Incr { Op::Add } else { Op::Sub };
                let target = self.chain()?;
                Ok(Expr::Assign { at, lhs: Box::new(target), rhs: Box::new(one(at)), post: false, op: Some(op) })
            }
            T::Add | T::Sub => {
                let op = if self.bump().t == T::Add { Op::Add } else { Op::Sub };
                let expr = self.unary()?;
                Ok(Expr::Unary { at, op, expr: Box::new(expr) })
            }
            _ => self.unarynotaddsub(),
        }
    }

    /// unarynotaddsub: chain | chain (INCR | DECR) | (BOOLNOT | BWNOT) unary | castexpression
    fn unarynotaddsub(&mut self) -> R<Expr> {
        let at = self.at();
        match self.peek() {
            T::BoolNot | T::BwNot => {
                let op = if self.bump().t == T::BoolNot { Op::Not } else { Op::BwNot };
                let expr = self.unary()?;
                return Ok(Expr::Unary { at, op, expr: Box::new(expr) });
            }
            T::Lp => {
                if let Some(cast) = self.cast()? {
                    return Ok(cast);
                }
            }
            _ => {}
        }
        let chain = self.chain()?;
        match self.peek() {
            T::Incr | T::Decr => {
                let op = if self.bump().t == T::Incr { Op::Add } else { Op::Sub };
                Ok(Expr::Assign { at, lhs: Box::new(chain), rhs: Box::new(one(at)), post: true, op: Some(op) })
            }
            _ => Ok(chain),
        }
    }

    /// castexpression: LP primordefcasttype RP unary
    ///               | LP refcasttype RP unarynotaddsub
    /// None (position restored) when the parenthesis is not a cast
    fn cast(&mut self) -> R<Option<Expr>> {
        let save = self.pos;
        let at = self.at();
        self.bump();
        let ty_at = self.at();
        if matches!(self.peek(), T::Def | T::Primitive) && self.peek_at(1) == T::Rp {
            let name = self.bump().text(self.source).to_string();
            self.bump();
            let expr = self.unary()?;
            return Ok(Some(Expr::Cast { at, ty: TypeName { at: ty_at, name, dims: 0 }, expr: Box::new(expr) }));
        }
        let Some(ty) = self.decltype() else {
            self.pos = save;
            return Ok(None);
        };
        // refcasttype: DEF and PRIMITIVE only as arrays
        if matches!(ty.name.as_str(), "def" | "boolean" | "byte" | "short" | "char" | "int" | "long" | "float" | "double") && ty.dims == 0 {
            self.pos = save;
            return Ok(None);
        }
        if self.peek() != T::Rp {
            self.pos = save;
            return Ok(None);
        }
        self.bump();
        // a cast when a unarynotaddsub follows that a parenthesized
        // expression could not be continued by
        let starts_operand = matches!(
            self.peek(),
            T::Id
                | T::Lp
                | T::Octal
                | T::Hex
                | T::Integer
                | T::Decimal
                | T::Str
                | T::Regex
                | T::True
                | T::False
                | T::Null
                | T::New
                | T::Dollar
                | T::BoolNot
                | T::BwNot
        );
        if !starts_operand {
            self.pos = save;
            return Ok(None);
        }
        let expr = self.unarynotaddsub()?;
        Ok(Some(Expr::Cast { at, ty, expr: Box::new(expr) }))
    }

    /// chain: primary postfix* | arrayinitializer
    fn chain(&mut self) -> R<Expr> {
        if self.peek() == T::New {
            let save = self.pos;
            let at = self.at();
            self.bump();
            let ty = self.type_name().ok_or_else(|| self.error())?;
            if self.peek() == T::LBrace {
                return self.array_initializer(at, ty);
            }
            self.pos = save;
        }
        let primary = self.primary()?;
        self.postfixes(primary)
    }

    fn postfixes(&mut self, mut prefix: Expr) -> R<Expr> {
        loop {
            let at = self.at();
            match self.peek() {
                T::Dot | T::NsDot => {
                    let null_safe = self.bump().t == T::NsDot;
                    let name_tok = self.bump();
                    match name_tok.t {
                        T::DotId if self.peek() == T::Lp => {
                            let args = self.arguments()?;
                            prefix = Expr::Call {
                                at,
                                prefix: Box::new(prefix),
                                name: name_tok.text(self.source).to_string(),
                                args,
                                null_safe,
                            };
                        }
                        T::DotId | T::DotInteger => {
                            prefix = Expr::Dot { at, prefix: Box::new(prefix), name: name_tok.text(self.source).to_string(), null_safe };
                        }
                        _ => {
                            self.pos -= 1;
                            return Err(self.error());
                        }
                    }
                }
                T::LBrace => {
                    self.bump();
                    let index = self.expression()?;
                    self.expect(T::RBrace)?;
                    prefix = Expr::Brace { at, prefix: Box::new(prefix), index: Box::new(index) };
                }
                _ => return Ok(prefix),
            }
        }
    }

    /// arrayinitializer, after NEW type: ( LBRACE expression RBRACE )+
    /// ( postdot postfix* )?, or LBRACE RBRACE LBRACK values RBRACK postfix*
    fn array_initializer(&mut self, at: usize, ty: TypeName) -> R<Expr> {
        if self.peek_at(1) == T::RBrace {
            self.bump();
            self.bump();
            self.expect(T::LBrack)?;
            let mut values = Vec::new();
            if self.peek() != T::RBrack {
                loop {
                    values.push(self.expression()?);
                    if !self.eat(T::Comma) {
                        break;
                    }
                }
            }
            self.expect(T::RBrack)?;
            let array = Expr::NewArray { at, ty: format!("{}[]", ty.name), values, initialize: true };
            return self.postfixes(array);
        }
        let mut name = ty.name;
        let mut values = Vec::new();
        while self.peek() == T::LBrace {
            self.bump();
            values.push(self.expression()?);
            self.expect(T::RBrace)?;
            name.push_str("[]");
        }
        let array = Expr::NewArray { at, ty: name, values, initialize: false };
        // postdot: a call or field access, then any postfix
        if matches!(self.peek(), T::Dot | T::NsDot) {
            return self.postfixes(array);
        }
        Ok(array)
    }

    fn primary(&mut self) -> R<Expr> {
        let at = self.at();
        match self.peek() {
            T::Lp => {
                self.bump();
                let e = self.expression()?;
                self.expect(T::Rp)?;
                Ok(e)
            }
            T::Octal => {
                let text = self.bump().text(self.source);
                Ok(Expr::Numeric { at, text: text[1..].to_string(), radix: 8 })
            }
            T::Hex => {
                let text = self.bump().text(self.source);
                Ok(Expr::Numeric { at, text: text[2..].to_string(), radix: 16 })
            }
            T::Integer => Ok(Expr::Numeric { at, text: self.bump().text(self.source).to_string(), radix: 10 }),
            T::Decimal => Ok(Expr::Decimal { at, text: self.bump().text(self.source).to_string() }),
            T::True => {
                self.bump();
                Ok(Expr::Bool { at, value: true })
            }
            T::False => {
                self.bump();
                Ok(Expr::Bool { at, value: false })
            }
            T::Null => {
                self.bump();
                Ok(Expr::Null { at })
            }
            T::Str => {
                let text = self.bump().text(self.source);
                Ok(Expr::Str { at, value: unescape(text) })
            }
            T::Regex => {
                let text = self.bump().text(self.source);
                let last = text.rfind('/').unwrap_or(text.len() - 1);
                Ok(Expr::Regex { at, pattern: text[1..last].to_string(), flags: text[last + 1..].to_string() })
            }
            T::LBrace => self.list_or_map(),
            T::Id | T::Dollar => {
                let name = self.bump().text(self.source).to_string();
                if self.peek() == T::Lp {
                    let args = self.arguments()?;
                    return Ok(Expr::CallLocal { at, name, args });
                }
                if name == "$" {
                    return Err(self.error());
                }
                Ok(Expr::Symbol { at, name })
            }
            T::New => {
                self.bump();
                let ty = self.type_name().ok_or_else(|| self.error())?;
                let args = self.arguments()?;
                Ok(Expr::NewObj { at, ty: ty.name, args })
            }
            _ => Err(self.error()),
        }
    }

    /// listinitializer | mapinitializer
    fn list_or_map(&mut self) -> R<Expr> {
        let at = self.at();
        self.expect(T::LBrace)?;
        if self.peek() == T::Colon && self.peek_at(1) == T::RBrace {
            self.bump();
            self.bump();
            return Ok(Expr::MapInit { at, keys: vec![], values: vec![] });
        }
        if self.eat(T::RBrace) {
            return Ok(Expr::ListInit { at, values: vec![] });
        }
        let first = self.expression()?;
        if self.eat(T::Colon) {
            let mut keys = vec![first];
            let mut values = vec![self.expression()?];
            while self.eat(T::Comma) {
                keys.push(self.expression()?);
                self.expect(T::Colon)?;
                values.push(self.expression()?);
            }
            self.expect(T::RBrace)?;
            return Ok(Expr::MapInit { at, keys, values });
        }
        let mut values = vec![first];
        while self.eat(T::Comma) {
            values.push(self.expression()?);
        }
        self.expect(T::RBrace)?;
        Ok(Expr::ListInit { at, values })
    }

    /// arguments: LP ( argument ( COMMA argument )* )? RP
    fn arguments(&mut self) -> R<Vec<Expr>> {
        self.expect(T::Lp)?;
        let mut args = Vec::new();
        if self.peek() != T::Rp {
            loop {
                args.push(self.argument()?);
                if !self.eat(T::Comma) {
                    break;
                }
            }
        }
        self.expect(T::Rp)?;
        Ok(args)
    }

    /// argument: expression | lambda | funcref
    fn argument(&mut self) -> R<Expr> {
        if let Some(l) = self.lambda()? {
            return Ok(l);
        }
        if let Some(f) = self.funcref() {
            return Ok(f);
        }
        self.expression()
    }

    /// lambda: ( lamtype | LP ( lamtype ( COMMA lamtype )* )? RP ) ARROW ( block | expression )
    fn lambda(&mut self) -> R<Option<Expr>> {
        let save = self.pos;
        let at = self.at();
        let mut params = Vec::new();
        let lamtype = |p: &mut Self| -> Option<(Option<TypeName>, String)> {
            let s = p.pos;
            if let Some(ty) = p.decltype() {
                if p.peek() == T::Id {
                    let name = p.bump().text(p.source).to_string();
                    return Some((Some(ty), name));
                }
            }
            p.pos = s;
            if p.peek() == T::Id {
                return Some((None, p.bump().text(p.source).to_string()));
            }
            None
        };
        if self.eat(T::Lp) {
            if self.peek() != T::Rp {
                loop {
                    let Some(param) = lamtype(self) else {
                        self.pos = save;
                        return Ok(None);
                    };
                    params.push(param);
                    if !self.eat(T::Comma) {
                        break;
                    }
                }
            }
            if !self.eat(T::Rp) {
                self.pos = save;
                return Ok(None);
            }
        } else {
            let Some(param) = lamtype(self) else {
                self.pos = save;
                return Ok(None);
            };
            params.push(param);
        }
        if !self.eat(T::Arrow) {
            self.pos = save;
            return Ok(None);
        }
        let body = if self.peek() == T::LBrack { LambdaBody::Block(self.block()?) } else { LambdaBody::Expr(Box::new(self.expression()?)) };
        Ok(Some(Expr::Lambda { at, params, body }))
    }

    /// funcref: decltype REF ID | decltype REF NEW | THIS REF ID
    fn funcref(&mut self) -> Option<Expr> {
        let save = self.pos;
        let at = self.at();
        let ty = if self.eat(T::This) {
            "this".to_string()
        } else {
            match self.decltype() {
                Some(t) => t.canonical(),
                None => {
                    self.pos = save;
                    return None;
                }
            }
        };
        if !self.eat(T::Ref) {
            self.pos = save;
            return None;
        }
        let method = match self.peek() {
            T::Id => self.bump().text(self.source).to_string(),
            T::New if ty != "this" => {
                self.bump();
                "new".to_string()
            }
            _ => {
                self.pos = save;
                return None;
            }
        };
        Some(Expr::FunctionRef { at, ty, method })
    }
}

/// The constant 1 of ++ and -- (Walker: new ENumeric(location, "1", 10))
fn one(at: usize) -> Expr {
    Expr::Numeric { at, text: "1".into(), radix: 10 }
}

/// Walker.visitString: the quotes stripped, each backslash dropping
/// before the character it escapes
fn unescape(text: &str) -> String {
    let inner = &text[1..text.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(n) = chars.next() {
                out.push(n);
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expr(s: &str) -> Expr {
        let src = parse(s).expect("parses");
        match src.statements.into_iter().next() {
            Some(Stmt::Expr { expr, .. }) => expr,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn precedence_follows_the_grammar() {
        match expr("1 + 2 * 3") {
            Expr::Binary { op: Op::Add, right, .. } => assert!(matches!(*right, Expr::Binary { op: Op::Mul, .. })),
            e => panic!("{e:?}"),
        }
        match expr("a < b == c") {
            Expr::Comp { op: Op::Eq, left, .. } => assert!(matches!(*left, Expr::Comp { op: Op::Lt, .. })),
            e => panic!("{e:?}"),
        }
        assert!(matches!(expr("a ? b : c"), Expr::Conditional { .. }));
        assert!(matches!(expr("x = y = 1"), Expr::Assign { .. }));
    }

    #[test]
    fn chains_keep_the_postfix_locations() {
        match expr("doc['n'].value") {
            Expr::Dot { at, prefix, name, .. } => {
                assert_eq!((at, name.as_str()), (8, "value"));
                assert!(matches!(*prefix, Expr::Brace { at: 3, .. }));
            }
            e => panic!("{e:?}"),
        }
        assert!(matches!(expr("Math.pow(2, 3)"), Expr::Call { at: 4, .. }));
    }

    #[test]
    fn declarations_casts_and_statements() {
        let src = parse("double s = dotProduct(params.q, 'v'); return s < 0 ? 1 / (1 + -1 * s) : s + 1").expect("parses");
        assert!(matches!(src.statements[0], Stmt::Decl { .. }));
        assert!(matches!(src.statements[1], Stmt::Return { at: 38, .. }));
        assert!(matches!(expr("(int) x"), Expr::Cast { .. }));
        assert!(matches!(expr("(String) x"), Expr::Cast { .. }));
        assert!(matches!(expr("(x) - 1"), Expr::Binary { op: Op::Sub, .. }));
        assert!(matches!(expr("(int) -1"), Expr::Cast { .. }));
        assert!(matches!(expr("[1, 2]"), Expr::ListInit { .. }));
        assert!(matches!(expr("[:]"), Expr::MapInit { .. }));
        assert!(matches!(expr("['a': 1]"), Expr::MapInit { .. }));
        assert!(matches!(expr("x.sort((a, b) -> a - b)"), Expr::Call { .. }));
        assert!(matches!(expr("x.map(Integer::parseInt)"), Expr::Call { .. }));
        parse("int f(int a) { return a + 1 } f(2)").expect("functions");
        parse("for (int i = 0; i < 3; ++i) { x += i } if (a) b; else { c }").expect("statements");
        parse("for (def v : list) { s += v } for (v in list) s").expect("each");
    }

    #[test]
    fn syntax_errors_name_the_offending_token() {
        let e = parse("1 +").unwrap_err();
        assert_eq!((e.offset, e.cause.reason.as_deref()), (3, Some("unexpected end of script.")));
        let e = parse("1 + )").unwrap_err();
        assert_eq!(e.cause.reason.as_deref(), Some("invalid sequence of tokens near [')']."));
    }
}
