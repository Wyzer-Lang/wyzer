// NEWBIE NOTE: The parser reads tokens left to right. Each grammar rule is one function
// that reads the tokens for that rule and returns a piece of the tree.

use crate::ast::*;
use crate::lexer::{Tok, Token};

pub struct ParseError {
    pub msg: String,
    pub line: usize,
    pub col: usize,
}

type R<T> = Result<T, ParseError>;

pub fn parse(tokens: &[Token]) -> R<Program> {
    let mut p = Parser { toks: tokens, pos: 0 };
    p.program()
}

struct Parser<'a> {
    toks: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn cur(&self) -> &Token {
        &self.toks[self.pos]
    }

    fn at(&self, k: Tok) -> bool {
        self.cur().kind == k
    }

    fn peek_kind(&self, off: usize) -> Tok {
        self.toks.get(self.pos + off).map(|t| t.kind).unwrap_or(Tok::End)
    }

    fn at_use_kw(&self) -> bool {
        self.at(Tok::Ident) && self.cur().text == "use"
    }

    fn at_var_start(&self) -> bool {
        self.at(Tok::KwVar)
            || self.at(Tok::KwConst)
            || self.at(Tok::KwComptime)
    }

    fn here(&self) -> Pos {
        Pos { line: self.cur().line, col: self.cur().col }
    }

    fn next(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if t.kind != Tok::End {
            self.pos += 1;
        }
        t
    }

    fn accept(&mut self, k: Tok) -> bool {
        if self.at(k) {
            self.next();
            true
        } else {
            false
        }
    }

    fn fail<T>(&self, msg: &str) -> R<T> {
        let t = self.cur();
        let found = if t.kind == Tok::End {
            "end of file".to_string()
        } else {
            format!("'{}'", t.text)
        };
        Err(ParseError { msg: format!("{}, found {}", msg, found), line: t.line, col: t.col })
    }

    fn expect(&mut self, k: Tok, what: &str) -> R<Token> {
        if !self.at(k) {
            return self.fail(&format!("expected {}", what));
        }
        Ok(self.next())
    }

    fn program(&mut self) -> R<Program> {
        let mut items = Vec::new();
        while !self.at(Tok::End) {
            if self.at_use_kw() {
                items.push(Item::Use(self.use_decl()?));
            } else if self.at_var_start() {
                items.push(Item::Var(self.var_decl()?));
            } else if self.at(Tok::KwStruct) {
                items.push(Item::Struct(self.struct_decl()?));
            } else if self.accept(Tok::KwPub) {
                items.push(Item::Fn(self.fn_decl_with_vis(true)?));
            } else if self.at(Tok::KwFn) {
                items.push(Item::Fn(self.fn_decl_with_vis(false)?));
            } else {
                return self.fail("expected 'use', 'var', 'const', 'struct', 'pub', or 'fn'");
            }
        }
        Ok(Program { items })
    }

    // use a.b.c;
    // use a.b.c as d;
    // use a.b.{c, d as e};
    fn use_decl(&mut self) -> R<UseDecl> {
        let pos = self.here();
        self.next(); // 'use'
        let mut path = Vec::new();
        path.push(self.expect(Tok::Ident, "a module path")?.text);
        while self.accept(Tok::Dot) {
            if self.accept(Tok::LBrace) {
                let mut items = Vec::new();
                while !self.at(Tok::RBrace) {
                    if self.at(Tok::End) {
                        return self.fail("expected '}'");
                    }
                    let ipos = self.here();
                    let name = self.expect(Tok::Ident, "an import name")?.text;
                    let alias = if self.accept(Tok::KwAs) {
                        Some(self.expect(Tok::Ident, "an alias name")?.text)
                    } else {
                        None
                    };
                    items.push(UseItem { name, alias, pos: ipos });
                    if !self.accept(Tok::Comma) {
                        break;
                    }
                }
                self.expect(Tok::RBrace, "'}'")?;
                self.expect(Tok::Semi, "';'")?;
                return Ok(UseDecl { path, kind: UseKind::Group(items), pos });
            }
            path.push(self.expect(Tok::Ident, "a path segment")?.text);
        }
        let alias = if self.accept(Tok::KwAs) {
            Some(self.expect(Tok::Ident, "an alias name")?.text)
        } else {
            None
        };
        self.expect(Tok::Semi, "';'")?;
        Ok(UseDecl { path, kind: UseKind::Simple { alias }, pos })
    }

    // [comptime] (var | const) name [: Type] = expr;
    fn var_decl(&mut self) -> R<VarDecl> {
        let pos = self.here();
        let comptime = self.accept(Tok::KwComptime);
        let kind = if self.accept(Tok::KwVar) {
            VarKind::Var
        } else if self.accept(Tok::KwConst) {
            VarKind::Const
        } else {
            return self.fail("expected 'var' or 'const'");
        };
        let name = self.expect(Tok::Ident, "a variable name")?.text;
        let ty = if self.accept(Tok::Colon) { Some(self.ty()?) } else { None };
        self.expect(Tok::Eq, "'='")?;
        let value = self.expr()?;
        self.expect(Tok::Semi, "';'")?;
        Ok(VarDecl { kind, comptime, name, ty, value, pos })
    }

    // struct Name { field: Type; ... }
    fn struct_decl(&mut self) -> R<StructDecl> {
        let pos = self.here();
        self.next(); // 'struct'
        let name = self.expect(Tok::Ident, "a struct name")?.text;
        self.expect(Tok::LBrace, "'{'")?;
        let mut fields = Vec::new();
        while !self.at(Tok::RBrace) {
            let fpos = self.here();
            let fname = self.expect(Tok::Ident, "a field name")?.text;
            self.expect(Tok::Colon, "':'")?;
            let ty = self.ty()?;
            self.expect(Tok::Semi, "';'")?;
            fields.push(Field { name: fname, ty, pos: fpos });
        }
        self.expect(Tok::RBrace, "'}'")?;
        Ok(StructDecl { name, fields, pos })
    }

    // [pub] fn name(param: Type, param: Type!) -> Type [from a, b] { ... }
    fn fn_decl_with_vis(&mut self, is_pub: bool) -> R<FnDecl> {
        let pos = self.here();
        self.expect(Tok::KwFn, "'fn'")?;
        let name = self.expect(Tok::Ident, "a function name")?.text;
        self.expect(Tok::LParen, "'('")?;
        let mut params = Vec::new();
        while !self.at(Tok::RParen) {
            let ppos = self.here();
            let pname = self.expect(Tok::Ident, "a parameter name")?.text;
            self.expect(Tok::Colon, "':'")?;
            let ty = self.ty()?;
            let mutates = self.accept(Tok::Bang);
            params.push(Param { name: pname, ty, mutates, pos: ppos });
            if !self.accept(Tok::Comma) {
                break;
            }
        }
        self.expect(Tok::RParen, "')'")?;
        let ret = if self.accept(Tok::Arrow) { Some(self.ty()?) } else { None };
        let from_clause = if self.at(Tok::Ident) && self.cur().text == "from" {
            self.next();
            let mut names = Vec::new();
            loop {
                names.push(self.expect(Tok::Ident, "a parameter name after 'from'")?.text);
                if !self.accept(Tok::Comma) {
                    break;
                }
            }
            Some(names)
        } else {
            None
        };
        let invalidates_clause = if self.at(Tok::Ident) && self.cur().text == "invalidates" {
            self.next();
            if self.at(Tok::Ident) && self.cur().text == "none" {
                self.next();
                Some(Vec::new())
            } else {
                let mut names = Vec::new();
                loop {
                    names.push(self.expect(Tok::Ident, "a parameter name after 'invalidates'")?.text);
                    if !self.accept(Tok::Comma) {
                        break;
                    }
                }
                Some(names)
            }
        } else {
            None
        };
        let body = self.block()?;
        Ok(FnDecl { is_pub, name, params, ret, from_clause, invalidates_clause, body, pos })
    }

    // [~ or &] Name [< Type, Type >]
    fn ty(&mut self) -> R<Type> {
        let pos = self.here();
        let shared = self.accept(Tok::Tilde);
        let is_ref = if shared { false } else { self.accept(Tok::Amp) };
        let name = self.expect(Tok::Ident, "a type name")?.text;
        let mut args = Vec::new();
        if self.accept(Tok::Lt) {
            loop {
                args.push(self.ty()?);
                if !self.accept(Tok::Comma) {
                    break;
                }
            }
            self.expect(Tok::Gt, "'>'")?;
        }
        Ok(Type { name, args, is_ref, shared, pos })
    }

    fn block(&mut self) -> R<Block> {
        let pos = self.here();
        self.expect(Tok::LBrace, "'{'")?;
        let mut stmts = Vec::new();
        while !self.at(Tok::RBrace) {
            if self.at(Tok::End) {
                return self.fail("expected '}'");
            }
            stmts.push(self.statement()?);
        }
        self.expect(Tok::RBrace, "'}'")?;
        Ok(Block { stmts, pos })
    }

    fn statement(&mut self) -> R<Stmt> {
        let pos = self.here();
        if self.at_var_start() {
            return Ok(Stmt::Var(self.var_decl()?));
        }
        if self.at(Tok::KwReturn) {
            self.next();
            let value = if self.at(Tok::Semi) || self.at(Tok::RBrace) {
                None
            } else {
                Some(self.expr()?)
            };
            if !self.at(Tok::RBrace) {
                self.expect(Tok::Semi, "';'")?;
            }
            return Ok(Stmt::Return { value, pos });
        }
        if self.at(Tok::KwIf) {
            return self.if_stmt();
        }
        if self.at(Tok::KwWhile) {
            return self.while_stmt();
        }
        if self.at(Tok::KwMatch) {
            return self.match_stmt();
        }
        if self.at(Tok::KwBreak) {
            self.next();
            if !self.at(Tok::RBrace) {
                self.expect(Tok::Semi, "';'")?;
            }
            return Ok(Stmt::Break { pos });
        }
        if self.at(Tok::KwContinue) {
            self.next();
            if !self.at(Tok::RBrace) {
                self.expect(Tok::Semi, "';'")?;
            }
            return Ok(Stmt::Continue { pos });
        }
        if self.at(Tok::LBrace) {
            return Ok(Stmt::Block(self.block()?));
        }
        let e = self.expr()?;
        if self.at(Tok::RBrace) {
            Ok(Stmt::Tail(e))
        } else {
            self.expect(Tok::Semi, "';'")?;
            Ok(Stmt::Expr(e))
        }
    }

    fn if_stmt(&mut self) -> R<Stmt> {
        let pos = self.here();
        self.next(); // 'if'
        let cond = self.expr()?;
        let then_block = self.block()?;
        let else_block = if self.accept(Tok::KwElse) {
            if self.at(Tok::KwIf) {
                let epos = self.here();
                let nested = self.if_stmt()?;
                Some(Block { stmts: vec![nested], pos: epos })
            } else {
                Some(self.block()?)
            }
        } else {
            None
        };
        Ok(Stmt::If { cond, then_block, else_block, pos })
    }

    fn while_stmt(&mut self) -> R<Stmt> {
        let pos = self.here();
        self.next(); // 'while'
        let cond = self.expr()?;
        let body = self.block()?;
        Ok(Stmt::While { cond, body, pos })
    }

    fn match_stmt(&mut self) -> R<Stmt> {
        let pos = self.here();
        self.next(); // 'match'
        let scrutinee = self.expr()?;
        self.expect(Tok::LBrace, "'{'")?;
        let mut arms = Vec::new();
        while !self.at(Tok::RBrace) {
            if self.at(Tok::End) {
                return self.fail("expected '}'");
            }
            let apos = self.here();
            let pat = self.pattern()?;
            self.expect(Tok::FatArrow, "'=>'")?;
            let body = if self.at(Tok::LBrace) {
                let b = self.block()?;
                self.accept(Tok::Comma);
                b
            } else {
                let bpos = self.here();
                let e = self.expr()?;
                if !self.at(Tok::RBrace) {
                    self.accept(Tok::Comma);
                }
                Block { stmts: vec![Stmt::Tail(e)], pos: bpos }
            };
            arms.push(MatchArm { pat, body, pos: apos });
        }
        self.expect(Tok::RBrace, "'}'")?;
        Ok(Stmt::Match { scrutinee, arms, pos })
    }

    fn pattern(&mut self) -> R<Pattern> {
        if self.at(Tok::Ident) {
            let name = self.next().text;
            if name == "_" {
                return Ok(Pattern::Wildcard);
            }
            if self.accept(Tok::LParen) {
                let bind = self.expect(Tok::Ident, "a binding name")?.text;
                self.expect(Tok::RParen, "')'")?;
                return Ok(Pattern::Variant(name, Some(bind)));
            }
            if name == "None" {
                return Ok(Pattern::Variant(name, None));
            }
            return Ok(Pattern::Ident(name));
        }
        if self.at(Tok::Number)
            || self.at(Tok::Float)
            || self.at(Tok::Str)
            || self.at(Tok::Char)
            || self.at(Tok::KwTrue)
            || self.at(Tok::KwFalse)
            || self.at(Tok::Minus)
        {
            let e = self.unary()?;
            return Ok(Pattern::Lit(e));
        }
        self.fail("expected a match pattern")
    }

    fn expr(&mut self) -> R<Expr> {
        self.assignment()
    }

    // target = value
    fn assignment(&mut self) -> R<Expr> {
        let left = self.or_expr()?;
        if self.at(Tok::Eq) {
            let pos = self.here();
            self.next();
            let right = self.assignment()?;
            return Ok(Expr { kind: ExprKind::Assign(Box::new(left), Box::new(right)), pos });
        }
        Ok(left)
    }

    fn or_expr(&mut self) -> R<Expr> {
        let mut left = self.and_expr()?;
        while self.at(Tok::PipePipe) {
            let pos = self.here();
            self.next();
            let right = self.and_expr()?;
            left = Expr { kind: ExprKind::Binary(BinOp::Or, Box::new(left), Box::new(right)), pos };
        }
        Ok(left)
    }

    fn and_expr(&mut self) -> R<Expr> {
        let mut left = self.equality()?;
        while self.at(Tok::AmpAmp) {
            let pos = self.here();
            self.next();
            let right = self.equality()?;
            left = Expr { kind: ExprKind::Binary(BinOp::And, Box::new(left), Box::new(right)), pos };
        }
        Ok(left)
    }

    fn equality(&mut self) -> R<Expr> {
        let mut left = self.comparison()?;
        loop {
            let op = if self.at(Tok::EqEq) {
                BinOp::Eq
            } else if self.at(Tok::BangEq) {
                BinOp::Ne
            } else {
                break;
            };
            let pos = self.here();
            self.next();
            let right = self.comparison()?;
            left = Expr { kind: ExprKind::Binary(op, Box::new(left), Box::new(right)), pos };
        }
        Ok(left)
    }

    fn comparison(&mut self) -> R<Expr> {
        let mut left = self.term()?;
        loop {
            let op = if self.at(Tok::Lt) {
                BinOp::Lt
            } else if self.at(Tok::LtEq) {
                BinOp::Le
            } else if self.at(Tok::Gt) {
                BinOp::Gt
            } else if self.at(Tok::GtEq) {
                BinOp::Ge
            } else {
                break;
            };
            let pos = self.here();
            self.next();
            let right = self.term()?;
            left = Expr { kind: ExprKind::Binary(op, Box::new(left), Box::new(right)), pos };
        }
        Ok(left)
    }

    fn term(&mut self) -> R<Expr> {
        let mut left = self.factor()?;
        loop {
            let op = if self.at(Tok::Plus) {
                BinOp::Add
            } else if self.at(Tok::Minus) {
                BinOp::Sub
            } else {
                break;
            };
            let pos = self.here();
            self.next();
            let right = self.factor()?;
            left = Expr { kind: ExprKind::Binary(op, Box::new(left), Box::new(right)), pos };
        }
        Ok(left)
    }

    fn factor(&mut self) -> R<Expr> {
        let mut left = self.unary()?;
        loop {
            let op = if self.at(Tok::Star) {
                BinOp::Mul
            } else if self.at(Tok::Slash) {
                BinOp::Div
            } else if self.at(Tok::Percent) {
                BinOp::Mod
            } else {
                break;
            };
            let pos = self.here();
            self.next();
            let right = self.unary()?;
            left = Expr { kind: ExprKind::Binary(op, Box::new(left), Box::new(right)), pos };
        }
        Ok(left)
    }

    // &expr | -expr | !expr
    fn unary(&mut self) -> R<Expr> {
        if self.at(Tok::Amp) {
            let pos = self.here();
            self.next();
            let operand = self.unary()?;
            return Ok(Expr { kind: ExprKind::Ref(Box::new(operand)), pos });
        }
        if self.at(Tok::Minus) {
            let pos = self.here();
            self.next();
            let operand = self.unary()?;
            return Ok(Expr { kind: ExprKind::Unary(UnaryOp::Neg, Box::new(operand)), pos });
        }
        if self.at(Tok::Bang) {
            let pos = self.here();
            self.next();
            let operand = self.unary()?;
            return Ok(Expr { kind: ExprKind::Unary(UnaryOp::Not, Box::new(operand)), pos });
        }
        self.postfix()
    }

    // a.b   a(args)   a[i]   chained any number of times
    fn postfix(&mut self) -> R<Expr> {
        let mut e = self.primary()?;
        loop {
            if self.at(Tok::Dot) {
                let pos = self.here();
                self.next();
                let name = self.expect(Tok::Ident, "a field name after '.'")?.text;
                e = Expr { kind: ExprKind::Member(Box::new(e), name), pos };
            } else if self.at(Tok::LParen) {
                let pos = self.here();
                self.next();
                let mut args = Vec::new();
                while !self.at(Tok::RParen) {
                    args.push(self.expr()?);
                    if !self.accept(Tok::Comma) {
                        break;
                    }
                }
                self.expect(Tok::RParen, "')'")?;
                e = Expr { kind: ExprKind::Call(Box::new(e), args), pos };
            } else if self.at(Tok::LBracket) {
                let pos = self.here();
                self.next();
                let idx = self.expr()?;
                self.expect(Tok::RBracket, "']'")?;
                e = Expr { kind: ExprKind::Index(Box::new(e), Box::new(idx)), pos };
            } else {
                return Ok(e);
            }
        }
    }

    fn primary(&mut self) -> R<Expr> {
        let pos = self.here();
        if self.at(Tok::Ident) {
            return Ok(Expr { kind: ExprKind::Name(self.next().text), pos });
        }
        if self.at(Tok::Number) {
            return Ok(Expr { kind: ExprKind::Number(self.next().text), pos });
        }
        if self.at(Tok::Float) {
            return Ok(Expr { kind: ExprKind::Float(self.next().text), pos });
        }
        if self.at(Tok::KwTrue) {
            self.next();
            return Ok(Expr { kind: ExprKind::Bool(true), pos });
        }
        if self.at(Tok::KwFalse) {
            self.next();
            return Ok(Expr { kind: ExprKind::Bool(false), pos });
        }
        if self.at(Tok::Char) {
            let ch = self.next().text.chars().next().unwrap_or('\0');
            return Ok(Expr { kind: ExprKind::Char(ch), pos });
        }
        if self.at(Tok::Str) {
            return Ok(Expr { kind: ExprKind::Str(self.next().text), pos });
        }
        if self.accept(Tok::LParen) {
            let e = self.expr()?;
            self.expect(Tok::RParen, "')'")?;
            return Ok(e);
        }
        self.fail("expected an expression")
    }
}
