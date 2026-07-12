//! `nonnull` + `noundef` + `noalias` return-position attributes —
//! lowering only.
//!
//! The `nonnull` / `noundef` half mirrors [`super::param_attrs::nullness`]
//! on the return slot. The fact is a pure projection of sema's
//! `HirType::is_nonnull_pointer` predicate — the same SSOT already read
//! for the `nonnull` *parameter* attribute and the `!nonnull` load
//! metadata — applied here to the function's `effective_return_type`. The
//! `noalias` half is a pure projection of sema's `returns_fresh_alloc`
//! stamp. Codegen derives no nullness or aliasing fact from the HIR shape
//! (CONV-001); it reads the predicates sema stamps.
//!
//! ## Why `nonnull` / `noundef` are sound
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
//! ## Why `noalias` is sound
//!
//! `noalias` on the return slot is the malloc-style contract: the
//! returned pointer is based on no pointer that existed before the call
//! and is not otherwise reachable to the caller. This rests on **two**
//! facts, not on the freshness proof alone:
//!
//! 1. **Fresh origin** — sema's `hir_passes::drop_insertion::returns_fresh`
//!    proves every return path (and the body tail) yields a freshly-minted
//!    `new T()` owned object. A move-through return (`return p;`), an
//!    interior projection (`return self.f;`), or any non-allocating path
//!    classifies `returns_fresh_alloc = false`, so it is never stamped.
//! 2. **No second channel** — the fresh object must not also be reachable
//!    through another caller-visible path. `returns_fresh` itself performs
//!    no escape check; the no-aliasing half is closed by Axle's ownership
//!    model: `own T` is **move-only** (a second owning store makes the
//!    `return x` a use-after-move error), E0513 forbids a borrow of the
//!    object escaping into a field / global / through a pointer, and E0707
//!    gates interior address-of (`&x`) behind `unsafe`. In safe Axle the
//!    fresh object therefore cannot acquire a second caller-reachable
//!    channel before it is returned.
//!
//! A wrong `noalias` would let LLVM assume no aliasing and reorder
//! illegally — a miscompile — so if any of those ownership invariants
//! were relaxed (first-class references, a weaker E0513), this stamp would
//! need a freshness-side "did not escape before return" check to stay
//! self-contained.
//!
//! Only user functions are stamped. Native (`@link_name`) declarations
//! are excluded by the call site: a foreign body's return-nullness /
//! freshness is the FFI author's contract, not a fact this pass should
//! assert (and `returns_fresh` leaves a bodyless native decl `false`).

use crate::hir_codegen::ctx::attr;
use axle_hir::HirType;
use inkwell::context::Context;
use inkwell::values::FunctionValue;

/// Stamp `nonnull` + `noundef` on the return slot when `effective_return`
/// is a non-null pointer wrapper, and `noalias` when sema proved the body
/// returns a freshly-minted owned allocation (`returns_fresh_alloc`).
/// No-op for every other return type (and when the LLVM build doesn't
/// expose the attribute kind id).
pub(in crate::hir_codegen) fn apply<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    effective_return: &HirType,
    returns_fresh_alloc: bool,
) {
    if effective_return.is_nonnull_pointer() {
        attr::api::add_return_enum(context, llvm_fn, attr::names::RET_NONNULL);
        attr::api::add_return_enum(context, llvm_fn, attr::names::RET_NOUNDEF);
    }
    // The returned pointer is a fresh allocation, unique to this call —
    // the malloc-style `noalias` contract. Gated on sema's freshness proof
    // (which excludes move-through / interior returns); the no-second-channel
    // half rests on Axle's move-only `own` + E0513 + E0707 (see module doc).
    if returns_fresh_alloc {
        attr::api::add_return_enum(context, llvm_fn, attr::names::RET_NOALIAS);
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

        apply(
            &context,
            f,
            &HirType::HeapOwned(Box::new(HirType::I64)),
            false,
        );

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

        apply(&context, f, &HirType::I64, false);

        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("nonnull") && !ir.contains("noundef"),
            "a plain integer return carries no nullness attribute; got:\n{ir}"
        );
    }

    /// A factory whose body sema proved returns a fresh allocation
    /// (`returns_fresh_alloc = true`) carries `noalias` alongside
    /// `nonnull` / `noundef`; the module verifies.
    #[test]
    fn fresh_alloc_return_gets_noalias() {
        let context = Context::create();
        let module = context.create_module("ret_noalias_test");
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = ptr_ty.fn_type(&[], false);
        let f = module.add_function("make_fresh", fn_ty, None);

        apply(
            &context,
            f,
            &HirType::HeapOwned(Box::new(HirType::I64)),
            true,
        );

        let ir = module.print_to_string().to_string();
        assert!(ir.contains("noalias"), "expected noalias; got:\n{ir}");
        assert!(ir.contains("nonnull"), "expected nonnull; got:\n{ir}");
        assert!(ir.contains("noundef"), "expected noundef; got:\n{ir}");
        module.verify().expect("module must verify");
    }

    /// A move-through return (`returns_fresh_alloc = false`) of a pointer
    /// keeps `nonnull` / `noundef` but must NOT carry `noalias` — the
    /// returned pointer may alias the caller's own storage, so a `noalias`
    /// stamp there would miscompile.
    #[test]
    fn move_through_pointer_return_omits_noalias() {
        let context = Context::create();
        let module = context.create_module("ret_move_through_test");
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = ptr_ty.fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("identity", fn_ty, None);

        apply(
            &context,
            f,
            &HirType::HeapOwned(Box::new(HirType::I64)),
            false,
        );

        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("noalias"),
            "a move-through pointer return must not carry noalias; got:\n{ir}"
        );
        assert!(ir.contains("nonnull"), "expected nonnull; got:\n{ir}");
        module.verify().expect("module must verify");
    }
}
