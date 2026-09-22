//! `RefcountDec` — the release, the last-drop test, and the drop diamond.
//!
//! Entry: a `shared<T>` user pointer, or the `HirExpr` that names one. Exit:
//! the builder sits in the diamond's continuation, and on the one path where
//! the count reached zero the destructor and the storage release have already
//! run.
//!
//! Three entry points, in widening order — the test alone
//! ([`emit_dec_is_last`], which `Shared::try_unwrap` needs without the drop),
//! the test plus the drop ([`emit_refcount_dec_with_drop`]), and the `HirExpr`
//! form the dispatcher routes ([`refcount_dec`]). The shape and the orderings
//! are documented once, in the parent module.

use axle_common::abi::{fn_name, REFCOUNT_DEC_UNDERFLOW_MSG};
use axle_hir::{HirExpr, HirExprKind, PointerNullability, RefcountAtomicity, TypeId};

use axle_codegen_kernel::atomics::{Ordering, SyncScope};
use axle_codegen_kernel::compare::IntCmp;
use axle_codegen_kernel::ir::{Cond, Pointer, Value};
use axle_codegen_kernel::regions::{
    CondGuard, CondGuardLabels, GuardedEdge, NullGuard, NullGuardLabels,
};

use super::count::{StrongCount, REFCOUNT_LAST_DROP};
use crate::abi_resolver::runtime_symbol;
use crate::error::CodegenError;
use crate::hir_codegen::alloc::dtor;
use crate::hir_codegen::ctx::llvm_helpers::ExpectPointer;
use crate::hir_codegen::optimization::branch_weights::{self, BranchProfile};
use crate::hir_codegen::runtime_call::{emit_runtime_guard, RuntimeCall};
use crate::hir_codegen::{read, ProgramCodegen};
use crate::labels;

/// `RefcountDec { class_id, inner, atomicity }` — emit the conditional drop
/// pattern documented in the parent module. Every field is read directly from
/// the HIR variant (stamped by sema), never re-derived from `inner.ty`.
///
/// **`inner` must be a pure place**, for the reason spelled out on
/// [`super::refcount_inc`]: it is lowered here, and a side-effecting operand
/// would be evaluated a second time relative to the statement sema spliced this
/// node into.
pub(in crate::hir_codegen) fn refcount_dec<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class_id: Option<TypeId>,
    atomicity: RefcountAtomicity,
    nullability: PointerNullability,
    inner: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    // A `Borrows` param never received a co-ownership inc, so its matching dec
    // is net-zero too — skip the count / drop diamond (pairs with the sema
    // `refcount_balance` skip; sema decides, codegen reads).
    if let HirExprKind::Param(pid) = &inner.kind {
        if cg.param_is_borrows(*pid) {
            return Ok(val);
        }
    }
    let ptr = val.expect_pointer("refcount_dec")?;
    emit_refcount_dec_with_drop(cg, ptr, class_id, atomicity, nullability)?;
    Ok(val)
}

/// Decrement the strong count, returning the `i1` "this was the last strong
/// reference" predicate (`prev == 1`), with the same `prev == 0`
/// underflow-abort. `MaybeNull` null-guards so a null `Nullable<Shared<T>>`
/// yields `false` (the runtime returns `0` on null); `NonNull` (an operand
/// typed `HeapShared(T)`, never `Nullable`) skips the null branch — and its
/// merging φ — entirely.
///
/// The shared prologue of every dec-then-drop site — the single-object drop
/// and the `FreeArray` per-slot walk (through
/// [`emit_refcount_dec_with_drop`]) and the `Shared::try_unwrap` recovery —
/// so the drop sentinel is compared in exactly one place.
///
/// The null guard is the region the increment opens, closed with `seal`
/// because it answers a question. The underflow guard splits the do-path and
/// leaves the builder in its own continuation, so a hand-written φ keyed on
/// the block the region *started* in would name an incoming that is not a
/// predecessor — which is why the region reads the exit block itself.
///
/// # Errors
/// Propagates the GEP / atomicrmw / guard / φ IR-assembly failures.
pub(in crate::hir_codegen) fn emit_dec_is_last<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
    atomicity: RefcountAtomicity,
    nullability: PointerNullability,
) -> Result<Cond<'ctx>, CodegenError> {
    let guard = match nullability {
        PointerNullability::MaybeNull => Some(NullGuard::open(
            &cg.ir(),
            ptr,
            NullGuardLabels {
                compare: labels::LL_REFCOUNT_DEC_NULL_CMP,
                work: labels::LL_REFCOUNT_DEC_DO_BB,
                join: labels::LL_REFCOUNT_DEC_CONT_BB,
            },
        )?),
        PointerNullability::NonNull => None,
    };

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
    let prev = count.decrement(cg, atomicity)?;
    // Underflow-abort, mirroring the runtime: a decrement past zero would
    // wrap the count to `u32::MAX`, revive freed data and report "not last"
    // so the destructor never runs. In correct codegen the count is always
    // ≥ 1 here (`refcount_balance` pairs every dec with an inc), so this is a
    // cold defence against a compiler-side balance bug, never user-reachable.
    let zero = count.repr.const_zero();
    let uf = cg
        .ir()
        .int_compare(IntCmp::Eq, prev, zero, labels::LL_REFCOUNT_DEC_UF_CMP)?;
    emit_runtime_guard(
        cg,
        uf,
        labels::LL_REFCOUNT_DEC_UF_PANIC,
        labels::LL_REFCOUNT_DEC_UF_OK,
        labels::LL_REFCOUNT_DEC_UF_ABORT,
        REFCOUNT_DEC_UNDERFLOW_MSG,
    )?;
    let sentinel = cg
        .ir()
        .const_exact(count.repr, i128::from(REFCOUNT_LAST_DROP))?;
    Ok(cg
        .ir()
        .int_compare(IntCmp::Eq, prev, sentinel, labels::LL_REFCOUNT_IS_ZERO)?)
}

/// The dec-then-conditional-drop diamond documented in the parent module:
/// decrement the strong count and, on the last-strong drop, invoke the
/// class destructor (when `class_id` is `Some` and one is registered)
/// then release the storage via `axle_shared_free`. The single emitter
/// behind `RefcountDec` (single object) and the `FreeArray` per-slot walk
/// (`Shared<U>` element), so the memory-critical last-drop sequence lives
/// in one place and cannot drift between the two.
///
/// # Errors
/// Propagates the decrement / destructor resolution and IR-assembly
/// failures.
pub(in crate::hir_codegen) fn emit_refcount_dec_with_drop<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
    class_id: Option<TypeId>,
    atomicity: RefcountAtomicity,
    nullability: PointerNullability,
) -> Result<(), CodegenError> {
    let is_last = emit_dec_is_last(cg, ptr, atomicity, nullability)?;
    let free_sym = runtime_symbol(free_role(cg))?;

    let guard = CondGuard::open(
        &cg.ir(),
        is_last,
        GuardedEdge::WhenTrue,
        CondGuardLabels {
            work: labels::LL_REFCOUNT_DROP_BB,
            join: labels::LL_REFCOUNT_END_BB,
        },
    )?;
    // Tag the last-strong edge (`is_last == true`) as the cold arm: for
    // aliased `shared<T>` a decrement is usually *not* the last reference, so
    // the destructor + `axle_shared_free` sequence stays off the hot dec path.
    // The `RuntimeErrorGuard` profile puts the weight on the false (continue)
    // edge — the same cold-when-true shape the inc/dec overflow guards in this
    // family already carry.
    branch_weights::attach(cg.md(), guard.branch(), BranchProfile::RuntimeErrorGuard)?;

    // Acquire fence on the last-drop edge, mirroring the runtime's
    // `fence(Acquire)`: it synchronises with every prior release-decrement
    // (this dec used `Release`) so the destructor below reads the latest
    // payload bytes written by sibling threads that dropped their refs —
    // the `Arc::drop` discipline. It sits on this edge alone, so a non-last
    // decrement pays no barrier. `RefcountAtomicity::Plain` never had a
    // cross-thread writer to synchronise with, so the fence is skipped
    // entirely on that path. A fence is void-typed, so it carries no SSA name.
    if atomicity == RefcountAtomicity::Atomic {
        cg.ir().fence(Ordering::Acquire, SyncScope::System)?;
    }
    // Run the class destructor before releasing the storage —
    // `axle_shared_free` frees the block but never invokes the user dtor,
    // so without this an owning element's RAII resources leak on the last
    // drop.
    //
    // No exception poll follows: a `drop()` that throws leaves the raise
    // pending, this block runs `axle_shared_free` over it, and the caller's
    // next poll reports it from a site that has nothing to do with the
    // destructor. Making it observable needs the unwind edge's owned-local
    // cleanups, which is a per-site sema stamp (CONV-001) — and the prior
    // question is whether a throwing `drop()` is legal at all, which no rule
    // in `hir_checks` answers.
    if let Some(class_id) = class_id {
        dtor::emit_if_any(cg, class_id, ptr)?;
    }
    RuntimeCall::new(cg, free_sym)
        .arg(ptr)
        .build(labels::LL_REFCOUNT_FREE_CALL)?;
    guard.close(&cg.ir())?;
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
