//! The discharge proof — the shared "is this access in bounds?" decision both
//! the read channel (`lower`) and the write channel (`write`) consult
//! before retargeting a bounded accessor to its raw unchecked form.
//!
//! An access `recv.f(i)` is discharged when `0 <= i < recv.<F>` is proven two
//! ways, in order of strength: the relational dataflow bridged the fact onto the
//! call node (`ProgramIndexes::dataflow_discharged`); or a **dominating**
//! syntactic length-guard on the same `(idx, recv)` binding supplies the upper
//! bound and a proven-non-negative local the lower; the guard itself is
//! recognised from a `bound < recv.len()` comparison, possibly synthesised
//! through an interprocedural entry-fact (`i < size_param` composed with
//! `size_param <= recv.size()`).

use axle_common::limits;
use axle_hir_core::ids::{HirNodeId, ParamId};
use axle_hir_core::ops::CmpOp;

use axle_hir::expr::{HirExpr, HirExprKind, RootBinding};

use axle_sema_kernel::relational::query_diff;

use super::lower::{LenGuard, Lower};
use super::recognise::BoundSpec;
use super::splice::idx_binding;
use crate::hir_analyses::relational::dataflow::bridged_access::BRIDGED_INDEX_POSITION;
use crate::hir_analyses::relational::domain::terms::{Place, Term};
use crate::hir_analyses::relational::interproc::interface;

impl Lower<'_> {
    /// `true` when a dominating length-guard plus a proven non-negativity fully
    /// discharge `0 <= idx < recv.<field>` — the shared proof both the read
    /// (`recv.get(i) ?? d`) and the write (`recv.set(i, v)`) retargets require.
    ///
    /// The guard was built from a recognised length accessor, so a guard whose
    /// `(class, field)` matches the access's is the full upper-bound proof; the
    /// width gate `index_bits >= len_bits` makes the `i as TP` substitution
    /// lossless (`i < B <= max(TS=len_bits) <= max(TP=index_bits)`, so `i` fits
    /// `TP`). The lower bound is a proven-non-negative index local.
    pub(super) fn discharged(
        &self,
        call_node: HirNodeId,
        recv: &HirExpr,
        idx: &HirExpr,
        bound: &BoundSpec,
        guards: &[LenGuard],
    ) -> bool {
        if self.bridged_by_dataflow(call_node, bound) {
            return true;
        }
        let (Some(index), Some(receiver)) = (idx_binding(idx), RootBinding::named_by(recv)) else {
            return false;
        };
        let upper = guards.iter().any(|g| {
            g.idx == index
                && g.recv == receiver
                && g.class == bound.class
                && g.field == bound.length_field
                && bound.index_bits >= g.len_bits
        });
        upper && self.proven_non_negative(index)
    }

    /// The relational dataflow proved `0 <= idx < recv.size()` at this call (a
    /// loop-carried invariant / caller precondition the syntactic walk cannot
    /// reach). `recv.size()` is the size accessor's field — the same length the
    /// guard path proves against — so this is a complete upper+lower proof.
    fn bridged_by_dataflow(&self, call_node: HirNodeId, bound: &BoundSpec) -> bool {
        bound.index_param == BRIDGED_INDEX_POSITION
            && self.program.dataflow_discharged.contains(&call_node)
    }

    fn proven_non_negative(&self, index: RootBinding) -> bool {
        match index {
            RootBinding::Local(local) => self.nonneg.contains(&local),
            RootBinding::Param(_) => false,
        }
    }

    /// The length-guard a local `idx < Param(size_param)` composes into, when
    /// this function's interprocedural entry facts relate that parameter to some
    /// container parameter's size: `idx < Param(n) ≤ ContainerSize(Param(r))`
    /// gives the strict `idx < recv.size()`, the local guard supplying the
    /// strictness and the entry fact the receiver bound.
    ///
    /// A *query* over the general store, so it finds the relation whatever
    /// established it — a caller passing `v.size()` literally, or one whose own
    /// dataflow proved the bound some other way. The receiver is whichever
    /// parameter the store relates to; the first match wins, and any match is
    /// equally sound (each is a proven bound).
    fn entry_len_guard(&self, idx: RootBinding, size_param: ParamId) -> Option<LenGuard> {
        let size_key = interface::canonical_key(Term::Param(size_param.0))?;
        self.recv_meta
            .iter()
            .enumerate()
            .find_map(|(recv_pos, meta)| {
                let meta = (*meta)?;
                let cs_key =
                    interface::canonical_key(Term::ContainerSize(Place::Param(recv_pos as u32)))?;
                let proven = query_diff(self.entry, size_key, cs_key, limits::REL_MAX_HOPS) <= 0;
                proven.then_some(LenGuard {
                    idx,
                    recv: RootBinding::Param(ParamId::new(recv_pos as u32)),
                    class: meta.class,
                    field: meta.field,
                    len_bits: meta.len_bits,
                })
            })
    }

    /// A `bound < recv.len()` guard, if `cond` is exactly that shape — either
    /// written directly, or composed through this function's entry facts.
    pub(super) fn len_guard(&self, cond: &HirExpr) -> Option<LenGuard> {
        let HirExprKind::CmpBinary(b) = &cond.kind else {
            return None;
        };
        let (idx_e, call_e) = match b.op {
            CmpOp::Less => (&b.lhs, &b.rhs),
            CmpOp::Greater => (&b.rhs, &b.lhs),
            _ => return None,
        };
        let idx = RootBinding::named_by(idx_e)?;
        let bound_e = call_e.peel_widening_int_casts();
        // Interprocedural: `idx < Param(size_param)` with the entry-fact
        // `size_param <= Param(recv_param).size()` gives the strict
        // `idx < recv.size()` (the local guard supplies strictness, the entry-fact
        // the receiver bound), so synthesise the length-guard on `recv_param`.
        if let Some(RootBinding::Param(size_param)) = RootBinding::named_by(bound_e) {
            if let Some(guard) = self.entry_len_guard(idx, size_param) {
                return Some(guard);
            }
        }
        // Direct: `recv.<lenAccessor>() [as WT]` — a widening cast on the length
        // call (`list.size() as i64`) is transparent: it changes neither the
        // receiver binding nor the field, so it was peeled above.
        let HirExprKind::Call(c) = &bound_e.kind else {
            return None;
        };
        let accessor = self.program.lengths.get(&self.program.table.callee(c)?)?;
        Some(LenGuard {
            idx,
            recv: RootBinding::named_by(c.args.first()?)?,
            class: accessor.class,
            field: accessor.field,
            len_bits: accessor.len_bits,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::ops::CastKind;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirCastExpr;
    use axle_hir::program::NodeIdAllocator;

    use axle_sema_kernel::relational::Dbc;

    use crate::hir_analyses::relational::fault::fault_lower::lower::ProgramIndexes;
    use crate::hir_analyses::relational::methods::MethodTable;

    use super::*;

    /// The call node the discharge is asked about.
    const CALL_NODE: u32 = 77;
    const CLASS: u32 = 1;
    const OTHER_CLASS: u32 = 2;
    const LENGTH_FIELD: u32 = 1;
    const OTHER_FIELD: u32 = 2;
    const RECEIVER: u32 = 9;
    const OTHER_RECEIVER: u32 = 8;
    const INDEX: u32 = 0;
    const OTHER_INDEX: u32 = 3;
    const NARROW_BITS: u32 = 32;
    const WIDE_BITS: u32 = 64;
    /// An argument position the dataflow bridge does not speak for.
    const RECEIVER_POSITION: usize = 0;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)))
    }

    fn param(id: u32) -> HirExpr {
        expr(HirExprKind::Param(ParamId::new(id)))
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

    fn bound(index_bits: u32, index_param: usize) -> BoundSpec {
        BoundSpec {
            class: TypeId::new(CLASS),
            length_field: LENGTH_FIELD,
            index_bits,
            index_param,
        }
    }

    /// The guard `local(idx) < local(recv).<field>`, whose length accessor returns
    /// `len_bits` bits.
    fn guard_on(idx: u32, recv: u32, class: u32, field: u32, len_bits: u32) -> LenGuard {
        LenGuard {
            idx: RootBinding::Local(LocalId::new(idx)),
            recv: RootBinding::Local(LocalId::new(recv)),
            class: TypeId::new(class),
            field,
            len_bits,
        }
    }

    fn nonneg_of(locals: &[u32]) -> HashSet<LocalId> {
        locals.iter().map(|l| LocalId::new(*l)).collect()
    }

    /// Whether the discharge proves `0 <= idx < recv.<field>` at [`CALL_NODE`],
    /// where the receiver is `local(RECEIVER)`.
    fn discharges(
        bound: &BoundSpec,
        idx: &HirExpr,
        guards: &[LenGuard],
        nonneg: &HashSet<LocalId>,
        dataflow: HashSet<HirNodeId>,
    ) -> bool {
        let indexes = ProgramIndexes {
            reads: HashMap::new(),
            writes: HashMap::new(),
            lengths: HashMap::new(),
            table: MethodTable::default(),
            pure: HashSet::new(),
            dataflow_discharged: dataflow,
        };
        let entry = Dbc::new();
        let mut ids = NodeIdAllocator::new(1000);
        let lower = Lower {
            program: &indexes,
            nonneg,
            entry: &entry,
            recv_meta: &[],
            ids: &mut ids,
        };
        lower.discharged(
            HirNodeId::new(CALL_NODE),
            &local(RECEIVER),
            idx,
            bound,
            guards,
        )
    }

    /// The index is as wide as the length, so the cast the retarget applies to it
    /// is lossless and the guard discharges it.
    #[test]
    fn test_discharge_accepts_an_index_as_wide_as_the_length() {
        assert!(discharges(
            &bound(WIDE_BITS, 1),
            &local(INDEX),
            &[guard_on(INDEX, RECEIVER, CLASS, LENGTH_FIELD, NARROW_BITS)],
            &nonneg_of(&[INDEX]),
            HashSet::new(),
        ));
    }

    /// A 32-bit index against a 64-bit length: the cast the retarget applies can
    /// truncate an index the guard bounded, so the proof must refuse.
    #[test]
    fn test_discharge_refuses_an_index_narrower_than_the_length() {
        assert!(!discharges(
            &bound(NARROW_BITS, 1),
            &local(INDEX),
            &[guard_on(INDEX, RECEIVER, CLASS, LENGTH_FIELD, WIDE_BITS)],
            &nonneg_of(&[INDEX]),
            HashSet::new(),
        ));
    }

    /// The same guard and index, but no proof the index is non-negative.
    #[test]
    fn test_discharge_refuses_an_index_without_a_proven_lower_bound() {
        assert!(!discharges(
            &bound(WIDE_BITS, 1),
            &local(INDEX),
            &[guard_on(INDEX, RECEIVER, CLASS, LENGTH_FIELD, NARROW_BITS)],
            &nonneg_of(&[]),
            HashSet::new(),
        ));
    }

    /// A parameter is never proven non-negative by this gate, even when a local
    /// with the same number is in the set.
    #[test]
    fn test_discharge_refuses_a_parameter_index_however_it_is_guarded() {
        let guard = LenGuard {
            idx: RootBinding::Param(ParamId::new(1)),
            recv: RootBinding::Local(LocalId::new(RECEIVER)),
            class: TypeId::new(CLASS),
            field: LENGTH_FIELD,
            len_bits: WIDE_BITS,
        };
        assert!(!discharges(
            &bound(WIDE_BITS, 1),
            &param(1),
            &[guard],
            &nonneg_of(&[1]),
            HashSet::new(),
        ));
    }

    #[test]
    fn test_discharge_refuses_a_guard_on_another_length_field() {
        assert!(!discharges(
            &bound(NARROW_BITS, 1),
            &local(INDEX),
            &[guard_on(INDEX, RECEIVER, CLASS, OTHER_FIELD, NARROW_BITS)],
            &nonneg_of(&[INDEX]),
            HashSet::new(),
        ));
    }

    #[test]
    fn test_discharge_refuses_a_guard_on_another_class() {
        assert!(!discharges(
            &bound(NARROW_BITS, 1),
            &local(INDEX),
            &[guard_on(
                INDEX,
                RECEIVER,
                OTHER_CLASS,
                LENGTH_FIELD,
                NARROW_BITS
            )],
            &nonneg_of(&[INDEX]),
            HashSet::new(),
        ));
    }

    /// A guard that bounds some other container says nothing about the receiver.
    #[test]
    fn test_discharge_refuses_a_guard_on_another_receiver() {
        assert!(!discharges(
            &bound(NARROW_BITS, 1),
            &local(INDEX),
            &[guard_on(
                INDEX,
                OTHER_RECEIVER,
                CLASS,
                LENGTH_FIELD,
                NARROW_BITS
            )],
            &nonneg_of(&[INDEX]),
            HashSet::new(),
        ));
    }

    /// A guard on a different index local leaves the accessed index unbounded.
    #[test]
    fn test_discharge_refuses_a_guard_on_another_index() {
        assert!(!discharges(
            &bound(NARROW_BITS, 1),
            &local(INDEX),
            &[guard_on(
                OTHER_INDEX,
                RECEIVER,
                CLASS,
                LENGTH_FIELD,
                NARROW_BITS
            )],
            &nonneg_of(&[INDEX]),
            HashSet::new(),
        ));
    }

    /// A single cast of the guarded binding is transparent to the proof.
    #[test]
    fn test_discharge_accepts_a_single_cast_of_the_guarded_index() {
        assert!(discharges(
            &bound(WIDE_BITS, 1),
            &widen(local(INDEX)),
            &[guard_on(INDEX, RECEIVER, CLASS, LENGTH_FIELD, NARROW_BITS)],
            &nonneg_of(&[INDEX]),
            HashSet::new(),
        ));
    }

    /// Two casts stack conversions the width gate does not reason about, so the
    /// index is never dischargeable.
    #[test]
    fn test_discharge_refuses_a_nested_cast_of_the_guarded_index() {
        assert!(!discharges(
            &bound(WIDE_BITS, 1),
            &widen(widen(local(INDEX))),
            &[guard_on(INDEX, RECEIVER, CLASS, LENGTH_FIELD, NARROW_BITS)],
            &nonneg_of(&[INDEX]),
            HashSet::new(),
        ));
    }

    /// The relational dataflow proved the access at this call, at the index
    /// position it speaks for: no syntactic guard is needed.
    #[test]
    fn test_discharge_accepts_the_dataflow_bridge_at_the_index_position_without_a_guard() {
        assert!(discharges(
            &bound(WIDE_BITS, BRIDGED_INDEX_POSITION),
            &local(INDEX),
            &[],
            &HashSet::new(),
            HashSet::from([HirNodeId::new(CALL_NODE)]),
        ));
    }

    /// The bridge speaks only about the index argument; a proof recorded for this
    /// call says nothing about the receiver position.
    #[test]
    fn test_discharge_refuses_the_dataflow_bridge_at_another_argument_position() {
        assert!(!discharges(
            &bound(WIDE_BITS, RECEIVER_POSITION),
            &local(INDEX),
            &[],
            &HashSet::new(),
            HashSet::from([HirNodeId::new(CALL_NODE)]),
        ));
    }

    /// A call node the relational pass never recorded is not bridged, whatever
    /// argument position it reads.
    #[test]
    fn test_discharge_refuses_a_dataflow_bridge_the_relational_pass_never_recorded() {
        assert!(!discharges(
            &bound(WIDE_BITS, BRIDGED_INDEX_POSITION),
            &local(INDEX),
            &[],
            &HashSet::new(),
            HashSet::new(),
        ));
    }
}
