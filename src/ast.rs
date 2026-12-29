/* 
    NEWBIE NOTE: 
    The syntax tree: what the parser produces.
    Later passes (containment, placement, marking) walk this tree.
*/
#[derive(Debug, Clone, Copy)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone)]
pub struct Program {
    pub items: Vec<Item>,
}

#[derive(Debug, Clone)]
pub enum Item {
    Use(UseDecl),
    Var(VarDecl),
    Struct(StructDecl),
    Fn(FnDecl),
}

#[derive(Debug, Clone)]
pub struct UseDecl {
    pub path: Vec<String>,
    pub kind: UseKind,
    pub pos: Pos,
}

#[derive(Debug, Clone)]
pub enum UseKind {
    Simple { alias: Option<String> },
    Group(Vec<UseItem>),
}

#[derive(Debug, Clone)]
pub struct UseItem {
    pub name: String,
    pub alias: Option<String>,
    pub pos: Pos,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarKind {
    Var,
    Const,
}

#[derive(Debug, Clone)]
pub struct VarDecl {
    pub kind: VarKind,
    pub comptime: bool,
    pub name: String,
    pub ty: Option<Type>,
    pub value: Expr,
    pub pos: Pos,
}

#[derive(Debug, Clone)]
pub struct StructDecl {
    pub name: String,
    pub fields: Vec<Field>,
    pub pos: Pos,
}

#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub ty: Type,
    pub pos: Pos,
}

#[derive(Debug, Clone)]
pub struct FnDecl {
    pub is_pub: bool,
    pub name: String,
    pub params: Vec<Param>,
    pub ret: Option<Type>,
    pub from_clause: Option<Vec<String>>,
    pub invalidates_clause: Option<Vec<String>>,
    pub body: Block,
    pub pos: Pos,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub ty: Type,
    pub mutates: bool, // written with !
    pub pos: Pos,
}

// [~ or &] Name [< args >]
#[derive(Debug, Clone)]
pub struct Type {
    pub name: String,
    pub args: Vec<Type>,
    pub is_ref: bool, // written with &
    pub shared: bool, // written with ~
    pub pos: Pos,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub pos: Pos,
}

#[derive(Debug, Clone)]
pub enum Pattern {
    Wildcard,
    Ident(String),
    Variant(String, Option<String>),
    Lit(Expr),
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pat: Pattern,
    pub body: Block,
    pub pos: Pos,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Var(VarDecl),
    Return { value: Option<Expr>, pos: Pos },
    If {
        cond: Expr,
        then_block: Block,
        else_block: Option<Block>,
        pos: Pos,
    },
    While {
        cond: Expr,
        body: Block,
        pos: Pos,
    },
    Match {
        scrutinee: Expr,
        arms: Vec<MatchArm>,
        pos: Pos,
    },
    Break { pos: Pos },
    Continue { pos: Pos },
    Expr(Expr),
    Tail(Expr),
    Block(Block),
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub pos: Pos,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Name(String),
    Number(String),
    Float(String),
    Bool(bool),
    Char(char),
    Str(String),
    Member(Box<Expr>, String),   // a.b
    Call(Box<Expr>, Vec<Expr>),  // f(args)
    Index(Box<Expr>, Box<Expr>), // a[i]
    Ref(Box<Expr>),              // &a
    Unary(UnaryOp, Box<Expr>),   // -a, !a
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Assign(Box<Expr>, Box<Expr>), // a = b
}

// NEWBIE NOTE: we print the tree, one node per line

fn out(depth: usize, text: String) {
    println!("{}{}", "  ".repeat(depth), text);
}

pub fn dump(p: &Program) {
    out(0, "Program".to_string());
    for item in &p.items {
        match item {
            Item::Use(u) => dump_use(u, 1),
            Item::Var(v) => dump_var(v, 1),
            Item::Struct(s) => dump_struct(s, 1),
            Item::Fn(f) => dump_fn(f, 1),
        }
    }
}

fn dump_use(u: &UseDecl, d: usize) {
    let prefix = u.path.join(".");
    match &u.kind {
        UseKind::Simple { alias: Some(a) } => out(d, format!("Use  {} as {}", prefix, a)),
        UseKind::Simple { alias: None } => out(d, format!("Use  {}", prefix)),
        UseKind::Group(items) => {
            out(d, format!("Use  {}.{{...}}", prefix));
            for item in items {
                match &item.alias {
                    Some(a) => out(d + 1, format!("{} as {}", item.name, a)),
                    None => out(d + 1, item.name.clone()),
                }
            }
        }
    }
}

fn dump_var(v: &VarDecl, d: usize) {
    let kw = match v.kind {
        VarKind::Var => "Var",
        VarKind::Const => "Const",
    };
    let ct = if v.comptime { "comptime " } else { "" };
    out(d, format!("{}{}  {}", ct, kw, v.name));
    if let Some(t) = &v.ty {
        dump_type(t, d + 1);
    }
    dump_expr(&v.value, d + 1);
}

fn dump_type(t: &Type, d: usize) {
    let prefix = if t.shared { "~" } else if t.is_ref { "&" } else { "" };
    out(d, format!("Type  {}{}", prefix, t.name));
    for a in &t.args {
        dump_type(a, d + 1);
    }
}

fn dump_struct(s: &StructDecl, d: usize) {
    out(d, format!("Struct  {}", s.name));
    for f in &s.fields {
        out(d + 1, format!("Field  {}", f.name));
        dump_type(&f.ty, d + 2);
    }
}

fn dump_fn(f: &FnDecl, d: usize) {
    let vis = if f.is_pub { "PubFn" } else { "Fn" };
    out(d, format!("{}  {}", vis, f.name));
    out(d + 1, "ParamList".to_string());
    for p in &f.params {
        let flag = if p.mutates { "  (!)" } else { "" };
        out(d + 2, format!("Param  {}{}", p.name, flag));
        dump_type(&p.ty, d + 3);
    }
    match &f.ret {
        Some(t) => dump_type(t, d + 1),
        None => out(d + 1, "None".to_string()),
    }
    dump_block(&f.body, d + 1);
}

fn dump_block(b: &Block, d: usize) {
    out(d, "Block".to_string());
    for s in &b.stmts {
        dump_stmt(s, d + 1);
    }
}

fn dump_stmt(s: &Stmt, d: usize) {
    match s {
        Stmt::Var(v) => dump_var(v, d),
        Stmt::Return { value, .. } => {
            out(d, "Return".to_string());
            if let Some(v) = value {
                dump_expr(v, d + 1);
            }
        }
        Stmt::If { cond, then_block, else_block, .. } => {
            out(d, "If".to_string());
            dump_expr(cond, d + 1);
            dump_block(then_block, d + 1);
            if let Some(eb) = else_block {
                out(d, "Else".to_string());
                dump_block(eb, d + 1);
            }
        }
        Stmt::While { cond, body, .. } => {
            out(d, "While".to_string());
            dump_expr(cond, d + 1);
            dump_block(body, d + 1);
        }
        Stmt::Match { scrutinee, arms, .. } => {
            out(d, "Match".to_string());
            dump_expr(scrutinee, d + 1);
            for arm in arms {
                out(d + 1, "Arm".to_string());
                dump_block(&arm.body, d + 2);
            }
        }
        Stmt::Break { .. } => out(d, "Break".to_string()),
        Stmt::Continue { .. } => out(d, "Continue".to_string()),
        Stmt::Expr(e) => {
            out(d, "ExprStmt".to_string());
            dump_expr(e, d + 1);
        }
        Stmt::Tail(e) => {
            out(d, "TailExpr".to_string());
            dump_expr(e, d + 1);
        }
        Stmt::Block(b) => dump_block(b, d),
    }
}

fn dump_expr(e: &Expr, d: usize) {
    match &e.kind {
        ExprKind::Name(n) => out(d, format!("Name  {}", n)),
        ExprKind::Number(n) => out(d, format!("Number  {}", n)),
        ExprKind::Float(n) => out(d, format!("Float  {}", n)),
        ExprKind::Bool(b) => out(d, format!("Bool  {}", b)),
        ExprKind::Char(c) => out(d, format!("Char  {:?}", c)),
        ExprKind::Str(s) => out(d, format!("String  {}", s)),
        ExprKind::Member(obj, name) => {
            out(d, format!("Member  {}", name));
            dump_expr(obj, d + 1);
        }
        ExprKind::Call(callee, args) => {
            out(d, "Call".to_string());
            dump_expr(callee, d + 1);
            for a in args {
                dump_expr(a, d + 1);
            }
        }
        ExprKind::Index(obj, idx) => {
            out(d, "Index".to_string());
            dump_expr(obj, d + 1);
            dump_expr(idx, d + 1);
        }
        ExprKind::Ref(operand) => {
            out(d, "Ref".to_string());
            dump_expr(operand, d + 1);
        }
        ExprKind::Unary(op, operand) => {
            out(d, format!("Unary  {:?}", op));
            dump_expr(operand, d + 1);
        }
        ExprKind::Binary(op, l, r) => {
            out(d, format!("Binary  {:?}", op));
            dump_expr(l, d + 1);
            dump_expr(r, d + 1);
        }
        ExprKind::Assign(target, value) => {
            out(d, "Assign".to_string());
            dump_expr(target, d + 1);
            dump_expr(value, d + 1);
        }
    }
}
