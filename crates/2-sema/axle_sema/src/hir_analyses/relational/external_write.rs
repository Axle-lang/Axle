//! External-write soundness for class-invariant verification.
//!
//! The assume-guarantee fixpoint in [`crate::hir_analyses::relational::invariant`] only proves an invariant
//! from the methods it can *model*. Any store to a participating field the
//! fixpoint never saw makes that invariant untrustworthy — and a consumed
//! invariant that no longer holds elides an out-of-bounds `keys[h & mask]` read.
//! This module names those unseen writes so the caller can drop the affected
//! edges. Entry point: [`FieldWrites::build`], asked per class through
//! [`FieldWrites::externally_written_fields`]; it reports the field indices,
//! never mutates the program.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirProgram, TypeId};

/// Every field store in the program, read once and asked once per class.
///
/// Each class's question needs the same walk over every function — only the
/// class it filters on differs — so the walk is made once, keeping each store
/// with its field's class and the class whose verifier models the writer.
pub(super) struct FieldWrites {
    /// Field class → `(the class that models the writer, field index)`.
    by_class: HashMap<TypeId, Vec<(Option<TypeId>, u32)>>,
}

impl FieldWrites {
    /// Walk every user function once.
    pub(super) fn build(program: &HirProgram) -> Self {
        let mut by_class: HashMap<TypeId, Vec<(Option<TypeId>, u32)>> = HashMap::new();
        for f in program.iter_user_functions() {
            // Skip only a same-class method the verifier models; scan one it skips
            // (a `extern "C"` method has no body, so the reachable case is an
            // `async` mutator). A same-class *static* method stays modelled: it
            // has no receiver, but the verifier reads its `Param(0)` as `self`, so
            // a store to a class-typed argument that breaks the invariant is caught
            // by the verify pass itself (it fails to verify the candidate); no
            // external-write drop is needed, and a static method that only *reads*
            // a class instance is sound because a verified class invariant holds
            // for every instance.
            let modelled_by = f.kind.class().filter(|_| !f.is_async && !f.is_native);
            let mut stores = HashSet::new();
            collect_stores(&f.body, &mut stores);
            for (class, index) in stores {
                by_class
                    .entry(class)
                    .or_default()
                    .push((modelled_by, index));
            }
        }
        FieldWrites { by_class }
    }

    /// The `class` field indices stored by any function the per-method
    /// verification **never checks** — every function *not* belonging to
    /// `class`, **plus** a same-class method
    /// [`crate::hir_analyses::relational::invariant::class_invariants`] skips
    /// (`async` / `extern "C"` / a `carried_body` template). Those are dropped
    /// from the verified method set, so their field rebinds are as unverified as a
    /// sibling class's store and must drop any invariant edge naming the field.
    /// Without it, an `async fn clear() { self.cap = 0; self.mask = -1 }` is seen
    /// by neither the verifier (async) nor a same-class scan, so `mask == cap - 1`
    /// survives and its consumer elides the out-of-bounds `keys[h & mask]` read.
    pub(super) fn externally_written_fields(&self, class: TypeId) -> HashSet<u32> {
        self.by_class
            .get(&class)
            .into_iter()
            .flatten()
            .filter(|&&(modelled_by, _)| modelled_by != Some(class))
            .map(|&(_, index)| index)
            .collect()
    }
}

/// Collect into `out` every `(class, field index)` stored anywhere in `body` —
/// a direct `self.<field> = …` / `op=` / `++` on a receiver whose static type is
/// `class` (read off `HirLValue::Field.origin`), **and** any `&obj.<field>` whose
/// address is taken: an aliased pointer can store through the field
/// (`let p = &obj.mask; *p = huge`) out of sight of a direct-store scan, so — as
/// on the internal path (`extract.rs`'s `AddrOf ⇒ barrier`) — taking the address
/// is treated as a write. An element store through the field (`self.keys[i] = v`,
/// a `HirLValue::Index`) is not a rebind and is ignored.
fn collect_stores(body: &HirBlock, out: &mut HashSet<(TypeId, u32)>) {
    struct W<'a> {
        out: &'a mut HashSet<(TypeId, u32)>,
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
                self.out.insert((*origin, *index));
            }
            // `&obj.<field>` — an address escape that could store through the
            // field later; conservatively a rebind of the field's class.
            if let HirExprKind::AddrOf(inner) = &e.kind {
                if let HirExprKind::Field(fa) = &inner.kind {
                    self.out.insert((fa.origin, fa.index));
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut w = W { out };
    for s in &body.stmts {
        walk_hir_stmt(&mut w, s);
    }
    if let Some(r) = &body.result {
        w.visit_expr(r);
    }
}
