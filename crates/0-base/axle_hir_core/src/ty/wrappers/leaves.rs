//! Leaf rewriting on [`HirType`] — the substitutions a trait contract slot
//! goes through before it is compared with a class's own slot.
//!
//! [`HirType::map_leaves`] is the one exhaustive walk over a type's component
//! types in this crate: every variant is named, with no `_` arm, so adding one
//! forces a decision here. The substitutions below are built on it; the
//! type-argument substitution and the `TypeId` remap of
//! `axle_sema_lowering::hir_builder::stdlib_class::instantiate` are walks of their own
//! over the same shapes.

use crate::ids::TypeId;
use crate::ty::FunctionSig;
use crate::ty::HirType;

impl HirType {
    /// Rewrite the leaves `leaf` answers for, descending through every type
    /// that wraps or contains other types. A leaf `leaf` declines is left as it
    /// was.
    pub fn map_leaves(&self, leaf: &impl Fn(&HirType) -> Option<HirType>) -> HirType {
        if let Some(rewritten) = leaf(self) {
            return rewritten;
        }
        let rec = |inner: &HirType| Box::new(inner.map_leaves(leaf));
        match self {
            HirType::ArenaRef(inner, arena) => HirType::ArenaRef(rec(inner), *arena),
            HirType::HeapOwned(inner) => HirType::HeapOwned(rec(inner)),
            HirType::HeapShared(inner) => HirType::HeapShared(rec(inner)),
            HirType::HeapWeak(inner) => HirType::HeapWeak(rec(inner)),
            HirType::Borrow(inner) => HirType::Borrow(rec(inner)),
            HirType::Nullable(inner) => HirType::Nullable(rec(inner)),
            HirType::Future(inner) => HirType::Future(rec(inner)),
            HirType::Range(inner) => HirType::Range(rec(inner)),
            HirType::Ptr(Some(inner)) => HirType::Ptr(Some(rec(inner))),
            HirType::Array { elem, size } => HirType::Array {
                elem: rec(elem),
                size: *size,
            },
            HirType::Vec { elem, lanes } => HirType::Vec {
                elem: rec(elem),
                lanes: *lanes,
            },
            HirType::Tuple(parts) => HirType::Tuple(parts.map_elems(|p| p.map_leaves(leaf))),
            HirType::Function(sig) => HirType::Function(FunctionSig {
                params: sig.params.iter().map(|p| p.map_leaves(leaf)).collect(),
                return_type: rec(&sig.return_type),
                is_variadic: sig.is_variadic,
                abi: sig.abi,
            }),
            // A contract slot `Source<T>` is `Source<i32>` once the clause binds `T`.
            HirType::TraitObject { trait_id, args } => HirType::TraitObject {
                trait_id: *trait_id,
                args: args.iter().map(|a| a.map_leaves(leaf)).collect(),
            },
            HirType::Ptr(None)
            | HirType::TypeParam(_)
            | HirType::User(_)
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
            | HirType::String
            | HirType::Error => self.clone(),
        }
    }

    /// Hand `visit` every class, struct, enum or trait this type names,
    /// descending through every type that wraps or contains other types.
    pub fn for_each_named_type(&self, visit: &mut impl FnMut(TypeId)) {
        match self {
            HirType::User(id) => visit(*id),
            HirType::TraitObject { trait_id, args } => {
                visit(*trait_id);
                args.iter().for_each(|arg| arg.for_each_named_type(visit));
            }
            HirType::ArenaRef(inner, _)
            | HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::Nullable(inner)
            | HirType::Future(inner)
            | HirType::Range(inner)
            | HirType::Ptr(Some(inner)) => inner.for_each_named_type(visit),
            HirType::Array { elem, .. } | HirType::Vec { elem, .. } => {
                elem.for_each_named_type(visit)
            }
            HirType::Tuple(parts) => parts
                .elems
                .iter()
                .for_each(|part| part.for_each_named_type(visit)),
            HirType::Function(sig) => {
                sig.params
                    .iter()
                    .for_each(|param| param.for_each_named_type(visit));
                sig.return_type.for_each_named_type(visit);
            }
            HirType::Ptr(None)
            | HirType::TypeParam(_)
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
            | HirType::String
            | HirType::Error => {}
        }
    }

    /// This type with every `User(id)` leaf replaced by `replacement` — a
    /// trait's `Self` (which resolves to `User(trait_id)`) made the concrete
    /// implementing type. Any other `User` is left untouched.
    pub fn with_user_type_as(&self, id: TypeId, replacement: &HirType) -> HirType {
        self.map_leaves(&|leaf| {
            if let HirType::User(found) = leaf {
                return (*found == id).then(|| replacement.clone());
            }
            None
        })
    }

    /// `true` when this type names a type parameter at a position at or past
    /// `bound_count` — one a list of `bound_count` arguments has no entry for.
    pub fn names_unbound_type_param(&self, bound_count: usize) -> bool {
        if let HirType::TypeParam(index) = self {
            return index.index() >= bound_count;
        }
        self.contained_types()
            .iter()
            .any(|inner| inner.names_unbound_type_param(bound_count))
    }

    /// This type with every `TypeParam(i)` leaf bound to `args[i]` — a trait
    /// contract slot read against the arguments a class wrote for the trait. A
    /// position `args` has no entry for stays a `TypeParam`, which no concrete
    /// slot equals; an empty `args` leaves the type as it was.
    pub fn with_type_params_bound(&self, args: &[HirType]) -> HirType {
        if args.is_empty() {
            return self.clone();
        }
        self.map_leaves(&|leaf| {
            if let HirType::TypeParam(index) = leaf {
                return args.get(index.index()).cloned();
            }
            None
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::positions::TypeParamIndex;
    use crate::ty::{ArraySize, FnAbi};

    use super::*;

    fn function(params: Vec<HirType>, ret: HirType) -> HirType {
        HirType::Function(FunctionSig {
            params,
            return_type: Box::new(ret),
            is_variadic: false,
            abi: FnAbi::Axle,
        })
    }

    /// A contract slot `(T) => T` is bound through the function type: the walk
    /// reaches both the parameter and the return.
    #[test]
    fn test_with_type_params_bound_reaches_a_function_slot() {
        let slot = function(
            vec![HirType::TypeParam(TypeParamIndex::new(0))],
            HirType::TypeParam(TypeParamIndex::new(0)),
        );
        let bound = slot.with_type_params_bound(&[HirType::I32]);
        assert_eq!(bound, function(vec![HirType::I32], HirType::I32));
    }

    /// An array of a parameter is bound through its element.
    #[test]
    fn test_with_type_params_bound_reaches_an_array_element() {
        let array = HirType::Array {
            elem: Box::new(HirType::TypeParam(TypeParamIndex::new(0))),
            size: ArraySize::Dynamic,
        };
        assert_eq!(
            array.with_type_params_bound(&[HirType::String]),
            HirType::Array {
                elem: Box::new(HirType::String),
                size: ArraySize::Dynamic,
            }
        );
    }

    /// A position the arguments do not cover stays a parameter, and an empty
    /// argument list is the identity.
    #[test]
    fn test_with_type_params_bound_leaves_an_uncovered_position() {
        let slot = HirType::TypeParam(TypeParamIndex::new(1));
        assert_eq!(slot.with_type_params_bound(&[HirType::I32]), slot);
        assert_eq!(slot.with_type_params_bound(&[]), slot);
    }

    /// A parameter is unbound exactly when the arguments stop before it,
    /// whatever wraps it.
    #[test]
    fn test_names_unbound_type_param_looks_through_wrappers() {
        let wrapped = HirType::Nullable(Box::new(HirType::TypeParam(TypeParamIndex::new(1))));
        assert!(wrapped.names_unbound_type_param(1));
        assert!(!wrapped.names_unbound_type_param(2));
        assert!(!HirType::I32.names_unbound_type_param(0));
    }

    /// `Self` becomes the implementing type, and only the named trait does.
    #[test]
    fn test_with_user_type_as_rewrites_only_the_named_id() {
        let own = HirType::User(TypeId::new(1));
        let other = HirType::User(TypeId::new(2));
        let class = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(9))));
        let slot = HirType::Tuple(vec![own, other.clone()].into());
        assert_eq!(
            slot.with_user_type_as(TypeId::new(1), &class),
            HirType::Tuple(vec![class, other].into())
        );
    }
}
