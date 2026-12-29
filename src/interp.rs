use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Write};
use std::rc::Rc;

use crate::ast::*;

pub struct RuntimeError {
    pub line: usize,
    pub col: usize,
    pub msg: String,
}

fn rerr(pos: Pos, msg: impl Into<String>) -> RuntimeError {
    RuntimeError { line: pos.line, col: pos.col, msg: msg.into() }
}

type R<T> = Result<T, RuntimeError>;

#[derive(Clone)]
pub enum Val {
    Unit,
    Int(i128),
    Float(f64),
    Bool(bool),
    Char(char),
    Str(String),
    Option(Option<Box<Val>>),
    List(Rc<RefCell<Vec<Val>>>),
    Struct {
        name: String,
        fields: Rc<RefCell<BTreeMap<String, Val>>>,
    },
    Module(String),
    Builtin(String),
}

impl fmt::Display for Val {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Val::Unit => write!(f, "()"),
            Val::Int(n) => write!(f, "{}", n),
            Val::Float(n) => write!(f, "{}", n),
            Val::Bool(b) => write!(f, "{}", b),
            Val::Char(c) => write!(f, "{}", c),
            Val::Str(s) => write!(f, "{}", s),
            Val::Option(Some(v)) => write!(f, "Some({})", v),
            Val::Option(None) => write!(f, "None"),
            Val::List(items) => {
                let items = items.borrow();
                write!(f, "[")?;
                for (i, v) in items.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", v)?;
                }
                write!(f, "]")
            }
            Val::Struct { name, fields } => {
                let fields = fields.borrow();
                write!(f, "{} {{ ", name)?;
                for (i, (k, v)) in fields.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}: {}", k, v)?;
                }
                write!(f, " }}")
            }
            Val::Module(m) => write!(f, "<module {}>", m),
            Val::Builtin(b) => write!(f, "<builtin {}>", b),
        }
    }
}

enum Flow {
    None,
    Return(Val),
    Break,
    Continue,
}

struct Interp<'a> {
    structs: BTreeMap<String, &'a StructDecl>,
    fns: BTreeMap<String, &'a FnDecl>,
    globals: BTreeMap<String, Val>,
}

pub fn run(program: &Program) -> R<()> {
    let mut structs = BTreeMap::new();
    let mut fns = BTreeMap::new();
    let mut globals = BTreeMap::new();

    globals.insert("None".to_string(), Val::Option(None));
    globals.insert("std".to_string(), Val::Module("std".to_string()));

    for item in &program.items {
        match item {
            Item::Struct(s) => {
                structs.insert(s.name.clone(), s);
            }
            Item::Fn(f) => {
                fns.insert(f.name.clone(), f);
            }
            Item::Use(u) => {
                register_use(u, &mut globals);
            }
            Item::Var(_) => {}
        }
    }

    let mut interp = Interp { structs, fns, globals };

    let mut init_env = interp.globals.clone();
    for item in &program.items {
        if let Item::Var(v) = item {
            let val = interp.eval_expr(&v.value, &mut init_env)?;
            interp.globals.insert(v.name.clone(), val.clone());
            init_env.insert(v.name.clone(), val);
        }
    }

    let main_fn = interp
        .fns
        .get("main")
        .copied()
        .ok_or_else(|| RuntimeError { line: 1, col: 1, msg: "no 'main' function found".to_string() })?;

    let mut env = interp.globals.clone();
    interp.exec_block(&main_fn.body, &mut env)?;
    Ok(())
}

fn register_use(u: &UseDecl, globals: &mut BTreeMap<String, Val>) {
    let full = u.path.join(".");
    if let Some(root) = u.path.first() {
        globals
            .entry(root.clone())
            .or_insert_with(|| Val::Module(root.clone()));
    }
    match &u.kind {
        UseKind::Simple { alias } => {
            let bind_name = alias
                .as_ref()
                .or_else(|| u.path.last())
                .cloned()
                .unwrap_or_default();
            if is_known_builtin(&full) {
                globals.insert(bind_name, Val::Builtin(full));
            } else {
                globals.insert(bind_name, Val::Module(full));
            }
        }
        UseKind::Group(items) => {
            for item in items {
                let target = format!("{}.{}", full, item.name);
                let bind_name = item.alias.as_ref().unwrap_or(&item.name).clone();
                if is_known_builtin(&target) {
                    globals.insert(bind_name, Val::Builtin(target));
                } else {
                    globals.insert(bind_name, Val::Module(target));
                }
            }
        }
    }
}

fn is_known_builtin(path: &str) -> bool {
    matches!(
        path,
        "std.io.println"
            | "std.io.print"
            | "std.io.eprintln"
            | "std.io.eprint"
            | "std.io.readln"
            | "std.io.input"
    )
}

impl<'a> Interp<'a> {
    fn exec_block(&mut self, b: &Block, env: &mut BTreeMap<String, Val>) -> R<(Flow, Val)> {
        let mut last = Val::Unit;
        for s in &b.stmts {
            match self.exec_stmt(s, env)? {
                (Flow::Return(v), _) => return Ok((Flow::Return(v), Val::Unit)),
                (Flow::Break, _) => return Ok((Flow::Break, Val::Unit)),
                (Flow::Continue, _) => return Ok((Flow::Continue, Val::Unit)),
                (Flow::None, v) => last = v,
            }
        }
        Ok((Flow::None, last))
    }

    fn exec_stmt(&mut self, s: &Stmt, env: &mut BTreeMap<String, Val>) -> R<(Flow, Val)> {
        match s {
            Stmt::Var(v) => {
                let val = self.eval_expr(&v.value, env)?;
                env.insert(v.name.clone(), val);
                Ok((Flow::None, Val::Unit))
            }
            Stmt::Return { value, .. } => {
                let v = match value {
                    Some(e) => self.eval_expr(e, env)?,
                    None => Val::Unit,
                };
                Ok((Flow::Return(v), Val::Unit))
            }
            Stmt::Expr(e) => {
                self.eval_expr(e, env)?;
                Ok((Flow::None, Val::Unit))
            }
            Stmt::Tail(e) => {
                let v = self.eval_expr(e, env)?;
                Ok((Flow::None, v))
            }
            Stmt::Break { .. } => Ok((Flow::Break, Val::Unit)),
            Stmt::Continue { .. } => Ok((Flow::Continue, Val::Unit)),
            Stmt::If { cond, then_block, else_block, pos } => {
                let cv = self.eval_expr(cond, env)?;
                let Val::Bool(b) = cv else {
                    return Err(rerr(*pos, "if condition must be a bool"));
                };
                if b {
                    let mut inner = env.clone();
                    let (flow, val) = self.exec_block(then_block, &mut inner)?;
                    for (k, v) in inner {
                        if env.contains_key(&k) {
                            env.insert(k, v);
                        }
                    }
                    Ok((flow, val))
                } else if let Some(eb) = else_block {
                    let mut inner = env.clone();
                    let (flow, val) = self.exec_block(eb, &mut inner)?;
                    for (k, v) in inner {
                        if env.contains_key(&k) {
                            env.insert(k, v);
                        }
                    }
                    Ok((flow, val))
                } else {
                    Ok((Flow::None, Val::Unit))
                }
            }
            Stmt::While { cond, body, pos } => {
                loop {
                    let cv = self.eval_expr(cond, env)?;
                    let Val::Bool(b) = cv else {
                        return Err(rerr(*pos, "while condition must be a bool"));
                    };
                    if !b {
                        break;
                    }
                    let mut inner = env.clone();
                    let (flow, _) = self.exec_block(body, &mut inner)?;
                    for (k, v) in inner {
                        if env.contains_key(&k) {
                            env.insert(k, v);
                        }
                    }
                    match flow {
                        Flow::Return(v) => return Ok((Flow::Return(v), Val::Unit)),
                        Flow::Break => break,
                        Flow::Continue | Flow::None => {}
                    }
                }
                Ok((Flow::None, Val::Unit))
            }
            Stmt::Match { scrutinee, arms, .. } => {
                let sv = self.eval_expr(scrutinee, env)?;
                for arm in arms {
                    let mut inner = env.clone();
                    if self.match_pattern(&arm.pat, &sv, &mut inner)? {
                        let (flow, val) = self.exec_block(&arm.body, &mut inner)?;
                        for (k, v) in inner {
                            if env.contains_key(&k) {
                                env.insert(k, v);
                            }
                        }
                        return Ok((flow, val));
                    }
                }
                Ok((Flow::None, Val::Unit))
            }
            Stmt::Block(b) => {
                let mut inner = env.clone();
                let (flow, val) = self.exec_block(b, &mut inner)?;
                for (k, v) in inner {
                    if env.contains_key(&k) {
                        env.insert(k, v);
                    }
                }
                Ok((flow, val))
            }
        }
    }

    fn eval_expr(&mut self, e: &Expr, env: &mut BTreeMap<String, Val>) -> R<Val> {
        match &e.kind {
            ExprKind::Number(n) => n
                .parse::<i128>()
                .map(Val::Int)
                .map_err(|_| rerr(e.pos, format!("invalid integer '{}'", n))),
            ExprKind::Float(n) => n
                .parse::<f64>()
                .map(Val::Float)
                .map_err(|_| rerr(e.pos, format!("invalid float '{}'", n))),
            ExprKind::Bool(b) => Ok(Val::Bool(*b)),
            ExprKind::Char(c) => Ok(Val::Char(*c)),
            ExprKind::Str(s) => Ok(Val::Str(s.clone())),
            ExprKind::Name(n) => {
                if let Some(v) = env.get(n) {
                    return Ok(v.clone());
                }
                if let Some(v) = self.globals.get(n) {
                    return Ok(v.clone());
                }
                if self.structs.contains_key(n) {
                    return Ok(Val::Module(n.clone()));
                }
                if is_known_builtin(&format!("std.io.{}", n)) {
                    return Ok(Val::Builtin(format!("std.io.{}", n)));
                }
                Ok(Val::Unit)
            }
            ExprKind::Ref(inner) => self.eval_expr(inner, env),
            ExprKind::Unary(op, inner) => {
                let v = self.eval_expr(inner, env)?;
                match (op, v) {
                    (UnaryOp::Neg, Val::Int(n)) => Ok(Val::Int(-n)),
                    (UnaryOp::Neg, Val::Float(n)) => Ok(Val::Float(-n)),
                    (UnaryOp::Not, Val::Bool(b)) => Ok(Val::Bool(!b)),
                    _ => Err(rerr(e.pos, "invalid unary operand type")),
                }
            }
            ExprKind::Binary(BinOp::And, l, r) => {
                let lv = self.eval_expr(l, env)?;
                match lv {
                    Val::Bool(false) => Ok(Val::Bool(false)),
                    Val::Bool(true) => match self.eval_expr(r, env)? {
                        Val::Bool(b) => Ok(Val::Bool(b)),
                        _ => Err(rerr(r.pos, "logical '&&' requires Bool")),
                    },
                    _ => Err(rerr(l.pos, "logical '&&' requires Bool")),
                }
            }
            ExprKind::Binary(BinOp::Or, l, r) => {
                let lv = self.eval_expr(l, env)?;
                match lv {
                    Val::Bool(true) => Ok(Val::Bool(true)),
                    Val::Bool(false) => match self.eval_expr(r, env)? {
                        Val::Bool(b) => Ok(Val::Bool(b)),
                        _ => Err(rerr(r.pos, "logical '||' requires Bool")),
                    },
                    _ => Err(rerr(l.pos, "logical '||' requires Bool")),
                }
            }
            ExprKind::Binary(op, l, r) => {
                let lv = self.eval_expr(l, env)?;
                let rv = self.eval_expr(r, env)?;
                eval_binary(*op, lv, rv, e.pos)
            }
            ExprKind::Member(obj, field) => {
                let base = self.eval_expr(obj, env)?;
                match base {
                    Val::Struct { fields, .. } => Ok(fields
                        .borrow()
                        .get(field)
                        .cloned()
                        .unwrap_or(Val::Unit)),
                    Val::Module(m) => {
                        let joined = format!("{}.{}", m, field);
                        if is_known_builtin(&joined) {
                            Ok(Val::Builtin(joined))
                        } else {
                            Ok(Val::Module(joined))
                        }
                    }
                    _ => Ok(Val::Unit),
                }
            }
            ExprKind::Index(obj, idx) => {
                let base = self.eval_expr(obj, env)?;
                let index = self.eval_expr(idx, env)?;
                if let (Val::List(items), Val::Int(i)) = (base, index) {
                    let items = items.borrow();
                    let idx_u = usize::try_from(i)
                        .map_err(|_| rerr(idx.pos, format!("negative index {}", i)))?;
                    items
                        .get(idx_u)
                        .cloned()
                        .ok_or_else(|| rerr(idx.pos, format!("index {} out of bounds (len {})", idx_u, items.len())))
                } else {
                    Err(rerr(e.pos, "indexing requires a list and an integer index"))
                }
            }
            ExprKind::Assign(target, value) => {
                let val = self.eval_expr(value, env)?;
                self.assign(target, val.clone(), env)?;
                Ok(val)
            }
            ExprKind::Call(callee, args) => self.eval_call(callee, args, e.pos, env),
        }
    }

    fn assign(&mut self, target: &Expr, val: Val, env: &mut BTreeMap<String, Val>) -> R<()> {
        match &target.kind {
            ExprKind::Name(n) => {
                if env.contains_key(n) {
                    env.insert(n.clone(), val);
                } else if self.globals.contains_key(n) {
                    self.globals.insert(n.clone(), val);
                } else {
                    env.insert(n.clone(), val);
                }
                Ok(())
            }
            ExprKind::Member(obj, field) => {
                if let Val::Struct { fields, .. } = self.eval_expr(obj, env)? {
                    fields.borrow_mut().insert(field.clone(), val);
                    Ok(())
                } else {
                    Err(rerr(target.pos, format!("cannot assign field '{}' on non-struct", field)))
                }
            }
            ExprKind::Index(obj, idx) => {
                let base = self.eval_expr(obj, env)?;
                let index = self.eval_expr(idx, env)?;
                if let (Val::List(items), Val::Int(i)) = (base, index) {
                    let mut items = items.borrow_mut();
                    let idx_u = usize::try_from(i)
                        .map_err(|_| rerr(idx.pos, format!("negative index {}", i)))?;
                    if idx_u >= items.len() {
                        return Err(rerr(idx.pos, format!("index {} out of bounds", idx_u)));
                    }
                    items[idx_u] = val;
                    Ok(())
                } else {
                    Err(rerr(target.pos, "indexed assignment requires a list and integer index"))
                }
            }
            _ => Err(rerr(target.pos, "invalid assignment target")),
        }
    }

    fn eval_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        pos: Pos,
        env: &mut BTreeMap<String, Val>,
    ) -> R<Val> {
        let mut arg_vals = Vec::with_capacity(args.len());
        for a in args {
            arg_vals.push(self.eval_expr(a, env)?);
        }

        // Builtin / constructor / method calls on Member(obj, method)
        if let ExprKind::Member(obj, method) = &callee.kind {
            if method == "new" {
                if let ExprKind::Name(type_name) = &obj.kind {
                    if type_name == "Vec" || type_name == "Stable" {
                        return Ok(Val::List(Rc::new(RefCell::new(Vec::new()))));
                    }
                    if is_int_type(type_name) {
                        return Ok(arg_vals.into_iter().next().unwrap_or(Val::Int(0)));
                    }
                    if let Some(s) = self.structs.get(type_name).copied() {
                        let mut fields = BTreeMap::new();
                        for (i, f) in s.fields.iter().enumerate() {
                            let v = arg_vals
                                .get(i)
                                .cloned()
                                .unwrap_or_else(|| default_for_type(&f.ty));
                            fields.insert(f.name.clone(), v);
                        }
                        return Ok(Val::Struct {
                            name: type_name.clone(),
                            fields: Rc::new(RefCell::new(fields)),
                        });
                    }
                }
            }

            let receiver = self.eval_expr(obj, env)?;
            match receiver {
                Val::List(items) => {
                    return exec_list_method(&items, method, arg_vals, pos);
                }
                Val::Module(m) => {
                    let full = format!("{}.{}", m, method);
                    if is_known_builtin(&full) {
                        return exec_io_builtin(&full, &arg_vals, pos);
                    }
                }
                _ => {}
            }
        }

        if let ExprKind::Name(fn_name) = &callee.kind {
            if fn_name == "Some" {
                let v = arg_vals.into_iter().next().unwrap_or(Val::Unit);
                return Ok(Val::Option(Some(Box::new(v))));
            }
            if fn_name == "use" {
                return Ok(Val::Unit);
            }
            if matches!(fn_name.as_str(), "remove" | "rm") {
                if let (Some(Val::List(items)), Some(Val::Int(i))) =
                    (arg_vals.first(), arg_vals.get(1))
                {
                    let idx = usize::try_from(*i)
                        .map_err(|_| rerr(pos, format!("negative index {}", i)))?;
                    let mut items = items.borrow_mut();
                    if idx >= items.len() {
                        return Err(rerr(pos, format!("index {} out of bounds", idx)));
                    }
                    return Ok(items.remove(idx));
                }
            }

            if let Some(Val::Builtin(b)) = env.get(fn_name).or_else(|| self.globals.get(fn_name)) {
                return exec_io_builtin(b, &arg_vals, pos);
            }

            if let Some(f) = self.fns.get(fn_name).copied() {
                let mut fn_env = self.globals.clone();
                for (i, p) in f.params.iter().enumerate() {
                    if let Some(v) = arg_vals.get(i) {
                        fn_env.insert(p.name.clone(), v.clone());
                    }
                }
                let (flow, tail) = self.exec_block(&f.body, &mut fn_env)?;
                return Ok(match flow {
                    Flow::Return(v) => v,
                    Flow::None | Flow::Break | Flow::Continue => tail,
                });
            }

            let io_name = format!("std.io.{}", fn_name);
            if is_known_builtin(&io_name) {
                return exec_io_builtin(&io_name, &arg_vals, pos);
            }
        }

        let callee_val = self.eval_expr(callee, env)?;
        if let Val::Builtin(b) = callee_val {
            return exec_io_builtin(&b, &arg_vals, pos);
        }

        Err(rerr(pos, "unknown function call"))
    }

    fn match_pattern(
        &mut self,
        pat: &Pattern,
        val: &Val,
        env: &mut BTreeMap<String, Val>,
    ) -> R<bool> {
        match pat {
            Pattern::Wildcard => Ok(true),
            Pattern::Ident(name) => {
                env.insert(name.clone(), val.clone());
                Ok(true)
            }
            Pattern::Variant(vname, bind) => match (vname.as_str(), val) {
                ("Some", Val::Option(Some(inner))) => {
                    if let Some(b) = bind {
                        env.insert(b.clone(), (**inner).clone());
                    }
                    Ok(true)
                }
                ("None", Val::Option(None)) => Ok(true),
                _ => Ok(false),
            },
            Pattern::Lit(expr) => {
                let lv = self.eval_expr(expr, env)?;
                Ok(vals_equal(val, &lv))
            }
        }
    }
}

fn vals_equal(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Int(x), Val::Int(y)) => x == y,
        (Val::Float(x), Val::Float(y)) => x == y,
        (Val::Bool(x), Val::Bool(y)) => x == y,
        (Val::Char(x), Val::Char(y)) => x == y,
        (Val::Str(x), Val::Str(y)) => x == y,
        (Val::Unit, Val::Unit) => true,
        _ => false,
    }
}

fn is_int_type(name: &str) -> bool {
    matches!(
        name,
        "int8" | "int16" | "int32" | "int64" | "int128" | "isize"
            | "i8" | "i16" | "i32" | "i64" | "i128"
            | "uint8" | "uint16" | "uint32" | "uint64" | "uint128" | "usize"
            | "u8" | "u16" | "u32" | "u64" | "u128"
    )
}

fn default_for_type(ty: &Type) -> Val {
    match ty.name.as_str() {
        "Vec" | "Stable" => Val::List(Rc::new(RefCell::new(Vec::new()))),
        "Option" => Val::Option(None),
        name if is_int_type(name) => Val::Int(0),
        "float" | "f32" | "f64" => Val::Float(0.0),
        "bool" => Val::Bool(false),
        "char" => Val::Char('\0'),
        "str" => Val::Str(String::new()),
        _ => Val::Unit,
    }
}

fn eval_binary(op: BinOp, lv: Val, rv: Val, pos: Pos) -> R<Val> {
    match (op, lv, rv) {
        (BinOp::Add, Val::Int(a), Val::Int(b)) => Ok(Val::Int(a + b)),
        (BinOp::Sub, Val::Int(a), Val::Int(b)) => Ok(Val::Int(a - b)),
        (BinOp::Mul, Val::Int(a), Val::Int(b)) => Ok(Val::Int(a * b)),
        (BinOp::Div, Val::Int(a), Val::Int(b)) => {
            if b == 0 { Err(rerr(pos, "division by zero")) } else { Ok(Val::Int(a / b)) }
        }
        (BinOp::Mod, Val::Int(a), Val::Int(b)) => {
            if b == 0 { Err(rerr(pos, "modulo by zero")) } else { Ok(Val::Int(a % b)) }
        }
        (BinOp::Add, Val::Float(a), Val::Float(b)) => Ok(Val::Float(a + b)),
        (BinOp::Sub, Val::Float(a), Val::Float(b)) => Ok(Val::Float(a - b)),
        (BinOp::Mul, Val::Float(a), Val::Float(b)) => Ok(Val::Float(a * b)),
        (BinOp::Div, Val::Float(a), Val::Float(b)) => Ok(Val::Float(a / b)),
        (BinOp::Mod, Val::Float(a), Val::Float(b)) => Ok(Val::Float(a % b)),
        (BinOp::Add, Val::Str(a), Val::Str(b)) => Ok(Val::Str(format!("{}{}", a, b))),
        (BinOp::Eq, Val::Int(a), Val::Int(b)) => Ok(Val::Bool(a == b)),
        (BinOp::Ne, Val::Int(a), Val::Int(b)) => Ok(Val::Bool(a != b)),
        (BinOp::Lt, Val::Int(a), Val::Int(b)) => Ok(Val::Bool(a < b)),
        (BinOp::Le, Val::Int(a), Val::Int(b)) => Ok(Val::Bool(a <= b)),
        (BinOp::Gt, Val::Int(a), Val::Int(b)) => Ok(Val::Bool(a > b)),
        (BinOp::Ge, Val::Int(a), Val::Int(b)) => Ok(Val::Bool(a >= b)),
        (BinOp::Eq, Val::Float(a), Val::Float(b)) => Ok(Val::Bool(a == b)),
        (BinOp::Ne, Val::Float(a), Val::Float(b)) => Ok(Val::Bool(a != b)),
        (BinOp::Lt, Val::Float(a), Val::Float(b)) => Ok(Val::Bool(a < b)),
        (BinOp::Le, Val::Float(a), Val::Float(b)) => Ok(Val::Bool(a <= b)),
        (BinOp::Gt, Val::Float(a), Val::Float(b)) => Ok(Val::Bool(a > b)),
        (BinOp::Ge, Val::Float(a), Val::Float(b)) => Ok(Val::Bool(a >= b)),
        (BinOp::Eq, Val::Bool(a), Val::Bool(b)) => Ok(Val::Bool(a == b)),
        (BinOp::Ne, Val::Bool(a), Val::Bool(b)) => Ok(Val::Bool(a != b)),
        (BinOp::Eq, Val::Char(a), Val::Char(b)) => Ok(Val::Bool(a == b)),
        (BinOp::Ne, Val::Char(a), Val::Char(b)) => Ok(Val::Bool(a != b)),
        (BinOp::Eq, Val::Str(a), Val::Str(b)) => Ok(Val::Bool(a == b)),
        (BinOp::Ne, Val::Str(a), Val::Str(b)) => Ok(Val::Bool(a != b)),
        _ => Err(rerr(pos, "unsupported operand types for binary operator")),
    }
}

fn exec_list_method(
    items: &Rc<RefCell<Vec<Val>>>,
    method: &str,
    args: Vec<Val>,
    pos: Pos,
) -> R<Val> {
    let mut items = items.borrow_mut();
    match method {
        "push" => {
            if let Some(v) = args.into_iter().next() {
                items.push(v);
            }
            Ok(Val::Unit)
        }
        "pop" => Ok(items.pop().unwrap_or(Val::Unit)),
        "clear" => {
            items.clear();
            Ok(Val::Unit)
        }
        "len" => Ok(Val::Int(items.len() as i128)),
        "remove" => {
            if let Some(Val::Int(i)) = args.first() {
                let idx = usize::try_from(*i).map_err(|_| rerr(pos, format!("negative index {}", i)))?;
                if idx >= items.len() {
                    return Err(rerr(pos, format!("index {} out of bounds", idx)));
                }
                Ok(items.remove(idx))
            } else {
                Err(rerr(pos, "remove requires an integer index"))
            }
        }
        _ => Err(rerr(pos, format!("unknown list method '{}'", method))),
    }
}

fn format_args(args: &[Val]) -> String {
    args.iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

fn exec_io_builtin(name: &str, args: &[Val], pos: Pos) -> R<Val> {
    match name {
        "std.io.println" => {
            println!("{}", format_args(args));
            Ok(Val::Unit)
        }
        "std.io.print" => {
            print!("{}", format_args(args));
            let _ = io::stdout().flush();
            Ok(Val::Unit)
        }
        "std.io.eprintln" => {
            eprintln!("{}", format_args(args));
            Ok(Val::Unit)
        }
        "std.io.eprint" => {
            eprint!("{}", format_args(args));
            let _ = io::stderr().flush();
            Ok(Val::Unit)
        }
        "std.io.readln" | "std.io.input" => {
            if !args.is_empty() {
                print!("{}", format_args(args));
                let _ = io::stdout().flush();
            }
            let mut line = String::new();
            io::stdin()
                .read_line(&mut line)
                .map_err(|e| rerr(pos, format!("failed to read stdin: {}", e)))?;
            while line.ends_with('\n') || line.ends_with('\r') {
                line.pop();
            }
            Ok(Val::Str(line))
        }
        _ => Err(rerr(pos, format!("unknown builtin '{}'", name))),
    }
}
