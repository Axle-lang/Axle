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
//! - [`collect_handle_index_escapes`] — handle locals whose registry index the
//!   body read out as a bare `i64`, after which nothing follows it.
//! - [`collect_owning_enums`] — the enum types whose payload owns a resource.
//! - [`super::moved_out`] — the last of them, split out because it is the one
//!   that reasons about a callee rather than about this body alone.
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
    HirBlock, HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind, HirType,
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
use super::returns_fresh::returns_single_owner;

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
/// The difference from [`collect_locals`] is the pruning at a call, and the
/// domain of the result is what decides it. A call whose result is storage the
/// caller comes to solely own ([`returns_single_owner`]) keeps **every**
/// operand: nothing here says what is *reachable from* that result, and
/// reachability is the question — a callee may mint a fresh object whose field
/// is an argument's buffer. Outside that domain the ownership is another
/// pass's (`returns_owned_string` owns the `string` half), and only the
/// arguments the callee keeps past return are walked.
///
/// No verdict about the result's *identity* licenses the pruning, and two
/// readings that thought one did are why: "a borrowed argument cannot be the
/// return, E0513 forbids it" — E0513 refuses returning the *parameter* and
/// says nothing about a field of it; and "the result is a fresh allocation, so
/// it is not an argument" — which is true of the object and says nothing about
/// what it points at. Both freed a buffer the caller had just been handed.
pub(super) fn collect_exit_escaping_locals(
    expr: &HirExpr,
    facts: &OwnershipFacts,
) -> HashSet<LocalId> {
    let mut v = ExitEscapeCollector {
        locals: HashSet::new(),
        facts,
    };
    v.visit_expr(expr);
    v.locals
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

struct ExitEscapeCollector<'a> {
    locals: HashSet<LocalId>,
    facts: &'a OwnershipFacts,
}

impl HirVisit for ExitEscapeCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Local(id) => {
                self.locals.insert(*id);
            }
            // A call whose result is a single owner the caller comes to hold
            // keeps every operand. Nothing available here says what is
            // *reachable from* that result, and reachability is the question:
            //
            //     fn inner(h : Holder) : Wrapper { return new Wrapper(h.buf); }
            //     fn outer(x : Wrapper) : i8[]    { return x.w; }
            //     return outer(inner(h));
            //
            // `inner` is proven to mint its result — the `Wrapper` is fresh and
            // is not `h` — and its field is `h`'s buffer all the same. E0513
            // refuses returning a borrowed *parameter*, not storing a borrow of
            // its field into a fresh object. Pruning `h` on the freshness of
            // the result released the buffer the caller was handed.
            //
            // The rule that pruned on the argument's convention instead read
            // one word too few in the same way: `fn f(h : Holder) : i8[] {
            // return h.buf; }` passes E0513 and `return f(h)` freed `h`.
            //
            // So: hold them. A leak is the direction this pass errs in
            // everywhere else, and closing it needs a reachability fact —
            // `bugs.md` §103 — that nothing computes.
            //
            // Outside the single-owner domain the question is not this pass's:
            // a `string` result belongs to `returns_owned_string`, and there
            // the argument's own convention answers, as it did before. Reading
            // the two as one holds the operands of every string-returning call
            // alive, which leaks them.
            HirExprKind::Call(c) if !returns_single_owner(&expr.ty) => {
                for (i, a) in c.args.iter().enumerate() {
                    if self.facts.retains_arg(&c.target, i) {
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
    use axle_hir::{CallEffect, FunctionId, HirCallExpr, HirCallTarget, HirNodeId, HirType};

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

    #[test]
    fn test_collect_exit_escaping_keeps_a_borrowed_arg_of_an_in_domain_call() {
        // `return f(buf)` where the result is storage the caller comes to own:
        // `buf` is held, whatever `f` proves about the result's identity.
        // Nothing here says what is *reachable from* that result, and a fresh
        // object with a field pointing into `buf` is the counterexample.
        let facts = OwnershipFacts::from_tables(vec![vec![OwnershipKind::Borrowed]], Vec::new());
        let escaping = collect_exit_escaping_locals(&call_fn0(local(7)), &facts);
        assert!(escaping.contains(&LocalId::new(7)));
    }

    #[test]
    fn test_collect_exit_escaping_keeps_own_arg_a_proven_callee_parks() {
        // An `own` argument outlives the call whatever the result is: the
        // callee took ownership of it, so the exit must not release it.
        let facts = OwnershipFacts::from_tables(vec![vec![OwnershipKind::Owned]], Vec::new());
        let escaping = collect_exit_escaping_locals(&call_fn0(local(7)), &facts);
        assert!(escaping.contains(&LocalId::new(7)));
    }

    /// Outside the verdict's domain a `string` result is somebody else's
    /// question, so the argument's own convention answers and a borrowed one
    /// is pruned — the reading that keeps every `string`-returning stdlib call
    /// from holding its operands alive.
    #[test]
    fn test_collect_exit_escaping_prunes_a_borrowed_arg_of_a_string_returning_callee() {
        let facts = OwnershipFacts::from_tables(vec![vec![OwnershipKind::Borrowed]], Vec::new());
        let mut call = call_fn0(local(7));
        call.ty = HirType::String;
        let escaping = collect_exit_escaping_locals(&call, &facts);
        assert!(!escaping.contains(&LocalId::new(7)));
    }

    #[test]
    fn test_collect_exit_escaping_keeps_directly_returned_local() {
        // `return buf` — the local IS the value, never freeable.
        let facts = OwnershipFacts::from_tables(Vec::new(), Vec::new());
        let escaping = collect_exit_escaping_locals(&local(7), &facts);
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

/// The exit-escape rule under the shapes that compose it.
///
/// The rule has three independent axes — the callee's verdict, whether the
/// result type is in the domain that verdict covers, and each argument's own
/// convention — and the bug it was written for lived in a combination, not in
/// any one of them. These pin the combinations: a call inside a call, one local
/// reaching the exit through two operands at once, a target nothing resolves,
/// and the shapes that are pruned whole.
#[cfg(test)]
mod exit_escape_composition_tests {
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        CallEffect, FunctionId, HirAllocStrategy, HirArraySegment, HirCallExpr, HirCallTarget,
        HirNodeId, HirType, MethodId, TypeId,
    };

    use super::*;

    fn owned_i8() -> HirType {
        HirType::HeapOwned(Box::new(HirType::I8))
    }

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            owned_i8(),
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// A call to `target` with `args`, yielding `ty`.
    fn call(target: HirCallTarget, args: Vec<HirExpr>, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(900),
            Span::dummy(),
            ty,
            HirExprKind::Call(HirCallExpr {
                target,
                args,
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        )
    }

    fn free_fn(id: u32) -> HirCallTarget {
        HirCallTarget::Function(FunctionId::new(id))
    }

    /// Parameter conventions for two free functions, indexed by `FunctionId.0`.
    fn conventions(fn0: &[OwnershipKind], fn1: &[OwnershipKind]) -> OwnershipFacts {
        OwnershipFacts::from_tables(vec![fn0.to_vec(), fn1.to_vec()], Vec::new())
    }

    fn escaping(expr: &HirExpr, facts: &OwnershipFacts) -> Vec<u32> {
        let mut v: Vec<u32> = collect_exit_escaping_locals(expr, facts)
            .into_iter()
            .map(|l| l.0)
            .collect();
        v.sort_unstable();
        v
    }

    /// `outer(inner(h))` — the shape that shows why a verdict cannot license
    /// the pruning. Both results are storage the caller comes to own, so both
    /// operands are held:
    ///
    ///     fn inner(h : Holder) : Wrapper { return new Wrapper(h.buf); }
    ///     fn outer(x : Wrapper) : i8[]    { return x.w; }
    ///
    /// `inner` mints its result — the `Wrapper` is fresh and is not `h` — and
    /// its field is `h`'s buffer all the same. Pruning `h` because the result
    /// is fresh released the buffer the caller was handed; the program read
    /// the second call's bytes out of the first call's value.
    #[test]
    fn test_a_fresh_result_does_not_license_pruning_what_it_was_built_from() {
        let facts = conventions(&[OwnershipKind::Borrowed], &[OwnershipKind::Borrowed]);
        let inner = call(free_fn(1), vec![local(7)], owned_i8());
        let outer = call(free_fn(0), vec![inner], owned_i8());
        assert_eq!(escaping(&outer, &facts), vec![7]);
    }

    /// The same nesting the other way round: the OUTER callee proves nothing,
    /// so its result may be a field of its argument — which is the inner
    /// call's result, which may in turn be the storage `h` owns. Both are
    /// held.
    #[test]
    fn test_unproven_outer_call_keeps_everything_below_it() {
        let facts = conventions(&[OwnershipKind::Borrowed], &[OwnershipKind::Borrowed]);
        let inner = call(free_fn(1), vec![local(7)], owned_i8());
        let outer = call(free_fn(0), vec![inner], owned_i8());
        assert_eq!(escaping(&outer, &facts), vec![7]);
    }

    /// One local reaching the exit through two operands of one proven call:
    /// borrowed in the first slot, `own` in the second. The `own` slot keeps
    /// it — a callee that takes ownership outlives the call whatever it
    /// returns — and the pruning of the first slot must not hide that.
    #[test]
    fn test_a_local_kept_by_one_slot_is_not_hidden_by_another_being_pruned() {
        let facts = conventions(&[OwnershipKind::Borrowed, OwnershipKind::Owned], &[]);
        let e = call(free_fn(0), vec![local(7), local(7)], owned_i8());
        assert_eq!(escaping(&e, &facts), vec![7]);
    }

    /// A target with no static parameter list — a trait method here, a
    /// constructor or a builtin equally — resolves to no verdict and no
    /// convention. Every operand is held: the conservative answer is the only
    /// one available, and it is a leak rather than a release too many.
    #[test]
    fn test_an_unresolvable_target_keeps_every_operand() {
        let facts = conventions(&[OwnershipKind::Borrowed], &[]);
        let e = call(
            HirCallTarget::TraitMethod {
                trait_id: TypeId::new(3),
                method_index: 0,
            },
            vec![local(7)],
            owned_i8(),
        );
        assert_eq!(escaping(&e, &facts), vec![7]);
    }

    /// A method keeps its receiver even when the callee is proven to mint its
    /// result. `sock.getInputStream()` yields a fresh stream that is not the
    /// socket and stops working the moment the socket closes: the verdict says
    /// the result is not that operand, never that it survives its release.
    #[test]
    fn test_a_proven_method_still_keeps_its_receiver() {
        // class 0, method 0 resolves to `FunctionId(0)`.
        let facts =
            OwnershipFacts::from_tables(vec![vec![OwnershipKind::Borrowed]], vec![vec![0u32]]);
        let e = call(
            HirCallTarget::Method {
                class: TypeId::new(0),
                method: MethodId::new(0),
            },
            vec![local(7)],
            owned_i8(),
        );
        assert_eq!(escaping(&e, &facts), vec![7]);
    }

    /// A concat copies each segment into a buffer of its own, so no source is
    /// named by the result — even when a segment is a call nothing proves. The
    /// whole subtree is pruned, or a returned concat would leak both sources.
    #[test]
    fn test_array_concat_prunes_even_unproven_segments() {
        let facts = conventions(&[OwnershipKind::Borrowed], &[]);
        let seg = call(free_fn(0), vec![local(7)], owned_i8());
        let e = HirExpr::new(
            HirNodeId::new(901),
            Span::dummy(),
            owned_i8(),
            HirExprKind::ArrayConcat {
                segments: vec![
                    HirArraySegment::Spread(seg),
                    HirArraySegment::Spread(local(8)),
                ],
                strategy: HirAllocStrategy::default(),
                copy_inc: None,
                atomicity: axle_hir::RefcountAtomicity::default(),
            },
        );
        assert_eq!(escaping(&e, &facts), Vec::<u32>::new());
    }

    /// Outside the domain the verdict covers, `Unproven` means "not my
    /// question" — a `string` result belongs to `returns_owned_string` — and
    /// the argument's own convention answers. A borrowed one is pruned.
    #[test]
    fn test_out_of_domain_result_falls_back_to_the_argument_convention() {
        let facts = conventions(&[OwnershipKind::Borrowed], &[]);
        let e = call(free_fn(0), vec![local(7)], HirType::String);
        assert_eq!(escaping(&e, &facts), Vec::<u32>::new());
    }

    /// The fallback is that convention, not a blanket prune: an `own`
    /// argument of a string-returning callee is still held.
    #[test]
    fn test_out_of_domain_result_still_keeps_an_own_argument() {
        let facts = conventions(&[OwnershipKind::Owned], &[]);
        let e = call(free_fn(0), vec![local(7)], HirType::String);
        assert_eq!(escaping(&e, &facts), vec![7]);
    }

    /// A shared result is off the release ledger — refcounted, not
    /// single-owner — so it is outside the domain too, and an unproven callee
    /// does not hold its borrowed arguments for it.
    #[test]
    fn test_a_shared_result_is_outside_the_single_owner_domain() {
        let facts = conventions(&[OwnershipKind::Borrowed], &[]);
        let e = call(
            free_fn(0),
            vec![local(7)],
            HirType::HeapShared(Box::new(HirType::I8)),
        );
        assert_eq!(escaping(&e, &facts), Vec::<u32>::new());
    }

    /// A by-value `User` result IS in the domain: a struct or enum the caller
    /// comes to own is exactly what the ledger files. An unproven callee
    /// returning one holds its arguments.
    #[test]
    fn test_a_by_value_user_result_is_inside_the_domain() {
        let facts = conventions(&[OwnershipKind::Borrowed], &[]);
        let e = call(free_fn(0), vec![local(7)], HirType::User(TypeId::new(3)));
        assert_eq!(escaping(&e, &facts), vec![7]);
    }

    /// A verdict index the table does not reach — a callee resolved to a
    /// `FunctionId` past the end of the computed verdicts — is `Unproven`,
    /// not "absent, therefore fine". A short table must not silently license
    /// the release this rule exists to withhold.
    #[test]
    fn test_a_verdict_index_past_the_table_reads_as_unproven() {
        let facts = conventions(&[OwnershipKind::Borrowed], &[]);
        let e = call(free_fn(0), vec![local(7)], owned_i8());
        assert_eq!(escaping(&e, &facts), vec![7]);
    }
}
