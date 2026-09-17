//! `T[count]` / `T[count](value)` orchestrator — dispatches on the
//! sema-stamped [`HirAllocStrategy`] to the matching emission path.
//!
//! The tier decision (stack / calloc / malloc / huge-alloc) is made in
//! sema by `axle_sema::hir_analyses::alloc_routing`; codegen matches the
//! stamped variant and emits the corresponding LLVM IR sequence.
//!
//! Entry: an [`ArrayRepeatPlan`] — every stamp the node carries, already read
//! out of its boolean spelling by [`InitialContent::from_uninit_ok`] and
//! [`BufferLayout::from_headered`], which are the only two places in this
//! folder that see one. Exit: the buffer pointer as an SSA value, allocated in
//! the stamped tier and filled (or deliberately not) per the plan.

use axle_hir::{HirAllocStrategy, HirExpr, MallocRuntimeCheck};

use axle_codegen_kernel::ir::Value;

use super::alloc::{malloc_array_buffer, try_calloc_buffer, try_stack_alloc_buffer};
use super::fill::fill_heap_buffer_with;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers::ExpectPointer;
use crate::hir_codegen::mem::ObjectHeaders;
use crate::hir_codegen::{array_storage, mem, read, ProgramCodegen};
use crate::labels;

/// Whether the fresh buffer's initial content is observable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) enum InitialContent {
    /// Some read can see it, so the fill is emitted.
    Filled,
    /// Sema's `uninit_alloc` pass proved the buffer is overwritten in full
    /// before any read, so nothing observes what the allocator left: no fill
    /// is emitted, and the fill `value` is never even lowered. The pass only
    /// concludes this when `value` is a side-effect-free zero-byte literal,
    /// which is what makes dropping its evaluation iso-semantic.
    OverwrittenBeforeRead,
}

impl InitialContent {
    /// The reading of sema's `uninit_ok` stamp — the single door where that
    /// boolean becomes a name, so no lowering below ever holds it as one.
    pub(in crate::hir_codegen) fn from_uninit_ok(uninit_ok: bool) -> Self {
        if uninit_ok {
            InitialContent::OverwrittenBeforeRead
        } else {
            InitialContent::Filled
        }
    }
}

/// How the fresh buffer is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) enum BufferLayout {
    /// Payload only. The owning `HeapOwned<T>` local is freed at `ptr`.
    Bare,
    /// A `[ capacity | length ]` header ahead of the payload, laid out exactly
    /// as `malloc<T>(n)` does, with the user pointer returned past it — so the
    /// slot's bounds check (`ptr - 8`) and free (`ptr - 16`) address the real
    /// allocation. Stamped where the buffer flows into a dynamic `T[]` slot.
    Headered,
}

impl BufferLayout {
    /// The reading of sema's `headered` stamp — the single door where that
    /// boolean becomes a name.
    pub(in crate::hir_codegen) fn from_headered(headered: bool) -> Self {
        if headered {
            BufferLayout::Headered
        } else {
            BufferLayout::Bare
        }
    }
}

/// Every sema stamp a `T[count]` / `T[count](value)` node carries, as one
/// named group.
///
/// The four answer one question between them — what the fresh buffer is, and
/// what is written into it — and they travel together through the
/// orchestrator and its headered twin, which is what makes them a named group
/// rather than four positionals (CONV-014). Two of them are yes/no facts, and
/// a `bool` in a positional slot says which answer was given without saying
/// which question was asked (CONV-015).
#[derive(Debug, Clone, Copy)]
pub(in crate::hir_codegen) struct ArrayRepeatPlan {
    /// The allocation tier `alloc_routing` finalised. Transcribed, never
    /// re-derived: the tier decides which deallocator the paired free calls,
    /// so a second opinion here frees a block the allocation did not take
    /// (CONV-001).
    pub strategy: HirAllocStrategy,
    /// The byte-replicable fill: `Some(b)` ⇒ one `memset` of `b`, `None` ⇒ the
    /// open-coded element loop over `value`. Stamped by `alloc_routing`
    /// alongside `strategy`, so the byte-replicability decision is taken once
    /// and read here rather than re-classified from the lowered value.
    pub fill_byte: Option<u8>,
    /// Whether the fill is emitted at all.
    pub content: InitialContent,
    /// Bare payload, or header-bearing.
    pub layout: BufferLayout,
}

/// `T[count]` / `T[count](value)` lowering. Reads the sema-finalised plan and
/// routes to the matching emitter.
pub(in crate::hir_codegen) fn array_repeat<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: &HirExpr,
    count: &HirExpr,
    plan: ArrayRepeatPlan,
) -> Result<Value<'ctx>, CodegenError> {
    let ArrayRepeatPlan {
        strategy,
        fill_byte,
        content,
        layout,
    } = plan;
    match layout {
        BufferLayout::Headered => return array_repeat_headered(cg, value, count, plan),
        BufferLayout::Bare => {}
    }
    // The element type is `value.ty` — the fill value's type *before*
    // storage widening, which is exactly what sema's `decide_array_repeat`
    // sized the tier with, so every byte extent below reads the same
    // `storage_size_bytes` sema routed on (CONV-001).
    let elem = &value.ty;
    let count_v = cg.lower_int(count)?;

    // An unobserved initial content short-circuits to a raw malloc/huge_alloc:
    // the user's loop is the real initialiser. The tier is still the
    // sema-stamped one (`HugeAlloc` ⇒ huge, otherwise libc).
    if content == InitialContent::OverwrittenBeforeRead {
        let buffer = malloc_array_buffer(cg, elem, count_v, strategy)?;
        return Ok(buffer.into());
    }

    // Fill value: lowered + widened to storage only on the paths that actually
    // consume it (every arm below this point does).
    let v_raw = cg.lower_expr(value)?;
    let v = array_storage::widen_to_storage(cg, v_raw, &value.ty)?;

    // `StackAlloca` and the memset arm of the malloc path consume the
    // sema-stamped fill byte; the loop arm consumes `v` when it is `None`.
    let fill_byte_v = fill_byte.map(|b| cg.ir().const_byte(b));

    match strategy {
        HirAllocStrategy::StackAlloca => {
            // Sema only stamps `StackAlloca` when the fill is
            // byte-replicable, so `fill_byte` is `Some` here; the error is
            // an internal-invariant guard, never a user-reachable path.
            let byte = fill_byte_v
                .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_STACK_ALLOCA_NON_REPLICABLE_FILL))?;
            let buffer = try_stack_alloc_buffer(cg, elem, count_v, byte)?
                .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_STACK_ALLOCA_FAILED))?;
            Ok(buffer.into())
        }
        HirAllocStrategy::LibcCalloc | HirAllocStrategy::HugeCalloc => {
            // The calloc tier is read off the stamped variant, not
            // re-derived from a recomputed size: a `HugeCalloc` buffer
            // is freed by `__axle_runtime_huge_free`, a `LibcCalloc`
            // buffer by `libc::free`, so the alloc must match (CONV-001).
            let buffer = try_calloc_buffer(cg, elem, count_v, strategy)?
                .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_CALLOC_FAILED))?;
            Ok(buffer.into())
        }
        HirAllocStrategy::LibcMalloc | HirAllocStrategy::HugeAlloc => {
            // Same reasoning as the calloc arm: transcribe the stamped
            // malloc tier (`HugeAlloc` ⇒ huge, freed by munmap;
            // `LibcMalloc` ⇒ libc, freed by `libc::free`).
            let buffer = malloc_array_buffer(cg, elem, count_v, strategy)?;
            fill_heap_buffer_with(cg, buffer, elem, count_v, v, fill_byte_v)?;
            Ok(buffer.into())
        }
        // ArrayRepeat does not produce SharedAlloc / ArenaBump /
        // StdlibFfiHandle today — sema would never stamp those on a
        // T[count] expression. Treat them as internal errors so a
        // regression is caught loudly rather than silently producing
        // the wrong tier.
        HirAllocStrategy::SharedAlloc
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::StdlibFfiHandle => {
            Err(internal_err(msg::ARRAY_REPEAT_UNEXPECTED_STRATEGY))
        }
    }
}

/// `T[N]` / `T[N](v)` that flows into a dynamic `T[]` slot: allocate a
/// header-bearing buffer through the shared `malloc<T>(n)` path (so the
/// `[capacity|length]` header and the user-pointer offset are laid out
/// in one place, CONV-006), then fill it exactly as the plain heap
/// `ArrayRepeat` would. `plan.strategy` is the sema-stamped libc-heap tier
/// (`decide_array_repeat` forces `LibcMalloc` for a headered buffer, so
/// the paired `FreeArray` / `DropArray` releases it via `libc::free`).
fn array_repeat_headered<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: &HirExpr,
    count: &HirExpr,
    plan: ArrayRepeatPlan,
) -> Result<Value<'ctx>, CodegenError> {
    let ArrayRepeatPlan {
        strategy,
        fill_byte,
        content,
        // This function *is* the `Headered` arm, so the field that routed the
        // call here has nothing left to decide.
        layout: _,
    } = plan;
    let zero_fill = fill_byte == Some(0);
    // `malloc_array` guards a negative count itself; the guard goes when sema
    // proved the count non-negative. Read off the recorded interval, not off the
    // count's shape: a literal is the narrowest way to be non-negative, and asking
    // the expression re-derives a fact sema already holds (CONV-001). A count of
    // `0` is a valid header-only allocation, so the floor is `>= 0`.
    let runtime_check = if read::program::count_is_nonneg(cg, count.id) {
        MallocRuntimeCheck::None
    } else {
        MallocRuntimeCheck::RequireNonNegative
    };
    // Zero the payload only when a zero fill is actually wanted: a buffer a
    // following loop fully overwrites observes nothing, so zeroing it would be
    // dead work.
    let zero_data = zero_fill && content == InitialContent::Filled;
    let buffer = mem::malloc_array(
        cg,
        &value.ty,
        count,
        strategy,
        runtime_check,
        zero_data,
        None,
    )?;
    // An unobserved initial content skips the fill (the loop initialises it);
    // a zero fill was already handled by `zero_data`. Only a non-zero fill
    // remains.
    if content == InitialContent::OverwrittenBeforeRead || zero_fill {
        return Ok(buffer);
    }
    let buffer_ptr = buffer.expect_pointer("array_repeat_headered")?;
    // Fill exactly the slots `malloc_array` allocated by reading the count
    // back from the buffer's `[capacity|length]` header — never by lowering
    // `count` a second time. `count` may carry a side effect (`[v; getN()]`):
    // a second evaluation could observe a larger value than the allocation
    // sized the buffer for and overrun it. The header length is the i64
    // element count `malloc_array_core` stored at `ARRAY_LEN_OFFSET`.
    let len_slot = cg
        .ir()
        .array_len_field(buffer_ptr, labels::LL_ARR_HDR_LEN_GEP)?;
    let count_v = cg.ir().load_int_at(len_slot, labels::LL_ARR_HDR_LEN_LOAD)?;
    let v_raw = cg.lower_expr(value)?;
    let v = array_storage::widen_to_storage(cg, v_raw, &value.ty)?;
    let fill_byte_v = fill_byte.map(|b| cg.ir().const_byte(b));
    fill_heap_buffer_with(cg, buffer_ptr, &value.ty, count_v, v, fill_byte_v)?;
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one door where sema's `uninit_ok` becomes a name, in both
    /// directions. `true` is the *permissive* answer — it drops the fill — so
    /// reading it backwards emits nothing where the buffer is observed, and
    /// every element of a `T[n](v)` is whatever the allocator left.
    #[test]
    fn test_initial_content_reads_the_uninit_ok_stamp_in_both_directions() {
        assert_eq!(
            InitialContent::from_uninit_ok(true),
            InitialContent::OverwrittenBeforeRead
        );
        assert_eq!(
            InitialContent::from_uninit_ok(false),
            InitialContent::Filled
        );
    }

    /// The same for `headered`. `true` lays the `[ capacity | length ]` prefix
    /// down and returns the user pointer past it, so the slot's bounds check
    /// (`ptr - 8`) and its free (`ptr - 16`) address the real allocation —
    /// read backwards, the free is handed an address 16 bytes into a block.
    #[test]
    fn test_buffer_layout_reads_the_headered_stamp_in_both_directions() {
        assert_eq!(BufferLayout::from_headered(true), BufferLayout::Headered);
        assert_eq!(BufferLayout::from_headered(false), BufferLayout::Bare);
    }
}
