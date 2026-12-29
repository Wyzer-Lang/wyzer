/*
Function-body analysis.

This pass walks each function body after the struct-level checker has run.
It enforces:
   dangling-ref: returning &local or &local.field (settled)
   needs-tilde: assigning a plain local to a &T struct field (settled)
   shared-write: writing through a ~T field (draft)
   alias-conflict: passing the same variable as mutable AND ref (draft)
   stale-ref: using a reference after the target was mutated (draft)

 Tests marked "pending" are skipped by the runner.
 */

use std::collections::{BTreeMap, BTreeSet};

use crate::ast::*;
use crate::checker::Diag;

fn diag(pos: Pos, code: &'static str, msg: String) -> Diag {
    Diag { line: pos.line, col: pos.col, code, msg }
}

pub fn check_bodies(
    program: &Program,
    structs: &BTreeMap<String, &StructDecl>,
) -> (Vec<Diag>, Vec<(String, String)>) {
    let mut fns: BTreeMap<String, &FnDecl> = BTreeMap::new();
    let mut globals: Vec<&VarDecl> = Vec::new();
    for item in &program.items {
        match item {
            Item::Fn(f) => {
                fns.insert(f.name.clone(), f);
            }
            Item::Var(v) => globals.push(v),
            Item::Struct(_) | Item::Use(_) => {}
        }
    }
    let sums = summarize(program, structs);
    let inv_sums = summarize_invalidates(program, structs);
    let store_sums = summarize_stores(program);
    let mut out: Vec<Diag> = Vec::new();
    let mut places: Vec<(String, String)> = Vec::new();
    for item in &program.items {
        if let Item::Fn(f) = item {
            let (diags, ps) = check_fn(f, structs, &fns, &globals, &sums, &inv_sums, &store_sums);
            out.extend(diags);
            places.extend(ps);
        }
    }
    out.sort_by_key(|d| (d.line, d.col, d.code));
    out.dedup_by(|a, b| a.line == b.line && a.col == b.col && a.code == b.code);
    (out, places)
}

type ParamSet = BTreeSet<usize>;

fn can_contain_type(
    ty: &Type,
    target: &str,
    structs: &BTreeMap<String, &StructDecl>,
    seen: &mut BTreeSet<String>,
) -> bool {
    if ty.name == target {
        return true;
    }
    if ty.args.iter().any(|a| can_contain_type(a, target, structs, seen)) {
        return true;
    }
    if seen.insert(ty.name.clone()) {
        if let Some(s) = structs.get(&ty.name) {
            for f in &s.fields {
                if can_contain_type(&f.ty, target, structs, seen) {
                    return true;
                }
            }
        }
    }
    false
}

pub fn summarize(p: &Program, structs: &BTreeMap<String, &StructDecl>) -> BTreeMap<String, ParamSet> {
    let fns: Vec<&FnDecl> = p
        .items
        .iter()
        .filter_map(|i| if let Item::Fn(f) = i { Some(f) } else { None })
        .collect();
    let mut sums: BTreeMap<String, ParamSet> =
        fns.iter().map(|f| (f.name.clone(), ParamSet::new())).collect();
    loop {
        let mut changed = false;
        for f in &fns {
            let new = if f.is_pub {
                if let Some(names) = &f.from_clause {
                    names
                        .iter()
                        .filter_map(|n| f.params.iter().position(|p| &p.name == n))
                        .collect()
                } else if let Some(ret) = &f.ret {
                    let mut set = ParamSet::new();
                    for (i, param) in f.params.iter().enumerate() {
                        if param.ty.is_ref || param.ty.shared {
                            let mut seen = BTreeSet::new();
                            if can_contain_type(&param.ty, &ret.name, structs, &mut seen) {
                                set.insert(i);
                            }
                        }
                    }
                    set
                } else {
                    ParamSet::new()
                }
            } else {
                returned_params(f, &sums)
            };
            if new != sums[&f.name] {
                sums.insert(f.name.clone(), new);
                changed = true;
            }
        }
        if !changed {
            return sums;
        }
    }
}

fn returned_params(f: &FnDecl, sums: &BTreeMap<String, ParamSet>) -> ParamSet {
    let mut env: BTreeMap<String, ParamSet> = BTreeMap::new();
    for (i, p) in f.params.iter().enumerate() {
        if p.ty.is_ref || p.ty.shared {
            env.insert(p.name.clone(), ParamSet::from([i]));
        }
    }
    let mut out = ParamSet::new();
    walk_summary(&f.body, &mut env, sums, &mut out, true);
    out
}

fn walk_summary(
    b: &Block,
    env: &mut BTreeMap<String, ParamSet>,
    sums: &BTreeMap<String, ParamSet>,
    out: &mut ParamSet,
    is_fn_body: bool,
) {
    for s in &b.stmts {
        match s {
            Stmt::Var(v) => {
                let o = param_origins(&v.value, env, sums);
                env.insert(v.name.clone(), o);
            }
            Stmt::Return { value: Some(v), .. } => out.extend(param_origins(v, env, sums)),
            Stmt::Tail(v) => {
                if let ExprKind::Assign(l, r) = &v.kind {
                    if let ExprKind::Name(n) = &l.kind {
                        let o = param_origins(r, env, sums);
                        env.entry(n.clone()).or_default().extend(o);
                    }
                } else if is_fn_body {
                    out.extend(param_origins(v, env, sums));
                }
            }
            Stmt::Block(inner) => walk_summary(inner, env, sums, out, false),
            Stmt::If { then_block, else_block, .. } => {
                walk_summary(then_block, env, sums, out, is_fn_body);
                if let Some(eb) = else_block {
                    walk_summary(eb, env, sums, out, is_fn_body);
                }
            }
            Stmt::While { body, .. } => walk_summary(body, env, sums, out, false),
            Stmt::Match { scrutinee, arms, .. } => {
                let scr_origins = param_origins(scrutinee, env, sums);
                for arm in arms {
                    let mut arm_env = env.clone();
                    match &arm.pat {
                        Pattern::Variant(_, Some(bind)) | Pattern::Ident(bind) => {
                            arm_env.insert(bind.clone(), scr_origins.clone());
                        }
                        _ => {}
                    }
                    walk_summary(&arm.body, &mut arm_env, sums, out, is_fn_body);
                }
            }
            Stmt::Expr(Expr { kind: ExprKind::Assign(l, r), .. }) => {
                if let ExprKind::Name(n) = &l.kind {
                    let o = param_origins(r, env, sums);
                    env.entry(n.clone()).or_default().extend(o);
                }
            }
            _ => {}
        }
    }
}

fn param_origins(
    e: &Expr,
    env: &BTreeMap<String, ParamSet>,
    sums: &BTreeMap<String, ParamSet>,
) -> ParamSet {
    match &e.kind {
        ExprKind::Name(n) => env.get(n).cloned().unwrap_or_default(),
        ExprKind::Ref(x) | ExprKind::Member(x, _) | ExprKind::Index(x, _) => {
            param_origins(x, env, sums)
        }
        ExprKind::Call(callee, args) => {
            let ExprKind::Name(g) = &callee.kind else {
                return ParamSet::new();
            };
            let Some(s) = sums.get(g) else {
                return ParamSet::new();
            };
            s.iter()
                .filter_map(|i| args.get(*i))
                .flat_map(|a| param_origins(a, env, sums))
                .collect()
        }
        _ => ParamSet::new(),
    }
}

pub fn summarize_invalidates(
    p: &Program,
    structs: &BTreeMap<String, &StructDecl>,
) -> BTreeMap<String, ParamSet> {
    let fns: Vec<&FnDecl> = p
        .items
        .iter()
        .filter_map(|i| if let Item::Fn(f) = i { Some(f) } else { None })
        .collect();
    let mut sums: BTreeMap<String, ParamSet> =
        fns.iter().map(|f| (f.name.clone(), ParamSet::new())).collect();
    loop {
        let mut changed = false;
        for f in &fns {
            let new = if f.is_pub {
                if let Some(names) = &f.invalidates_clause {
                    names
                        .iter()
                        .filter_map(|n| f.params.iter().position(|p| &p.name == n))
                        .collect()
                } else {
                    f.params
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| p.mutates)
                        .map(|(i, _)| i)
                        .collect()
                }
            } else {
                invalidated_params(f, structs, &sums)
            };
            if new != sums[&f.name] {
                sums.insert(f.name.clone(), new);
                changed = true;
            }
        }
        if !changed {
            return sums;
        }
    }
}

fn invalidated_params(
    f: &FnDecl,
    structs: &BTreeMap<String, &StructDecl>,
    sums: &BTreeMap<String, ParamSet>,
) -> ParamSet {
    let mut param_idx: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for (i, p) in f.params.iter().enumerate() {
        if p.mutates {
            param_idx.insert(p.name.clone(), (i, p.ty.name.clone()));
        }
    }
    let mut out = ParamSet::new();
    walk_inv(&f.body, &param_idx, structs, sums, &mut out);
    out
}

fn is_stable_member(
    e: &Expr,
    param_idx: &BTreeMap<String, (usize, String)>,
    structs: &BTreeMap<String, &StructDecl>,
) -> bool {
    match &e.kind {
        ExprKind::Name(n) => param_idx
            .get(n)
            .map(|(_, ty)| ty == "Stable")
            .unwrap_or(false),
        ExprKind::Member(obj, field_name) => {
            if let ExprKind::Name(n) = &obj.kind {
                if let Some((_, ty)) = param_idx.get(n) {
                    if let Some(s) = structs.get(ty) {
                        if let Some(f) = s.fields.iter().find(|f| &f.name == field_name) {
                            return f.ty.name == "Stable";
                        }
                    }
                }
            }
            false
        }
        _ => false,
    }
}

fn is_scalar_member(
    target: &Expr,
    param_idx: &BTreeMap<String, (usize, String)>,
    structs: &BTreeMap<String, &StructDecl>,
) -> bool {
    let ExprKind::Member(obj, field_name) = &target.kind else { return false };
    let ExprKind::Name(n) = &obj.kind else { return false };
    let Some((_, ty)) = param_idx.get(n) else { return false };
    let Some(s) = structs.get(ty) else { return false };
    let Some(f) = s.fields.iter().find(|f| &f.name == field_name) else { return false };
    !f.ty.is_ref && !f.ty.shared && is_scalar_type(&f.ty.name)
}

fn walk_inv(
    b: &Block,
    param_idx: &BTreeMap<String, (usize, String)>,
    structs: &BTreeMap<String, &StructDecl>,
    sums: &BTreeMap<String, ParamSet>,
    out: &mut ParamSet,
) {
    for s in &b.stmts {
        match s {
            Stmt::Var(v) => walk_inv_expr(&v.value, param_idx, structs, sums, out),
            Stmt::Return { value: Some(v), .. } => walk_inv_expr(v, param_idx, structs, sums, out),
            Stmt::Tail(v) => walk_inv_expr(v, param_idx, structs, sums, out),
            Stmt::Expr(e) => walk_inv_expr(e, param_idx, structs, sums, out),
            Stmt::Block(inner) => walk_inv(inner, param_idx, structs, sums, out),
            Stmt::If { cond, then_block, else_block, .. } => {
                walk_inv_expr(cond, param_idx, structs, sums, out);
                walk_inv(then_block, param_idx, structs, sums, out);
                if let Some(eb) = else_block {
                    walk_inv(eb, param_idx, structs, sums, out);
                }
            }
            Stmt::While { cond, body, .. } => {
                walk_inv_expr(cond, param_idx, structs, sums, out);
                walk_inv(body, param_idx, structs, sums, out);
            }
            Stmt::Match { scrutinee, arms, .. } => {
                walk_inv_expr(scrutinee, param_idx, structs, sums, out);
                for arm in arms {
                    walk_inv(&arm.body, param_idx, structs, sums, out);
                }
            }
            Stmt::Return { value: None, .. } | Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }
}

fn walk_inv_expr(
    e: &Expr,
    param_idx: &BTreeMap<String, (usize, String)>,
    structs: &BTreeMap<String, &StructDecl>,
    sums: &BTreeMap<String, ParamSet>,
    out: &mut ParamSet,
) {
    match &e.kind {
        ExprKind::Assign(target, value) => {
            if !is_scalar_member(target, param_idx, structs) {
                if let Some(root) = expr_root_name(target) {
                    if let Some((idx, _)) = param_idx.get(&root) {
                        out.insert(*idx);
                    }
                }
            }
            walk_inv_expr(value, param_idx, structs, sums, out);
        }
        ExprKind::Call(callee, args) => {
            if let ExprKind::Member(obj, method) = &callee.kind {
                let growth = ["push", "insert"];
                let removal = ["remove", "clear", "pop"];
                if removal.contains(&method.as_str())
                    || (growth.contains(&method.as_str()) && !is_stable_member(obj, param_idx, structs))
                {
                    if let Some(root) = expr_root_name(obj) {
                        if let Some((idx, _)) = param_idx.get(&root) {
                            out.insert(*idx);
                        }
                    }
                }
            } else if let ExprKind::Name(fn_name) = &callee.kind {
                if matches!(fn_name.as_str(), "remove" | "rm") {
                    if let Some(first) = args.first() {
                        if let Some(root) = expr_root_name(first) {
                            if let Some((idx, _)) = param_idx.get(&root) {
                                out.insert(*idx);
                            }
                        }
                    }
                } else if let Some(callee_inv) = sums.get(fn_name) {
                    for &ci in callee_inv {
                        if let Some(arg) = args.get(ci) {
                            if let Some(root) = expr_root_name(arg) {
                                if let Some((idx, _)) = param_idx.get(&root) {
                                    out.insert(*idx);
                                }
                            }
                        }
                    }
                }
            }
            walk_inv_expr(callee, param_idx, structs, sums, out);
            for a in args {
                walk_inv_expr(a, param_idx, structs, sums, out);
            }
        }
        ExprKind::Member(obj, _) | ExprKind::Ref(obj) | ExprKind::Unary(_, obj) => {
            walk_inv_expr(obj, param_idx, structs, sums, out);
        }
        ExprKind::Index(obj, idx) | ExprKind::Binary(_, obj, idx) => {
            walk_inv_expr(obj, param_idx, structs, sums, out);
            walk_inv_expr(idx, param_idx, structs, sums, out);
        }
        _ => {}
    }
}

pub type StoreSet = BTreeSet<(usize, usize)>;

pub fn summarize_stores(p: &Program) -> BTreeMap<String, StoreSet> {
    let fns: Vec<&FnDecl> = p
        .items
        .iter()
        .filter_map(|i| if let Item::Fn(f) = i { Some(f) } else { None })
        .collect();
    let mut sums: BTreeMap<String, StoreSet> =
        fns.iter().map(|f| (f.name.clone(), StoreSet::new())).collect();
    loop {
        let mut changed = false;
        for f in &fns {
            let new = stored_params(f, &sums);
            if new != sums[&f.name] {
                sums.insert(f.name.clone(), new);
                changed = true;
            }
        }
        if !changed {
            return sums;
        }
    }
}

fn stored_params(f: &FnDecl, sums: &BTreeMap<String, StoreSet>) -> StoreSet {
    let mut env: BTreeMap<String, ParamSet> = BTreeMap::new();
    let mut mut_params: BTreeMap<String, usize> = BTreeMap::new();
    for (i, p) in f.params.iter().enumerate() {
        env.insert(p.name.clone(), ParamSet::from([i]));
        if p.mutates {
            mut_params.insert(p.name.clone(), i);
        }
    }
    let mut out = StoreSet::new();
    walk_stores(&f.body, &mut env, &mut_params, sums, &mut out);
    out
}

fn expr_param_roots(e: &Expr, env: &BTreeMap<String, ParamSet>) -> ParamSet {
    match &e.kind {
        ExprKind::Name(n) => env.get(n).cloned().unwrap_or_default(),
        ExprKind::Ref(x) | ExprKind::Member(x, _) | ExprKind::Index(x, _) => {
            expr_param_roots(x, env)
        }
        ExprKind::Call(callee, args) => {
            if let ExprKind::Name(n) = &callee.kind {
                if n == "Some" {
                    return args
                        .first()
                        .map(|a| expr_param_roots(a, env))
                        .unwrap_or_default();
                }
            }
            ParamSet::new()
        }
        _ => ParamSet::new(),
    }
}

fn walk_stores(
    b: &Block,
    env: &mut BTreeMap<String, ParamSet>,
    mut_params: &BTreeMap<String, usize>,
    sums: &BTreeMap<String, StoreSet>,
    out: &mut StoreSet,
) {
    for s in &b.stmts {
        match s {
            Stmt::Var(v) => {
                let o = expr_param_roots(&v.value, env);
                env.insert(v.name.clone(), o);
                walk_stores_expr(&v.value, env, mut_params, sums, out);
            }
            Stmt::Return { value: Some(v), .. } | Stmt::Tail(v) | Stmt::Expr(v) => {
                walk_stores_expr(v, env, mut_params, sums, out);
            }
            Stmt::Block(inner) => walk_stores(inner, env, mut_params, sums, out),
            Stmt::If { cond, then_block, else_block, .. } => {
                walk_stores_expr(cond, env, mut_params, sums, out);
                walk_stores(then_block, env, mut_params, sums, out);
                if let Some(eb) = else_block {
                    walk_stores(eb, env, mut_params, sums, out);
                }
            }
            Stmt::While { cond, body, .. } => {
                walk_stores_expr(cond, env, mut_params, sums, out);
                walk_stores(body, env, mut_params, sums, out);
            }
            Stmt::Match { scrutinee, arms, .. } => {
                walk_stores_expr(scrutinee, env, mut_params, sums, out);
                for arm in arms {
                    let mut arm_env = env.clone();
                    if let Pattern::Variant(_, Some(bind)) | Pattern::Ident(bind) = &arm.pat {
                        let o = expr_param_roots(scrutinee, env);
                        arm_env.insert(bind.clone(), o);
                    }
                    walk_stores(&arm.body, &mut arm_env, mut_params, sums, out);
                }
            }
            Stmt::Return { value: None, .. } | Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }
}

fn walk_stores_expr(
    e: &Expr,
    env: &mut BTreeMap<String, ParamSet>,
    mut_params: &BTreeMap<String, usize>,
    sums: &BTreeMap<String, StoreSet>,
    out: &mut StoreSet,
) {
    match &e.kind {
        ExprKind::Assign(target, value) => {
            if let Some(dst_root) = expr_root_name(target) {
                if let Some(&dst_idx) = mut_params.get(&dst_root) {
                    for src_idx in expr_param_roots(value, env) {
                        out.insert((src_idx, dst_idx));
                    }
                }
            }
            walk_stores_expr(value, env, mut_params, sums, out);
        }
        ExprKind::Call(callee, args) => {
            if let ExprKind::Member(obj, method) = &callee.kind {
                if matches!(method.as_str(), "push" | "insert") {
                    if let Some(dst_root) = expr_root_name(obj) {
                        if let Some(&dst_idx) = mut_params.get(&dst_root) {
                            for arg in args {
                                for src_idx in expr_param_roots(arg, env) {
                                    out.insert((src_idx, dst_idx));
                                }
                            }
                        }
                    }
                }
            } else if let ExprKind::Name(fn_name) = &callee.kind {
                if let Some(callee_stores) = sums.get(fn_name) {
                    for &(src_ci, dst_ci) in callee_stores {
                        if let (Some(src_arg), Some(dst_arg)) = (args.get(src_ci), args.get(dst_ci)) {
                            if let Some(dst_root) = expr_root_name(dst_arg) {
                                if let Some(&dst_idx) = mut_params.get(&dst_root) {
                                    for src_idx in expr_param_roots(src_arg, env) {
                                        out.insert((src_idx, dst_idx));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            walk_stores_expr(callee, env, mut_params, sums, out);
            for a in args {
                walk_stores_expr(a, env, mut_params, sums, out);
            }
        }
        ExprKind::Member(obj, _) | ExprKind::Ref(obj) | ExprKind::Unary(_, obj) => {
            walk_stores_expr(obj, env, mut_params, sums, out);
        }
        ExprKind::Index(obj, idx) | ExprKind::Binary(_, obj, idx) => {
            walk_stores_expr(obj, env, mut_params, sums, out);
            walk_stores_expr(idx, env, mut_params, sums, out);
        }
        _ => {}
    }
}

pub fn check_fn(
    f: &FnDecl,
    structs: &BTreeMap<String, &StructDecl>,
    fns: &BTreeMap<String, &FnDecl>,
    globals: &[&VarDecl],
    sums: &BTreeMap<String, ParamSet>,
    inv_sums: &BTreeMap<String, ParamSet>,
    store_sums: &BTreeMap<String, StoreSet>,
) -> (Vec<Diag>, Vec<(String, String)>) {
    let mut out: Vec<Diag> = Vec::new();
    // Seed the env with globals and parameters.
    let mut env: Env = BTreeMap::new();
    for g in globals {
        let mut info = VarInfo::owned(g.pos, g.ty.as_ref().map(|t| t.name.clone()));
        info.is_const = g.kind == VarKind::Const;
        env.insert(g.name.clone(), info);
    }
    let mut param_indices: BTreeMap<String, usize> = BTreeMap::new();
    for (i, p) in f.params.iter().enumerate() {
        param_indices.insert(p.name.clone(), i);
        env.insert(p.name.clone(), VarInfo {
            origins: BTreeSet::new(),
            mutated_after_ref: false,
            is_ref: p.ty.is_ref,
            is_shared: p.ty.shared,
            is_const: false,
            ty_name: Some(p.ty.name.clone()),
            pos: p.pos,
            depth: 0,
        });
    }
    let allowed_from: Option<ParamSet> = f.from_clause.as_ref().map(|names| {
        names
            .iter()
            .filter_map(|n| param_indices.get(n).copied())
            .collect()
    });
    let mut cx = Cx {
        structs,
        fns,
        sums,
        inv_sums,
        store_sums,
        param_indices,
        allowed_from,
        fn_name: &f.name,
        fn_ret: f.ret.as_ref(),
        out: &mut out,
        scope: vec![format!("frame({})", f.name)],
        places: Vec::new(),
        removed_roots: BTreeSet::new(),
        borrowed_roots: BTreeSet::new(),
    };
    cx.block(&f.body, &mut env);
    let places = cx.places;
    if out.is_empty() && f.ret.as_ref().map(|r| r.is_ref) == Some(true) {
        let has_ref_param = f.params.iter().any(|p| p.ty.is_ref || p.ty.shared);
        let empty_sum = sums.get(&f.name).map(|s| s.is_empty()).unwrap_or(true);
        if !has_ref_param || empty_sum {
            out.push(diag(
                f.pos,
                "no-source",
                format!(
                    "function '{}' returns a reference but has no reference parameter to derive from",
                    f.name
                ),
            ));
        }
    }
    (out, places)
}

struct Cx<'a> {
    structs: &'a BTreeMap<String, &'a StructDecl>,
    fns: &'a BTreeMap<String, &'a FnDecl>,
    sums: &'a BTreeMap<String, ParamSet>,
    inv_sums: &'a BTreeMap<String, ParamSet>,
    store_sums: &'a BTreeMap<String, StoreSet>,
    param_indices: BTreeMap<String, usize>,
    allowed_from: Option<ParamSet>,
    fn_name: &'a str,
    fn_ret: Option<&'a Type>,
    out: &'a mut Vec<Diag>,
    /// The scopes we are inside, outermost first. The last one owns new locals.
    scope: Vec<String>,
    /// (local name, owner) for every local declared so far.
    places: Vec<(String, String)>,
    /// roots that had an element removed
    removed_roots: BTreeSet<String>,
    /// locals with a live internal reference
    borrowed_roots: BTreeSet<String>,
}

impl<'a> Cx<'a> {
    fn err(&mut self, pos: Pos, code: &'static str, msg: String) {
        self.out.push(diag(pos, code, msg));
    }
}

#[derive(Clone, Debug)]
struct VarInfo {
    /// The origins this variable borrows from (if it is a reference).
    origins: BTreeSet<String>,
    /// Set to true when any origin has been mutated since the ref was taken.
    mutated_after_ref: bool,
    /// Was this variable introduced as / bound to a reference (&)?
    is_ref: bool,
    /// Is this a shared (~) value?
    is_shared: bool,
    /// Is this variable immutable (const)?
    is_const: bool,
    /// Best effort inferred struct type name (for field-type lookup).
    ty_name: Option<String>,
    pos: Pos,
    /// How deep the scope that declared it is. Parameters are 0, the function body is 1.
    depth: usize,
}

impl VarInfo {
    fn owned(pos: Pos, ty_name: Option<String>) -> Self {
        VarInfo {
            origins: BTreeSet::new(),
            mutated_after_ref: false,
            is_ref: false,
            is_shared: false,
            is_const: false,
            ty_name,
            pos,
            depth: 0,
        }
    }
    fn reference(origins: BTreeSet<String>, pos: Pos) -> Self {
        VarInfo {
            origins,
            mutated_after_ref: false,
            is_ref: true,
            is_shared: false,
            is_const: false,
            ty_name: None,
            pos,
            depth: 0,
        }
    }
}

type Env = BTreeMap<String, VarInfo>;

impl<'a> Cx<'a> {
    fn block(&mut self, b: &Block, env: &mut Env) {
        for s in &b.stmts {
            self.stmt(s, env);
        }
    }

    fn stmt(&mut self, s: &Stmt, env: &mut Env) {
        match s {
            Stmt::Var(v) => {
                let info = self.eval_expr(&v.value, env);
                let explicit_ty = v.ty.as_ref().map(|t| t.name.clone());
                let mut var_info = match info {
                    ExprInfo::Ref { origins } => VarInfo::reference(origins, v.pos),
                    ExprInfo::Owned { ty_name } => VarInfo::owned(v.pos, explicit_ty.or(ty_name)),
                    ExprInfo::Unknown => VarInfo::owned(v.pos, explicit_ty),
                };
                var_info.is_const = v.kind == VarKind::Const;
                var_info.depth = self.scope.len();
                let owner = self.scope.last().cloned().unwrap_or_default();
                self.places.push((v.name.clone(), owner));
                env.insert(v.name.clone(), var_info);
            }
            Stmt::Return { value, pos } => {
                self.check_return(value.as_ref(), *pos, env);
            }
            Stmt::Expr(e) => {
                if let ExprKind::Assign(target, value) = &e.kind {
                    self.check_assignment(target, value, e.pos, env);
                } else {
                    self.eval_expr(e, env);
                }
            }
            Stmt::Tail(e) => {
                if let ExprKind::Assign(target, value) = &e.kind {
                    self.check_assignment(target, value, e.pos, env);
                } else {
                    self.eval_expr(e, env);
                    if self.scope.len() == 1 {
                        self.check_return(Some(e), e.pos, env);
                    }
                }
            }
            Stmt::If { cond, then_block, else_block, .. } => {
                self.eval_expr(cond, env);
                let mut then_env = env.clone();
                self.scope.push(format!("if({}:{})", self.fn_name, then_block.pos.line));
                self.block(then_block, &mut then_env);
                self.scope.pop();
                for (k, v) in &then_env {
                    if let Some(outer) = env.get_mut(k) {
                        if v.mutated_after_ref {
                            outer.mutated_after_ref = true;
                        }
                    }
                }
                if let Some(eb) = else_block {
                    let mut else_env = env.clone();
                    self.scope.push(format!("else({}:{})", self.fn_name, eb.pos.line));
                    self.block(eb, &mut else_env);
                    self.scope.pop();
                    for (k, v) in &else_env {
                        if let Some(outer) = env.get_mut(k) {
                            if v.mutated_after_ref {
                                outer.mutated_after_ref = true;
                            }
                        }
                    }
                }
            }
            Stmt::While { cond, body, .. } => {
                self.eval_expr(cond, env);
                let mut loop_env = env.clone();
                self.scope.push(format!("while({}:{})", self.fn_name, body.pos.line));
                self.block(body, &mut loop_env);
                self.scope.pop();
                for (k, v) in &loop_env {
                    if let Some(outer) = env.get_mut(k) {
                        if v.mutated_after_ref {
                            outer.mutated_after_ref = true;
                        }
                    }
                }
            }
            Stmt::Match { scrutinee, arms, .. } => {
                let scr_info = self.eval_expr(scrutinee, env);
                let scr_ty = self.infer_type(scrutinee, env);
                for arm in arms {
                    let mut arm_env = env.clone();
                    if let Pattern::Variant(_, Some(bind)) | Pattern::Ident(bind) = &arm.pat {
                        let mut vinfo = match &scr_info {
                            ExprInfo::Ref { origins } => VarInfo::reference(origins.clone(), arm.pos),
                            ExprInfo::Owned { ty_name } => VarInfo::owned(arm.pos, ty_name.clone().or_else(|| scr_ty.clone())),
                            ExprInfo::Unknown => VarInfo::owned(arm.pos, scr_ty.clone()),
                        };
                        vinfo.depth = self.scope.len();
                        arm_env.insert(bind.clone(), vinfo);
                    }
                    self.scope.push(format!("match({}:{})", self.fn_name, arm.pos.line));
                    self.block(&arm.body, &mut arm_env);
                    self.scope.pop();
                    for (k, v) in &arm_env {
                        if let Some(outer) = env.get_mut(k) {
                            if v.mutated_after_ref {
                                outer.mutated_after_ref = true;
                            }
                        }
                    }
                }
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
            Stmt::Block(b) => {
                let mut inner = env.clone();
                self.scope.push(format!("block({}:{})", self.fn_name, b.pos.line));
                self.block(b, &mut inner);
                self.scope.pop();
                // Propagate mutation flags back to outer-scope locals.
                for (k, v) in &inner {
                    if let Some(outer) = env.get_mut(k) {
                        if v.mutated_after_ref {
                            outer.mutated_after_ref = true;
                        }
                    }
                }
            }
        }
    }

    fn check_return(&mut self, value: Option<&Expr>, pos: Pos, env: &Env) {
        let Some(ret_ty) = self.fn_ret else { return };
        let Some(expr) = value else { return };

        if ret_ty.is_ref {
            if let Some(allowed) = &self.allowed_from {
                let root = match &expr.kind {
                    ExprKind::Ref(inner) => expr_root_name(inner),
                    _ => expr_root_name(expr),
                };
                if let Some(r) = &root {
                    let mut derived = ParamSet::new();
                    if let Some(&idx) = self.param_indices.get(r) {
                        derived.insert(idx);
                    } else if let Some(info) = env.get(r) {
                        for o in &info.origins {
                            if let Some(&idx) = self.param_indices.get(o) {
                                derived.insert(idx);
                            }
                        }
                    }
                    if derived.iter().any(|idx| !allowed.contains(idx)) {
                        self.err(
                            pos,
                            "summary-mismatch",
                            format!(
                                "function '{}' returns a reference not allowed by its 'from' clause",
                                self.fn_name
                            ),
                        );
                    }
                }
            }
            // Returning a reference: check that it isn't into a local.
            let root = match &expr.kind {
                ExprKind::Ref(inner) => expr_root_name(inner),
                _ => expr_root_name(expr),
            };
            if let Some(local_name) = root {
                if let Some(info) = env.get(&local_name) {
                    if !info.is_ref {
                        // A plain owned local: its owner ends with this function.
                        self.err(
                            pos,
                            "dangling-ref",
                            format!(
                                "function '{}' returns a reference to local variable '{}'",
                                self.fn_name, local_name
                            ),
                        );
                    } else {
                        // A reference variable: follow it back to what it points at.
                        for o in &info.origins {
                            if let Some(oi) = env.get(o) {
                                if !oi.is_ref {
                                    self.err(
                                        pos,
                                        "dangling-ref",
                                        format!(
                                            "function '{}' returns a reference that points at local variable '{}'",
                                            self.fn_name, o
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        } else if let ExprKind::Name(n) = &expr.kind {
            // Returning an owned local moves it out to the caller.
            if let Some(info) = env.get(n) {
                if !info.is_ref {
                    if self.has_live_refs(n, env) {
                        self.err(
                            pos,
                            "move-while-borrowed",
                            format!("cannot move '{}' while it has live references", n),
                        );
                    }
                    if let Some(p) = self.places.iter_mut().rev().find(|p| &p.0 == n) {
                        p.1 = "frame(caller)".to_string();
                    }
                }
            }
        }
    }

    fn check_assignment(&mut self, target: &Expr, value: &Expr, pos: Pos, env: &mut Env) {
        if let Some(target_root) = expr_root_name(target) {
            if let Some(info) = env.get(&target_root) {
                if info.is_const {
                    self.err(
                        pos,
                        "immutable-assign",
                        format!("cannot assign to immutable variable '{}'", target_root),
                    );
                }
            }
        }

        // shared-write: writing through a ~T field.
        if self.is_write_through_shared(target, env) {
            self.err(pos, "shared-write", "cannot write through a shared (~) value".to_string());
        }

        // needs-tilde: assigning a plain local to an &T struct field.
        //    E.g. `x.other = y` where `other: &Node`.
        self.check_needs_tilde_assign(target, value, pos, env);

        // escapes-callee: storing a local allocation as a reference into a caller-owned parameter.
        self.check_escapes_callee(target, value, pos, env);

        // stale-ref check on the value being read.
        self.check_stale_on_use(value, pos, env);

        // After mutation of target's root, mark refs into it as stale (scalar field writes keep refs).
        if !self.is_scalar_field_write(target, env) {
            if let Some(target_root) = expr_root_name(target) {
                self.mark_mutated(&target_root, env);
            }
        }
        let info = self.eval_expr(value, env);

        // `name = <reference>`: the variable now points somewhere new.
        if let ExprKind::Name(tn) = &target.kind {
            self.rebind(tn, info, pos, env);
        }
    }

    // Assigning a reference to an existing variable. The variable must not outlive what it points at.
    fn rebind(&mut self, name: &str, info: ExprInfo, pos: Pos, env: &mut Env) {
        let ExprInfo::Ref { origins } = info else { return };
        let target_depth = match env.get(name) {
            Some(t) => t.depth,
            None => return,
        };
        for o in &origins {
            if let Some(oi) = env.get(o) {
                if !oi.is_ref && oi.depth > target_depth {
                    self.err(
                        pos,
                        "dangling-ref",
                        format!("reference to '{}' escapes the scope where '{}' lives", o, o),
                    );
                }
            }
        }
        if let Some(t) = env.get_mut(name) {
            t.origins = origins;
            t.is_ref = true;
            t.mutated_after_ref = false;
        }
    }

    // Check: is `value` a plain local being assigned to `target.field` where that field is typed `&T`?  If so, needs-tilde.
    fn check_needs_tilde_assign(&mut self, target: &Expr, value: &Expr, pos: Pos, env: &Env) {
        // The target must be a field access: `expr.field_name`
        let ExprKind::Member(obj, field_name) = &target.kind else { return };

        // Find the struct type of obj.
        let struct_name = match self.infer_type(obj, env) {
            Some(n) => n,
            None => return,
        };
        let Some(s) = self.structs.get(&struct_name) else { return };
        let Some(field) = s.fields.iter().find(|f| &f.name == field_name) else { return };

        // Only flag when the field is `&T` (bare reference, not ~T).
        if !field.ty.is_ref {
            return;
        }

        // The value being assigned must be a plain local (not a call). If `value` is a plain Name that is an owned local, it's being stored as a bare reference that requires ~ unless one contains the other.
        let value_root = match &value.kind {
            ExprKind::Name(n) => n.clone(),
            ExprKind::Ref(inner) => match expr_root_name(inner) {
                Some(r) => r,
                None => return,
            },
            _ => return,
        };
        // Both must be plain owned locals in the same frame.
        let Some(val_info) = env.get(&value_root) else { return };
        if val_info.is_ref {
            return; // assigning a ref-to-ref is OK structurally
        }

        let obj_root = match expr_root_name(obj) {
            Some(r) => r,
            None => return,
        };
        let Some(obj_info) = env.get(&obj_root) else { return };
        if obj_info.is_ref {
            return; // obj is itself a ref/param struct-level checker handles it
        }

        // Both holder and value are plain owned locals that don't contain each other assigning a bare &T here is flagged as needs-tilde.
        if obj_root != value_root {
            self.err(
                pos,
                "needs-tilde",
                format!(
                    "assigning '{}' to field '{}' of '{}' using '&' but they are unrelated locals; use ~",
                    value_root, field_name, obj_root
                ),
            );
        }
    }

    fn check_escapes_callee(&mut self, target: &Expr, value: &Expr, pos: Pos, env: &Env) {
        let ExprKind::Member(obj, field_name) = &target.kind else { return };
        if !self.member_has_ref_or_shared(obj, field_name, env) {
            return;
        }
        let Some(target_root) = expr_root_name(obj) else { return };
        let Some(target_info) = env.get(&target_root) else { return };
        if target_info.depth != 0 {
            return; // not a parameter
        }
        let val_name = match &value.kind {
            ExprKind::Name(n) => Some(n.clone()),
            ExprKind::Ref(inner) => expr_root_name(inner),
            ExprKind::Call(callee, args) => {
                if let ExprKind::Name(c) = &callee.kind {
                    if c == "Some" {
                        args.first().and_then(|a| match &a.kind {
                            ExprKind::Name(n) => Some(n.clone()),
                            ExprKind::Ref(inner) => expr_root_name(inner),
                            _ => None,
                        })
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            _ => None,
        };
        let Some(vn) = val_name else { return };
        let Some(vi) = env.get(&vn) else { return };
        if vi.depth > 0 && !vi.is_ref {
            self.err(
                pos,
                "escapes-callee",
                format!(
                    "local '{}' escapes '{}' into caller-owned parameter '{}'",
                    vn, self.fn_name, target_root
                ),
            );
        }
    }

    fn check_stale_on_use(&mut self, e: &Expr, pos: Pos, env: &Env) {
        // Walk the expression and check each reference variable encountered.
        self.check_stale_expr(e, pos, env);
    }

    fn check_stale_expr(&mut self, e: &Expr, pos: Pos, env: &Env) {
        match &e.kind {
            ExprKind::Name(n) => {
                if let Some(info) = env.get(n) {
                    if info.is_ref && info.mutated_after_ref {
                        self.err(
                            pos,
                            "stale-ref",
                            format!(
                                "reference '{}' may be stale: its target was mutated after the reference was taken",
                                n
                            ),
                        );
                    }
                }
            }
            ExprKind::Member(obj, field_name) => {
                if self.member_has_ref_or_shared(obj, field_name, env) {
                    if let Some(r) = expr_root_name(obj) {
                        if self.removed_roots.contains(&r) {
                            self.err(
                                pos,
                                "stale-ref",
                                format!(
                                    "reference inside '{}' may be stale: an element was removed from it",
                                    r
                                ),
                            );
                        }
                    }
                }
                self.check_stale_expr(obj, pos, env);
            }
            ExprKind::Index(obj, idx) => {
                self.check_stale_expr(obj, pos, env);
                self.check_stale_expr(idx, pos, env);
            }
            ExprKind::Ref(inner) | ExprKind::Unary(_, inner) => {
                self.check_stale_expr(inner, pos, env);
            }
            ExprKind::Binary(_, l, r) => {
                self.check_stale_expr(l, l.pos, env);
                self.check_stale_expr(r, r.pos, env);
            }
            ExprKind::Call(callee, args) => {
                self.check_stale_expr(callee, pos, env);
                for a in args {
                    self.check_stale_expr(a, a.pos, env);
                }
            }
            ExprKind::Assign(t, v) => {
                self.check_stale_expr(t, pos, env);
                self.check_stale_expr(v, pos, env);
            }
            ExprKind::Number(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Char(_) | ExprKind::Str(_) => {}
        }
    }

    fn mark_mutated(&self, name: &str, env: &mut Env) {
        for (_var, info) in env.iter_mut() {
            if info.is_ref && info.origins.contains(name) {
                info.mutated_after_ref = true;
            }
        }
    }

    fn has_live_refs(&self, name: &str, env: &Env) -> bool {
        if self.borrowed_roots.contains(name) {
            return true;
        }
        env.values().any(|info| info.is_ref && info.origins.contains(name))
    }

    fn is_stable_expr(&self, e: &Expr, env: &Env) -> bool {
        match &e.kind {
            ExprKind::Name(n) => env
                .get(n)
                .and_then(|i| i.ty_name.as_deref())
                .map(|t| t == "Stable")
                .unwrap_or(false),
            ExprKind::Member(obj, field_name) => {
                if let Some(struct_name) = self.infer_type(obj, env) {
                    if let Some(s) = self.structs.get(&struct_name) {
                        if let Some(f) = s.fields.iter().find(|f| &f.name == field_name) {
                            return f.ty.name == "Stable";
                        }
                    }
                }
                false
            }
            _ => false,
        }
    }

    fn member_has_ref_or_shared(&self, obj: &Expr, field_name: &str, env: &Env) -> bool {
        let Some(struct_name) = self.infer_type(obj, env) else { return false };
        let Some(s) = self.structs.get(&struct_name) else { return false };
        let Some(f) = s.fields.iter().find(|f| &f.name == field_name) else { return false };
        type_has_ref_or_shared(&f.ty)
    }

    fn is_scalar_field_write(&self, target: &Expr, env: &Env) -> bool {
        let ExprKind::Member(obj, field_name) = &target.kind else { return false };
        let Some(struct_name) = self.infer_type(obj, env) else { return false };
        let Some(s) = self.structs.get(&struct_name) else { return false };
        let Some(f) = s.fields.iter().find(|f| &f.name == field_name) else { return false };
        !f.ty.is_ref && !f.ty.shared && is_scalar_type(&f.ty.name)
    }

    fn struct_has_self_ref(&self, struct_name: &str) -> bool {
        let Some(s) = self.structs.get(struct_name) else { return false };
        s.fields.iter().any(|f| type_refs_name(&f.ty, struct_name))
    }

    // Returns true if expression `e` evaluates to a shared (~T) value.
    fn is_shared_expr(&self, e: &Expr, env: &Env) -> bool {
        match &e.kind {
            ExprKind::Name(n) => {
                if let Some(info) = env.get(n) {
                    if info.is_shared {
                        return true;
                    }
                }
                false
            }
            ExprKind::Member(obj, field_name) => {
                if let Some(struct_name) = self.infer_type(obj, env) {
                    if let Some(s) = self.structs.get(&struct_name) {
                        if let Some(f) = s.fields.iter().find(|f| &f.name == field_name) {
                            if f.ty.shared {
                                return true;
                            }
                        }
                    }
                }
                self.is_shared_expr(obj, env)
            }
            ExprKind::Index(obj, _) => self.is_shared_expr(obj, env),
            _ => false,
        }
    }

    fn is_write_through_shared(&self, target: &Expr, env: &Env) -> bool {
        match &target.kind {
            ExprKind::Member(obj, _) => self.is_shared_expr(obj, env),
            ExprKind::Index(obj, _) => self.is_shared_expr(obj, env),
            _ => false,
        }
    }

    fn infer_type(&self, e: &Expr, env: &Env) -> Option<String> {
        match &e.kind {
            ExprKind::Name(n) => {
                // First check the environment (params / locals with known ty_name).
                if let Some(info) = env.get(n) {
                    if let Some(ref ty_name) = info.ty_name {
                        return Some(ty_name.clone());
                    }
                }
                // Fall back: if the name IS a struct name (e.g. `Config.new`).
                if self.structs.contains_key(n) {
                    return Some(n.clone());
                }
                None
            }
            ExprKind::Member(obj, field_name) => {
                if field_name == "new" {
                    return self.infer_type(obj, env);
                }
                let parent = self.infer_type(obj, env)?;
                let s = self.structs.get(&parent)?;
                let f = s.fields.iter().find(|f| &f.name == field_name)?;
                if self.structs.contains_key(&f.ty.name) {
                    Some(f.ty.name.clone())
                } else {
                    None
                }
            }
            ExprKind::Call(callee, _) => {
                if let ExprKind::Member(obj, method) = &callee.kind {
                    if method == "new" {
                        return self.infer_type(obj, env);
                    }
                }
                if let ExprKind::Name(n) = &callee.kind {
                    if let Some(f) = self.fns.get(n) {
                        if let Some(r) = &f.ret {
                            return Some(r.name.clone());
                        }
                    }
                }
                None
            }
            ExprKind::Index(col, _) => {
                if let ExprKind::Member(parent_obj, field_name) = &col.kind {
                    if let Some(parent_ty) = self.infer_type(parent_obj, env) {
                        if let Some(s) = self.structs.get(&parent_ty) {
                            if let Some(f) = s.fields.iter().find(|f| &f.name == field_name) {
                                if let Some(elem_ty) = f.ty.args.first() {
                                    if self.structs.contains_key(&elem_ty.name) {
                                        return Some(elem_ty.name.clone());
                                    }
                                }
                            }
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn eval_expr(&mut self, e: &Expr, env: &mut Env) -> ExprInfo {
        match &e.kind {
            ExprKind::Name(n) => {
                self.check_stale_on_use(e, e.pos, env);
                let ty_name = env.get(n).and_then(|i| i.ty_name.clone());
                ExprInfo::Owned { ty_name }
            }
            ExprKind::Number(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Char(_) | ExprKind::Str(_) => {
                ExprInfo::Owned { ty_name: None }
            }
            ExprKind::Unary(_, inner) => {
                self.eval_expr(inner, env);
                ExprInfo::Owned { ty_name: None }
            }
            ExprKind::Binary(_, l, r) => {
                self.eval_expr(l, env);
                self.eval_expr(r, env);
                ExprInfo::Owned { ty_name: None }
            }

            ExprKind::Ref(inner) => {
                // &x or &x.field produce a Ref with origins = {root of inner}.
                self.check_stale_on_use(inner, e.pos, env);
                let root = expr_root_name(inner);
                let mut origins = BTreeSet::new();
                if let Some(r) = root {
                    origins.insert(r);
                }
                ExprInfo::Ref { origins }
            }

            ExprKind::Member(obj, field_name) => {
                if self.fn_name == "drop" {
                    let is_shared_field = self
                        .infer_type(obj, env)
                        .and_then(|sn| self.structs.get(&sn).copied())
                        .and_then(|s| s.fields.iter().find(|f| &f.name == field_name))
                        .map(|f| type_has_shared(&f.ty))
                        .unwrap_or(false);
                    if is_shared_field || self.is_shared_expr(obj, env) {
                        self.err(
                            e.pos,
                            "shared-drop-read",
                            format!(
                                "destructor 'drop' cannot read through shared (~) field '{}'",
                                field_name
                            ),
                        );
                    }
                }
                // Stale checking on the whole expression.
                self.check_stale_on_use(e, e.pos, env);
                let inner = self.eval_expr(obj, env);
                // A field access preserves ref-ness of the base.
                inner
            }

            ExprKind::Index(obj, idx) => {
                self.check_stale_on_use(e, e.pos, env);
                let base = self.eval_expr(obj, env);
                self.eval_expr(idx, env);
                // Index into a refkeeps ref semantics.
                base
            }

            ExprKind::Assign(target, value) => {
                self.check_assignment(target, value, e.pos, env);
                ExprInfo::Owned { ty_name: None }
            }

            ExprKind::Call(callee, args) => {
                self.check_call(callee, args, e.pos, env);
                let ty_name = self.infer_type(e, env);
                let is_ref = if let ExprKind::Name(n) = &callee.kind {
                    self.fns.get(n).and_then(|f| f.ret.as_ref()).map(|r| r.is_ref).unwrap_or(false)
                } else {
                    false
                };
                if is_ref {
                    // result points at the args picked by the callee summary
                    let mut origins: BTreeSet<String> = BTreeSet::new();
                    let summary_indices: Option<&ParamSet> = match &callee.kind {
                        ExprKind::Name(n) => self.sums.get(n),
                        _ => None,
                    };
                    let mut collect_arg = |a: &Expr| match &a.kind {
                        ExprKind::Ref(inner) => {
                            if let Some(r) = expr_root_name(inner) {
                                origins.insert(r);
                            }
                        }
                        ExprKind::Name(n) => {
                            if let Some(i) = env.get(n) {
                                if i.is_ref {
                                    for o in &i.origins {
                                        origins.insert(o.clone());
                                    }
                                }
                            }
                        }
                        _ => {}
                    };
                    if let Some(indices) = summary_indices {
                        for &i in indices {
                            if let Some(a) = args.get(i) {
                                collect_arg(a);
                            }
                        }
                    } else {
                        for a in args {
                            collect_arg(a);
                        }
                    }
                    ExprInfo::Ref { origins }
                } else if ty_name.is_some() {
                    ExprInfo::Owned { ty_name }
                } else {
                    ExprInfo::Unknown
                }
            }
        }
    }

    fn check_call(&mut self, callee: &Expr, args: &[Expr], pos: Pos, env: &mut Env) {
        // alias-conflict: same variable passed as both plain (mutable) and &.
        let mut plain_roots: BTreeSet<String> = BTreeSet::new();
        let mut ref_roots: BTreeSet<String> = BTreeSet::new();

        for arg in args {
            match &arg.kind {
                ExprKind::Ref(inner) => {
                    if let Some(r) = expr_root_name(inner) {
                        ref_roots.insert(r);
                    }
                }
                _ => {
                    if let Some(r) = expr_root_name(arg) {
                        plain_roots.insert(r);
                    }
                }
            }
        }

        for r in plain_roots.intersection(&ref_roots) {
            self.err(
                pos,
                "alias-conflict",
                format!(
                    "variable '{}' is passed as both mutable and by reference in the same call",
                    r
                ),
            );
        }

        // Stale check on each arg.
        for arg in args {
            self.check_stale_on_use(arg, arg.pos, env);
        }

        // Evaluate callee and args.
        self.eval_expr(callee, env);
        for arg in args {
            self.eval_expr(arg, env);
        }

        // check for moving a borrowed var or aliasing two ! args (or ! with & / ~)
        if let ExprKind::Name(fn_name) = &callee.kind {
            if let Some(f) = self.fns.get(fn_name) {
                let mut mut_args: Vec<(String, Option<String>)> = Vec::new();
                let mut ref_args: Vec<(String, Option<String>)> = Vec::new();
                for (i, arg) in args.iter().enumerate() {
                    if let Some(p) = f.params.get(i) {
                        if let ExprKind::Name(n) = &arg.kind {
                            if !p.ty.is_ref && !p.mutates && self.has_live_refs(n, env) {
                                self.err(
                                    arg.pos,
                                    "move-while-borrowed",
                                    format!("cannot move '{}' while it has live references", n),
                                );
                            }
                            if p.mutates && self.struct_has_self_ref(&p.ty.name) {
                                self.borrowed_roots.insert(n.clone());
                            }
                        }
                        if let Some((root, const_idx)) = mut_arg_key(arg) {
                            let same_place = |prev: &(String, Option<String>)| {
                                prev.0 == root
                                    && match (&prev.1, &const_idx) {
                                        (Some(a), Some(b)) => a == b,
                                        _ => true,
                                    }
                            };
                            if p.mutates {
                                if mut_args.iter().any(same_place) || ref_args.iter().any(same_place) {
                                    self.err(
                                        pos,
                                        "alias-conflict",
                                        format!(
                                            "variable '{}' is passed to multiple mutable parameters in the same call",
                                            root
                                        ),
                                    );
                                }
                                mut_args.push((root, const_idx));
                            } else if p.ty.is_ref || p.ty.shared {
                                if mut_args.iter().any(same_place) {
                                    self.err(
                                        pos,
                                        "alias-conflict",
                                        format!(
                                            "variable '{}' is passed as both mutable and by reference in the same call",
                                            root
                                        ),
                                    );
                                }
                                ref_args.push((root, const_idx));
                            }
                        }
                    }
                }
            }
            if matches!(fn_name.as_str(), "remove" | "rm") {
                if let Some(first_arg) = args.first() {
                    if let Some(r) = expr_root_name(first_arg) {
                        self.mark_mutated(&r, env);
                        self.removed_roots.insert(r);
                    }
                }
            }
            if let Some(store_pairs) = self.store_sums.get(fn_name) {
                for &(src_i, dst_i) in store_pairs {
                    if let (Some(src_arg), Some(dst_arg)) = (args.get(src_i), args.get(dst_i)) {
                        let Some(dst_root) = expr_root_name(dst_arg) else { continue };
                        let Some(dst_info) = env.get(&dst_root) else { continue };
                        let Some(src_root) = expr_root_name(src_arg) else { continue };
                        let Some(src_info) = env.get(&src_root) else { continue };
                        if !src_info.is_ref {
                            if src_info.depth > dst_info.depth {
                                self.err(
                                    pos,
                                    "dangling-ref",
                                    format!(
                                        "'{}' does not live long enough to be stored into '{}'",
                                        src_root, dst_root
                                    ),
                                );
                            }
                        } else {
                            for o in &src_info.origins {
                                if let Some(oi) = env.get(o) {
                                    if !oi.is_ref && oi.depth > dst_info.depth {
                                        self.err(
                                            pos,
                                            "dangling-ref",
                                            format!(
                                                "reference to '{}' does not live long enough to be stored into '{}'",
                                                o, dst_root
                                            ),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(inv_indices) = self.inv_sums.get(fn_name) {
                for &idx in inv_indices {
                    if let Some(arg) = args.get(idx) {
                        if let Some(r) = expr_root_name(arg) {
                            self.mark_mutated(&r, env);
                        }
                    }
                }
            }
        }

        // Mutating method calls mark the receiver as mutated.
        // push/insert on Stable<T> keeps refs valid
        if let ExprKind::Member(obj, method) = &callee.kind {
            if method == "push" {
                if let Some(first_arg) = args.first() {
                    if let ExprKind::Name(n) = &first_arg.kind {
                        if self.has_live_refs(n, env) {
                            self.err(
                                first_arg.pos,
                                "move-while-borrowed",
                                format!("cannot move '{}' while it has live references", n),
                            );
                        }
                    }
                }
            }
            let growth = ["push", "insert"];
            let removal = ["remove", "clear", "pop"];
            if growth.contains(&method.as_str()) {
                if !self.is_stable_expr(obj, env) {
                    if let Some(r) = expr_root_name(obj) {
                        self.mark_mutated(&r, env);
                    }
                }
            } else if removal.contains(&method.as_str()) {
                if let Some(r) = expr_root_name(obj) {
                    self.mark_mutated(&r, env);
                    self.removed_roots.insert(r);
                }
            }
        }

        let _ = pos;
    }
}

enum ExprInfo {
    Owned { ty_name: Option<String> },
    Ref { origins: BTreeSet<String> },
    Unknown,
}


/// Return the root variable name of a path expression (a, a.b, a.b.c, a[i]).
fn expr_root_name(e: &Expr) -> Option<String> {
    match &e.kind {
        ExprKind::Name(n) => Some(n.clone()),
        ExprKind::Member(obj, _) => expr_root_name(obj),
        ExprKind::Index(obj, _) => expr_root_name(obj),
        ExprKind::Ref(inner) => expr_root_name(inner),
        _ => None,
    }
}

fn type_has_ref_or_shared(ty: &Type) -> bool {
    ty.is_ref || ty.shared || ty.args.iter().any(type_has_ref_or_shared)
}

fn type_has_shared(ty: &Type) -> bool {
    ty.shared || ty.args.iter().any(type_has_shared)
}

fn mut_arg_key(e: &Expr) -> Option<(String, Option<String>)> {
    match &e.kind {
        ExprKind::Index(obj, idx) => {
            let root = expr_root_name(obj)?;
            let const_idx = match &idx.kind {
                ExprKind::Number(n) => Some(n.clone()),
                _ => None,
            };
            Some((root, const_idx))
        }
        _ => expr_root_name(e).map(|r| (r, None)),
    }
}

fn is_scalar_type(name: &str) -> bool {
    matches!(
        name,
        "bool" | "char" | "str"
            | "float" | "f32" | "f64"
            | "int8" | "int16" | "int32" | "int64" | "int128" | "isize"
            | "i8" | "i16" | "i32" | "i64" | "i128"
            | "uint8" | "uint16" | "uint32" | "uint64" | "uint128" | "usize"
            | "u8" | "u16" | "u32" | "u64" | "u128"
    )
}

fn type_refs_name(ty: &Type, target: &str) -> bool {
    ((ty.is_ref || ty.shared) && ty.name == target)
        || ty.args.iter().any(|a| type_refs_name(a, target))
}
