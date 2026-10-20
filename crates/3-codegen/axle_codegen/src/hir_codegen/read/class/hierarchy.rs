//! Which concrete classes satisfy a membership test — the sets a runtime `is`
//! check, a `catch` arm and a trait dispatch each compare a tag against.
//!
//! Every one is read off a stamp sema computed from one index; none is walked
//! here. A set this file rebuilt would be a second opinion about inheritance,
//! and the two would disagree at the first class minted after the analysis.

use axle_hir::{FunctionId, HirType, HirTypeDef, TypeId};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;

/// Every class whose `base` chain reaches `id`, transitively — **strict**, so
/// `id` itself is not in the list.
///
/// Stamped by `hir_analyses::subclass_closure` from the one inverse-`base`
/// index it builds, and in ascending `TypeId` order, so an accept-set chain
/// emitted from it does not differ from itself between builds.
///
/// Empty for a definition carrying no [`axle_hir::ClassFacts`] and for one
/// nothing derives from — the same answer, and the conservative one: a
/// membership test then accepts `id` alone, so a missing entry rejects a
/// subclass that should have matched rather than admitting an unrelated
/// instance to be read at `id`'s layout.
pub(in crate::hir_codegen) fn descendants<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: TypeId,
) -> &'hir [TypeId] {
    cg.type_def(id)
        .and_then(|d| d.class_facts())
        .map_or(&[], |f| f.descendants.as_slice())
}

/// The chain of ancestors of `id`, `id` first — what resolving an inherited
/// constructor or a field slot walks.
///
/// The walk is `HirProgram::base_chain`, which carries the two conditions that
/// end one. A hand-rolled `loop` is the shape that hangs the compiler: E0032
/// reports a cyclic hierarchy but does not sever the `base` link, so lowering
/// still runs over the cycle — the depth budget and the visited set are what
/// stop it.
pub(in crate::hir_codegen) fn base_chain<'cg>(
    cg: &'cg ProgramCodegen<'_, '_>,
    id: TypeId,
) -> impl Iterator<Item = TypeId> + 'cg {
    cg.hir.base_chain(id)
}

/// The concrete implementers of trait `id` — the tag set an `x is id`
/// membership test accepts. Stamped by sema's `hir_analyses::trait_impl_closure`;
/// an empty closure folds the check to a constant `false`.
pub(in crate::hir_codegen) fn trait_implementers(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Vec<TypeId> {
    cg.hir.trait_impl_closure(id)
}

/// The class ids a `catch (e: id)` clause accepts — `id` plus its transitive
/// subclasses, from sema's `subclass_closure`.
///
/// A class with no recorded subclasses yields just itself, so a catch clause
/// always matches at least its own declared type. Mirrors the polymorphic
/// acceptance sema's `exception_check` validated, so the emitted id set and
/// the accepted set are the same fact.
pub(in crate::hir_codegen) fn catch_accepts(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Vec<TypeId> {
    cg.hir.catch_closure(id)
}

/// The `(class TypeId.0, name)` pairs `main` registers with the runtime's
/// exception-class table, so a native FFI throw can resolve `name → class_id`.
///
/// Only `HirTypeDef::Exception` carriers are registered: the runtime's
/// `axle_native_throw` lookup is keyed by exception name and never queries a
/// plain class (`Console` / `Math` / `Random`), so registering those would be
/// dead prologue.
///
/// Returned owned so the caller's per-class emission can re-borrow `cg`
/// mutably without holding the program borrow across the loop.
pub(in crate::hir_codegen) fn exception_registrations(
    cg: &ProgramCodegen<'_, '_>,
) -> Vec<(u32, String)> {
    cg.hir
        .types
        .iter()
        .filter_map(|(id, def)| match def {
            HirTypeDef::Exception { name, .. } => Some((id.0, name.clone())),
            _ => None,
        })
        .collect()
}

/// The `(class, concrete FunctionId)` rows for every class implementing
/// `trait_id`, at dispatch-row slot `method_index`.
///
/// Sorted by `TypeId.0` so the emitted dispatch switch has a deterministic
/// case order across builds. An empty result means no class implements the
/// trait, and the dispatch folds to its default arm — which the caller reads as
/// the drift it is.
///
/// A row shorter than `method_index` is refused rather than skipped.
/// `hir_analyses::trait_dispatch_rows` fills one slot per method of the trait's
/// contract, so a short row is the two phases disagreeing about that contract.
/// Dropping the implementor instead would leave its instances taking the
/// default arm, which aborts naming their tag "outside the implementor set" — a
/// diagnostic about the receiver, for a fault in the table.
///
/// When `receiver` is a trait **application** (`Source<i32>`), only the
/// implementers that bound those arguments stay: another instantiation's body
/// has a different signature, is unreachable through this receiver, and would
/// make the case call ill-typed.
pub(in crate::hir_codegen) fn trait_dispatch_rows(
    cg: &ProgramCodegen<'_, '_>,
    trait_id: TypeId,
    method_index: u32,
    receiver: &HirType,
) -> Result<Vec<(TypeId, FunctionId)>, CodegenError> {
    let applied = receiver.trait_args_of(trait_id);
    let mut rows: Vec<(TypeId, FunctionId)> = cg
        .hir
        .trait_dispatch_rows
        .iter()
        .filter(|((tid, _), _)| *tid == trait_id)
        .filter(|((_, class), _)| {
            applied.is_none_or(|args| cg.hir.serves_trait_application(*class, trait_id, args))
        })
        .map(|((_, class), fids)| {
            fids.get(method_index as usize)
                .map(|f| (*class, *f))
                .ok_or_else(|| internal_err(msg::TRAIT_DISPATCH_ROW_TOO_SHORT))
        })
        .collect::<Result<_, _>>()?;
    rows.sort_by_key(|(class, _)| class.0);
    Ok(rows)
}

/// Whether any class or exception in the program declares `id` as its base.
///
/// A base's fields are flattened into each subclass, so it shares physical
/// field offsets with them under distinct struct nodes — which disqualifies it
/// from a path-aware TBAA node.
pub(in crate::hir_codegen) fn has_subclass(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    cg.hir.types.iter().any(|(_, d)| {
        matches!(
            d,
            HirTypeDef::Class { base: Some(b), .. } | HirTypeDef::Exception { base: Some(b), .. }
                if *b == id
        )
    })
}
