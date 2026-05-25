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

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::values::{FunctionValue, PointerValue};
use inkwell::AddressSpace;

/// LLVM symbol for the `i64`-length `@llvm.memcpy.inline` intrinsic.
const INTR_MEMCPY_INLINE: &str = "llvm.memcpy.inline.p0.p0.i64";

/// Re-export of the canonical inline-memcpy threshold. Copies of up
/// to 64 bytes expand cleanly as 1–4 vector stores on x86-64 /
/// aarch64; past that LLVM's own heuristics favour the libc
/// `memcpy`, so emitting the inline intrinsic would actively
/// regress codegen quality. Source of truth lives in
/// [`axle_common::limits::MEMCPY_INLINE_MAX_BYTES`].
pub(in crate::hir_codegen) use axle_common::limits::MEMCPY_INLINE_MAX_BYTES;

/// Idempotently fetch / declare `@llvm.memcpy.inline.p0.p0.i64` on
/// the module.
fn intr_memcpy_inline<'ctx>(context: &'ctx Context, module: &Module<'ctx>) -> FunctionValue<'ctx> {
    if let Some(f) = module.get_function(INTR_MEMCPY_INLINE) {
        return f;
    }
    let ptr_ty = context.ptr_type(AddressSpace::default());
    let i64_ty = context.i64_type();
    let i1_ty = context.bool_type();
    let void_ty = context.void_type();
    let fn_ty = void_ty.fn_type(
        &[ptr_ty.into(), ptr_ty.into(), i64_ty.into(), i1_ty.into()],
        false,
    );
    module.add_function(INTR_MEMCPY_INLINE, fn_ty, None)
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
    let memcpy_fn = intr_memcpy_inline(cg.context, &cg.mcg.module);
    let len_v = cg.context.i64_type().const_int(len, false);
    let is_volatile = cg.context.bool_type().const_int(0, false);
    let site = cg.mcg.builder.build_call(
        memcpy_fn,
        &[dst.into(), src.into(), len_v.into(), is_volatile.into()],
        labels::LL_NOOP,
    )?;
    // Stamp `align(N)` on the two pointer args so LLVM's lowering
    // can widen the inlined load+store pair to a vector store. The
    // attribute is rejected for `align <= 1`, where the default ABI
    // alignment already applies.
    if align > 1 {
        let kind = Attribute::get_named_enum_kind_id("align");
        debug_assert!(kind != 0, "LLVM build does not expose `align`");
        if kind != 0 {
            let attr_dst = cg.context.create_enum_attribute(kind, align as u64);
            site.add_attribute(AttributeLoc::Param(0), attr_dst);
            let attr_src = cg.context.create_enum_attribute(kind, align as u64);
            site.add_attribute(AttributeLoc::Param(1), attr_src);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::context::Context;

    #[test]
    fn declaration_is_idempotent() {
        let context = Context::create();
        let module = context.create_module("memcpy_inline_test");
        let f1 = intr_memcpy_inline(&context, &module);
        let f2 = intr_memcpy_inline(&context, &module);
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
