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

use axle_hir_core::ids::{FunctionId, LocalId, ParamId};
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::verdict::BoundsCheckPolicy;

use axle_hir::build::refresh_subtree_ids;
use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirAccessor, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use axle_sema_kernel::dataflow::iterate_to_fixpoint;

use super::lower::{LenGuard, Lower};
use super::recognise::BoundSpec;
use super::splice::substitute;
use crate::hir_analyses::relational::domain::decompose::self_field;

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
/// the stored element is an ownership-free scalar.
///
/// Both are read off the function's own parameters rather than carried on the
/// stamp: a fact the node already holds, copied elsewhere, is a fact that can
/// drift.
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
        let (index_param, value_param) = (index_param.index(), value_param.index());
        let Some(index_bits) = f.params.get(index_param).and_then(|p| p.ty.int_bit_width()) else {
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
/// `Assign` through an `Elided`-guard index, the bindings are pure reads, and
/// the returned value is discarded at a statement-context call.
///
/// Demanding a literally single statement would match only a hand-written `fn
/// set(…) : void` doing `self.data[i] = v`, and no stdlib container is written
/// that way.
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
    if self_field(receiver, recv).is_none() || receiver.reads_a_local() || idx.reads_a_local() {
        return None;
    }
    let HirExprKind::Param(vp) = &a.value.kind else {
        return None;
    };
    Some((store.clone(), vp.index()))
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
                let init = d.init.as_ref().filter(|init| can_be_dropped(init))?;
                self.lets.insert(d.local, init.clone());
                Some(())
            }
            HirStmtKind::Expression(e) if matches!(&e.kind, HirExprKind::Assign(_)) => {
                self.record_store(e)
            }
            // The retarget applies in statement context, where the result is
            // discarded — so a pure returned value is dead and may be dropped.
            HirStmtKind::Return(Some(e)) if can_be_dropped(e) => {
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
            can_be_dropped(e).then_some(())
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
/// fixpoint.
///
/// The cap is one round per binding plus one, which no chain of
/// distinct bindings can outrun — a self-referential definition, impossible
/// here, would be what exhausts it.
///
/// **A cap exhausted without convergence is not a failure to react to.** The
/// expression keeps whatever `Local`s remain unsubstituted, and the caller
/// reads a residual `Local` as a term it cannot resolve — the same reading it
/// gives a binding that was never recorded.
///
/// Nothing downstream treats a partially inlined tree as a proof, so the
/// outcome flag is deliberately not consulted.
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
            }
        }
        // Also descends into a definition just spliced in, so a chained binding
        // resolves within this same pass where possible.
        walk_hir_expr_mut(self, e);
    }
}

/// `true` when `e` reads and computes but neither writes, nor calls, nor can
/// trap: dropping it loses no observable effect.
///
/// Deliberately a whitelist. Dropping a discarded `return` value, or inlining a
/// binding into the store, is only safe when the expression has no effect of
/// its own — so an unrecognised node is one to keep.
///
/// A trap is an effect: a division whose guard is still emitted, and an index
/// read whose bounds check is still emitted, are both kept.
fn can_be_dropped(e: &HirExpr) -> bool {
    match &e.kind {
        HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::SelfExpr
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::IntLiteral(_) => true,
        HirExprKind::Cast(c) => can_be_dropped(&c.expr),
        HirExprKind::Field(f) => can_be_dropped(&f.receiver),
        // An index read with no emitted bounds check is the `getUnchecked` a
        // container's setter uses for its previous-value return: a plain load.
        HirExprKind::Index(i) => {
            !matches!(i.check.value, BoundsCheckPolicy::Checked)
                && can_be_dropped(&i.receiver)
                && can_be_dropped(&i.idx)
        }
        HirExprKind::ArithBinary(b) => {
            !b.can_trap() && can_be_dropped(&b.lhs) && can_be_dropped(&b.rhs)
        }
        HirExprKind::CmpBinary(b) => can_be_dropped(&b.lhs) && can_be_dropped(&b.rhs),
        HirExprKind::BitBinary(b) => can_be_dropped(&b.lhs) && can_be_dropped(&b.rhs),
        _ => false,
    }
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
            a.target.set_index_check(Stamped::new(
                BoundsCheckPolicy::Elided,
                PassId::FaultLower,
                Reason::RelationalUpperAndLower,
            ));
        }
        refresh_subtree_ids(&mut store, self.ids);
        Some(store)
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId, TypeId};
    use axle_hir_core::ops::{ArithOp, BitOp, CastKind, CmpOp};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::stamp::{PassId, Reason, Stamped};
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::{
        AccessBytes, ArithOverflow, DivFacts, DivGuard, HirLenSource, IndexSignedness,
        OverflowSafety,
    };

    use axle_hir::expr::{
        HirArithBinary, HirAssignExpr, HirBitBinary, HirCallExpr, HirCallTarget, HirCastExpr,
        HirCmpBinary, HirFieldExpr, HirIndexExpr,
    };
    use axle_hir::stmt::HirVariableDecl;
    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_lvalue, HirVisit};

    use crate::tests::{analyze_code_without_transforms, user_fn};
    use crate::Transform;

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
        assert!(matches!(&e.kind, HirExprKind::Local(l) if *l == LocalId::new(4)));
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
            check: Stamped::synthesised_with(check),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }))
    }

    /// A dropped `return a / b` would lose the divide-by-zero trap, so a division
    /// whose guard is still emitted is not pure; one proven positive is.
    #[test]
    fn test_can_be_dropped_refuses_a_division_that_still_traps() {
        assert!(!can_be_dropped(&division(ArithOp::Div, DivGuard::Checked)));
        assert!(!can_be_dropped(&division(ArithOp::Mod, DivGuard::Checked)));
        assert!(can_be_dropped(&division(
            ArithOp::Div,
            DivGuard::ProvenPositiveDivisor
        )));
        assert!(can_be_dropped(&expr(HirExprKind::IntLiteral(1))));
    }

    /// A bounds-checked read can trap, so dropping its result drops the trap;
    /// the unchecked forms are plain loads.
    #[test]
    fn test_can_be_dropped_refuses_a_checked_index_read() {
        assert!(!can_be_dropped(&index_read(BoundsCheckPolicy::Checked)));
        assert!(can_be_dropped(&index_read(BoundsCheckPolicy::Elided)));
        assert!(can_be_dropped(&index_read(BoundsCheckPolicy::Waived)));
    }

    const RECEIVER_PARAM: ParamId = ParamId::new(0);
    const INDEX_PARAM: u32 = 1;
    const VALUE_PARAM: u32 = 2;
    const SLOT: u32 = 5;
    const STORED_LITERAL: i128 = 7;
    const BINDING_NODE: HirNodeId = HirNodeId::new(42);

    fn stmt(kind: HirStmtKind) -> HirStmt {
        HirStmt::new(kind, Span::dummy())
    }

    fn effect(e: HirExpr) -> HirStmt {
        stmt(HirStmtKind::Expression(e))
    }

    fn let_stmt(local_id: u32, init: HirExpr) -> HirStmt {
        stmt(HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(local_id),
            name: format!("v{local_id}"),
            ty: HirType::I64,
            init: Some(init),
            mutability: Mutability::Immutable,
        }))
    }

    fn widen(inner: HirExpr) -> HirExpr {
        expr(HirExprKind::Cast(HirCastExpr {
            expr: Box::new(inner),
            to: HirType::I64,
            kind: CastKind::IntWidening,
            narrowing_fit: Default::default(),
            signedness: Default::default(),
        }))
    }

    /// `self.<data>`, the element array a setter stores into.
    fn self_data() -> HirExpr {
        expr(HirExprKind::Field(HirFieldExpr::new(
            Box::new(expr(HirExprKind::SelfExpr)),
            FieldIndex::new(0),
            TypeId::new(1),
        )))
    }

    /// `receiver[idx] = value`, a checked element store.
    fn store_into(receiver: HirExpr, idx: HirExpr, value: HirExpr) -> HirExpr {
        expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Index {
                receiver: Box::new(receiver),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            },
            value: Box::new(value),
        }))
    }

    fn store(idx: HirExpr, value: HirExpr) -> HirExpr {
        store_into(self_data(), idx, value)
    }

    /// The first statement of a setter is its fault guard, which the recogniser
    /// skips, so each fixture opens with a placeholder standing in for it.
    fn guard_placeholder() -> HirStmt {
        stmt(HirStmtKind::Continue)
    }

    fn setter_body(stmts: Vec<HirStmt>, result: Option<HirExpr>) -> HirBlock {
        let mut block = HirBlock::new(stmts, Span::dummy());
        block.result = result.map(Box::new);
        block
    }

    fn recognised(block: &HirBlock) -> Option<(HirExpr, usize)> {
        single_index_store(block, Some(RECEIVER_PARAM))
    }

    #[test]
    fn test_single_index_store_accepts_a_store_after_the_guard_statement() {
        let block = setter_body(
            vec![
                guard_placeholder(),
                effect(store(param(INDEX_PARAM), param(VALUE_PARAM))),
            ],
            None,
        );
        let (_, value_param) = recognised(&block).expect("one store after the guard is one effect");
        assert_eq!(
            value_param, VALUE_PARAM as usize,
            "the stored value is the second parameter"
        );
    }

    #[test]
    fn test_single_index_store_accepts_a_store_in_tail_position() {
        let block = setter_body(
            vec![guard_placeholder()],
            Some(store(param(INDEX_PARAM), param(VALUE_PARAM))),
        );
        assert!(
            recognised(&block).is_some(),
            "a store in the block result is the same single effect as a statement store"
        );
    }

    #[test]
    fn test_single_index_store_refuses_two_stores() {
        let block = setter_body(
            vec![
                guard_placeholder(),
                effect(store(param(INDEX_PARAM), param(VALUE_PARAM))),
                effect(store(param(INDEX_PARAM), param(VALUE_PARAM))),
            ],
            None,
        );
        assert!(
            recognised(&block).is_none(),
            "splicing one of two stores would drop the other"
        );
    }

    #[test]
    fn test_single_index_store_refuses_a_trailing_trapping_value() {
        let block = setter_body(
            vec![
                guard_placeholder(),
                effect(store(param(INDEX_PARAM), param(VALUE_PARAM))),
            ],
            Some(division(ArithOp::Div, DivGuard::Checked)),
        );
        assert!(
            recognised(&block).is_none(),
            "a trailing division keeps its divide-by-zero trap, so the tail is not one effect"
        );
    }

    #[test]
    fn test_single_index_store_drops_a_trailing_pure_return() {
        let block = setter_body(
            vec![
                guard_placeholder(),
                effect(store(param(INDEX_PARAM), param(VALUE_PARAM))),
                stmt(HirStmtKind::Return(Some(param(VALUE_PARAM)))),
            ],
            None,
        );
        assert!(
            recognised(&block).is_some(),
            "a discarded pure return value is dead in statement context"
        );
    }

    #[test]
    fn test_single_index_store_refuses_a_trailing_impure_return() {
        let block = setter_body(
            vec![
                guard_placeholder(),
                effect(store(param(INDEX_PARAM), param(VALUE_PARAM))),
                stmt(HirStmtKind::Return(Some(division(
                    ArithOp::Div,
                    DivGuard::Checked,
                )))),
            ],
            None,
        );
        assert!(
            recognised(&block).is_none(),
            "a returned division that can trap is a second effect"
        );
    }

    #[test]
    fn test_single_index_store_refuses_a_store_behind_an_early_return() {
        let block = setter_body(
            vec![
                guard_placeholder(),
                stmt(HirStmtKind::Return(None)),
                effect(store(param(INDEX_PARAM), param(VALUE_PARAM))),
            ],
            None,
        );
        assert!(
            recognised(&block).is_none(),
            "a store after a return never runs, so splicing it would invent a write"
        );
    }

    #[test]
    fn test_single_index_store_refuses_an_unrecognised_statement() {
        let block = setter_body(
            vec![
                guard_placeholder(),
                stmt(HirStmtKind::Break),
                effect(store(param(INDEX_PARAM), param(VALUE_PARAM))),
            ],
            None,
        );
        assert!(
            recognised(&block).is_none(),
            "a statement kind the scan does not model is refused, not skipped"
        );
    }

    #[test]
    fn test_single_index_store_refuses_a_binding_with_a_trapping_initialiser() {
        let block = setter_body(
            vec![
                guard_placeholder(),
                let_stmt(SLOT, division(ArithOp::Div, DivGuard::Checked)),
                effect(store(local(SLOT), param(VALUE_PARAM))),
            ],
            None,
        );
        assert!(
            recognised(&block).is_none(),
            "a binding whose initialiser can trap cannot be dropped by the splice"
        );
    }

    #[test]
    fn test_single_index_store_substitutes_a_pure_binding_into_the_index() {
        let block = setter_body(
            vec![
                guard_placeholder(),
                let_stmt(SLOT, param(INDEX_PARAM)),
                effect(store(local(SLOT), param(VALUE_PARAM))),
            ],
            None,
        );
        let (store, value_param) = recognised(&block).expect("a pure binding is substituted away");
        assert_eq!(value_param, VALUE_PARAM as usize);
        let index_is_the_parameter = matches!(
            &store.kind,
            HirExprKind::Assign(a) if matches!(
                &a.target,
                HirLValue::Index { idx, .. }
                    if matches!(&idx.kind, HirExprKind::Param(p) if *p == ParamId::new(INDEX_PARAM))
            )
        );
        assert!(
            index_is_the_parameter,
            "the local slot must be replaced by the index parameter it was bound to"
        );
    }

    #[test]
    fn test_single_index_store_refuses_a_store_into_another_objects_field() {
        let other_field = expr(HirExprKind::Field(HirFieldExpr::new(
            Box::new(param(INDEX_PARAM)),
            FieldIndex::new(0),
            TypeId::new(1),
        )));
        let block = setter_body(
            vec![
                guard_placeholder(),
                effect(store_into(
                    other_field,
                    param(INDEX_PARAM),
                    param(VALUE_PARAM),
                )),
            ],
            None,
        );
        assert!(
            recognised(&block).is_none(),
            "a store into a field of some other object is not the receiver's element"
        );
    }

    #[test]
    fn test_single_index_store_refuses_a_stored_value_that_is_not_a_parameter() {
        let block = setter_body(
            vec![
                guard_placeholder(),
                effect(store(
                    param(INDEX_PARAM),
                    expr(HirExprKind::IntLiteral(STORED_LITERAL)),
                )),
            ],
            None,
        );
        assert!(
            recognised(&block).is_none(),
            "only a bare parameter has an actual the splice can substitute"
        );
    }

    #[test]
    fn test_single_index_store_refuses_a_residual_local_in_the_index() {
        let block = setter_body(
            vec![
                guard_placeholder(),
                effect(store(local(SLOT), param(VALUE_PARAM))),
            ],
            None,
        );
        assert!(
            recognised(&block).is_none(),
            "an unbound local in the index would dangle at the call site"
        );
    }

    #[test]
    fn test_single_index_store_refuses_a_binding_of_a_checked_read() {
        let block = setter_body(
            vec![
                guard_placeholder(),
                let_stmt(SLOT, index_read(BoundsCheckPolicy::Checked)),
                effect(store(local(SLOT), param(VALUE_PARAM))),
            ],
            None,
        );
        assert!(
            recognised(&block).is_none(),
            "a checked read bound to a local keeps a trap the splice would drop"
        );
    }

    #[test]
    fn test_single_index_store_accepts_a_binding_of_an_unchecked_read() {
        let block = setter_body(
            vec![
                guard_placeholder(),
                let_stmt(SLOT, index_read(BoundsCheckPolicy::Elided)),
                effect(store(local(SLOT), param(VALUE_PARAM))),
            ],
            None,
        );
        assert!(
            recognised(&block).is_some(),
            "an unchecked read is a plain load, so binding it drops nothing"
        );
    }

    #[test]
    fn test_single_index_store_refuses_a_body_without_a_guard_statement() {
        let block = setter_body(
            vec![effect(store(param(INDEX_PARAM), param(VALUE_PARAM)))],
            None,
        );
        assert!(
            recognised(&block).is_none(),
            "the first statement is the guard and is skipped, so a lone store is not recognised"
        );
    }

    #[test]
    fn test_can_be_dropped_refuses_a_call_expression() {
        let call = expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![],
            callee_span: Span::dummy(),
            effect: Default::default(),
        }));
        assert!(
            !can_be_dropped(&call),
            "a call may write, so dropping it drops a write"
        );
    }

    #[test]
    fn test_can_be_dropped_accepts_a_comparison_of_pure_operands() {
        let cmp = expr(HirExprKind::CmpBinary(HirCmpBinary {
            op: CmpOp::Less,
            lhs: Box::new(local(1)),
            rhs: Box::new(param(2)),
            unified_ty: HirType::I64,
            signedness: Default::default(),
        }));
        assert!(can_be_dropped(&cmp));
    }

    #[test]
    fn test_can_be_dropped_refuses_a_comparison_with_a_trapping_operand() {
        let cmp = expr(HirExprKind::CmpBinary(HirCmpBinary {
            op: CmpOp::Less,
            lhs: Box::new(division(ArithOp::Div, DivGuard::Checked)),
            rhs: Box::new(param(2)),
            unified_ty: HirType::I64,
            signedness: Default::default(),
        }));
        assert!(
            !can_be_dropped(&cmp),
            "an operand that traps makes the whole comparison impure"
        );
    }

    #[test]
    fn test_can_be_dropped_accepts_a_bit_operation_of_pure_operands() {
        let bits = expr(HirExprKind::BitBinary(HirBitBinary {
            op: BitOp::And,
            lhs: Box::new(local(1)),
            rhs: Box::new(param(2)),
            signedness: Default::default(),
        }));
        assert!(can_be_dropped(&bits));
    }

    #[test]
    fn test_can_be_dropped_refuses_a_cast_of_a_checked_read() {
        assert!(
            !can_be_dropped(&widen(index_read(BoundsCheckPolicy::Checked))),
            "a cast does not hide the bounds trap of the read it converts"
        );
    }

    #[test]
    fn test_can_be_dropped_refuses_a_field_of_a_checked_read() {
        let field = expr(HirExprKind::Field(HirFieldExpr::new(
            Box::new(index_read(BoundsCheckPolicy::Checked)),
            FieldIndex::new(0),
            TypeId::new(1),
        )));
        assert!(!can_be_dropped(&field));
    }

    #[test]
    fn test_can_be_dropped_accepts_a_wrapping_addition_whose_divisor_stamp_is_checked() {
        // A wrapping addition has no trap to keep, whatever divisor stamp it
        // carries.
        let mut addition = division(ArithOp::Add, DivGuard::Checked);
        if let HirExprKind::ArithBinary(b) = &mut addition.kind {
            b.exactness = OverflowSafety::of(ArithOverflow::Wrapping);
        }
        assert!(can_be_dropped(&addition));
    }

    #[test]
    #[ignore = "guards PlainOverflow::Traps; the plain operator wraps"]
    fn test_can_be_dropped_refuses_an_exact_addition_no_analysis_proved_to_fit() {
        assert!(!can_be_dropped(&division(ArithOp::Add, DivGuard::Checked)));
    }

    #[test]
    fn test_can_be_dropped_refuses_a_division_that_keeps_its_zero_guard() {
        assert!(
            !can_be_dropped(&division(ArithOp::Div, DivGuard::MagicMultiplyInvariant)),
            "loop invariance does not discharge the zero-divisor guard"
        );
    }

    #[test]
    fn test_can_be_dropped_accepts_a_remainder_by_a_proven_positive_divisor() {
        assert!(can_be_dropped(&division(
            ArithOp::Mod,
            DivGuard::ProvenPositiveDivisor
        )));
    }

    #[test]
    fn test_inline_locals_keeps_the_replaced_nodes_id_and_type() {
        let mut lets: HashMap<LocalId, HirExpr> = HashMap::new();
        lets.insert(
            LocalId::new(SLOT),
            expr(HirExprKind::IntLiteral(STORED_LITERAL)),
        );
        let mut e = HirExpr::new(
            BINDING_NODE,
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(SLOT)),
        );
        inline_locals(&mut e, &lets);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(STORED_LITERAL)));
        assert!(
            e.id == BINDING_NODE,
            "the spliced node keeps the id of the local it replaces"
        );
        assert!(
            matches!(e.ty, HirType::I32),
            "the spliced node keeps the type of the local it replaces"
        );
    }

    /// The shared `Vec` class: `put` is a throw-guarded bounded write, and `size`
    /// is the length accessor a caller's guard reads.
    const VEC_CLASS: &str = r#"
class Vec {
    data : i64[64];
    len : i32;
    Vec() { self.len = 0; }
    pub fn size(self) : i32 { return self.len; }
    pub fn put(mut self, i : i32, v : i64) : void ! IndexOutOfBoundsException {
        if (i < 0 || i >= self.len) { throw IndexOutOfBoundsException("out of range"); }
        self.data[i] = v;
    }
}
"#;

    fn program_with_main(body: &str) -> String {
        format!(
            "{VEC_CLASS}\nfn main() : i32 ! IndexOutOfBoundsException {{\n{body}\n    return 0;\n}}\n"
        )
    }

    /// The `Elided` index checks in `main` after the pipeline has run. Inlining
    /// and dead-code removal are switched off, since either could move or delete
    /// the call under test.
    fn elided_checks_in_main(body: &str) -> usize {
        let program = analyze_code_without_transforms(
            &program_with_main(body),
            &[Transform::InlineTrivial, Transform::Dce],
        )
        .expect("the fixture must analyse");
        #[derive(Default)]
        struct Elided(usize);
        impl HirVisit for Elided {
            fn visit_expr(&mut self, expr: &HirExpr) {
                if let HirExprKind::Index(index) = &expr.kind {
                    if index.check.value == BoundsCheckPolicy::Elided {
                        self.0 += 1;
                    }
                }
                walk_hir_expr(self, expr);
            }
            fn visit_lvalue(&mut self, lvalue: &HirLValue) {
                if let HirLValue::Index { check, .. } = lvalue {
                    if check.value == BoundsCheckPolicy::Elided {
                        self.0 += 1;
                    }
                }
                walk_hir_lvalue(self, lvalue);
            }
        }
        let mut counter = Elided::default();
        walk_hir_block(&mut counter, &user_fn(&program, "main").body);
        counter.0
    }

    /// The statement-context `put` under a dominating `i < v.size()` on the same
    /// binding is retargeted to its raw store. This is the positive anchor for the
    /// refusals below.
    #[test]
    fn test_put_under_a_length_guard_on_the_same_binding_is_retargeted() {
        let body = "    let v : Vec = new Vec();\n    let i : i32 = 0;\n    if (i < v.size()) {\n        v.put(i, 7);\n    }";
        assert_eq!(
            elided_checks_in_main(body),
            1,
            "the guarded store must be the one elided check in main"
        );
    }

    #[test]
    fn test_put_with_no_guard_is_not_retargeted() {
        let body = "    let v : Vec = new Vec();\n    v.put(0, 7);";
        assert_eq!(
            elided_checks_in_main(body),
            0,
            "nothing bounds the index, so the checked call stays"
        );
    }

    #[test]
    fn test_put_under_a_non_length_bound_is_not_retargeted() {
        let body = "    let v : Vec = new Vec();\n    let i : i32 = 0;\n    if (i < 5) {\n        v.put(i, 7);\n    }";
        assert_eq!(
            elided_checks_in_main(body),
            0,
            "a comparison against a literal is not a length guard"
        );
    }

    #[test]
    fn test_put_under_an_inclusive_length_bound_is_not_retargeted() {
        let body = "    let v : Vec = new Vec();\n    let i : i32 = 0;\n    if (i <= v.size()) {\n        v.put(i, 7);\n    }";
        assert_eq!(
            elided_checks_in_main(body),
            0,
            "`i <= len` admits i == len, one past the last element"
        );
    }

    #[test]
    fn test_put_with_a_negative_index_is_not_retargeted() {
        let body = "    let v : Vec = new Vec();\n    let i : i32 = -1;\n    if (i < v.size()) {\n        v.put(i, 7);\n    }";
        assert_eq!(
            elided_checks_in_main(body),
            0,
            "a negative index is not proven non-negative, whatever the upper bound says"
        );
    }
}
