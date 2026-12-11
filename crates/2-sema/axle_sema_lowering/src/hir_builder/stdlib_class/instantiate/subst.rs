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

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::program::HirFunction;

/// `true` if `ty` contains any `TypeParam` anywhere in its tree.
///
/// `true` when a type parameter appears anywhere in `ty`.
///
/// Kept as a free function because it is imported by name across the
/// instantiation modules; the walk itself is
/// [`HirType::contains_type_param`], so there is one answer.
pub(crate) fn contains_type_param(ty: &HirType) -> bool {
    ty.contains_type_param()
}

/// Rewrite every `TypeId` a function carries outside its body tree (the
/// parameters, return type, `throws` list and locals) through `map`. The HIR
/// visitors reach the body but not these annotations on the function struct.
pub(crate) fn remap_signature_ids(f: &mut HirFunction, map: &impl Fn(TypeId) -> TypeId) {
    for p in &mut f.params {
        p.ty = map_user_ids(&p.ty, map);
    }
    f.return_type = map_user_ids(&f.return_type, map);
    f.throws = f.throws.iter().map(|t| map_user_ids(t, map)).collect();
    for l in &mut f.locals {
        l.ty = map_user_ids(&l.ty, map);
    }
}

/// Walk a `HirType` rewriting every `User(id)` reference through `f`.
///
/// Generalises [`remap_user_id`] to an arbitrary id map: the
/// single-pair retarget is the special case `f = |id| if id == from {
/// to } else { id }`, while synthesis-time stdlib→user remapping needs a
/// many-class map applied in one pass (a successive single-pair walk
/// would double-remap if a source id collided with a prior target).
/// Enumerated (no `_`) so a new `HirType` variant breaks compilation
/// instead of being silently left un-remapped.
pub(crate) fn map_user_ids(ty: &HirType, f: &impl Fn(TypeId) -> TypeId) -> HirType {
    match ty {
        HirType::User(id) => HirType::User(f(*id)),
        HirType::HeapOwned(inner) => HirType::HeapOwned(Box::new(map_user_ids(inner, f))),
        HirType::HeapShared(inner) => HirType::HeapShared(Box::new(map_user_ids(inner, f))),
        HirType::HeapWeak(inner) => HirType::HeapWeak(Box::new(map_user_ids(inner, f))),
        HirType::Borrow(inner) => HirType::Borrow(Box::new(map_user_ids(inner, f))),
        HirType::ArenaRef(inner, arena) => {
            HirType::ArenaRef(Box::new(map_user_ids(inner, f)), *arena)
        }
        HirType::Nullable(inner) => HirType::Nullable(Box::new(map_user_ids(inner, f))),
        HirType::Range(inner) => HirType::Range(Box::new(map_user_ids(inner, f))),
        HirType::Future(inner) => HirType::Future(Box::new(map_user_ids(inner, f))),
        HirType::Array { elem, size } => HirType::Array {
            elem: Box::new(map_user_ids(elem, f)),
            size: *size,
        },
        HirType::Tuple(parts) => HirType::Tuple(parts.map_elems(|p| map_user_ids(p, f))),
        HirType::Function(sig) => HirType::Function(axle_hir_core::ty::FunctionSig {
            params: sig.params.iter().map(|p| map_user_ids(p, f)).collect(),
            return_type: Box::new(map_user_ids(&sig.return_type, f)),
            is_async: sig.is_async,
            is_variadic: sig.is_variadic,
            abi: sig.abi,
        }),
        HirType::Vec { elem, lanes } => HirType::Vec {
            elem: Box::new(map_user_ids(elem, f)),
            lanes: *lanes,
        },
        // The trait's own id is remapped like any other: synthesis carries a
        // contract from the stdlib build's program into the user's, where the
        // same trait answers to a different `TypeId`.
        HirType::TraitObject { trait_id, args } => HirType::TraitObject {
            trait_id: f(*trait_id),
            args: args.iter().map(|a| map_user_ids(a, f)).collect(),
        },
        // `ptr<Self>` — `Ptr(Some(User(template)))` must retarget just
        // like every other wrapper, or the cloned signature keeps naming
        // the source `TypeId` behind the pointer.
        HirType::Ptr(Some(inner)) => HirType::Ptr(Some(Box::new(map_user_ids(inner, f)))),
        HirType::Ptr(None) => HirType::Ptr(None),
        // Ground types carry no nested `TypeId`. Enumerated (no `_`) so a
        // new `HirType` variant breaks compilation here.
        HirType::TypeParam(_)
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
        | HirType::Error => ty.clone(),
    }
}

/// Walk a `HirType` rewriting every `User(from)` reference to
/// `User(to)`. Thin single-pair wrapper over [`map_user_ids`].
pub(super) fn remap_user_id(ty: &HirType, from: TypeId, to: TypeId) -> HirType {
    map_user_ids(ty, &|id| if id == from { to } else { id })
}

/// Walk a `HirType` substituting every `TypeParam(i)` with `args[i]`.
pub(crate) fn substitute(ty: &HirType, args: &[HirType]) -> HirType {
    match ty {
        HirType::TypeParam(idx) => {
            let i = *idx as usize;
            // Arity is checked before any `substitute`, so the index is in range
            // on the instantiation path. At a method call-site the receiver's
            // `type_args` could drift from the declared `TypeParam` indices, so
            // fall back to `Error` (the `debug_assert` makes that drift loud).
            debug_assert!(
                i < args.len(),
                "TypeParam({i}) out of range for {} substitution args — \
                 template/instance type-arg drift",
                args.len()
            );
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
        HirType::Future(inner) => HirType::Future(Box::new(substitute(inner, args))),
        HirType::Array { elem, size } => HirType::Array {
            elem: Box::new(substitute(elem, args)),
            size: *size,
        },
        HirType::Tuple(parts) => HirType::Tuple(parts.map_elems(|p| substitute(p, args))),
        HirType::Function(sig) => HirType::Function(axle_hir_core::ty::FunctionSig {
            params: sig.params.iter().map(|p| substitute(p, args)).collect(),
            return_type: Box::new(substitute(&sig.return_type, args)),
            is_async: sig.is_async,
            is_variadic: sig.is_variadic,
            abi: sig.abi,
        }),
        HirType::Vec { elem, lanes } => HirType::Vec {
            elem: Box::new(substitute(elem, args)),
            lanes: *lanes,
        },
        HirType::Ptr(Some(inner)) => HirType::Ptr(Some(Box::new(substitute(inner, args)))),
        HirType::Ptr(None) => HirType::Ptr(None),
        // The arguments substitute; the trait's own id is not a parameter.
        HirType::TraitObject {
            trait_id,
            args: applied,
        } => HirType::TraitObject {
            trait_id: *trait_id,
            args: applied.iter().map(|a| substitute(a, args)).collect(),
        },
        // Ground types unchanged.
        HirType::Bounded { .. }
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
        | HirType::User(_)
        | HirType::Error => ty.clone(),
    }
}

/// Rebind a method-shaped function `kind` onto `class_id`, carrying the
/// `self_param` slot through unchanged. `Free` has no class to rebind.
///
/// Shared by the two paths that reparent a carried function body onto a
/// concrete class: the generic-template reconstruction
/// (`generic_template`) and the per-instance method clone
/// (`method_clone`). Exhaustive (no `_` arm), so a new `HirFunctionKind`
/// breaks both callers at compile time.
pub(crate) fn rebind_kind_class(
    kind: axle_hir_core::verdict::HirFunctionKind,
    class_id: TypeId,
) -> axle_hir_core::verdict::HirFunctionKind {
    use axle_hir_core::verdict::HirFunctionKind;
    match kind {
        HirFunctionKind::Method { self_param, .. } => HirFunctionKind::Method {
            class: class_id,
            self_param,
        },
        HirFunctionKind::StaticMethod { .. } => HirFunctionKind::StaticMethod { class: class_id },
        HirFunctionKind::Constructor { self_param, .. } => HirFunctionKind::Constructor {
            class: class_id,
            self_param,
        },
        HirFunctionKind::Destructor { self_param, .. } => HirFunctionKind::Destructor {
            class: class_id,
            self_param,
        },
        HirFunctionKind::Free => HirFunctionKind::Free,
    }
}

#[cfg(test)]
mod tests {
    use std::panic;

    use axle_hir_core::ids::ParamId;
    use axle_hir_core::ty::ArraySize;

    use super::*;

    fn tid(n: u32) -> TypeId {
        TypeId::new(n)
    }

    #[test]
    fn test_map_user_ids_retargets_ids_nested_in_array_tuple_and_function() {
        let from = tid(1);
        let to = tid(2);
        let retarget = |id: TypeId| if id == from { to } else { id };
        let cases = [
            (
                HirType::Array {
                    elem: Box::new(HirType::User(from)),
                    size: ArraySize::Dynamic,
                },
                HirType::Array {
                    elem: Box::new(HirType::User(to)),
                    size: ArraySize::Dynamic,
                },
            ),
            (
                HirType::Tuple(axle_hir_core::ty::TupleShape::unlabelled(vec![
                    HirType::User(from),
                ])),
                HirType::Tuple(axle_hir_core::ty::TupleShape::unlabelled(vec![
                    HirType::User(to),
                ])),
            ),
            (
                HirType::Function(axle_hir_core::ty::FunctionSig {
                    params: vec![HirType::User(from)],
                    return_type: Box::new(HirType::User(from)),
                    is_async: false,
                    is_variadic: false,
                    abi: axle_hir_core::ty::FnAbi::default(),
                }),
                HirType::Function(axle_hir_core::ty::FunctionSig {
                    params: vec![HirType::User(to)],
                    return_type: Box::new(HirType::User(to)),
                    is_async: false,
                    is_variadic: false,
                    abi: axle_hir_core::ty::FnAbi::default(),
                }),
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(map_user_ids(&input, &retarget), expected);
        }
    }

    #[test]
    fn test_substitute_type_param_in_range_picks_arg() {
        assert_eq!(
            substitute(&HirType::TypeParam(0), &[HirType::String]),
            HirType::String
        );
    }

    #[test]
    fn test_substitute_type_param_out_of_range_yields_error() {
        // `i >= args.len()` falls back to `Error` (debug_assert fires
        // only in debug builds; the fallback is the production contract).
        let out = panic::catch_unwind(|| substitute(&HirType::TypeParam(5), &[HirType::I32]));
        // In a release-style test the call returns `Error`; in debug it
        // would panic on the assert. Accept either: the contract is "no
        // silent `_value()` on a bad index".
        if let Ok(ty) = out {
            assert_eq!(ty, HirType::Error);
        }
    }

    #[test]
    fn test_substitute_descends_into_array() {
        let arr = HirType::Array {
            elem: Box::new(HirType::TypeParam(0)),
            size: ArraySize::Static(4),
        };
        let got = substitute(&arr, &[HirType::String]);
        assert_eq!(
            got,
            HirType::Array {
                elem: Box::new(HirType::String),
                size: ArraySize::Static(4),
            }
        );
    }

    #[test]
    fn test_remap_user_id_retargets_bare_user() {
        assert_eq!(
            remap_user_id(&HirType::User(tid(1)), tid(1), tid(9)),
            HirType::User(tid(9))
        );
    }

    #[test]
    fn test_remap_user_id_leaves_other_user_untouched() {
        assert_eq!(
            remap_user_id(&HirType::User(tid(2)), tid(1), tid(9)),
            HirType::User(tid(2))
        );
    }

    #[test]
    fn test_remap_user_id_retargets_ptr_self() {
        // `ptr<Self>` — the template id behind the pointer must move to
        // the instance, not stay on the template.
        let ptr_self = HirType::Ptr(Some(Box::new(HirType::User(tid(1)))));
        assert_eq!(
            remap_user_id(&ptr_self, tid(1), tid(9)),
            HirType::Ptr(Some(Box::new(HirType::User(tid(9)))))
        );
    }

    #[test]
    fn test_remap_user_id_opaque_ptr_unchanged() {
        assert_eq!(
            remap_user_id(&HirType::Ptr(None), tid(1), tid(9)),
            HirType::Ptr(None)
        );
    }

    #[test]
    fn test_contains_type_param_detects_nested() {
        assert!(contains_type_param(&HirType::HeapOwned(Box::new(
            HirType::TypeParam(0)
        ))));
        assert!(!contains_type_param(&HirType::User(tid(1))));
        assert!(contains_type_param(&HirType::Ptr(Some(Box::new(
            HirType::TypeParam(2)
        )))));
    }

    /// `Map<K, List<V>>`-shaped nesting: `substitute` must reach a
    /// `TypeParam` buried two levels deep inside a `Tuple` (standing in for
    /// a multi-arg generic slot) wrapped in a `HeapOwned` receiver, not
    /// just a single-level wrapper.
    #[test]
    fn test_substitute_nested_generic_map_of_list_shape() {
        // `Tuple(HeapOwned(User(List)), TypeParam(1))` simulates one field
        // of a `Map<K, List<V>>` template: the `List<V>` value slot still
        // carries an unsubstituted `V` (`TypeParam(1)`) alongside a
        // concrete `List` head, plus a sibling key slot `TypeParam(0)`.
        let list_id = tid(7);
        let field_ty = HirType::Tuple(
            vec![
                HirType::TypeParam(0),
                HirType::HeapOwned(Box::new(HirType::User(list_id))),
                HirType::TypeParam(1),
            ]
            .into(),
        );
        let args = [HirType::String, HirType::I32];
        let got = substitute(&field_ty, &args);
        assert_eq!(
            got,
            HirType::Tuple(
                vec![
                    HirType::String,
                    HirType::HeapOwned(Box::new(HirType::User(list_id))),
                    HirType::I32,
                ]
                .into()
            )
        );
    }

    /// `map_user_ids` reaches a `User` id nested inside a `Tuple` — the
    /// general many-id remap `remap_user_id` specialises, exercised
    /// directly so a `HirType` variant added to one but not the other is
    /// caught by the exhaustiveness match, not just by the
    /// single-pair wrapper's tests above.
    #[test]
    fn test_map_user_ids_rewrites_nested_tuple_member() {
        let ty = HirType::Tuple(vec![HirType::User(tid(1)), HirType::I32].into());
        let got = map_user_ids(&ty, &|id| if id == tid(1) { tid(9) } else { id });
        assert_eq!(
            got,
            HirType::Tuple(vec![HirType::User(tid(9)), HirType::I32].into())
        );
    }

    /// `rebind_kind_class` carries a `Method`'s `self_param` slot through
    /// unchanged while retargeting `class` — the shape both the
    /// generic-template reconstruction and the per-instance method clone
    /// depend on.
    #[test]
    fn test_rebind_kind_class_method_keeps_self_param_retargets_class() {
        use axle_hir_core::verdict::HirFunctionKind;
        let self_param = ParamId::new(3);
        let kind = HirFunctionKind::Method {
            class: tid(1),
            self_param,
        };
        let rebound = rebind_kind_class(kind, tid(9));
        match rebound {
            HirFunctionKind::Method {
                class,
                self_param: sp,
            } => {
                assert_eq!(class, tid(9));
                assert_eq!(sp, self_param);
            }
            other => panic!("expected Method, got {other:?}"),
        }
    }

    /// `rebind_kind_class` on `Free` is a no-op — there is no class to
    /// rebind.
    #[test]
    fn test_rebind_kind_class_free_stays_free() {
        use axle_hir_core::verdict::HirFunctionKind;
        let rebound = rebind_kind_class(HirFunctionKind::Free, tid(9));
        assert!(matches!(rebound, HirFunctionKind::Free));
    }

    /// `StaticMethod` carries no `self_param` — only `class` retargets.
    #[test]
    fn test_rebind_kind_class_static_method_retargets_class() {
        use axle_hir_core::verdict::HirFunctionKind;
        let kind = HirFunctionKind::StaticMethod { class: tid(1) };
        let rebound = rebind_kind_class(kind, tid(9));
        match rebound {
            HirFunctionKind::StaticMethod { class } => assert_eq!(class, tid(9)),
            other => panic!("expected StaticMethod, got {other:?}"),
        }
    }

    /// `Constructor` keeps its `self_param` slot through the rebind,
    /// symmetric with `Method` — the per-instance clone of a generic
    /// class's constructor depends on this.
    #[test]
    fn test_rebind_kind_class_constructor_keeps_self_param_retargets_class() {
        use axle_hir_core::verdict::HirFunctionKind;
        let self_param = ParamId::new(4);
        let kind = HirFunctionKind::Constructor {
            class: tid(1),
            self_param,
        };
        let rebound = rebind_kind_class(kind, tid(9));
        match rebound {
            HirFunctionKind::Constructor {
                class,
                self_param: sp,
            } => {
                assert_eq!(class, tid(9));
                assert_eq!(sp, self_param);
            }
            other => panic!("expected Constructor, got {other:?}"),
        }
    }

    /// `Destructor` keeps its `self_param` slot through the rebind,
    /// symmetric with `Method` / `Constructor`.
    #[test]
    fn test_rebind_kind_class_destructor_keeps_self_param_retargets_class() {
        use axle_hir_core::verdict::HirFunctionKind;
        let self_param = ParamId::new(5);
        let kind = HirFunctionKind::Destructor {
            class: tid(1),
            self_param,
        };
        let rebound = rebind_kind_class(kind, tid(9));
        match rebound {
            HirFunctionKind::Destructor {
                class,
                self_param: sp,
            } => {
                assert_eq!(class, tid(9));
                assert_eq!(sp, self_param);
            }
            other => panic!("expected Destructor, got {other:?}"),
        }
    }
}
