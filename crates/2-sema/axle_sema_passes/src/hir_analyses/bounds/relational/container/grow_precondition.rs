//! Piece 4 of the `ArrayList` `size <= cap` tier: the `len <= newCap`
//! precondition discharge for a capacity-setting grow helper (`__growTo`).
//!
//! `__growTo(newCap)` sets `self.cap = newCap` from an *unconstrained* parameter,
//! so on its own it cannot re-establish `len <= cap` at exit — nothing bounds
//! `newCap`. Yet its copy loop `while (i < self.len) self.data[i] = old[i]`, into
//! the freshly `malloc(newCap)`-d buffer, is only in bounds when `len <= newCap`:
//! that is the helper's **precondition**. Assuming it at entry lets `__growTo`
//! prove `len <= newCap == cap` at exit — exactly as [`super::positivity`]
//! assumes `cap >= 1`.
//!
//! The assumption is sound only if **every** call site establishes the
//! precondition (`__`-privacy makes the class's own methods the complete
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

use axle_hir_core::ids::{FunctionId, ParamId, TypeId};
use axle_hir_core::ops::CmpOp;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirElse, HirStmt, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::field_write::{FieldOwner, SelfFieldWrites};
use super::grow::{scaled_self_field, GrowHelper};
use crate::hir_analyses::relational::domain::decompose::is_self;
use crate::hir_analyses::relational::domain::terms::Term;
use crate::hir_analyses::relational::graph::extract::self_alias_locals;
use crate::hir_analyses::relational::invariant::InvEdge;
use crate::hir_analyses::relational::methods::MethodTable;

/// The precondition edges to assume at grow-helper `helper_fid`'s entry so it can
/// re-establish its `X <= helper.field` candidates. For each candidate
/// `X <= helper.field` whose `X <= newCap` precondition discharges at every call
/// site, returns `(Field(X), Param(helper.param), 0)` — i.e. `X <= newCap`, the
/// value `helper.field` is about to be rebound to.
pub(crate) fn precondition_edges(
    helper_fid: FunctionId,
    helper: &GrowHelper,
    candidates: &[InvEdge],
    scope: GrowScope,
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
        if discharges(helper_fid, x, helper, scope) {
            out.push((Term::Field(x), Term::Param(helper.param), 0));
        }
    }
    out
}

/// What a grow-helper precondition is discharged against: the class, its
/// methods (every call site of the helper lives in one of them), the fields the
/// positivity tier proved `>= 1`, and the table resolving a same-class call.
#[derive(Clone, Copy)]
pub(crate) struct GrowScope<'a> {
    pub(crate) program: &'a HirProgram,
    pub(crate) positivity_fields: &'a HashSet<u32>,
    pub(crate) fns: &'a [&'a HirFunction],
    pub(crate) class: TypeId,
    pub(crate) table: &'a MethodTable,
}

/// `true` when the precondition `X <= newCap` is established at **every** call
/// site of `helper_fid` across the class (and there is at least one). The
/// `seen == ok` equality is the soundness gate: `seen` counts every target call,
/// `ok` only the ones the structured walk positively discharged.
fn discharges(helper_fid: FunctionId, x: u32, helper: &GrowHelper, scope: GrowScope) -> bool {
    let mut d = Discharge {
        helper_fid,
        x,
        field: helper.field,
        param: helper.param as usize,
        positivity_fields: scope.positivity_fields,
        class: scope.class,
        owner: FieldOwner {
            program: scope.program,
            class: scope.class,
        },
        table: scope.table,
        receiver: None,
        reassigned: HashSet::new(),
        aliases: HashSet::new(),
        seen: 0,
        ok: 0,
    };
    for f in scope.fns {
        // A `q > self.cap` guard is trustworthy only if `q` is unrebound in this
        // method (Axle allows reassigning a non-`mut` param).
        d.receiver = f.receiver_param();
        d.reassigned = Term::reassigned_in(&f.body);
        d.aliases = self_alias_locals(&f.body, d.receiver);
        d.count_seen(&f.body);
        d.block(&f.body, &[], Rebind::Untouched);
    }
    d.seen > 0 && d.seen == d.ok
}

/// Whether `X` or the field may have been rebound on the path to a statement.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rebind {
    Untouched,
    MayHaveRebound,
}

struct Discharge<'a> {
    helper_fid: FunctionId,
    x: u32,
    field: u32,
    param: usize,
    positivity_fields: &'a HashSet<u32>,
    class: TypeId,
    /// The class whose field rebinds taint a path, for the write walk.
    owner: FieldOwner<'a>,
    table: &'a MethodTable,
    /// The receiver of the method currently being walked — `self.<field>` reads
    /// it.
    receiver: Option<ParamId>,
    /// `Local`/`Param` terms reassigned in the method being walked — a guard
    /// naming one is not carried to a dominated call (Pattern B).
    reassigned: HashSet<Term>,
    /// The self-alias locals of the method being walked — a field store through
    /// one rebinds `self`'s field just as `self.F` does, so it taints the path.
    aliases: HashSet<u32>,
    seen: usize,
    ok: usize,
}

impl Discharge<'_> {
    /// Full scan: count every call that targets the helper, so a call the
    /// structured `block` walk cannot reach still lands in `seen` and fails the
    /// `seen == ok` gate.
    fn count_seen(&mut self, body: &HirBlock) {
        struct HelperCalls<'a> {
            helper_fid: FunctionId,
            class: TypeId,
            table: &'a MethodTable,
            count: usize,
        }
        impl HirVisit for HelperCalls<'_> {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::Call(c) = &e.kind {
                    if is_target(c, self.helper_fid, self.class, self.table) {
                        self.count += 1;
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        let mut calls = HelperCalls {
            helper_fid: self.helper_fid,
            class: self.class,
            table: self.table,
            count: 0,
        };
        for s in &body.stmts {
            visitor::walk_hir_stmt(&mut calls, s);
        }
        if let Some(r) = &body.result {
            calls.visit_expr(r);
        }
        self.seen += calls.count;
    }

    fn block(&mut self, b: &HirBlock, guards: &[Term], tainted: Rebind) {
        let mut tainted = tainted;
        for s in &b.stmts {
            self.stmt(s, guards, &mut tainted);
        }
        if let Some(r) = &b.result {
            self.stmt_expr(r, guards, tainted);
        }
    }

    fn stmt(&mut self, s: &HirStmt, guards: &[Term], tainted: &mut Rebind) {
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
                    *tainted = Rebind::MayHaveRebound;
                }
            }
            HirStmtKind::Expression(e) => {
                self.stmt_expr(e, guards, *tainted);
                if self.rebinds_xf_expr(e) {
                    *tainted = Rebind::MayHaveRebound;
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
                    *tainted = Rebind::MayHaveRebound;
                }
            }
        }
    }

    /// A statement-position expression: the only place a call is credited as a
    /// discharged (`ok`) precondition establishment.
    fn stmt_expr(&mut self, e: &HirExpr, guards: &[Term], tainted: Rebind) {
        if let HirExprKind::Call(c) = &e.kind {
            if is_target(c, self.helper_fid, self.class, self.table)
                && tainted == Rebind::Untouched
                && self.discharge_arg(c.args.get(self.param), guards)
            {
                self.ok += 1;
            }
        }
    }

    /// `X <= arg` at the call, given the entry invariant `X <= field` holds
    /// (`Rebind::Untouched`) and the dominating `guards`.
    fn discharge_arg(&self, arg: Option<&HirExpr>, guards: &[Term]) -> bool {
        let Some(arg) = arg else {
            return false;
        };
        // Pattern A (scaled): `arg = self.field * k`, `field >= 0`.
        if scaled_self_field(arg, self.receiver) == Some(self.field)
            && self.positivity_fields.contains(&self.field)
        {
            return true;
        }
        // Pattern B (guarded): `arg = q`, a bare local/param proven `q > self.field`.
        if let Some(t) = Term::named_by(arg) {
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
            CmpOp::Greater => Term::named_by(&b.lhs).filter(|_| self.is_self_field(&b.rhs)),
            CmpOp::Less => Term::named_by(&b.rhs).filter(|_| self.is_self_field(&b.lhs)),
            _ => None,
        }
    }

    fn is_self_field(&self, e: &HirExpr) -> bool {
        matches!(
            &e.kind,
            HirExprKind::Field(fa)
                if is_self(&fa.receiver, self.receiver) && fa.index == self.field
        )
    }

    fn rebinds_xf_block(&self, b: &HirBlock) -> bool {
        let (x, field) = (self.x, self.field);
        let mut hit = false;
        {
            let mut walk = SelfFieldWrites::new(&self.aliases, self.receiver, self.owner, |w| {
                hit |= w.field == x || w.field == field;
            });
            for s in &b.stmts {
                visitor::walk_hir_stmt(&mut walk, s);
            }
            if let Some(r) = &b.result {
                walk.visit_expr(r);
            }
        }
        hit
    }

    fn else_rebinds(&self, arm: &Option<HirElse>) -> bool {
        match arm {
            Some(HirElse::Block(b)) => self.rebinds_xf_block(b),
            Some(HirElse::ElseIf(s)) => {
                let (x, field) = (self.x, self.field);
                let mut hit = false;
                {
                    let mut walk =
                        SelfFieldWrites::new(&self.aliases, self.receiver, self.owner, |w| {
                            hit |= w.field == x || w.field == field;
                        });
                    visitor::walk_hir_stmt(&mut walk, s);
                }
                hit
            }
            None => false,
        }
    }

    fn rebinds_xf_expr(&self, e: &HirExpr) -> bool {
        let (x, field) = (self.x, self.field);
        let mut hit = false;
        {
            let mut walk = SelfFieldWrites::new(&self.aliases, self.receiver, self.owner, |w| {
                hit |= w.field == x || w.field == field;
            });
            walk.visit_expr(e);
        }
        hit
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
            *cl == class && table.method(*cl, *method) == Some(helper_fid)
        }
        HirCallTarget::TraitMethod { .. }
        | HirCallTarget::Builtin(_)
        | HirCallTarget::Constructor(_)
        | HirCallTarget::VectorBuiltin { .. }
        | HirCallTarget::Indirect(_)
        | HirCallTarget::Import(_) => false,
    }
}
