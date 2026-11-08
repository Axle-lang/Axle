//! `T[count]` / `T[count](value)` orchestrator: dispatches on the sema-stamped
//! [`HirAllocStrategy`] to the matching emission path. Sema's `alloc_routing`
//! makes the tier decision (stack / calloc / malloc / huge-alloc); codegen
//! transcribes it.
//!
//! Entry: an [`ArrayRepeatPlan`], every stamp the node carries, with its boolean
//! stamps already named by [`InitialContent::from_uninit_ok`] and
//! [`BufferLayout::from_headered`], the only two places in this folder that see
//! them. Exit: the buffer pointer as an SSA value, allocated in the stamped tier
//! and filled (or deliberately not) per the plan.

use axle_hir::{ArrayCountCheck, DataInit, HirAllocStrategy, HirExpr};

use axle_codegen_kernel::ir::Value;

use super::alloc::{new_array_buffer, try_calloc_buffer, try_stack_alloc_buffer};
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
    /// Sema's `uninit_alloc` pass proved the buffer is overwritten in full before
    /// any read: no fill is emitted and the fill `value` is never lowered. The
    /// pass concludes this only for a side-effect-free zero-byte literal, which
    /// is what makes dropping its evaluation safe.
    OverwrittenBeforeRead,
}

impl InitialContent {
    /// The single door where sema's `uninit_ok` boolean becomes a name.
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
    /// Payload only; the owning `HeapOwned<T>` local is freed at `ptr`.
    Bare,
    /// A `[ capacity | length ]` header ahead of the payload, laid out as
    /// `new T[n]` does, with the user pointer returned past it so the slot's
    /// bounds check (`ptr - 8`) and free (`ptr - 16`) address the real
    /// allocation. Stamped where the buffer flows into a dynamic `T[]` slot.
    Headered,
}

impl BufferLayout {
    /// The single door where sema's `headered` boolean becomes a name.
    pub(in crate::hir_codegen) fn from_headered(headered: bool) -> Self {
        if headered {
            BufferLayout::Headered
        } else {
            BufferLayout::Bare
        }
    }
}

/// Every sema stamp a `T[count]` / `T[count](value)` node carries. The four
/// answer one question between them (what the fresh buffer is and what is
/// written into it) and travel together through the orchestrator and its
/// headered twin; two of them are yes/no facts kept as enums so no positional
/// `bool` hides the question.
#[derive(Debug, Clone, Copy)]
pub(in crate::hir_codegen) struct ArrayRepeatPlan {
    /// The allocation tier `alloc_routing` finalised. It decides which
    /// deallocator the paired free calls, so a second opinion here would free a
    /// block the allocation did not take.
    pub strategy: HirAllocStrategy,
    /// The byte-replicable fill: `Some(b)` is one `memset` of `b`, `None` the
    /// element loop over `value`. Stamped with `strategy`, so the decision is
    /// taken once.
    pub fill_byte: Option<u8>,
    /// Whether the fill is emitted at all.
    pub content: InitialContent,
    /// Bare payload, or header-bearing.
    pub layout: BufferLayout,
}

/// `T[count]` / `T[count](value)`: routes the sema-finalised plan to the
/// matching emitter.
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
    // `value.ty` is the type before storage widening, which `decide_array_repeat`
    // sized the tier with, so every extent below matches the routing.
    let elem = &value.ty;
    let count_v = cg.lower_int(count)?;

    // The user's loop is the real initialiser; the tier is the stamped one.
    if content == InitialContent::OverwrittenBeforeRead {
        let buffer = new_array_buffer(cg, elem, count_v, strategy)?;
        return Ok(buffer.into());
    }

    // Lowered only here: every arm below consumes it.
    let v_raw = cg.lower_expr(value)?;
    let v = array_storage::widen_to_storage(cg, v_raw, &value.ty)?;

    let fill_byte_v = fill_byte.map(|b| cg.ir().const_byte(b));

    match strategy {
        HirAllocStrategy::StackAlloca => {
            // Sema stamps `StackAlloca` only for a byte-replicable fill.
            let byte = fill_byte_v
                .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_STACK_ALLOCA_NON_REPLICABLE_FILL))?;
            let buffer = try_stack_alloc_buffer(cg, elem, count_v, byte)?
                .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_STACK_ALLOCA_FAILED))?;
            Ok(buffer.into())
        }
        HirAllocStrategy::LibcCalloc | HirAllocStrategy::HugeCalloc => {
            // The stamped variant picks the allocator its paired free expects.
            let buffer = try_calloc_buffer(cg, elem, count_v, strategy)?
                .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_CALLOC_FAILED))?;
            Ok(buffer.into())
        }
        HirAllocStrategy::LibcMalloc | HirAllocStrategy::HugeAlloc => {
            let buffer = new_array_buffer(cg, elem, count_v, strategy)?;
            fill_heap_buffer_with(cg, buffer, elem, count_v, v, fill_byte_v)?;
            Ok(buffer.into())
        }
        // Sema never stamps these on a `T[count]` expression.
        HirAllocStrategy::SharedAlloc
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::StdlibFfiHandle => {
            Err(internal_err(msg::ARRAY_REPEAT_UNEXPECTED_STRATEGY))
        }
    }
}

/// `T[N]` / `T[N](v)` flowing into a dynamic `T[]` slot: a header-bearing buffer
/// from the shared `new T[n]` path (so the header and user-pointer offset
/// are laid out in one place), filled as the plain heap `ArrayRepeat` would.
/// `plan.strategy` is `LibcMalloc` (`decide_array_repeat` forces it for a
/// headered buffer), so the paired `FreeArray` / `DropArray` releases it via
/// `libc::free`.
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
        layout: _,
    } = plan;
    let zero_fill = fill_byte == Some(0);
    // The negative-count guard goes when sema proved the interval non-negative;
    // `0` is a valid header-only allocation.
    let runtime_check = if read::program::count_is_nonneg(cg, count.id) {
        ArrayCountCheck::None
    } else {
        ArrayCountCheck::RequireNonNegative
    };
    // A buffer a following loop fully overwrites needs no zeroing.
    let init = if zero_fill && content == InitialContent::Filled {
        DataInit::Zeroed
    } else {
        DataInit::Uninitialised
    };
    let buffer = mem::new_array(cg, &value.ty, count, strategy, runtime_check, init, None)?;
    // A zero fill was handled by `init`; only a non-zero fill remains.
    if content == InitialContent::OverwrittenBeforeRead || zero_fill {
        return Ok(buffer);
    }
    let buffer_ptr = buffer.expect_pointer("array_repeat_headered")?;
    // The count is read back from the header, never re-lowered: it may carry a
    // side effect (`[v; getN()]`) and could differ from what was allocated.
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

    /// `true` is the *permissive* `uninit_ok` answer (it drops the fill), so
    /// reading it backwards would leave an observed buffer as the allocator
    /// left it.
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

    /// `true` lays the `[ capacity | length ]` prefix down; read backwards, the
    /// free would be handed an address 16 bytes into a block.
    #[test]
    fn test_buffer_layout_reads_the_headered_stamp_in_both_directions() {
        assert_eq!(BufferLayout::from_headered(true), BufferLayout::Headered);
        assert_eq!(BufferLayout::from_headered(false), BufferLayout::Bare);
    }
}
