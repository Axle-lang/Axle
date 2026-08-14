//! Shape recognition the constraint-CFG builder consults before recording a
//! node: the per-call `ContainerSize` effect scan, which [`Place`] a term is
//! rooted at, and which class a `new C()` allocates.
//!
//! Split out of the builder so the parent holds graph *construction* and this
//! holds the "what does this HIR shape mean" queries — one responsibility each.

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind};

use crate::hir_analyses::relational::size_ctx::SizeCtx;
use crate::hir_analyses::relational::terms::{KeyMap, Place, Term};

/// A walk that records, for every call in an expression, its `ContainerSize`
/// size-effects and the resolved call record the interprocedural entry-fact
/// queries (both interning terms into `keys`), plus whether any call was seen.
pub(super) struct CallEffectScan<'a> {
    pub(super) ctx: &'a SizeCtx<'a>,
    pub(super) keys: &'a mut KeyMap,
    pub(super) out: &'a mut Vec<(u32, crate::hir_analyses::relational::cfg_types::CsEffect)>,
    /// Each resolved call, as a record still waiting for the id the builder
    /// will mint for the node it is being described as part of.
    pub(super) calls: &'a mut Vec<crate::hir_analyses::relational::cfg_types::PendingCall>,
    /// Whether the scanned expression contained any call at all — the barrier
    /// signal the node's kill set reads.
    pub(super) any: bool,
    /// `(container_size_key, ceiling)` for every container argument whose class
    /// exposes a width-capped `.size()`. A type-level fact about the term, not
    /// about this node, so the builder merges it into the function-wide table.
    pub(super) caps: &'a mut Vec<(u32, i128)>,
}
impl HirVisit for CallEffectScan<'_> {
    fn visit_expr(&mut self, e: &HirExpr) {
        if let HirExprKind::Call(c) = &e.kind {
            self.any = true;
            let effs = self.ctx.call_effects(c, self.keys);
            self.out.extend(effs);
            for arg in &c.args {
                let (Some(place), Some(cap)) = (
                    crate::hir_analyses::relational::decompose::place_of(arg),
                    self.ctx.size_ceiling(arg),
                ) else {
                    continue;
                };
                if let Some(k) = self.keys.intern(Term::ContainerSize(place)) {
                    self.caps.push((k, cap));
                }
            }
            if let Some((callee, args, recv_fields)) = self.ctx.call_record(c, self.keys) {
                self.calls
                    .push(crate::hir_analyses::relational::cfg_types::PendingCall {
                        hir_node: e.id,
                        callee,
                        args,
                        recv_fields,
                    });
            }
        }
        walk_hir_expr(self, e);
    }
}

/// The bare place a binding term names (`Local`/`Param`), or `None`.
pub(super) fn place_of_binding(t: Term) -> Option<Place> {
    match t {
        Term::Local(id) => Some(Place::Local(id)),
        Term::Param(id) => Some(Place::Param(id)),
        _ => None,
    }
}

/// The class an allocation expression `new C()` constructs (`stack`/`heap`/
/// `shared` alloc), or `None` for any other rhs. (Arena allocation carries a
/// different payload; its constructions are not seeded here.)
pub(super) fn alloc_class(e: &HirExpr) -> Option<axle_hir::TypeId> {
    match &e.kind {
        HirExprKind::StackAlloc(a) | HirExprKind::HeapAlloc(a) | HirExprKind::SharedAlloc(a) => {
            Some(a.ty)
        }
        _ => None,
    }
}

/// Translate a self-rooted invariant term onto `place`: `Field`/`FieldLen` become
/// the place-rooted `PlaceField`/`PlaceFieldLen`; `Zero` and any other term are
/// unchanged.
pub(super) fn place_field(t: Term, place: Place) -> Term {
    match t {
        Term::Field(x) => Term::PlaceField(place, x),
        Term::FieldLen(x) => Term::PlaceFieldLen(place, x),
        other => other,
    }
}

/// Which phase the walk is in — Build assembles the graph + records; Stamp
/// re-walks the identical HIR and flips the guard of each elided access.
#[derive(Clone, Copy)]
pub(super) enum Mode {
    Build,
    Stamp,
}
