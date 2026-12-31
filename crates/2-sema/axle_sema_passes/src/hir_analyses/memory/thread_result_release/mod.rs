//! Stamp the release a launch's value is owed when nobody consumes it, so the
//! worker and the runtime transcribe it instead of classifying the value
//! themselves (CONV-001). Two stamps, one proof:
//!
//! - a `Thread` entry's value — `DiscardedRelease::Slot`. `join()` hands nothing
//!   back, so the worker is the last place that holds it;
//! - a task's value — the `unclaimed` half of `SpawnResult::Handed`. A
//!   `.timeout` that gave up on the handle leaves the value to the runtime when
//!   the task settles.
//!
//! A thread's result may also be a shape no `SlotDropKind` names: a `T[]`, a
//! struct, a trait's object, a stdlib handle. The worker walks it with the release
//! a transferred argument of that shape gets — `DiscardedRelease::Walked`.
//!
//! Whether either may be released is a question of **ownership**, not of type:
//! an entry typed `: i32[]` or `: string` may hand back storage its caller
//! still owns (`fn same(a : i32[]) : i32[] { return a; }`), which that
//! owner releases too. So every stamp asks the proof a caller binding
//! `let x = entry(args)` is released under, through [`ResultProofs`]:
//! `returned_storage` for what a caller may own alone — made by the entry, or
//! given to it through `own` and handed back —, the owned-string producers for a
//! `string`, and the calling convention for a `Shared<T>` (one strong count to
//! the caller).
//!
//! # Which way it errs
//!
//! Anything not proven stamps no release. Each case is a leak, never a release
//! of storage another owner still holds:
//! - an alias return;
//! - an `own` `string` parameter handed back, whose sole ownership no stamp
//!   records;
//! - an entry reached through a trait slot or a function value;
//! - a task's struct, trait's object or stdlib handle nobody awaits, for which the
//!   runtime has no release.
//!
//! An entry that runs as a machine keeps no such proof on its signature: its own
//! `machine_result_drop`, stamped from the same facts, is read instead.
//!
//! # Why here
//!
//! The answer depends on the **final** result type — generic instantiation
//! settles it during lowering — and on `returned_storage`, which
//! `drop_insertion` stamps among the blocking checks; the analyses phase comes
//! after both and after every transform that could clone the node. Only the
//! release is decided here: whether a value is handed on or discarded is the
//! launch's runtime, seeded at construction by `HirSpawn::launch`, which E0729
//! reads before this pass runs. Mandatory: an absent stamp leaks every owned
//! thread result and every abandoned task value, at `-O0` too.

use std::mem;

use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{DiscardedRelease, HandedRelease, SpawnResult, ValueRelease};

use axle_hir::expr::{HirExpr, HirExprKind, HirSpawn};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::launch_result::{
    release_of, release_of_result, DeclaredShapes, ReleaseShapes, ResultFacts, ResultOwner,
    ResultProofs,
};

/// Stamp both releases on every launch in every function body.
///
/// Each body is detached while it is walked, so the facts read off the
/// program stay borrowable. The walk reads callee *signatures and stamps*,
/// never a body, so the detached slot is not observed.
pub(crate) fn run(program: &mut HirProgram) {
    let ownership = OwnershipFacts::build(program);
    let results = ResultFacts::from_stamps(program);
    let proofs = results.proofs(&ownership);
    let types = DeclaredShapes::of(program);
    let destructors = program.destructor_classes();
    for index in 0..program.functions.len() {
        let Some(function) = program.functions.get_mut(index) else {
            continue;
        };
        let mut body = mem::take(&mut function.body);
        LaunchResultStamper {
            program,
            proofs,
            shapes: types.shapes(&destructors, &program.stdlib_handle_classes),
        }
        .visit_block(&mut body);
        if let Some(function) = program.functions.get_mut(index) {
            function.body = body;
        }
    }
}

/// Walks the canonical HIR, so a launch nested in an operand, an arm or a
/// synthesised machine is reached without a hand-rolled descent.
struct LaunchResultStamper<'a> {
    program: &'a HirProgram,
    proofs: ResultProofs<'a>,
    shapes: ReleaseShapes<'a>,
}

impl HirVisitMut for LaunchResultStamper<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Spawn(spawn) = &mut expr.kind {
            spawn.set_result(self.settled_result(spawn));
        }
        walk_hir_expr_mut(self, expr);
    }
}

impl LaunchResultStamper<'_> {
    /// `spawn`'s fate with its release filled in. What the node carried is
    /// decided again, never kept.
    fn settled_result(&self, spawn: &HirSpawn) -> SpawnResult {
        match &spawn.result {
            SpawnResult::Handed { .. } => SpawnResult::Handed {
                unclaimed: self.transferred_release(spawn),
            },
            SpawnResult::Discarded(_) => SpawnResult::Discarded(self.discarded_release(spawn)),
        }
    }

    /// The release of a value no handle carries: the runtime's when it has one
    /// for the shape, else the walk the worker runs in place.
    fn discarded_release(&self, spawn: &HirSpawn) -> Option<DiscardedRelease> {
        if let Some(release) = self.transferred_release(spawn) {
            return Some(release.into());
        }
        match self.proofs.launched_result_owner(&spawn.call) {
            ResultOwner::Consumer => self.walk_of(&spawn.call.ty).map(DiscardedRelease::Walked),
            ResultOwner::Unproven => None,
        }
    }

    /// The walk of a value of type `ty`. A stdlib handle is asked first, because
    /// [`release_of`] refuses it: an **argument** of that type may still be named
    /// by the frame, where the worker is the last holder of a result.
    fn walk_of(&self, ty: &HirType) -> Option<HandedRelease> {
        let teardown = ty
            .sole_owned_class_id()
            .and_then(|class| self.program.stdlib_handle_teardowns.get(&class));
        match teardown {
            Some(&teardown) => Some(HandedRelease::Handle(teardown)),
            None => release_of(ty, self.shapes),
        }
    }

    /// The release `spawn`'s value is owed by whoever ends up holding it alone:
    /// the kind its type needs, kept only when the entry is proven to hand that
    /// value's ownership to its caller.
    ///
    /// A machine carries the answer itself: machine lowering settled it before the
    /// signature that proves it became a resume code.
    fn transferred_release(&self, spawn: &HirSpawn) -> Option<ValueRelease> {
        if let HirExprKind::CoroCreate(create) = &spawn.call.kind {
            let machine = self.program.try_function(create.resume)?;
            return machine.machine_result_drop.clone();
        }
        let callee = self
            .proofs
            .function_called_by(&spawn.call)
            .and_then(|function| self.program.try_function(function));
        release_of_result(
            &spawn.call.ty,
            self.proofs.launched_result_owner(&spawn.call),
            callee,
            &self.program.stdlib_handle_classes,
        )
    }
}

#[cfg(test)]
mod program_tests;

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};
    use axle_hir_core::ty::ArraySize;
    use axle_hir_core::verdict::{
        ArrayElementCleanup, LentArguments, ReturnedStorage, SlotDropKind, SpawnRuntime,
        UnconsumedArray,
    };

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirCoroCreate};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn owned(class: TypeId) -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(class)))
    }

    /// A program whose function 0 is the entry, returning `ty` under `entry`'s
    /// stamps, and whose function 1 launches it through `runtime`. The launch
    /// starts at the fate construction leaves it.
    fn launching(ty: HirType, entry: HirFunction, runtime: SpawnRuntime) -> HirProgram {
        let mut program = HirProgram::new();
        let entry_id = program.push_function(HirFunction {
            return_type: ty.clone(),
            ..entry
        });
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(entry_id),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let launch = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::Unit,
            HirExprKind::Spawn(HirSpawn::launch(Box::new(call), runtime)),
        );
        program.push_function(HirFunction {
            id: FunctionId::new(1),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(launch), sp())],
                sp(),
            ),
            ..Default::default()
        });
        program
    }

    fn launch(program: &HirProgram) -> &HirSpawn {
        let HirStmtKind::Expression(expr) = &program.functions[1].body.stmts[0].kind else {
            panic!("the launcher's body is the one launch statement");
        };
        let HirExprKind::Spawn(spawn) = &expr.kind else {
            panic!("the statement is the launch");
        };
        spawn
    }

    /// A thread's value released through the primitive `kind` names.
    fn discarded(kind: SlotDropKind) -> SpawnResult {
        SpawnResult::Discarded(Some(DiscardedRelease::Slot(kind)))
    }

    /// The program's one launch, to stamp by hand.
    fn launch_mut(program: &mut HirProgram) -> &mut HirSpawn {
        let HirStmtKind::Expression(expr) = &mut program.functions[1].body.stmts[0].kind else {
            panic!("the launcher's body is the one launch statement");
        };
        let HirExprKind::Spawn(spawn) = &mut expr.kind else {
            panic!("the statement is the launch");
        };
        spawn
    }

    fn fresh_factory() -> HirFunction {
        HirFunction {
            returned_storage: ReturnedStorage::FreshAlloc.proven_by_return_paths(),
            ..Default::default()
        }
    }

    /// An entry proven to return a fresh object hands it to the worker, which
    /// owes it the destructor and the free — stamped on the node construction
    /// left at "nothing released".
    #[test]
    fn test_thread_result_release_fresh_object_is_released() {
        let class = TypeId::new(3);
        let mut program = launching(owned(class), fresh_factory(), SpawnRuntime::OsThread);
        run(&mut program);
        assert_eq!(
            launch(&program).result,
            discarded(SlotDropKind::Owned(Some(class)))
        );
    }

    /// An entry that may hand back an object its caller still owns — the alias
    /// `return p;` — earns no release: the launching frame frees it.
    #[test]
    fn test_thread_result_release_unproven_object_is_left_to_its_owner() {
        let mut program = launching(
            owned(TypeId::new(3)),
            HirFunction::default(),
            SpawnRuntime::OsThreadCreated,
        );
        run(&mut program);
        assert_eq!(launch(&program).result, SpawnResult::Discarded(None));
    }

    /// A `string` follows `returns_owned_string`, in both directions.
    #[test]
    fn test_thread_result_release_string_follows_its_ownership_fact() {
        let mut borrowed = launching(
            HirType::String,
            HirFunction::default(),
            SpawnRuntime::OsThread,
        );
        run(&mut borrowed);
        assert_eq!(launch(&borrowed).result, SpawnResult::Discarded(None));

        let owning = HirFunction {
            returns_owned_string: true,
            ..Default::default()
        };
        let mut minted = launching(HirType::String, owning, SpawnRuntime::OsThread);
        run(&mut minted);
        assert_eq!(launch(&minted).result, discarded(SlotDropKind::String));
    }

    /// A task's value is handed to its `await`, never released by the worker:
    /// the release it is owed goes to the runtime, for the case nobody claims
    /// it.
    #[test]
    fn test_thread_result_release_task_value_is_released_only_unclaimed() {
        let class = TypeId::new(3);
        let mut program = launching(owned(class), fresh_factory(), SpawnRuntime::Task);
        run(&mut program);
        assert_eq!(
            launch(&program).result,
            SpawnResult::Handed {
                unclaimed: Some(ValueRelease::Slot(SlotDropKind::Owned(Some(class))))
            }
        );
    }

    /// A task whose entry may return an alias — `fn child(h : Holder) : Node
    /// { return h.n; }` — leaves an unclaimed value alone: the runtime
    /// releasing it would be the second release of the holder's object.
    #[test]
    fn test_thread_result_release_task_alias_value_is_never_released() {
        let mut program = launching(
            owned(TypeId::new(3)),
            HirFunction::default(),
            SpawnRuntime::Task,
        );
        run(&mut program);
        assert_eq!(
            launch(&program).result,
            SpawnResult::Handed { unclaimed: None }
        );
    }

    /// A machine nobody waits for any more answers with the release its own
    /// lowering stamped.
    #[test]
    fn test_thread_result_release_machine_value_follows_its_own_stamp() {
        let released = |stamp: Option<ValueRelease>| {
            let future = HirType::Future(Box::new(owned(TypeId::new(3))));
            let machine = HirFunction {
                machine_result_drop: stamp,
                ..Default::default()
            };
            let mut program = launching(future, machine, SpawnRuntime::Coroutine);
            launch_mut(&mut program).call.kind = HirExprKind::CoroCreate(HirCoroCreate {
                resume: FunctionId::new(0),
                frame_type: TypeId::new(4),
                args: Vec::new(),
                lent_arguments: LentArguments::default(),
            });
            run(&mut program);
            launch(&program).result.unclaimed().cloned()
        };
        let object = ValueRelease::Slot(SlotDropKind::Owned(Some(TypeId::new(3))));
        assert_eq!(released(Some(object.clone())), Some(object));
        assert_eq!(released(None), None);
    }

    /// A machine entry types as `Future<T>`: the call says nothing about who
    /// owns the `T` its machine resolves to, so nothing is released.
    #[test]
    fn test_thread_result_release_coroutine_entry_is_not_released() {
        let future = HirType::Future(Box::new(owned(TypeId::new(3))));
        let mut program = launching(future, fresh_factory(), SpawnRuntime::OsThread);
        run(&mut program);
        assert_eq!(launch(&program).result, SpawnResult::Discarded(None));
    }

    /// A callee stamped as handing over an array and the objects in it, returning
    /// `T[]`.
    fn array_factory() -> (HirType, HirFunction) {
        let class = TypeId::new(3);
        let array = HirType::Array {
            elem: Box::new(owned(class)),
            size: ArraySize::Dynamic,
        };
        let entry = HirFunction {
            returned_array_cleanup: Some(ArrayElementCleanup::DtorThenFree(class)),
            ..Default::default()
        };
        (array, entry)
    }

    #[test]
    fn test_thread_result_release_unclaimed_array_follows_the_callee_stamp() {
        let (array, entry) = array_factory();
        let release = entry.returned_array_cleanup.clone();
        let mut proven = launching(array.clone(), entry, SpawnRuntime::Task);
        run(&mut proven);
        assert_eq!(
            launch(&proven).result.unclaimed().cloned(),
            release.map(
                |element_cleanup| ValueRelease::Array(Box::new(UnconsumedArray {
                    array: array.clone(),
                    element_cleanup,
                }))
            )
        );

        let mut alias = launching(array, HirFunction::default(), SpawnRuntime::Task);
        run(&mut alias);
        assert_eq!(launch(&alias).result.unclaimed(), None);
    }

    /// A thread's array is walked as its callee's stamp says, and left alone when
    /// the callee proved nothing.
    #[test]
    fn test_thread_result_release_discarded_array_walks_the_slots_the_callee_proved() {
        let (array, entry) = array_factory();
        let walk = DiscardedRelease::Walked(HandedRelease::Array(
            ArrayElementCleanup::DtorThenFree(TypeId::new(3)),
        ));
        for (entry, settled) in [(entry, Some(walk)), (HirFunction::default(), None)] {
            let mut program = launching(array.clone(), entry, SpawnRuntime::OsThread);
            run(&mut program);
            assert_eq!(
                launch(&program).result,
                SpawnResult::Discarded(settled.clone())
            );
        }
    }

    /// A release left on the node by an earlier compilation is decided again,
    /// never trusted: here the entry proves nothing any more.
    #[test]
    fn test_thread_result_release_a_stale_release_does_not_survive() {
        let stale = SlotDropKind::Owned(Some(TypeId::new(3)));
        let stale_walk = DiscardedRelease::Walked(HandedRelease::Array(ArrayElementCleanup::None));
        for (runtime, carried, settled) in [
            (
                SpawnRuntime::OsThread,
                discarded(stale),
                SpawnResult::Discarded(None),
            ),
            (
                SpawnRuntime::OsThread,
                SpawnResult::Discarded(Some(stale_walk)),
                SpawnResult::Discarded(None),
            ),
            (
                SpawnRuntime::Task,
                SpawnResult::Handed {
                    unclaimed: Some(ValueRelease::Slot(stale)),
                },
                SpawnResult::Handed { unclaimed: None },
            ),
        ] {
            let mut program = launching(owned(TypeId::new(3)), HirFunction::default(), runtime);
            launch_mut(&mut program).set_result(carried);
            run(&mut program);
            assert_eq!(launch(&program).result, settled, "{runtime:?}");
        }
    }
}
