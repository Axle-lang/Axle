//! `@llvm.memcpy.inline` emission helper — one half of the inline-copy
//! contract [`super`] states.
//!
//! Used for array-slice copies whose byte count folds to a literal within
//! [`MEMCPY_INLINE_MAX_BYTES`](axle_common::limits::MEMCPY_INLINE_MAX_BYTES);
//! larger constants stay on the regular `memcpy_buffer` path, where LLVM chooses
//! between inline and libc call.
//!
//! # Entry invariants, and who holds them
//!
//! * **The byte count fits the ceiling.** Held by sema:
//!   `hir_passes::array_idioms::recognise::pick_bulk_mode` answers
//!   `ArrayBulkMode::RuntimeIntrinsic` past the ceiling, so an
//!   `Inline { bytes }` stamp is the check already made.
//! * **The two regions do not overlap.** Held by sema: it mints an `ArrayCopy`
//!   only when `receivers_provably_distinct` (`hir_passes::array_idioms`)
//!   proves the two buffers distinct allocations, and `loops::idiom` emits no
//!   copy when both sides resolve to one SSA pointer. Overlap is UB here as for
//!   plain `@llvm.memcpy`.

use axle_common::IntBits;

use axle_codegen_llvm_kernel::annotate::{self, ProvenAlignment};
use axle_codegen_llvm_kernel::calls::{CallArgs, FnParams};
use axle_codegen_llvm_kernel::ir::{Context, Function, Pointer};
use axle_codegen_llvm_kernel::module::{self, Module};

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

const INTR_MEMCPY_INLINE: &str = labels::LL_INTR_MEMCPY_INLINE_I64;

/// Fetch or declare `@llvm.memcpy.inline.p0.p0.i64` on the module.
///
/// # Errors
/// The kernel's [`module::get_or_declare_fn`] drift error when it is already
/// declared with a signature other than `void(ptr, ptr, i64, i1)`.
fn intr_memcpy_inline<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> Result<Function<'ctx>, CodegenError> {
    let ptr_ty = context.types().pointer();
    let i64_ty = context.types().int(IntBits::B64);
    let i1_ty = context.types().bool();
    let signature = FnParams::new()
        .and(ptr_ty)
        .and(ptr_ty)
        .and(i64_ty)
        .and(i1_ty)
        .fn_type_void(context.types());
    Ok(module::get_or_declare_fn(
        module,
        INTR_MEMCPY_INLINE,
        signature,
    )?)
}

/// Emit `call void @llvm.memcpy.inline(ptr align A %dst, ptr align A
/// %src, i64 N, i1 false)` at the builder's current position.
///
/// Both preconditions are the caller's; the module header says who holds each.
/// `alignment` is the proof the element layout minted, carried not re-minted.
pub(in crate::hir_codegen) fn emit_memcpy_inline<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    dst: Pointer<'ctx>,
    src: Pointer<'ctx>,
    len: u64,
    alignment: ProvenAlignment,
) -> Result<(), CodegenError> {
    let memcpy_fn = intr_memcpy_inline(cg.context, &cg.mcg.module)?;
    let len_v = cg
        .ir()
        .const_exact(cg.types().int(IntBits::B64), i128::from(len))?;
    let is_volatile = cg.const_bool(false);
    let site = cg.ir().call(
        memcpy_fn,
        &CallArgs::new()
            .and(dst)
            .and(src)
            .and(len_v)
            .and(is_volatile),
        labels::LL_NOOP,
    )?;
    // `align(N)` lets LLVM widen the inlined pair to a vector store; the
    // attribute is rejected at `align <= 1`, the ABI default.
    if alignment.bytes() > 1 {
        annotate::apply_call_param_align(cg.types(), site, alignment, 0);
        annotate::apply_call_param_align(cg.types(), site, alignment, 1);
    }
    // The same invalidation `memset_buffer` carries for the library form, owed
    // here because this form emits its own call.
    cg.invalidate_loads_through_buffer();
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::HirProgram;

    use axle_codegen_llvm_kernel::ir::Context;

    use super::*;
    use crate::hir_codegen::{CodegenOptions, ProgramCodegen};

    /// The element proof the emitter carries in production, minted here from a
    /// literal for the fixtures below.
    fn claim(bytes: u32) -> ProvenAlignment {
        ProvenAlignment::claim(bytes).expect("a power of two is a claimable alignment")
    }

    /// Build a bare `ProgramCodegen` with the builder positioned in a
    /// fresh `void()` function entry block, plus two alloca'd
    /// pointers usable as memcpy dst / src.
    fn cg_with_two_ptrs<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> (ProgramCodegen<'ctx, 'hir>, Pointer<'ctx>, Pointer<'ctx>) {
        let cg = ProgramCodegen::new_with_opts(
            context,
            "memcpy_inline_emit_test",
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
        let src = cg.ir().alloca_in_entry(i64_ty, "src").expect("alloca src");
        (cg, dst, src)
    }

    /// `align = 8` stamps `align 8` on both pointer args; the module
    /// must still verify.
    #[test]
    fn align_above_one_is_attached_on_both_params() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, dst, src) = cg_with_two_ptrs(&context, &hir);
        emit_memcpy_inline(&mut cg, dst, src, 8, claim(8)).expect("emit must succeed");
        cg.ir().ret(None).expect("terminate probe");
        let ir = cg.mcg.module.ir_text();
        let align_hits = ir.matches("align 8").count();
        assert!(
            align_hits >= 2,
            "align 8 must be stamped on both memcpy params; got:\n{ir}"
        );
        cg.mcg.module.verify().expect("module must verify");
    }

    /// `align = 1` is below the threshold: no `align` attribute is
    /// attached (the default ABI alignment already applies).
    #[test]
    fn align_of_one_attaches_no_attribute() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, dst, src) = cg_with_two_ptrs(&context, &hir);
        emit_memcpy_inline(&mut cg, dst, src, 4, claim(1)).expect("emit must succeed");
        cg.ir().ret(None).expect("terminate probe");
        let ir = cg.mcg.module.ir_text();
        // The memcpy.inline call must be present but carry no `align`
        // param attribute.
        assert!(
            ir.contains("llvm.memcpy.inline"),
            "the intrinsic call must be emitted; got:\n{ir}"
        );
        assert!(
            !ir.contains("align 1"),
            "align <= 1 must not stamp an align attribute; got:\n{ir}"
        );
        cg.mcg.module.verify().expect("module must verify");
    }

    #[test]
    fn declaration_is_idempotent() {
        let context = Context::new();
        let module = context.open_module("memcpy_inline_test");
        let f1 = intr_memcpy_inline(&context, &module).expect("declare memcpy.inline");
        let f2 = intr_memcpy_inline(&context, &module).expect("declare memcpy.inline");
        assert_eq!(f1.name(), f2.name());
        // Module carries exactly one declaration.
        let count = module
            .functions()
            .filter(|f| f.name() == INTR_MEMCPY_INLINE)
            .count();
        assert_eq!(count, 1);
    }
}
