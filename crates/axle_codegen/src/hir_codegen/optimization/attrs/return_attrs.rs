//! `nonnull` + `noundef` return-position attributes — lowering only.
//!
//! The mirror of [`super::param_attrs::nullness`] on the return slot.
//! The fact is a pure projection of sema's `HirType::is_nonnull_pointer`
//! predicate — the same SSOT already read for the `nonnull` *parameter*
//! attribute and the `!nonnull` load metadata — applied here to the
//! function's `effective_return_type`. Codegen derives no nullness fact
//! from the HIR shape (CONV-001); it reads the predicate sema stamps.
//!
//! ## Why it is sound
//!
//! A function whose effective return type is one of the five
//! owning/borrowing pointer wrappers (`own` / `shared` / `weak` /
//! `borrow` / `arenaref` `<T>`) never returns null: an out-of-memory
//! `new` raises a catchable exception (it unwinds, it does not return a
//! null pointer), and an "absent" value is typed `Nullable<T>` — for
//! which `is_nonnull_pointer` is `false`, so no attribute is stamped.
//! `noundef` holds for the same reason every parameter carries it: Axle
//! exposes no uninitialised / `poison` value.
//!
//! Only user functions are stamped. Native (`@link_name`) declarations
//! are excluded by the call site: a foreign body's return-nullness is
//! the FFI author's contract, not a fact this pass should assert.

use crate::hir_codegen::ctx::attr;
use axle_hir::HirType;
use inkwell::context::Context;
use inkwell::values::FunctionValue;

/// Stamp `nonnull` + `noundef` on the return slot when `effective_return`
/// is a non-null pointer wrapper. No-op for every other return type (and
/// when the LLVM build doesn't expose the attribute kind id).
pub(in crate::hir_codegen) fn apply<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    effective_return: &HirType,
) {
    if effective_return.is_nonnull_pointer() {
        attr::api::add_return_enum(context, llvm_fn, attr::names::RET_NONNULL);
        attr::api::add_return_enum(context, llvm_fn, attr::names::RET_NOUNDEF);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::context::Context;
    use inkwell::AddressSpace;

    /// A fn returning `own<T>` (a non-null pointer wrapper) gets both
    /// `nonnull` and `noundef` on its return slot; the module verifies.
    #[test]
    fn nonnull_pointer_return_gets_nonnull_and_noundef() {
        let context = Context::create();
        let module = context.create_module("ret_nonnull_test");
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = ptr_ty.fn_type(&[], false);
        let f = module.add_function("make", fn_ty, None);

        apply(&context, f, &HirType::HeapOwned(Box::new(HirType::I64)));

        let ir = module.print_to_string().to_string();
        assert!(ir.contains("nonnull"), "expected nonnull; got:\n{ir}");
        assert!(ir.contains("noundef"), "expected noundef; got:\n{ir}");
        module.verify().expect("module must verify");
    }

    /// A non-pointer (or nullable) return type stamps nothing.
    #[test]
    fn non_pointer_return_gets_no_attribute() {
        let context = Context::create();
        let module = context.create_module("ret_plain_test");
        let i64_ty = context.i64_type();
        let fn_ty = i64_ty.fn_type(&[], false);
        let f = module.add_function("count", fn_ty, None);

        apply(&context, f, &HirType::I64);

        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("nonnull") && !ir.contains("noundef"),
            "a plain integer return carries no nullness attribute; got:\n{ir}"
        );
    }
}
