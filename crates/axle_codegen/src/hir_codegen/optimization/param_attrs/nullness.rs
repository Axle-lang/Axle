//! `nonnull` + `noundef` parameter attributes.
//!
//! Driven by audit items 3.2.1 + 3.2.8. The classification rule is
//! purely from the HIR-level [`HirType`]:
//!
//!   - `HeapOwned<T>` / `HeapShared<T>` / `Borrow<T>` / `ArenaRef<T>`
//!     — non-null by construction (Axle's ownership system rules out
//!     a null on these). Emits `nonnull` + `noundef`.
//!   - `Nullable<T>` — explicitly nullable; emit `noundef` only.
//!   - `String` — passed as a wide-pointer struct; `noundef` only.
//!   - Any other pointer-shaped lowering — conservative: `noundef`.
//!   - Non-pointer primitives — `noundef` (Axle params are always
//!     fully initialised by the caller).
//!
//! `dereferenceable(N)` is intentionally deferred to a follow-up:
//! it requires `size_of(T)` for every pointee type, which the audit
//! tracks separately as 3.2.2.

use axle_hir::{HirParameter, HirType};
use inkwell::attributes::AttributeLoc;
use inkwell::context::Context;
use inkwell::types::BasicTypeEnum;
use inkwell::values::FunctionValue;

/// Apply `nonnull` / `noundef` to every parameter that supports them.
/// No-op when the LLVM build doesn't expose either attribute kind id.
pub(crate) fn apply<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    params: &[HirParameter],
) {
    for (i, p) in params.iter().enumerate() {
        let Some(param_value) = llvm_fn.get_nth_param(i as u32) else {
            continue;
        };
        let is_ptr = matches!(param_value.get_type(), BasicTypeEnum::PointerType(_));

        if is_ptr && pointer_is_nonnull(&p.ty) {
            add_param_enum_attr(context, llvm_fn, i, "nonnull");
        }
        // `noundef` is universally safe: Axle parameters are fully
        // initialised at the call site (no `mem::uninitialized`
        // surface in the language), and `noundef` only forbids the
        // poison/undef bit-pattern, not null.
        add_param_enum_attr(context, llvm_fn, i, "noundef");
    }
}

/// `true` when the HIR type guarantees a non-null pointer at the LLVM
/// boundary. Mirrors the ownership rules: `HeapOwned`, `HeapShared`,
/// `Borrow`, `ArenaRef` cannot be null by construction; `Nullable<T>`
/// can.
fn pointer_is_nonnull(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(_, _)
    )
}

fn add_param_enum_attr<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    index: usize,
    name: &str,
) {
    let kind = inkwell::attributes::Attribute::get_named_enum_kind_id(name);
    if kind == 0 {
        return;
    }
    let attr = context.create_enum_attribute(kind, 0);
    llvm_fn.add_attribute(AttributeLoc::Param(index as u32), attr);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonnull_only_for_owning_pointer_types() {
        assert!(pointer_is_nonnull(&HirType::HeapOwned(Box::new(
            HirType::I32
        ))));
        assert!(pointer_is_nonnull(&HirType::HeapShared(Box::new(
            HirType::I32
        ))));
        assert!(pointer_is_nonnull(&HirType::Borrow(Box::new(HirType::I32))));
        assert!(pointer_is_nonnull(&HirType::ArenaRef(
            Box::new(HirType::I32),
            axle_hir::ArenaId::new(0)
        )));
    }

    #[test]
    fn nullable_pointer_is_not_nonnull() {
        let ty = HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::I32))));
        assert!(!pointer_is_nonnull(&ty));
    }

    #[test]
    fn primitive_types_are_not_nonnull() {
        assert!(!pointer_is_nonnull(&HirType::I32));
        assert!(!pointer_is_nonnull(&HirType::Bool));
        assert!(!pointer_is_nonnull(&HirType::String));
    }
}
