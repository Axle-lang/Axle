//! The in-place release of a launched call's value that no consumer narrows.
//!
//! A `Thread`'s `join()` yields `void`, so an owned value widened into its
//! handle slot would never be freed. Sema stamps the release the value is owed
//! (`SpawnResult::Discarded`); this module transcribes it in the thunk, right
//! after the target returns. A `String`, a `Shared` reference or an owned
//! `Object` is released with the primitives an owned teardown uses. The
//! shapes those cannot name — an `Array` (`T[]`), a `Struct` with a destructor,
//! a stdlib `Handle` — are released by the code a transferred value of that
//! shape gets ([`super::handover::release_one`]); a handle's is a call to the
//! class's native `__release`, since its value is an `i64` registry index, not
//! storage.
//!
//! Entry: the builder sits in the thunk after the target, holding its raw
//! value. Exit: the value has been released once, or left alone when the
//! stamp names no release; the builder sits in the continuation.
//!
//! Calls are emitted directly, not through `RuntimeCall`: the arena cursor it
//! syncs belongs to the launching frame, not to the thunk. The exception poll
//! is shared with the post-call check and does go through the door, which syncs
//! nothing around it because its row writes nothing.

use axle_common::abi::symbol;
use axle_common::IntBits;
use axle_hir::{ArgHandover, AsyncDropKind, TypeId};

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::compare::IntCmp;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Int, Pointer};
use axle_codegen_kernel::regions::{
    CondGuard, CondGuardLabels, GuardedEdge, NullGuard, NullGuardLabels,
};

use super::handover::{self, HandedArg};
use super::thunk::ThunkValue;
use super::thunk_cache::WalkedRelease;
use crate::error::{msg, CodegenError};
use crate::hir_codegen::alloc::array_free::{emit_dtor_then_free, FreeDoor};
use crate::hir_codegen::alloc::dtor;
use crate::hir_codegen::exceptions::post_call_check;
use crate::hir_codegen::runtime::returned;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Release `value` through `release`, or through `walked` for a shape no kind
/// names, or emit nothing when neither is stamped or the target was `void`.
/// Sema stamps at most one; the kind wins if both ever arrive.
pub(super) fn release_discarded<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: ThunkValue<'ctx>,
    release: Option<AsyncDropKind>,
    walked: Option<&WalkedRelease>,
) -> Result<(), CodegenError> {
    match (release, walked) {
        (Some(release), _) => release_by_kind(cg, value, release),
        (None, Some(walked)) => release_walked(cg, value, walked),
        (None, None) => Ok(()),
    }
}

/// An `Array` buffer, a `Struct` with a destructor, or a `Handle`, released by
/// the same code a transferred argument of that shape gets.
///
/// Not selected to null on the raised path: a struct is a by-value aggregate
/// with no pointer to replace, and a raising target returned an undefined
/// one. The whole release sits behind the exception flag instead, which covers
/// the buffer too.
fn release_walked<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: ThunkValue<'ctx>,
    walked: &WalkedRelease,
) -> Result<(), CodegenError> {
    let ThunkValue::Native(Some(value)) = value else {
        return Ok(());
    };
    let repr = cg.mcg.type_mapper.map(&walked.ty)?;
    let raised = post_call_check::poll_raised(cg)?;
    let guard = CondGuard::open(
        &cg.ir(),
        raised,
        GuardedEdge::WhenFalse,
        CondGuardLabels {
            work: labels::LL_THUNK_RESULT_RELEASE_BB,
            join: labels::LL_THUNK_RESULT_RELEASE_END_BB,
        },
    )?;
    let kept = ArgHandover::Lent;
    let result = HandedArg {
        handover: &kept,
        value,
        ty: &walked.ty,
        repr,
    };
    handover::release_one(cg, labels::LL_THUNK_RESULT_SLOT, &result, &walked.release)?;
    guard.close(&cg.ir())?;
    Ok(())
}

/// Release `value` through `release`, or emit nothing when the target was
/// `void`.
///
/// A target that raised returned an undefined value, so the pointer is
/// replaced by null on that path, and every release below skips a null.
fn release_by_kind<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: ThunkValue<'ctx>,
    release: AsyncDropKind,
) -> Result<(), CodegenError> {
    let Some(ptr) = released_pointer(cg, value)? else {
        return Ok(());
    };
    let raised = post_call_check::poll_raised(cg)?;
    let null = cg.pointer_type().const_null();
    let ptr = cg
        .ir()
        .select(raised, null, ptr, labels::LL_THUNK_RESULT_OR_NULL)?;
    match release {
        AsyncDropKind::String => free_string(cg, ptr),
        AsyncDropKind::Owned(class) => drop_owned(cg, class, ptr),
        AsyncDropKind::Shared(class) => drop_shared(cg, class, ptr),
    }
}

/// The address a release frees: a native value is the pointer itself, and a
/// driven coroutine's widened result is that pointer carried as an integer —
/// every kind with a release is pointer-shaped, which the slot encodes as a
/// `ptrtoint`.
fn released_pointer<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: ThunkValue<'ctx>,
) -> Result<Option<Pointer<'ctx>>, CodegenError> {
    match value {
        ThunkValue::Native(None) => Ok(None),
        ThunkValue::Native(Some(value)) => Ok(Some(downcast::expect_ptr(
            value,
            msg::A_VALUE_WITH_A_RELEASE_IS_POINTER_SHAPED,
        )?)),
        ThunkValue::Widened(slot) => {
            let ptr_ty = cg.pointer_type();
            Ok(Some(cg.ir().int_to_ptr(
                slot,
                ptr_ty,
                labels::LL_THUNK_RESULT_ADDR,
            )?))
        }
    }
}

/// An owned `string`: `axle_string_free`, which skips a null and a literal.
/// Shared with the release of a handed launch argument ([`super::handover`]).
pub(super) fn free_string<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let free_fn = cg.declare_runtime(symbol::STRING_FREE)?;
    cg.ir().call(
        free_fn,
        &CallArgs::new().and(ptr),
        labels::LL_FFI_STR_FREE_CALL,
    )?;
    Ok(())
}

/// A single owned object: the dtor-then-free every owned teardown takes,
/// through its detached door — under a null guard, since neither the
/// destructor nor `free` tolerates one. Shared with the release of a handed
/// launch argument ([`super::handover`]).
pub(super) fn drop_owned<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class: Option<TypeId>,
    ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let guard = NullGuard::open(
        &cg.ir(),
        ptr,
        NullGuardLabels {
            compare: labels::LL_DROP_OWNED_IS_NULL,
            work: labels::LL_DROP_OWNED_DO_BB,
            join: labels::LL_DROP_OWNED_END_BB,
        },
    )?;
    emit_dtor_then_free(cg, class, ptr, FreeDoor::Detached)?;
    guard.close(&cg.ir())?;
    Ok(())
}

/// A `Shared<T>` strong reference: the runtime decrement, which skips a null,
/// orders the last drop and answers non-zero only for it; on that edge the
/// class destructor, then the shared block's release.
fn drop_shared<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class: Option<TypeId>,
    ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let dec_fn = cg.declare_runtime(symbol::REFCOUNT_DECREMENT)?;
    let site = cg
        .ir()
        .call(dec_fn, &CallArgs::new().and(ptr), labels::LL_REFCOUNT_DEC)?;
    let dropped_last = returned::of_call::<Int>(site, symbol::REFCOUNT_DECREMENT)?;
    let not_last = cg.types().int(IntBits::B32).const_zero();
    let is_last = cg.ir().int_compare(
        IntCmp::Ne,
        dropped_last,
        not_last,
        labels::LL_REFCOUNT_IS_ZERO,
    )?;
    let guard = CondGuard::open(
        &cg.ir(),
        is_last,
        GuardedEdge::WhenTrue,
        CondGuardLabels {
            work: labels::LL_REFCOUNT_DROP_BB,
            join: labels::LL_REFCOUNT_END_BB,
        },
    )?;
    if let Some(class) = class {
        dtor::emit_if_any(cg, class, ptr)?;
    }
    let free_fn = cg.declare_runtime(symbol::SHARED_FREE)?;
    cg.ir().call(
        free_fn,
        &CallArgs::new().and(ptr),
        labels::LL_REFCOUNT_FREE_CALL,
    )?;
    guard.close(&cg.ir())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_common::abi::symbol;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArrayElementCleanup, ArraySize, AsyncDropKind, HandedRelease, HirCallExpr, HirCallTarget,
        HirExpr, HirExprKind, HirNodeId, HirParameter, HirProgram, HirSpawn, HirStmt, HirStmtKind,
        HirType, HirTypeDef, ParamId, SpawnResult, SpawnRuntime, TypeId,
    };

    use axle_codegen_kernel::ir::Context;

    use crate::error::CodegenError;
    use crate::hir_codegen::compile_hir_to_module;
    use crate::hir_codegen::test_support::fn_from_stmts;
    use crate::labels;

    fn sp() -> Span {
        Span::dummy()
    }

    fn class_def(name: &str) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        }
    }

    /// A program declaring `Cell` with a registered destructor, and its id. A
    /// dummy type is pushed first so the class never sits on the unresolved
    /// sentinel id.
    fn program_with_cell() -> (HirProgram, TypeId) {
        let mut hir = HirProgram::new();
        hir.push_type(class_def("Dummy"));
        let cell = hir.push_type(class_def("Cell"));
        let mut dtor = fn_from_stmts(
            "Cell::__dtor",
            HirType::Unit,
            vec![HirStmt::new(HirStmtKind::Return(None), sp())],
        );
        dtor.params = vec![one_param(HirType::Ptr(None))];
        hir.push_function(dtor);
        (hir, cell)
    }

    fn one_param(ty: HirType) -> HirParameter {
        HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty,
            ..Default::default()
        }
    }

    fn read_param(ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Param(ParamId::new(0)),
        )
    }

    /// Add `worker(p : ty) : ty { return p; }` and `launcher(p : ty)`, whose body
    /// launches `worker(p)` through `runtime` with `result` stamped, then
    /// compile the program.
    fn compile_launch(
        hir: HirProgram,
        ty: HirType,
        runtime: SpawnRuntime,
        result: SpawnResult,
    ) -> Result<String, Vec<CodegenError>> {
        compile_launch_walking(hir, ty, runtime, result, None)
    }

    /// [`compile_launch`] with the node's `result_release` stamped as `walked`.
    fn compile_launch_walking(
        mut hir: HirProgram,
        ty: HirType,
        runtime: SpawnRuntime,
        result: SpawnResult,
        walked: Option<HandedRelease>,
    ) -> Result<String, Vec<CodegenError>> {
        let mut worker = fn_from_stmts(
            "worker",
            ty.clone(),
            vec![HirStmt::new(
                HirStmtKind::Return(Some(read_param(ty.clone()))),
                sp(),
            )],
        );
        worker.params = vec![one_param(ty.clone())];
        let worker = hir.push_function(worker);
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty.clone(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(worker),
                args: vec![read_param(ty.clone())],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let mut spawn = HirSpawn::launch(Box::new(call), runtime);
        spawn.set_result(result);
        spawn.set_result_release(walked);
        let launch = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::Spawn(spawn),
        );
        let mut launcher = fn_from_stmts(
            "launcher",
            HirType::Unit,
            vec![
                HirStmt::new(HirStmtKind::Expression(launch), sp()),
                HirStmt::new(HirStmtKind::Return(None), sp()),
            ],
        );
        launcher.params = vec![one_param(ty)];
        hir.push_function(launcher);

        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "discard")?;
        module
            .verify()
            .expect("the launch and its thunk must verify");
        Ok(thunk_body(&module.ir_text()))
    }

    /// The text of the one spawn thunk's definition.
    fn thunk_body(ir: &str) -> String {
        let name = format!("@{}(", symbol::spawn_thunk_name(1));
        let start = ir
            .match_indices(&name)
            .map(|(at, _)| at)
            .find(|&at| {
                ir[..at]
                    .rsplit('\n')
                    .next()
                    .is_some_and(|line| line.starts_with("define"))
            })
            .unwrap_or_else(|| panic!("the launch must define its thunk — IR:\n{ir}"));
        let end = ir[start..]
            .find("\n}\n")
            .map_or(ir.len(), |len| start + len);
        ir[start..end].to_string()
    }

    fn owned(cell: TypeId) -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(cell)))
    }

    /// A thread's owned result is destructed and freed by the worker, and the
    /// slot it would have widened into carries zero: nothing narrows it.
    #[test]
    fn test_discarded_owned_result_is_destructed_and_freed_in_the_thunk() {
        let (hir, cell) = program_with_cell();
        let release = SpawnResult::Discarded(Some(AsyncDropKind::Owned(Some(cell))));
        let body = compile_launch(hir, owned(cell), SpawnRuntime::OsThread, release)
            .expect("a discarded owned result must compile");
        assert!(
            body.contains("call void @\"Cell::__dtor\"(ptr"),
            "the discarded object's destructor must run in the worker:\n{body}"
        );
        assert!(
            body.contains(&format!("call void @{}(ptr", symbol::FREE)),
            "the discarded object must be freed in the worker:\n{body}"
        );
        assert!(
            body.contains("ret i64 0"),
            "a discarded result must not be widened into the slot:\n{body}"
        );
    }

    /// The null guard, the destructor and the free all read the address
    /// selected to null when the target raised, never the call's value.
    #[test]
    fn test_discarded_release_reads_null_when_the_target_raised() {
        let (hir, cell) = program_with_cell();
        let release = SpawnResult::Discarded(Some(AsyncDropKind::Owned(Some(cell))));
        let body = compile_launch(hir, owned(cell), SpawnRuntime::OsThread, release)
            .expect("a discarded owned result must compile");
        assert!(
            body.contains(&format!("@{}(", symbol::HAS_EXCEPTION)),
            "the release must poll for a raised target:\n{body}"
        );
        let select = line_with(&body, |l| {
            l.contains(" = select i1 ") && l.contains("ptr null")
        })
        .unwrap_or_else(|| panic!("a raised target must select a null address:\n{body}"));
        let (selected, _) = select
            .trim_start()
            .split_once(" = ")
            .expect("a select names its value");
        let null_compare = format!("ptr {selected}, null");
        let guard = line_with(&body, |l| l.contains("icmp") && l.contains(&null_compare));
        assert!(
            guard.is_some(),
            "the null guard must test the selected address `{selected}`:\n{body}"
        );
        let operand = format!(" {selected})");
        for callee in [
            "@\"Cell::__dtor\"(".to_string(),
            format!("@{}(", symbol::FREE),
        ] {
            let call = line_with(&body, |l| l.contains(&callee))
                .unwrap_or_else(|| panic!("the release must reach `{callee}`:\n{body}"));
            assert!(
                call.contains(&operand),
                "`{callee}` must read the selected address `{selected}`:\n{body}"
            );
        }
    }

    /// The first line of `body` that `wanted` accepts.
    fn line_with(body: &str, wanted: impl Fn(&str) -> bool) -> Option<&str> {
        body.lines().find(|line| wanted(line))
    }

    /// The same value handed on is widened for its consumer and released by
    /// nobody here — the fate is the stamp's, not the runtime's or the type's.
    #[test]
    fn test_handed_owned_result_is_widened_not_released() {
        let (hir, cell) = program_with_cell();
        let body = compile_launch(hir, owned(cell), SpawnRuntime::Task, SpawnResult::Handed)
            .expect("a handed owned result must compile");
        assert!(
            !body.contains("ret i64 0"),
            "a handed-on object crosses the slot as its address, not as zero:\n{body}"
        );
        assert!(
            !body.contains("Cell::__dtor"),
            "the consumer owns a handed-on object; the worker must not destruct it:\n{body}"
        );
    }

    /// A discarded value with no release is left alone.
    #[test]
    fn test_discarded_result_without_a_release_is_left_alone() {
        let (hir, cell) = program_with_cell();
        let body = compile_launch(
            hir,
            owned(cell),
            SpawnRuntime::OsThreadCreated,
            SpawnResult::Discarded(None),
        )
        .expect("a discarded result with no release must compile");
        assert!(
            !body.contains("Cell::__dtor") && !body.contains(&format!("@{}(ptr", symbol::FREE)),
            "no release is stamped, so none may be emitted:\n{body}"
        );
        assert!(body.contains("ret i64 0"), "the slot carries zero:\n{body}");
    }

    /// A discarded `Shared<T>` drops its strong reference, and only the last
    /// drop runs the destructor and frees the block.
    #[test]
    fn test_discarded_shared_result_drops_its_strong_reference() {
        let (hir, cell) = program_with_cell();
        let shared = HirType::HeapShared(Box::new(HirType::User(cell)));
        let release = SpawnResult::Discarded(Some(AsyncDropKind::Shared(Some(cell))));
        let body = compile_launch(hir, shared, SpawnRuntime::OsThread, release)
            .expect("a discarded shared result must compile");
        for callee in [symbol::REFCOUNT_DECREMENT, symbol::SHARED_FREE] {
            assert!(
                body.contains(&format!("@{callee}(ptr")),
                "a discarded strong reference must reach `{callee}`:\n{body}"
            );
        }
        assert!(
            body.contains("Cell::__dtor"),
            "the last drop destructs:\n{body}"
        );
    }

    /// A discarded `string` is freed through the runtime's string release.
    #[test]
    fn test_discarded_string_result_is_freed() {
        let (hir, _) = program_with_cell();
        let release = SpawnResult::Discarded(Some(AsyncDropKind::String));
        let body = compile_launch(hir, HirType::String, SpawnRuntime::OsThread, release)
            .expect("a discarded string result must compile");
        assert!(
            body.contains(&format!("@{}(ptr", symbol::STRING_FREE)),
            "a discarded string must be freed in the worker:\n{body}"
        );
    }

    /// A `T[]` result no runtime kind names is walked and freed by the worker,
    /// behind the exception flag: the buffer of a target that raised is
    /// undefined, so the release is skipped rather than handed a null.
    #[test]
    fn test_discarded_array_result_is_freed_behind_the_exception_flag() {
        let (hir, _) = program_with_cell();
        let array = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        };
        let walked = HandedRelease::Array(ArrayElementCleanup::None);
        let body = compile_launch_walking(
            hir,
            array,
            SpawnRuntime::OsThread,
            SpawnResult::Discarded(None),
            Some(walked),
        )
        .expect("a walked array result must compile");
        let poll = body
            .find(&format!("@{}(", symbol::HAS_EXCEPTION))
            .unwrap_or_else(|| panic!("the release must poll for a raised target:\n{body}"));
        let release = body
            .find(labels::LL_THUNK_RESULT_RELEASE_BB)
            .unwrap_or_else(|| panic!("the buffer must be released in the worker:\n{body}"));
        assert!(
            poll < release,
            "the release must sit behind the exception poll:\n{body}"
        );
        assert!(body.contains("ret i64 0"), "the slot carries zero:\n{body}");
    }

    /// The control: a discarded array with no stamped walk is left alone, which
    /// is what the stamp's absence means.
    #[test]
    fn test_discarded_array_result_without_a_walk_is_left_alone() {
        let (hir, _) = program_with_cell();
        let array = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        };
        let body = compile_launch(
            hir,
            array,
            SpawnRuntime::OsThread,
            SpawnResult::Discarded(None),
        )
        .expect("an unstamped array result must compile");
        assert!(
            !body.contains(labels::LL_THUNK_RESULT_RELEASE_BB),
            "no walk is stamped, so none may be emitted:\n{body}"
        );
    }

    /// A release stamped on a value that is no pointer is a drift between sema
    /// and codegen, reported as a typed error rather than a crash or a free of a
    /// number.
    #[test]
    fn test_release_stamped_on_a_scalar_is_a_typed_error() {
        let (hir, _) = program_with_cell();
        let release = SpawnResult::Discarded(Some(AsyncDropKind::String));
        let errs = compile_launch(hir, HirType::I32, SpawnRuntime::OsThread, release)
            .expect_err("a release on an i32 result must be refused");
        assert!(!errs.is_empty(), "the refusal must carry an error");
    }
}
