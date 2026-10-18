//! `@llvm.memset.inline` emission helper — the memset twin of
//! [`super::memcpy_inline`], under the same contract.
//!
//! Used for byte-replicable array fills whose total byte count folds to a small
//! literal (≤ [`MEMCPY_INLINE_MAX_BYTES`](axle_common::limits::MEMCPY_INLINE_MAX_BYTES)).
//! Larger constant sizes stay on the regular `build_memset` path so LLVM keeps
//! the choice between inline and libc call based on its own heuristic.
//!
//! Entry: a destination pointer, a byte pattern, and a constant length the
//! caller has already held under the ceiling
//! (`aggregates::array::fill`). Unlike its memcpy twin there is one region
//! here, so no overlap obligation exists. Exit: the stores are emitted at the
//! builder's current position and no block boundary is crossed.

use axle_common::IntBits;

use axle_codegen_kernel::annotate::{self, ProvenAlignment};
use axle_codegen_kernel::calls::{CallArgs, FnParams};
use axle_codegen_kernel::ir::{Context, Function, Int, Pointer};
use axle_codegen_kernel::module::{self, Module};

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// LLVM symbol for the `i64`-length `@llvm.memset.inline` intrinsic —
/// the single source of the spelling is [`labels::LL_INTR_MEMSET_INLINE_I64`].
const INTR_MEMSET_INLINE: &str = labels::LL_INTR_MEMSET_INLINE_I64;

/// Idempotently fetch / declare `@llvm.memset.inline.p0.i64` on the
/// module. Signature: `void (ptr, i8, i64, i1)`.
///
/// # Errors
/// Surfaces the kernel's [`module::get_or_declare_fn`] drift error when the
/// intrinsic is already declared with a signature other than
/// `void(ptr, i8, i64, i1)`.
fn intr_memset_inline<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> Result<Function<'ctx>, CodegenError> {
    let ptr_ty = context.types().pointer();
    let i8_ty = context.types().int(IntBits::B8);
    let i64_ty = context.types().int(IntBits::B64);
    let i1_ty = context.types().bool();
    let signature = FnParams::new()
        .and(ptr_ty)
        .and(i8_ty)
        .and(i64_ty)
        .and(i1_ty)
        .fn_type_void(context.types());
    Ok(module::get_or_declare_fn(
        module,
        INTR_MEMSET_INLINE,
        signature,
    )?)
}

/// Emit `call void @llvm.memset.inline(ptr align A %dst, i8 %val, i64 N,
/// i1 false)` at the builder's current position. The caller has already
/// verified `len <= MEMCPY_INLINE_MAX_BYTES`; `val` is the byte pattern
/// (an `i8`), and `alignment` is the proof the array-element layout helper
/// minted for the destination, carried rather than re-minted.
pub(in crate::hir_codegen) fn emit_memset_inline<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    dst: Pointer<'ctx>,
    val: Int<'ctx>,
    len: u64,
    alignment: ProvenAlignment,
) -> Result<(), CodegenError> {
    let memset_fn = intr_memset_inline(cg.context, &cg.mcg.module)?;
    let len_v = cg
        .ir()
        .const_exact(cg.types().int(IntBits::B64), i128::from(len))?;
    let is_volatile = cg.const_bool(false);
    let site = cg.ir().call(
        memset_fn,
        &CallArgs::new()
            .and(dst)
            .and(val)
            .and(len_v)
            .and(is_volatile),
        labels::LL_NOOP,
    )?;
    // Stamp `align(N)` on the destination pointer so LLVM's lowering can
    // widen the inlined stores to a vector store. Rejected for
    // `align <= 1`, where the default ABI alignment already applies.
    if alignment.bytes() > 1 {
        annotate::apply_call_param_align(cg.types(), site, alignment, 0);
    }
    // An inlined `memset` writes memory like any other, so it invalidates what
    // was cached through it — the same duty `memset_buffer` carries for the
    // library form, discharged here because this one emits its own call.
    cg.invalidate_loads_through_buffer();
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::HirProgram;

    use axle_codegen_kernel::ir::Context;

    use super::*;
    use crate::hir_codegen::{CodegenOptions, ProgramCodegen};
    use axle_codegen_kernel::widths::SignFill;

    /// The element proof the emitter carries in production, minted here from a
    /// literal for the fixture below.
    fn claim(bytes: u32) -> ProvenAlignment {
        ProvenAlignment::claim(bytes).expect("a power of two is a claimable alignment")
    }

    /// Build a bare `ProgramCodegen` positioned in a fresh `void()`
    /// entry block, with one alloca'd pointer usable as the memset dst.
    fn cg_with_ptr<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> (ProgramCodegen<'ctx, 'hir>, Pointer<'ctx>) {
        let cg = ProgramCodegen::new_with_opts(
            context,
            "memset_inline_emit_test",
            StdlibMetadata::empty(),
            hir,
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed");
        let f = cg.mcg.module.declare_function(
            "probe",
            FnParams::new().fn_type_void(context.types()),
            None,
        );
        let entry = cg.ir().append_in(f, "entry");
        cg.ir().position(entry);
        let i64_ty = context.types().int(IntBits::B64);
        let dst = cg.ir().alloca_in_entry(i64_ty, "dst").expect("alloca dst");
        (cg, dst)
    }

    /// `align = 8` stamps `align 8` on the dst; the module verifies.
    #[test]
    fn align_above_one_is_attached_on_dst() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, dst) = cg_with_ptr(&context, &hir);
        let byte = context
            .types()
            .int(IntBits::B8)
            .const_bits(0, SignFill::Zeroed);
        emit_memset_inline(&mut cg, dst, byte, 8, claim(8)).expect("emit must succeed");
        cg.ir().ret(None).expect("terminate probe");
        let ir = cg.mcg.module.ir_text();
        assert!(
            ir.contains("llvm.memset.inline"),
            "the intrinsic call must be emitted; got:\n{ir}"
        );
        assert!(
            ir.contains("align 8"),
            "align 8 must be stamped on the dst; got:\n{ir}"
        );
        cg.mcg.module.verify().expect("module must verify");
    }

    #[test]
    fn declaration_is_idempotent() {
        let context = Context::new();
        let module = context.open_module("memset_inline_test");
        let f1 = intr_memset_inline(&context, &module).expect("declare memset.inline");
        let f2 = intr_memset_inline(&context, &module).expect("declare memset.inline");
        assert_eq!(f1.name(), f2.name());
    }
}
