//! External-write soundness for class-invariant verification.
//!
//! The assume-guarantee fixpoint in [`crate::hir_analyses::relational::invariant`] only proves an invariant
//! from the methods it can *model*. Any store to a participating field the
//! fixpoint never saw makes that invariant untrustworthy — and a consumed
//! invariant that no longer holds elides an out-of-bounds `keys[h & mask]` read.
//! This module names those unseen writes so the caller can drop the affected
//! edges. Entry point: [`externally_written_fields`]; it reports the field
//! indices, never mutates the program.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirProgram, TypeId};

/// The `class` field indices stored by any function the per-method verification
/// **never checks** — every function *not* belonging to `class`, **plus** a
/// same-class method [`crate::hir_analyses::relational::invariant::class_invariants`] skips (`async` /
/// `extern "C"` / a `carried_body` template). Those are dropped from the verified
/// method set, so their field rebinds are as unverified as a sibling class's
/// store and must drop any invariant edge naming the field. Closes a silent OOB:
/// an `async fn clear() { self.cap = 0; self.mask = -1 }` was skipped by both the
/// verifier (async) and this scan (same-class), so `mask == cap - 1` survived and
/// its consumer elided the out-of-bounds `keys[h & mask]` read.
pub(super) fn externally_written_fields(program: &HirProgram, class: TypeId) -> HashSet<u32> {
    let mut out = HashSet::new();
    for f in program.iter_user_functions() {
        // Skip only a same-class method the verifier models; scan one it skips (a
        // `extern "C"` method has no body, so the reachable case is an `async` mutator).
        // A same-class *static* method stays modelled: it has no receiver, but the
        // verifier reads its `Param(0)` as `self`, so a store to a class-typed
        // argument that breaks the invariant is caught by the verify pass itself
        // (it fails to verify the candidate); no external-write drop is needed, and
        // a static method that only *reads* a class instance is sound because a
        // verified class invariant holds for every instance.
        let modelled = f.kind.class() == Some(class) && !f.is_async && !f.is_native;
        if !modelled {
            collect_external_stores(&f.body, class, &mut out);
        }
    }
    out
}

/// Collect into `out` the field indices of `class` stored anywhere in `body` —
/// a direct `self.<field> = …` / `op=` / `++` on a receiver whose static type is
/// `class` (read off `HirLValue::Field.origin`), **and** any `&obj.<field>` whose
/// address is taken: an aliased pointer can store through the field
/// (`let p = &obj.mask; *p = huge`) out of sight of a direct-store scan, so — as
/// on the internal path (`extract.rs`'s `AddrOf ⇒ barrier`) — taking the address
/// is treated as a write. An element store through the field (`self.keys[i] = v`,
/// a `HirLValue::Index`) is not a rebind and is ignored.
fn collect_external_stores(body: &HirBlock, class: TypeId, out: &mut HashSet<u32>) {
    struct W<'a> {
        class: TypeId,
        out: &'a mut HashSet<u32>,
    }
    impl HirVisit for W<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            let target = match &e.kind {
                HirExprKind::Assign(a) => Some(&a.target),
                HirExprKind::Compound(c) => Some(&c.target),
                HirExprKind::IncDec(d) => Some(&d.target),
                _ => None,
            };
            if let Some(HirLValue::Field { origin, index, .. }) = target {
                if *origin == self.class {
                    self.out.insert(*index);
                }
            }
            // `&obj.<field>` — an address escape that could store through the
            // field later; conservatively a rebind of `class`'s field.
            if let HirExprKind::AddrOf(inner) = &e.kind {
                if let HirExprKind::Field(fa) = &inner.kind {
                    if fa.origin == self.class {
                        self.out.insert(fa.index);
                    }
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut w = W { class, out };
    for s in &body.stmts {
        walk_hir_stmt(&mut w, s);
    }
    if let Some(r) = &body.result {
        w.visit_expr(r);
    }
}
