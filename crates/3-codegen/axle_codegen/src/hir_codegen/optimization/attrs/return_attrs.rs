//! The return-position attribute plan: `nonnull`, `noundef`, `noalias` and
//! `dereferenceable`, as comparable data attached to a declaration.
//!
//! Every one projects a fact sema stamped, and codegen derives no nullness or
//! aliasing fact of its own:
//!
//! - `nonnull` — from `return_nullability` read against the effective return
//!   type: a pointer-typed return the type says is never null is non-null.
//! - `noundef` — that fact's companion: the value must be well-defined rather
//!   than `undef`, so LLVM may assume it and not poison-widen a use.
//! - `noalias` — from `returns_fresh_alloc`: the callee returns a block nothing
//!   else can reach, so a caller may cache loads across the call.
//! - `dereferenceable(N)` — the pointee is a sized, live value, stated at the
//!   return slot the same way the parameter door states it.
//!
//! `may_throw` is the gate that withholds `nonnull` / `noundef` from a function
//! whose unwind edge returns `undef`: both are claims about the returned
//! *value*, and a throwing function has a path that returns none. `noalias` is
//! exempt, since an `undef` return aliases nothing. Why each is sound is in the
//! attrs page.
//!
//! The plan is assembled as data, then attached by the annotate door
//! (`apply_fn_plan`), so a derivation is testable by equality with no LLVM
//! context in reach and an operand LLVM would reject is screened before anything
//! is attached. The pointee size / alignment `dereferenceable` needs comes from
//! the kernel's layout oracle, never a re-derived `size_of`.

use axle_hir::{HirFunction, HirType};

use axle_codegen_kernel::annotate::{AttrKind, ProvenAlignment, ReturnAttrPlan};

use crate::hir_codegen::optimization::attrs::pointee;
use crate::hir_codegen::{read, ProgramCodegen};

/// The whole return-position plan.
///
/// `may_throw` disqualifies every claim about the returned *value* (see
/// the attrs page) — `noalias` excepted, since an `undef` return aliases
/// nothing, so it is gated on the freshness proof alone.
pub(in crate::hir_codegen) fn plan(
    cg: &ProgramCodegen<'_, '_>,
    effective_return: &HirType,
    f: &HirFunction,
) -> ReturnAttrPlan {
    let mut attrs = Vec::new();
    let nonnull = read::function::return_nullability(f).admits_nonnull_attr(effective_return)
        && !read::function::body_may_throw(f);
    if nonnull {
        attrs.push(AttrKind::Nonnull);
        attrs.push(AttrKind::Noundef);
    }
    if read::function::returns_fresh_alloc(f) {
        attrs.push(AttrKind::Noalias);
    }
    // One layout drives both claims, so a class cannot be one size as an
    // argument and another as a result.
    let (dereferenceable, align) = match nonnull
        .then(|| pointee::layout_of(cg, effective_return))
        .flatten()
    {
        Some(layout) => (
            Some(layout.size),
            ProvenAlignment::from_abi_alignment(layout.align),
        ),
        None => (None, None),
    };
    ReturnAttrPlan {
        attrs,
        dereferenceable,
        align,
    }
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::{ErrorMask, HirProgram, PointerNullability, Stamped, TypeId};

    use axle_codegen_kernel::ir::Context;
    use axle_codegen_kernel::types::Packing;

    use super::*;
    use crate::hir_codegen::{CodegenOptions, ProgramCodegen};

    /// The class the assertions read: `{ i64, i64 }`, so its ABI size is a
    /// value to compare against rather than whatever the target makes of an
    /// empty struct.
    const CLASS_ID: TypeId = TypeId::new(3);
    const CLASS_SIZE_BYTES: u64 = 16;
    /// Two `i64` fields: the ABI alignment the plan states.
    const CLASS_ALIGN_BYTES: u32 = 8;

    fn cg_with_class<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> ProgramCodegen<'ctx, 'hir> {
        let mut cg = ProgramCodegen::new_with_opts(
            context,
            "ret_attrs_test",
            StdlibMetadata::empty(),
            hir,
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed");
        let i64_ty = context.types().int(IntBits::B64);
        let st = context.types().named_struct("T.Klass");
        st.set_body(&[i64_ty.into(), i64_ty.into()], Packing::Padded);
        cg.mcg.type_mapper.register_user_type(CLASS_ID, st);
        cg
    }

    fn owned() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(CLASS_ID)))
    }

    /// A function with no fact stamped but the two the plan reads.
    fn stamped(returns_fresh: bool, may_throw: bool) -> HirFunction {
        let mut f = HirFunction {
            returns_fresh_alloc: Stamped::conservative(returns_fresh),
            ..Default::default()
        };
        if may_throw {
            f.set_escapes(ErrorMask::unnamed());
        }
        f
    }

    /// A non-null pointer return earns the nullness pair and the pointee's
    /// real size — and `noalias` on top when sema proved the body returns a
    /// fresh allocation. A move-through return (`returns_fresh_alloc =
    /// false`) may alias the caller's own storage, so it must not.
    #[test]
    fn test_plan_of_a_nonnull_pointer_return_states_nullness_and_size() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = cg_with_class(&context, &hir);
        assert_eq!(
            plan(&cg, &owned(), &stamped(false, false)),
            ReturnAttrPlan {
                attrs: vec![AttrKind::Nonnull, AttrKind::Noundef],
                dereferenceable: Some(CLASS_SIZE_BYTES),
                align: Some(ProvenAlignment::claim(CLASS_ALIGN_BYTES).expect("a power of two")),
            }
        );
        assert_eq!(
            plan(&cg, &owned(), &stamped(true, false)),
            ReturnAttrPlan {
                attrs: vec![AttrKind::Nonnull, AttrKind::Noundef, AttrKind::Noalias],
                dereferenceable: Some(CLASS_SIZE_BYTES),
                align: Some(ProvenAlignment::claim(CLASS_ALIGN_BYTES).expect("a power of two")),
            }
        );
    }

    /// A `may_throw` function returns `undef` on its unwind edge, so every
    /// claim about the *value* is one its own body breaks — `noundef` would
    /// let LLVM prune the caller's catch dispatch, and a byte count would
    /// promise storage behind an `undef`. `noalias` survives: an `undef`
    /// return aliases nothing.
    #[test]
    fn test_plan_of_a_throwing_return_keeps_only_noalias() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = cg_with_class(&context, &hir);
        assert_eq!(
            plan(&cg, &owned(), &stamped(true, true)),
            ReturnAttrPlan {
                attrs: vec![AttrKind::Noalias],
                dereferenceable: None,
                align: None,
            }
        );
    }

    /// Nothing to state: a scalar return is not a pointer, a `weak<T>`
    /// payload may already be freed, and a pointee codegen cannot resolve
    /// has no size to promise.
    #[test]
    fn test_plan_states_nothing_without_a_live_sized_nonnull_pointee() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = cg_with_class(&context, &hir);
        assert_eq!(
            plan(&cg, &HirType::I64, &stamped(false, false)),
            ReturnAttrPlan::default()
        );
        for ret in [
            HirType::HeapWeak(Box::new(HirType::User(CLASS_ID))),
            HirType::HeapOwned(Box::new(HirType::User(TypeId::new(99)))),
        ] {
            assert_eq!(
                plan(&cg, &ret, &stamped(false, false)).dereferenceable,
                None
            );
        }
    }

    /// A `shared<T>` return can be a zeroed slot's null (`return cells[i]`),
    /// so it states nothing until sema proved every returned value.
    #[test]
    fn test_plan_of_a_shared_return_states_nullness_only_when_proven() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = cg_with_class(&context, &hir);
        let shared = HirType::HeapShared(Box::new(HirType::User(CLASS_ID)));
        assert_eq!(
            plan(&cg, &shared, &stamped(false, false)),
            ReturnAttrPlan::default()
        );
        let proven = HirFunction {
            return_nullability: PointerNullability::NonNull,
            ..stamped(false, false)
        };
        assert_eq!(
            plan(&cg, &shared, &proven),
            ReturnAttrPlan {
                attrs: vec![AttrKind::Nonnull, AttrKind::Noundef],
                dereferenceable: Some(CLASS_SIZE_BYTES),
                align: Some(ProvenAlignment::claim(CLASS_ALIGN_BYTES).expect("a power of two")),
            }
        );
    }
}
