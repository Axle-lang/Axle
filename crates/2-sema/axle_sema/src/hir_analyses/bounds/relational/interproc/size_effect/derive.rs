//! The recursive size-effect derivation — the flow-sensitive walk of a
//! function body computing its [`SizeEffect`] on a tracked container
//! parameter, resolving callee effects through the cycle-guarded memo. Kept
//! apart from the module's public interface so each file stays within the
//! production-line cap.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    ArithOp, CalleeWrites, CompoundOp, ExprWrite, FieldSlot, FunctionId, HirBlock, HirCallExpr,
    HirElse, HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind, IncDecOp, TypeId,
};

use axle_hir_facts::call::writes;

use super::SizeEffect;
use crate::hir_analyses::relational::domain::ty_facts::class_of;
use crate::hir_analyses::relational::methods::MethodTable;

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
        let tracked = TrackedBinding {
            param,
            size: FieldSlot {
                origin: class,
                index: field,
            },
            program: self.program,
        };
        self.block_effect(&f.body, &tracked)
    }

    /// The size-effect of a block on the tracked binding — the sequential
    /// composition of its statements' effects.
    fn block_effect(&mut self, b: &HirBlock, t: &TrackedBinding<'_>) -> SizeEffect {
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
    fn stmt_effect(&mut self, s: &HirStmt, t: &TrackedBinding<'_>) -> SizeEffect {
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
            // A `break`/`continue`, a cleanup, or a block-bearing kind cannot sit on a
            // definite append path, so it contributes a conservative nested summary —
            // `AtLeast(0)`, or `Unknown` if its subtree can shrink — via the walker.
            HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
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
    fn expr_effect(&mut self, e: &HirExpr, t: &TrackedBinding<'_>) -> SizeEffect {
        if let Some(store) = store_effect(e, t) {
            // The operands run first, and only their conservative summary is
            // known; the store itself is the definite mutation.
            let mut operands = SizeEffect::AtLeast(0);
            for operand in store_operands(e) {
                operands = operands.then(self.nested(operand, t));
            }
            return operands.then(store);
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
    fn nested(&mut self, e: &HirExpr, t: &TrackedBinding<'_>) -> SizeEffect {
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

    /// The effect of a call **that definitely executes** on the tracked binding.
    ///
    /// A callee handed the binding answers with its own effect on that
    /// position, met across every position the binding flows into; its body is
    /// walked under the same store rule, so a store it makes through another
    /// name reads `Unknown` there. A callee not handed the binding may still
    /// reach the object through an alias, a field path or a capture: only its
    /// write summary can clear it, by storing no field at the size's index. An
    /// unresolved callee handed the binding is `Unknown` (fail closed).
    fn call_effect(&mut self, c: &HirCallExpr, t: &TrackedBinding<'_>) -> SizeEffect {
        let handed = c.args.iter().any(|a| is_tracked(a, t));
        let Some(callee) = self.table.callee(c) else {
            return match handed {
                true => SizeEffect::Unknown,
                false => t.unhanded(&writes::at_call_without_a_body(&c.target)),
            };
        };
        if !handed {
            return t.unhanded(&self.program.function(callee).writes_when_called);
        }
        let mut acc = SizeEffect::AtLeast(0);
        for (i, arg) in c.args.iter().enumerate() {
            if is_tracked(arg, t) {
                acc = acc.then(self.effect_of(callee, i));
            }
        }
        acc
    }
}

/// An exhaustive subtree scan that flips `shrinks` when the tracked container
/// can lose size on some path inside `e` — a store to its size field, a rebind
/// of it, or a call whose resolved effect on it is not provably non-shrinking.
/// A nested *append* (a non-shrinking call) does not flip it: a
/// conditionally-reachable append contributes nothing to the sound lower bound.
struct NestedScan<'a, 'b, 'p> {
    ctx: &'a mut Ctx<'b>,
    t: &'a TrackedBinding<'p>,
    shrinks: bool,
}

impl HirVisit for NestedScan<'_, '_, '_> {
    fn visit_expr(&mut self, e: &HirExpr) {
        if self.shrinks {
            return;
        }
        // A store that may reach the size is not guaranteed to run here, so
        // even an append cannot be counted on.
        if store_effect(e, self.t).is_some() {
            self.shrinks = true;
            return;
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
struct TrackedBinding<'p> {
    param: usize,
    /// The size field, typed against the tracked parameter's class.
    size: FieldSlot,
    /// The program that says which classes may name the same object.
    program: &'p HirProgram,
}

impl TrackedBinding<'_> {
    /// Whether a store into `slot` may change the tracked size: it fills the
    /// size's index, typed against a class that may be the tracked object's
    /// (the same class, a base it inherits the field from, or a subclass).
    fn reaches(&self, slot: FieldSlot) -> bool {
        slot.index == self.size.index
            && self
                .program
                .may_be_one_object(slot.origin, self.size.origin)
    }

    /// The effect of a call not handed the binding, from what it may write: it
    /// leaves the size alone only if none of its stores can reach it.
    fn unhanded(&self, writes: &CalleeWrites) -> SizeEffect {
        match writes.stored_slots() {
            Some(slots) if slots.iter().all(|slot| !self.reaches(*slot)) => SizeEffect::AtLeast(0),
            Some(_) | None => SizeEffect::Unknown,
        }
    }
}

/// `true` when `e` reads the tracked binding (`SelfExpr` when `param == 0`, or
/// the matching `Param`).
fn is_tracked(e: &HirExpr, t: &TrackedBinding<'_>) -> bool {
    match &e.kind {
        HirExprKind::SelfExpr => t.param == 0,
        HirExprKind::Param(p) => p.0 as usize == t.param,
        _ => false,
    }
}

/// What `e` does to the tracked size when it is a store that can reach it, and
/// `None` for any other expression.
///
/// A store into the size's field is told apart by its index, not by the name
/// it is spelled through: only the tracked binding itself proves the object,
/// so a store through a local alias, another parameter or a field path may be
/// the same object and reads `Unknown`. A store through a pointer, the address
/// of the size field, and a rebind of the tracked binding read `Unknown` too.
fn store_effect(e: &HirExpr, t: &TrackedBinding<'_>) -> Option<SizeEffect> {
    match e.kind.write()? {
        ExprWrite::Place(HirLValue::Field {
            receiver,
            index,
            origin,
            ..
        }) if t.reaches(FieldSlot {
            origin: *origin,
            index: *index,
        }) =>
        {
            match is_tracked(receiver, t) {
                true => Some(growth_of(e, t).map_or(SizeEffect::Unknown, SizeEffect::AtLeast)),
                false => Some(SizeEffect::Unknown),
            }
        }
        ExprWrite::Place(HirLValue::Param(p)) if p.0 as usize == t.param => {
            Some(SizeEffect::Unknown)
        }
        ExprWrite::Place(HirLValue::Deref(_)) => Some(SizeEffect::Unknown),
        ExprWrite::Place(
            HirLValue::Field { .. }
            | HirLValue::Local(_)
            | HirLValue::Param(_)
            | HirLValue::Index { .. }
            | HirLValue::Error,
        ) => None,
        ExprWrite::AddrOf(inner) => {
            let reaches_the_size = is_tracked(inner, t)
                || matches!(&inner.kind, HirExprKind::Field(f) if t.reaches(f.slot()));
            reaches_the_size.then_some(SizeEffect::Unknown)
        }
    }
}

/// The literal growth a store into the tracked size makes on itself:
/// `self.F = self.F + k`, `self.F += k` (`k >= 0`), or `self.F++`. `None` for
/// any other store, which may shrink it.
fn growth_of(e: &HirExpr, t: &TrackedBinding<'_>) -> Option<i128> {
    let non_negative_literal = |v: &HirExpr| match &v.kind {
        HirExprKind::IntLiteral(k) if *k >= 0 => Some(*k),
        _ => None,
    };
    match &e.kind {
        HirExprKind::Assign(a) => {
            let HirExprKind::ArithBinary(b) = &a.value.kind else {
                return None;
            };
            let reads_the_size = matches!(&b.lhs.kind, HirExprKind::Field(f)
                if f.index == t.size.index && is_tracked(&f.receiver, t));
            match (b.op, reads_the_size) {
                (ArithOp::Add, true) => non_negative_literal(&b.rhs),
                _ => None,
            }
        }
        HirExprKind::Compound(c) => match c.op {
            CompoundOp::Arith(ArithOp::Add) => non_negative_literal(&c.value),
            CompoundOp::Arith(_) | CompoundOp::Bit(_) => None,
        },
        HirExprKind::IncDec(d) => match d.op {
            IncDecOp::PreInc | IncDecOp::PostInc => Some(1),
            IncDecOp::PreDec | IncDecOp::PostDec => None,
        },
        _ => None,
    }
}

/// The operands a store evaluates before it writes: the receiver of its place
/// and its value. They run on the definite path but are summarised
/// conservatively, like any other subtree.
fn store_operands(e: &HirExpr) -> Vec<&HirExpr> {
    let (target, value) = match &e.kind {
        HirExprKind::Assign(a) => (&a.target, Some(a.value.as_ref())),
        HirExprKind::Compound(c) => (&c.target, Some(c.value.as_ref())),
        HirExprKind::IncDec(d) => (&d.target, None),
        _ => return Vec::new(),
    };
    let receiver = match target {
        HirLValue::Field { receiver, .. }
        | HirLValue::Deref(receiver)
        | HirLValue::Index { receiver, .. } => Some(receiver.as_ref()),
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => None,
    };
    receiver.into_iter().chain(value).collect()
}
