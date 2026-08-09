//! The recursive size-effect derivation — the flow-sensitive walk of a
//! function body computing its [`crate::hir_analyses::relational::size_effect::SizeEffect`] on a tracked container
//! parameter, resolving callee effects through the cycle-guarded memo. Kept
//! apart from the module's public interface so each file stays within the
//! production-line cap.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    ArithOp, FunctionId, HirBlock, HirCallExpr, HirCallTarget, HirElse, HirExpr, HirExprKind,
    HirLValue, HirProgram, HirStmt, HirStmtKind, TypeId,
};

use crate::hir_analyses::relational::grow::MethodTable;
use crate::hir_analyses::relational::size_effect::SizeEffect;
use crate::hir_analyses::relational::ty_facts::class_of;

pub(super) struct Ctx<'a> {
    program: &'a HirProgram,
    table: &'a MethodTable,
    size_fields: &'a HashMap<TypeId, u32>,
    memo: HashMap<(FunctionId, usize), SizeEffect>,
    in_progress: HashSet<(FunctionId, usize)>,
}

impl<'a> Ctx<'a> {
    /// A fresh derivation context over `program`, using the pre-built method
    /// table and the per-class size-field map.
    pub(super) fn new(
        program: &'a HirProgram,
        table: &'a MethodTable,
        size_fields: &'a HashMap<TypeId, u32>,
    ) -> Self {
        Ctx {
            program,
            table,
            size_fields,
            memo: HashMap::new(),
            in_progress: HashSet::new(),
        }
    }

    /// The effect of `fid` on its parameter `param`, memoised. A recursion cycle
    /// (`in_progress`) yields `Unknown` — the fail-closed treatment of a mutual
    /// or self recursion whose fixpoint we do not compute.
    pub(super) fn effect_of(&mut self, fid: FunctionId, param: usize) -> SizeEffect {
        if let Some(&e) = self.memo.get(&(fid, param)) {
            return e;
        }
        if !self.in_progress.insert((fid, param)) {
            return SizeEffect::Unknown;
        }
        let e = self.compute(fid, param);
        self.in_progress.remove(&(fid, param));
        self.memo.insert((fid, param), e);
        e
    }

    /// Derive `fid`'s effect on `param` from its body: the size field the param's
    /// class exposes, tracked from entry to exit. A native / bodiless function is
    /// `Unknown`.
    fn compute(&mut self, fid: FunctionId, param: usize) -> SizeEffect {
        let f = self.program.function(fid);
        if f.is_native {
            return SizeEffect::Unknown;
        }
        let Some(p) = f.params.get(param) else {
            return SizeEffect::Unknown;
        };
        let Some(class) = class_of(&p.ty) else {
            return SizeEffect::Unknown;
        };
        let Some(&field) = self.size_fields.get(&class) else {
            return SizeEffect::Unknown;
        };
        // The tracked binding: `self` (param 0 of a method) reads as `SelfExpr`
        // or `Param(0)`; any param reads as `Param(idx)`. A rebind of it makes
        // the whole summary `Unknown`.
        let tracked = TrackedBinding { param, field };
        self.block_effect(&f.body, &tracked)
    }

    /// The size-effect of a block on the tracked binding — the sequential
    /// composition of its statements' effects.
    fn block_effect(&mut self, b: &HirBlock, t: &TrackedBinding) -> SizeEffect {
        let mut acc = SizeEffect::AtLeast(0);
        for s in &b.stmts {
            acc = acc.then(self.stmt_effect(s, t));
            if acc == SizeEffect::Unknown {
                return SizeEffect::Unknown;
            }
        }
        if let Some(r) = &b.result {
            acc = acc.then(self.expr_effect(r, t));
        }
        acc
    }

    /// The size-effect of one statement on the tracked binding.
    ///
    /// Exhaustive: the arms below are the statement kinds that can sit on a
    /// **definite** append path, and every other kind is capped at its
    /// conservative nested summary. A new `HirStmtKind` silently taking the
    /// definite path would let a conditional append be reported as guaranteed —
    /// the caller then trusts `size` to have grown, and a bounds guard is
    /// dropped against a container that did not.
    fn stmt_effect(&mut self, s: &HirStmt, t: &TrackedBinding) -> SizeEffect {
        match &s.kind {
            HirStmtKind::If(iff) => {
                let cond = self.expr_effect(&iff.condition, t);
                let then = self.block_effect(&iff.then_block, t);
                let els = match &iff.else_arm {
                    Some(HirElse::Block(b)) => self.block_effect(b, t),
                    Some(HirElse::ElseIf(inner)) => self.stmt_effect(inner, t),
                    None => SizeEffect::AtLeast(0),
                };
                cond.then(then.meet(els))
            }
            HirStmtKind::While(w) => self
                .expr_effect(&w.condition, t)
                .then(self.block_effect(&w.body, t).loop_of()),
            // The body runs at least once, then the loop tail.
            HirStmtKind::DoWhile(dw) => self
                .block_effect(&dw.body, t)
                .then(self.expr_effect(&dw.condition, t))
                .then(self.block_effect(&dw.body, t).loop_of()),
            HirStmtKind::ForLoop(fl) => {
                let init = match &fl.init {
                    Some(i) => self.stmt_effect(i, t),
                    None => SizeEffect::AtLeast(0),
                };
                init.then(self.block_effect(&fl.body, t).loop_of())
            }
            HirStmtKind::ForOf(fo) => self
                .expr_effect(&fo.iterable, t)
                .then(self.block_effect(&fo.body, t).loop_of()),
            HirStmtKind::Return(r) => match r {
                Some(e) => self.expr_effect(e, t),
                None => SizeEffect::AtLeast(0),
            },
            HirStmtKind::Expression(e) => self.expr_effect(e, t),
            HirStmtKind::VariableDecl(v) => match &v.init {
                Some(e) => self.expr_effect(e, t),
                None => SizeEffect::AtLeast(0),
            },
            // A `break`/`continue`, a compiler-inserted cleanup (`FreeArray` /
            // `DropArray` / `StackDtor` / …), or a block-bearing kind
            // (try/catch, synchronized, defer) cannot be placed on a definite
            // append path, so each contributes only its conservative nested
            // summary: `AtLeast(0)` unless its subtree can shrink the tracked
            // container (a store to its size field or a shrinking call), which
            // fails closed to `Unknown`. Descent is delegated to the canonical
            // walker, so a mutating call hidden in a `defer` / `catch` is never
            // missed.
            HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::TryResources(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {
                let mut scan = NestedScan {
                    ctx: self,
                    t,
                    shrinks: false,
                };
                walk_hir_stmt(&mut scan, s);
                if scan.shrinks {
                    SizeEffect::Unknown
                } else {
                    SizeEffect::AtLeast(0)
                }
            }
        }
    }

    /// The size-effect of an expression **evaluated in a position that
    /// definitely executes** (a statement expression, a `return` value). A
    /// top-level tracked-field store or call is the only definite mutation; its
    /// argument / nested sub-expressions are summarised by [`Self::nested`]
    /// (which caps a conditionally-reachable mutation to a sound lower bound).
    fn expr_effect(&mut self, e: &HirExpr, t: &TrackedBinding) -> SizeEffect {
        if let HirExprKind::Assign(a) = &e.kind {
            if let Some(delta) = self.tracked_field_store_delta(a, t) {
                // The RHS of a recognised `self.F = self.F + lit` store is
                // call-free; still fold it defensively for a general store.
                return self.nested(&a.value, t).then(delta);
            }
            if rebinds_tracked(e, t) {
                return SizeEffect::Unknown;
            }
        }
        if let HirExprKind::Call(c) = &e.kind {
            // The call definitely executes; its arguments (nested, evaluated
            // first) fold conservatively.
            let mut acc = SizeEffect::AtLeast(0);
            for arg in &c.args {
                acc = acc.then(self.nested(arg, t));
            }
            return acc.then(self.call_effect(c, t));
        }
        if let HirExprKind::Cast(c) = &e.kind {
            return self.expr_effect(&c.expr, t);
        }
        // Not itself a definite mutation — its subtree contributes only its
        // conservative nested summary.
        self.nested(e, t)
    }

    /// A **sound lower bound** on the effect of an expression that may or may not
    /// be fully evaluated (an operand, a condition, a branch of a ternary): a
    /// nested mutation cannot be guaranteed to run, so a possible *append*
    /// contributes `AtLeast(0)` and a possible *shrink / unknown* contributes
    /// `Unknown`. Concretely `AtLeast(0)` unless the subtree can shrink the
    /// tracked container, in which case `Unknown`. Exhaustive — the whole subtree
    /// is walked by [`axle_hir::visitor`], so no hidden shrinking call is missed
    /// (a nested tracked-field store or a call whose resolved effect is not
    /// provably non-shrinking flips the result to `Unknown`).
    fn nested(&mut self, e: &HirExpr, t: &TrackedBinding) -> SizeEffect {
        let mut scan = NestedScan {
            ctx: self,
            t,
            shrinks: false,
        };
        scan.visit_expr(e);
        if scan.shrinks {
            SizeEffect::Unknown
        } else {
            SizeEffect::AtLeast(0)
        }
    }

    /// The effect of a call **that definitely executes** on the tracked binding:
    /// the callee's effect when the tracked binding is its receiver / an
    /// argument, met across every position the binding flows into. An
    /// unresolved callee that receives the binding is `Unknown` (fail closed).
    fn call_effect(&mut self, c: &HirCallExpr, t: &TrackedBinding) -> SizeEffect {
        let Some(callee) = call_fid(c, self.table) else {
            return if c.args.iter().any(|a| is_tracked(a, t)) {
                SizeEffect::Unknown
            } else {
                SizeEffect::AtLeast(0)
            };
        };
        let mut acc = SizeEffect::AtLeast(0);
        for (i, arg) in c.args.iter().enumerate() {
            if is_tracked(arg, t) {
                acc = acc.then(self.effect_of(callee, i));
            }
        }
        acc
    }

    /// `Some(delta)` when `a` stores to the tracked binding's size field:
    /// `self.<field> = self.<field> + k` (`k ≥ 0` literal) ⟹ `AtLeast(k)`; any
    /// other RHS (`= 0`, `= self.<field> - 1`, `= q`) ⟹ `Unknown`. `None` when
    /// the store is to a different lvalue.
    fn tracked_field_store_delta(
        &self,
        a: &axle_hir::HirAssignExpr,
        t: &TrackedBinding,
    ) -> Option<SizeEffect> {
        let HirLValue::Field {
            receiver, index, ..
        } = &a.target
        else {
            return None;
        };
        if *index != t.field || !is_tracked(receiver, t) {
            return None;
        }
        // `self.<field> = self.<field> + k`, k ≥ 0 literal.
        if let HirExprKind::ArithBinary(b) = &a.value.kind {
            if matches!(b.op, ArithOp::Add) {
                let base_is_field = matches!(&b.lhs.kind, HirExprKind::Field(f)
                    if f.index == t.field && is_tracked(&f.receiver, t));
                if base_is_field {
                    if let HirExprKind::IntLiteral(k) = &b.rhs.kind {
                        if *k >= 0 {
                            return Some(SizeEffect::AtLeast(*k));
                        }
                    }
                }
            }
        }
        Some(SizeEffect::Unknown)
    }
}

/// An exhaustive subtree scan that flips `shrinks` when the tracked container
/// can lose size on some path inside `e` — a store to its size field, a rebind
/// of it, or a call whose resolved effect on it is not provably non-shrinking.
/// A nested *append* (a non-shrinking call) does not flip it: a
/// conditionally-reachable append contributes nothing to the sound lower bound.
struct NestedScan<'a, 'b> {
    ctx: &'a mut Ctx<'b>,
    t: &'a TrackedBinding,
    shrinks: bool,
}

impl HirVisit for NestedScan<'_, '_> {
    fn visit_expr(&mut self, e: &HirExpr) {
        if self.shrinks {
            return;
        }
        if let HirExprKind::Assign(a) = &e.kind {
            if self.ctx.tracked_field_store_delta(a, self.t).is_some() || rebinds_tracked(e, self.t)
            {
                self.shrinks = true;
                return;
            }
        }
        if let HirExprKind::Call(c) = &e.kind {
            if !self.ctx.call_effect(c, self.t).is_non_shrinking() {
                self.shrinks = true;
                return;
            }
        }
        walk_hir_expr(self, e);
    }
}

/// The binding a size-effect is tracked on: parameter position + the size field
/// of its class. `param == 0` also matches a `SelfExpr` receiver.
struct TrackedBinding {
    param: usize,
    field: u32,
}

/// `true` when `e` reads the tracked binding (`SelfExpr` when `param == 0`, or
/// the matching `Param`).
fn is_tracked(e: &HirExpr, t: &TrackedBinding) -> bool {
    match &e.kind {
        HirExprKind::SelfExpr => t.param == 0,
        HirExprKind::Param(p) => p.0 as usize == t.param,
        _ => false,
    }
}

/// `true` when `e` reassigns the tracked binding to a new object (`Param(p) = …`
/// with `p` the tracked param) — a store that makes the size summary meaningless.
fn rebinds_tracked(e: &HirExpr, t: &TrackedBinding) -> bool {
    let HirExprKind::Assign(a) = &e.kind else {
        return false;
    };
    match &a.target {
        HirLValue::Param(p) => p.0 as usize == t.param,
        _ => false,
    }
}

/// The direct `FunctionId` a call resolves to — a free function, or a method via
/// the monomorphised method table.
fn call_fid(c: &HirCallExpr, table: &MethodTable) -> Option<FunctionId> {
    if let HirCallTarget::Function(fid) = &c.target {
        Some(*fid)
    } else if let HirCallTarget::Method { class, method } = &c.target {
        table.get(&(*class, *method)).copied()
    } else {
        None
    }
}
