//! The write channel of conditional-fault elision — the `throw`-guarded (or
//! silently `return`-guarded) counterpart of the read channel in
//! `recognise` / `lower` modules.
//!
//! A *bounded write* `recv.set(i, v)` faults (`throw`s `IndexOutOfBounds`, or
//! returns `false` without writing) on an out-of-range index and otherwise stores
//! `v` into `self.<data>[i]`. In a
//! statement context (its result discarded), a call whose fault this pass
//! discharges (`0 <= i < recv.<F>`) is retargeted to the raw unchecked store —
//! the same proof the read channel uses, applied to the store instead of the
//! read. Recognised only when the whole non-fault tail is a single direct
//! `self.<D>[i] = v` store, so it can be spliced verbatim.

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    refresh_subtree_ids, ArithOp, BoundsCheckPolicy, FunctionId, HirAccessor, HirArithBinary,
    HirBlock, HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind, LocalId, ParamId,
};

use axle_sema_kernel::dataflow::iterate_to_fixpoint;

use super::lower::{LenGuard, Lower};
use super::recognise::{mentions_local, BoundSpec};
use super::splice::substitute;
use crate::hir_analyses::relational::domain::decompose::self_field;
use crate::hir_analyses::relational::domain::ty_facts::int_bits;

/// A recognised *bounded write* accessor — `throw`s (or returns a constant) on an
/// out-of-range index, else stores `value` into `self.<data>[index]` and nothing
/// else.
#[derive(Clone)]
pub(super) struct BoundedWrite {
    pub(super) bound: BoundSpec,
    /// The store `self.<data>[index] = value` (an `Assign` expression), spliced
    /// at the call site with the actuals substituted and its index-check set to
    /// `Elided`. References only `self` / parameters.
    pub(super) store: HirExpr,
    /// The stored element type is an ownership-free scalar (the retarget gate —
    /// an unchecked store of an owned value could leak the overwritten element).
    pub(super) elem_scalar: bool,
}

/// Index the program's stamped bounded-write accessors by function, adding the
/// type facts the retarget gates on — the index parameter's width and whether
/// the stored element is an ownership-free scalar. Both are read off the
/// function's own parameters rather than carried on the stamp: a fact the node
/// already holds, copied elsewhere, is a fact that can drift.
pub(super) fn bounded_writes(program: &HirProgram) -> HashMap<FunctionId, BoundedWrite> {
    let mut out = HashMap::new();
    for f in program.iter_user_functions() {
        // A bounded write stores `self.<D>[i]` — a receiver-less function has no
        // `self`, so its `Param(0)` is not one.
        if f.receiver_param().is_none() {
            continue;
        }
        let Some(class) = f.kind.class() else {
            continue;
        };
        let Some(HirAccessor::BoundedWrite {
            index_param,
            value_param,
            bound_field,
            store,
        }) = &f.accessor
        else {
            continue;
        };
        let (index_param, value_param) = (*index_param as usize, *value_param as usize);
        let Some(index_bits) = f.params.get(index_param).and_then(|p| int_bits(&p.ty)) else {
            continue;
        };
        out.insert(
            f.id,
            BoundedWrite {
                bound: BoundSpec {
                    class,
                    length_field: *bound_field,
                    index_bits,
                    index_param,
                },
                store: (**store).clone(),
                elem_scalar: f
                    .params
                    .get(value_param)
                    .is_some_and(|p| p.ty.is_value_primitive()),
            },
        );
    }
    out
}

/// When `body`'s non-fault tail performs exactly one store `self.<D>[i] = Param(vp)`
/// and nothing else observable, the `(store expression, vp)` with every local
/// substituted away.
///
/// # Why the tail is more than one statement
///
/// A real container's setter does not read as a single store. `ArrayList.set`
/// binds the slot, reads the previous element, stores, and returns the previous
/// value:
///
/// ```text
/// let slot : i64 = index as i64;
/// unsafe {
///     let previous : T = getUnchecked(self.data, slot);
///     setUnchecked(self.data, slot, value);
///     return previous;
/// }
/// ```
///
/// Every part of that is still *one store*: `setUnchecked` already lowers to an
/// `Assign` through an `Elided`-guard index, the bindings are pure reads, and the
/// returned value is discarded at a statement-context call. Demanding a literally
/// single statement would match only a hand-written `fn set(…) : void` doing
/// `self.data[i] = v`, and no stdlib container is written that way.
///
/// # What is accepted, and why each part is safe
///
/// - **Leading `let` bindings** whose initialiser is pure and names only `self` /
///   parameters / earlier such bindings. Their definitions are substituted into
///   the store, so nothing local survives to dangle when the store is spliced at
///   a call site (`slot` becomes `index as i64`).
/// - **One plain or `unsafe` block** wrapping the rest.
/// - **A trailing `return` of a pure expression**, dropped: the write channel
///   retargets only a *statement-context* call, where the result is discarded.
///   A `return` of anything effectful would be a second effect and is rejected.
///
/// Rejected: two stores, a store whose value is not a bare parameter, a branchy
/// tail, or any residual local after substitution.
pub(crate) fn single_index_store(
    body: &HirBlock,
    recv: Option<ParamId>,
) -> Option<(HirExpr, usize)> {
    let mut tail = TailScan::default();
    tail.scan(body.stmts.get(1..)?, body.result.as_deref())?;
    let mut store = tail.store?;

    // Substitute the bindings away, innermost first, so a chain
    // (`slot = index as i64`, `k = slot`) resolves in one pass.
    inline_locals(&mut store, &tail.lets);

    let HirExprKind::Assign(a) = &store.kind else {
        return None;
    };
    let HirLValue::Index { receiver, idx, .. } = &a.target else {
        return None;
    };
    // The store target must be `self.<D>[..]`, and after substitution neither the
    // receiver nor the index may still name a local — one would dangle at the
    // call site.
    if self_field(receiver, recv).is_none() || mentions_local(receiver) || mentions_local(idx) {
        return None;
    }
    let HirExprKind::Param(vp) = &a.value.kind else {
        return None;
    };
    Some((store.clone(), vp.0 as usize))
}

/// A straight-line accessor tail read left to right: the pure `let` bindings it
/// makes and the single store it performs.
///
/// Reading stops with `None` the moment anything else observable appears — a
/// second store, a branch, an effectful call, a `return` of a non-pure value, or
/// anything after a `return` (a store behind it never runs, so splicing it would
/// invent a write the accessor does not perform). `returned` carries that across
/// nested blocks.
#[derive(Default)]
struct TailScan {
    lets: HashMap<LocalId, HirExpr>,
    store: Option<HirExpr>,
    returned: bool,
}

impl TailScan {
    fn scan(&mut self, stmts: &[HirStmt], result: Option<&HirExpr>) -> Option<()> {
        for stmt in stmts {
            if self.returned {
                return None;
            }
            self.scan_stmt(stmt)?;
        }
        match result {
            Some(e) => self.scan_result(e),
            None => Some(()),
        }
    }

    fn scan_stmt(&mut self, stmt: &HirStmt) -> Option<()> {
        match &stmt.kind {
            HirStmtKind::Block(b) => self.scan(&b.stmts, b.result.as_deref()),
            HirStmtKind::VariableDecl(d) => {
                let init = d.init.as_ref().filter(|init| is_pure(init))?;
                self.lets.insert(d.local, init.clone());
                Some(())
            }
            HirStmtKind::Expression(e) if matches!(&e.kind, HirExprKind::Assign(_)) => {
                self.record_store(e)
            }
            // The retarget applies in statement context, where the result is
            // discarded — so a pure returned value is dead and may be dropped.
            HirStmtKind::Return(Some(e)) if is_pure(e) => {
                self.returned = true;
                Some(())
            }
            HirStmtKind::Return(None) => {
                self.returned = true;
                Some(())
            }
            _ => None,
        }
    }

    fn scan_result(&mut self, e: &HirExpr) -> Option<()> {
        if self.returned {
            return None;
        }
        if matches!(&e.kind, HirExprKind::Assign(_)) {
            self.record_store(e)
        } else {
            is_pure(e).then_some(())
        }
    }

    /// A second store is a second effect.
    fn record_store(&mut self, e: &HirExpr) -> Option<()> {
        match self.store.replace(e.clone()) {
            Some(_) => None,
            None => Some(()),
        }
    }
}

/// Replace every `Local(l)` by its recorded definition, repeatedly, so a chain of
/// bindings collapses.
///
/// The convergence loop and its budget are the kernel's
/// ([`iterate_to_fixpoint`]); the state is the running count of substitution
/// rounds, so a round that changes nothing leaves it equal and *is* the
/// fixpoint. The cap is one round per binding plus one, which no chain of
/// distinct bindings can outrun — a self-referential definition, impossible
/// here, would be what exhausts it.
///
/// **A cap exhausted without convergence is not a failure to react to.** The
/// expression keeps whatever `Local`s remain unsubstituted, and the caller reads
/// a residual `Local` as a term it cannot resolve — the same reading it gives a
/// binding that was never recorded. Nothing downstream treats a partially
/// inlined tree as a proof, so the outcome flag is deliberately not consulted.
fn inline_locals(e: &mut HirExpr, lets: &HashMap<LocalId, HirExpr>) {
    // A `lets` table with more than `u32::MAX` bindings cannot arise from a
    // function body, and the saturation errs generously anyway: too large a cap
    // costs rounds that substitute nothing, while too small a one leaves a
    // `Local` standing and the retarget declines. Neither drops a guard.
    let cap = u32::try_from(lets.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1);
    iterate_to_fixpoint(0usize, cap, |&rounds| {
        let mut pass = InlineLocals {
            lets,
            changed: false,
        };
        pass.visit_expr(e);
        if pass.changed {
            rounds + 1
        } else {
            rounds
        }
    });
}

/// One substitution pass over an expression tree: every `Local(l)` with a
/// recorded definition becomes that definition, keeping the original node's id
/// and type so the spliced tree stays well-formed.
struct InlineLocals<'a> {
    lets: &'a HashMap<LocalId, HirExpr>,
    changed: bool,
}

impl HirVisitMut for InlineLocals<'_> {
    fn visit_expr(&mut self, e: &mut HirExpr) {
        if let HirExprKind::Local(l) = &e.kind {
            if let Some(def) = self.lets.get(l) {
                let (id, ty) = (e.id, e.ty.clone());
                *e = def.clone();
                e.id = id;
                e.ty = ty;
                self.changed = true;
                // Descend into what was just spliced in, so a chained binding
                // resolves within this same pass where possible.
            }
        }
        walk_hir_expr_mut(self, e);
    }
}

/// A conservative purity test: an expression that reads and computes but neither
/// writes, nor calls, nor can trap — dropping one must lose no observable effect.
///
/// Deliberately a whitelist. Dropping a discarded `return` value, or inlining a
/// binding into the store, is only safe when the expression has no effect of its
/// own — so an unrecognised node must read as impure, never as pure. A trap is an
/// effect: a division whose guard is still emitted, and an index read whose
/// bounds check is still emitted, both read as impure.
fn is_pure(e: &HirExpr) -> bool {
    match &e.kind {
        HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::SelfExpr
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::IntLiteral(_) => true,
        HirExprKind::Cast(c) => is_pure(&c.expr),
        HirExprKind::Field(f) => is_pure(&f.receiver),
        // An index read with no emitted bounds check is the `getUnchecked` a
        // container's setter uses for its previous-value return: a plain load.
        HirExprKind::Index(i) => {
            !matches!(i.check, BoundsCheckPolicy::Checked)
                && is_pure(&i.receiver)
                && is_pure(&i.idx)
        }
        HirExprKind::ArithBinary(b) => {
            !can_trap_on_divisor(b) && is_pure(&b.lhs) && is_pure(&b.rhs)
        }
        HirExprKind::CmpBinary(b) => is_pure(&b.lhs) && is_pure(&b.rhs),
        HirExprKind::BitBinary(b) => is_pure(&b.lhs) && is_pure(&b.rhs),
        _ => false,
    }
}

/// `true` for a `/` or `%` whose zero-divisor or overflow guard is still emitted.
fn can_trap_on_divisor(b: &HirArithBinary) -> bool {
    if !matches!(b.op, ArithOp::Div | ArithOp::Mod) {
        return false;
    }
    let guard = *b.div_facts().guard;
    guard.needs_zero_guard() || guard.needs_overflow_guard()
}

impl Lower<'_> {
    /// If `e` is a **statement-context** `recv.set(i, v)` call whose out-of-range
    /// fault this proof discharges, return the spliced raw unchecked store
    /// `recv.<data>[i] = v` (its index-check `Elided`). Only a discarded-result
    /// set is retargeted — a `let x = recv.set(i, v)` or `if (!recv.set(i, v))`
    /// whose result (the previous element, or the success flag) is used keeps the
    /// call, since the raw store yields no such value.
    ///
    /// For a scalar element the accessor's non-fault path *is* the store — it
    /// releases and retains nothing — so the splice is the whole call. An owned
    /// element is refused above: the checked path reclaims the overwritten one.
    ///
    /// The proof is run on the guards the call's **arguments** leave standing,
    /// not on the raw incoming set: the arguments are evaluated before the store,
    /// so one that mutates before it would invalidate the bound the guard states.
    pub(super) fn try_retarget_set(&mut self, e: &HirExpr, guards: &[LenGuard]) -> Option<HirExpr> {
        let HirExprKind::Call(c) = &e.kind else {
            return None;
        };
        let fid = self.program.table.callee(c)?;
        let write = self.program.writes.get(&fid)?;
        // An owned element store must keep the checked path — an unchecked store
        // would drop the overwritten element without reclaiming it.
        if !write.elem_scalar {
            return None;
        }
        let recv = c.args.first()?;
        let idx = c.args.get(write.bound.index_param)?;
        // The arguments are evaluated before the store, so an effect in one must
        // not outlive the guard the proof rests on. The receiver and index are
        // bare bindings the proof already reduces (`binding` / `idx_binding`), so
        // only the value — or any further argument — can carry one: `set(i, f())`
        // whose `f()` shrinks the container would otherwise store past the stale
        // `i < recv.len()` the guard established.
        let mut arg_guards = guards.to_vec();
        for arg in &c.args {
            self.retain_surviving_expr(&mut arg_guards, arg);
        }
        if !self.discharged(e.id, recv, idx, &write.bound, &arg_guards) {
            return None;
        }
        // Splice `self.<data>[index] = value` with `self ↦ recv`, `Param(p) ↦
        // args[p]`, and elide its index bounds-check.
        let mut store = write.store.clone();
        substitute(&mut store, recv, &c.args);
        if let HirExprKind::Assign(a) = &mut store.kind {
            if let HirLValue::Index { check, .. } = &mut a.target {
                *check = BoundsCheckPolicy::Elided;
            }
        }
        refresh_subtree_ids(&mut store, self.ids);
        Some(store)
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, DivFacts, DivGuard, HirIndexExpr, HirLenSource, HirNodeId, HirType,
        IndexSignedness, ParamId, PassId, Reason, ScalarSignedness, Stamped,
    };

    use super::*;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)))
    }

    /// A chain `c = b`, `b = a`, `a = 7` collapses all the way to the literal.
    ///
    /// The guard on the round budget: the substitution must be repeated until
    /// nothing changes, not applied once. Reddens on a cap that stops early —
    /// the expression keeps a `Local` the discharge cannot resolve, and the
    /// retarget it feeds silently stops firing rather than firing wrongly.
    #[test]
    fn test_inline_locals_collapses_a_three_link_binding_chain() {
        let mut lets: HashMap<LocalId, HirExpr> = HashMap::new();
        lets.insert(LocalId::new(3), local(2));
        lets.insert(LocalId::new(2), local(1));
        lets.insert(LocalId::new(1), expr(HirExprKind::IntLiteral(7)));

        let mut e = local(3);
        inline_locals(&mut e, &lets);
        assert!(
            matches!(&e.kind, HirExprKind::IntLiteral(7)),
            "a three-link chain must collapse to its literal, got {:?}",
            e.kind
        );
    }

    /// A binding nothing records is left alone — the substitution is driven by
    /// the recorded definitions, and an unknown local stays an unknown local.
    #[test]
    fn test_inline_locals_leaves_an_unrecorded_local_untouched() {
        let lets: HashMap<LocalId, HirExpr> = HashMap::new();
        let mut e = local(4);
        inline_locals(&mut e, &lets);
        assert!(matches!(&e.kind, HirExprKind::Local(l) if l.0 == 4));
    }

    fn param(id: u32) -> HirExpr {
        expr(HirExprKind::Param(ParamId::new(id)))
    }

    fn division(op: ArithOp, guard: DivGuard) -> HirExpr {
        let facts = DivFacts {
            guard: Stamped::new(guard, PassId::DivGuard, Reason::ProvenPositiveDivisorRange),
            ..DivFacts::default()
        };
        expr(HirExprKind::ArithBinary(HirArithBinary {
            op,
            lhs: Box::new(param(1)),
            rhs: Box::new(param(2)),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::default(),
            div: Some(Box::new(facts)),
            exactness: Default::default(),
        }))
    }

    fn index_read(check: BoundsCheckPolicy) -> HirExpr {
        expr(HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(param(1)),
            idx: Box::new(param(2)),
            idx_signedness: IndexSignedness::default(),
            check,
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }))
    }

    /// A dropped `return a / b` would lose the divide-by-zero trap, so a division
    /// whose guard is still emitted is not pure; one proven positive is.
    #[test]
    fn test_is_pure_refuses_a_division_that_still_traps() {
        assert!(!is_pure(&division(ArithOp::Div, DivGuard::Checked)));
        assert!(!is_pure(&division(ArithOp::Mod, DivGuard::Checked)));
        assert!(is_pure(&division(
            ArithOp::Div,
            DivGuard::ProvenPositiveDivisor
        )));
        assert!(is_pure(&expr(HirExprKind::IntLiteral(1))));
    }

    /// A bounds-checked read can trap, so dropping its result drops the trap;
    /// the unchecked forms are plain loads.
    #[test]
    fn test_is_pure_refuses_a_checked_index_read() {
        assert!(!is_pure(&index_read(BoundsCheckPolicy::Checked)));
        assert!(is_pure(&index_read(BoundsCheckPolicy::Elided)));
        assert!(is_pure(&index_read(BoundsCheckPolicy::Waived)));
    }
}
