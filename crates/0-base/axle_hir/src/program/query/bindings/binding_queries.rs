//! The questions asked of a binding — a parameter or a local — and the one
//! constructor each has.
//!
//! Separate from the struct definitions in [`crate::program::model::binding`] for the reason
//! the definitions are long: every analysis-phase field there carries the
//! decision it records, and the answers built *from* those fields are a
//! different responsibility. Entry: a binding. Exit: a fact about it, folded
//! from its type and its stamps; nothing here mutates.

use axle_common::abi::fn_name;
use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir_core::ids::{LocalId, ParamId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ParamAbiAttrs;

use crate::program::{HirLocal, HirParameter};

impl HirParameter {
    /// `true` for an `own` parameter of a dynamic array type: the only slot whose
    /// elements the callee may come to own.
    pub fn is_own_dynamic_array(&self) -> bool {
        self.ownership.retains_argument() && self.ty.is_dynamic_array()
    }

    /// Whether the slot of the parameter holds the address of its value, so that a bare use
    /// of it loads: what [`ParamPassing`](axle_hir_core::verdict::ParamPassing) says of a
    /// struct, and every `T[N]`.
    pub fn arrives_as_an_address(&self) -> bool {
        self.passing.is_through_pointer() || self.ty.peel_nullable().is_static_array()
    }

    /// The name the parameter binds, or `None` for a `_` parameter: it keeps
    /// its slot and binds nothing, so two of them share the spelling and
    /// neither may be named downstream.
    pub fn bound_name(&self) -> Option<&str> {
        (self.name != fn_name::DISCARD_PARAM).then_some(self.name.as_str())
    }

    /// Build the implicit `self` parameter for an instance method
    /// on `class`. Uses [`ParamId::new(0)`] (always the first slot),
    /// the canonical `SELF_PARAM_NAME`, and `OwnershipKind::Borrowed`.
    /// Mirrors the spelling sema's HIR builder emits, so call sites
    /// that need the same shape (the preregister-signatures pass, the
    /// stdlib synthesiser, ad-hoc tests) reach for one constructor
    /// instead of redeclaring every field. The `ty` is the by-value
    /// `User(class)`; the emission sites that pass `self` as a pointer
    /// (instance-method / constructor / destructor bodies) use
    /// [`Self::self_ptr`] instead.
    pub fn self_param(class: TypeId, span: Span) -> Self {
        Self {
            id: ParamId::new(0),
            name: naming::SELF_PARAM_NAME.to_string(),
            ty: HirType::User(class),
            ownership: OwnershipKind::Borrowed,
            span,
            ..Default::default()
        }
    }

    /// [`Self::self_param`] in its pointer shape —
    /// `HeapOwned<User(class)>`. The single source of the form every
    /// emitted instance-method / constructor / destructor body carries:
    /// the receiver crosses the ABI as a pointer and its field
    /// accesses GEP through it. The by-value [`Self::self_param`]
    /// remains only for the pre-registration placeholder (rewritten in
    /// pass 3) and for stdlib handle-class ctors, whose synthetic
    /// `self` is stripped from the native stub's signature.
    pub fn self_ptr(class: TypeId, span: Span) -> Self {
        Self {
            ty: HirType::HeapOwned(Box::new(HirType::User(class))),
            ..Self::self_param(class, span)
        }
    }

    /// A parameter carrying its identity, type and ownership, with every ABI
    /// attribute at the type-derived default (`param_abi_attrs::run` stamps
    /// the rest). Chain [`with_noalias`](Self::with_noalias) for the one
    /// attribute that comes from a source annotation rather than the type.
    pub fn new(
        id: ParamId,
        name: String,
        ty: HirType,
        ownership: OwnershipKind,
        span: Span,
    ) -> Self {
        Self {
            id,
            name,
            ty,
            ownership,
            span,
            ..Default::default()
        }
    }

    /// Carry the source `@noalias` annotation — the sole ABI attribute set
    /// from syntax, not derived from the type by `param_abi_attrs::run`.
    pub fn with_noalias(mut self, noalias: bool) -> Self {
        self.set_abi_attrs(ParamAbiAttrs {
            noalias,
            ..self.abi_attrs
        });
        self
    }
}

impl HirLocal {
    /// A binding with real `(id, name, ty, span)` and every analysis-phase
    /// field (`slot_class`, `owns_ffi_string`, `frame_reclaims_owned_graph`,
    /// `static_buf_count`, `load_nonnull`) at its `Default` — the shape every
    /// lowering site builds before the slot-class / ffi-string / static-buffer
    /// passes stamp the rest. Mirrors [`crate::program::HirParameter::new`].
    pub fn new(id: LocalId, name: String, ty: HirType, span: Span) -> Self {
        Self {
            id,
            name,
            ty,
            span,
            ..Default::default()
        }
    }
}

#[cfg(test)]
#[path = "binding_queries_tests.rs"]
mod binding_queries_tests;
