//! Whether a user type is carried by pointer at a parameter boundary.
//!
//! `HirType::User(id)` spells a class, an exception, a trait, a struct, an
//! enum and an alias the same way, and the parameter ABI has to tell the
//! reference types from the records. The rule is stated once here, in the
//! crate that owns the definition, so a back end transcribes the verdict
//! instead of classifying the definition itself — a second classification
//! would drift the day a variant joins the reference side, and nothing would
//! go red.

use crate::program::model::type_def::HirTypeDef;

impl HirTypeDef {
    /// `true` when a value of this definition crosses a **parameter**
    /// boundary by the address of its storage rather than by value.
    ///
    /// A class, an exception and a trait are reference types: the object
    /// lives in an alloca, and a parameter of one carries that storage's
    /// address, so the call passes a pointer. A struct and an enum are
    /// records — the caller's bytes are copied into the callee's own slot,
    /// and the ABI keeps that by-value shape. An alias names another type
    /// and reserves no shape of its own here.
    ///
    /// The question is the call boundary alone: inside a function a class
    /// value still lowers to its registered struct. Enumerated with no `_`
    /// arm so a new definition variant has to answer it — a reference type
    /// that silently took the by-value shape would be a parameter read at
    /// the wrong width.
    pub fn param_abi_is_pointer(&self) -> bool {
        match self {
            HirTypeDef::Class { .. } | HirTypeDef::Exception { .. } | HirTypeDef::Trait { .. } => {
                true
            }
            HirTypeDef::Struct { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use crate::program::{DeclaredKind, HirTypeDef};

    #[test]
    fn test_param_abi_is_pointer_reference_types_are_pointer() {
        for kind in [
            DeclaredKind::Class,
            DeclaredKind::Exception,
            DeclaredKind::Trait,
        ] {
            let def = HirTypeDef::reserved(kind, "T", Span::dummy());
            assert!(def.param_abi_is_pointer(), "{kind:?} is a reference type");
        }
    }

    #[test]
    fn test_param_abi_is_pointer_records_are_by_value() {
        for kind in [
            DeclaredKind::Struct,
            DeclaredKind::Enum,
            DeclaredKind::Alias,
        ] {
            let def = HirTypeDef::reserved(kind, "T", Span::dummy());
            assert!(!def.param_abi_is_pointer(), "{kind:?} is a record");
        }
    }
}
