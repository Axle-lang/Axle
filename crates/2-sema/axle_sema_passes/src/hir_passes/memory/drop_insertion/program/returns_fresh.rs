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
//! Anything it cannot prove (a returned `self`, a returned field of an object the
//! body does not release whole, a native body with no visible `new`) classifies as
//! not owned — a memory-safe leak rather than a double-free. A field the walk takes
//! out of a holder it releases (`fields::taken_field`) is the caller's.
//!
//! # Why it assumes before it proves
//!
//! `return rows(n - 1);` inside `rows` hands over what `rows` hands over. Starting
//! from "nothing is proven", that path waits for the answer it is part of, and no
//! caller of a recursive function ever releases what it receives. So the verdict is
//! the **greatest** fixpoint over the call graph: every body is assumed to hand over a
//! fresh allocation, and comes down to what its weakest path shows.
//!
//! The assumption is sound because a result exists only once the recursion ended. The
//! innermost call ended on a path that calls nobody of the cycle, and that path was
//! judged on its own; each call above it handed on what the one below did. Bodies that
//! only return each other's result never return.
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

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::ReturnedStorage;

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::strings::OwnedStringProducers;

use axle_sema_kernel::dataflow::descend_worklist;

use crate::hir_passes::memory::drop_insertion::elements::taken_element::TakenElementOwners;

use super::callee_returns::{CalleeReturns, TraitDispatch};
use super::return_paths::ReturnPaths;

/// What each function leaves the caller holding, at index `fid`.
///
/// Every body starts at the strongest verdict and comes down to its weakest return
/// path; a call on a path reads its callee's current verdict, so one borrowed result
/// brings down every function that hands it on, around a cycle too. A function is asked
/// again only when a function it calls came down ([`descend_worklist`]).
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
    let strings = OwnedStringProducers::build(program);
    let bodies: Vec<Option<ReturnPaths<'_>>> = program
        .functions
        .iter()
        .map(|f| ReturnPaths::of(f, facts, &strings, &program.types))
        .collect();
    let assumed = program
        .functions
        .iter()
        .zip(&bodies)
        .map(|(f, body)| match body {
            Some(_) => ReturnedStorage::FreshAlloc,
            None => unread_verdict(f),
        })
        .collect();
    let nothing_proven = CalleeReturns {
        facts,
        proven: &[],
        dispatch,
    };

    let settled = descend_worklist(
        assumed,
        ReturnedStorage::HEIGHT,
        |function| match &bodies[function] {
            Some(paths) => paths.bodies_called(nothing_proven),
            None => Vec::new(),
        },
        |function, standing| match &bodies[function] {
            Some(paths) => {
                let callees = CalleeReturns {
                    proven: standing,
                    ..nothing_proven
                };
                paths.verdict(callees, taken)
            }
            None => standing[function],
        },
    );
    // Cut short, a descent still holds assumptions: an empty table answers `Unproven` for
    // every function, which leaks and never frees twice.
    settled.trusted().unwrap_or_default()
}

/// The functions whose verdict leaves its caller the sole
/// owner — the set a launch's proof reads
/// ([`crate::hir_analyses::memory::launch_result`]).
pub(in crate::hir_passes) fn sole_owner_fids(verdicts: &[ReturnedStorage]) -> HashSet<FunctionId> {
    verdicts
        .iter()
        .enumerate()
        .filter(|(_, verdict)| verdict.caller_solely_owns())
        .filter_map(|(index, _)| u32::try_from(index).ok())
        .map(FunctionId::new)
        .collect()
}

/// The verdict of a function whose return paths nobody reads here: what its own
/// compilation proved, when this one cannot see its body.
///
/// A stdlib method is compiled with its body once, by the stdlib build, and
/// reaches every program as a body-less declaration whose `returned_storage`
/// stamp is that build's verdict. Read as `Unproven`, its result would have no
/// release at the caller. A foreign function nobody stamped, and a body whose
/// result no single owner can hold, prove nothing.
fn unread_verdict(f: &HirFunction) -> ReturnedStorage {
    match f.is_native {
        true => *f.returned_storage,
        false => ReturnedStorage::Unproven,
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
///
/// So is a `Future<T>`: the verdict is then about the `T` its awaiter receives,
/// the handle itself being a number nobody frees.
pub(super) fn returns_single_owner(ty: &HirType) -> bool {
    matches!(
        ty.peel_nullable().awaited_value().peel_nullable(),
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

#[cfg(test)]
mod tests {
    use axle_common::{Mutability, OwnershipKind};
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::positions::{FieldIndex, VariantIndex};
    use axle_hir_core::verdict::{AccessBytes, HirFunctionKind};

    use axle_hir::expr::{
        HirAllocation, HirAssignExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirMatch,
        HirMatchArm,
    };
    use axle_hir::pattern::HirPattern;
    use axle_hir::program::HirLocal;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

    use super::*;

    /// The verdict of one function on its own: no callee verdict is known, so a
    /// call on a return path is `Unproven`.
    fn returned_storage(f: &HirFunction) -> ReturnedStorage {
        let program = HirProgram::new();
        let facts = OwnershipFacts::build(&program);
        let strings = OwnedStringProducers::build(&program);
        let callees = CalleeReturns {
            facts: &facts,
            proven: &[],
            dispatch: &TraitDispatch::default(),
        };
        ReturnPaths::of(f, &facts, &strings, &program.types)
            .map_or(ReturnedStorage::Unproven, |paths| {
                paths.verdict(callees, &TakenElementOwners::default())
            })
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

    /// `let l<id> : Box;`
    fn let_without_a_value(id: u32) -> HirStmt {
        let mut stmt = let_decl(id, heap_alloc());
        if let HirStmtKind::VariableDecl(decl) = &mut stmt.kind {
            decl.init = None;
        }
        stmt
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

    fn parameter(
        id: u32,
        ownership: axle_common::OwnershipKind,
    ) -> axle_hir::program::HirParameter {
        axle_hir::program::HirParameter {
            id: ParamId::new(id),
            name: format!("p{id}"),
            ty: box_ty(),
            ownership,
            span: sp(),
            ..Default::default()
        }
    }

    /// [`owned_fn`] with a parameter list.
    fn owned_fn_with(
        params: Vec<axle_hir::program::HirParameter>,
        stmts: Vec<HirStmt>,
    ) -> HirFunction {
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

    /// `let m : Box; m = new Box(); m = new Box(); return m;`: a name declared without a
    /// value holds what its stores gave it, and nothing else.
    #[test]
    fn test_returns_fresh_local_declared_without_a_value_is_what_its_stores_are() {
        let filled_by = |last: HirExpr| {
            owned_fn(vec![
                let_without_a_value(0),
                reassign(0, heap_alloc()),
                reassign(0, last),
                return_local(0),
            ])
        };
        let filled = filled_by(heap_alloc());
        let filled_or_borrowed = filled_by(param_read());
        assert_eq!(returned_storage(&filled), ReturnedStorage::FreshAlloc);
        assert_eq!(
            returned_storage(&filled_or_borrowed),
            ReturnedStorage::Unproven
        );
    }

    /// A name no store fills proves nothing.
    #[test]
    fn test_returns_fresh_local_never_filled_is_unproven() {
        let f = owned_fn(vec![let_without_a_value(0), return_local(0)]);
        assert_eq!(returned_storage(&f), ReturnedStorage::Unproven);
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

    /// `m = other;` where `other` is a fresh local: two names for one block, which
    /// the exit hands out under either.
    #[test]
    fn test_returns_fresh_local_rewritten_from_another_fresh_local_is_fresh() {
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
        assert_eq!(returned_storage(&f), ReturnedStorage::FreshAlloc);
    }

    /// `m = other;` where `other` is itself rewritten from a parameter.
    #[test]
    fn test_returns_fresh_local_rewritten_from_a_rewritten_local_is_unproven() {
        let other = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            box_ty(),
            HirExprKind::Local(LocalId::new(1)),
        );
        let f = owned_fn(vec![
            let_decl(0, heap_alloc()),
            let_decl(1, heap_alloc()),
            reassign(1, param_read()),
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
                        index: FieldIndex::new(0),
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
    fn test_returns_fresh_and_transfer_paths_agree() {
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
                HirExprKind::Field(axle_hir::expr::HirFieldExpr {
                    receiver: Box::new(receiver),
                    index: FieldIndex::new(0),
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
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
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

    /// `fn a() { return b(); } fn b() { return a(); }` — neither ever returns, so no
    /// result contradicts what was assumed, and the descent still ends.
    #[test]
    fn test_returns_fresh_fixpoint_keeps_a_cycle_that_never_returns() {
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
        assert_eq!(verdicts, vec![ReturnedStorage::FreshAlloc; 2]);
    }

    // ── a returned struct literal over a parked producer ──────────────────

    /// `fn mk() : Rec { let t : string = name(); return Rec { name: t }; }` —
    /// the shape lowering gives a literal whose field is a call: the call is
    /// parked in a temp the literal then takes over. `fid 0` is the native
    /// `string` producer, `fid 1` the function under test.
    fn struct_over_parked_producer() -> HirProgram {
        struct_over_temp(vec![temp_declared(Some(call_to(0, HirType::String)))])
    }

    /// `var t : string = <init>;`, `t` being local 0.
    fn temp_declared(init: Option<HirExpr>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "t".into(),
                ty: HirType::String,
                init,
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    /// `t = <value>;`, `t` being local 0.
    fn temp_filled(value: HirExpr) -> HirStmt {
        let store = HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(0)),
            value: Box::new(value),
        });
        let store = HirExpr::new(HirNodeId::new(0), sp(), HirType::String, store);
        HirStmt::new(HirStmtKind::Expression(store), sp())
    }

    /// `fn mk() : Rec { <given> return Rec { name: t }; }`, `given` declaring and filling
    /// `t`, local 0.
    fn struct_over_temp(given: Vec<HirStmt>) -> HirProgram {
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
        let literal = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::User(rec),
            HirExprKind::StructInit(axle_hir::expr::HirStructInit {
                ty: rec,
                fields: vec![axle_hir::expr::HirFieldInit {
                    index: FieldIndex::new(0),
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
        let mut stmts = given;
        stmts.push(HirStmt::new(HirStmtKind::Return(Some(literal)), sp()));
        p.push_function(HirFunction {
            id: FunctionId::new(1),
            name: "mk".into(),
            kind: HirFunctionKind::Free,
            return_type: HirType::User(rec),
            body: HirBlock::new(stmts, sp()),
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

    /// What `mk` hands back when `given` declares and fills its temp.
    fn verdict_of_temp(given: Vec<HirStmt>) -> ReturnedStorage {
        let p = struct_over_temp(given);
        let facts = OwnershipFacts::build(&p);
        compute(&p, &facts, &TraitDispatch::of(&p))[1]
    }

    /// A name declared empty and filled by a store holds what the store gives it.
    #[test]
    fn test_returns_fresh_struct_literal_over_a_temp_filled_by_a_store_is_fresh() {
        let made = || call_to(0, HirType::String);
        let once = vec![temp_declared(None), temp_filled(made())];
        assert_eq!(verdict_of_temp(once), ReturnedStorage::FreshAlloc);

        let twice = vec![temp_declared(Some(made())), temp_filled(made())];
        assert_eq!(verdict_of_temp(twice), ReturnedStorage::FreshAlloc);
    }

    /// One value another owner may hold is enough: the literal may have taken that one.
    #[test]
    fn test_returns_fresh_struct_literal_over_a_temp_given_another_value_is_unproven() {
        let made = || call_to(0, HirType::String);
        let borrowed = || {
            let param = HirExprKind::Param(ParamId::new(0));
            HirExpr::new(HirNodeId::new(0), sp(), HirType::String, param)
        };
        let bodies = [
            vec![temp_declared(Some(made())), temp_filled(borrowed())],
            vec![temp_declared(Some(borrowed())), temp_filled(made())],
            vec![temp_declared(None), temp_filled(borrowed())],
        ];
        for given in bodies {
            assert_eq!(verdict_of_temp(given), ReturnedStorage::Unproven);
        }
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
    fn native_factory(id: u32, stamped: ReturnedStorage) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            name: format!("factory{id}"),
            kind: HirFunctionKind::Free,
            return_type: box_ty(),
            is_native: true,
            returned_storage: ReturnedStorage::proven_by_return_paths(stamped),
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
        p.push_function(native_factory(0, ReturnedStorage::FreshAlloc));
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
        p.push_function(native_factory(0, ReturnedStorage::Unproven));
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
        p.push_function(native_factory(0, ReturnedStorage::FreshAlloc));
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
        verdicts[function.id.index()]
    }

    /// The nullable returns the next tests ask about.
    const NULLABLE: &str = r#"
class Box {
    pub v : i64;
    Box(v : i64) { self.v = v; }
}

class Keeper {
    pub kept : Box;
    Keeper() { self.kept = new Box(0); }
    pub fn kept(self) : Box | null { return self.kept; }
}

fn maybe(k : i64) : Box | null {
    if (k % 2 == 0) { return null; }
    return new Box(k);
}

fn nothing() : Box | null { return null; }

fn widened(k : i64) : Box | null {
    let l : Box = new Box(k);
    return l;
}

fn main() : i32 { return 0; }
"#;

    /// A fresh local returned into a nullable return reaches the caller under a
    /// widening cast that keeps the object: the caller is still its only owner.
    #[test]
    fn test_returns_fresh_a_fresh_local_returned_through_a_nullable_widening_is_fresh() {
        assert!(verdict_of(NULLABLE, "widened").caller_solely_owns());
    }

    /// `null` on one path and a new object on the other: the caller owns what
    /// comes back whenever it is not null.
    #[test]
    fn test_returns_fresh_null_or_new_is_fresh() {
        assert!(verdict_of(NULLABLE, "maybe").caller_solely_owns());
    }

    /// The names and literals the next tests ask about.
    const NAMED: &str = r#"
class Box { pub k : i64; Box(k : i64) { self.k = k; } }

fn literal() : Box[] { let xs : Box[] = [new Box(1), new Box(2)]; return xs; }

fn literalRewritten() : Box[] {
    var xs : Box[] = [new Box(1)];
    xs = [new Box(2)];
    return xs;
}

fn maybe(refused : bool) : Box | null {
    var out : Box | null = null;
    if (!refused) { let made = new Box(1); out = made; }
    return out;
}

fn takes() : void { let held = maybe(false); }

fn borrowed(b : Box, taken : bool) : Box | null {
    var out : Box | null = null;
    if (taken) { let seen = b; out = seen; }
    return out;
}

fn main() : i32 { return 0; }
"#;

    /// An array literal of objects lowers to a block over a buffer it allocates:
    /// a name for it is as fresh as the literal.
    #[test]
    fn test_returns_fresh_named_array_literal_is_fresh() {
        assert!(verdict_of(NAMED, "literal").caller_solely_owns());
        assert!(verdict_of(NAMED, "literalRewritten").caller_solely_owns());
    }

    /// `out = made;` under a branch, through the widening to `Box | null`. The caller is asked,
    /// not the finished body: the release written ahead of the store ends a block `out` may
    /// share with another name, which a second reading has to refuse.
    #[test]
    fn test_returns_fresh_nullable_local_given_a_fresh_name_is_fresh() {
        let program = crate::tests::analyze_code_uninlined(NAMED);
        let is_release = |kind: &HirStmtKind| matches!(kind, HirStmtKind::DropOwnedObject { .. });
        assert_eq!(crate::tests::count_stmts(&program, "takes", is_release), 1);
    }

    /// The name stored was read from a parameter: the caller still releases it.
    #[test]
    fn test_returns_fresh_nullable_local_given_a_borrowed_name_is_unproven() {
        assert!(!verdict_of(NAMED, "borrowed").caller_solely_owns());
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

    /// The enum values the next tests ask about.
    const ENUMS: &str = r#"
enum Slot { Empty, Full(Box), Pair(Box, Box), Tagged(Box, string), Counted(Shared<Box>) }
class Box { pub v : i64; Box(v : i64) { self.v = v; } }
class Keeper { pub kept : Box; Keeper() { self.kept = new Box(0); } }

fn empty() : Slot { return Slot::Empty; }
fn made() : Slot { return Slot::Full(new Box(1)); }
fn madeByName() : Slot { let b = new Box(1); return Slot::Full(b); }
fn counted(s : Shared<Box>) : Slot { return Slot::Counted(s); }

fn given(own b : Box) : Slot { return Slot::Full(b); }
fn givenBesideANewOne(own b : Box) : Slot { return Slot::Pair(new Box(1), b); }
fn givenBesideALiteral(own b : Box) : Slot { return Slot::Tagged(b, "tag"); }

fn lent(b : Box) : Slot { return Slot::Full(b); }
fn field(k : Keeper) : Slot { return Slot::Full(k.kept); }
fn fieldBesideANewOne(k : Keeper) : Slot { return Slot::Pair(new Box(1), k.kept); }
fn fieldOnOneBranch(k : Keeper, c : bool) : Slot { return Slot::Full(c ? k.kept : new Box(1)); }
fn fieldByName(k : Keeper) : Slot { let s = Slot::Full(k.kept); return s; }
fn oneObjectTwice() : Slot { let b = new Box(1); return Slot::Pair(b, b); }
fn oneObjectUnderTwoNames() : Slot { let b = new Box(1); let c = b; return Slot::Pair(b, c); }
fn twoObjectsByName() : Slot { let b = new Box(1); let c = new Box(2); return Slot::Pair(b, c); }

fn main() : i32 { return 0; }
"#;

    /// The enum is as fresh as its payloads: storage made on the path, or none.
    #[test]
    fn test_returns_fresh_an_enum_over_what_the_body_made_is_fresh() {
        for name in ["empty", "made", "madeByName", "twoObjectsByName", "counted"] {
            assert_eq!(
                verdict_of(ENUMS, name),
                ReturnedStorage::FreshAlloc,
                "{name}"
            );
        }
    }

    /// A payload the caller transferred in is the caller's again, and no new
    /// pointer.
    #[test]
    fn test_returns_fresh_an_enum_over_a_given_object_is_solely_owned() {
        for name in ["given", "givenBesideANewOne", "givenBesideALiteral"] {
            assert_eq!(
                verdict_of(ENUMS, name),
                ReturnedStorage::SoleOwner,
                "{name}"
            );
        }
    }

    /// Releasing the enum would free an object its real owner frees too, or one
    /// object through two payloads.
    #[test]
    fn test_returns_fresh_an_enum_over_somebody_elses_object_is_unproven() {
        let names = [
            "lent",
            "field",
            "fieldBesideANewOne",
            "fieldOnOneBranch",
            "fieldByName",
            "oneObjectTwice",
            "oneObjectUnderTwoNames",
        ];
        for name in names {
            assert_eq!(verdict_of(ENUMS, name), ReturnedStorage::Unproven, "{name}");
        }
    }

    /// The accumulation shapes the next tests ask about.
    const LISTS: &str = r#"
class Cell {
    pub v : i64;
    pub next : Cell | null;
    Cell(v : i64, own next : Cell | null) {
        self.v = v;
        self.next = next;
    }
}

fn build(n : i64) : Cell | null {
    var head : Cell | null = null;
    for (i of 0..n) {
        head = new Cell(i, own head);
    }
    return head;
}

fn rest(c : Cell) : Cell | null {
    var cur : Cell | null = new Cell(0, null);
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
    var xs = new i64[n];
    for (i of 0..n) { xs[i] = i; }
    return SB { xs: xs, n: n };
}
fn twice(n : i64) : Two {
    var xs = new i64[n];
    xs[0] = n;
    return Two { a: xs, b: xs };
}
fn boundFirst(n : i64) : SB {
    var xs = new i64[n];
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

    /// The ways a returned struct literal can name an object of the body.
    const PACKS: &str = "class Node {
    pub v : i32;
    pub next : Node | null;
    Node(v : i32) { self.v = v; self.next = null; }
    pub fn me(self) : Node { return self; }
}
struct Pack { pub node : Node; pub v : i32; }
struct Maybe { pub node : Node | null; }
struct Pair { pub left : Node; pub right : Node; }
struct Outer { pub pack : Pack; pub other : Node; }
fn made(v : i32) : Node { return new Node(v); }
fn built(k : i32) : Pack { let node = new Node(k); return Pack { node: node, v: node.v }; }
fn called(k : i32) : Pair {
    let left = made(k); let right = made(k + 1); return Pair { left: left, right: right };
}
fn inBoth(k : i32) : Pair { let node = made(k); return Pair { left: node, right: node }; }
fn renamed(k : i32) : Pack { let node = made(k); let other = node; return Pack { node: other, v: k }; }
fn widened(k : i32) : Maybe { let node = made(k); return Maybe { node: node }; }
fn given(own node : Node) : Pack { return Pack { node: node, v: 1 }; }
fn nested(k : i32) : Outer {
    let node = made(k); let other = made(k);
    return Outer { pack: Pack { node: node, v: k }, other: other };
}
fn throughACall(k : i32) : Pair { let node = made(k); return Pair { left: node, right: node.me() }; }
fn underTwoNames(k : i32) : Pair {
    let node = made(k); let same = node.me(); return Pair { left: node, right: same };
}
fn acrossDepths(k : i32) : Outer {
    let node = made(k); return Outer { pack: Pack { node: node, v: k }, other: node };
}
fn main() : i32 { return 0; }
";

    /// The object leaves inside the value, whether the body made it or was given it with
    /// `own`, whatever name it has and however deep the literal holds it.
    #[test]
    fn test_returns_fresh_literal_carrying_an_object_the_body_owns_is_fresh() {
        for function in ["built", "called", "renamed", "widened", "given", "nested"] {
            let verdict = verdict_of(PACKS, function);
            assert!(verdict.caller_solely_owns(), "`{function}`: {verdict:?}");
        }
    }

    /// One object under two parts, whatever the names and the depth, would be
    /// released twice.
    #[test]
    fn test_returns_fresh_literal_carrying_an_object_named_elsewhere_is_not_fresh() {
        for function in ["inBoth", "throughACall", "underTwoNames", "acrossDepths"] {
            let verdict = verdict_of(PACKS, function);
            assert!(!verdict.caller_solely_owns(), "`{function}`: {verdict:?}");
        }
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

    Counter(n : i32) {
        self.n = n;
    }

    fn pull(self) : i32 {
        return self.n;
    }
}

fn make(seed : i32) : Source<i32> {
    var c : Counter = new Counter(seed);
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
            verdicts[make.id.index()],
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
                variant_index: VariantIndex::new(0),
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
                            variant_index: VariantIndex::new(0),
                            discriminant: 0,
                            bindings: vec![(FieldIndex::new(0), binder)],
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
                            variant_index: VariantIndex::new(1),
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
