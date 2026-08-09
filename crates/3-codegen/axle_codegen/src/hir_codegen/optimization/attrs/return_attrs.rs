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
//! ## Exception-unwind exclusion (`may_throw`)
//!
//! A `may_throw` function returns `undef` on its exception-unwind path:
//! the checked-polling model has no landingpad, so
//! [`super::super::super::exceptions::unwind::emit_unwind_terminator`]
//! terminates that edge with `ret undef` and the caller re-checks
//! `axle_has_exception()` instead of consulting the value. `noundef` on
//! such a function's return slot is therefore a contract its **own** body
//! breaks, and LLVM (at `-O1`+) is entitled to treat reaching that
//! `ret undef` as UB and delete everything control-dependent on it —
//! including the caller's catch dispatch. So `nonnull` / `noundef` are
//! gated on `!may_throw` (a fact sema already stamps). `noalias` is
//! unaffected: an `undef` return value aliases nothing, so the malloc-style
//! contract is not broken on the unwind edge.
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

use crate::hir_codegen::ProgramCodegen;
use axle_codegen_kernel::{apply_return_attr, apply_return_dereferenceable, AttrKind};
use axle_hir::{HirFunction, HirType};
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
    may_throw: bool,
) {
    // A `may_throw` function terminates its unwind edge with `ret undef`
    // (the checked-polling exception model — see module doc), so `noundef`
    // on its return slot is a promise its own body breaks and would let
    // LLVM prune the caller's catch dispatch. Stamp nullness only when the
    // function cannot throw. `noalias` (below) is left untouched: an
    // `undef` return aliases nothing.
    if effective_return.is_nonnull_pointer() && !may_throw {
        apply_return_attr(context, llvm_fn, AttrKind::Nonnull);
        apply_return_attr(context, llvm_fn, AttrKind::Noundef);
    }
    // The returned pointer is a fresh allocation, unique to this call —
    // the malloc-style `noalias` contract. Gated on sema's freshness proof
    // (which excludes move-through / interior returns); the no-second-channel
    // half rests on Axle's move-only `own` + E0513 + E0707 (see module doc).
    if returns_fresh_alloc {
        apply_return_attr(context, llvm_fn, AttrKind::Noalias);
    }
}

/// Stamp `dereferenceable(size_of(pointee))` on the return slot when the
/// function hands back a non-null pointer to a sized, live user class.
///
/// The result-slot half of the projection
/// [`super::param_attrs::dereferenceable`] makes on the parameter slots,
/// resting on the same two facts and the same filter: the pointee is a
/// resolvable user class of statically-known size, and the wrapper
/// guarantees its payload is live for the caller (`own` / `shared` /
/// `borrow` / `arenaref`). `weak<T>` is excluded there and excluded here
/// — its payload may already have been freed, so its bytes are not
/// guaranteed readable. The byte count is read off the kernel's
/// `AbiLayout`, never estimated.
///
/// The gain is at the *caller*: a factory's result becomes a pointer
/// LLVM may speculate loads through, so a field read after a `new` can
/// be hoisted out of a loop or a branch instead of staying pinned
/// behind it.
///
/// # Which way "conservative" runs
///
/// Omitting the attribute costs that hoisting. Over-stating `N` is
/// undefined behaviour on the first speculative load past the end of the
/// object, so nothing but the layout oracle may supply it, and a pointee
/// this codegen cannot resolve to a struct stamps nothing.
///
/// Gated on `!may_throw` for the reason the module documents for
/// `noundef`: a throwing function terminates its unwind edge with
/// `ret undef`, and a readability promise about a value the body itself
/// leaves undefined is a contract the function breaks on its own.
pub(in crate::hir_codegen) fn apply_dereferenceable<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    llvm_fn: FunctionValue<'ctx>,
    effective_return: &HirType,
    f: &HirFunction,
) {
    if f.may_throw || !effective_return.is_nonnull_pointer() {
        return;
    }
    let class_id = match effective_return {
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::Borrow(_)
        | HirType::ArenaRef(_, _) => effective_return.peel_class_id(),
        _ => None,
    };
    let Some(class_id) = class_id else {
        return;
    };
    let Ok(st) = cg.resolve_struct_type(class_id) else {
        return;
    };
    let n = cg.abi_layout().abi_size(&st);
    if n > 0 {
        apply_return_dereferenceable(cg.context, llvm_fn, n);
    }
}

#[cfg(test)]
mod dereferenceable_tests {
    use super::*;
    use crate::hir_codegen::{CodegenOptions, ProgramCodegen};
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::{HirProgram, TypeId};
    use inkwell::context::Context;
    use inkwell::AddressSpace;

    /// The class whose layout the assertions below read: two `i64`
    /// fields, so `abi_size` is a value a substring search can pin (16)
    /// rather than whatever the target happens to make of an empty
    /// struct.
    const CLASS_ID: TypeId = TypeId::new(3);
    const CLASS_SIZE_BYTES: u64 = 16;

    /// A `ProgramCodegen` with `CLASS_ID` registered as a `{ i64, i64 }`
    /// user class and a `ptr()` function declared, ready for a
    /// return-position stamp.
    fn cg_with_class<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> (ProgramCodegen<'ctx, 'hir>, FunctionValue<'ctx>) {
        let mut cg = ProgramCodegen::new_with_opts(
            context,
            "ret_deref_test",
            StdlibMetadata::empty(),
            hir,
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed");
        let i64_ty = context.i64_type();
        let st = context.opaque_struct_type("T.Klass");
        st.set_body(&[i64_ty.into(), i64_ty.into()], false);
        cg.mcg.type_mapper.register_user_type(CLASS_ID.0, st);
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let f = cg
            .mcg
            .module
            .add_function("make", ptr_ty.fn_type(&[], false), None);
        (cg, f)
    }

    /// A bare `HirFunction` whose only interesting bit is whether it can
    /// throw. The analysis-populated fields keep their defaults and are
    /// assigned rather than written into the literal (CONV-026).
    fn fn_with(may_throw: bool) -> HirFunction {
        let mut f = HirFunction {
            name: "make".into(),
            ..Default::default()
        };
        f.may_throw = may_throw;
        f
    }

    /// A factory returning `own<Klass>` promises the caller the whole
    /// object is readable — the attribute must carry the class's real
    /// ABI size, not merely be present.
    #[test]
    fn test_apply_dereferenceable_owned_class_return_carries_the_class_size() {
        let context = Context::create();
        let hir = HirProgram::default();
        let (cg, f) = cg_with_class(&context, &hir);
        let ret = HirType::HeapOwned(Box::new(HirType::User(CLASS_ID)));
        apply_dereferenceable(&cg, f, &ret, &fn_with(false));
        let ir = cg.mcg.module.print_to_string().to_string();
        assert!(
            ir.contains(&format!("dereferenceable({CLASS_SIZE_BYTES})")),
            "the return slot must promise exactly the class's ABI size; got:\n{ir}"
        );
        cg.mcg.module.verify().expect("module must verify");
    }

    /// A `weak<T>` payload may already have been freed, so its bytes are
    /// not guaranteed readable. A `dereferenceable` here would be UB on
    /// the caller's first speculative load.
    #[test]
    fn test_apply_dereferenceable_weak_return_stamps_nothing() {
        let context = Context::create();
        let hir = HirProgram::default();
        let (cg, f) = cg_with_class(&context, &hir);
        let ret = HirType::HeapWeak(Box::new(HirType::User(CLASS_ID)));
        apply_dereferenceable(&cg, f, &ret, &fn_with(false));
        let ir = cg.mcg.module.print_to_string().to_string();
        assert!(
            !ir.contains("dereferenceable"),
            "a weak return must promise no readable bytes; got:\n{ir}"
        );
    }

    /// A throwing function terminates its unwind edge with `ret undef`;
    /// promising readable bytes at an undefined pointer is a contract its
    /// own body breaks.
    #[test]
    fn test_apply_dereferenceable_may_throw_return_stamps_nothing() {
        let context = Context::create();
        let hir = HirProgram::default();
        let (cg, f) = cg_with_class(&context, &hir);
        let ret = HirType::HeapOwned(Box::new(HirType::User(CLASS_ID)));
        apply_dereferenceable(&cg, f, &ret, &fn_with(true));
        let ir = cg.mcg.module.print_to_string().to_string();
        assert!(
            !ir.contains("dereferenceable"),
            "a may_throw return must stamp nothing; got:\n{ir}"
        );
    }

    /// A pointee this codegen cannot resolve to a struct layout supplies
    /// no size, so nothing is stamped rather than a guessed one.
    #[test]
    fn test_apply_dereferenceable_unresolved_pointee_stamps_nothing() {
        let context = Context::create();
        let hir = HirProgram::default();
        let (cg, f) = cg_with_class(&context, &hir);
        let ret = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(99))));
        apply_dereferenceable(&cg, f, &ret, &fn_with(false));
        let ir = cg.mcg.module.print_to_string().to_string();
        assert!(
            !ir.contains("dereferenceable"),
            "an unresolved pointee must stamp nothing; got:\n{ir}"
        );
    }

    /// A non-pointer return has no pointee at all.
    #[test]
    fn test_apply_dereferenceable_scalar_return_stamps_nothing() {
        let context = Context::create();
        let hir = HirProgram::default();
        let (cg, f) = cg_with_class(&context, &hir);
        apply_dereferenceable(&cg, f, &HirType::I64, &fn_with(false));
        let ir = cg.mcg.module.print_to_string().to_string();
        assert!(!ir.contains("dereferenceable"), "got:\n{ir}");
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

        apply(&context, f, &HirType::I64, false, false);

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
            false,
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

    /// A `may_throw` function returning a non-null pointer wrapper returns
    /// `undef` on its unwind edge, so `nonnull` / `noundef` must NOT be
    /// stamped (they would be a self-broken contract that lets LLVM prune
    /// the caller's catch dispatch). `noalias` from a proven fresh alloc is
    /// still sound — an `undef` return aliases nothing — so it stays.
    #[test]
    fn may_throw_pointer_return_omits_nonnull_and_noundef() {
        let context = Context::create();
        let module = context.create_module("ret_may_throw_test");
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = ptr_ty.fn_type(&[], false);
        let f = module.add_function("make_throwing", fn_ty, None);

        apply(
            &context,
            f,
            &HirType::HeapOwned(Box::new(HirType::I64)),
            true,
            true,
        );

        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("nonnull") && !ir.contains("noundef"),
            "a may_throw pointer return must omit nonnull/noundef (its \
             unwind edge returns undef); got:\n{ir}"
        );
        assert!(
            ir.contains("noalias"),
            "noalias from a fresh alloc is unaffected by may_throw; got:\n{ir}"
        );
        module.verify().expect("module must verify");
    }
}
