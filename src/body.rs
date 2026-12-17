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
    let sums = summarize(program);
    let mut out: Vec<Diag> = Vec::new();
    let mut places: Vec<(String, String)> = Vec::new();
    for item in &program.items {
        if let Item::Fn(f) = item {
            let (diags, ps) = check_fn(f, structs, &fns, &globals, &sums);
            out.extend(diags);
            places.extend(ps);
        }
    }
    out.sort_by_key(|d| (d.line, d.col, d.code));
    out.dedup_by(|a, b| a.line == b.line && a.col == b.col && a.code == b.code);
    (out, places)
}

type ParamSet = BTreeSet<usize>;

pub fn summarize(p: &Program) -> BTreeMap<String, ParamSet> {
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
            let new = returned_params(f, &sums);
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

pub fn check_fn(
    f: &FnDecl,
    structs: &BTreeMap<String, &StructDecl>,
    fns: &BTreeMap<String, &FnDecl>,
    globals: &[&VarDecl],
    sums: &BTreeMap<String, ParamSet>,
) -> (Vec<Diag>, Vec<(String, String)>) {
    let mut out: Vec<Diag> = Vec::new();
    // Seed the env with globals and parameters.
    let mut env: Env = BTreeMap::new();
    for g in globals {
        let mut info = VarInfo::owned(g.pos, g.ty.as_ref().map(|t| t.name.clone()));
        info.is_const = g.kind == VarKind::Const;
        env.insert(g.name.clone(), info);
    }
    for p in &f.params {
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
    let mut cx = Cx {
        structs,
        fns,
        sums,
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
    (out, places)
}

struct Cx<'a> {
    structs: &'a BTreeMap<String, &'a StructDecl>,
    fns: &'a BTreeMap<String, &'a FnDecl>,
    sums: &'a BTreeMap<String, ParamSet>,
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

        // stale-ref check on the value being read.
        self.check_stale_on_use(value, pos, env);

        // After mutation of target's root, mark refs into it as stale.
        if let Some(target_root) = expr_root_name(target) {
            self.mark_mutated(&target_root, env);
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

        // check for moving a borrowed var or aliasing two ! args
        if let ExprKind::Name(fn_name) = &callee.kind {
            if let Some(f) = self.fns.get(fn_name) {
                let mut mut_args: Vec<(String, Option<String>)> = Vec::new();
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
                        if p.mutates {
                            if let Some((root, const_idx)) = mut_arg_key(arg) {
                                let conflicts = mut_args.iter().any(|(prev_root, prev_idx)| {
                                    prev_root == &root
                                        && match (prev_idx, &const_idx) {
                                            (Some(a), Some(b)) => a == b,
                                            _ => true,
                                        }
                                });
                                if conflicts {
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

fn type_refs_name(ty: &Type, target: &str) -> bool {
    ((ty.is_ref || ty.shared) && ty.name == target)
        || ty.args.iter().any(|a| type_refs_name(a, target))
}
