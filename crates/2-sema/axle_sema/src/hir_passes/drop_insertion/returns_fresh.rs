//! Per-function "the caller solely owns what this returns" analysis.
//!
//! A `let m = make();` binding whose `make()` returns an `own T` heap
//! object is the caller's to free — unless `make` returns an **alias**
//! (`return this;` builder chaining, a returned borrow): then `m` shares
//! storage the callee's owner already frees, and a scope-exit teardown of
//! `m` would double-free (or, for a stack-promoted receiver, `libc::free`
//! a stack pointer — a crash).
//!
//! This analysis stamps, per `FunctionId`, whether **every** return path
//! yields storage the caller now solely owns, so the drop-insertion pass can
//! register the `Call`-inited binding only when that is proven. It is
//! deliberately conservative: anything it cannot prove (a returned `self`, a
//! returned field, a native body with no visible `new`) classifies as **not**
//! owned, so the binding is left un-freed (a memory-safe leak) rather than risk
//! a double-free.
//!
//! The verdict covers every single-owner return — an owned object, a dynamic
//! `T[]`, a `Weak<T>`, an enum or struct value — because the release ledger
//! grants a release only against a stated acquisition, and a call is an
//! acquisition exactly when this says so. It is computed as a monotone
//! fixpoint over the call graph: a function whose return path is a call to
//! another joins once that one is proven, and mutual recursion that proves
//! nothing stays `Unproven`.
//!
//! # Two provenances, one verdict
//!
//! Sole ownership has two sources, not one. A `new T()` made on the return path
//! is the obvious one. The other is an **`own` parameter handed back**: `own`
//! means the *caller* transferred the storage — it withheld its own release at
//! the argument (`collect_moved_out`) and `own_params` withholds the callee's
//! too, since returning it is a hand-off — so nobody releases it and the caller
//! binding the result is again its only owner.
//!
//! Reading only the first source left `fn hand_back(own n : Node) : Node`
//! leaking every object that went through it, and the leak was invisible from
//! either side: the caller saw a call it could not prove fresh, the callee saw a
//! parameter it had given away.
//!
//! The conservatism stays where it belongs. A returned `self` is still an alias
//! — the receiver is `Borrowed`, its caller still owns the object. A returned
//! **borrowed** parameter is one too. Only `own` transfers, and only a parameter
//! neither re-assigned nor otherwise given away carries the transfer as far as
//! the `return`.
//!
//! # Why the verdict is not a boolean
//!
//! The two provenances are not interchangeable for every reader. Sole ownership
//! is what `drop_insertion` needs, and both give it. `noalias` on the return
//! slot is what **codegen** needs, and only the first gives it: that attribute
//! is the malloc-style promise that the returned pointer is *based on no pointer
//! that existed before the call*, and a parameter handed back is precisely a
//! pointer the caller already held. Collapsing the two into one `true` would
//! stamp `noalias` on a promise the callee cannot make — a miscompile with no
//! diagnostic, where the other direction costs an attribute.
//!
//! So [`ReturnedStorage`] answers with the provenance, and each reader takes the
//! half it can defend.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    collect_binding_writes, visitor, ArraySize, HirCallTarget, HirExpr, HirExprKind, HirFunction,
    HirProgram, HirStmt, HirStmtKind, HirType, LocalId,
};

use axle_hir_facts::ownership::reclaim::is_fresh_owned_alloc;
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::place::alias::peel_transparent;

use super::transferred::Transferred;

/// What each function leaves the caller holding, at index `fid.0`.
///
/// A monotone fixpoint: every function starts at [`imported_verdict`], and one
/// climbs when every return path is proven under the verdicts so far — a call
/// on a path reads its callee's current verdict, so a chain of hand-backs is
/// proven link by link and a cycle nobody breaks stays at the bottom. Verdicts
/// only strengthen, so the loop terminates.
pub(in crate::hir_passes) fn compute(
    program: &HirProgram,
    facts: &OwnershipFacts,
) -> Vec<ReturnedStorage> {
    let mut verdicts: Vec<ReturnedStorage> =
        program.functions.iter().map(imported_verdict).collect();
    let resolve = |target: &HirCallTarget| facts.resolve(target);
    loop {
        let mut changed = false;
        for (i, f) in program.functions.iter().enumerate() {
            let v = returned_storage_under(f, &verdicts, &resolve);
            if verdicts.get(i).is_some_and(|cur| v > *cur) {
                verdicts[i] = v;
                changed = true;
            }
        }
        if !changed {
            return verdicts;
        }
    }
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

/// [`returned_storage_under`] for one function on its own: no callee verdict
/// is known, so a call on a return path is `Unproven`.
#[cfg(test)]
fn returned_storage(f: &HirFunction) -> ReturnedStorage {
    returned_storage_under(f, &[], &|_| None)
}

/// What a call's result leaves the caller holding.
///
/// Ordered by strength, and the order is the fold: a single unproven path
/// makes the whole function [`Unproven`](ReturnedStorage::Unproven), and a
/// single transferred one takes [`FreshAlloc`](ReturnedStorage::FreshAlloc)
/// down to [`SoleOwner`](ReturnedStorage::SoleOwner).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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

    /// `true` when the result is also based on no pointer that existed before
    /// the call — the `noalias` precondition, which sole ownership alone does
    /// not give.
    pub(super) fn is_fresh_alloc(self) -> bool {
        matches!(self, ReturnedStorage::FreshAlloc)
    }

    /// The verdict of a function whose paths yield `self` and `other`.
    fn meet(self, other: Self) -> Self {
        self.min(other)
    }
}

impl PartialOrd for ReturnedStorage {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ReturnedStorage {
    fn cmp(&self, other: &Self) -> Ordering {
        fn rank(v: ReturnedStorage) -> u8 {
            match v {
                ReturnedStorage::Unproven => 0,
                ReturnedStorage::SoleOwner => 1,
                ReturnedStorage::FreshAlloc => 2,
            }
        }
        rank(*self).cmp(&rank(*other))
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
            | HirType::User(_)
    )
}

/// The weakest verdict any of `f`'s return paths earns under the callee
/// verdicts proven so far, when its declared return is a single-owner type. A
/// function with no return at all (e.g. an `extern "C"` declaration) is
/// [`ReturnedStorage::Unproven`].
fn returned_storage_under(
    f: &HirFunction,
    proven: &[ReturnedStorage],
    resolve: &dyn Fn(&HirCallTarget) -> Option<u32>,
) -> ReturnedStorage {
    if !returns_single_owner(&f.return_type) {
        return ReturnedStorage::Unproven;
    }
    let (written_locals, written_params) = collect_binding_writes(&f.body);
    let transferred = Transferred::of(f, &written_locals, &written_params);
    let mut ctx = PathCtx {
        proven,
        resolve,
        transferred: &transferred,
        written: &written_locals,
        fresh_locals: HashMap::new(),
    };
    // The locals that hold a proven value: declared from one and never
    // written again. Collected in statement order, so a local declared from
    // another proven local is proven too.
    let mut binder = FreshLocals { ctx: &mut ctx };
    visitor::walk_hir_block(&mut binder, &f.body);
    let mut v = FreshReturnVisitor {
        ctx: &ctx,
        verdict: ReturnedStorage::FreshAlloc,
        saw_return: false,
    };
    visitor::walk_hir_block(&mut v, &f.body);
    // The function body's own tail expression is a return value too;
    // nested block tails are intermediate values and are not.
    if let Some(tail) = &f.body.result {
        v.saw_return = true;
        v.verdict = v.verdict.meet(path_storage(tail, &ctx));
    }
    if v.saw_return {
        v.verdict
    } else {
        ReturnedStorage::Unproven
    }
}

/// What the path analysis reads: the callee verdicts so far, the names the
/// caller transferred in, the slots the body writes after binding them, and
/// the locals found to hold a proven value.
struct PathCtx<'a> {
    proven: &'a [ReturnedStorage],
    resolve: &'a dyn Fn(&HirCallTarget) -> Option<u32>,
    transferred: &'a Transferred,
    written: &'a HashSet<LocalId>,
    /// `LocalId.0` → the verdict of the value it was declared from.
    fresh_locals: HashMap<u32, ReturnedStorage>,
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
/// The same guard covers the transferred names ([`Transferred`]).
fn path_storage(e: &HirExpr, ctx: &PathCtx<'_>) -> ReturnedStorage {
    let leaf = peel_transparent(e);
    if is_fresh_owned_alloc(leaf) {
        return ReturnedStorage::FreshAlloc;
    }
    match &leaf.kind {
        HirExprKind::EnumCtor { .. }
        | HirExprKind::Downgrade(_)
        | HirExprKind::TryUnwrapShared(_) => ReturnedStorage::FreshAlloc,
        HirExprKind::Local(id) => {
            if let Some(v) = ctx.fresh_locals.get(&id.0) {
                *v
            } else if ctx.transferred.locals.contains(&id.0) {
                ReturnedStorage::SoleOwner
            } else {
                ReturnedStorage::Unproven
            }
        }
        HirExprKind::Param(id) if ctx.transferred.params.contains(&id.0) => {
            ReturnedStorage::SoleOwner
        }
        HirExprKind::Call(call) => (ctx.resolve)(&call.target)
            .and_then(|fid| ctx.proven.get(fid as usize).copied())
            .unwrap_or(ReturnedStorage::Unproven),
        _ => ReturnedStorage::Unproven,
    }
}

/// Collects the locals declared from a proven value and never written again —
/// `let a = malloc<i64>(4);`, `let b = make();`, `let c = a;`.
struct FreshLocals<'a, 'b> {
    ctx: &'a mut PathCtx<'b>,
}

impl HirVisit for FreshLocals<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            if let Some(init) = &d.init {
                if !self.ctx.written.contains(&d.local) {
                    let v = path_storage(init, self.ctx);
                    if v.caller_solely_owns() {
                        self.ctx.fresh_locals.insert(d.local.0, v);
                    }
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        walk_hir_expr(self, expr);
    }
}

struct FreshReturnVisitor<'a, 'b> {
    ctx: &'a PathCtx<'b>,
    /// The weakest verdict seen so far — [`ReturnedStorage::FreshAlloc`] until
    /// a path says otherwise.
    verdict: ReturnedStorage,
    saw_return: bool,
}

impl HirVisit for FreshReturnVisitor<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            self.saw_return = true;
            self.verdict = self.verdict.meet(path_storage(e, self.ctx));
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::{Mutability, OwnershipKind};
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, FunctionId, HirAllocation, HirAssignExpr, HirBlock, HirExpr, HirExprKind,
        HirFunctionKind, HirLValue, HirNodeId, HirStmt, HirStmtKind, HirVariableDecl, LocalId,
        ParamId, PassId, Reason, Stamped, TypeId,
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

    /// `return self;`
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
        let verdicts = compute(&p, &facts);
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
        let verdicts = compute(&p, &facts);
        assert_eq!(verdicts, vec![ReturnedStorage::Unproven; 2]);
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
        assert_eq!(compute(&p, &facts), vec![ReturnedStorage::FreshAlloc]);
    }

    /// The control: a body-less function nobody stamped — a foreign `extern`
    /// — proves nothing, so its result is never taken as the caller's.
    #[test]
    fn test_returns_fresh_unstamped_native_stays_unproven() {
        let mut p = HirProgram::new();
        p.push_function(native_factory(0, false));
        let facts = OwnershipFacts::build(&p);
        assert_eq!(compute(&p, &facts), vec![ReturnedStorage::Unproven]);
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
        let verdicts = compute(&p, &facts);
        assert_eq!(
            verdicts[1],
            ReturnedStorage::FreshAlloc,
            "the wrapper hands back what the factory handed it"
        );
    }
}
