//! Piece 4 of the `ArrayList` `size <= cap` tier: the `len <= newCap`
//! precondition discharge for a capacity-setting grow helper (`__growTo`).
//!
//! `__growTo(newCap)` sets `self.cap = newCap` from an *unconstrained* parameter,
//! so on its own it cannot re-establish `len <= cap` at exit — nothing bounds
//! `newCap`. Yet its copy loop `while (i < self.len) self.data[i] = old[i]`, into
//! the freshly `malloc(newCap)`-d buffer, is only in bounds when `len <= newCap`:
//! that is the helper's **precondition**. Assuming it at entry lets `__growTo`
//! prove `len <= newCap == cap` at exit — exactly as [`crate::hir_analyses::relational::positivity`]
//! assumes `cap >= 1`.
//!
//! The assumption is sound only if **every** call site establishes the
//! precondition (`__`-privacy / E0519 makes the class's own methods the complete
//! call-site set). Two patterns discharge `X <= arg` (here `X` = `len`), both
//! requiring `X` / `cap` to be *unrebound* on the path to the call so the entry
//! invariant `X <= cap` still holds there:
//!
//!   * **scaled** — `arg = self.cap * k` (k >= 2): `X <= cap <= cap*k` when `cap`
//!     is a positivity field (`>= 0`). The `add` path.
//!   * **guarded** — `arg = q` (a bare param/local) inside `if (q > self.cap)`:
//!     `X <= cap < q`. The `reserve` path.
//!
//! Anything else fails the discharge (the invariant stays dropped — a kept
//! check, never a wrong elision). Soundness rests on a **`seen == ok`** count: a
//! target call the structured walk does not positively discharge (nested, in a
//! loop, past a rebind) is still counted by the full `seen` scan, so it forces
//! the whole discharge to fail.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    CmpOp, FunctionId, HirBlock, HirCallExpr, HirCallTarget, HirElse, HirExpr, HirExprKind,
    HirFunction, HirLValue, HirStmt, HirStmtKind, TypeId,
};

use crate::hir_analyses::relational::decompose::is_self;
use crate::hir_analyses::relational::extract::reassigned_terms;
use crate::hir_analyses::relational::grow::{
    scaled_self_field, GrowHelper, GrowSource, MethodTable,
};
use crate::hir_analyses::relational::invariant::InvEdge;
use crate::hir_analyses::relational::terms::Term;

/// The precondition edges to assume at grow-helper `helper_fid`'s entry so it can
/// re-establish its `X <= helper.field` candidates. For each candidate
/// `X <= helper.field` whose `X <= newCap` precondition discharges at every call
/// site, returns `(Field(X), Param(helper.param), 0)` — i.e. `X <= newCap`, the
/// value `helper.field` is about to be rebound to.
pub(super) fn precondition_edges(
    helper_fid: FunctionId,
    helper: &GrowHelper,
    candidates: &[InvEdge],
    positivity_fields: &HashSet<u32>,
    fns: &[&HirFunction],
    class: TypeId,
    table: &MethodTable,
) -> Vec<InvEdge> {
    let mut done: HashSet<u32> = HashSet::new();
    let mut out = Vec::new();
    for &(hi, lo, c) in candidates {
        // A candidate `X <= helper.field` (`X - field <= c`, `c <= 0`).
        let (Term::Field(x), Term::Field(f)) = (hi, lo) else {
            continue;
        };
        if f != helper.field || c > 0 || !done.insert(x) {
            continue;
        }
        // Only a parameter-sourced helper has a precondition to state: the
        // relation is `X <= <that parameter>`, and a helper computing its own
        // new capacity puts no such term on its interface. Its growth is proven
        // from its body instead (`GrowSource::MonotoneLocal`).
        let GrowSource::Param(param) = helper.source else {
            continue;
        };
        if discharges(
            helper_fid,
            x,
            helper.field,
            param as usize,
            positivity_fields,
            fns,
            class,
            table,
        ) {
            out.push((Term::Field(x), Term::Param(param), 0));
        }
    }
    out
}

/// `true` when the precondition `X <= newCap` is established at **every** call
/// site of `helper_fid` across the class (and there is at least one). The
/// `seen == ok` equality is the soundness gate: `seen` counts every target call,
/// `ok` only the ones the structured walk positively discharged.
#[allow(clippy::too_many_arguments)]
fn discharges(
    helper_fid: FunctionId,
    x: u32,
    field: u32,
    param: usize,
    positivity_fields: &HashSet<u32>,
    fns: &[&HirFunction],
    class: TypeId,
    table: &MethodTable,
) -> bool {
    let mut d = Discharge {
        helper_fid,
        x,
        field,
        param,
        positivity_fields,
        class,
        table,
        reassigned: HashSet::new(),
        seen: 0,
        ok: 0,
    };
    for f in fns {
        // A `q > self.cap` guard is trustworthy only if `q` is unrebound in this
        // method (Axle allows reassigning a non-`mut` param).
        d.reassigned = reassigned_terms(&f.body);
        d.count_seen(&f.body);
        d.block(&f.body, &[], false);
    }
    d.seen > 0 && d.seen == d.ok
}

struct Discharge<'a> {
    helper_fid: FunctionId,
    x: u32,
    field: u32,
    param: usize,
    positivity_fields: &'a HashSet<u32>,
    class: TypeId,
    table: &'a MethodTable,
    /// `Local`/`Param` terms reassigned in the method being walked — a guard
    /// naming one is not carried to a dominated call (Pattern B).
    reassigned: HashSet<Term>,
    seen: usize,
    ok: usize,
}

impl Discharge<'_> {
    /// Full scan: count every call that targets the helper, so a call the
    /// structured `block` walk cannot reach still lands in `seen` and fails the
    /// `seen == ok` gate.
    fn count_seen(&mut self, body: &HirBlock) {
        struct V<'a> {
            helper_fid: FunctionId,
            class: TypeId,
            table: &'a MethodTable,
            n: usize,
        }
        impl HirVisit for V<'_> {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::Call(c) = &e.kind {
                    if is_target(c, self.helper_fid, self.class, self.table) {
                        self.n += 1;
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        let mut v = V {
            helper_fid: self.helper_fid,
            class: self.class,
            table: self.table,
            n: 0,
        };
        for s in &body.stmts {
            axle_hir::visitor::walk_hir_stmt(&mut v, s);
        }
        if let Some(r) = &body.result {
            v.visit_expr(r);
        }
        self.seen += v.n;
    }

    fn block(&mut self, b: &HirBlock, guards: &[Term], tainted: bool) {
        let mut tainted = tainted;
        for s in &b.stmts {
            self.stmt(s, guards, &mut tainted);
        }
        if let Some(r) = &b.result {
            self.stmt_expr(r, guards, tainted);
        }
    }

    fn stmt(&mut self, s: &HirStmt, guards: &[Term], tainted: &mut bool) {
        match &s.kind {
            HirStmtKind::If(f) => {
                let mut then_guards = guards.to_vec();
                if let Some(g) = self.guard_term(&f.condition) {
                    if !self.reassigned.contains(&g) {
                        then_guards.push(g);
                    }
                }
                self.block(&f.then_block, &then_guards, *tainted);
                match &f.else_arm {
                    Some(HirElse::Block(b)) => self.block(b, guards, *tainted),
                    Some(HirElse::ElseIf(inner)) => {
                        let mut t = *tainted;
                        self.stmt(inner, guards, &mut t);
                    }
                    None => {}
                }
                // A rebind of `X`/`field` in either arm may have run: taint the
                // rest of the enclosing block.
                if self.rebinds_xf_block(&f.then_block) || self.else_rebinds(&f.else_arm) {
                    *tainted = true;
                }
            }
            HirStmtKind::Expression(e) => {
                self.stmt_expr(e, guards, *tainted);
                if self.rebinds_xf_expr(e) {
                    *tainted = true;
                }
            }
            HirStmtKind::VariableDecl(d) => {
                if let Some(init) = &d.init {
                    self.stmt_expr(init, guards, *tainted);
                }
            }
            // Loops and any other construct: a target call here is never counted
            // `ok` (so `seen > ok` fails the discharge). Still track rebinds.
            other => {
                if self.rebinds_xf_stmt_kind(other) {
                    *tainted = true;
                }
            }
        }
    }

    /// A statement-position expression: the only place a call is credited as a
    /// discharged (`ok`) precondition establishment.
    fn stmt_expr(&mut self, e: &HirExpr, guards: &[Term], tainted: bool) {
        if let HirExprKind::Call(c) = &e.kind {
            if is_target(c, self.helper_fid, self.class, self.table)
                && !tainted
                && self.discharge_arg(c.args.get(self.param), guards)
            {
                self.ok += 1;
            }
        }
    }

    /// `X <= arg` at the call, given the entry invariant `X <= field` holds
    /// (`tainted == false`) and the dominating `guards`.
    fn discharge_arg(&self, arg: Option<&HirExpr>, guards: &[Term]) -> bool {
        let Some(arg) = arg else {
            return false;
        };
        // Pattern A (scaled): `arg = self.field * k`, `field >= 0`.
        if scaled_self_field(arg) == Some(self.field)
            && self.positivity_fields.contains(&self.field)
        {
            return true;
        }
        // Pattern B (guarded): `arg = q`, a bare local/param proven `q > self.field`.
        if let Some(t) = bare_term(arg) {
            return guards.contains(&t);
        }
        false
    }

    /// The bare term a dominating `if (q > self.field)` / `if (self.field < q)`
    /// proves greater than `self.field`, or `None`.
    fn guard_term(&self, cond: &HirExpr) -> Option<Term> {
        let HirExprKind::CmpBinary(b) = &cond.kind else {
            return None;
        };
        match b.op {
            CmpOp::Greater => bare_term(&b.lhs).filter(|_| self.is_self_field(&b.rhs)),
            CmpOp::Less => bare_term(&b.rhs).filter(|_| self.is_self_field(&b.lhs)),
            _ => None,
        }
    }

    fn is_self_field(&self, e: &HirExpr) -> bool {
        matches!(&e.kind, HirExprKind::Field(fa) if is_self(&fa.receiver) && fa.index == self.field)
    }

    fn rebinds_xf_block(&self, b: &HirBlock) -> bool {
        rebinds_any(b, self.x, self.field)
    }

    fn else_rebinds(&self, arm: &Option<HirElse>) -> bool {
        match arm {
            Some(HirElse::Block(b)) => self.rebinds_xf_block(b),
            Some(HirElse::ElseIf(s)) => {
                let mut w = RebindWalk {
                    x: self.x,
                    field: self.field,
                    hit: false,
                };
                axle_hir::visitor::walk_hir_stmt(&mut w, s);
                w.hit
            }
            None => false,
        }
    }

    fn rebinds_xf_expr(&self, e: &HirExpr) -> bool {
        let mut w = RebindWalk {
            x: self.x,
            field: self.field,
            hit: false,
        };
        w.visit_expr(e);
        w.hit
    }

    fn rebinds_xf_stmt_kind(&self, _kind: &HirStmtKind) -> bool {
        // Conservative: a construct we do not model may rebind `X`/`field`;
        // treat it as tainting. (Only reached for non-if/expr/decl statements,
        // which the container shapes do not place a grow call inside.)
        true
    }
}

/// `true` when `c` targets the grow helper: a direct `Function` call, or a
/// same-class `Method` slot resolving to it.
fn is_target(c: &HirCallExpr, helper_fid: FunctionId, class: TypeId, table: &MethodTable) -> bool {
    match &c.target {
        HirCallTarget::Function(fid) => *fid == helper_fid,
        HirCallTarget::Method { class: cl, method } => {
            *cl == class && table.get(&(*cl, *method)) == Some(&helper_fid)
        }
        _ => false,
    }
}

/// A bare `Local` / `Param` read as a difference-domain term.
fn bare_term(e: &HirExpr) -> Option<Term> {
    match &e.kind {
        HirExprKind::Local(id) => Some(Term::Local(id.0)),
        HirExprKind::Param(id) => Some(Term::Param(id.0)),
        _ => None,
    }
}

/// `true` when `node` contains a rebind `self.x = …` or `self.field = …`.
fn rebinds_any(b: &HirBlock, x: u32, field: u32) -> bool {
    let mut w = RebindWalk {
        x,
        field,
        hit: false,
    };
    for s in &b.stmts {
        axle_hir::visitor::walk_hir_stmt(&mut w, s);
    }
    if let Some(r) = &b.result {
        w.visit_expr(r);
    }
    w.hit
}

struct RebindWalk {
    x: u32,
    field: u32,
    hit: bool,
}
impl HirVisit for RebindWalk {
    fn visit_expr(&mut self, e: &HirExpr) {
        if let HirExprKind::Assign(a) = &e.kind {
            if let HirLValue::Field {
                receiver, index, ..
            } = &a.target
            {
                if is_self(receiver) && (*index == self.x || *index == self.field) {
                    self.hit = true;
                }
            }
        }
        walk_hir_expr(self, e);
    }
}
