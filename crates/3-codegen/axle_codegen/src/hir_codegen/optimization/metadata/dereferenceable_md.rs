//! `!dereferenceable` metadata on loads that materialise a pointer to a
//! live, statically-sized object.
//!
//! Tells LLVM the loaded pointer is safe to read for at least `N` bytes,
//! so it may hoist / CSE / speculate loads through it (LICM) without
//! proving each access in-bounds itself. The sibling of the parameter
//! attribute in `optimization/attrs/param_attrs/dereferenceable.rs`,
//! applied to a *loaded* field pointer instead of a function argument.
//!
//! Soundness: `N` must never exceed the truly-live region — an
//! over-stated `N` is UB on a speculative read. The eligibility (an
//! `own` / `shared` / `borrow` / `arenaref` field of a sized user
//! class, `weak` excluded) is decided by sema
//! (`hir_analyses::load_abi_attrs`) and carried as the pointee class id
//! on [`axle_hir::LoadAbiAttrs::dereferenceable`]; the *size* `N` is
//! projected here from codegen's authoritative `TargetData` layout, so
//! the two can never drift on `N`.

use axle_common::abi::llvm_md;
use axle_common::IntKind;

use axle_codegen_kernel::annotate::MdBuilder;
use axle_codegen_kernel::ir::Value;

use crate::error::CodegenError;

/// Stamp `!dereferenceable !{ i64 n }` onto the load that produced
/// `value`. No-op when `value` is not a pointer-typed `Load`
/// instruction (the LLVM verifier rejects `!dereferenceable` on a
/// non-pointer load) or when `n == 0` (a zero-size pointee carries no
/// readable region to promise).
///
/// # Errors
/// Surfaces [`CodegenError`] when LLVM refuses the metadata attach.
pub(in crate::hir_codegen) fn attach<'ctx>(
    md: MdBuilder<'ctx>,
    value: Value<'ctx>,
    n: u64,
) -> Result<(), CodegenError> {
    if n == 0 {
        return Ok(());
    }
    if value.as_pointer().is_none() {
        return Ok(());
    }
    let Some(inst) = value.defining_load() else {
        return Ok(());
    };
    md.stamp(
        inst,
        llvm_md::KIND_DEREFERENCEABLE,
        &[md.int_operand(IntKind::I64, n)],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;

    use axle_codegen_kernel::calls::FnParams;
    use axle_codegen_kernel::ir::Context;

    use super::*;

    /// Load a pointer from a pointer-to-pointer, attach
    /// `!dereferenceable(n)`, and return the module IR.
    fn load_ptr_with_deref_ir(n: u64) -> String {
        let context = Context::new();
        let module = context.open_module("dereferenceable_md_test");
        let builder = context.open_builder();
        let ptr_ty = context.types().pointer();
        let fn_ty = FnParams::new().and(ptr_ty).fn_type(ptr_ty);
        let f = module.declare_function("load_ptr", fn_ty, None);
        let entry = builder.ir().append_in(f, "entry");
        builder.ir().position(entry);
        let pp = f.param(0).and_then(Value::as_pointer).expect("p0");
        let loaded = builder.ir().load(ptr_ty, pp, "v").expect("load");
        attach(MdBuilder::new(&context), loaded.into(), n).expect("attach dereferenceable");
        builder
            .ir()
            .ret(Some(loaded.into()))
            .expect("build_return must succeed");
        module.verify().expect("module must verify");
        module.ir_text()
    }

    /// A positive size stamps `!dereferenceable` on the pointer load and
    /// the module verifies.
    #[test]
    fn test_attach_positive_size_stamps_metadata() {
        let ir = load_ptr_with_deref_ir(16);
        assert!(
            ir.contains("!dereferenceable"),
            "a positive size must attach !dereferenceable; got:\n{ir}"
        );
    }

    /// A zero size is a no-op — no `!dereferenceable` on the load.
    #[test]
    fn test_attach_zero_size_is_noop() {
        let ir = load_ptr_with_deref_ir(0);
        assert!(
            !ir.contains("!dereferenceable"),
            "a zero size must not attach !dereferenceable; got:\n{ir}"
        );
    }

    /// `!dereferenceable` is only valid on a pointer load — a scalar
    /// (`i32`) load is skipped so the module still verifies.
    #[test]
    fn test_attach_non_pointer_load_is_noop() {
        let context = Context::new();
        let module = context.open_module("dereferenceable_md_scalar_test");
        let builder = context.open_builder();
        let i32_ty = context.types().int(IntBits::B32);
        let ptr_ty = context.types().pointer();
        let fn_ty = FnParams::new().and(ptr_ty).fn_type(i32_ty);
        let f = module.declare_function("load_i32", fn_ty, None);
        let entry = builder.ir().append_in(f, "entry");
        builder.ir().position(entry);
        let p = f.param(0).and_then(Value::as_pointer).expect("p0");
        let loaded = builder.ir().load(i32_ty, p, "v").expect("load");
        attach(MdBuilder::new(&context), loaded.into(), 4).expect("no-op attach");
        builder.ir().ret(Some(loaded.into())).expect("ret");
        let ir = module.ir_text();
        assert!(
            !ir.contains("!dereferenceable"),
            "a non-pointer load must be skipped; got:\n{ir}"
        );
        module.verify().expect("module must verify");
    }
}
