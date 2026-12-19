//! `new T[count]` — typed-count array allocation on the heap.
//!
//! The buffer carries a `[ i64 capacity | i64 length ]` prefix
//! (`ARRAY_HEADER_SIZE`); the pointer handed back points **past** it, so every
//! scalar / SIMD index GEP addresses element 0 directly. The dynamic bounds guard
//! reads the length at `ptr - 8`, and `Free` / `FreeArray` recover the libc
//! allocation base via `dynamic_array_alloc_base` before releasing it.
//!
//! A site sema stamped [`HirAllocStrategy::StackAlloca`] is no allocation: the
//! same header and user pointer, in an entry-block slot (see
//! [`super::frame_buffer`]). One stamped [`HirAllocStrategy::ArenaBump`] is
//! bumped from the arena by `arena`, with no paired release.
//!
//! Sema rejects a non-integer count. A count of zero is a valid empty
//! allocation: the header is always present, so the request is `header + 0`
//! bytes, never a platform-dependent `malloc(0)`.
//!
//! A **negative** count is refused when it becomes readable, by two mechanisms.
//! A compile-time constant is read while compiling, so no runtime test can guard
//! it: `hir_checks::allocation_count` refuses it (E0762). A count known only at
//! run time would underflow to a huge size on the unsigned multiply, so the
//! `count >= 0` guard turns a garbage allocation into a clean abort at the call
//! site.
//!
//! The guard is elided only when sema's
//! `axle_sema_passes::hir_analyses::alloc_routing::strategy::decide_new_array` proves
//! the count is a non-negative literal and stamps [`ArrayCountCheck::None`].
//! Every other count carries [`ArrayCountCheck::RequireNonNegative`], a
//! negative literal included: the stamp answers "is this literal non-negative",
//! and reading it as "sema handles the constant case" would derive a second fact
//! from the node.

use axle_common::limits::{ALLOCATION_ALIGN, ARRAY_HEADER_SIZE};
use axle_common::{DataInit, IntBits};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{
    ArrayCountCheck, ArrayCountProof, CopyBounds, CountCeiling, HirAllocStrategy,
};

use axle_hir::expr::{HirExpr, HirReallocSource};

use axle_codegen_llvm_kernel::annotate::ProvenAlignment;
use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Int, Pointer, Value};

use self::arena::{arena_array, ArenaArray};
use self::grow::{emit_buffer_realloc, zero_grown_tail};
use super::frame_buffer::frame_array;
use crate::alloc::tier_resolver::{resolve_tier, TierOps};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::mem::array_size::{array_total_bytes, widen_count_to_i64, ArraySize, CountBound};
use crate::mem::{array_alloc_guards, realloc_guard, ObjectHeaders};
use crate::runtime::call_builder::RuntimeCall;
use crate::ProgramCodegen;

mod arena;
mod grow;

/// `new T[count]`: a heap array that outlives the asking function, holding
/// the `[ capacity | length ]` header plus `count * sizeof(T)` data bytes.
/// Returns the pointer to element 0 (past the header), or in the shared tier the
/// handle, which addresses the header itself (see [`new_array_core`]).
///
/// Emits a runtime `count >= 0` guard when sema stamped
/// [`ArrayCountCheck::RequireNonNegative`] (see the module docs), and the
/// checked size arithmetic unless the proof carries a ceiling that discharges it.
///
/// `strategy` is the sema-stamped tier. A constant `new T[N]` whose total
/// reaches `HUGE_PAGE_MIN_BYTES` is stamped [`HirAllocStrategy::HugeUnzeroed`] and
/// must come from `__axle_runtime_huge_alloc`, because the paired scope-exit
/// `DropArray { free_size: Some(total) }` releases it via
/// `__axle_runtime_huge_free` (an `munmap` on Linux); libc `malloc` there would
/// be a deallocator mismatch.
pub(crate) fn new_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count: &HirExpr,
    strategy: HirAllocStrategy,
    proof: ArrayCountProof,
    init: DataInit,
    supersedes: Option<&HirReallocSource>,
) -> Result<Value<'ctx>, CodegenError> {
    // Lowered before the count so the superseded pointer is read from the
    // binding that names it; `realloc` may move the block.
    let superseded = supersedes
        .map(|source| {
            let old = downcast::expect_ptr(
                cg.lower_expr(&source.old)?,
                msg::NEW_ARRAY_SUPERSEDED_NOT_A_POINTER,
            )?;
            let preserved = cg.lower_int(&source.preserved)?;
            Ok::<_, CodegenError>((source, old, preserved))
        })
        .transpose()?;
    let count_raw = cg.lower_int(count)?;
    // At the source width: widened, a negative count would slip past the signed
    // test.
    if matches!(proof.check, ArrayCountCheck::RequireNonNegative) {
        array_alloc_guards::emit_count_guard(cg, count_raw)?;
    }
    let bound = match proof.ceiling {
        CountCeiling::AtMost(hi) => CountBound::AtMost(hi),
        CountCeiling::Unproven => CountBound::Unproven,
    };
    let count = widen_count_to_i64(cg, count_raw)?;
    let supersedes = match superseded {
        Some((_, old, preserved)) => Some(Superseded {
            old,
            preserved: widen_count_to_i64(cg, preserved)?,
        }),
        None => None,
    };
    // The replaced copy's guard, before the `realloc` while the old buffer can
    // be measured.
    if let Some((source, old_user, _)) = superseded {
        if source.copy_bounds == CopyBounds::Checked {
            realloc_guard::emit_realloc_copy_guard(cg, old_user, &source.preserved, count)?;
        }
    }
    new_array_core_with(
        cg,
        ArrayAlloc {
            elem,
            count,
            strategy,
            init,
            supersedes,
            bound,
        },
    )
}

/// The buffer a `realloc` carries forward into the new allocation.
#[derive(Clone, Copy)]
struct Superseded<'ctx> {
    /// Its user pointer.
    old: Pointer<'ctx>,
    /// How many elements the replaced copy preserved: the prefix of the new
    /// buffer that holds old contents, so the part of a zeroed buffer that still
    /// owes a clear starts right after it.
    preserved: Int<'ctx>,
}

/// One heap-array allocation's inputs.
struct ArrayAlloc<'ctx, 'a> {
    /// The element type whose storage size the byte request is built from.
    elem: &'a HirType,
    /// The i64-widened, non-negative element count.
    count: Int<'ctx>,
    /// The tier stamped by `alloc_routing`, which pairs allocator with
    /// deallocator.
    strategy: HirAllocStrategy,
    init: DataInit,
    /// The buffer this allocation supersedes, when the realloc recogniser
    /// stamped one.
    supersedes: Option<Superseded<'ctx>>,
    /// What is known about how large the count can get; decides whether the
    /// byte-size arithmetic keeps its overflow trap.
    bound: CountBound,
}

/// The `[ header | data ]` heap array for an already-lowered, i64-widened,
/// non-negative element `count`, returned as the user pointer past the header.
/// In the shared tier the handle is the header's own address instead, so the
/// refcount header sits right in front of what a handle addresses and
/// `CastKind::SharedArrayPayload` steps from there to the elements.
///
/// Shared by [`new_array`] (which lowers and guards the count first) and the
/// dynamic `T[]` literal (`aggregates::array::heap_array_init`, whose constant
/// count needs no runtime guard).
pub(crate) fn new_array_core<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count: Int<'ctx>,
    strategy: HirAllocStrategy,
    init: DataInit,
) -> Result<Value<'ctx>, CodegenError> {
    new_array_core_with(
        cg,
        ArrayAlloc {
            elem,
            count,
            strategy,
            init,
            supersedes: None,
            // The count is already a value with no HIR node to look a proof up
            // on: a literal's constant count folds ahead of the bound, and a
            // spread or join total keeps its guard.
            bound: CountBound::Unproven,
        },
    )
}

/// [`new_array_core`], growing the buffer this allocation **supersedes** when
/// sema stamped one ([`axle_hir::expr::HirReallocSource`]) through `realloc`, which
/// carries the old contents itself. The recogniser deleted the explicit copy and
/// free, so ignoring the field leaves the new buffer holding whatever the
/// allocator last left.
fn new_array_core_with<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    alloc: ArrayAlloc<'ctx, '_>,
) -> Result<Value<'ctx>, CodegenError> {
    let ArrayAlloc {
        elem,
        count,
        strategy,
        init,
        supersedes,
        bound,
    } = alloc;
    // A frame buffer has no tier, allocator call or release; it is zeroed in
    // place when asked, and sema never supersedes one, so that refusal is drift.
    if matches!(strategy, HirAllocStrategy::StackAlloca) {
        if supersedes.is_some() {
            return Err(internal_err(msg::NEW_ARRAY_FRAME_SLOT_NEEDS_HEAP));
        }
        return frame_array(cg, elem, count, init);
    }
    if matches!(strategy, HirAllocStrategy::ArenaBump) {
        if supersedes.is_some() {
            return Err(internal_err(msg::NEW_ARRAY_ARENA_CANNOT_GROW));
        }
        return arena_array(
            cg,
            ArenaArray {
                elem,
                count,
                init,
                bound,
            },
        );
    }
    let ops = resolve_tier(strategy)?;
    let total = array_total_bytes(
        cg,
        ArraySize {
            count,
            elem,
            header: ops.header_size,
            bound,
        },
    )?;
    // The base holds the `i64` header, so the claim is the allocators'
    // guarantee, not the element's own alignment.
    let align = ProvenAlignment::claim(ALLOCATION_ALIGN)?;
    let base = match supersedes {
        Some(old) => emit_buffer_realloc(cg, total, align, old.old)?,
        None => emit_buffer_alloc(cg, strategy, &ops, total, align)?,
    };
    // The header records `length` over uninitialised data, so an owning-element
    // array's scope-exit walk would visit garbage pointers; zeroing makes it a
    // no-op. `base` is non-null since `emit_checked_alloc` aborts first. A
    // calloc tier hands the zeros over already, and a grown buffer already holds
    // its old contents, so only what lies past them is cleared (below), once the
    // header is laid.
    if init == DataInit::Zeroed && supersedes.is_none() && !strategy.zeroes_on_allocation() {
        let zero = cg.types().int(IntBits::B8).const_zero();
        cg.memset_buffer(base, align.bytes(), zero, total)?;
    }
    let elements = write_array_header(cg, base, count)?;
    if let (DataInit::Zeroed, Some(old)) = (init, supersedes) {
        zero_grown_tail(cg, elem, elements, old.preserved, total)?;
    }
    let handle = match strategy {
        HirAllocStrategy::SharedAlloc => base,
        HirAllocStrategy::LibcUnzeroed
        | HirAllocStrategy::LibcZeroed
        | HirAllocStrategy::HugeUnzeroed
        | HirAllocStrategy::HugeZeroed => elements,
        HirAllocStrategy::StackAlloca
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::StdlibFfiHandle => {
            return Err(internal_err(msg::NEW_ARRAY_UNEXPECTED_TIER));
        }
    };
    Ok(handle.into())
}

/// The raw `[ header | data ]` buffer for the sema-stamped tier. `HugeUnzeroed` is
/// `__axle_runtime_huge_alloc(i64)` (freed by `__axle_runtime_huge_free`);
/// `LibcUnzeroed` goes through the shared `malloc` choke point so the module
/// carries one `malloc` signature.
///
/// `new T[count]` is uninitialised, so only the malloc-family tiers back it.
/// [`resolve_tier`] rejects the storage-only tiers; a calloc tier here is
/// sema/codegen drift, refused rather than collapsed to libc `malloc`, which
/// would mismatch the paired scope-exit free.
fn emit_buffer_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    strategy: HirAllocStrategy,
    ops: &TierOps,
    total: Int<'ctx>,
    align: ProvenAlignment,
) -> Result<Pointer<'ctx>, CodegenError> {
    match strategy {
        HirAllocStrategy::HugeUnzeroed => {
            let huge = cg.declare_runtime(ops.allocator)?;
            // The huge tier is stamped only for a constant total, so the byte
            // count can be stated to LLVM.
            cg.emit_checked_alloc(
                huge,
                &CallArgs::new().and(total),
                align,
                total.zero_extended(),
            )
        }
        // The calloc flavour of either tier, zeros included: `nmemb * size == total`,
        // so one member of `total` bytes states the request without a second
        // multiply, and the byte total stays the last operand, where it sits on a
        // plain `malloc` call.
        HirAllocStrategy::HugeZeroed | HirAllocStrategy::LibcZeroed => {
            let calloc = cg.declare_runtime(ops.allocator)?;
            let i64_ty = cg.types().int(IntBits::B64);
            let one_member = cg.ir().const_exact(i64_ty, 1)?;
            cg.emit_checked_alloc(
                calloc,
                &CallArgs::new().and(one_member).and(total),
                align,
                total.zero_extended(),
            )
        }
        HirAllocStrategy::LibcUnzeroed => cg.emit_libc_malloc(total, align),
        // `share new T[n]`: aborts on OOM, and returns the payload
        // past the refcount header, where the array header is laid.
        HirAllocStrategy::SharedAlloc => {
            let shared = RuntimeCall::new(cg, ops.allocator)
                .arg(total)
                .build_basic(labels::LL_SHARED_ALLOC)?;
            Ok(downcast::expect_ptr(
                shared,
                "axle_shared_alloc returns a pointer",
            )?)
        }
        // The storage-only tiers were refused by `resolve_tier`.
        HirAllocStrategy::StackAlloca
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::StdlibFfiHandle => Err(internal_err(msg::NEW_ARRAY_UNEXPECTED_TIER)),
    }
}

/// Writes the `[ capacity | length ]` header (both `count`, for a fresh
/// `new T[n]`) and returns the user pointer (`base + ARRAY_HEADER_SIZE`).
/// The slots are addressed off that pointer through the offsets the free path and
/// the bounds guard read.
pub(super) fn write_array_header<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    base: Pointer<'ctx>,
    count: Int<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    // SAFETY: `base` is the start of a buffer allocated with the header in front
    // of its payload, so the header step stays inside the allocation.
    let user = unsafe {
        cg.ir()
            .payload_past_header(base, ARRAY_HEADER_SIZE, labels::LL_ARR_HDR_USER_GEP)
    }?;
    let cap_slot = cg.ir().array_cap_field(user, labels::LL_ARR_HDR_CAP_GEP)?;
    cg.ir().store_at(cap_slot, count)?;
    let len_slot = cg.ir().array_len_field(user, labels::LL_ARR_HDR_LEN_GEP)?;
    cg.ir().store_at(len_slot, count)?;
    Ok(user)
}

#[cfg(test)]
mod tests {
    use axle_common::abi::symbol;
    use axle_common::DataInit;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{ArrayCountCheck, ArrayCountProof, CopyBounds, HirAllocStrategy};

    use axle_hir::expr::{HirExpr, HirExprKind, HirNewArray, HirReallocSource};
    use axle_hir::program::{HirFunction, HirParameter, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::compile_hir_to_module;
    use crate::error::msg;
    use crate::labels;
    use crate::test_support::function_body;

    /// The element count of the literal buffers the tests allocate.
    const FOUR_ELEMENTS: i128 = 4;
    /// A zero-length request: the header alone, never a `malloc(0)`.
    const NO_ELEMENTS: i128 = 0;
    /// The elements the replaced copy carried into the grown buffer.
    const PRESERVED_ELEMENTS: i128 = 2;
    /// An `i32` element count whose byte size is past what a flagged bump can
    /// bound (`u32::MAX` bytes), yet still a valid `i32` literal.
    const HUGE_ELEMENT_COUNT: i128 = 1_100_000_000;

    fn literal(value: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(value),
        )
    }

    fn param_expr(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Param(ParamId::new(id)),
        )
    }

    fn param(id: u32, name: &str, ty: HirType) -> HirParameter {
        HirParameter {
            id: ParamId::new(id),
            name: name.into(),
            ty,
            ..Default::default()
        }
    }

    /// `new i32[count]` carrying the given stamps.
    fn new_array(
        count: HirExpr,
        strategy: HirAllocStrategy,
        runtime_check: ArrayCountCheck,
        data_init: DataInit,
        supersedes: Option<HirReallocSource>,
    ) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirExprKind::NewArray(HirNewArray {
                elem: HirType::I32,
                count: Box::new(count),
                strategy,
                count_proof: Box::new(ArrayCountProof {
                    check: runtime_check,
                    ..Default::default()
                }),
                data_init,
                supersedes: supersedes.map(Box::new),
                confinement: Default::default(),
            }),
        )
    }

    /// `fn mk(params) { <expr>; }`.
    fn program(params: Vec<HirParameter>, expr: HirExpr) -> HirProgram {
        let function = HirFunction {
            name: "mk".into(),
            params,
            return_type: HirType::Unit,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(expr), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(function);
        hir
    }

    fn compile_ir(hir: &HirProgram) -> String {
        let ctx = Context::new();
        let module = compile_hir_to_module(hir, &ctx, "t").expect("the program compiles");
        module.verify().expect("the emitted IR verifies");
        module.ir_text()
    }

    /// The messages of a program the codegen refuses.
    fn refusal_messages(hir: &HirProgram) -> Vec<String> {
        let ctx = Context::new();
        let errors = compile_hir_to_module(hir, &ctx, "t").expect_err("the program is refused");
        errors.iter().map(|error| error.to_string()).collect()
    }

    fn count_param() -> HirExpr {
        param_expr(0, HirType::I32)
    }

    /// A count the program can make negative keeps the guard sema asked for.
    #[test]
    fn test_new_array_dynamic_count_emits_negative_guard_when_required() {
        let hir = program(
            vec![param(0, "n", HirType::I32)],
            new_array(
                count_param(),
                HirAllocStrategy::LibcUnzeroed,
                ArrayCountCheck::RequireNonNegative,
                DataInit::Unzeroed,
                None,
            ),
        );
        assert!(
            compile_ir(&hir).contains(labels::LL_ARR_SIZE_CMP),
            "a required count guard compares the count against zero",
        );
    }

    /// Sema proved the count non-negative and stamped the guard away.
    #[test]
    fn test_new_array_dynamic_count_emits_no_guard_when_sema_proved_it_nonnegative() {
        let hir = program(
            vec![param(0, "n", HirType::I32)],
            new_array(
                count_param(),
                HirAllocStrategy::LibcUnzeroed,
                ArrayCountCheck::None,
                DataInit::Unzeroed,
                None,
            ),
        );
        assert!(
            !compile_ir(&hir).contains(labels::LL_ARR_SIZE_CMP),
            "a proven non-negative count carries no compare",
        );
    }

    /// A zeroed libc buffer is cleared by the codegen, since `malloc` leaves it
    /// uninitialised.
    #[test]
    fn test_new_array_zeroed_malloc_request_is_cleared_with_a_memset() {
        let hir = program(
            vec![],
            new_array(
                literal(FOUR_ELEMENTS),
                HirAllocStrategy::LibcUnzeroed,
                ArrayCountCheck::None,
                DataInit::Zeroed,
                None,
            ),
        );
        let ir = compile_ir(&hir);
        assert!(
            ir.contains(&format!("@{}(", symbol::MALLOC)),
            "the buffer is malloc'd — IR was:\n{ir}",
        );
        assert!(
            ir.contains("llvm.memset"),
            "a zeroed malloc buffer is cleared by a memset — IR was:\n{ir}",
        );
    }

    /// The calloc tier zeroes the block itself, so the codegen adds no clearing.
    #[test]
    fn test_new_array_zeroed_calloc_tier_leaves_the_clearing_to_the_allocator() {
        let hir = program(
            vec![],
            new_array(
                literal(FOUR_ELEMENTS),
                HirAllocStrategy::LibcZeroed,
                ArrayCountCheck::None,
                DataInit::Zeroed,
                None,
            ),
        );
        let ir = compile_ir(&hir);
        assert!(
            ir.contains(&format!("@{}(", symbol::CALLOC)),
            "the calloc tier allocates with calloc — IR was:\n{ir}",
        );
        assert!(
            !ir.contains("llvm.memset"),
            "a calloc block is already zero, so no memset follows — IR was:\n{ir}",
        );
    }

    /// An unzeroed request is handed out as the allocator returned it.
    #[test]
    fn test_new_array_unzeroed_malloc_request_is_left_uncleared() {
        let hir = program(
            vec![],
            new_array(
                literal(FOUR_ELEMENTS),
                HirAllocStrategy::LibcUnzeroed,
                ArrayCountCheck::None,
                DataInit::Unzeroed,
                None,
            ),
        );
        let ir = compile_ir(&hir);
        assert!(
            !ir.contains("llvm.memset"),
            "an unzeroed buffer is not cleared — IR was:\n{ir}",
        );
    }

    /// The shared tier comes from the refcounted allocator, never from libc.
    #[test]
    fn test_new_array_shared_tier_allocates_through_the_refcounted_allocator() {
        let hir = program(
            vec![],
            new_array(
                literal(FOUR_ELEMENTS),
                HirAllocStrategy::SharedAlloc,
                ArrayCountCheck::None,
                DataInit::Unzeroed,
                None,
            ),
        );
        let ir = compile_ir(&hir);
        assert!(
            ir.contains(&format!("@{}(", symbol::SHARED_ALLOC)),
            "a shared array is allocated by the refcounted allocator — IR was:\n{ir}",
        );
        assert!(
            !ir.contains(&format!("@{}(", symbol::MALLOC)),
            "a shared array is not a malloc'd block — IR was:\n{ir}",
        );
    }

    /// A zero-length array still writes both header slots, each holding zero.
    #[test]
    fn test_new_array_zero_count_stores_an_empty_header() {
        let hir = program(
            vec![],
            new_array(
                literal(NO_ELEMENTS),
                HirAllocStrategy::LibcUnzeroed,
                ArrayCountCheck::None,
                DataInit::Unzeroed,
                None,
            ),
        );
        let ir = compile_ir(&hir);
        assert!(
            ir.matches("store i64 0,").count() >= 2,
            "the capacity and length slots both hold the zero count — IR was:\n{ir}",
        );
    }

    /// `realloc` of the superseded buffer, the `old` pointer being parameter 1.
    fn realloc_source() -> HirReallocSource {
        HirReallocSource {
            old: Box::new(param_expr(1, HirType::HeapOwned(Box::new(HirType::I32)))),
            preserved: Box::new(literal(PRESERVED_ELEMENTS)),
            copy_bounds: CopyBounds::Proven,
        }
    }

    /// `fn mk(n, p) { new i32[4] superseding p }` under `strategy` and `data_init`.
    fn superseding_program(strategy: HirAllocStrategy, data_init: DataInit) -> HirProgram {
        program(
            vec![
                param(0, "n", HirType::I32),
                param(1, "p", HirType::HeapOwned(Box::new(HirType::I32))),
            ],
            new_array(
                literal(FOUR_ELEMENTS),
                strategy,
                ArrayCountCheck::None,
                data_init,
                Some(realloc_source()),
            ),
        )
    }

    /// A zeroed grown buffer keeps the replaced contents and clears the tail
    /// past the preserved elements, so the realloc ends like a copy would have.
    #[test]
    fn test_new_array_superseding_zeroed_buffer_clears_only_the_grown_tail() {
        let ir = compile_ir(&superseding_program(
            HirAllocStrategy::LibcUnzeroed,
            DataInit::Zeroed,
        ));
        assert!(
            ir.contains(&format!("@{}(", symbol::BUFFER_REALLOC)),
            "the superseded buffer grows through the buffer realloc — IR was:\n{ir}",
        );
        assert!(
            !ir.contains(&format!("@{}(", symbol::MALLOC)),
            "a superseding allocation never calls malloc — IR was:\n{ir}",
        );
        assert!(
            ir.contains(labels::LL_REALLOC_TAIL_ADDR),
            "the tail past the preserved elements is addressed — IR was:\n{ir}",
        );
        assert!(
            ir.contains("llvm.memset"),
            "the grown tail is cleared — IR was:\n{ir}",
        );
    }

    /// An unzeroed grown buffer owes no clearing, so no tail is addressed.
    #[test]
    fn test_new_array_superseding_unzeroed_buffer_leaves_the_tail_alone() {
        let ir = compile_ir(&superseding_program(
            HirAllocStrategy::LibcUnzeroed,
            DataInit::Unzeroed,
        ));
        assert!(
            ir.contains(&format!("@{}(", symbol::BUFFER_REALLOC)),
            "the superseded buffer grows through the buffer realloc — IR was:\n{ir}",
        );
        assert!(
            !ir.contains(labels::LL_REALLOC_TAIL_ADDR),
            "an unzeroed request addresses no tail — IR was:\n{ir}",
        );
        assert!(
            !ir.contains("llvm.memset"),
            "an unzeroed request clears nothing — IR was:\n{ir}",
        );
    }

    /// A frame slot has no allocator to realloc, so superseding one is refused
    /// rather than dropped.
    #[test]
    fn test_new_array_superseding_a_frame_slot_is_refused() {
        let messages = refusal_messages(&superseding_program(
            HirAllocStrategy::StackAlloca,
            DataInit::Unzeroed,
        ));
        assert!(
            messages
                .iter()
                .any(|message| message.contains(msg::NEW_ARRAY_FRAME_SLOT_NEEDS_HEAP)),
            "a frame slot cannot supersede a heap buffer — messages were:\n{messages:?}",
        );
    }

    /// `program`, for a function sema stamped as bumping the arena, which is
    /// what makes the mark and the rewind exist.
    fn arena_program(params: Vec<HirParameter>, expr: HirExpr) -> HirProgram {
        let mut hir = program(params, expr);
        hir.functions[0].uses_arena = true;
        hir
    }

    /// The text of the probe function alone: the program's arena operations
    /// release their blob with `free`, which says nothing about the array.
    fn probe_body(hir: &HirProgram) -> String {
        function_body(&compile_ir(hir), "mk")
    }

    /// The allocators an arena array must never reach.
    fn heap_allocator_calls(ir: &str) -> Vec<&'static str> {
        [symbol::MALLOC, symbol::CALLOC, symbol::FREE]
            .into_iter()
            .filter(|name| ir.contains(&format!("@{name}(")))
            .collect()
    }

    /// `fn mk(n) { new i32[n] }` bumped in the arena under `data_init`.
    fn runtime_count_arena_ir(data_init: DataInit) -> String {
        probe_body(&arena_program(
            vec![param(0, "n", HirType::I32)],
            new_array(
                count_param(),
                HirAllocStrategy::ArenaBump,
                ArrayCountCheck::RequireNonNegative,
                data_init,
                None,
            ),
        ))
    }

    /// A runtime-sized arena array bumps with the size-safe fit test, keeps the
    /// heap path's overflow trap, lays the header and never reaches an allocator.
    #[test]
    fn test_new_array_arena_runtime_count_bumps_without_touching_the_heap() {
        let ir = runtime_count_arena_ir(DataInit::Unzeroed);
        assert!(
            ir.contains(labels::LL_ARENA_FITS) && ir.contains(labels::LL_ARENA_ROOM),
            "a runtime size is compared against the room left in the chunk — IR was:\n{ir}",
        );
        assert!(
            ir.contains(&format!("@{}(", symbol::ARENA_ALLOC_SLOW)),
            "a request that misses the chunk goes to the runtime — IR was:\n{ir}",
        );
        assert!(
            ir.contains(labels::LL_UMUL_OVF_I64),
            "the byte size keeps the overflow-checked product — IR was:\n{ir}",
        );
        assert!(
            ir.contains(labels::LL_ARR_HDR_CAP_GEP) && ir.contains(labels::LL_ARR_HDR_LEN_GEP),
            "the capacity and length header slots are written — IR was:\n{ir}",
        );
        assert_eq!(
            heap_allocator_calls(&ir),
            Vec::<&str>::new(),
            "an arena array calls no heap allocator and no free — IR was:\n{ir}",
        );
    }

    /// Arena bytes are not zero, so only a zeroed request is cleared.
    #[test]
    fn test_new_array_arena_clears_the_block_only_when_zeroed() {
        let unzeroed = runtime_count_arena_ir(DataInit::Unzeroed);
        let zeroed = runtime_count_arena_ir(DataInit::Zeroed);
        assert!(
            !unzeroed.contains("llvm.memset"),
            "an unzeroed arena array is left as the chunk held it — IR was:\n{unzeroed}",
        );
        assert!(
            zeroed.contains("llvm.memset"),
            "a zeroed arena array is cleared explicitly — IR was:\n{zeroed}",
        );
    }

    /// A constant size is the bounded case of the same bump: the sum is
    /// compared against the chunk end, with no room computation.
    #[test]
    fn test_new_array_arena_constant_count_lowers_with_the_flagged_bump() {
        let hir = arena_program(
            vec![],
            new_array(
                literal(FOUR_ELEMENTS),
                HirAllocStrategy::ArenaBump,
                ArrayCountCheck::None,
                DataInit::Zeroed,
                None,
            ),
        );
        let ir = probe_body(&hir);
        assert!(
            ir.contains(labels::LL_ARENA_FITS) && !ir.contains(labels::LL_ARENA_ROOM),
            "a small constant request uses the sum-against-end test — IR was:\n{ir}",
        );
        assert!(
            ir.contains("llvm.memset"),
            "a zeroed constant arena array is cleared — IR was:\n{ir}",
        );
        assert_eq!(
            heap_allocator_calls(&ir),
            Vec::<&str>::new(),
            "an arena array calls no heap allocator and no free — IR was:\n{ir}",
        );
    }

    /// A constant larger than any flagged sum can bound takes the size-safe
    /// test too: it simply misses the chunk and reaches the runtime.
    #[test]
    fn test_new_array_arena_huge_constant_count_uses_the_size_safe_fit_test() {
        let hir = arena_program(
            vec![],
            new_array(
                literal(HUGE_ELEMENT_COUNT),
                HirAllocStrategy::ArenaBump,
                ArrayCountCheck::None,
                DataInit::Unzeroed,
                None,
            ),
        );
        let ir = probe_body(&hir);
        assert!(
            ir.contains(labels::LL_ARENA_ROOM),
            "a request past the flagged bound compares against the room — IR was:\n{ir}",
        );
    }

    /// An arena block can be neither grown nor released, so a superseding arena
    /// array is refused rather than dropping the `realloc`.
    #[test]
    fn test_new_array_superseding_an_arena_block_is_refused() {
        let messages = refusal_messages(&superseding_program(
            HirAllocStrategy::ArenaBump,
            DataInit::Unzeroed,
        ));
        assert!(
            messages
                .iter()
                .any(|message| message.contains(msg::NEW_ARRAY_ARENA_CANNOT_GROW)),
            "an arena block cannot supersede a heap buffer — messages were:\n{messages:?}",
        );
    }
}
