//! Field and payload type enumeration shared by the seeding closure and the
//! stamping universe.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::program::{HirField, HirTypeDef};

/// One field of a type definition, as the thread-locality walks read it.
pub(in crate::hir_analyses) struct FieldType<'a> {
    /// The field's name; for an enum payload, the variant that carries it.
    pub(in crate::hir_analyses) name: &'a str,
    /// The field's declared type.
    pub(in crate::hir_analyses) ty: &'a HirType,
}

/// Every field declared directly on `def` — struct/class/exception fields, or
/// the flattened payload types of every enum variant. Empty for a trait or
/// alias (neither carries a field/payload shape). Shared by
/// [`seed::close_over_field_graph`] (walks only reachable classes, and names
/// the field that closed a class over) and [`stamp::collect_universe`] (walks
/// every class unconditionally).
pub(in crate::hir_analyses) fn type_fields(def: &HirTypeDef) -> Vec<FieldType<'_>> {
    match def {
        HirTypeDef::Struct { fields, .. }
        | HirTypeDef::Class { fields, .. }
        | HirTypeDef::Exception { fields, .. } => fields
            .iter()
            .map(|f: &HirField| FieldType {
                name: &f.name,
                ty: &f.ty,
            })
            .collect(),
        HirTypeDef::Enum { variants, .. } => variants
            .iter()
            .flat_map(|v| v.fields.iter().map(|ty| FieldType { name: &v.name, ty }))
            .collect(),
        HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => Vec::new(),
    }
}

/// The type of every field [`type_fields`] lists.
pub(in crate::hir_analyses) fn type_field_types(def: &HirTypeDef) -> Vec<&HirType> {
    type_fields(def).into_iter().map(|f| f.ty).collect()
}

/// Collect into `out` every terminal class id nested anywhere in `ty` — the
/// successor / seed relation the thread-locality taint follows. Descends the
/// pointer / nullable / arena wrappers, one or more `Array` levels, **and**
/// the composite value carriers that genuinely hold instances: `Tuple`
/// elements and a concurrency handle's result (`Future<T>`).
///
/// This is the multi-class generalisation of `peel_class_id_through_array`,
/// which yields at most one class and stops at a composite: a `Shared<D>`
/// smuggled inside a `(Shared<D>, i32)` tuple field, or a `Future<Shared<D>>`,
/// is a real reachability edge that the single-peel form silently drops —
/// leaving `D` wrongly promotable to the non-atomic refcount path even though
/// it escapes through the composite (a torn cross-thread count → double-free).
///
/// A `Function` value is deliberately **not** descended: a stored fn / closure
/// holds no instance per signature type, and a captured `Shared<D>` lives in
/// the closure's separate env class, reached through the ordinary field graph.
/// `Range` / raw `Ptr` / `Vec` / scalars own no class instance either.
pub(in crate::hir_analyses) fn collect_nested_class_ids(ty: &HirType, out: &mut Vec<TypeId>) {
    match ty {
        HirType::User(id) => out.push(*id),
        // Under-collecting promotes a shared class to the non-atomic count.
        HirType::TraitObject { trait_id, args } => {
            out.push(*trait_id);
            for arg in args {
                collect_nested_class_ids(arg, out);
            }
        }
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::HeapWeak(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner)
        | HirType::Future(inner) => collect_nested_class_ids(inner, out),
        HirType::ArenaRef(inner, _) => collect_nested_class_ids(inner, out),
        HirType::Array { elem, .. } => collect_nested_class_ids(elem, out),
        HirType::Tuple(elems) => {
            for e in elems {
                collect_nested_class_ids(e, out);
            }
        }
        HirType::Function(_)
        | HirType::Range(_)
        | HirType::Ptr(_)
        | HirType::Vec { .. }
        | HirType::Bounded { .. }
        | HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::Error
        | HirType::String
        | HirType::TypeParam(_) => {}
    }
}

/// Collect into `out` every class id that sits **under a `HeapShared` /
/// `HeapWeak` layer** anywhere in `ty` — the classes whose shared block is
/// co-owned along `ty` and must therefore stay on the atomic refcount path
/// when `ty` escapes. Descends the same wrapper / array / `Tuple` /
/// `Future` carriers as [`collect_nested_class_ids`], so a
/// `(Shared<D>, i32)` tuple field or a `Future<Shared<D>>` still taints `D`.
///
/// The critical soundness edge: an under-collection here (a `Shared<D>`
/// missed because it hid in a composite) promotes `D` to a non-atomic
/// inc/dec while it is in fact shared across a `spawn` boundary — a torn
/// strong count → double free. Over-collection only forgoes the thread-local
/// optimisation, so descending liberally is the safe direction.
pub(in crate::hir_analyses) fn collect_shared_weak_class_ids(ty: &HirType, out: &mut Vec<TypeId>) {
    match ty {
        HirType::HeapShared(inner) | HirType::HeapWeak(inner) => {
            // Every class reachable under the shared/weak layer co-owns the
            // block; then keep descending for a deeper `Shared<Shared<D>>` /
            // `Shared<(Weak<E>,)>` nesting.
            collect_nested_class_ids(inner, out);
            collect_shared_weak_class_ids(inner, out);
        }
        HirType::HeapOwned(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner)
        | HirType::Future(inner) => collect_shared_weak_class_ids(inner, out),
        HirType::ArenaRef(inner, _) => collect_shared_weak_class_ids(inner, out),
        HirType::Array { elem, .. } => collect_shared_weak_class_ids(elem, out),
        HirType::Tuple(elems) => {
            for e in elems {
                collect_shared_weak_class_ids(e, out);
            }
        }
        // A `Shared<D>` in the arguments co-owns the block as one in a tuple does.
        HirType::TraitObject { args, .. } => {
            for arg in args {
                collect_shared_weak_class_ids(arg, out);
            }
        }
        HirType::User(_)
        | HirType::Function(_)
        | HirType::Range(_)
        | HirType::Ptr(_)
        | HirType::Vec { .. }
        | HirType::Bounded { .. }
        | HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::Error
        | HirType::String
        | HirType::TypeParam(_) => {}
    }
}
