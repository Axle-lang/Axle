//! The return-position attribute plan: `nonnull`, `noundef`, `noalias` and
//! `dereferenceable`.
//!
//! Every one is a projection of a fact sema stamped — `return_nullability`
//! read against the effective return type, `returns_fresh_alloc`,
//! `may_throw`. Codegen derives no nullness or aliasing fact of its own
//! (CONV-001).
//!
//! ## Why `nonnull` / `noundef` are sound
//!
//! A function returning one of the pointer wrappers (`own` / `weak` /
//! `borrow` / `arenaref` `<T>`) never returns null: an out-of-memory `new`
//! raises a catchable exception rather than answering null, and an "absent"
//! value is typed `Nullable<T>`, for which `is_nonnull_pointer` is false. A
//! `shared<T>` can: a zeroed `malloc<Shared<T>>(n)` slot holds a null, and
//! `return cells[i]` hands it out. It earns `nonnull` only from the
//! `return_nullability` proof `hir_passes::local_nullability` stamps
//! ([`PointerNullability::admits_nonnull_attr`](axle_hir::PointerNullability::admits_nonnull_attr)). `noundef` holds for the reason every
//! parameter carries it — Axle exposes no uninitialised or `poison` value.
//!
//! The exception is a `may_throw` function: the checked-polling model has no
//! landingpad, so `exceptions::unwind::emit_unwind_terminator` ends that edge
//! with `ret undef` and the caller re-checks `axle_has_exception()`. `noundef`
//! there is a contract the body itself breaks, and LLVM is entitled to treat
//! reaching that `ret undef` as UB and delete everything control-dependent on
//! it — the caller's catch dispatch included.
//!
//! ## Why `noalias` is sound
//!
//! `noalias` on the return slot is the malloc-style contract: the returned
//! pointer is based on no pointer that existed before the call and is not
//! otherwise reachable to the caller. It rests on **two** facts, not on the
//! freshness proof alone:
//!
//! 1. **Fresh origin** — sema's `hir_passes::drop_insertion::returns_fresh`
//!    proves every return path yields a freshly-minted `new T()`. A
//!    move-through return (`return p;`), an interior projection (`return
//!    self.f;`), or any non-allocating path classifies false.
//! 2. **No second channel** — the fresh object must not also be reachable
//!    through another caller-visible path. `returns_fresh` performs no escape
//!    check; that half is closed by the ownership model: `own T` is
//!    move-only, E0513 forbids a borrow escaping into a field / global /
//!    through a pointer, and E0707 gates interior address-of behind `unsafe`.
//!
//! A wrong `noalias` lets LLVM reorder illegally — a miscompile — so relaxing
//! any of those invariants (first-class references, a weaker E0513) would
//! oblige this stamp to carry its own "did not escape before return" check.

use axle_hir::{HirFunction, HirType};

use axle_codegen_kernel::annotate::{AttrKind, ReturnAttrPlan};

use crate::hir_codegen::optimization::attrs::pointee;
use crate::hir_codegen::ProgramCodegen;

/// The whole return-position plan.
///
/// `may_throw` disqualifies every claim about the returned *value* (see
/// module doc) — `noalias` excepted, since an `undef` return aliases
/// nothing, so it is gated on the freshness proof alone.
pub(in crate::hir_codegen) fn plan(
    cg: &ProgramCodegen<'_, '_>,
    effective_return: &HirType,
    f: &HirFunction,
) -> ReturnAttrPlan {
    let mut attrs = Vec::new();
    let nonnull = f.return_nullability.admits_nonnull_attr(effective_return) && !f.may_throw;
    if nonnull {
        attrs.push(AttrKind::Nonnull);
        attrs.push(AttrKind::Noundef);
    }
    if *f.returns_fresh_alloc {
        attrs.push(AttrKind::Noalias);
    }
    ReturnAttrPlan {
        attrs,
        // The same derivation the parameter slots use, so a class cannot be
        // one size as an argument and another as a result.
        dereferenceable: nonnull
            .then(|| pointee::layout_of(cg, effective_return))
            .flatten()
            .map(|l| l.size),
    }
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::{HirProgram, PointerNullability, Stamped, TypeId};

    use axle_codegen_kernel::ir::Context;
    use axle_codegen_kernel::types::Packing;

    use super::*;
    use crate::hir_codegen::{CodegenOptions, ProgramCodegen};

    /// The class the assertions read: `{ i64, i64 }`, so its ABI size is a
    /// value to compare against rather than whatever the target makes of an
    /// empty struct.
    const CLASS_ID: TypeId = TypeId::new(3);
    const CLASS_SIZE_BYTES: u64 = 16;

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
        cg.mcg.type_mapper.register_user_type(CLASS_ID.0, st);
        cg
    }

    fn owned() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(CLASS_ID)))
    }

    /// A function with no fact stamped but the two the plan reads.
    fn stamped(returns_fresh: bool, may_throw: bool) -> HirFunction {
        HirFunction {
            may_throw,
            returns_fresh_alloc: Stamped::conservative(returns_fresh),
            ..Default::default()
        }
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
            }
        );
        assert_eq!(
            plan(&cg, &owned(), &stamped(true, false)),
            ReturnAttrPlan {
                attrs: vec![AttrKind::Nonnull, AttrKind::Noundef, AttrKind::Noalias],
                dereferenceable: Some(CLASS_SIZE_BYTES),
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
            }
        );
    }
}
