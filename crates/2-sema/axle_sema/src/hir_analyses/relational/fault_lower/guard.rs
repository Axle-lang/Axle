//! The discharge proof — the shared "is this access in bounds?" decision both
//! the read channel ([`super`]) and the write channel ([`crate::hir_analyses::relational::fault_lower::write`]) consult
//! before retargeting a bounded accessor to its raw unchecked form.
//!
//! An access `recv.f(i)` is discharged when `0 <= i < recv.<F>` is proven three
//! ways, in order of strength: the relational dataflow bridged the fact onto the
//! call node ([`crate::hir_analyses::relational::fault_lower::Lower::dataflow_discharged`]); or a **dominating**
//! syntactic length-guard on the same `(idx, recv)` binding supplies the upper
//! bound and a proven-non-negative local the lower; the guard itself is
//! recognised from a `bound < recv.len()` comparison, possibly synthesised
//! through an interprocedural entry-fact (`i < size_param` composed with
//! `size_param <= recv.size()`).

use axle_hir::{CmpOp, HirExpr, HirExprKind, LocalId};

use axle_sema_kernel::relational::query_diff;

use crate::hir_analyses::relational::fault_lower::recognise::{peel_cast, BoundedRead};
use crate::hir_analyses::relational::fault_lower::splice::{binding, call_fid, idx_binding};
use crate::hir_analyses::relational::fault_lower::write::BoundedWrite;
use crate::hir_analyses::relational::fault_lower::{Binding, LenGuard, Lower};
use crate::hir_analyses::relational::interface;
use crate::hir_analyses::relational::terms::{Place, Term};
use crate::hir_analyses::relational::MAX_HOPS;

/// The upper-bound target a recognised bounded accessor checks its index
/// against — the `(class, length-field, index width)` triple both the read
/// ([`BoundedRead`]) and the write ([`BoundedWrite`]) carry. Grouped so the two
/// same-typed `u32`s (`field`, `index_bits`) cannot be transposed at a call.
#[derive(Clone, Copy)]
pub(super) struct BoundSpec {
    pub(super) class: axle_hir::TypeId,
    /// The length field `F` the guard bounds against (`idx < self.<F>`).
    pub(super) field: u32,
    /// Bit-width of the index parameter (`TP` of the width gate).
    pub(super) index_bits: u32,
}

impl BoundedRead {
    pub(super) fn bound(&self) -> BoundSpec {
        BoundSpec {
            class: self.class,
            field: self.bound_field,
            index_bits: self.index_bits,
        }
    }
}

impl BoundedWrite {
    pub(super) fn bound(&self) -> BoundSpec {
        BoundSpec {
            class: self.class,
            field: self.bound_field,
            index_bits: self.index_bits,
        }
    }
}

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
        call_node: axle_hir::HirNodeId,
        recv: &HirExpr,
        idx: &HirExpr,
        bound: &BoundSpec,
        guards: &[LenGuard],
    ) -> bool {
        // The relational dataflow proved `0 <= idx < recv.size()` at this call
        // node (a bound from a loop-carried invariant / caller precondition the
        // syntactic walk cannot reach). `recv.size()` is the recognised size
        // accessor's field — the same length the guard path proves against — so a
        // dataflow-discharged node is a complete upper+lower proof.
        if self.dataflow_discharged.contains(&call_node) {
            return true;
        }
        let (Some(idx_b), Some(recv_b)) = (idx_binding(idx), binding(recv)) else {
            return false;
        };
        let upper = guards.iter().any(|g| {
            g.idx == idx_b
                && g.recv == recv_b
                && g.class == bound.class
                && g.field == bound.field
                && bound.index_bits >= g.len_bits
        });
        let lower = match idx_b {
            Binding::Local(l) => self.nonneg.contains(&LocalId::new(l)),
            Binding::Param(_) => false,
        };
        upper && lower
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
    fn entry_len_guard(&self, idx: Binding, size_param: u32) -> Option<LenGuard> {
        let size_key = interface::canonical_key(Term::Param(size_param))?;
        self.recv_meta
            .iter()
            .enumerate()
            .find_map(|(recv_pos, meta)| {
                let meta = (*meta)?;
                let cs_key =
                    interface::canonical_key(Term::ContainerSize(Place::Param(recv_pos as u32)))?;
                let proven = query_diff(self.entry, size_key, cs_key, MAX_HOPS) <= 0;
                proven.then_some(LenGuard {
                    idx,
                    recv: Binding::Param(recv_pos as u32),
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
        let (idx_e, call_e) = if b.op == CmpOp::Less {
            (&b.lhs, &b.rhs)
        } else if b.op == CmpOp::Greater {
            (&b.rhs, &b.lhs)
        } else {
            return None;
        };
        let idx = binding(idx_e)?;
        // Interprocedural: `idx < Param(size_param)` where the enclosing function's
        // entry-fact guarantees `size_param <= Param(recv_param).size()`. Then
        // `idx < size_param <= recv.size()` gives the strict `idx < recv.size()`
        // (the local guard supplies the strictness, the entry-fact the receiver
        // bound), so synthesise the length-guard on `recv_param`.
        if let Some(Binding::Param(n)) = binding(peel_cast(call_e)) {
            if let Some(g) = self.entry_len_guard(idx, n) {
                return Some(g);
            }
        }
        // Direct: `recv.<lenAccessor>() [as WT]` — a widening cast on the length
        // call (`list.size() as i64`) is transparent: it changes neither the
        // receiver binding nor the field, so peel it before matching.
        let HirExprKind::Call(c) = &peel_cast(call_e).kind else {
            return None;
        };
        let fid = call_fid(c, self.table)?;
        let recv = binding(c.args.first()?)?;
        let ((class, field), acc) = self.lengths.iter().find(|(_, acc)| acc.fid == fid)?;
        Some(LenGuard {
            idx,
            recv,
            class: *class,
            field: *field,
            len_bits: acc.len_bits,
        })
    }
}
