//! Pre-walk collectors for drop-insertion, and the place vocabulary they
//! address storage by.
//!
//! Scope-exit cleanup must know, *before* the rewrite walk, which locals it
//! must **not** release, so it can pick the right shape without picking it
//! twice for one backing. Each collector is a small `HirVisit` pass over the
//! function body; `bindings::moved_out` is the one that reasons about a callee
//! rather than about this body alone, and `walk::exit_retention` the one that
//! reasons about what an exit hands out.
//!
//! The peelers at the bottom — [`peel_to_backed`], [`HirExpr::peel_to_local`],
//! [`init_reads_projection`] — are not collectors: they answer *which place*
//! an expression names, and they live beside the collectors because the
//! collectors and the ledger have to answer that question the same way. One
//! peeler underneath all three means the wrapper set cannot differ between
//! "which name is this" and "which local is this".

use std::collections::HashSet;
use std::mem;

use axle_hir_core::ids::{HirNodeId, LocalId, ParamId, TypeId};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

/// The place vocabulary this module addresses field storage by, from the
/// shared fact layer, so a field read parked in a local and the store that
/// later displaces its value (`field_store`) name one place, never two.
pub(crate) use axle_sema_facts::place::receiver::{FieldHolder, RootedField};

use crate::hir_passes::memory::drop_insertion::ledger::release::Backed;
use crate::hir_passes::memory::drop_insertion::position::discarded_value::VisitDiscarded;
use crate::hir_passes::memory::drop_insertion::position::BlockPosition;
use crate::hir_passes::memory::drop_insertion::position::StoreSite;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// Enum `TypeId`s with ≥1 resource-owning payload field (`string` or an
/// owning object `HeapOwned<User>`) — a local of one gets a scope-exit
/// `DropEnumPayload`. A scalar-only / payload-free enum has nothing to drop,
/// so it is excluded.
///
/// Keyed off [`axle_hir_core::ty::HirType::enum_payload_owns_resource`], the same
/// predicate the declaration gate and the codegen drop lowering read.
pub(super) fn collect_owning_enums(program: &HirProgram) -> HashSet<TypeId> {
    program
        .types
        .iter()
        .filter_map(|(id, def)| match def {
            HirTypeDef::Enum { variants, .. } => variants
                .iter()
                .any(|v| v.fields.iter().any(|t| t.enum_payload_owns_resource()))
                .then_some(*id),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Alias { .. } => None,
        })
        .collect()
}

/// The **name** an expression ultimately reads, when it names one
/// (`a = c`, `a = xs`, `a = self`, `a = c as T`, `a = *&c`, `a = { …; c }`).
/// Anything else — an allocation, a call, a field read — returns `None`.
///
/// A parameter is a name here, not a gap. Storage a parameter reaches was
/// allocated by the caller, and whether this scope may release it is a fact the
/// caller's convention settles — but only if the parameter has a name for that
/// fact to be filed against. Without one, `let b = xs` reaches nothing to
/// collapse onto, the ledger reads `b` as a fresh owner, and the buffer would
/// be freed once here and once by the caller.
///
/// `self` is a parameter too, which is why the receiver id is threaded in
/// rather than the `SelfExpr` arm answering `None`;
/// [`axle_sema_facts::ownership::param::capture::place_root`] resolves the same
/// two spellings to the same two names.
///
/// The wrapper set is [`HirExpr::peel_transparent`], shared with the two
/// sibling classifiers below so all three answer over the same notion of
/// "the same place". Missing a wrapper here makes an aliasing binding look
/// like a fresh owner and registers a second teardown on one allocation.
pub(in super::super) fn peel_to_backed(
    expr: &HirExpr,
    self_param: Option<ParamId>,
) -> Option<Backed> {
    match &expr.peel_transparent().kind {
        HirExprKind::Local(id) => Some(Backed::Local(*id)),
        HirExprKind::Param(id) => Some(Backed::Param(*id)),
        HirExprKind::SelfExpr => self_param.map(Backed::Param),
        _ => None,
    }
}

/// field or element projection (peeling `Cast`), e.g. `obj.buf` or
/// `arr[i]`. Such a read copies a pointer to storage the container owns,
/// not storage the binding owns: a class's `T[]` / `Weak<T>` field is
/// released by the container's (synthesised) destructor, so a binding
/// initialised from a projection of one already has a releaser and must
/// not register a second scope-exit release of the same backing — that is
/// the double-free `peel_to_local` alone cannot see (it returns `None` for
/// a projection, so the projection binding was wrongly treated as a fresh
/// owner). Does NOT peel through `Local`: a bare `let b = a` re-bind is the
/// `peel_to_local` alias path, handled separately. The transparent wrappers
/// around the projection (`*&obj.buf`, `{ …; obj.buf }`) are stripped by
/// [`HirExpr::peel_transparent`] first, so the projection is recognised through
/// them too.
pub(in super::super) fn init_reads_projection(expr: &HirExpr) -> bool {
    matches!(
        expr.peel_transparent().kind,
        HirExprKind::Field(_) | HirExprKind::SafeField(_) | HirExprKind::Index(_)
    )
}

/// Every store into a local reachable in an expression that gives it storage
/// another local names — the top-level `a = c` *and* one nested in a compound
/// expression, an argument, or a value-position block arm, so a reassignment
/// buried below the statement root is not missed.
///
/// `a = c.itself()` is `a = c` when the callee hands its argument back: the two
/// are told apart by nothing the release depends on.
#[derive(Debug, Default)]
pub(in super::super) struct StoredNames {
    /// The stores of exactly one local.
    pub(in super::super) pairs: Vec<(StoreSite, AssignedName)>,
    /// The stores of what may be a local's storage, or may be another's.
    pub(in super::super) possible: Vec<(StoreSite, PossibleNames)>,
}

/// One store whose value may be, or lie in, the storage of any of `sources`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct PossibleNames {
    pub(in super::super) target: LocalId,
    pub(in super::super) sources: Vec<LocalId>,
}

impl StoredNames {
    /// The stores of `expr`, outermost first, read against what each callee hands back.
    ///
    /// Where the value of `expr` is dropped, a block of it is a statement block: the walk
    /// settles its stores one by one, and none of them is a store of `expr`.
    pub(in super::super) fn of(
        expr: &HirExpr,
        position: BlockPosition,
        results: CalleeReturns<'_>,
    ) -> Self {
        let mut scan = StoreScan {
            results,
            site: match expr.kind {
                HirExprKind::Assign(_) => StoreSite::Statement,
                _ => StoreSite::Nested,
            },
            found: Self::default(),
        };
        match position {
            BlockPosition::Statement => scan.visit_discarded_expr(expr),
            BlockPosition::Value => scan.visit_expr(expr),
        }
        scan.found
    }
}

struct StoreScan<'a> {
    results: CalleeReturns<'a>,
    /// Where the expression about to be visited sits: only the root is the
    /// statement itself.
    site: StoreSite,
    found: StoredNames,
}

/// One `target = src` between two locals, with the node it was written at.
///
/// The id travels with the pair because two passes over the same store have to
/// agree: the one that moves the name in the ledger, and the one that decides
/// whether the superseded buffer is reclaimed before the store. A nested
/// assign is reached through the expression walk, so the enclosing statement's
/// id cannot stand in for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) struct AssignedName {
    pub(in super::super) at: HirNodeId,
    pub(in super::super) target: LocalId,
    pub(in super::super) src: LocalId,
}

impl StoreScan<'_> {
    fn note_store(&mut self, site: StoreSite, at: HirNodeId, target: LocalId, value: &HirExpr) {
        match self.results.local_that_is(value) {
            Some(src) => {
                let pair = AssignedName { at, target, src };
                self.found.pairs.push((site, pair));
            }
            None => {
                let sources = self.results.locals_reached_by(value);
                let store = PossibleNames { target, sources };
                self.found.possible.push((site, store));
            }
        }
    }
}

impl VisitDiscarded for StoreScan<'_> {
    fn visit_statement_block(&mut self, _block: &HirBlock) {}
}

impl HirVisit for StoreScan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        let site = mem::replace(&mut self.site, StoreSite::Nested);
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let Some(target) = assign.target.as_local() {
                self.note_store(site, expr.id, target, &assign.value);
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod peel_tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ops::CastKind;
    use axle_hir_core::ty::HirType;

    use super::*;

    fn ex(kind: HirExprKind) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::I64)),
            kind,
        )
    }

    /// A local reads as itself — the case that always worked.
    #[test]
    fn test_peel_to_backed_names_a_local() {
        let e = ex(HirExprKind::Local(LocalId::new(3)));
        assert_eq!(
            peel_to_backed(&e, None),
            Some(Backed::Local(LocalId::new(3)))
        );
    }

    /// A parameter is a name, not a gap. While it answered `None`, a
    /// `let b = xs` re-bind found no backing to collapse onto and was granted a
    /// release of the caller's buffer.
    #[test]
    fn test_peel_to_backed_names_a_parameter() {
        let e = ex(HirExprKind::Param(ParamId::new(0)));
        assert_eq!(
            peel_to_backed(&e, None),
            Some(Backed::Param(ParamId::new(0)))
        );
    }

    /// `self` is a parameter, and resolves to the same name the receiver id
    /// denotes — the two spellings must not reach two backings.
    #[test]
    fn test_peel_to_backed_resolves_self_to_the_receiver_parameter() {
        let e = ex(HirExprKind::SelfExpr);
        let recv = ParamId::new(0);
        assert_eq!(peel_to_backed(&e, Some(recv)), Some(Backed::Param(recv)));
        assert_eq!(
            peel_to_backed(&e, None),
            None,
            "with no receiver there is no parameter for `self` to be"
        );
    }

    /// The wrappers are peeled for a parameter exactly as for a local, since
    /// both go through one peeler — `let b = xs as T` aliases too.
    #[test]
    fn test_peel_to_backed_peels_a_cast_over_a_parameter() {
        let inner = ex(HirExprKind::Param(ParamId::new(1)));
        let cast = ex(HirExprKind::Cast(axle_hir::expr::HirCastExpr {
            expr: Box::new(inner),
            to: HirType::I64,
            kind: CastKind::Reinterpret,
            narrowing_fit: Default::default(),
            signedness: Default::default(),
        }));
        assert_eq!(
            peel_to_backed(&cast, None),
            Some(Backed::Param(ParamId::new(1)))
        );
    }

    /// An allocation is nobody's alias — it must stay `None`, or every fresh
    /// buffer would collapse onto whatever name came before it.
    #[test]
    fn test_peel_to_backed_refuses_a_non_place() {
        let e = ex(HirExprKind::NullLiteral);
        assert_eq!(peel_to_backed(&e, None), None);
    }

    /// `peel_to_local` is the same peeler narrowed: a parameter is a name, but
    /// not a *local* one, so the `LocalId`-keyed consumers still see `None`.
    #[test]
    fn test_peel_to_local_narrows_away_a_parameter() {
        assert_eq!(
            (ex(HirExprKind::Param(ParamId::new(0)))).peel_to_local(),
            None
        );
        assert_eq!(
            (ex(HirExprKind::Local(LocalId::new(5)))).peel_to_local(),
            Some(LocalId::new(5))
        );
    }
}
