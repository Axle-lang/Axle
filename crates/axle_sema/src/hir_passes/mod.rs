//! HIR-mutating passes — phase 2 transforms that fold constants,
//! promote stack allocations, inline trivial helpers, classify
//! parameter / local slot kinds. Each pass mutates the `HirProgram`
//! in place and runs after the lower / sema-check phase.

pub mod abs_idiom;
pub mod array_idioms;
pub mod async_lowering;
pub mod auto_vectorize;
pub mod const_fold;
pub mod cse;
pub mod dce;
pub mod drop_insertion;
pub mod escape;
pub mod inline_trivial;
pub mod licm;
pub mod materialize_temps;
pub mod monotonic_break;
pub mod peephole;
pub mod pipeline;
pub mod prim_bound_dispatch;
pub mod refcount_balance;
pub mod return_widening;
pub mod self_tail_call;
pub mod slot_class;
pub mod strength_reduce;
pub mod transforms_schedule;
pub mod uninit_alloc;

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirLValue, HirLocal, HirType, LocalId, ParamId};

/// Mint a fresh `LocalId` past the current max and push a default
/// `HirLocal` carrying it, returning the id. The one home for the
/// "next id + push a pass temporary" dance; a pass that mints one local
/// at a time off the live `locals` vec calls this instead of re-spelling
/// the `next_local_id` + `HirLocal { .. ..default() }` literal.
///
/// This recomputes the max per call (via [`next_local_id`]) — fine for a
/// pass minting a handful of temporaries; a pass minting many in a tight
/// loop keeps its own O(1) running counter instead.
pub(crate) fn push_local(
    locals: &mut Vec<HirLocal>,
    name: &str,
    ty: HirType,
    span: Span,
) -> LocalId {
    let id = LocalId::new(next_local_id(locals));
    locals.push(HirLocal {
        id,
        name: name.to_string(),
        ty,
        span,
        ..HirLocal::default()
    });
    id
}

/// Record into `locals` / `params` any *binding* reassignment or
/// address-of `expr` performs at its own node (`x = …`, `x += …`, `x++`,
/// `&x`). A write *through* a binding (`obj.f = …`, `arr[i] = …`,
/// `*p = …`) leaves the binding's own value intact and is ignored; an
/// address-taken local is treated as mutated, since the pointer may write
/// it. Shared by the loop-invariance (`licm`) and block-stability (`cse`)
/// write-set collectors.
pub(crate) fn record_binding_write(
    expr: &HirExpr,
    locals: &mut HashSet<LocalId>,
    params: &mut HashSet<ParamId>,
) {
    if let Some(target) = expr.lvalue_write_target() {
        match target {
            HirLValue::Local(l) => {
                locals.insert(*l);
            }
            HirLValue::Param(p) => {
                params.insert(*p);
            }
            HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => {}
        }
    }
    if let HirExprKind::AddrOf(inner) = &expr.kind {
        if let HirExprKind::Local(l) = inner.kind {
            locals.insert(l);
        }
    }
}

/// The next collision-free `LocalId.0` for a pass that mints a temporary:
/// one past the current maximum (`locals` is neither sorted nor gap-free),
/// `0` for an empty table. Shared by the temp-minting passes (`cse`,
/// `self_tail_call`, `drop_insertion`).
///
/// At the `u32` ceiling (4 billion locals in one function — unreachable
/// for real programs) there is no free id left; rather than silently
/// reuse the maximum (which would alias an existing `LocalId` and
/// corrupt a GEP / alloca), the exhausted-space invariant is asserted.
pub(crate) fn next_local_id(locals: &[HirLocal]) -> u32 {
    locals.iter().map(|l| l.id.0).max().map_or(0, |m| {
        m.checked_add(1)
            .expect("LocalId u32 space exhausted while minting a pass temporary")
    })
}
