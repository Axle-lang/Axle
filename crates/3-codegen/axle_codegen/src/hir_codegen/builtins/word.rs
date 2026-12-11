//! The word-access builtins (`axle_common::word_access`): a 16-, 32- or 64-bit
//! integer read out of, or written into, a byte buffer at a byte index.
//!
//! Arguments are the buffer, the byte index, the buffer's length — an
//! `ArrayLen` sema built and stamped, so the guard reads the length every
//! other guard on that buffer reads — and, for a store, the value, already the
//! word's width. The access itself is the kernel's door
//! (`axle_codegen_llvm_kernel::word`): a span guard for a checked row, an unaligned
//! load or store, and a byte swap when the row's order is not the target's.
//! The access carries the alias tag of the buffer's element — the bytes it
//! touches — which every other access to those bytes carries too, and which
//! keeps a word store from reaching an `i32` or `i64` field in the optimiser's
//! eyes.
//!
//! A row's guard is part of its identity: an unchecked row was either written
//! under `unsafe` or rewritten from a checked one by a sema pass that proved
//! the span, so the lowering never decides whether to check.

use axle_common::word::WordWidth;
use axle_common::word_access::{WordAccess, WordGuard, WordOp};
use axle_common::IntBits;
use axle_hir::HirExpr;

use axle_codegen_llvm_kernel::ir::{Int, Value};
use axle_codegen_llvm_kernel::module;
use axle_codegen_llvm_kernel::word::{ByteSwap, WordShape, WordSpan};

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::mem;
use crate::hir_codegen::mem::IndexGuard;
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
    let [buffer, index_arg, len_arg, rest @ ..] = args else {
        return Err(internal_err(msg::WORD_ACCESS_WITHOUT_ITS_OPERANDS));
    };
    let i64_ty = cg.types().int(IntBits::B64);
    let raw_index = cg.lower_int(index_arg)?;
    let index = cg.match_int_width(raw_index, i64_ty, index_arg.ty.scalar_signedness())?;
    let value = match access.op {
        WordOp::Get => None,
        WordOp::Set => {
            let stored = rest
                .first()
                .ok_or_else(|| internal_err(msg::WORD_ACCESS_WITHOUT_ITS_OPERANDS))?;
            Some(cg.lower_int(stored)?)
        }
    };
    let base = mem::receiver_base_ptr(cg, buffer, labels::LL_WORD_BASE)?;
    let span = match access.guard {
        WordGuard::Checked => {
            let len = cg.lower_int(len_arg)?;
            guard_span(cg, index, len, shape.width)?
        }
        WordGuard::Unchecked => WordSpan::assumed(index, UNCHECKED_SPAN),
    };
    let swap = byte_swap(cg, shape)?;
    let byte = buffer.ty.peel_indexable();
    match value {
        None => {
            let word = cg
                .ir()
                .load_word(base, span, shape.width, swap, labels::LL_WORD)?;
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
    let proof = mem::emit_bounds_trap(cg, IndexGuard::Condition { bad, index, len })?;
    Ok(WordSpan::guarded(proof))
}

/// The `llvm.bswap` the access needs on this target, declared on first use.
fn byte_swap<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    shape: WordShape,
) -> Result<Option<ByteSwap<'ctx>>, CodegenError> {
    let native = cg.abi_layout().byte_order();
    shape.swap(native, |width| {
        let symbol = module::int_intrinsic_symbol(labels::LL_INTR_BSWAP, width.bits());
        let signature = cg.ir().byte_swap_type(width);
        Ok(module::get_or_declare_fn(
            &cg.mcg.module,
            &symbol,
            signature,
        )?)
    })
}
