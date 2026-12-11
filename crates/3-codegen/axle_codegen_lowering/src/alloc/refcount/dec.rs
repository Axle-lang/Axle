//! `RefcountDec` — the release, the last-drop test, and the drop diamond.
//!
//! Entry: a `shared<T>` user pointer, or the `HirExpr` that names one. Exit:
//! the builder sits in the diamond's continuation, and on the one path where
//! the count reached zero the destructor and the storage release have already
//! run.
//!
//! Three entry points, in widening order — the test alone
//! ([`emit_dec_is_last`], which `unshare` needs without the drop),
//! the test plus the drop ([`emit_refcount_dec_with_drop`]), and the `HirExpr`
//! form the dispatcher routes ([`refcount_dec`]). The shape and the orderings
//! are documented once, in the parent module.

use axle_common::abi::{fn_name, REFCOUNT_DEC_UNDERFLOW_MSG};
use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::{LastDrop, PointerNullability, RefcountAtomicity};

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::atomics::{Ordering, SyncScope};
use axle_codegen_llvm_kernel::compare::{IntCmp, OrderRel};
use axle_codegen_llvm_kernel::ir::{Cond, Int, Pointer, Value};
use axle_codegen_llvm_kernel::regions::{
    CondGuard, CondGuardLabels, GuardedEdge, NullGuard, NullGuardLabels,
};

use super::count::{StrongCount, REFCOUNT_LAST_DROP};
use crate::abi_resolver::runtime_symbol;
use crate::alloc::dtor;
use crate::ctx::llvm_helpers::ExpectPointer;
use crate::error::CodegenError;
use crate::labels;
use crate::optimization::branch_weights::{self, BranchProfile};
use crate::runtime_call::{emit_runtime_guard, GuardLabels, RuntimeCall};
use crate::{read, ProgramCodegen};

/// `RefcountDec { class_id, inner, atomicity, nullability, last_drop }` — emit
/// the conditional drop pattern documented in the parent module. Every field is
/// read directly from the HIR variant (stamped by sema), never re-derived from
/// `inner.ty`.
///
/// **`inner` must be a pure place**, for the reason spelled out on
/// [`super::refcount_inc`]: it is lowered here, and a side-effecting operand
/// would be evaluated a second time relative to the statement sema spliced this
/// node into.
pub(crate) fn refcount_dec<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class_id: Option<TypeId>,
    atomicity: RefcountAtomicity,
    nullability: PointerNullability,
    last_drop: LastDrop,
    inner: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    read::place::refuse_borrowed_release(cg, inner)?;
    let val = cg.lower_expr(inner)?;
    let ptr = val.expect_pointer("refcount_dec")?;
    // A co-owner released later in the same batch keeps the count above one
    // here, so the last-drop test would be a constant `false` and its arm a
    // release the program cannot reach. Emitting the decrement alone is what
    // makes the release chain terminal: the one remaining free is then the
    // batch's last release, and nothing follows it that touches the block.
    if last_drop == LastDrop::RuledOut {
        emit_dec_only(cg, ptr, atomicity, nullability)?;
        return Ok(val);
    }
    emit_refcount_dec_with_drop(cg, ptr, class_id, atomicity, nullability)?;
    Ok(val)
}

/// The decrement alone: the count drops by one and nothing tests it.
///
/// The null guard and the underflow abort stay — a decrement past zero is a
/// balance bug at any site, not only at the one that can free — so what the
/// elision removes is the last-drop test and its diamond.
fn emit_dec_only<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
    atomicity: RefcountAtomicity,
    nullability: PointerNullability,
) -> Result<(), CodegenError> {
    let guard = open_dec_null_guard(cg, ptr, nullability)?;
    emit_dec_and_guard_underflow(cg, ptr, atomicity)?;
    if let Some(guard) = guard {
        guard.close(&cg.ir())?;
    }
    Ok(())
}

/// The `if ptr != null` region every decrement runs inside — `None` when the
/// operand is proven non-null.
fn open_dec_null_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
    nullability: PointerNullability,
) -> Result<Option<NullGuard<'ctx>>, CodegenError> {
    match nullability {
        PointerNullability::MaybeNull => Ok(Some(NullGuard::open(
            &cg.ir(),
            ptr,
            NullGuardLabels {
                compare: labels::LL_REFCOUNT_DEC_NULL_CMP,
                work: labels::LL_REFCOUNT_DEC_DO_BB,
                join: labels::LL_REFCOUNT_DEC_CONT_BB,
            },
        )?)),
        PointerNullability::NonNull => Ok(None),
    }
}

/// Decrement the strong count, returning the `i1` "this was the last strong
/// reference" predicate (`prev == 1`), with the same `prev == 0`
/// underflow-abort. `MaybeNull` null-guards so a null `Nullable<Shared<T>>`
/// yields `false` (the runtime returns `0` on null); `NonNull` (an operand
/// typed `HeapShared(T)`, never `Nullable`) skips the null branch — and its
/// merging φ — entirely.
///
/// Used where the answer is a value — the `unshare` recovery. The
/// drop diamond ([`emit_refcount_dec_with_drop`]) branches on the observed count
/// itself, so its hot path pays one compare instead of materialising this
/// predicate.
///
/// The null guard is the region the increment opens, closed with `seal`
/// because it answers a question. The underflow guard splits the do-path and
/// leaves the builder in its own continuation, so a hand-written φ keyed on
/// the block the region *started* in would name an incoming that is not a
/// predecessor — which is why the region reads the exit block itself.
pub(crate) fn emit_dec_is_last<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
    atomicity: RefcountAtomicity,
    nullability: PointerNullability,
) -> Result<Cond<'ctx>, CodegenError> {
    let guard = open_dec_null_guard(cg, ptr, nullability)?;

    let is_last_do = emit_dec_and_test(cg, ptr, atomicity)?;

    match guard {
        // A skipped null decrement dropped nothing, so the null edge answers
        // `false`.
        Some(guard) => Ok(guard.seal_cond(
            &cg.ir(),
            is_last_do,
            cg.const_bool(false),
            labels::LL_REFCOUNT_IS_LAST_PHI,
        )?),
        // Proven non-null: there is no null edge to join — the do-path
        // comparison is the whole answer.
        None => Ok(is_last_do),
    }
}

/// Decrement the strong count and answer whether this decrement owned the last
/// strong reference.
///
/// Split from [`emit_dec_is_last`] because the null-guarded and the proven
/// non-null paths run exactly this and differ only in what surrounds it — and
/// a second copy is how the underflow guard comes to exist on one path and not
/// the other.
fn emit_dec_and_test<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
    atomicity: RefcountAtomicity,
) -> Result<Cond<'ctx>, CodegenError> {
    let count = StrongCount::of(cg, ptr)?;
    let prev = emit_dec_and_guard_underflow(cg, ptr, atomicity)?;
    let sentinel = cg
        .ir()
        .const_exact(count.repr, i128::from(REFCOUNT_LAST_DROP))?;
    Ok(cg
        .ir()
        .int_compare(IntCmp::Eq, prev, sentinel, labels::LL_REFCOUNT_IS_ZERO)?)
}

/// The decrement and its underflow abort, answering the value the decrement
/// observed. The half [`emit_dec_and_test`] and the test-less
/// [`emit_dec_only`] share, so the abort exists on both paths or on neither.
fn emit_dec_and_guard_underflow<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
    atomicity: RefcountAtomicity,
) -> Result<Int<'ctx>, CodegenError> {
    let prev = StrongCount::of(cg, ptr)?.decrement(cg, atomicity)?;
    emit_underflow_abort(cg, prev)?;
    Ok(prev)
}

/// Abort when the decrement observed zero: past zero the count wraps to
/// `u32::MAX` and revives freed data.
fn emit_underflow_abort<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    prev: Int<'ctx>,
) -> Result<(), CodegenError> {
    let zero = prev.repr().const_zero();
    let underflowed =
        cg.ir()
            .int_compare(IntCmp::Eq, prev, zero, labels::LL_REFCOUNT_DEC_UF_CMP)?;
    emit_runtime_guard(
        cg,
        underflowed,
        GuardLabels {
            panic: labels::LL_REFCOUNT_DEC_UF_PANIC,
            ok: labels::LL_REFCOUNT_DEC_UF_OK,
            abort: labels::LL_REFCOUNT_DEC_UF_ABORT,
        },
        REFCOUNT_DEC_UNDERFLOW_MSG,
    )
}

/// Whether the decrement observed one or zero: the one test the hot path pays;
/// the two cases are told apart inside the arm.
fn observed_count_is_at_most_last<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    prev: Int<'ctx>,
) -> Result<Cond<'ctx>, CodegenError> {
    let last = cg
        .ir()
        .const_exact(prev.repr(), i128::from(REFCOUNT_LAST_DROP))?;
    Ok(cg.ir().int_compare(
        IntCmp::unsigned(OrderRel::Le),
        prev,
        last,
        labels::LL_REFCOUNT_AT_MOST_LAST,
    )?)
}

/// The dec-then-conditional-drop diamond documented in the parent module:
/// decrement the strong count and, on the last-strong drop, invoke the
/// class destructor (when `class_id` is `Some` and one is registered)
/// then release the storage via `axle_shared_free`.
///
/// The single emitter behind `RefcountDec` (single object) and the `FreeArray`
/// per-slot walk (`Shared<U>` element), so the memory-critical last-drop
/// sequence lives in one place and cannot drift between the two.
pub(crate) fn emit_refcount_dec_with_drop<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
    class_id: Option<TypeId>,
    atomicity: RefcountAtomicity,
    nullability: PointerNullability,
) -> Result<(), CodegenError> {
    let free_sym = runtime_symbol(free_role(cg))?;
    let null_guard = open_dec_null_guard(cg, ptr, nullability)?;

    let prev = StrongCount::of(cg, ptr)?.decrement(cg, atomicity)?;
    let at_most_last = observed_count_is_at_most_last(cg, prev)?;
    let guard = CondGuard::open(
        &cg.ir(),
        at_most_last,
        GuardedEdge::WhenTrue,
        CondGuardLabels {
            work: labels::LL_REFCOUNT_DROP_BB,
            join: labels::LL_REFCOUNT_END_BB,
        },
    )?;
    branch_weights::attach(cg.md(), guard.branch(), BranchProfile::LastStrongRelease)?;
    emit_underflow_abort(cg, prev)?;

    // Acquire fence on the last-drop edge, mirroring the runtime's `fence(Acquire)`:
    // this dec used `Release`, so it synchronises with every prior release-decrement
    // and the destructor reads the latest payload. Non-last decrements pay nothing.
    if atomicity == RefcountAtomicity::Atomic {
        cg.ir().fence(Ordering::Acquire, SyncScope::System)?;
    }
    // Run the class destructor before releasing the storage —
    // `axle_shared_free` frees the block but never invokes the user dtor,
    // so without this an owning element's RAII resources leak on the last
    // drop.
    //
    // No exception poll follows: a `drop()` that throws leaves the raise pending
    // and the caller's next poll reports it from an unrelated site. Making it
    // observable needs the unwind edge's owned-local cleanups — a per-site sema
    // stamp — and the prior question is whether a throwing `drop()` is legal.
    if let Some(class_id) = class_id {
        dtor::emit_if_any(cg, class_id, ptr)?;
    }
    RuntimeCall::new(cg, free_sym)
        .arg(ptr)
        .build(labels::LL_REFCOUNT_FREE_CALL)?;
    guard.close(&cg.ir())?;
    if let Some(null_guard) = null_guard {
        null_guard.close(&cg.ir())?;
    }
    Ok(())
}

/// Releases a shared block whose object was never constructed: the allocation
/// obtained it and the constructor raised before any handle existed.
///
/// No count is decremented and no destructor runs, since the one reference the
/// allocation holds was never handed out and the fields were not all written.
/// The storage goes back through the release a last strong drop would call
/// ([`free_role`]), so the block's weak side is settled the same way.
pub(crate) fn emit_unconstructed_block_release<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let free_sym = runtime_symbol(free_role(cg))?;
    RuntimeCall::new(cg, free_sym)
        .arg(ptr)
        .build(labels::LL_REFCOUNT_FREE_CALL)?;
    Ok(())
}

/// Which release the last strong drop calls.
///
/// A program that creates no `Weak<T>` (`program_weak_free`, proven by
/// `hir_analyses::shared_weak_usage`) has an always-`1` weak count, so the last
/// strong drop owns the block and releases it with a bare
/// `axle_shared_dealloc` — no atomic weak decrement, no runtime fence. The
/// codegen `Acquire` fence (Atomic only) still guards the cross-thread strong
/// hand-off, so this changes only *which* free runs, never the
/// synchronisation. Falls back to the weak-aware `axle_shared_free` otherwise
/// — and whenever the analysis is un-run, which is the safe default.
fn free_role(cg: &ProgramCodegen<'_, '_>) -> &'static str {
    if read::memory::weak_free_is_program_wide(cg) {
        fn_name::SHARED_DEALLOC
    } else {
        fn_name::SHARED_FREE
    }
}

#[cfg(test)]
mod tests {
    use axle_common::abi::symbol;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId, TypeId};
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{
        HirFunctionKind, LastDrop, ParamRcConvention, PointerNullability, RefcountAtomicity,
    };

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirField, HirFunction, HirParameter, HirProgram, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::test_support::function_body;
    use crate::{compile_hir_to_module, labels};

    /// The name the destructor fixture is spelled with in the module.
    const CELL_DTOR: &str = "Cell::__dtor";

    fn sp() -> Span {
        Span::dummy()
    }

    /// `class Cell { n : i32 }`, the class a shared handle points at.
    fn add_cell_class(hir: &mut HirProgram) -> TypeId {
        hir.add_type(HirTypeDef::Class {
            name: "Cell".into(),
            base: None,
            traits: vec![],
            fields: vec![HirField {
                name: "n".into(),
                ty: HirType::I32,
                span: sp(),
                visibility: Visibility::Public,
            }],
            methods: vec![],
            type_params: vec![],
            type_args: vec![],
            template_id: None,
            span: sp(),
            facts: Default::default(),
        })
    }

    /// `Cell::__dtor(self)`, the destructor the last-drop arm runs.
    fn cell_destructor(cell: TypeId) -> HirFunction {
        HirFunction {
            name: CELL_DTOR.into(),
            kind: HirFunctionKind::Destructor {
                class: cell,
                self_param: ParamId::new(0),
            },
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "p".into(),
                ty: HirType::Ptr(None),
                ..Default::default()
            }],
            return_type: HirType::Unit,
            effective_return_type: HirType::Unit,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// The stamps one `RefcountDec` site and the parameter it decrements carry.
    #[derive(Default)]
    struct TouchSite {
        nullability: PointerNullability,
        atomicity: RefcountAtomicity,
        last_drop: LastDrop,
        /// Whether the decrement names its class, which is what reaches the destructor.
        names_class: bool,
        /// Whether the class has a destructor for the last-drop arm to run.
        destructor: bool,
        /// How the decremented parameter is passed.
        param_convention: ParamRcConvention,
    }

    /// `fn touch(c : shared<Cell>) { <RefcountDec of c> }`.
    fn touch_program(site: &TouchSite) -> HirProgram {
        let mut hir = HirProgram::new();
        let cell = add_cell_class(&mut hir);
        if site.destructor {
            hir.push_function(cell_destructor(cell));
        }
        let shared_ty = HirType::HeapShared(Box::new(HirType::User(cell)));
        let inner = HirExpr::new(
            HirNodeId::new(2),
            sp(),
            shared_ty.clone(),
            HirExprKind::Param(ParamId::new(0)),
        );
        let dec = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            shared_ty.clone(),
            HirExprKind::RefcountDec {
                class_id: site.names_class.then_some(cell),
                inner: Box::new(inner),
                atomicity: site.atomicity,
                nullability: site.nullability,
                last_drop: site.last_drop,
            },
        );
        hir.push_function(HirFunction {
            name: "touch".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "c".into(),
                ty: shared_ty,
                rc_convention: site.param_convention,
                ..Default::default()
            }],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![HirStmt::new(HirStmtKind::Expression(dec), sp())], sp()),
            span: sp(),
            ..Default::default()
        });
        hir
    }

    /// The body of `touch` in the module compiled from its fixture.
    fn touch_body(site: &TouchSite) -> String {
        let hir = touch_program(site);
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("the program compiles");
        module.verify().expect("the emitted IR verifies");
        function_body(&module.ir_text(), "touch")
    }

    /// A decrement sema ruled out of being the last drop emits no drop arm, so
    /// the release is not reachable from this site.
    #[test]
    fn test_refcount_dec_ruled_out_emits_no_last_drop_arm() {
        let body = touch_body(&TouchSite {
            last_drop: LastDrop::RuledOut,
            names_class: true,
            ..Default::default()
        });
        assert!(
            !body.contains(&format!("{}:", labels::LL_REFCOUNT_DROP_BB)),
            "a decrement that cannot be last has no drop arm — body:\n{body}"
        );
        assert!(
            !body.contains(&format!("@{}(", symbol::SHARED_FREE)),
            "a decrement that cannot be last releases nothing — body:\n{body}"
        );
        assert!(
            body.contains("atomicrmw sub"),
            "the decrement itself is still emitted — body:\n{body}"
        );
    }

    /// The underflow abort stays on the decrement-only path: a decrement past zero
    /// is a balance bug at any site, not only at the one that can free.
    #[test]
    fn test_refcount_dec_ruled_out_keeps_the_underflow_abort() {
        let body = touch_body(&TouchSite {
            last_drop: LastDrop::RuledOut,
            ..Default::default()
        });
        assert!(
            body.contains(labels::LL_REFCOUNT_DEC_UF_CMP),
            "the underflow test is kept on the decrement-only path — body:\n{body}"
        );
    }

    /// A decrement that can be last keeps the drop arm and the storage release.
    #[test]
    fn test_refcount_dec_possible_last_drop_emits_the_drop_arm_and_free() {
        let body = touch_body(&TouchSite {
            last_drop: LastDrop::Possible,
            ..Default::default()
        });
        assert!(
            body.contains(&format!("{}:", labels::LL_REFCOUNT_DROP_BB)),
            "a decrement that can be last has its drop arm — body:\n{body}"
        );
        assert!(
            body.contains(&format!("@{}(", symbol::SHARED_FREE)),
            "the drop arm releases the storage — body:\n{body}"
        );
    }

    /// An operand proven non-null is decremented without a null test.
    #[test]
    fn test_refcount_dec_non_null_operand_has_no_null_guard() {
        let body = touch_body(&TouchSite {
            nullability: PointerNullability::NonNull,
            ..Default::default()
        });
        assert!(
            !body.contains(labels::LL_REFCOUNT_DEC_NULL_CMP),
            "a non-null operand needs no null test — body:\n{body}"
        );
    }

    /// A possibly-null operand is tested before it is decremented.
    #[test]
    fn test_refcount_dec_maybe_null_operand_is_guarded_against_null() {
        let body = touch_body(&TouchSite {
            nullability: PointerNullability::MaybeNull,
            ..Default::default()
        });
        assert!(
            body.contains(labels::LL_REFCOUNT_DEC_NULL_CMP),
            "a possibly-null operand is tested before the decrement — body:\n{body}"
        );
    }

    /// A class proven to stay on one thread decrements with a plain read-modify-
    /// write and no acquire fence on its last-drop edge.
    #[test]
    fn test_refcount_dec_plain_class_skips_atomics_and_the_acquire_fence() {
        let body = touch_body(&TouchSite {
            atomicity: RefcountAtomicity::Plain,
            ..Default::default()
        });
        assert!(
            !body.contains("atomicrmw"),
            "a thread-local count is updated without an atomic — body:\n{body}"
        );
        assert!(
            !body.contains("fence"),
            "no other thread observes the last drop, so no fence — body:\n{body}"
        );
    }

    /// The destructor runs over the object before its storage is released.
    #[test]
    fn test_refcount_dec_last_drop_runs_the_destructor_before_the_free() {
        let body = touch_body(&TouchSite {
            names_class: true,
            destructor: true,
            ..Default::default()
        });
        let destructor_at = body
            .find(CELL_DTOR)
            .unwrap_or_else(|| panic!("the destructor is called — body:\n{body}"));
        let free_at = body
            .find(&format!("@{}(", symbol::SHARED_FREE))
            .unwrap_or_else(|| panic!("the storage is released — body:\n{body}"));
        assert!(
            destructor_at < free_at,
            "the destructor must see the object before free reclaims it — body:\n{body}"
        );
    }

    /// A decrement that names no class has no destructor to run, even where one
    /// exists in the program.
    #[test]
    fn test_refcount_dec_without_a_class_runs_no_destructor() {
        let body = touch_body(&TouchSite {
            names_class: false,
            destructor: true,
            ..Default::default()
        });
        assert!(
            !body.contains(CELL_DTOR),
            "no class is named, so no destructor is called — body:\n{body}"
        );
        assert!(
            body.contains(&format!("@{}(", symbol::SHARED_FREE)),
            "the storage is still released — body:\n{body}"
        );
    }

    /// Before the weak-count analysis has run, the last drop releases through the
    /// weak-aware free, the safe default.
    #[test]
    fn test_refcount_dec_unanalysed_program_frees_through_the_weak_aware_release() {
        let body = touch_body(&TouchSite::default());
        assert!(
            body.contains(&format!("@{}(", symbol::SHARED_FREE)),
            "the weak-aware release is the default — body:\n{body}"
        );
        assert!(
            !body.contains(&format!("@{}(", symbol::SHARED_DEALLOC)),
            "the weakless release is used only once proven — body:\n{body}"
        );
    }

    /// Sema emits no count operation over a `Borrows` parameter, so a decrement
    /// naming one is a fault upstream: lowering it would take a count nobody
    /// gave. The door refuses it as an internal error instead of transcribing.
    #[test]
    fn test_refcount_dec_on_a_borrowed_parameter_is_refused() {
        let hir = touch_program(&TouchSite {
            param_convention: ParamRcConvention::Borrows,
            names_class: true,
            ..Default::default()
        });
        let ctx = Context::new();
        let Err(refused) = compile_hir_to_module(&hir, &ctx, "t") else {
            panic!("a decrement over a borrowed parameter compiled");
        };
        let message = format!("{refused:?}");
        assert!(message.contains("stamped Borrows"), "{message}");
    }
}
