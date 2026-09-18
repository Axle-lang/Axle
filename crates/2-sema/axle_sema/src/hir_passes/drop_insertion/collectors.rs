//! Pre-walk collectors for drop-insertion, and the place vocabulary they
//! address storage by.
//!
//! Scope-exit cleanup must know, *before* the rewrite walk, which locals it
//! must **not** release, so it can pick the right shape without picking it
//! twice for one backing:
//!
//! - [`collect_locals`] — every local an exit value reads (so a
//!   returned binding is not freed under it).
//! - [`collect_transition_consumed`] — locals consumed by an `own ↔
//!   Shared<T>` transition (the transition lowering frees them itself).
//! - [`collect_explicit_freed`] — locals the author released by hand.
//! - [`collect_owning_enums`] — the enum types whose payload owns a resource.
//! - [`super::moved_out`] — the fourth, split out because it is the one that
//!   reasons about a callee rather than about this body alone.
//!
//! Each is a small `HirVisit` pass over the function body.
//!
//! The peelers at the bottom — [`peel_to_backed`], [`peel_to_local`],
//! [`init_reads_projection`] — are not collectors: they answer *which place*
//! an expression names, and they live beside the collectors because the
//! collectors and the ledger have to answer that question the same way. One
//! peeler underneath all three means the wrapper set cannot differ between
//! "which name is this" and "which local is this".

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirBlock, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind,
    HirType, HirTypeDef, LocalId, ParamId, TypeId,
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
use super::returns_fresh::{returns_single_owner, ReturnedStorage};

/// Enum `TypeId`s with ≥1 resource-owning payload field (`string` or an
/// owning object `HeapOwned<User>`) — a local of one gets a scope-exit
/// `DropEnumPayload`. A scalar-only / payload-free enum has nothing to drop,
/// so it is excluded. Keyed off [`HirType::enum_payload_owns_resource`], the
/// same predicate the declaration gate and the codegen drop lowering read.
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

/// Collect the locals that must outlive the scope-exit cleanup because the
/// value `expr` produces may name storage they own, or because a callee kept
/// one past its return.
///
/// The difference from [`collect_locals`] is the pruning at a call, and what
/// licenses it is the callee's own verdict — [`ReturnedStorage`], not the
/// shape of the call. A callee proven to hand the caller sole ownership
/// returns either an allocation minted on the path or an `own` argument given
/// back, so no *other* operand's storage can be the result: the receiver and
/// every borrowed argument are pruned and stay freeable. A callee that proves
/// nothing — a returned field, a returned receiver, a native body — keeps
/// every operand, because the result may be any of them.
///
/// Pruning a free function's borrowed arguments used to rest on "a borrowed
/// positional argument cannot be the return — E0513 forbids returning a
/// borrow". E0513 refuses returning the *parameter*, and says nothing about a
/// **field** of it: `fn f(h : Holder) : i8[] { return h.buf; }` passes it, and
/// `return f(h)` then freed `h` — and the buffer the caller had just been
/// handed — at the exit that pruned it. The callee's own verdict is what the
/// pruning asks now, inside the domain that verdict covers.
///
/// A method keeps every operand regardless, and the reason is worth its line:
/// the verdict says whether the result *is* an operand's storage, never
/// whether the result outlives that operand's release. `sock.getInputStream()`
/// hands back a fresh stream that is not the socket and dies with it.
pub(super) fn collect_exit_escaping_locals(
    expr: &HirExpr,
    callees: CalleeReturns<'_>,
) -> HashSet<LocalId> {
    let mut v = ExitEscapeCollector {
        locals: HashSet::new(),
        callees,
    };
    v.visit_expr(expr);
    v.locals
}

/// What the callees reachable from one expression promise: which arguments
/// they keep past return, and what their result is made of.
///
/// The two travel together everywhere this is read — neither answers the
/// escaping question alone — so they are one carrier rather than two
/// positionals a caller could pair wrongly.
#[derive(Clone, Copy)]
pub(super) struct CalleeReturns<'a> {
    pub(super) ownership: &'a OwnershipFacts,
    /// `returns_owned_fresh[fid.0]` — indexed by the position `resolve`
    /// answers with.
    pub(super) storage: &'a [ReturnedStorage],
}

impl CalleeReturns<'_> {
    /// What a call to `target` leaves the caller holding. An unresolved
    /// callee — a constructor, a builtin, a trait method, a lambda — answers
    /// [`ReturnedStorage::Unproven`], which keeps every operand.
    fn returned_storage(&self, target: &HirCallTarget) -> ReturnedStorage {
        self.ownership
            .resolve(target)
            .and_then(|fid| self.storage.get(fid as usize).copied())
            .unwrap_or(ReturnedStorage::Unproven)
    }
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

struct ExitEscapeCollector<'a> {
    locals: HashSet<LocalId>,
    callees: CalleeReturns<'a>,
}

impl HirVisit for ExitEscapeCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Local(id) => {
                self.locals.insert(*id);
            }
            // A callee proven to hand the caller sole ownership returns an
            // allocation minted on its path, or an `own` argument given back
            // — never anything else it was passed. So only the arguments it
            // keeps past return are walked: those must outlive the exit
            // whatever the result is, because the callee parked them. Every
            // other operand, the receiver included, is pruned and stays
            // freeable. A callee that proves nothing falls through to the
            // full walk below.
            // A **free function** proven to hand the caller sole ownership
            // returns an allocation minted on its path or an `own` argument
            // given back, so no borrowed argument can be the result and the
            // subtree is pruned. One that proves nothing keeps every operand:
            // it may return a *field* of one.
            //
            // The premise this replaced was "a borrowed positional argument
            // cannot be the return — E0513 forbids returning a borrow".
            // E0513 refuses returning the **parameter**, and says nothing
            // about a field of it, so `fn f(h : Holder) : i8[] { return
            // h.buf; }` passes it and `return f(h)` freed `h` — and the buffer
            // the caller had just been handed — at the exit that pruned it.
            //
            // The verdict answers only inside the domain it covers
            // ([`returns_single_owner`]); for a `string` it says "not my
            // question" and the convention answers, as `returns_owned_string`
            // owns that half.
            //
            // A **method** keeps every operand whatever the verdict says. The
            // verdict tells whether the result *is* an operand's storage, not
            // whether the result survives that operand's release, and a
            // receiver is where the difference lives: `sock.getInputStream()`
            // hands back a fresh stream that is not the socket and stops
            // working the moment the socket closes.
            HirExprKind::Call(c) if matches!(c.target, HirCallTarget::Function(_)) => {
                let may_be_any_operand = returns_single_owner(&expr.ty)
                    && !self
                        .callees
                        .returned_storage(&c.target)
                        .caller_solely_owns();
                if may_be_any_operand {
                    walk_hir_expr(self, expr);
                    return;
                }
                for (i, a) in c.args.iter().enumerate() {
                    if self.callees.ownership.retains_arg(&c.target, i) {
                        self.visit_expr(a);
                    }
                }
            }
            // An `ArrayConcat` (`[...a, b]` / `a + b` / `a.concat(b)`) allocates
            // a FRESH buffer and COPIES each segment into it — scalars by value,
            // `Shared<U>` by a per-slot `RefcountInc` (`copy_inc`), a borrowed
            // `string` by pointer. No operand's storage is aliased by the
            // result, so no source local escapes through it: pruning the subtree
            // keeps every spread/element source freeable (else a `return a + b`
            // or a block-valued concat would leak its source buffers — and their
            // per-slot `Shared` refs).
            HirExprKind::ArrayConcat { .. } => {}
            // `arr[i] = s` in a block's tail (or a `return`): the block's
            // value is `s`, and `s` is what escapes. The array is the
            // *destination*, not a way out — walking into the target's
            // receiver marked it escaping and suppressed its scope-exit
            // free, leaking the pointer buffer.
            //
            // Only when the escaping value is a `string`. A local array's
            // elements are classified `SlotOwnership::Borrowed`
            // (`walker_ops::classify_array_element`), so its cleanup is
            // `ArrayElementCleanup::None`: freeing the buffer frees the
            // pointers, never the strings they point at, and the escaped
            // handle survives untouched.
            //
            // Every other element type keeps the old behaviour, and must:
            // an owning element (`HeapOwned<U>[]`, `Shared<U>[]`) carries a
            // real per-slot cleanup, so freeing the array *would* free the
            // value that just escaped. The narrow gate is the whole
            // soundness argument — widening it past `string` reopens a
            // use-after-free.
            HirExprKind::Assign(a)
                if matches!(a.target, HirLValue::Index { .. })
                    && matches!(a.value.ty, HirType::String) =>
            {
                if let HirLValue::Index { idx, .. } = &a.target {
                    self.visit_expr(idx);
                }
                self.visit_expr(&a.value);
            }
            _ => walk_hir_expr(self, expr),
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
/// fact to be filed against. While it had none, `let b = xs` reached nothing to
/// collapse onto, the ledger read `b` as a fresh owner, and the buffer was freed
/// once here and once by the caller. `self` is a parameter too, which is why the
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
mod exit_escape_tests {
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{CallEffect, FunctionId, HirCallExpr, HirNodeId, HirType};

    use super::*;

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::I8)),
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// `f(arg)` calling `FunctionId(0)`; `arg` is its only parameter. Its
    /// result is a single-owner pointer, the domain the callee verdict
    /// arbitrates — a `string` result is `returns_owned_string`'s question and
    /// would exercise the fallback instead.
    fn call_fn0(arg: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(100),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::I8)),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![arg],
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        )
    }

    /// The callee's verdict, paired with its parameter conventions.
    fn callees<'a>(
        ownership: &'a OwnershipFacts,
        storage: &'a [ReturnedStorage],
    ) -> CalleeReturns<'a> {
        CalleeReturns { ownership, storage }
    }

    #[test]
    fn test_collect_exit_escaping_prunes_borrowed_arg_of_a_proven_callee() {
        // `return f(buf)` where `f` is proven to mint its result: nothing it
        // was passed can be that result, so `buf` is pruned and stays
        // freeable.
        let facts = OwnershipFacts::from_tables(vec![vec![OwnershipKind::Borrowed]], Vec::new());
        let storage = [ReturnedStorage::FreshAlloc];
        let escaping = collect_exit_escaping_locals(&call_fn0(local(7)), callees(&facts, &storage));
        assert!(!escaping.contains(&LocalId::new(7)));
    }

    /// The pruning above is licensed by the verdict and by nothing else. A
    /// callee that proves nothing may return a **field** of what it was
    /// passed — `fn f(h : Holder) : i8[] { return h.buf; }` — which E0513
    /// does not refuse, so pruning on the argument's convention alone freed
    /// the buffer the caller had just been handed.
    #[test]
    fn test_collect_exit_escaping_keeps_borrowed_arg_of_an_unproven_callee() {
        let facts = OwnershipFacts::from_tables(vec![vec![OwnershipKind::Borrowed]], Vec::new());
        let storage = [ReturnedStorage::Unproven];
        let escaping = collect_exit_escaping_locals(&call_fn0(local(7)), callees(&facts, &storage));
        assert!(escaping.contains(&LocalId::new(7)));
    }

    #[test]
    fn test_collect_exit_escaping_keeps_own_arg_a_proven_callee_parks() {
        // An `own` argument outlives the call whatever the result is: the
        // callee took ownership of it, so the exit must not release it.
        let facts = OwnershipFacts::from_tables(vec![vec![OwnershipKind::Owned]], Vec::new());
        let storage = [ReturnedStorage::FreshAlloc];
        let escaping = collect_exit_escaping_locals(&call_fn0(local(7)), callees(&facts, &storage));
        assert!(escaping.contains(&LocalId::new(7)));
    }

    /// Outside the verdict's domain a `string` result is somebody else's
    /// question, so the argument's own convention answers and a borrowed one
    /// is pruned — the reading that keeps every `string`-returning stdlib call
    /// from holding its operands alive.
    #[test]
    fn test_collect_exit_escaping_prunes_a_borrowed_arg_of_a_string_returning_callee() {
        let facts = OwnershipFacts::from_tables(vec![vec![OwnershipKind::Borrowed]], Vec::new());
        let storage = [ReturnedStorage::Unproven];
        let mut call = call_fn0(local(7));
        call.ty = HirType::String;
        let escaping = collect_exit_escaping_locals(&call, callees(&facts, &storage));
        assert!(!escaping.contains(&LocalId::new(7)));
    }

    #[test]
    fn test_collect_exit_escaping_keeps_directly_returned_local() {
        // `return buf` — the local IS the value, never freeable.
        let facts = OwnershipFacts::from_tables(Vec::new(), Vec::new());
        let escaping = collect_exit_escaping_locals(&local(7), callees(&facts, &[]));
        assert!(escaping.contains(&LocalId::new(7)));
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
