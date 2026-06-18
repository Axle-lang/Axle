//! `HirType` substitution helpers used during generic-class
//! instantiation.
//!
//! - [`substitute`] : `TypeParam(i) → args[i]` walker. Used both to
//!   build per-instantiation method signatures and at call sites to
//!   substitute the receiver's `type_args` into a method's declared
//!   types.
//! - [`remap_user_id`] : `User(from) → User(to)` walker. Used by
//!   instantiation to retarget `self`-typed params (and any other
//!   reference to the template id) so the cloned method's signature
//!   matches the *instantiation*, not the template.
//! - [`contains_type_param`] : predicate used by `try_instantiate`
//!   to detect intra-template generic forwarding (`class
//!   ArrayList<T> implements List<T>`).

use axle_hir::{HirType, TypeId};

/// `true` if `ty` contains any `TypeParam` anywhere in its tree.
pub(super) fn contains_type_param(ty: &HirType) -> bool {
    match ty {
        HirType::TypeParam(_) => true,
        HirType::HeapOwned(i)
        | HirType::HeapShared(i)
        | HirType::HeapWeak(i)
        | HirType::Borrow(i)
        | HirType::Nullable(i)
        | HirType::Range(i)
        | HirType::Task(i)
        | HirType::Future(i)
        | HirType::Vec { elem: i, .. } => contains_type_param(i),
        HirType::ArenaRef(i, _) => contains_type_param(i),
        HirType::Array { elem, .. } => contains_type_param(elem),
        HirType::Tuple(parts) => parts.iter().any(contains_type_param),
        HirType::Function(sig) => {
            sig.params.iter().any(contains_type_param) || contains_type_param(&sig.return_type)
        }
        HirType::Ptr(Some(i)) => contains_type_param(i),
        HirType::Ptr(None) => false,
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::User(_)
        | HirType::Error => false,
    }
}

/// Walk a `HirType` rewriting every `User(from)` reference to
/// `User(to)`.
pub(super) fn remap_user_id(ty: &HirType, from: TypeId, to: TypeId) -> HirType {
    match ty {
        HirType::User(id) if *id == from => HirType::User(to),
        HirType::HeapOwned(inner) => HirType::HeapOwned(Box::new(remap_user_id(inner, from, to))),
        HirType::HeapShared(inner) => HirType::HeapShared(Box::new(remap_user_id(inner, from, to))),
        HirType::HeapWeak(inner) => HirType::HeapWeak(Box::new(remap_user_id(inner, from, to))),
        HirType::Borrow(inner) => HirType::Borrow(Box::new(remap_user_id(inner, from, to))),
        HirType::ArenaRef(inner, arena) => {
            HirType::ArenaRef(Box::new(remap_user_id(inner, from, to)), *arena)
        }
        HirType::Nullable(inner) => HirType::Nullable(Box::new(remap_user_id(inner, from, to))),
        HirType::Range(inner) => HirType::Range(Box::new(remap_user_id(inner, from, to))),
        HirType::Task(inner) => HirType::Task(Box::new(remap_user_id(inner, from, to))),
        HirType::Future(inner) => HirType::Future(Box::new(remap_user_id(inner, from, to))),
        HirType::Array { elem, size } => HirType::Array {
            elem: Box::new(remap_user_id(elem, from, to)),
            size: *size,
        },
        HirType::Tuple(parts) => {
            HirType::Tuple(parts.iter().map(|p| remap_user_id(p, from, to)).collect())
        }
        HirType::Function(sig) => HirType::Function(axle_hir::FunctionSig {
            params: sig
                .params
                .iter()
                .map(|p| remap_user_id(p, from, to))
                .collect(),
            return_type: Box::new(remap_user_id(&sig.return_type, from, to)),
            is_async: sig.is_async,
            is_variadic: sig.is_variadic,
        }),
        HirType::Vec {
            elem,
            lanes,
            signed,
        } => HirType::Vec {
            elem: Box::new(remap_user_id(elem, from, to)),
            lanes: *lanes,
            signed: *signed,
        },
        _ => ty.clone(),
    }
}

/// Walk a `HirType` substituting every `TypeParam(i)` with `args[i]`.
pub(crate) fn substitute(ty: &HirType, args: &[HirType]) -> HirType {
    match ty {
        HirType::TypeParam(idx) => {
            let i = *idx as usize;
            // Out-of-range = arity error already reported upstream.
            if i < args.len() {
                args[i].clone()
            } else {
                HirType::Error
            }
        }
        HirType::HeapOwned(inner) => HirType::HeapOwned(Box::new(substitute(inner, args))),
        HirType::HeapShared(inner) => HirType::HeapShared(Box::new(substitute(inner, args))),
        HirType::HeapWeak(inner) => HirType::HeapWeak(Box::new(substitute(inner, args))),
        HirType::Borrow(inner) => HirType::Borrow(Box::new(substitute(inner, args))),
        HirType::ArenaRef(inner, arena) => {
            HirType::ArenaRef(Box::new(substitute(inner, args)), *arena)
        }
        HirType::Nullable(inner) => HirType::Nullable(Box::new(substitute(inner, args))),
        HirType::Range(inner) => HirType::Range(Box::new(substitute(inner, args))),
        HirType::Task(inner) => HirType::Task(Box::new(substitute(inner, args))),
        HirType::Future(inner) => HirType::Future(Box::new(substitute(inner, args))),
        HirType::Array { elem, size } => HirType::Array {
            elem: Box::new(substitute(elem, args)),
            size: *size,
        },
        HirType::Tuple(parts) => {
            HirType::Tuple(parts.iter().map(|p| substitute(p, args)).collect())
        }
        HirType::Function(sig) => HirType::Function(axle_hir::FunctionSig {
            params: sig.params.iter().map(|p| substitute(p, args)).collect(),
            return_type: Box::new(substitute(&sig.return_type, args)),
            is_async: sig.is_async,
            is_variadic: sig.is_variadic,
        }),
        HirType::Vec {
            elem,
            lanes,
            signed,
        } => HirType::Vec {
            elem: Box::new(substitute(elem, args)),
            lanes: *lanes,
            signed: *signed,
        },
        HirType::Ptr(Some(inner)) => HirType::Ptr(Some(Box::new(substitute(inner, args)))),
        HirType::Ptr(None) => HirType::Ptr(None),
        // Ground types unchanged.
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::User(_)
        | HirType::Error => ty.clone(),
    }
}
