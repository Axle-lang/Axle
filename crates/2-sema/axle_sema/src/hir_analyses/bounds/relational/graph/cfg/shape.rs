//! Shape recognition the constraint-CFG builder consults before recording a
//! node: the per-call `ContainerSize` effect scan, which [`Place`] a term is
//! rooted at, and which class a `new C()` allocates.
//!
//! Split out of the builder so the parent holds graph *construction* and this
//! holds the "what does this HIR shape mean" queries — one responsibility each.

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind, ParamId};

use crate::hir_analyses::relational::domain::decompose;
use crate::hir_analyses::relational::domain::terms::{KeyMap, Place, Term};
use crate::hir_analyses::relational::graph::cfg_types::{CsEffect, PendingCall};
use crate::hir_analyses::relational::interproc::size_ctx::SizeCtx;

/// A walk that records, for every call in an expression, its `ContainerSize`
/// size-effects and the resolved call record the interprocedural entry-fact
/// queries (both interning terms into `keys`), plus whether any call was seen.
pub(super) struct CallEffectScan<'a> {
    pub(super) ctx: &'a SizeCtx<'a>,
    pub(super) keys: &'a mut KeyMap,
    pub(super) out: &'a mut Vec<(u32, CsEffect)>,
    /// Each resolved call, as a record still waiting for the id the builder
    /// will mint for the node it is being described as part of.
    pub(super) calls: &'a mut Vec<PendingCall>,
    /// Whether the scanned expression contained any call at all — the barrier
    /// signal the node's kill set reads.
    pub(super) any: bool,
    /// `(container_size_key, ceiling)` for every container argument whose class
    /// exposes a width-capped `.size()`. A type-level fact about the term, not
    /// about this node, so the builder merges it into the function-wide table.
    pub(super) caps: &'a mut Vec<(Term, i128)>,
    /// The enclosing function's receiver — a `self.<f>` receiver is the
    /// self-rooted `Field` spelling only for it.
    pub(super) recv: Option<ParamId>,
}
impl HirVisit for CallEffectScan<'_> {
    fn visit_expr(&mut self, e: &HirExpr) {
        if let HirExprKind::Call(c) = &e.kind {
            self.any = true;
            let effs = self.ctx.call_effects(c, self.keys);
            self.out.extend(effs);
            for arg in &c.args {
                let (Some(place), Some(cap)) =
                    (decompose::place_of(arg), self.ctx.size_ceiling(arg))
                else {
                    continue;
                };
                let size = Term::ContainerSize(place);
                if self.keys.intern(size).is_some() {
                    self.caps.push((size, cap));
                }
            }
            if let Some((callee, args, recv_fields)) = self.ctx.call_record(c, self.keys, self.recv)
            {
                self.calls.push(PendingCall {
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

impl Mode {
    /// Whether this pass assembles facts. Stamp re-walks the identical HIR to
    /// flip the guards and establishes nothing.
    pub(super) fn is_build(self) -> bool {
        matches!(self, Mode::Build)
    }
}
