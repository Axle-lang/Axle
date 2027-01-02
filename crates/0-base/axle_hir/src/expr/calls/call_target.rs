//! [`HirCallTarget`] (which callable a `Call` resolves to) and
//! [`HirLValue`] (left-hand side of an assignment / compound /
//! inc-dec).
//!
//! Kept in their own file because they're enums consumed by every codegen
//! call-site dispatcher and every ownership lvalue-write walker — splitting
//! them out from the payload structs makes the call-site / lvalue surface
//! obvious at a glance.

use std::sync::OnceLock;

use axle_common::word_access::{self, WordGuard};
use axle_hir_core::ids::{BuiltinId, FunctionId, ImportId, LocalId, MethodId, ParamId, TypeId};
use axle_hir_core::positions::{FieldIndex, TraitMethodIndex};
use axle_hir_core::stamp::Stamped;
use axle_hir_core::tables::builtins::{builtin_written_argument, word_intrinsic};
use axle_hir_core::vector::{VectorOp, VectorShape};
use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

use crate::expr::{HirExpr, HirExprKind};

/// Which callable a `Call` resolves to.
///
/// Variant support asymmetry: `Function` / `Method` / `Constructor`
/// / `Builtin` / `VectorBuiltin` / `Indirect` are fully supported.
/// `Import` is accepted by sema (so analysis on partial programs keeps
/// walking) but rejected by `axle_codegen_lowering::expr::calls` with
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
    ///
    /// The concrete body to run is selected at codegen via the
    /// receiver's runtime `__type_id` against `trait_dispatch_rows` —
    /// the receiver stays a plain object pointer (no fat pointer, zero
    /// ABI change). `trait_id` indexes `HirProgram::types`;
    /// `method_index` indexes `HirTypeDef::Trait.methods`.
    TraitMethod {
        trait_id: TypeId,
        method_index: TraitMethodIndex,
    },
    /// Built-in function (`print`, `println`, …).
    Builtin(BuiltinId),
    /// Constructor for a class.
    Constructor(TypeId),
    /// SIMD vector op resolved by sema's `vector_builtins` dispatch
    /// (`f32x8::splat(0.0)`, `v.fma(a, b, c)`, `f32x8(1.0, …, 8.0)`, …).
    /// `shape` carries the lane element kind + lane count; `op` selects
    /// the builtin. Codegen lowers via
    /// `crates/3-codegen/axle_codegen_lowering/src/vector_builtins/`.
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
    /// [`HirProgram::resolve_call_fid`]: crate::program::HirProgram::resolve_call_fid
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

    /// Whether the target names one body, free or a class's, rather than a
    /// run-time dispatch or an operation with none.
    pub fn names_a_body(&self) -> bool {
        match self {
            HirCallTarget::Function(_) | HirCallTarget::Method { .. } => true,
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => false,
        }
    }

    /// `Some(id)` when this call resolves to a referenceable top-level
    /// function — the only target an editor can navigate to or build a
    /// call-hierarchy edge from by [`FunctionId`].
    ///
    /// Methods carry a `(class, method)` pair (resolved via
    /// `HirProgram::resolve_method`) and the remaining variants have no
    /// stable function identity, so they return `None`.
    pub fn referenceable_function_id(&self) -> Option<FunctionId> {
        self.named_function(|_, _| None)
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

    /// The position of the argument a call with no body writes through: the
    /// buffer of a vector `store` / `storeCompressed`, or of a word store.
    ///
    /// `None` for a target that names a body or a contract, whose parameters'
    /// `mut` already says what it writes, and for a body-less call that writes
    /// nothing it is handed. Read by [`crate::program::HirProgram::lent_arguments`], so the
    /// two ownership checks that ask "does this call write that parameter" see
    /// a buffer store the way they see an element assignment.
    pub fn written_argument(&self) -> Option<usize> {
        match self {
            HirCallTarget::Builtin(id) => builtin_written_argument(*id),
            HirCallTarget::VectorBuiltin { op, .. } => op.written_buffer_argument(),
            HirCallTarget::Function(_)
            | HirCallTarget::Method { .. }
            | HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Constructor(_)
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => None,
        }
    }

    /// `true` when this call is `__string_clone(..)` — a copy detached from its
    /// source, so whoever receives the result owns a buffer nobody else names.
    pub fn is_string_clone(&self) -> bool {
        let HirCallTarget::Builtin(id) = self else {
            return false;
        };
        string_clone_builtin() == Some(*id)
    }

    /// `true` when this call is a word-access builtin whose table row keeps its
    /// bounds guard.
    pub fn is_checked_word_access(&self) -> bool {
        let HirCallTarget::Builtin(id) = self else {
            return false;
        };
        word_intrinsic(*id).is_some_and(|word| word.access.guard == WordGuard::Checked)
    }

    /// Whether argument `index` is read by the operation itself, once the others are
    /// evaluated: the buffer of a word access and its length, two reads of one place that an
    /// argument may reassign.
    pub fn reads_at_use(&self, index: usize) -> bool {
        let HirCallTarget::Builtin(id) = self else {
            return false;
        };
        let is_read_last = matches!(
            index,
            word_access::BUFFER_ARGUMENT | word_access::LENGTH_ARGUMENT
        );
        is_read_last && word_intrinsic(*id).is_some()
    }

    /// `true` when this call is `__string_byte_len(..)`, the header read behind
    /// `string.byteLength`: it touches no state a caller could see change.
    pub fn is_string_byte_length(&self) -> bool {
        matches!(self, HirCallTarget::Builtin(id) if string_byte_len_builtin() == Some(*id))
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
            HirCallTarget::Function(f) => format!("fn#{f}"),
            HirCallTarget::Method { class, method } => {
                format!("method#{}.{}", class, method)
            }
            HirCallTarget::TraitMethod {
                trait_id,
                method_index,
            } => format!("trait#{}.{}", trait_id, method_index),
            HirCallTarget::Builtin(b) => format!("builtin#{b}"),
            HirCallTarget::Constructor(t) => format!("ctor#{t}"),
            HirCallTarget::VectorBuiltin { shape, op } => {
                format!("vector#{}.{op:?}", shape.name())
            }
            HirCallTarget::Indirect(_) => "indirect call".to_string(),
            HirCallTarget::Import(i) => format!("import#{i}"),
        }
    }
}

/// The id of `__string_clone`, resolved once: the builtin table is static, and
/// the copy check asks it for every call a program makes.
fn string_clone_builtin() -> Option<BuiltinId> {
    static STRING_CLONE_ID: OnceLock<Option<BuiltinId>> = OnceLock::new();
    *STRING_CLONE_ID.get_or_init(|| {
        axle_hir_core::tables::builtins::id_for(axle_common::abi::fn_name::STRING_CLONE)
    })
}

/// The id of `__string_byte_len`, resolved once for the same reason.
fn string_byte_len_builtin() -> Option<BuiltinId> {
    static STRING_BYTE_LEN_ID: OnceLock<Option<BuiltinId>> = OnceLock::new();
    *STRING_BYTE_LEN_ID.get_or_init(|| {
        axle_hir_core::tables::builtins::id_for(axle_common::abi::fn_name::STRING_BYTE_LEN)
    })
}

/// Left-hand side of an assignment / compound-assignment / inc-dec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum HirLValue {
    Local(LocalId),
    Param(ParamId),
    Field {
        receiver: Box<HirExpr>,
        index: FieldIndex,
        origin: TypeId,
        /// What the store may claim about its bytes — stamped by
        /// `axle_sema_passes::hir_analyses::access_bytes`.
        #[serde(default)]
        bytes: AccessBytes,
    },
    Index {
        receiver: Box<HirExpr>,
        idx: Box<HirExpr>,
        /// Mirrors [`crate::expr::HirIndexExpr::idx_signedness`]. Stamped
        /// by `axle_sema_passes::hir_analyses::index_signedness`
        /// so codegen reads the field instead of re-classifying the
        /// idx expression at the write site.
        idx_signedness: IndexSignedness,
        /// Mirrors [`crate::expr::HirIndexExpr::check`] — the bounds-guard
        /// policy for the write site and the system that concluded it,
        /// written through [`HirLValue::set_index_check`] alone and put back
        /// through [`HirLValue::withdraw_index_symbolic_length_proof`] alone.
        check: Stamped<BoundsCheckPolicy>,
        /// Mirrors [`crate::expr::HirIndexExpr::len_source`] — where this receiver's
        /// element count comes from, stamped at the same point and for the
        /// same reason.
        #[serde(default)]
        len_source: HirLenSource,
        /// What the store may claim about its bytes — stamped by
        /// `axle_sema_passes::hir_analyses::access_bytes`.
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
    /// re-matching the [`HirLValue::Local`] variant inline.
    pub fn as_local(&self) -> Option<LocalId> {
        if let HirLValue::Local(id) = self {
            Some(*id)
        } else {
            None
        }
    }

    /// Whether a store here lands in memory the frame does not hold alone: a
    /// field, an element, a pointee, or the caller's own value, which is what the
    /// name of a parameter is wherever it can be stored into (`mut p : Pair`).
    ///
    /// The slot of a local dies with the frame. Memory may be read back
    /// through another name and may outlive the frame, so this one answer settles
    /// that the store is a memory write, that it makes a move of the value it
    /// takes, and that a heap value stored here escapes.
    ///
    /// An invalid target counts as memory: taking an escape for a frame-scoped
    /// store would hand out a dangling pointer or free an object twice.
    pub fn is_memory_place(&self) -> bool {
        match self {
            HirLValue::Param(_)
            | HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => true,
            HirLValue::Local(_) => false,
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
    /// the slot's whole value is stale afterwards.
    ///
    /// `T[]`, `HeapOwned<T>`, `Borrow<T>`, a raw `ptr<T>` and a `Deref` keep a
    /// buffer pointer in the slot instead, and an element write through one
    /// leaves the slot's own value alone. A static-array parameter is the ABI's
    /// opaque pointer too: its slot holds the caller's buffer address, not the
    /// buffer.
    ///
    /// The walk is iterative and stays inside this method: a named helper over
    /// `&HirExpr` would be a fact derivation a caller could spell from
    /// codegen, which CONV-001 sends to a reader in `axle_codegen_lowering/src/read/`
    /// instead.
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
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::{ArraySize, HirType};
    use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};

    use super::*;
    use crate::expr::{HirFieldExpr, HirIndexExpr};

    #[test]
    fn test_is_memory_place_separates_a_binding_from_what_it_reaches() {
        let binding = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        );
        let field = HirLValue::Field {
            receiver: Box::new(binding.clone()),
            index: FieldIndex::new(0),
            origin: TypeId::new(1),
            bytes: AccessBytes::default(),
        };
        let places = [
            field,
            HirLValue::Deref(Box::new(binding)),
            HirLValue::Param(ParamId::new(0)),
            HirLValue::Error,
        ];
        for place in places {
            assert!(place.is_memory_place(), "{place:?}");
        }
        assert!(!HirLValue::Local(LocalId::new(0)).is_memory_place());
    }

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
                method_index: TraitMethodIndex::new(0),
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

    const LOCAL_ARRAY: u32 = 1;
    const LOCAL_RECORD: u32 = 2;
    const LOCAL_DYNAMIC: u32 = 3;
    const RECORD_CLASS: TypeId = TypeId::new(4);
    const ARRAY_LEN: u64 = 4;
    const CLASS: TypeId = TypeId::new(5);
    const SLOT: MethodId = MethodId::new(6);
    const BUILTIN: BuiltinId = BuiltinId::new(3);
    const UNRELATED_FUNCTION: FunctionId = FunctionId::new(99);
    const FIRST_FIELD: FieldIndex = FieldIndex::new(0);

    fn expr_of(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn local_of(id: u32, ty: HirType) -> HirExpr {
        expr_of(HirExprKind::Local(LocalId::new(id)), ty)
    }

    fn zero_index() -> Box<HirExpr> {
        Box::new(expr_of(HirExprKind::IntLiteral(0), HirType::I64))
    }

    fn static_array_of(elem: HirType) -> HirType {
        HirType::Array {
            elem: Box::new(elem),
            size: ArraySize::Static(ARRAY_LEN),
        }
    }

    fn dynamic_array_of(elem: HirType) -> HirType {
        HirType::Array {
            elem: Box::new(elem),
            size: ArraySize::Dynamic,
        }
    }

    fn index_expr(receiver: HirExpr, ty: HirType) -> HirExpr {
        expr_of(
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(receiver),
                idx: zero_index(),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: Default::default(),
                bytes: Default::default(),
            }),
            ty,
        )
    }

    fn index_lvalue(receiver: HirExpr) -> HirLValue {
        HirLValue::Index {
            receiver: Box::new(receiver),
            idx: zero_index(),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: Default::default(),
            bytes: Default::default(),
        }
    }

    /// A read of field `FIRST_FIELD` of a record whose own type is `record_ty`.
    fn record_field(record_ty: HirType, field_ty: HirType) -> HirExpr {
        expr_of(
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(local_of(LOCAL_RECORD, record_ty)),
                FIRST_FIELD,
                RECORD_CLASS,
            )),
            field_ty,
        )
    }

    #[test]
    fn test_named_function_direct_target_names_itself_without_asking_the_table() {
        let target = HirCallTarget::Function(FunctionId::new(7));
        assert_eq!(target.named_function(|_, _| None), Some(FunctionId::new(7)));
    }

    #[test]
    fn test_named_function_method_target_asks_the_table_for_its_class_and_slot() {
        let target = HirCallTarget::Method {
            class: CLASS,
            method: SLOT,
        };
        let resolved = target.named_function(|class, slot| {
            (class == CLASS && slot == SLOT).then_some(FunctionId::new(9))
        });
        assert_eq!(resolved, Some(FunctionId::new(9)));
    }

    /// A target that dispatches at run time, or names no body, has no function to
    /// name: the table's answer for any pair must not leak through.
    #[test]
    fn test_named_function_targets_without_one_body_name_nothing() {
        let targets = [
            HirCallTarget::TraitMethod {
                trait_id: CLASS,
                method_index: TraitMethodIndex::new(0),
            },
            HirCallTarget::Indirect(Box::new(expr_of(HirExprKind::SelfExpr, HirType::Unit))),
            HirCallTarget::Import(ImportId::new(0)),
        ];
        for target in targets {
            assert_eq!(
                target.named_function(|_, _| Some(UNRELATED_FUNCTION)),
                None,
                "{target:?}"
            );
        }
    }

    #[test]
    fn test_as_method_method_target_yields_its_pair_and_a_function_yields_none() {
        let method = HirCallTarget::Method {
            class: CLASS,
            method: SLOT,
        };
        assert_eq!(method.as_method(), Some((CLASS, SLOT)));
        assert_eq!(
            HirCallTarget::Function(FunctionId::new(0)).as_method(),
            None
        );
    }

    #[test]
    fn test_indirect_callee_yields_the_callee_only_for_an_indirect_call() {
        let indirect = HirCallTarget::Indirect(Box::new(local_of(LOCAL_ARRAY, HirType::I32)));
        let callee = indirect
            .indirect_callee()
            .expect("an indirect call names its callee");
        assert!(matches!(callee.kind, HirExprKind::Local(id) if id == LocalId::new(LOCAL_ARRAY)));
        assert!(HirCallTarget::Function(FunctionId::new(0))
            .indirect_callee()
            .is_none());
    }

    #[test]
    fn test_is_string_byte_length_only_the_length_builtin_answers_true() {
        let length_id =
            axle_hir_core::tables::builtins::id_for(axle_common::abi::fn_name::STRING_BYTE_LEN)
                .expect("the byte-length builtin is registered");
        let clone_id =
            axle_hir_core::tables::builtins::id_for(axle_common::abi::fn_name::STRING_CLONE)
                .expect("the clone builtin is registered");
        assert!(HirCallTarget::Builtin(length_id).is_string_byte_length());
        assert!(!HirCallTarget::Builtin(clone_id).is_string_byte_length());
        assert!(!HirCallTarget::Function(FunctionId::new(0)).is_string_byte_length());
    }

    #[test]
    fn test_is_string_clone_only_the_clone_builtin_answers_true() {
        let clone_id =
            axle_hir_core::tables::builtins::id_for(axle_common::abi::fn_name::STRING_CLONE)
                .expect("the clone builtin is registered");
        let other_id =
            axle_hir_core::tables::builtins::id_for(axle_common::abi::fn_name::STRING_BYTE_AT)
                .expect("the byte-at builtin is registered");
        assert!(HirCallTarget::Builtin(clone_id).is_string_clone());
        assert!(!HirCallTarget::Builtin(other_id).is_string_clone());
        assert!(!HirCallTarget::Function(FunctionId::new(0)).is_string_clone());
    }

    /// An indirect call names itself by being one. Its callee is a whole
    /// expression tree, and dumping that as a name is what the fixed word avoids.
    #[test]
    fn test_describe_indirect_call_is_a_fixed_word_whatever_the_callee() {
        let target = HirCallTarget::Indirect(Box::new(local_of(LOCAL_ARRAY, HirType::I32)));
        assert_eq!(target.describe(), "indirect call");
    }

    /// The lane shape is named the way the source spells it, as every other
    /// name in the tool output is a short stable token.
    #[test]
    fn test_describe_vector_builtin_names_the_lane_shape_and_the_op() {
        let target = HirCallTarget::VectorBuiltin {
            shape: VectorShape::new(VectorElem::F32, 8),
            op: VectorOp::Splat,
        };
        assert_eq!(target.describe(), "vector#f32x8.Splat");
    }

    /// Builtins are named by their number, like the `fn#N` and `method#C.M`
    /// forms, not by their Debug rendering.
    #[test]
    fn test_describe_builtin_names_its_number() {
        let target = HirCallTarget::Builtin(BUILTIN);
        assert_eq!(target.describe(), "builtin#3");
    }

    #[test]
    fn test_local_root_local_and_element_of_a_local_name_the_local() {
        assert_eq!(
            HirLValue::Local(LocalId::new(LOCAL_ARRAY)).local_root(),
            Some(LocalId::new(LOCAL_ARRAY))
        );
        let element = index_lvalue(local_of(LOCAL_ARRAY, static_array_of(HirType::I32)));
        assert_eq!(element.local_root(), Some(LocalId::new(LOCAL_ARRAY)));
    }

    /// An element of a field is written into the record's bytes, not the local
    /// that holds the record: the local is not the root of that write.
    #[test]
    fn test_local_root_element_of_a_field_is_none() {
        let element = index_lvalue(record_field(
            HirType::User(RECORD_CLASS),
            static_array_of(HirType::I32),
        ));
        assert_eq!(element.local_root(), None);
    }

    #[test]
    fn test_local_root_param_field_deref_and_error_are_none() {
        let base = || local_of(LOCAL_ARRAY, HirType::I32);
        let lvalues = [
            HirLValue::Param(ParamId::new(0)),
            HirLValue::Field {
                receiver: Box::new(base()),
                index: FIRST_FIELD,
                origin: RECORD_CLASS,
                bytes: Default::default(),
            },
            HirLValue::Deref(Box::new(base())),
            HirLValue::Error,
        ];
        for lvalue in &lvalues {
            assert_eq!(lvalue.local_root(), None, "{lvalue:?}");
        }
    }

    #[test]
    fn test_inline_index_root_static_array_local_is_its_own_root() {
        let element = index_lvalue(local_of(LOCAL_ARRAY, static_array_of(HirType::I32)));
        assert_eq!(element.inline_index_root(), Some(LocalId::new(LOCAL_ARRAY)));
    }

    /// A dynamic array keeps a buffer pointer in its slot, so an element write
    /// lands behind that pointer and redefines no bytes of the slot itself.
    #[test]
    fn test_inline_index_root_dynamic_array_local_is_refused() {
        let element = index_lvalue(local_of(LOCAL_DYNAMIC, dynamic_array_of(HirType::I32)));
        assert_eq!(element.inline_index_root(), None);
    }

    #[test]
    fn test_inline_index_root_static_array_in_a_record_walks_to_the_record() {
        let element = index_lvalue(record_field(
            HirType::User(RECORD_CLASS),
            static_array_of(HirType::I32),
        ));
        assert_eq!(
            element.inline_index_root(),
            Some(LocalId::new(LOCAL_RECORD))
        );
    }

    /// A record reached through an owned pointer keeps its bytes behind that
    /// pointer, so the record's slot is not the one the write redefines.
    #[test]
    fn test_inline_index_root_record_behind_an_owned_pointer_is_refused() {
        let owned = HirType::HeapOwned(Box::new(HirType::User(RECORD_CLASS)));
        let element = index_lvalue(record_field(owned, static_array_of(HirType::I32)));
        assert_eq!(element.inline_index_root(), None);
    }

    #[test]
    fn test_inline_index_root_nested_static_array_walks_to_the_local() {
        let row = static_array_of(HirType::I32);
        let inner = index_expr(local_of(LOCAL_ARRAY, static_array_of(row.clone())), row);
        assert_eq!(
            index_lvalue(inner).inline_index_root(),
            Some(LocalId::new(LOCAL_ARRAY))
        );
    }

    #[test]
    fn test_inline_index_root_row_of_a_dynamic_outer_array_is_refused() {
        let row = static_array_of(HirType::I32);
        let inner = index_expr(local_of(LOCAL_DYNAMIC, dynamic_array_of(row.clone())), row);
        assert_eq!(index_lvalue(inner).inline_index_root(), None);
    }

    #[test]
    fn test_inline_index_root_plain_local_write_has_no_index_root() {
        assert_eq!(
            HirLValue::Local(LocalId::new(LOCAL_ARRAY)).inline_index_root(),
            None
        );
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
                    method_index: TraitMethodIndex::new(1),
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

#[cfg(test)]
#[path = "call_target_shape_tests.rs"]
mod call_target_shape_tests;
