//! Per-function "the caller solely owns what this returns" analysis.
//!
//! A `let m = make();` binding is the caller's to free when `make` returns
//! fresh-owned storage — but not when it returns an **alias** (`return this;`
//! builder chaining, a returned borrow): then `m` shares storage the callee's
//! owner already frees, and a scope-exit teardown double-frees (or
//! `libc::free`s a stack-promoted receiver).
//!
//! This stamps, per `FunctionId`, whether every return path yields storage the
//! caller now solely owns, so the drop pass registers the `Call`-inited binding
//! only when that is proven.
//!
//! # Which way it errs
//!
//! Anything it cannot prove (a returned `self`, a returned field, a native body
//! with no visible `new`) classifies as not owned — a memory-safe leak rather than
//! a double-free. Computed as a monotone fixpoint over the call graph; mutual
//! recursion that proves nothing stays `Unproven`.
//!
//! # Why the verdict is not a boolean
//!
//! [`ReturnedStorage`] carries the provenance, because `drop_insertion` needs sole
//! ownership (both provenances give it) while codegen's `noalias` on the return
//! slot needs the malloc-style "based on no pre-existing pointer" promise only a
//! fresh allocation gives. An `own` parameter handed back is a second provenance —
//! the caller transferred it and withheld its own release, and `own_params`
//! withholds the callee's — and stamping `noalias` on it would be a miscompile with
//! no diagnostic.
//!
//! The verdict is stamped per `FunctionId` and read by the drop pass for a
//! `Call`-inited binding; a function the analysis never reaches keeps the
//! conservative `Unproven`, so an unreached callee's result is never freed by its
//! caller.

use std::collections::{HashMap, HashSet};

use axle_hir::query::BindingWrites;
use axle_hir::{
    collect_binding_writes, visitor, ArraySize, HirCallExpr, HirCallTarget, HirExpr, HirExprKind,
    HirFunction, HirMatch, HirPattern, HirProgram, HirType, LocalId, ResultAlias,
};

use axle_hir_facts::ownership::index_only::IndexOnlyLocals;
use axle_hir_facts::ownership::reclaim::{is_fresh_owned_alloc_with, FreshTemps};
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::ownership::strings::OwnedStringProducers;

use axle_sema_kernel::dataflow::iterate_to_fixpoint;

use crate::hir_passes::memory::drop_insertion::bindings::parked_locals::ParkedLocals;
use crate::hir_passes::memory::drop_insertion::bindings::sole_use_temps::{
    LiteralSources, SoleUseTemps,
};
use crate::hir_passes::memory::drop_insertion::bindings::transferred::Transferred;
use crate::hir_passes::memory::drop_insertion::elements::taken_element::TakenElementOwners;

use super::callee_returns::{CalleeReturns, TraitDispatch};
use super::fresh_locals::FreshLocals;

/// What each function leaves the caller holding, at index `fid.0`.
///
/// A monotone fixpoint: every function starts at [`imported_verdict`], and one
/// climbs when every return path is proven under the verdicts so far — a call
/// on a path reads its callee's current verdict, so a chain of hand-backs is
/// proven link by link and a cycle nobody breaks stays at the bottom.
///
/// The ascent runs under the kernel's cap, one round per link at worst, so the
/// function count bounds it. A capped run is **kept**, not discarded: a
/// truncated ascent has proven *less*, and every reader asks
/// [`ReturnedStorage::caller_solely_owns`], so the cost is a binding left
/// un-freed — never a double free. That is the same direction
/// [`crate::hir_passes::redundancy::dce`] errs in, and the opposite of a proof whose capped state
/// has to be thrown away.
pub(in crate::hir_passes) fn compute(
    program: &HirProgram,
    facts: &OwnershipFacts,
    dispatch: &TraitDispatch,
) -> Vec<ReturnedStorage> {
    compute_taking(program, facts, dispatch, &TakenElementOwners::default())
}

/// [`compute`], once the arrays each body's teardown walks are known: a
/// `return arr[i]` out of one of them hands its object over
/// ([`TakenElementOwners`]). Every verdict is at least [`compute`]'s, so a
/// reader given the earlier table has proven less, never more.
pub(in crate::hir_passes) fn compute_taking(
    program: &HirProgram,
    facts: &OwnershipFacts,
    dispatch: &TraitDispatch,
    taken: &TakenElementOwners,
) -> Vec<ReturnedStorage> {
    let verdicts: Vec<ReturnedStorage> = program.functions.iter().map(imported_verdict).collect();
    // The temps a struct literal on a return path may take a buffer over from
    // — the reading `acquisition` gives the same literal bound by a `let`.
    let strings = OwnedStringProducers::build(program);
    let temps: Vec<SoleUseTemps<'_>> = program
        .functions
        .iter()
        .map(|f| SoleUseTemps::of(f, facts, &strings))
        .collect();
    let rounds = u32::try_from(program.functions.len()).unwrap_or(u32::MAX);
    iterate_to_fixpoint(verdicts, rounds.saturating_add(1), |verdicts| {
        let callees = CalleeReturns {
            facts,
            proven: verdicts,
            dispatch,
        };
        program
            .functions
            .iter()
            .zip(&temps)
            .zip(verdicts.iter().copied())
            .map(|((f, temps), verdict)| {
                verdict.max(returned_storage_under(f, temps, callees, taken))
            })
            .collect()
    })
    .widened()
}

/// `FunctionId.0` of every function whose verdict leaves its caller the sole
/// owner — the set a launch's proof reads
/// ([`crate::hir_analyses::memory::launch_result`]).
pub(in crate::hir_passes) fn sole_owner_fids(verdicts: &[ReturnedStorage]) -> HashSet<u32> {
    verdicts
        .iter()
        .enumerate()
        .filter(|(_, verdict)| verdict.caller_solely_owns())
        .filter_map(|(index, _)| u32::try_from(index).ok())
        .collect()
}

/// Where a function starts: what its own compilation proved, when this one
/// cannot see its body.
///
/// A stdlib method is compiled with its body once, by the stdlib build, and
/// reaches every program as a body-less declaration whose `returns_fresh_alloc`
/// stamp is that build's verdict. Started at `Unproven`, its result would have
/// no release at the caller. A body this pass reads, or a foreign function
/// nobody stamped, starts at the bottom and earns its verdict here.
fn imported_verdict(f: &HirFunction) -> ReturnedStorage {
    if f.is_native && *f.returns_fresh_alloc {
        ReturnedStorage::FreshAlloc
    } else {
        ReturnedStorage::Unproven
    }
}

/// What a call's result leaves the caller holding.
///
/// Ordered by strength, and the order is the fold: a single unproven path
/// makes the whole function [`Unproven`](ReturnedStorage::Unproven), and a
/// single transferred one takes [`FreshAlloc`](ReturnedStorage::FreshAlloc)
/// down to [`SoleOwner`](ReturnedStorage::SoleOwner).
///
/// The variants are declared weakest first: the derived order is the lattice's,
/// so a path's verdict is the `min` of its parts and a function climbs by `max`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(in crate::hir_passes) enum ReturnedStorage {
    /// Nothing proven. The result may alias storage the callee's owner still
    /// releases (`return this`, a returned field, a native body), so the caller
    /// registers no teardown for it.
    Unproven,
    /// Every return path yields storage the caller now solely owns, at least
    /// one of them by handing back an `own` parameter. The caller owes the
    /// release — but the pointer may be one it already held, so **no**
    /// `noalias`.
    SoleOwner,
    /// Every return path yields an allocation made on that path. Sole ownership
    /// *and* the malloc-style contract: based on no pointer that existed before
    /// the call.
    FreshAlloc,
}

impl ReturnedStorage {
    /// `true` when the caller is the result's only owner and owes its release.
    pub(in crate::hir_passes) fn caller_solely_owns(self) -> bool {
        !matches!(self, ReturnedStorage::Unproven)
    }

    /// `true` when the caller is the sole owner of storage that is not a fresh
    /// allocation of the callee — at least one path hands back an `own`
    /// parameter. `returns_fresh_alloc` is `false` for it, since that stamp
    /// licenses `noalias`.
    pub(in crate::hir_passes) fn is_sole_owner_but_not_fresh(self) -> bool {
        matches!(self, ReturnedStorage::SoleOwner)
    }

    /// `true` when the result is also based on no pointer that existed before
    /// the call — the `noalias` precondition, which sole ownership alone does
    /// not give.
    pub(super) fn is_fresh_alloc(self) -> bool {
        matches!(self, ReturnedStorage::FreshAlloc)
    }

    /// The verdict of a function whose paths yield `self` and `other`.
    pub(super) fn meet(self, other: Self) -> Self {
        self.min(other)
    }
}

/// The declared return types a caller may come to solely own — the shapes the
/// release ledger files. A `string` is not among them (its ownership is
/// `returns_owned_string`'s), and a refcounted `Shared<T>` is off the ledger.
///
/// So a type outside this set is not "unproven": it is somebody else's
/// question. A reader gating on [`ReturnedStorage::Unproven`] must ask this
/// first, or it reads "not my domain" as "may alias".
///
/// A `T | null` over one of these is one too: while it is not null it owns
/// what `T` owns, and its release skips a null.
pub(super) fn returns_single_owner(ty: &HirType) -> bool {
    matches!(
        ty.peel_nullable(),
        HirType::HeapOwned(_)
            | HirType::Array {
                size: ArraySize::Dynamic,
                ..
            }
            | HirType::HeapWeak(_)
            // A trait value, bare (`User`) or applied (`Source<i32>`): both
            // name one heap object whose release `owned_object_drop` files.
            | HirType::User(_)
            | HirType::TraitObject { .. }
    )
}

/// The weakest verdict any of `f`'s return paths earns under the callee
/// verdicts proven so far, when its declared return is a single-owner type. A
/// function with no return at all (e.g. an `extern "C"` declaration) is
/// [`ReturnedStorage::Unproven`].
fn returned_storage_under(
    f: &HirFunction,
    temps: &SoleUseTemps<'_>,
    callees: CalleeReturns<'_>,
    taken: &TakenElementOwners,
) -> ReturnedStorage {
    if !returns_single_owner(&f.return_type) {
        return ReturnedStorage::Unproven;
    }
    let BindingWrites {
        locals: written_locals,
        params: written_params,
    } = collect_binding_writes(&f.body);
    let transferred = Transferred::of(f, &written_locals, &written_params);
    let parked = ParkedLocals::of(&f.body, &|target, position| {
        callees.retains_arg(target, position)
    });
    let payload_binders = f.locals_stamped(|local| local.binder_owns_payload);
    let carried = IndexOnlyLocals::lending_and_carried_out(&f.body, callees.facts);
    let carried_out: HashSet<LocalId> = f
        .body
        .locals_declared_with_new_scalar_buffers()
        .into_iter()
        .filter(|local| carried.holds(*local))
        .collect();
    let mut ctx = PathCtx {
        callees,
        temps,
        transferred: &transferred,
        written: &written_locals,
        parked: &parked,
        payload_binders: &payload_binders,
        carried_out: &carried_out,
        fresh_locals: HashMap::new(),
    };
    // The locals that hold a proven value: declared from one and either never
    // written again or only overwritten by proven stores. Collected in
    // statement order, so a local declared from another proven local is
    // proven too.
    let mut binder = FreshLocals::new(&mut ctx);
    visitor::walk_hir_block(&mut binder, &f.body);
    binder.settle();
    // Explicit returns and the body's own tail; nested block tails are
    // intermediate values and are not enumerated.
    let mut verdict = ReturnedStorage::FreshAlloc;
    let mut saw_return = false;
    // A stable object slot of a walked array is taken out of it before the
    // teardown, and only on the `return` itself: the same read bound to a
    // local first is not, so it is asked here rather than in `path_storage`,
    // which also judges initialisers.
    f.for_each_return_value(|value| {
        saw_return = true;
        let path = match taken.takes_out(f.id, value) {
            true => ReturnedStorage::SoleOwner,
            false => path_storage(value, &ctx),
        };
        verdict = verdict.meet(path);
    });
    if saw_return {
        verdict
    } else {
        ReturnedStorage::Unproven
    }
}

/// What the path analysis reads: the callee verdicts so far, the names the
/// caller transferred in, the slots the body writes after binding them, and
/// the locals found to hold a proven value.
pub(super) struct PathCtx<'a> {
    pub(super) callees: CalleeReturns<'a>,
    /// The `string` temps a returned struct literal may take a buffer over
    /// from ([`SoleUseTemps`]).
    pub(super) temps: &'a SoleUseTemps<'a>,
    pub(super) transferred: &'a Transferred,
    pub(super) written: &'a HashSet<LocalId>,
    /// The locals and parameters the body hands to a second owner: one of them
    /// is not the caller's alone however it was declared or transferred in.
    pub(super) parked: &'a ParkedLocals,
    /// The payload binders `payload_binder_move` stamped
    /// ([`axle_hir::HirLocal::binder_owns_payload`]): their union slot is
    /// cleared for the arm, so a returned binder hands the payload out instead
    /// of aliasing what the local enum still releases.
    pub(super) payload_binders: &'a HashSet<LocalId>,
    /// The scalar buffers a returned struct literal carries out: declared from a
    /// new buffer, named by one field of that literal and otherwise only
    /// indexed, measured or lent (`IndexOnlyLocals::lending_and_carried_out`).
    pub(super) carried_out: &'a HashSet<LocalId>,
    /// The verdict of the value each local was declared from.
    pub(super) fresh_locals: HashMap<LocalId, ReturnedStorage>,
}

impl PathCtx<'_> {
    /// What this body knows when it asks whether a returned struct literal
    /// takes a value over.
    fn literal_sources(&self) -> LiteralSources<'_> {
        LiteralSources {
            temps: self.temps,
            callees: self.callees,
        }
    }

    /// What a return path asks a struct literal with: the sources every reader
    /// shares, and the buffers the returned literal carries out.
    ///
    /// A carried-out buffer appears in no literal but the one a `return` hands
    /// back, so the other readers of `path_storage` (a `let`, a store, an
    /// argument) never meet one: the `let` that names it is a second name, and
    /// leaves it out of the set.
    fn return_sources(&self) -> ReturnSources<'_> {
        ReturnSources {
            shared: self.literal_sources(),
            carried_out: self.carried_out,
        }
    }
}

/// The [`FreshTemps`] of a return path: [`LiteralSources`], and the buffers a
/// returned literal carries out, whose own release the exit withholds because
/// the literal names them, so the caller's release of the value is the one.
struct ReturnSources<'a> {
    shared: LiteralSources<'a>,
    carried_out: &'a HashSet<LocalId>,
}

impl FreshTemps for ReturnSources<'_> {
    fn is_sole_use_fresh(&self, local: u32) -> bool {
        self.shared.is_sole_use_fresh(local) || self.carried_out.contains(&LocalId::new(local))
    }

    fn owns_nothing(&self, ty: &HirType) -> bool {
        self.shared.owns_nothing(ty)
    }

    fn call_hands_over(&self, target: &HirCallTarget) -> bool {
        self.shared.call_hands_over(target)
    }
}

/// What one return path yields: an allocation made here
/// ([`FreshAlloc`](ReturnedStorage::FreshAlloc)), storage the caller transferred
/// in or a callee proven to hand it over ([`SoleOwner`](ReturnedStorage::SoleOwner)
/// at least), or nothing proven.
///
/// The reassignment guard is load-bearing for soundness: a local reassigned
/// after its `let`-init (`let m = new T(); …; m = other; return m;`) no longer
/// provably holds the fresh allocation its declaration records — `other` may
/// be an aliased parameter / borrow the caller still owns. Trusting the stale
/// declaration would stamp the function fresh, and drop-insertion would free
/// the caller's `let x = f()` binding at scope exit → a double-free. Treating
/// a reassigned local as unproven keeps the failure on the safe side (a leak).
/// The one exception is a local every write of which is a plain store of a
/// proven value ([`FreshLocals`]): it holds a proven value at every `return`.
/// The same guard covers the transferred names ([`Transferred`]), with no
/// exception.
pub(super) fn path_storage(e: &HirExpr, ctx: &PathCtx<'_>) -> ReturnedStorage {
    let leaf = e.peel_transparent();
    if is_fresh_owned_alloc_with(leaf, &ctx.return_sources()) {
        return ReturnedStorage::FreshAlloc;
    }
    match &leaf.kind {
        HirExprKind::EnumCtor { .. }
        | HirExprKind::Downgrade(_)
        | HirExprKind::TryUnwrapShared(_) => ReturnedStorage::FreshAlloc,
        // A `null` hands the caller nothing to release, and nothing an operand
        // or a field still names: the other paths decide the verdict.
        HirExprKind::NullLiteral => ReturnedStorage::FreshAlloc,
        HirExprKind::Local(id) => {
            if let Some(v) = ctx.fresh_locals.get(id) {
                *v
            } else if ctx.transferred.locals.contains(id) && !ctx.parked.contains(*id) {
                ReturnedStorage::SoleOwner
            } else {
                ReturnedStorage::Unproven
            }
        }
        HirExprKind::Param(id)
            if ctx.transferred.params.contains(id) && !ctx.parked.contains_param(*id) =>
        {
            ReturnedStorage::SoleOwner
        }
        HirExprKind::Call(call) => call_storage(call, ctx),
        HirExprKind::Match(m) => match_storage(m, ctx),
        _ => ReturnedStorage::Unproven,
    }
}

/// What a call hands back: the callee's own verdict, or, for a callee whose
/// result is one of its arguments (`return self`), what that argument is
/// here. A fresh local handed through `me()` is still this body's alone; the
/// pointer existed before the call, so the verdict is at most `SoleOwner`.
fn call_storage(call: &HirCallExpr, ctx: &PathCtx<'_>) -> ReturnedStorage {
    let verdict = ctx.callees.verdict(&call.target);
    if verdict.caller_solely_owns() {
        return verdict;
    }
    let ResultAlias::Input { index } = ctx.callees.facts.result_alias(&call.target) else {
        return verdict;
    };
    match call
        .args
        .get(index)
        .map(|argument| path_storage(argument, ctx))
    {
        Some(handed) if handed.caller_solely_owns() => ReturnedStorage::SoleOwner,
        _ => verdict,
    }
}

/// What a `match` hands back.
///
/// Over a **parameter** scrutinee, an arm whose value is one of its own payload
/// binders hands that payload out of the enum. The callee never owned the
/// parameter, and `store_away` records such a parameter at the `Sole` rung, so
/// the caller has surrendered the enum and the value is the caller's to free.
/// Every other arm is judged as its own expression, so a fresh allocation stays
/// fresh and an unproven value keeps the whole match unproven.
///
/// A **local** scrutinee is proven only when the yielding binder is stamped
/// ([`axle_hir::HirLocal::binder_owns_payload`]): the stamp cleared the union
/// slot, so the local's scope-exit teardown does not release the payload and
/// the value handed back has one owner — the caller. `SoleOwner` rather than
/// `FreshAlloc`, because the enum may itself have arrived from a callee, which
/// forbids the `noalias` promise.
fn match_storage(m: &HirMatch, ctx: &PathCtx<'_>) -> ReturnedStorage {
    let scrutinee = m.scrutinee.peel_transparent();
    let over_parameter = matches!(
        &scrutinee.kind,
        HirExprKind::Param(_) | HirExprKind::SelfExpr
    );
    let over_local = matches!(&scrutinee.kind, HirExprKind::Local(_));
    if !over_parameter && !over_local {
        return ReturnedStorage::Unproven;
    }
    let mut verdict = ReturnedStorage::FreshAlloc;
    for arm in &m.arms {
        let HirPattern::EnumVariant { bindings, .. } = &arm.pattern else {
            return ReturnedStorage::Unproven;
        };
        let body = arm.body.peel_transparent();
        let yields_binder = match &body.kind {
            HirExprKind::Local(local) => {
                bindings.iter().any(|(_, binder)| binder == local)
                    && (over_parameter || ctx.payload_binders.contains(local))
            }
            _ => false,
        };
        let handed_out = if yields_binder {
            ReturnedStorage::SoleOwner
        } else {
            path_storage(body, ctx)
        };
        verdict = verdict.meet(handed_out);
    }
    verdict
}

#[cfg(test)]
mod tests {
    use axle_common::{Mutability, OwnershipKind};
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, FunctionId, HirAllocation, HirAssignExpr, HirBlock, HirCallTarget, HirExpr,
        HirExprKind, HirFunctionKind, HirLValue, HirLocal, HirMatch, HirMatchArm, HirNodeId,
        HirPattern, HirStmt, HirStmtKind, HirVariableDecl, LocalId, ParamId, PassId, Reason,
        Stamped, TypeId,
    };

    use super::*;

    /// [`returned_storage_under`] for one function on its own: no callee
    /// verdict is known, so a call on a return path is `Unproven`.
    fn returned_storage(f: &HirFunction) -> ReturnedStorage {
        let facts = OwnershipFacts::build(&HirProgram::new());
        returned_storage_under(
            f,
            &SoleUseTemps::without_temps(&facts),
            CalleeReturns {
                facts: &facts,
                proven: &[],
                dispatch: &TraitDispatch::default(),
            },
            &TakenElementOwners::default(),
        )
    }

    fn sp() -> Span {
        Span::dummy()
    }

    fn box_ty() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))))
    }

    /// `let l<id> = <init>;` binding a mutable owned local.
    fn let_decl(id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("l{id}"),
                ty: box_ty(),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    /// `l<id> = <value>;` reassignment of a local slot.
    fn reassign(id: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                box_ty(),
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(id)),
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    /// `return l<id>;`
    fn return_local(id: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                box_ty(),
                HirExprKind::Local(LocalId::new(id)),
            ))),
            sp(),
        )
    }

    /// `new Box()` as a `HeapAlloc` expression — a fresh owned object.
    fn heap_alloc() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            box_ty(),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: TypeId::new(1),
                args: vec![],
                strategy: Default::default(),
                unwind: Default::default(),
            }),
        )
    }

    /// `self` / a parameter read — an alias, never fresh.
    fn param_read() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            box_ty(),
            HirExprKind::Param(ParamId::new(0)),
        )
    }

    /// `return p0;`
    fn return_param(id: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                box_ty(),
                HirExprKind::Param(ParamId::new(id)),
            ))),
            sp(),
        )
    }

    fn return_self() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                box_ty(),
                HirExprKind::SelfExpr,
            ))),
            sp(),
        )
    }

    /// `p<id> = <value>;` — a write to the parameter's own slot.
    fn reassign_param(id: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                box_ty(),
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Param(ParamId::new(id)),
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    fn parameter(id: u32, ownership: axle_common::OwnershipKind) -> axle_hir::HirParameter {
        axle_hir::HirParameter {
            id: ParamId::new(id),
            name: format!("p{id}"),
            ty: box_ty(),
            ownership,
            span: sp(),
            ..Default::default()
        }
    }

    /// [`owned_fn`] with a parameter list.
    fn owned_fn_with(params: Vec<axle_hir::HirParameter>, stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            params,
            ..owned_fn(stmts)
        }
    }

    fn owned_fn(stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(0),
            name: "make".into(),
            kind: HirFunctionKind::Free,
            return_type: box_ty(),
            body: HirBlock::new(stmts, sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// `return new Box();` — the sole return yields a fresh allocation, so
    /// the function is "returns only fresh owned".
    #[test]
    fn test_returns_fresh_return_new_is_fresh() {
        let f = owned_fn(vec![HirStmt::new(
            HirStmtKind::Return(Some(heap_alloc())),
            sp(),
        )]);
        assert_eq!(returned_storage(&f), ReturnedStorage::FreshAlloc);
    }

    /// `return p;` — returning an aliased parameter is NOT fresh; freeing
    /// the binding at scope exit would double-free.
    #[test]
    fn test_returns_fresh_return_alias_is_not_fresh() {
        let f = owned_fn(vec![HirStmt::new(
            HirStmtKind::Return(Some(param_read())),
            sp(),
        )]);
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// A mixed function — one path returns a fresh `new`, another returns
    /// an alias — is NOT uniformly fresh: a single non-fresh return path
    /// poisons the verdict.
    #[test]
    fn test_returns_fresh_mixed_return_is_not_fresh() {
        let f = owned_fn(vec![
            HirStmt::new(HirStmtKind::Return(Some(heap_alloc())), sp()),
            HirStmt::new(HirStmtKind::Return(Some(param_read())), sp()),
        ]);
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// A function with no return at all (a body-less `extern "C"` declaration) is NOT
    /// fresh — there is nothing proven freshly allocated.
    #[test]
    fn test_returns_fresh_no_return_is_not_fresh() {
        let f = owned_fn(vec![]);
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// `let m = new Box(); return m;` — the returned local's origin is a
    /// fresh `HeapAlloc` and it is never reassigned, so the function is
    /// "returns only fresh owned". This is the positive control for the
    /// reassignment guard below.
    #[test]
    fn test_returns_fresh_return_unreassigned_local_is_fresh() {
        let f = owned_fn(vec![let_decl(0, heap_alloc()), return_local(0)]);
        assert_eq!(returned_storage(&f), ReturnedStorage::FreshAlloc);
    }

    /// `let m = new Box(); m = p; return m;` — the returned local was
    /// reassigned from a parameter alias after its fresh `let`-init, so its
    /// origin no longer proves freshness. Trusting the stale origin would
    /// stamp the function fresh and let drop-insertion double-free the
    /// caller's binding; the reassignment guard must classify it NOT fresh.
    #[test]
    fn test_returns_fresh_return_reassigned_local_is_not_fresh() {
        let f = owned_fn(vec![
            let_decl(0, heap_alloc()),
            reassign(0, param_read()),
            return_local(0),
        ]);
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// `let m = new Box(); m = new Box(); return m;` — every write to the local
    /// is a fresh allocation, so it holds one at the `return`.
    #[test]
    fn test_returns_fresh_local_rewritten_from_fresh_allocations_is_fresh() {
        let f = owned_fn(vec![
            let_decl(0, heap_alloc()),
            reassign(0, heap_alloc()),
            reassign(0, heap_alloc()),
            return_local(0),
        ]);
        assert_eq!(returned_storage(&f), ReturnedStorage::FreshAlloc);
    }

    /// `let m = new Box(); drop m; m = new Box(); return m;` — the drop ends the
    /// first object and the store refills the name, so a fresh one is returned.
    #[test]
    fn test_returns_fresh_local_dropped_then_rewritten_is_fresh() {
        let dropped = HirStmt::new(
            HirStmtKind::Free(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                box_ty(),
                HirExprKind::Local(LocalId::new(0)),
            )),
            sp(),
        );
        let f = owned_fn(vec![
            let_decl(0, heap_alloc()),
            dropped,
            reassign(0, heap_alloc()),
            return_local(0),
        ]);
        assert_eq!(returned_storage(&f), ReturnedStorage::FreshAlloc);
    }

    /// One store from a parameter among fresh ones poisons the local.
    #[test]
    fn test_returns_fresh_local_rewritten_from_fresh_and_a_param_is_unproven() {
        let f = owned_fn(vec![
            let_decl(0, heap_alloc()),
            reassign(0, heap_alloc()),
            reassign(0, param_read()),
            return_local(0),
        ]);
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// `m = new Box(m);` — the new object holds the old one, so the store reads
    /// the local it overwrites and proves nothing.
    #[test]
    fn test_returns_fresh_local_rewritten_from_a_value_reading_itself_is_unproven() {
        let mut wrapping = heap_alloc();
        if let HirExprKind::HeapAlloc(alloc) = &mut wrapping.kind {
            alloc.args = vec![HirExpr::new(
                HirNodeId::new(0),
                sp(),
                box_ty(),
                HirExprKind::Local(LocalId::new(0)),
            )];
        }
        let f = owned_fn(vec![
            let_decl(0, heap_alloc()),
            reassign(0, wrapping),
            return_local(0),
        ]);
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// `m = other;` where `other` is a fresh local: two names for one block.
    #[test]
    fn test_returns_fresh_local_rewritten_from_another_local_is_unproven() {
        let other = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            box_ty(),
            HirExprKind::Local(LocalId::new(1)),
        );
        let f = owned_fn(vec![
            let_decl(0, heap_alloc()),
            let_decl(1, heap_alloc()),
            reassign(0, other),
            return_local(0),
        ]);
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// `self.f = l<id>;` — stores the local in a field of the receiver.
    fn store_in_receiver_field(id: u32) -> HirStmt {
        store_in_receiver_field_of(HirExpr::new(
            HirNodeId::new(0),
            sp(),
            box_ty(),
            HirExprKind::Local(LocalId::new(id)),
        ))
    }

    /// `self.f = <value>;`
    fn store_in_receiver_field_of(value: HirExpr) -> HirStmt {
        let receiver = HirExpr::new(HirNodeId::new(0), sp(), box_ty(), HirExprKind::SelfExpr);
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                box_ty(),
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Field {
                        receiver: Box::new(receiver),
                        index: 0,
                        origin: TypeId::new(1),
                        bytes: AccessBytes::default(),
                    },
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    /// `let m = new Box(); self.f = m; return m;` — the receiver's field and the
    /// caller would both own the block, so the caller must not be told it is the
    /// sole owner: its release and the receiver's teardown free one block.
    #[test]
    fn test_returns_fresh_local_parked_in_a_field_is_not_fresh() {
        let f = owned_fn(vec![
            let_decl(0, heap_alloc()),
            store_in_receiver_field(0),
            return_local(0),
        ]);
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// `fn park(mut self, own b) { self.buf = b; return b; }` — the receiver's
    /// field and the caller would both own the block the parameter carried in.
    #[test]
    fn test_returns_fresh_own_param_parked_in_a_field_is_not_transferred() {
        let f = owned_fn_with(
            vec![parameter(0, OwnershipKind::Owned)],
            vec![store_in_receiver_field_of(param_read()), return_param(0)],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// `let c = b; self.buf = c; return c;` — the transferred local is parked
    /// under its own name.
    #[test]
    fn test_returns_fresh_transferred_local_parked_in_a_field_is_not_transferred() {
        let f = owned_fn_with(
            vec![parameter(0, OwnershipKind::Owned)],
            vec![
                let_decl(0, param_read()),
                store_in_receiver_field(0),
                return_local(0),
            ],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// `self.buf = b; let c = b; return c;` — the parameter was parked before
    /// the re-bind, and the new name holds the same block.
    #[test]
    fn test_returns_fresh_rebind_of_a_parked_param_is_not_transferred() {
        let f = owned_fn_with(
            vec![parameter(0, OwnershipKind::Owned)],
            vec![
                store_in_receiver_field_of(param_read()),
                let_decl(0, param_read()),
                return_local(0),
            ],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// A non-owned return type is never "fresh owned" regardless of body.
    #[test]
    fn test_returns_fresh_non_owned_return_type_is_not_fresh() {
        let mut f = owned_fn(vec![HirStmt::new(
            HirStmtKind::Return(Some(heap_alloc())),
            sp(),
        )]);
        f.return_type = HirType::I32;
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// **`return n` on an `own` parameter is sole ownership, not an alias.**
    ///
    /// `own` transferred the storage in: the caller withheld its release at the
    /// argument and the callee withholds its own, since returning it is a
    /// hand-off. Nobody releases it, so the caller binding the result is again
    /// its only owner — and reading this as an alias leaked the object.
    #[test]
    fn test_returns_fresh_returned_own_param_is_the_callers_to_free() {
        let f = owned_fn_with(
            vec![parameter(0, OwnershipKind::Owned)],
            vec![return_param(0)],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::SoleOwner);
    }

    /// A **borrowed** parameter is the alias it always was: the caller still
    /// owns the object and releases it itself. Freeing the caller's binding of
    /// the result would double-free.
    #[test]
    fn test_returns_fresh_returned_borrowed_param_is_still_an_alias() {
        let f = owned_fn_with(
            vec![parameter(0, OwnershipKind::Borrowed)],
            vec![return_param(0)],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// So is a `mut` one — `mut` is a borrow that may write, never a transfer.
    #[test]
    fn test_returns_fresh_returned_mut_param_is_still_an_alias() {
        let f = owned_fn_with(
            vec![parameter(0, OwnershipKind::Mutable)],
            vec![return_param(0)],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// `return this;` stays an alias whatever the receiver's declared
    /// ownership: builder chaining hands back an object its caller still owns,
    /// and this is the shape the whole analysis was written to refuse.
    #[test]
    fn test_returns_fresh_returned_self_is_never_transferred() {
        let mut f = owned_fn_with(
            vec![parameter(0, OwnershipKind::Owned)],
            vec![return_self()],
        );
        f.kind = HirFunctionKind::Method {
            class: TypeId::new(1),
            self_param: ParamId::new(0),
        };
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// The transfer survives a re-bind: `let c = n; return c;` hands back the
    /// same storage under a second name.
    #[test]
    fn test_returns_fresh_transfer_survives_a_rebind() {
        let f = owned_fn_with(
            vec![parameter(0, OwnershipKind::Owned)],
            vec![let_decl(0, param_read()), return_local(0)],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::SoleOwner);
    }

    /// And only for an `own` one — the same re-bind over a borrowed parameter
    /// carries no transfer to survive.
    #[test]
    fn test_returns_fresh_rebind_of_a_borrowed_param_carries_nothing() {
        let f = owned_fn_with(
            vec![parameter(0, OwnershipKind::Borrowed)],
            vec![let_decl(0, param_read()), return_local(0)],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// A parameter slot written after the transfer proves nothing about what it
    /// holds at the `return` — the guard that keeps the reassignment rule the
    /// same for both provenances.
    #[test]
    fn test_returns_fresh_reassigned_own_param_is_not_transferred() {
        let f = owned_fn_with(
            vec![
                parameter(0, OwnershipKind::Owned),
                parameter(1, OwnershipKind::Borrowed),
            ],
            vec![
                reassign_param(
                    0,
                    HirExpr::new(
                        HirNodeId::new(0),
                        sp(),
                        box_ty(),
                        HirExprKind::Param(ParamId::new(1)),
                    ),
                ),
                return_param(0),
            ],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// Nor does a local re-bound from a transferred parameter and then
    /// reassigned: the second write may bring in a borrow the caller owns.
    #[test]
    fn test_returns_fresh_reassigned_rebind_is_not_transferred() {
        let f = owned_fn_with(
            vec![
                parameter(0, OwnershipKind::Owned),
                parameter(1, OwnershipKind::Borrowed),
            ],
            vec![
                let_decl(0, param_read()),
                reassign(
                    0,
                    HirExpr::new(
                        HirNodeId::new(0),
                        sp(),
                        box_ty(),
                        HirExprKind::Param(ParamId::new(1)),
                    ),
                ),
                return_local(0),
            ],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// The two provenances mix: one path allocates, the other hands the
    /// parameter back, and both leave the caller the sole owner — so the
    /// function is uniformly owned rather than "mixed".
    #[test]
    fn test_returns_fresh_alloc_and_transfer_paths_agree() {
        let f = owned_fn_with(
            vec![parameter(0, OwnershipKind::Owned)],
            vec![
                HirStmt::new(HirStmtKind::Return(Some(heap_alloc())), sp()),
                return_param(0),
            ],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::SoleOwner);
    }

    /// And one alias path still poisons it: an allocation on one path and a
    /// *borrowed* parameter on the other is not uniform, and the borrowed half
    /// is the one that double-frees.
    #[test]
    fn test_returns_fresh_one_alias_path_still_poisons_the_verdict() {
        let f = owned_fn_with(
            vec![parameter(0, OwnershipKind::Borrowed)],
            vec![
                HirStmt::new(HirStmtKind::Return(Some(heap_alloc())), sp()),
                return_param(0),
            ],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    // ── the `T[]` return, and the chain ───────────────────────────────────

    fn array_ty() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Dynamic,
        }
    }

    /// `[1, 2]` — a fresh buffer, the array counterpart of `new Box()`.
    fn array_init() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            array_ty(),
            HirExprKind::ArrayInit(Vec::new()),
        )
    }

    /// `let l<id> = <init>;` binding an array local.
    fn let_array(id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("l{id}"),
                ty: array_ty(),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    /// `return self.px;` — a field of the receiver.
    fn return_receiver_field() -> HirStmt {
        let receiver = HirExpr::new(HirNodeId::new(0), sp(), box_ty(), HirExprKind::SelfExpr);
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                array_ty(),
                HirExprKind::Field(axle_hir::HirFieldExpr {
                    receiver: Box::new(receiver),
                    index: 0,
                    origin: TypeId::new(1),
                    load_attrs: Default::default(),
                    bytes: AccessBytes::default(),
                    receiver_storage: Default::default(),
                }),
            ))),
            sp(),
        )
    }

    /// `f<id>(…)` — a call to a free function.
    fn call_to(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(id)),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn array_fn(id: u32, stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            name: format!("f{id}"),
            kind: HirFunctionKind::Free,
            return_type: array_ty(),
            body: HirBlock::new(stmts, sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// `fn f() : i64[] { return [..]; }` — an array return is a single-owner
    /// return, and an allocation on the path is fresh.
    #[test]
    fn test_returns_fresh_array_allocation_is_fresh() {
        let f = array_fn(
            0,
            vec![HirStmt::new(HirStmtKind::Return(Some(array_init())), sp())],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::FreshAlloc);
    }

    /// `let a = [..]; return a;` — through a local that is never reassigned.
    #[test]
    fn test_returns_fresh_array_local_is_fresh() {
        let f = array_fn(0, vec![let_array(0, array_init()), return_local(0)]);
        assert_eq!(returned_storage(&f), ReturnedStorage::FreshAlloc);
    }

    /// `let a = [..]; a = p; return a;` — the reassignment guard holds for a
    /// buffer as it does for an object.
    #[test]
    fn test_returns_fresh_reassigned_array_local_is_not_fresh() {
        let f = array_fn(
            0,
            vec![
                let_array(0, array_init()),
                reassign(0, param_read()),
                return_local(0),
            ],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// `return self.px;` — the getter. Its result is the receiver's, and the
    /// caller must not release it.
    #[test]
    fn test_returns_fresh_returned_receiver_field_is_not_fresh() {
        let f = array_fn(0, vec![return_receiver_field()]);
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// `fn wrap() : i64[] { return fresh(); }` — a call on the return path
    /// takes its callee's verdict, and the fixpoint proves the chain.
    #[test]
    fn test_returns_fresh_fixpoint_proves_a_hand_back_chain() {
        let mut p = HirProgram::new();
        p.push_function(array_fn(
            0,
            vec![HirStmt::new(HirStmtKind::Return(Some(array_init())), sp())],
        ));
        p.push_function(array_fn(
            1,
            vec![HirStmt::new(
                HirStmtKind::Return(Some(call_to(0, array_ty()))),
                sp(),
            )],
        ));
        p.push_function(array_fn(
            2,
            vec![let_array(0, call_to(1, array_ty())), return_local(0)],
        ));
        let facts = OwnershipFacts::build(&p);
        let verdicts = compute(&p, &facts, &TraitDispatch::of(&p));
        assert_eq!(verdicts[0], ReturnedStorage::FreshAlloc);
        assert_eq!(
            verdicts[1],
            ReturnedStorage::FreshAlloc,
            "a returned proven call"
        );
        assert_eq!(
            verdicts[2],
            ReturnedStorage::FreshAlloc,
            "through a local, two links down"
        );
    }

    /// `fn a() { return b(); } fn b() { return a(); }` — a cycle nobody
    /// breaks proves nothing, and the loop still ends.
    #[test]
    fn test_returns_fresh_fixpoint_leaves_a_cycle_unproven() {
        let mut p = HirProgram::new();
        p.push_function(array_fn(
            0,
            vec![HirStmt::new(
                HirStmtKind::Return(Some(call_to(1, array_ty()))),
                sp(),
            )],
        ));
        p.push_function(array_fn(
            1,
            vec![HirStmt::new(
                HirStmtKind::Return(Some(call_to(0, array_ty()))),
                sp(),
            )],
        ));
        let facts = OwnershipFacts::build(&p);
        let verdicts = compute(&p, &facts, &TraitDispatch::of(&p));
        assert_eq!(verdicts, vec![ReturnedStorage::Unproven; 2]);
    }

    // ── a returned struct literal over a parked producer ──────────────────

    /// `fn mk() : Rec { let t : string = name(); return Rec { name: t }; }` —
    /// the shape lowering gives a literal whose field is a call: the call is
    /// parked in a temp the literal then takes over. `fid 0` is the native
    /// `string` producer, `fid 1` the function under test.
    fn struct_over_parked_producer() -> HirProgram {
        let rec = TypeId::new(1);
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "name".into(),
            kind: HirFunctionKind::Free,
            return_type: HirType::String,
            is_native: true,
            span: sp(),
            ..Default::default()
        });
        let temp = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "t".into(),
                ty: HirType::String,
                init: Some(call_to(0, HirType::String)),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let literal = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::User(rec),
            HirExprKind::StructInit(axle_hir::HirStructInit {
                ty: rec,
                fields: vec![axle_hir::HirFieldInit {
                    index: 0,
                    value: HirExpr::new(
                        HirNodeId::new(0),
                        sp(),
                        HirType::String,
                        HirExprKind::Local(LocalId::new(0)),
                    ),
                    span: sp(),
                }],
                name_span: sp(),
            }),
        );
        p.push_function(HirFunction {
            id: FunctionId::new(1),
            name: "mk".into(),
            kind: HirFunctionKind::Free,
            return_type: HirType::User(rec),
            body: HirBlock::new(
                vec![temp, HirStmt::new(HirStmtKind::Return(Some(literal)), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });
        p
    }

    /// **The caller owns a struct its callee built from a parked producer.**
    ///
    /// Read without the temps, the field is a bare local and proves nothing, so
    /// the caller registered no teardown and every returned `string` field
    /// leaked. The temp is the literal's alone, which is the reading
    /// `acquisition` gives the same literal bound by a `let`.
    #[test]
    fn test_returns_fresh_struct_literal_over_a_parked_producer_is_fresh() {
        let p = struct_over_parked_producer();
        let facts = OwnershipFacts::build(&p);
        assert_eq!(
            compute(&p, &facts, &TraitDispatch::of(&p))[1],
            ReturnedStorage::FreshAlloc
        );
    }

    /// The control: the same body read with no temps proves nothing.
    #[test]
    fn test_returns_fresh_struct_literal_without_its_temps_is_unproven() {
        let p = struct_over_parked_producer();
        assert_eq!(returned_storage(&p.functions[1]), ReturnedStorage::Unproven);
    }

    // ── the body-less declaration a stdlib factory reaches a program as ─────

    /// A `native` declaration returning an owned object, stamped the way the
    /// stdlib build leaves it.
    fn native_factory(id: u32, stamped_fresh: bool) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            name: format!("factory{id}"),
            kind: HirFunctionKind::Free,
            return_type: box_ty(),
            is_native: true,
            returns_fresh_alloc: if stamped_fresh {
                Stamped::new(
                    true,
                    PassId::DropInsertion,
                    Reason::EveryReturnPathFreshAlloc,
                )
            } else {
                Stamped::conservative(false)
            },
            span: sp(),
            ..Default::default()
        }
    }

    /// **A stdlib factory keeps the verdict its own build proved.**
    ///
    /// Its body is not in this program, so no return path can be read here —
    /// and starting it at `Unproven` is what left every object `Json::parse`
    /// handed back unreleased at the caller.
    #[test]
    fn test_returns_fresh_stamped_native_factory_starts_fresh() {
        let mut p = HirProgram::new();
        p.push_function(native_factory(0, true));
        let facts = OwnershipFacts::build(&p);
        assert_eq!(
            compute(&p, &facts, &TraitDispatch::of(&p)),
            vec![ReturnedStorage::FreshAlloc]
        );
    }

    /// The control: a body-less function nobody stamped — a foreign `extern`
    /// — proves nothing, so its result is never taken as the caller's.
    #[test]
    fn test_returns_fresh_unstamped_native_stays_unproven() {
        let mut p = HirProgram::new();
        p.push_function(native_factory(0, false));
        let facts = OwnershipFacts::build(&p);
        assert_eq!(
            compute(&p, &facts, &TraitDispatch::of(&p)),
            vec![ReturnedStorage::Unproven]
        );
    }

    /// And the seed feeds the fixpoint: a wrapper returning the factory's result
    /// is proven through it, link by link like any other chain.
    #[test]
    fn test_returns_fresh_wrapper_of_a_stamped_native_is_proven() {
        let mut p = HirProgram::new();
        p.push_function(native_factory(0, true));
        p.push_function(HirFunction {
            id: FunctionId::new(1),
            name: "wrap".into(),
            kind: HirFunctionKind::Free,
            return_type: box_ty(),
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(call_to(0, box_ty()))),
                    sp(),
                )],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });
        let facts = OwnershipFacts::build(&p);
        let verdicts = compute(&p, &facts, &TraitDispatch::of(&p));
        assert_eq!(
            verdicts[1],
            ReturnedStorage::FreshAlloc,
            "the wrapper hands back what the factory handed it"
        );
    }

    /// A trait application names one heap object the release ledger files,
    /// exactly as a bare trait value does — so it is a single-owner return
    /// type, not "somebody else's question".
    #[test]
    fn test_returns_single_owner_accepts_a_trait_application() {
        let applied = HirType::TraitObject {
            trait_id: TypeId::new(3),
            args: Vec::new(),
        };
        assert!(returns_single_owner(&applied));
    }

    /// The verdict of the function `name` in `source`.
    fn verdict_of(source: &str, name: &str) -> ReturnedStorage {
        let program = crate::tests::analyze_code_uninlined(source);
        let function = program
            .functions
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("the fixture declares `{name}`"));
        let facts = OwnershipFacts::build(&program);
        let verdicts = compute(&program, &facts, &TraitDispatch::of(&program));
        verdicts[function.id.0 as usize]
    }

    /// The nullable returns the next tests ask about.
    const NULLABLE: &str = r#"
class Box {
    pub v : i64;
    constructor(v : i64) { self.v = v; }
}

class Keeper {
    pub kept : Box;
    constructor() { self.kept = new Box(0); }
    pub fn kept(self) : Box | null { return self.kept; }
}

fn maybe(k : i64) : Box | null {
    if (k % 2 == 0) { return null; }
    return new Box(k);
}

fn nothing() : Box | null { return null; }

fn main() : i32 { return 0; }
"#;

    /// `null` on one path and a new object on the other: the caller owns what
    /// comes back whenever it is not null.
    #[test]
    fn test_returns_fresh_null_or_new_is_fresh() {
        assert!(verdict_of(NULLABLE, "maybe").caller_solely_owns());
    }

    /// Every path null hands back nothing to release, which is no alias.
    #[test]
    fn test_returns_fresh_only_null_is_fresh() {
        assert!(verdict_of(NULLABLE, "nothing").caller_solely_owns());
    }

    /// A nullable view of a field is the holder's, whatever the null paths say.
    #[test]
    fn test_returns_fresh_nullable_field_view_is_not_the_callers() {
        assert!(!verdict_of(NULLABLE, "Keeper.kept").caller_solely_owns());
    }

    /// The accumulation shapes the next tests ask about.
    const LISTS: &str = r#"
class Cell {
    pub v : i64;
    pub next : Cell | null;
    constructor(v : i64, own next : Cell | null) {
        self.v = v;
        self.next = next;
    }
}

fn build(n : i64) : Cell | null {
    let mut head : Cell | null = null;
    for (i of 0..n) {
        head = new Cell(i, head);
    }
    return head;
}

fn rest(c : Cell) : Cell | null {
    let mut cur : Cell | null = new Cell(0, null);
    if (c.v > 0) {
        cur = c.next;
    }
    return cur;
}

fn main() : i32 { return 0; }
"#;

    /// `head = new Cell(i, head)` moves the old list into a new cell: the
    /// function hands its caller one list nothing else names.
    #[test]
    fn test_returns_fresh_list_built_by_consuming_itself_is_fresh() {
        assert!(verdict_of(LISTS, "build").caller_solely_owns());
    }

    /// A value read out of another object is that object's, not the caller's.
    #[test]
    fn test_returns_fresh_local_rewritten_from_a_field_view_is_not_fresh() {
        assert!(!verdict_of(LISTS, "rest").caller_solely_owns());
    }

    /// The returned struct literals the next tests ask about.
    const STRUCTS: &str = "struct SB {
    pub xs : i64[];
    pub n : i64;
}
struct Two {
    pub a : i64[];
    pub b : i64[];
}
fn carried(n : i64) : SB {
    let mut xs = new i64[n];
    for (i of 0..n) { xs[i] = i; }
    return SB { xs: xs, n: n };
}
fn twice(n : i64) : Two {
    let mut xs = new i64[n];
    xs[0] = n;
    return Two { a: xs, b: xs };
}
fn boundFirst(n : i64) : SB {
    let mut xs = new i64[n];
    xs[0] = n;
    let s : SB = SB { xs: xs, n: n };
    return s;
}
fn main() : i32 { return 0; }
";

    /// A struct literal returning the buffer it filled hands the caller a value
    /// it owns, buffer included.
    #[test]
    fn test_returns_fresh_literal_carrying_its_filled_buffer_is_fresh() {
        assert!(verdict_of(STRUCTS, "carried").caller_solely_owns());
    }

    /// One buffer in two fields would be released twice by the caller.
    #[test]
    fn test_returns_fresh_literal_carrying_one_buffer_twice_is_not_fresh() {
        assert!(!verdict_of(STRUCTS, "twice").caller_solely_owns());
    }

    /// The literal bound to a name before it is returned: the `let` is a second
    /// name, so the verdict stays unproven.
    #[test]
    fn test_returns_fresh_literal_bound_before_return_is_not_fresh() {
        assert!(!verdict_of(STRUCTS, "boundFirst").caller_solely_owns());
    }

    /// `T | null` is a single-owner return over a single-owner `T`, and only
    /// over one.
    #[test]
    fn test_returns_single_owner_reads_through_nullable() {
        let object = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))));
        assert!(returns_single_owner(&HirType::Nullable(Box::new(object))));
        assert!(!returns_single_owner(&HirType::Nullable(Box::new(
            HirType::I64
        ))));
    }

    /// End to end: a callee returning a trait application hands its caller the
    /// one object. Without the verdict the caller binds a value nothing
    /// releases, and the object leaks.
    #[test]
    fn test_a_returned_trait_application_is_the_callers_to_release() {
        let source = r#"
trait Source<T> { fn pull(self) : T; }

class Counter : Source<i32> {
    n : i32;

    constructor(n : i32) {
        self.n = n;
    }

    fn pull(self) : i32 {
        return self.n;
    }
}

fn make(seed : i32) : Source<i32> {
    let mut c : Counter = new Counter(seed);
    return c;
}

fn main() : i32 {
    let s : Source<i32> = make(3);
    return s.pull();
}
"#;
        let program = crate::tests::analyze_code_uninlined(source);
        let make = program
            .functions
            .iter()
            .find(|f| f.name == "make")
            .expect("the fixture declares make");
        let facts = OwnershipFacts::build(&program);
        let verdicts = compute(&program, &facts, &TraitDispatch::of(&program));
        assert_eq!(
            verdicts[make.id.0 as usize],
            ReturnedStorage::FreshAlloc,
            "the caller owns the returned trait application"
        );
    }

    /// `fn mine() : Box { let s = Slot::Full(new Box()); return match s {
    /// Slot::Full(g) => g, Slot::Empty => new Box() }; }` with `g` stamped by
    /// `payload_binder_move`: the stamp cleared the union slot, so the local `s`
    /// does not release the payload and the caller solely owns what comes back.
    /// Without the stamp the same path aliases the local's release.
    fn match_over_a_local(binder_stamped: bool) -> HirFunction {
        let enum_ty = TypeId::new(2);
        let scrutinee = LocalId::new(0);
        let binder = LocalId::new(1);
        let ctor = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::User(enum_ty),
            HirExprKind::EnumCtor {
                enum_ty,
                variant_index: 0,
                discriminant: 0,
                payload: vec![heap_alloc()],
            },
        );
        let matched = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            box_ty(),
            HirExprKind::Match(HirMatch {
                scrutinee: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::User(enum_ty),
                    HirExprKind::Local(scrutinee),
                )),
                arms: vec![
                    HirMatchArm {
                        pattern: HirPattern::EnumVariant {
                            enum_ty,
                            variant_index: 0,
                            discriminant: 0,
                            bindings: vec![(0, binder)],
                        },
                        guard: None,
                        body: HirExpr::new(
                            HirNodeId::new(0),
                            sp(),
                            box_ty(),
                            HirExprKind::Local(binder),
                        ),
                        span: sp(),
                    },
                    HirMatchArm {
                        pattern: HirPattern::EnumVariant {
                            enum_ty,
                            variant_index: 1,
                            discriminant: 1,
                            bindings: Vec::new(),
                        },
                        guard: None,
                        body: heap_alloc(),
                        span: sp(),
                    },
                ],
            }),
        );
        let mut binder_local = HirLocal {
            id: binder,
            name: "g".into(),
            ty: box_ty(),
            span: sp(),
            ..Default::default()
        };
        if binder_stamped {
            binder_local.set_binder_owns_payload(true);
        }
        HirFunction {
            id: FunctionId::new(0),
            name: "mine".into(),
            kind: HirFunctionKind::Free,
            return_type: box_ty(),
            locals: vec![
                HirLocal {
                    id: scrutinee,
                    name: "s".into(),
                    ty: HirType::User(enum_ty),
                    span: sp(),
                    ..Default::default()
                },
                binder_local,
            ],
            body: HirBlock::new(
                vec![
                    HirStmt::new(
                        HirStmtKind::VariableDecl(HirVariableDecl {
                            local: scrutinee,
                            name: "s".into(),
                            ty: HirType::User(enum_ty),
                            init: Some(ctor),
                            mutability: Mutability::Immutable,
                        }),
                        sp(),
                    ),
                    HirStmt::new(HirStmtKind::Return(Some(matched)), sp()),
                ],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        }
    }

    #[test]
    fn test_match_over_a_local_with_a_stamped_binder_hands_the_payload_over() {
        assert_eq!(
            returned_storage(&match_over_a_local(true)),
            ReturnedStorage::SoleOwner,
            "the cleared union slot leaves the returned binder the payload's only owner"
        );
    }

    #[test]
    fn test_match_over_a_local_without_the_stamp_is_unproven() {
        assert_eq!(
            returned_storage(&match_over_a_local(false)),
            ReturnedStorage::Unproven,
            "the local enum still releases the payload, so the returned value aliases it"
        );
    }
}
