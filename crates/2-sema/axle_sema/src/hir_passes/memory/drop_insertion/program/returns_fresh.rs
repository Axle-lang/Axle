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
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    collect_binding_writes, collect_local_reads, record_binding_write, visitor, ArraySize,
    HirCallTarget, HirExpr, HirExprKind, HirFunction, HirLValue, HirMatch, HirPattern, HirProgram,
    HirStmt, HirStmtKind, HirType, LocalId,
};

use axle_hir_facts::ownership::reclaim::{is_fresh_owned_alloc_with, FreshTemps};
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::ownership::strings::OwnedStringProducers;

use axle_sema_kernel::dataflow::iterate_to_fixpoint;

use crate::hir_passes::memory::drop_insertion::bindings::parked_locals::ParkedLocals;
use crate::hir_passes::memory::drop_insertion::bindings::sole_use_temps::SoleUseTemps;
use crate::hir_passes::memory::drop_insertion::bindings::transferred::Transferred;

use super::callee_returns::{CalleeReturns, TraitDispatch};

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
            .map(|((f, temps), verdict)| verdict.max(returned_storage_under(f, temps, callees)))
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

/// [`returned_storage_under`] for one function on its own: no callee verdict is
/// known, so a call on a return path is `Unproven`.
#[cfg(test)]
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
    )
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
pub(super) fn returns_single_owner(ty: &HirType) -> bool {
    matches!(
        ty,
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
    let mut ctx = PathCtx {
        callees,
        temps,
        transferred: &transferred,
        written: &written_locals,
        parked: &parked,
        payload_binders: &payload_binders,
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
    f.for_each_return_value(|value| {
        saw_return = true;
        verdict = verdict.meet(path_storage(value, &ctx));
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
struct PathCtx<'a> {
    callees: CalleeReturns<'a>,
    /// The `string` temps a returned struct literal may take a buffer over
    /// from ([`SoleUseTemps`]).
    temps: &'a SoleUseTemps<'a>,
    transferred: &'a Transferred,
    written: &'a HashSet<LocalId>,
    /// The locals and parameters the body hands to a second owner: one of them
    /// is not the caller's alone however it was declared or transferred in.
    parked: &'a ParkedLocals,
    /// The payload binders `payload_binder_move` stamped
    /// ([`axle_hir::HirLocal::binder_owns_payload`]): their union slot is
    /// cleared for the arm, so a returned binder hands the payload out instead
    /// of aliasing what the local enum still releases.
    payload_binders: &'a HashSet<LocalId>,
    /// The verdict of the value each local was declared from.
    fresh_locals: HashMap<LocalId, ReturnedStorage>,
}

impl FreshTemps for PathCtx<'_> {
    fn is_sole_use_fresh(&self, local: u32) -> bool {
        self.temps.is_sole_use_fresh(local)
    }

    fn owns_nothing(&self, ty: &HirType) -> bool {
        self.temps.owns_nothing(ty)
    }

    fn call_hands_over(&self, target: &HirCallTarget) -> bool {
        self.callees.hands_over(target)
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
fn path_storage(e: &HirExpr, ctx: &PathCtx<'_>) -> ReturnedStorage {
    let leaf = e.peel_transparent();
    if is_fresh_owned_alloc_with(leaf, ctx) {
        return ReturnedStorage::FreshAlloc;
    }
    match &leaf.kind {
        HirExprKind::EnumCtor { .. }
        | HirExprKind::Downgrade(_)
        | HirExprKind::TryUnwrapShared(_) => ReturnedStorage::FreshAlloc,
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
        HirExprKind::Call(call) => ctx.callees.verdict(&call.target),
        HirExprKind::Match(m) => match_storage(m, ctx),
        _ => ReturnedStorage::Unproven,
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

/// Collects the locals that hold a proven value at every `return`:
/// `let a = new i64[4];`, `let b = make();`, `let c = a;` never written again,
/// and a local whose every later write is a plain store of a proven value
/// (`a = new Node(2);`).
///
/// A rewritten local is settled once the walk has seen all its writes
/// ([`FreshLocals::settle`]): the verdict is the weakest of its initialiser and
/// each store, and any other write — compound, `++`, address taken — leaves it
/// unproven, since a pointer may store through it.
struct FreshLocals<'a, 'b> {
    ctx: &'a mut PathCtx<'b>,
    /// The verdict of the initialiser of each rewritten local.
    declared: HashMap<LocalId, ReturnedStorage>,
    /// The weakest verdict among the plain stores to each local.
    stores: HashMap<LocalId, ReturnedStorage>,
    /// The locals written by something other than a plain store.
    opaque: HashSet<LocalId>,
}

impl<'a, 'b> FreshLocals<'a, 'b> {
    fn new(ctx: &'a mut PathCtx<'b>) -> Self {
        Self {
            ctx,
            declared: HashMap::new(),
            stores: HashMap::new(),
            opaque: HashSet::new(),
        }
    }

    /// Records the verdict of `local = value;`.
    fn note_store(&mut self, local: LocalId, value: &HirExpr) {
        let verdict = store_storage(value, local, self.ctx);
        let slot = self
            .stores
            .entry(local)
            .or_insert(ReturnedStorage::FreshAlloc);
        *slot = slot.meet(verdict);
    }

    /// Publishes every rewritten local whose initialiser and stores all prove.
    fn settle(self) {
        let Self {
            ctx,
            declared,
            stores,
            opaque,
        } = self;
        for (local, initial) in declared {
            if opaque.contains(&local) {
                continue;
            }
            let stored = stores
                .get(&local)
                .copied()
                .unwrap_or(ReturnedStorage::FreshAlloc);
            let verdict = initial.meet(stored);
            if verdict.caller_solely_owns() {
                ctx.fresh_locals.insert(local, verdict);
            }
        }
    }
}

/// What `local = value;` leaves in `local`.
///
/// A value that is itself a name (`a = b;`, a parameter, a `match` over one) is
/// refused: the store would share storage another binding still releases. A
/// value that reads `local` (`a = a.next;`) is refused too, since the old
/// object is still reachable from the new one.
fn store_storage(value: &HirExpr, local: LocalId, ctx: &PathCtx<'_>) -> ReturnedStorage {
    let leaf = value.peel_transparent();
    let names_storage = matches!(
        &leaf.kind,
        HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::SelfExpr
            | HirExprKind::Match(_)
    );
    if names_storage || collect_local_reads(value).contains(&local) {
        return ReturnedStorage::Unproven;
    }
    path_storage(value, ctx)
}

/// The local and value of a plain `local = value;`, when `expr` is one.
fn plain_store_to_local(expr: &HirExpr) -> Option<(LocalId, &HirExpr)> {
    match &expr.kind {
        HirExprKind::Assign(assign) => match &assign.target {
            HirLValue::Local(local) => Some((*local, assign.value.as_ref())),
            HirLValue::Param(_)
            | HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => None,
        },
        _ => None,
    }
}

impl HirVisit for FreshLocals<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            if let Some(init) = &d.init {
                if !self.ctx.parked.contains(d.local) {
                    let v = path_storage(init, self.ctx);
                    if v.caller_solely_owns() {
                        if self.ctx.written.contains(&d.local) {
                            self.declared.insert(d.local, v);
                        } else {
                            self.ctx.fresh_locals.insert(d.local, v);
                        }
                    }
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match plain_store_to_local(expr) {
            Some((local, value)) => self.note_store(local, value),
            None => {
                // Params are not tracked here; the scratch set only absorbs them.
                let mut params = HashSet::new();
                record_binding_write(expr, &mut self.opaque, &mut params);
            }
        }
        walk_hir_expr(self, expr);
    }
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
