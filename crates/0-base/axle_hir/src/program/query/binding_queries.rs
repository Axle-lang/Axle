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

use crate::ids::{LocalId, ParamId, TypeId};
use crate::naming;
use crate::program::{HirLocal, HirParameter, ParamAbiAttrs};
use crate::ty::HirType;

impl HirParameter {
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
    /// `static_buf_count`, `load_nonnull`) at its `Default` — the shape every lowering site builds
    /// before the slot-class / ffi-string / static-buffer passes stamp the
    /// rest. Mirrors [`crate::HirParameter::new`].
    pub fn new(id: LocalId, name: String, ty: HirType, span: Span) -> Self {
        Self {
            id,
            name,
            ty,
            span,
            ..Default::default()
        }
    }

    /// Whether this binding owns heap storage the compiler owes a release for.
    ///
    /// Two facts, and each lives where it belongs:
    /// [`HirType::names_heap_storage`] answers for the type, and
    /// [`Self::static_buf_count`] is the stamp that says this binding's array
    /// was promoted to inline frame storage — which nothing releases, because
    /// the frame reclaims it.
    pub fn owns_heap_storage(&self) -> bool {
        let promoted_inline = self.static_buf_count.is_some();
        self.ty.names_heap_storage() && !promoted_inline
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ty::ArraySize;

    fn local(ty: HirType) -> HirLocal {
        HirLocal::new(LocalId::new(0), "b".to_string(), ty, Span::dummy())
    }

    fn dyn_arr() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }
    }

    /// The three shapes that name heap storage, read through `Nullable`: a
    /// nullable owner still owns what it holds when it holds something.
    #[test]
    fn test_owns_heap_storage_holds_for_owned_string_and_dynamic_array() {
        assert!(local(HirType::HeapOwned(Box::new(HirType::I32))).owns_heap_storage());
        assert!(local(HirType::String).owns_heap_storage());
        assert!(local(dyn_arr()).owns_heap_storage());
        assert!(local(HirType::Nullable(Box::new(HirType::String))).owns_heap_storage());
    }

    /// What owns nothing: a borrow and an arena reference by construction, a
    /// share because its discipline is balancing rather than one release, a
    /// static array because it is the frame's, and every scalar for want of
    /// storage. A leak list that reported these would be read once.
    #[test]
    fn test_owns_heap_storage_is_false_for_borrowed_shared_and_inline_shapes() {
        assert!(!local(HirType::Borrow(Box::new(HirType::I32))).owns_heap_storage());
        assert!(!local(HirType::HeapShared(Box::new(HirType::I32))).owns_heap_storage());
        assert!(!local(HirType::I64).owns_heap_storage());
        assert!(!local(HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(4),
        })
        .owns_heap_storage());
    }

    /// The stamp is the only thing that tells a promoted buffer from a heap
    /// one: the type says `T[]` either way, and the frame reclaims what was
    /// promoted, so a release would be a free of a frame address.
    #[test]
    fn test_owns_heap_storage_is_false_for_a_buffer_promoted_to_inline_storage() {
        let mut promoted = local(dyn_arr());
        promoted.static_buf_count = Some(16);
        assert!(!promoted.owns_heap_storage());
        assert!(
            promoted.ty.names_heap_storage(),
            "the type alone still names heap storage — the stamp is what decides"
        );
    }
}
