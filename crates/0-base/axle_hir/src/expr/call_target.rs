//! `HirCallTarget` (which callable a `Call` resolves to) and
//! `HirLValue` (left-hand side of an assignment / compound /
//! inc-dec). Kept in their own file because they're enums consumed
//! by every codegen call-site dispatcher and every ownership
//! lvalue-write walker — splitting them out from the payload structs
//! makes the call-site / lvalue surface obvious at a glance.

use super::vector_op::VectorOp;
use super::vector_shape::VectorShape;
use super::{signedness, AccessBytes, HirExpr, HirExprKind};
use crate::ids::{BuiltinId, FunctionId, ImportId, LocalId, MethodId, ParamId, TypeId};

/// Which callable a `Call` resolves to.
///
/// Variant support asymmetry: `Function` / `Method` / `Constructor`
/// / `Builtin` / `VectorBuiltin` / `Indirect` are fully supported.
/// `Import` is accepted by sema (so analysis on partial programs keeps
/// walking) but rejected by `axle_codegen::hir_codegen::expr::calls` with
/// `Unsupported(call_target_not_implemented(...))`. The HIR is
/// deliberately more expressive than the backend so link-time import
/// resolution can land independently without retooling the IR shape.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum HirCallTarget {
    /// Top-level function.
    Function(FunctionId),
    /// Method on a class.
    Method { class: TypeId, method: MethodId },
    /// Method invoked through a trait-typed receiver. Sema typed
    /// the receiver as `User(trait_id)` and resolved the call to the
    /// `method_index`-th entry of that trait's `methods` contract.
    /// The concrete body to run is selected at codegen via the
    /// receiver's runtime `__type_id` against `trait_dispatch_rows` —
    /// the receiver stays a plain object pointer (no fat pointer, zero
    /// ABI change). `trait_id` indexes `HirProgram::types`;
    /// `method_index` indexes `HirTypeDef::Trait.methods`.
    TraitMethod { trait_id: TypeId, method_index: u32 },
    /// Built-in function (`print`, `println`, …).
    Builtin(BuiltinId),
    /// Constructor for a class.
    Constructor(TypeId),
    /// SIMD vector op resolved by sema's `vector_builtins` dispatch
    /// (`f32x8.splat(0.0)`, `v.fma(a, b, c)`, `f32x8(1.0, …, 8.0)`, …).
    /// `shape` carries the lane element kind + lane count; `op` selects
    /// the builtin. Codegen lowers via
    /// `crates/3-codegen/axle_codegen/src/hir_codegen/vector_builtins/`.
    VectorBuiltin { shape: VectorShape, op: VectorOp },
    /// Indirect call through a function value — the callee expression is
    /// anything of `HirType::Function` (a `Local` / `Param` holding a
    /// lambda / function value, an `FnValue`, a field read). Codegen loads
    /// the pointer and emits an indirect call whose signature comes from the
    /// callee's stamped `FunctionSig`.
    Indirect(Box<HirExpr>),
    /// Imported symbol, resolved at link time. **Codegen rejects.**
    Import(ImportId),
}

impl HirCallTarget {
    /// The one function this target names, a `(class, method)` pair being
    /// resolved by `method`. `None` for a target that dispatches at run time or
    /// names no body: the canonical shape of [`HirProgram::resolve_call_fid`],
    /// kept here so a pass that holds the type table mutably resolves with its
    /// own method table instead of restating the match.
    ///
    /// [`HirProgram::resolve_call_fid`]: crate::HirProgram::resolve_call_fid
    pub fn named_function(
        &self,
        method: impl FnOnce(TypeId, MethodId) -> Option<FunctionId>,
    ) -> Option<FunctionId> {
        match self {
            HirCallTarget::Function(fid) => Some(*fid),
            HirCallTarget::Method {
                class,
                method: slot,
            } => method(*class, *slot),
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => None,
        }
    }

    /// `Some(id)` when this call resolves to a referenceable top-level
    /// function — the only target an editor can navigate to or build a
    /// call-hierarchy edge from by `FunctionId`. Methods carry a
    /// `(class, method)` pair (resolved via `HirProgram::resolve_method`)
    /// and the remaining variants have no stable function identity, so
    /// they return `None`.
    pub fn referenceable_function_id(&self) -> Option<FunctionId> {
        match self {
            HirCallTarget::Function(id) => Some(*id),
            HirCallTarget::Method { .. }
            | HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => None,
        }
    }

    /// The `(class, slot)` a method call names. A trait dispatch names no single
    /// body, and every other target is not a method.
    pub fn as_method(&self) -> Option<(TypeId, MethodId)> {
        match self {
            HirCallTarget::Method { class, method } => Some((*class, *method)),
            HirCallTarget::Function(_)
            | HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => None,
        }
    }

    /// The callee expression of an indirect call.
    pub fn indirect_callee(&self) -> Option<&HirExpr> {
        match self {
            HirCallTarget::Indirect(callee) => Some(callee),
            HirCallTarget::Function(_)
            | HirCallTarget::Method { .. }
            | HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Import(_) => None,
        }
    }

    /// `true` when this call is `__string_clone(..)` — a copy detached from its
    /// source, so whoever receives the result owns a buffer nobody else names.
    pub fn is_string_clone(&self) -> bool {
        let HirCallTarget::Builtin(id) = self else {
            return false;
        };
        crate::builtins::id_for(axle_common::abi::fn_name::STRING_CLONE) == Some(*id)
    }

    /// A short, stable name for this target — what a tool prints when it has
    /// to say *which call* a value was handed to.
    ///
    /// Each variant is named by its ids or by its kind, and the match is
    /// exhaustive on purpose (CONV-003): a `{:?}` fallback would print an
    /// `Indirect` call's whole callee sub-tree as if it were a name, and a
    /// variant added later would silently join it.
    pub fn describe(&self) -> String {
        match self {
            HirCallTarget::Function(f) => format!("fn#{}", f.0),
            HirCallTarget::Method { class, method } => {
                format!("method#{}.{}", class.0, method.0)
            }
            HirCallTarget::TraitMethod {
                trait_id,
                method_index,
            } => format!("trait#{}.{}", trait_id.0, method_index),
            HirCallTarget::Builtin(b) => format!("builtin#{b:?}"),
            HirCallTarget::Constructor(t) => format!("ctor#{}", t.0),
            HirCallTarget::VectorBuiltin { shape, op } => format!("vector#{shape:?}.{op:?}"),
            HirCallTarget::Indirect(_) => "indirect call".to_string(),
            HirCallTarget::Import(i) => format!("import#{}", i.0),
        }
    }
}

/// Left-hand side of an assignment / compound-assignment / inc-dec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum HirLValue {
    Local(LocalId),
    Param(ParamId),
    Field {
        receiver: Box<HirExpr>,
        index: u32,
        origin: TypeId,
        /// What the store may claim about its bytes — stamped by
        /// `axle_sema::hir_analyses::access_bytes`.
        #[serde(default)]
        bytes: AccessBytes,
    },
    Index {
        receiver: Box<HirExpr>,
        idx: Box<HirExpr>,
        /// Mirrors [`super::HirIndexExpr::idx_signedness`]. Stamped
        /// by `axle_sema::hir_analyses::index_signedness`
        /// so codegen reads the field instead of re-classifying the
        /// idx expression at the write site.
        idx_signedness: signedness::IndexSignedness,
        /// Mirrors [`super::HirIndexExpr::check`] — the bounds-guard
        /// policy for the write site, stamped by
        /// `bounds::check_index_access` at lowering.
        check: signedness::BoundsCheckPolicy,
        /// Mirrors [`super::HirIndexExpr::len_source`] — where this receiver's
        /// element count comes from, stamped at the same point and for the
        /// same reason.
        #[serde(default)]
        len_source: signedness::HirLenSource,
        /// What the store may claim about its bytes — stamped by
        /// `axle_sema::hir_analyses::access_bytes`.
        #[serde(default)]
        bytes: AccessBytes,
    },
    Deref(Box<HirExpr>),
    /// Sema emitted a diagnostic; this lvalue is invalid and must not
    /// reach codegen. Analogous to `HirExprKind::Error`.
    Error,
}

impl HirLValue {
    /// `Some(id)` when this lvalue is a bare local binding, else
    /// `None`. Lets write-tracking passes pull the local out without
    /// re-matching the `HirLValue::Local` variant inline.
    pub fn as_local(&self) -> Option<LocalId> {
        if let HirLValue::Local(id) = self {
            Some(*id)
        } else {
            None
        }
    }

    /// The local a write through this lvalue lands in: the local itself, or
    /// an element of it. `None` for a field, a dereference, a parameter or an
    /// element of anything else.
    pub fn local_root(&self) -> Option<LocalId> {
        match self {
            HirLValue::Local(id) => Some(*id),
            HirLValue::Index { receiver, .. } => {
                if let HirExprKind::Local(id) = receiver.kind {
                    Some(id)
                } else {
                    None
                }
            }
            HirLValue::Param(_)
            | HirLValue::Field { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => None,
        }
    }

    /// The local whose **own slot** an element write through this lvalue
    /// redefines, or `None` when the bytes sit behind a buffer pointer.
    ///
    /// The static extent decides it. A `T[N]` is inline in whatever holds it —
    /// the binding, or a struct / array nested inline in the binding — so
    /// `a[i] = v` and `o.mem[i] = v` write bytes of that slot: a cache holding
    /// the slot's whole value is stale afterwards. `T[]`, `HeapOwned<T>`,
    /// `Borrow<T>`, a raw `ptr<T>` and a `Deref` keep a buffer pointer in the
    /// slot instead, and an element write through one leaves the slot's own
    /// value alone. A static-array parameter is the ABI's opaque pointer too:
    /// its slot holds the caller's buffer address, not the buffer.
    ///
    /// The walk is iterative and stays inside this method: a named helper over
    /// `&HirExpr` would be a fact derivation a caller could spell from codegen,
    /// which CONV-001 sends to a reader in `hir_codegen/read/` instead.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn inline_index_root(&self) -> Option<LocalId> {
        let HirLValue::Index { receiver, .. } = self else {
            return None;
        };
        // The gate belongs to the indexed receiver alone: the walk below
        // crosses struct and nested-array parents, which are not arrays.
        if !receiver.ty.is_static_array() {
            return None;
        }
        let mut place: &HirExpr = receiver.as_ref();
        loop {
            match &place.kind {
                HirExprKind::Local(id) if !place.ty.slot_holds_buffer_pointer() => {
                    return Some(*id);
                }
                HirExprKind::Field(field) if !field.receiver.ty.slot_holds_buffer_pointer() => {
                    place = field.receiver.as_ref();
                }
                HirExprKind::Index(index) if index.receiver.ty.is_static_array() => {
                    place = index.receiver.as_ref();
                }
                _ => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::expr::vector_op::VectorOp;
    use crate::expr::vector_shape::{VectorElem, VectorShape};
    use crate::ids::HirNodeId;
    use crate::ty::HirType;

    #[test]
    fn referenceable_function_id_only_for_function_target() {
        assert_eq!(
            HirCallTarget::Function(FunctionId::new(7)).referenceable_function_id(),
            Some(FunctionId::new(7))
        );
    }

    #[test]
    fn referenceable_function_id_none_for_non_function_targets() {
        let shape = VectorShape::new(VectorElem::F32, 8);
        let non_function = [
            HirCallTarget::Method {
                class: TypeId::new(1),
                method: MethodId::new(0),
            },
            HirCallTarget::TraitMethod {
                trait_id: TypeId::new(1),
                method_index: 0,
            },
            HirCallTarget::Builtin(BuiltinId::new(0)),
            HirCallTarget::Constructor(TypeId::new(1)),
            HirCallTarget::VectorBuiltin {
                shape,
                op: VectorOp::Splat,
            },
            HirCallTarget::Indirect(Box::new(HirExpr::error(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::Unit,
            ))),
            HirCallTarget::Import(ImportId::new(0)),
        ];
        for t in non_function {
            assert_eq!(t.referenceable_function_id(), None, "{t:?}");
        }
    }

    #[test]
    fn as_local_extracts_only_local_lvalue() {
        assert_eq!(
            HirLValue::Local(LocalId::new(3)).as_local(),
            Some(LocalId::new(3))
        );
        assert_eq!(HirLValue::Param(ParamId::new(0)).as_local(), None);
        assert_eq!(HirLValue::Error.as_local(), None);
    }
}

#[cfg(test)]
mod call_target_tests {
    use super::*;

    /// Every target names itself by its ids or its kind, and an indirect
    /// call by the fact that it is one: its callee is a whole expression
    /// tree, and dumping that as a "name" is what the exhaustive match
    /// replaced.
    #[test]
    fn test_describe_names_every_target_without_dumping_a_subtree() {
        let cases = [
            (HirCallTarget::Function(FunctionId::new(7)), "fn#7"),
            (
                HirCallTarget::Method {
                    class: TypeId::new(2),
                    method: MethodId::new(3),
                },
                "method#2.3",
            ),
            (
                HirCallTarget::TraitMethod {
                    trait_id: TypeId::new(4),
                    method_index: 1,
                },
                "trait#4.1",
            ),
            (HirCallTarget::Constructor(TypeId::new(9)), "ctor#9"),
            (HirCallTarget::Import(ImportId::new(5)), "import#5"),
        ];
        for (target, expected) in cases {
            assert_eq!(target.describe(), expected);
        }
    }
}
