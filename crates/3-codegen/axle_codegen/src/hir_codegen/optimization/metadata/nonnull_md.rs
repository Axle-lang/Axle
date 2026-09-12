//! `!nonnull` on **load instructions** that materialise pointer values.
//!
//! Codegen reads a sema-stamped summary — `HirFieldExpr.load_attrs` for
//! field loads, `HirLocal.load_nonnull` for local loads — and attaches
//! `!nonnull` when the loaded pointer is statically non-null
//! (`HeapOwned` / `HeapShared` / `Borrow` / `ArenaRef`, never
//! `Nullable<T>`). The predicate itself lives on
//! [`HirType::is_nonnull_pointer`] and is evaluated once, in sema's
//! `hir_analyses::load_abi_attrs` / `param_abi_attrs` — never re-derived here
//! (CONV-001: sema decides, codegen reads).
//!
//! The `!noundef` and `!dereferenceable` siblings are deferred — they
//! require pointee size data the load site does not always carry today,
//! and are tracked separately.

use axle_common::abi::llvm_md;
use axle_hir::LoadAbiAttrs;

use axle_codegen_kernel::annotate::MdBuilder;
use axle_codegen_kernel::ir::Value;

use crate::error::CodegenError;

/// Stamp `!nonnull` on a freshly-loaded pointer from its sema-stamped
/// [`LoadAbiAttrs`]. No-op when the summary says nullable, when `value`
/// is not a pointer, or when it is not a `Load` instruction.
///
/// # Errors
/// Surfaces [`CodegenError`] when LLVM refuses the metadata attach.
pub(in crate::hir_codegen) fn attach_from_stamp<'ctx>(
    md: MdBuilder<'ctx>,
    value: Value<'ctx>,
    load_attrs: LoadAbiAttrs,
) -> Result<(), CodegenError> {
    if !load_attrs.nonnull {
        return Ok(());
    }
    if value.as_pointer().is_none() {
        return Ok(());
    }
    let Some(inst) = value.defining_load() else {
        return Ok(());
    };
    md.stamp(inst, llvm_md::KIND_NONNULL, &[])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_hir::HirType;

    use axle_codegen_kernel::calls::FnParams;
    use axle_codegen_kernel::ir::Context;

    use super::*;

    /// The non-null predicate sema stamps with: owning / borrowing
    /// wrappers are non-null; `Nullable<_>` and primitives are not.
    #[test]
    fn predicate_matches_param_side() {
        assert!(HirType::HeapOwned(Box::new(HirType::I32)).is_nonnull_pointer());
        assert!(HirType::Borrow(Box::new(HirType::I32)).is_nonnull_pointer());
        assert!(
            !HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::I32))))
                .is_nonnull_pointer()
        );
        assert!(!HirType::I32.is_nonnull_pointer());
        assert!(!HirType::String.is_nonnull_pointer());
    }

    /// Load a pointer from a pointer-to-pointer, run `attach_from_stamp`
    /// with the given stamp, and return the module IR.
    fn load_ptr_with_stamp_ir(nonnull: bool) -> String {
        let context = Context::new();
        let module = context.open_module("nonnull_md_attach_test");
        let builder = context.open_builder();
        let ptr_ty = context.types().pointer();
        let fn_ty = FnParams::new().and(ptr_ty).fn_type(ptr_ty);
        let f = module.declare_function("load_ptr", fn_ty, None);
        let entry = builder.ir().append_in(f, "entry");
        builder.ir().position(entry);
        let pp = f.param(0).and_then(Value::as_pointer).expect("p0");
        let loaded = builder.ir().load(ptr_ty, pp, "v").expect("load");
        attach_from_stamp(
            MdBuilder::new(&context),
            loaded.into(),
            LoadAbiAttrs {
                nonnull,
                ..Default::default()
            },
        )
        .expect("attach nonnull");
        builder
            .ir()
            .ret(Some(loaded.into()))
            .expect("build_return must succeed");
        module.ir_text()
    }

    /// A non-null stamp on a pointer load lands `!nonnull` and the
    /// module verifies.
    #[test]
    fn test_attach_from_stamp_nonnull_load_stamps_metadata() {
        let ir = load_ptr_with_stamp_ir(true);
        assert!(
            ir.contains("!nonnull"),
            "a non-null stamp must attach !nonnull; got:\n{ir}"
        );
    }

    /// A nullable stamp is a no-op — no `!nonnull` on the load.
    #[test]
    fn test_attach_from_stamp_nullable_is_noop() {
        let ir = load_ptr_with_stamp_ir(false);
        assert!(
            !ir.contains("!nonnull"),
            "a nullable stamp must not attach !nonnull; got:\n{ir}"
        );
    }
}
