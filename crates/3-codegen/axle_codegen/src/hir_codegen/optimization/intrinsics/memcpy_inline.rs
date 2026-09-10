//! `@llvm.memcpy.inline` emission helper.
//!
//! Differs from regular `@llvm.memcpy` on two counts:
//! - The length operand MUST be a compile-time constant.
//! - LLVM is required to inline the copy as a load+store sequence
//!   (or a vector store on wide enough targets) — no libc memcpy
//!   call is emitted, even if the inliner's cost model would
//!   otherwise prefer the call form.
//!
//! Used for array-slice copies whose total byte count folds to a
//! small literal (≤ [`MEMCPY_INLINE_MAX_BYTES`]). Larger constant
//! sizes stay on the regular `build_memcpy` path so LLVM keeps the
//! choice between inline and libc call based on its own heuristic.

use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::values::{FunctionValue, PointerValue};

use axle_codegen_kernel::annotate;
use axle_codegen_kernel::calls::{CallArgs, FnParams};
use axle_codegen_kernel::module;
use axle_codegen_kernel::types;

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// LLVM symbol for the `i64`-length `@llvm.memcpy.inline` intrinsic —
/// the single source of the spelling is [`labels::LL_INTR_MEMCPY_INLINE_I64`].
const INTR_MEMCPY_INLINE: &str = labels::LL_INTR_MEMCPY_INLINE_I64;

/// Idempotently fetch / declare `@llvm.memcpy.inline.p0.p0.i64` on
/// the module.
///
/// # Errors
/// Surfaces the kernel's [`module::get_or_declare_fn`] drift error when the
/// intrinsic is already declared with a signature other than
/// `void(ptr, ptr, i64, i1)`.
fn intr_memcpy_inline<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> Result<FunctionValue<'ctx>, CodegenError> {
    let ptr_ty = types::opaque_ptr_type(context);
    let i64_ty = context.i64_type();
    let i1_ty = context.bool_type();
    let signature = FnParams::new()
        .and(ptr_ty)
        .and(ptr_ty)
        .and(i64_ty)
        .and(i1_ty)
        .fn_type_void(context);
    Ok(module::get_or_declare_fn(
        module,
        INTR_MEMCPY_INLINE,
        signature,
    )?)
}

/// Emit `call void @llvm.memcpy.inline(ptr align A %dst, ptr align A
/// %src, i64 N, i1 false)` at the builder's current position. The
/// caller has already verified `len <= MEMCPY_INLINE_MAX_BYTES` and
/// that the dst / src buffers do not overlap.
pub(in crate::hir_codegen) fn emit_memcpy_inline<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    dst: PointerValue<'ctx>,
    src: PointerValue<'ctx>,
    len: u64,
    align: u32,
) -> Result<(), CodegenError> {
    let memcpy_fn = intr_memcpy_inline(cg.context, &cg.mcg.module)?;
    let len_v = cg
        .ir()
        .const_exact(cg.context.i64_type(), i128::from(len))?;
    let is_volatile = cg.ir().const_exact(cg.ir().bool_type(), 0)?;
    let site = cg.ir().call(
        memcpy_fn,
        &CallArgs::new()
            .and(dst)
            .and(src)
            .and(len_v)
            .and(is_volatile),
        labels::LL_NOOP,
    )?;
    // Stamp `align(N)` on the two pointer args so LLVM's lowering
    // can widen the inlined load+store pair to a vector store. The
    // attribute is rejected for `align <= 1`, where the default ABI
    // alignment already applies.
    if align > 1 {
        annotate::apply_call_param_align(cg.context, site, align as u64, 0)?;
        annotate::apply_call_param_align(cg.context, site, align as u64, 1)?;
    }
    // An inlined `memcpy` writes memory like any other, so it invalidates what
    // was cached through it — the same duty `memset_buffer` carries for the
    // library form, discharged here because this one emits its own call.
    cg.invalidate_loads_through_buffer();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_codegen::{CodegenOptions, ProgramCodegen};
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::HirProgram;
    use inkwell::context::Context;

    /// Build a bare `ProgramCodegen` with the builder positioned in a
    /// fresh `void()` function entry block, plus two alloca'd
    /// pointers usable as memcpy dst / src.
    fn cg_with_two_ptrs<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> (
        ProgramCodegen<'ctx, 'hir>,
        PointerValue<'ctx>,
        PointerValue<'ctx>,
    ) {
        let cg = ProgramCodegen::new_with_opts(
            context,
            "memcpy_inline_emit_test",
            StdlibMetadata::empty(),
            hir,
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed");
        let void_ty = context.void_type();
        let f = cg
            .mcg
            .module
            .add_function("probe", void_ty.fn_type(&[], false), None);
        let entry = cg.ir().append_in(f, "entry");
        cg.ir().position(entry);
        let i64_ty = context.i64_type();
        let dst = cg.ir().alloca_in_entry(i64_ty, "dst").expect("alloca dst");
        let src = cg.ir().alloca_in_entry(i64_ty, "src").expect("alloca src");
        (cg, dst, src)
    }

    /// `align = 8` stamps `align 8` on both pointer args; the module
    /// must still verify.
    #[test]
    fn align_above_one_is_attached_on_both_params() {
        let context = Context::create();
        let hir = HirProgram::default();
        let (mut cg, dst, src) = cg_with_two_ptrs(&context, &hir);
        emit_memcpy_inline(&mut cg, dst, src, 8, 8).expect("emit must succeed");
        cg.ir().ret(None).expect("terminate probe");
        let ir = cg.mcg.module.print_to_string().to_string();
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
        let context = Context::create();
        let hir = HirProgram::default();
        let (mut cg, dst, src) = cg_with_two_ptrs(&context, &hir);
        emit_memcpy_inline(&mut cg, dst, src, 4, 1).expect("emit must succeed");
        cg.ir().ret(None).expect("terminate probe");
        let ir = cg.mcg.module.print_to_string().to_string();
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
        let context = Context::create();
        let module = context.create_module("memcpy_inline_test");
        let f1 = intr_memcpy_inline(&context, &module).expect("declare memcpy.inline");
        let f2 = intr_memcpy_inline(&context, &module).expect("declare memcpy.inline");
        assert_eq!(
            f1.as_global_value().get_name(),
            f2.as_global_value().get_name()
        );
        // Module carries exactly one declaration.
        let mut count = 0;
        let mut it = module.get_first_function();
        while let Some(f) = it {
            if f.get_name().to_string_lossy() == INTR_MEMCPY_INLINE {
                count += 1;
            }
            it = f.get_next_function();
        }
        assert_eq!(count, 1);
    }
}
