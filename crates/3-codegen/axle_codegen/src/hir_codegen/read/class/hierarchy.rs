//! Which concrete classes satisfy a membership test: the sets a runtime `is`, a
//! `catch` arm and a trait dispatch compare a tag against. Each is read off a
//! stamp sema computed from one index; a set rebuilt here would be a second
//! opinion about inheritance, diverging at the first class minted after the
//! analysis.

use axle_hir::{FunctionId, HirType, HirTypeDef, TypeId};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;

/// Every class whose `base` chain reaches `id`, transitively and **strictly**
/// (`id` is not in the list), in ascending `TypeId` order so an accept-set chain
/// is identical between builds. Stamped by `hir_analyses::subclass_closure`.
///
/// Empty for a definition with no [`axle_hir::ClassFacts`] and for one nothing
/// derives from. That errs towards rejection: a membership test then accepts
/// `id` alone, missing a subclass that should have matched rather than admitting
/// an unrelated instance to be read at `id`'s layout.
pub(in crate::hir_codegen) fn descendants<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: TypeId,
) -> &'hir [TypeId] {
    cg.type_def(id)
        .and_then(|d| d.class_facts())
        .map_or(&[], |f| f.descendants.as_slice())
}

/// The ancestors of `id`, `id` first, as `HirProgram::base_chain` walks them. A
/// hand-rolled loop would hang on a cyclic hierarchy: E0032 reports the cycle
/// without severing the `base` link, so that walk's depth budget and visited set
/// are what stop it.
pub(in crate::hir_codegen) fn base_chain<'cg>(
    cg: &'cg ProgramCodegen<'_, '_>,
    id: TypeId,
) -> impl Iterator<Item = TypeId> + 'cg {
    cg.hir.base_chain(id)
}

/// The concrete implementers of trait `id`, the tag set an `x is id` test
/// accepts (`hir_analyses::trait_impl_closure`). An empty closure folds the
/// check to a constant `false`.
pub(in crate::hir_codegen) fn trait_implementers(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Vec<TypeId> {
    cg.hir.trait_impl_closure(id)
}

/// The one function releasing a `dyn id` value, when the program synthesized
/// one (`hir_passes::dispatch::shared_trait_destroy`). `None` on a compilation
/// that skipped the transform — the stdlib build — which keeps the inline
/// switch.
pub(in crate::hir_codegen) fn trait_destroy_fn(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Option<FunctionId> {
    cg.hir.trait_destroy_fns.get(&id).copied()
}

/// The class ids a `catch (e: id)` clause accepts: `id` plus its transitive
/// subclasses (`subclass_closure`), so a clause always matches at least its own
/// type. The same set sema's `exception_check` validated.
pub(in crate::hir_codegen) fn catch_accepts(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Vec<TypeId> {
    cg.hir.catch_closure(id)
}

/// The `(class TypeId.0, name)` pairs `main` registers with the runtime's
/// exception-class table so a native FFI throw can resolve `name -> class_id`.
/// Only `HirTypeDef::Exception` is registered, since `axle_native_throw` looks up
/// by exception name. Owned so the caller can re-borrow `cg` mutably while
/// emitting.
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

/// The `(class, concrete FunctionId)` rows of every class implementing
/// `trait_id` at dispatch-row slot `method_index`, sorted by `TypeId.0` so the
/// emitted switch has a fixed case order. An empty result folds the dispatch to
/// its default arm, which the caller reads as the drift it is.
///
/// A row shorter than `method_index` is refused rather than skipped:
/// `hir_analyses::trait_dispatch_rows` fills one slot per contract method, so a
/// short row is the two phases disagreeing, and dropping the implementor would
/// send its instances to a default arm that blames the receiver for the table's
/// fault.
///
/// For a trait **application** (`Source<i32>`) only the implementers that bound
/// those arguments stay: another instantiation has a different signature and
/// would make the case call ill-typed.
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

/// Whether a class or exception derives from `id`. A base's fields are
/// flattened into each subclass, so it shares physical field offsets with them
/// under distinct struct nodes, which disqualifies it from a path-aware TBAA
/// node.
///
/// Scanned over both circuits: only a `HirTypeDef::Class` carries `ClassFacts`,
/// so reading `descendants` would answer "no subclass" for an exception base
/// and leave it a path-aware node its subclasses' flat accesses still share.
pub(in crate::hir_codegen) fn has_subclass(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    any_derives_from(&cg.hir.types, id)
}

/// The scan over both circuits: a class and an exception each carry a `base`,
/// and only the class carries the descendant stamp.
fn any_derives_from(types: &[(TypeId, HirTypeDef)], id: TypeId) -> bool {
    types.iter().any(|(_, d)| {
        matches!(
            d,
            HirTypeDef::Class { base: Some(b), .. } | HirTypeDef::Exception { base: Some(b), .. }
                if *b == id
        )
    })
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;

    fn exception(name: &str, base: Option<TypeId>) -> HirTypeDef {
        HirTypeDef::Exception {
            name: name.to_string(),
            base,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            span: Span::dummy(),
        }
    }

    /// An exception base has subclasses exactly like a class base does: the
    /// root `Exception` is the case whose flat access a path-aware TBAA node
    /// would contradict.
    #[test]
    fn test_any_derives_from_counts_exception_bases() {
        let base = TypeId::new(1);
        let derived = TypeId::new(2);
        let types = vec![
            (base, exception("Base", None)),
            (derived, exception("Derived", Some(base))),
        ];
        assert!(any_derives_from(&types, base));
        assert!(!any_derives_from(&types, derived));
    }
}
