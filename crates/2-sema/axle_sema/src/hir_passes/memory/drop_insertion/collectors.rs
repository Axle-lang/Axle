//! Pre-walk collectors for drop-insertion, and the place vocabulary they
//! address storage by.
//!
//! Scope-exit cleanup must know, *before* the rewrite walk, which locals it
//! must **not** release, so it can pick the right shape without picking it
//! twice for one backing. Each collector is a small `HirVisit` pass over the
//! function body; [`super::moved_out`] is the one that reasons about a callee
//! rather than about this body alone, and [`super::exit_retention`] the one that
//! reasons about what an exit hands out.
//!
//! The peelers at the bottom — [`peel_to_backed`], [`peel_to_local`],
//! [`init_reads_projection`] — are not collectors: they answer *which place*
//! an expression names, and they live beside the collectors because the
//! collectors and the ledger have to answer that question the same way. One
//! peeler underneath all three means the wrapper set cannot differ between
//! "which name is this" and "which local is this".

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};
use axle_hir::{
    CaptureSource, HirBlock, HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind,
    HirTypeDef, LocalId, ParamId, TypeId,
};

use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::place::alias;
/// The place vocabulary this module addresses field storage by, from the
/// shared fact layer, so a field read parked in a local and the store that
/// later displaces its value (`field_store`) name one place, never two.
pub(crate) use axle_hir_facts::place::receiver::{
    lvalue_field_key, projection_field_key, PlaceRoot,
};

use super::release::Backed;

/// Enum `TypeId`s with ≥1 resource-owning payload field (`string` or an
/// owning object `HeapOwned<User>`) — a local of one gets a scope-exit
/// `DropEnumPayload`. A scalar-only / payload-free enum has nothing to drop,
/// so it is excluded. Keyed off [`axle_hir::HirType::enum_payload_owns_resource`],
/// the same predicate the declaration gate and the codegen drop lowering read.
pub(super) fn collect_owning_enums(program: &HirProgram) -> HashSet<TypeId> {
    program
        .types
        .iter()
        .filter_map(|(id, def)| match def {
            HirTypeDef::Enum { variants, .. }
                if variants
                    .iter()
                    .any(|v| v.fields.iter().any(|t| t.enum_payload_owns_resource())) =>
            {
                Some(*id)
            }
            _ => None,
        })
        .collect()
}

/// Collect every `LocalId` referenced (read) anywhere inside `expr`.
pub(super) fn collect_locals(expr: &HirExpr) -> HashSet<LocalId> {
    axle_hir::collect_local_reads(expr)
}

/// The locals the body names anywhere but as the receiver of an index or of
/// `.length`.
///
/// A buffer named only that way is read and written through and never handed to
/// another name, so nothing can outlive the scope that owns it and its release
/// is the one fact its initialiser states. Any other appearance — a `let`
/// initialiser, an assignment source, an argument, a return, a capture — may
/// hand the storage to a name with a different lifetime, and the local keeps the
/// release that reads the buffer's header instead.
pub(super) fn collect_named_beyond_indexing(body: &HirBlock) -> HashSet<LocalId> {
    struct Named(HashSet<LocalId>);

    impl Named {
        fn is_local(expr: &HirExpr) -> bool {
            matches!(expr.kind, HirExprKind::Local(_))
        }
    }

    impl HirVisit for Named {
        fn visit_expr(&mut self, expr: &HirExpr) {
            match &expr.kind {
                HirExprKind::Local(id) => {
                    self.0.insert(*id);
                }
                HirExprKind::Index(index) if Self::is_local(&index.receiver) => {
                    self.visit_expr(&index.idx);
                }
                HirExprKind::ArrayLen(len) if Self::is_local(&len.receiver) => {}
                _ => walk_hir_expr(self, expr),
            }
        }

        fn visit_lvalue(&mut self, lvalue: &HirLValue) {
            match lvalue {
                HirLValue::Index { receiver, idx, .. } if Self::is_local(receiver) => {
                    self.visit_expr(idx);
                }
                _ => walk_hir_lvalue(self, lvalue),
            }
        }

        fn visit_capture_source(&mut self, source: &CaptureSource) {
            if let CaptureSource::Local(id) = source {
                self.0.insert(*id);
            }
        }
    }

    let mut named = Named(HashSet::new());
    named.visit_block(body);
    named.0
}

/// Collect every local that is the direct operand of an `own ↔
/// Shared<T>` transition (`ShareOwned` / `TryUnwrapShared`). The
/// transition lowering frees / drops that operand itself, so the
/// cleanup walker must skip its scope-exit release to avoid a
/// double-free.
pub(super) fn collect_transition_consumed(body: &HirBlock) -> HashSet<LocalId> {
    let mut v = TransitionConsumedCollector::default();
    v.visit_block(body);
    v.consumed
}

/// Collect every local released by an explicit `free(local)` statement.
/// `handle_stmt` does not consume `HirStmtKind::Free`, so a binding the
/// user frees by hand must be skipped by the scope-exit array drop —
/// registering it too would double-free.
pub(super) fn collect_explicit_freed(body: &HirBlock) -> HashSet<LocalId> {
    let mut v = ExplicitFreeCollector::default();
    v.visit_block(body);
    v.freed
}

/// Collect every handle local whose registry index this body reads out as a
/// bare `i64` (`inp.rawHandle()`).
///
/// Past that call the index is a number, and nothing in the HIR follows a
/// number: `new Wire(inp.rawHandle(), false)` outlives `inp`'s scope and reads
/// through the slot after it. So the scope releases nothing — the index has an
/// owner this pass cannot name, which is the same verdict a move out gets and
/// for the same reason.
///
/// Which way it errs: towards leaking. A handle whose index merely *passes*
/// through an integer and is never stored keeps its slot to the end of the
/// program, where releasing it under a live reader hands the same `i64` back
/// twice — `handles::release` reconstructs a `Box`, so that is a double free.
///
/// The method is named rather than shaped — `raw_index_fns` is keyed off
/// [`axle_hir::naming::HANDLE_RAW_INDEX_METHOD`] — because the operation is
/// defined by what it does to ownership and not by any signature, exactly as
/// the release method is.
pub(super) fn collect_handle_index_escapes(
    body: &HirBlock,
    facts: &OwnershipFacts,
    raw_index_fns: &HashSet<u32>,
) -> HashSet<LocalId> {
    let mut v = HandleIndexEscapeCollector {
        escaped: HashSet::new(),
        facts,
        raw_index_fns,
    };
    v.visit_block(body);
    v.escaped
}

struct HandleIndexEscapeCollector<'a> {
    escaped: HashSet<LocalId>,
    facts: &'a OwnershipFacts,
    raw_index_fns: &'a HashSet<u32>,
}

impl HirVisit for HandleIndexEscapeCollector<'_> {
    fn visit_expr_post(&mut self, expr: &HirExpr) {
        let HirExprKind::Call(c) = &expr.kind else {
            return;
        };
        let reads_the_index = self
            .facts
            .resolve(&c.target)
            .is_some_and(|fid| self.raw_index_fns.contains(&fid));
        if !reads_the_index {
            return;
        }
        // The receiver is the first argument. Only a local is collected: a
        // borrowed parameter is withheld already (`Withheld::CallerOwned`),
        // and an `own` one reaches the walk through the entry binding
        // `own_params` mints, which is a local like any other.
        if let Some(local) = c.args.first().and_then(peel_to_local) {
            self.escaped.insert(local);
        }
    }
}

#[derive(Default)]
struct TransitionConsumedCollector {
    consumed: HashSet<LocalId>,
}

impl HirVisit for TransitionConsumedCollector {
    fn visit_expr_post(&mut self, expr: &HirExpr) {
        let transition = match &expr.kind {
            HirExprKind::ShareOwned(inner) => Some(inner.as_ref()),
            HirExprKind::TryUnwrapShared(u) => Some(u.inner.as_ref()),
            _ => None,
        };
        if let Some(inner) = transition {
            if let HirExprKind::Local(id) = inner.kind {
                self.consumed.insert(id);
            }
        }
    }
}

#[derive(Default)]
struct ExplicitFreeCollector {
    freed: HashSet<LocalId>,
}

impl HirVisit for ExplicitFreeCollector {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Free(e) = &stmt.kind {
            if let HirExprKind::Local(id) = e.kind {
                self.freed.insert(id);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

/// The **name** an expression ultimately reads, when it names one
/// (`a = c`, `a = xs`, `a = self`, `a = c as T`, `a = *&c`, `a = { …; c }`).
/// Anything else — an allocation, a call, a field read — returns `None`.
///
/// A parameter is a name here, not a gap. Storage a parameter reaches was
/// allocated by the caller, and whether this scope may release it is a fact the
/// caller's convention settles — but only if the parameter has a name for that
/// fact to be filed against. Without one, `let b = xs` reaches nothing to
/// collapse onto, the ledger reads `b` as a fresh owner, and the buffer would be
/// freed once here and once by the caller. `self` is a parameter too, which is why the
/// receiver id is threaded in rather than the `SelfExpr` arm answering `None`;
/// [`axle_hir_facts::ownership::param::capture::place_root`] resolves the same two
/// spellings to the same two names.
///
/// The wrapper set is [`alias::peel_transparent`], shared with the two
/// sibling classifiers below so all three answer over the same notion of
/// "the same place". Missing a wrapper here makes an aliasing binding look
/// like a fresh owner and registers a second teardown on one allocation.
pub(super) fn peel_to_backed(expr: &HirExpr, self_param: Option<ParamId>) -> Option<Backed> {
    match &alias::peel_transparent(expr).kind {
        HirExprKind::Local(id) => Some(Backed::Local(*id)),
        HirExprKind::Param(id) => Some(Backed::Param(*id)),
        HirExprKind::SelfExpr => self_param.map(Backed::Param),
        _ => None,
    }
}

/// [`peel_to_backed`] narrowed to a local — the question a consumer keyed by
/// `LocalId` asks. One peeler underneath, so the wrapper set cannot differ
/// between "which name is this" and "which local is this".
pub(super) fn peel_to_local(expr: &HirExpr) -> Option<LocalId> {
    match peel_to_backed(expr, None) {
        Some(Backed::Local(id)) => Some(id),
        _ => None,
    }
}

/// `true` when `expr` reads a value **out of a container** through a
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
/// [`alias::peel_transparent`] first, so the projection is recognised through
/// them too.
pub(super) fn init_reads_projection(expr: &HirExpr) -> bool {
    matches!(
        alias::peel_transparent(expr).kind,
        HirExprKind::Field(_) | HirExprKind::SafeField(_) | HirExprKind::Index(_)
    )
}

/// Collects every `target = src` reassignment between two bare locals
/// reachable in an expression — the top-level `a = c` *and* one nested in
/// a compound expression, an argument, or a value-position block arm — so
/// the single-owner alias defuse is not blind to a reassignment buried
/// below the statement root. A non-local target or a non-peelable RHS is
/// skipped (it cannot collapse a single-owner backing).
#[derive(Default)]
pub(super) struct AssignPairs {
    pub(super) pairs: Vec<AssignedName>,
}

/// One `target = src` between two locals, with the node it was written at.
///
/// The id travels with the pair because two passes over the same store have to
/// agree: the one that moves the name in the ledger, and the one that decides
/// whether the superseded buffer is reclaimed before the store. A nested
/// assign is reached through the expression walk, so the enclosing statement's
/// id cannot stand in for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct AssignedName {
    pub(super) at: axle_hir::HirNodeId,
    pub(super) target: LocalId,
    pub(super) src: LocalId,
}

impl HirVisit for AssignPairs {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let (Some(target), Some(src)) =
                (assign.target.as_local(), peel_to_local(&assign.value))
            {
                self.pairs.push(AssignedName {
                    at: expr.id,
                    target,
                    src,
                });
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod peel_tests {
    use axle_diagnostics::Span;
    use axle_hir::{CastKind, HirNodeId, HirType};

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
        let cast = ex(HirExprKind::Cast(axle_hir::HirCastExpr {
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
            peel_to_local(&ex(HirExprKind::Param(ParamId::new(0)))),
            None
        );
        assert_eq!(
            peel_to_local(&ex(HirExprKind::Local(LocalId::new(5)))),
            Some(LocalId::new(5))
        );
    }
}
