//! The layout an author declared for a type, when they declared one.
//!
//! Pipeline role: written by `axle_sema::hir_builder::type_def` at the
//! single point an `extern "<abi>"` type declaration is read, and by the
//! `@packed` annotation beside it; read by `hir_analyses::field_layout`
//! to pick the policy it hands the layout solver, and by
//! `hir_analyses::field_inline` to refuse folding a child through either
//! side of such a field.
//!
//! A type absent from [`crate::HirProgram::layout_repr`] declared
//! nothing, and the compiler lays it out as it sees fit. That absence is
//! the ordinary case and carries no entry, so the table names exactly the
//! types whose arrangement is a promise to something outside the program.

/// The arrangement a type's fields are guaranteed to have.
///
/// Both variants are a refusal of the packing, and they differ in what
/// else they refuse. `C` keeps the order and still pads each field to its
/// alignment, which is what a C compiler does and therefore what a header
/// file describes. `CPacked` additionally refuses the padding, for the
/// case where the bytes themselves are the contract — a wire format, an
/// on-disk header — and the CPU's preference is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LayoutRepr {
    /// Declaration order, C padding rules.
    C,
    /// Declaration order, no padding at all, record alignment 1.
    CPacked,
}

impl LayoutRepr {
    /// The solver policy this repr asks for. The single translation
    /// between what the source declared and what the layout engine is
    /// handed, so a new repr is one arm here rather than a condition
    /// spelled out at each call site.
    pub fn policy(self) -> axle_sema_kernel::layout::LayoutPolicy {
        match self {
            Self::C => axle_sema_kernel::layout::LayoutPolicy::SourceOrder,
            Self::CPacked => axle_sema_kernel::layout::LayoutPolicy::NoPadding,
        }
    }

    /// `true` when the repr promises no padding — the one question
    /// codegen asks, because LLVM takes it as a flag on the struct body
    /// rather than as an arrangement it can be handed.
    pub fn is_packed(self) -> bool {
        matches!(self, Self::CPacked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_sema_kernel::layout::LayoutPolicy;

    #[test]
    fn test_policy_c_keeps_source_order() {
        assert_eq!(LayoutRepr::C.policy(), LayoutPolicy::SourceOrder);
        assert!(!LayoutRepr::C.is_packed());
    }

    #[test]
    fn test_policy_packed_refuses_padding() {
        assert_eq!(LayoutRepr::CPacked.policy(), LayoutPolicy::NoPadding);
        assert!(LayoutRepr::CPacked.is_packed());
    }
}
