//! `@llvm.memset.inline` emission helper.
//!
//! The memset twin of [`super::memcpy_inline`]. Differs from regular
//! `@llvm.memset` on two counts:
//! - The length operand MUST be a compile-time constant.
//! - LLVM is required to inline the fill as a store sequence (or a wide
//!   vector store) — no libc `memset` call is emitted, even if the
//!   inliner's cost model would otherwise prefer the call form.
//!
//! Used for byte-replicable array fills whose total byte count folds to
//! a small literal (≤ [`crate::MEMCPY_INLINE_MAX_BYTES`]). Larger
//! constant sizes stay on the regular `build_memset` path so LLVM keeps
//! the choice between inline and libc call based on its own heuristic.

use crate::error::CodegenError;
use crate::hir_codegen::ctx::attr;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::values::{FunctionValue, IntValue, PointerValue};
use inkwell::AddressSpace;

/// LLVM symbol for the `i64`-length `@llvm.memset.inline` intrinsic —
/// the single source of the spelling is [`labels::LL_INTR_MEMSET_INLINE_I64`].
const INTR_MEMSET_INLINE: &str = labels::LL_INTR_MEMSET_INLINE_I64;

/// Idempotently fetch / declare `@llvm.memset.inline.p0.i64` on the
/// module. Signature: `void (ptr, i8, i64, i1)`.
fn intr_memset_inline<'ctx>(context: &'ctx Context, module: &Module<'ctx>) -> FunctionValue<'ctx> {
    if let Some(f) = module.get_function(INTR_MEMSET_INLINE) {
        return f;
    }
    let ptr_ty = context.ptr_type(AddressSpace::default());
    let i8_ty = context.i8_type();
    let i64_ty = context.i64_type();
    let i1_ty = context.bool_type();
    let void_ty = context.void_type();
    let fn_ty = void_ty.fn_type(
        &[ptr_ty.into(), i8_ty.into(), i64_ty.into(), i1_ty.into()],
        false,
    );
    module.add_function(INTR_MEMSET_INLINE, fn_ty, None)
}

/// Emit `call void @llvm.memset.inline(ptr align A %dst, i8 %val, i64 N,
/// i1 false)` at the builder's current position. The caller has already
/// verified `len <= MEMCPY_INLINE_MAX_BYTES`; `val` is the byte pattern
/// (an `i8`).
pub(in crate::hir_codegen) fn emit_memset_inline<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    dst: PointerValue<'ctx>,
    val: IntValue<'ctx>,
    len: u64,
    align: u32,
) -> Result<(), CodegenError> {
    let memset_fn = intr_memset_inline(cg.context, &cg.mcg.module);
    let len_v = cg.context.i64_type().const_int(len, false);
    let is_volatile = cg.context.bool_type().const_int(0, false);
    let site = cg.ir().call(
        memset_fn,
        &[dst.into(), val.into(), len_v.into(), is_volatile.into()],
        labels::LL_NOOP,
    )?;
    // Stamp `align(N)` on the destination pointer so LLVM's lowering can
    // widen the inlined stores to a vector store. Rejected for
    // `align <= 1`, where the default ABI alignment already applies.
    if align > 1 {
        let kind = Attribute::get_named_enum_kind_id(attr::names::PARAM_ALIGN);
        debug_assert!(kind != 0, "LLVM build does not expose `align`");
        if kind != 0 {
            let attr_dst = cg.context.create_enum_attribute(kind, align as u64);
            site.add_attribute(AttributeLoc::Param(0), attr_dst);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_codegen::{CodegenOptions, ProgramCodegen};
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::HirProgram;
    use inkwell::context::Context;

    /// Build a bare `ProgramCodegen` positioned in a fresh `void()`
    /// entry block, with one alloca'd pointer usable as the memset dst.
    fn cg_with_ptr<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> (ProgramCodegen<'ctx, 'hir>, PointerValue<'ctx>) {
        let cg = ProgramCodegen::new_with_opts(
            context,
            "memset_inline_emit_test",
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
        let entry = context.append_basic_block(f, "entry");
        cg.ir().position(entry);
        let i64_ty = context.i64_type();
        let dst = cg.ir().alloca_in_entry(i64_ty, "dst").expect("alloca dst");
        (cg, dst)
    }

    /// `align = 8` stamps `align 8` on the dst; the module verifies.
    #[test]
    fn align_above_one_is_attached_on_dst() {
        let context = Context::create();
        let hir = HirProgram::default();
        let (mut cg, dst) = cg_with_ptr(&context, &hir);
        let byte = context.i8_type().const_int(0, false);
        emit_memset_inline(&mut cg, dst, byte, 8, 8).expect("emit must succeed");
        cg.ir().ret(None).expect("terminate probe");
        let ir = cg.mcg.module.print_to_string().to_string();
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
        let context = Context::create();
        let module = context.create_module("memset_inline_test");
        let f1 = intr_memset_inline(&context, &module);
        let f2 = intr_memset_inline(&context, &module);
        assert_eq!(
            f1.as_global_value().get_name(),
            f2.as_global_value().get_name()
        );
    }
}
