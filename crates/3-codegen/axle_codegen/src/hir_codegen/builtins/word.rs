//! The word-access builtins (`axle_common::word_access`): a 16-, 32- or 64-bit
//! integer read out of, or written into, a byte buffer at a byte index.
//!
//! Arguments are the buffer, the byte index, the buffer's length — an
//! `ArrayLen` sema built and stamped, so the guard reads the length every
//! other guard on that buffer reads — and, for a store, the value, already the
//! word's width. The access itself is the kernel's door
//! (`axle_codegen_kernel::word`): a span guard for a checked row, an unaligned
//! load or store, and a byte swap when the row's order is not the target's.
//! The access carries the alias tag of the buffer's element — the bytes it
//! touches — which every other access to those bytes carries too, and which
//! keeps a word store from reaching an `i32` or `i64` field in the optimiser's
//! eyes.
//!
//! A row's guard is part of its identity: an unchecked row was either written
//! under `unsafe` or rewritten from a checked one by a sema pass that proved
//! the span, so the lowering never decides whether to check (CONV-001).

use axle_common::abi::symbol;
use axle_common::word_access::{WordAccess, WordGuard, WordOp, WordWidth};
use axle_common::IntBits;
use axle_hir::HirExpr;

use axle_codegen_kernel::bounds::{GuardAbort, GuardLabels, SplitLabels};
use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::ir::{Function, Int, Value};
use axle_codegen_kernel::module;
use axle_codegen_kernel::word::{WordShape, WordSpan};

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::hir_codegen::mem;
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::labels;

/// Why an unchecked row's span is in range.
const UNCHECKED_SPAN: &str =
    "an unchecked word access: the caller's `unsafe` assertion, or a span sema proved";

/// Lower one word access, as its builtin's row describes it.
///
/// The index and the stored value are evaluated before the buffer is read: a
/// call among them may reassign the buffer's place, and the access must go
/// through the buffer that place holds once the arguments are evaluated, as it
/// would for a call to a function taking them.
pub(super) fn lower_word<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    access: WordAccess,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let shape = WordShape {
        width: access.width,
        order: access.order,
    };
    let i64_ty = cg.types().int(IntBits::B64);
    let raw_index = cg.lower_int(&args[1])?;
    let index = cg.match_int_width(raw_index, i64_ty, args[1].ty.scalar_signedness())?;
    let value = match access.op {
        WordOp::Get => None,
        WordOp::Set => Some(cg.lower_int(&args[3])?),
    };
    let base = mem::receiver_base_ptr(cg, &args[0], labels::LL_WORD_BASE)?;
    let span = match access.guard {
        WordGuard::Checked => {
            let len = cg.lower_int(&args[2])?;
            guard_span(cg, index, len, shape.width)?
        }
        WordGuard::Unchecked => WordSpan::assumed(index, UNCHECKED_SPAN),
    };
    let swap = byte_swap(cg, shape)?;
    let byte = args[0].ty.peel_indexable();
    match value {
        None => {
            let word = cg
                .ir()
                .load_word(base, span, shape, swap, labels::LL_WORD)?;
            if let Some(byte) = byte {
                cg.mcg.tbaa.attach_byte_buffer_word(word.access, byte)?;
            }
            Ok(word.value.into())
        }
        Some(value) => {
            let store = cg
                .ir()
                .store_word(base, span, value, swap, labels::LL_WORD)?;
            if let Some(byte) = byte {
                cg.mcg.tbaa.attach_byte_buffer_word(store, byte)?;
            }
            // The bytes under every cached element and field load of the
            // buffer may have moved; its address has not.
            cg.invalidate_loads_through_buffer();
            Ok(cg.unit_placeholder())
        }
    }
}

/// Trap unless the word's bytes lie in `[0, len)`, reporting the index against
/// the length as an element guard does.
fn guard_span<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    index: Int<'ctx>,
    len: Int<'ctx>,
    width: WordWidth,
) -> Result<WordSpan<'ctx>, CodegenError> {
    let bad = cg
        .ir()
        .word_out_of_range(index, len, width, labels::LL_WORD_SPAN)?;
    let panic_fn = cg.declare_runtime(symbol::PANIC_OOB)?;
    let emitted = cg.ir().guard_condition(
        index,
        bad,
        GuardLabels {
            compare: labels::LL_IDX_BOUNDS_CMP,
            split: SplitLabels {
                abort_block: labels::LL_IDX_BOUNDS_PANIC,
                ok_block: labels::LL_IDX_BOUNDS_OK,
            },
            abort_call: labels::LL_IDX_BOUNDS_CALL,
        },
        GuardAbort {
            panic_fn,
            args: &CallArgs::new().and(index).and(len),
        },
    )?;
    if let Some(branch) = emitted.branch {
        branch_weights::attach(cg.md(), branch, BranchProfile::RuntimeErrorGuard)?;
    }
    Ok(WordSpan::guarded(&emitted.proof))
}

/// The declared `llvm.bswap` of the word's width when its order is not the
/// target's, else `None`.
fn byte_swap<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    shape: WordShape,
) -> Result<Option<Function<'ctx>>, CodegenError> {
    if !shape.swaps_on(cg.abi_layout().byte_order()) {
        return Ok(None);
    }
    let symbol = module::int_intrinsic_symbol(labels::LL_INTR_BSWAP, shape.width.bits());
    let signature = cg.ir().byte_swap_type(shape.width);
    Ok(Some(module::get_or_declare_fn(
        &cg.mcg.module,
        &symbol,
        signature,
    )?))
}
