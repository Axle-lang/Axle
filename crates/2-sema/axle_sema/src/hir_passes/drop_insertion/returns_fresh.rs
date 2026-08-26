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
//! parameter it had given away. The `T[]` shape did not share it, because the
//! array declaration path claims unconditionally rather than on a provenance.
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

use std::collections::HashSet;

use super::collectors::peel_to_backed;
use super::release::Backed;
use crate::hir_passes::escape::{OriginMap, OriginVariants};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirExpr, HirExprKind, HirFunction, HirLValue, HirProgram, HirStmt, HirStmtKind, HirType,
};

/// What each function leaves the caller holding, at index `fid.0`.
pub(super) fn compute(program: &HirProgram) -> Vec<ReturnedStorage> {
    program.functions.iter().map(returned_storage).collect()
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
    pub(super) fn caller_solely_owns(self) -> bool {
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
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ReturnedStorage {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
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

/// The weakest verdict any of `f`'s return paths earns, when its declared
/// return is an `own T` heap object. A function with no return at all (e.g. an
/// `extern "C"` declaration) is [`ReturnedStorage::Unproven`].
fn returned_storage(f: &HirFunction) -> ReturnedStorage {
    if !matches!(f.return_type, HirType::HeapOwned(_)) {
        return ReturnedStorage::Unproven;
    }
    let transferred = Transferred::of(f);
    // `HeapOnly` origins: `lookup_local` answers Some *iff* the local was
    // initialised from a `HeapAlloc` — exactly the "returns a local that
    // is a fresh heap object" case, excluding stack / arena / shared
    // backings (which a returned binding can never legally be anyway).
    let origins = OriginMap::build(&f.body, OriginVariants::HeapOnly);
    let mut v = FreshReturnVisitor {
        origins: &origins,
        transferred: &transferred,
        verdict: ReturnedStorage::FreshAlloc,
        saw_return: false,
    };
    axle_hir::visitor::walk_hir_block(&mut v, &f.body);
    // The function body's own tail expression is a return value too;
    // nested block tails are intermediate values and are not.
    if let Some(tail) = &f.body.result {
        v.saw_return = true;
        v.verdict = v.verdict.meet(path_storage(tail, &origins, &transferred));
    }
    if v.saw_return {
        v.verdict
    } else {
        ReturnedStorage::Unproven
    }
}

/// What one return path yields: an allocation made here
/// ([`FreshAlloc`](ReturnedStorage::FreshAlloc)), storage the caller transferred
/// in ([`SoleOwner`](ReturnedStorage::SoleOwner)), or nothing proven.
///
/// The reassignment guard is load-bearing for soundness: a local reassigned
/// after its `let`-init (`let m = new T(); …; m = other; return m;`) no longer
/// provably holds the fresh allocation its origin records — `other` may be an
/// aliased parameter / borrow the caller still owns. Trusting the stale origin
/// would stamp the function fresh, and drop-insertion would free the caller's
/// `let x = f()` binding at scope exit → a double-free. Treating a reassigned
/// local as unproven keeps the failure on the safe side (a leak). The same
/// guard covers the transferred names ([`Transferred`]).
fn path_storage(e: &HirExpr, origins: &OriginMap, transferred: &Transferred) -> ReturnedStorage {
    match &e.kind {
        HirExprKind::HeapAlloc(_) => ReturnedStorage::FreshAlloc,
        HirExprKind::Cast(c) => path_storage(&c.expr, origins, transferred),
        HirExprKind::Local(id) => {
            if origins.lookup_local(id.0).is_some() && !origins.local_is_reassigned(id.0) {
                ReturnedStorage::FreshAlloc
            } else if transferred.locals.contains(&id.0) {
                ReturnedStorage::SoleOwner
            } else {
                ReturnedStorage::Unproven
            }
        }
        HirExprKind::Param(id) if transferred.params.contains(&id.0) => ReturnedStorage::SoleOwner,
        _ => ReturnedStorage::Unproven,
    }
}

/// The names in one body that hold storage the **caller** transferred to it.
///
/// Two sets rather than one predicate, because the second is derived from the
/// first: an `own` parameter, and a local whose declaration binds one
/// (`let c = n; … return c;`). Both are reached through the same peeler the
/// release ledger uses ([`peel_to_backed`]), so "which name is this" cannot mean
/// one thing here and another where the release is filed.
///
/// A name written after it was bound is excluded from both. A parameter slot
/// (`n = other;`) or a local slot may be made to hold something else entirely,
/// and the transfer proved nothing about *that*. The exclusion is flow-
/// insensitive — a write anywhere in the body disqualifies the name everywhere —
/// which loses a release and never invents one.
#[derive(Default)]
struct Transferred {
    /// `ParamId.0` of every `own` parameter never written through its own slot.
    params: HashSet<u32>,
    /// `LocalId.0` of every never-reassigned local declared from one of them.
    locals: HashSet<u32>,
}

impl Transferred {
    fn of(f: &HirFunction) -> Self {
        let mut written = WrittenSlots::default();
        axle_hir::visitor::walk_hir_block(&mut written, &f.body);

        let self_param = f.receiver_param();
        let params: HashSet<u32> = f
            .params
            .iter()
            // The receiver is never transferred: `self` is `Borrowed`, so a
            // returned `this` stays the alias it always was.
            .filter(|p| Some(p.id) != self_param)
            .filter(|p| p.ownership.retains_argument())
            .map(|p| p.id.0)
            .filter(|id| !written.params.contains(id))
            .collect();

        let mut binder = TransferredLocals {
            self_param,
            params: &params,
            written: &written.locals,
            locals: HashSet::new(),
        };
        axle_hir::visitor::walk_hir_block(&mut binder, &f.body);
        let locals = binder.locals;
        Self { params, locals }
    }
}

/// Every slot the body writes after its binding — a parameter slot or a local
/// slot. A name that can be made to hold something else proves nothing about
/// what it holds at the `return`.
#[derive(Default)]
struct WrittenSlots {
    params: HashSet<u32>,
    locals: HashSet<u32>,
}

impl HirVisit for WrittenSlots {
    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Param(id) => {
                self.params.insert(id.0);
            }
            HirLValue::Local(id) => {
                self.locals.insert(id.0);
            }
            // A write *through* a place does not rebind the name itself.
            HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_) => {}
            HirLValue::Error => {}
        }
    }
}

/// The locals declared from a transferred parameter — `let c = n;`.
struct TransferredLocals<'a> {
    self_param: Option<axle_hir::ParamId>,
    params: &'a HashSet<u32>,
    written: &'a HashSet<u32>,
    locals: HashSet<u32>,
}

impl HirVisit for TransferredLocals<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            if let Some(init) = &d.init {
                if let Some(Backed::Param(p)) = peel_to_backed(init, self.self_param) {
                    if self.params.contains(&p.0) && !self.written.contains(&d.local.0) {
                        self.locals.insert(d.local.0);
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

struct FreshReturnVisitor<'a> {
    origins: &'a OriginMap,
    transferred: &'a Transferred,
    /// The weakest verdict seen so far — [`ReturnedStorage::FreshAlloc`] until
    /// a path says otherwise.
    verdict: ReturnedStorage,
    saw_return: bool,
}

impl HirVisit for FreshReturnVisitor<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            self.saw_return = true;
            self.verdict = self
                .verdict
                .meet(path_storage(e, self.origins, self.transferred));
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirAllocation, HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirFunctionKind,
        HirLValue, HirNodeId, HirStmt, HirStmtKind, HirVariableDecl, LocalId, ParamId, TypeId,
    };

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
            vec![parameter(0, axle_common::OwnershipKind::Owned)],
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
            vec![parameter(0, axle_common::OwnershipKind::Borrowed)],
            vec![return_param(0)],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }

    /// So is a `mut` one — `mut` is a borrow that may write, never a transfer.
    #[test]
    fn test_returns_fresh_returned_mut_param_is_still_an_alias() {
        let f = owned_fn_with(
            vec![parameter(0, axle_common::OwnershipKind::Mutable)],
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
            vec![parameter(0, axle_common::OwnershipKind::Owned)],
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
            vec![parameter(0, axle_common::OwnershipKind::Owned)],
            vec![let_decl(0, param_read()), return_local(0)],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::SoleOwner);
    }

    /// And only for an `own` one — the same re-bind over a borrowed parameter
    /// carries no transfer to survive.
    #[test]
    fn test_returns_fresh_rebind_of_a_borrowed_param_carries_nothing() {
        let f = owned_fn_with(
            vec![parameter(0, axle_common::OwnershipKind::Borrowed)],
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
                parameter(0, axle_common::OwnershipKind::Owned),
                parameter(1, axle_common::OwnershipKind::Borrowed),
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
                parameter(0, axle_common::OwnershipKind::Owned),
                parameter(1, axle_common::OwnershipKind::Borrowed),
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
            vec![parameter(0, axle_common::OwnershipKind::Owned)],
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
            vec![parameter(0, axle_common::OwnershipKind::Borrowed)],
            vec![
                HirStmt::new(HirStmtKind::Return(Some(heap_alloc())), sp()),
                return_param(0),
            ],
        );
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
    }
}
