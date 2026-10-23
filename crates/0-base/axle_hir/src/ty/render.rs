//! The set of types `print` can render, as a predicate on [`HirType`].
//!
//! [`HirType::renders_in_print`] names the set `axle_codegen`'s print lowering
//! accepts, and `hir_checks::types::print_args` refuses its complement. A
//! refusal that read a different set would either admit a call codegen cannot
//! lower or refuse one it can, so the two lists change together
//! (`hir_codegen/builtins/print/coerce.rs`, `coerce_print_arg`).
//!
//! Exit invariant: a total `match` over the enum, no wildcard, so a new variant
//! forces an explicit verdict here.

use super::HirType;

impl HirType {
    /// Whether `print` / `println` (and their `eprint` twins) can render this
    /// type — the set `axle_codegen`'s print lowering accepts.
    ///
    /// `hir_checks::types::print_args` refuses the complement, so a type with
    /// no rendering names the argument it cannot print instead of reaching
    /// codegen as an internal error. A class instance travels as
    /// `HeapOwned(User(_))` and prints as its address; the bare `User(_)` is a
    /// `struct` / `enum` value, which has none.
    ///
    /// `TypeParam` answers `true` — a template body is lowered once, and the
    /// monomorphised instance is what carries the concrete type, so a verdict
    /// here would be about a type this call does not yet have. `Error` answers
    /// `true` so an already-diagnosed subtree raises no second diagnostic.
    pub fn renders_in_print(&self) -> bool {
        match self {
            HirType::Bool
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
            | HirType::Char
            | HirType::String
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::TypeParam(_)
            | HirType::Error => true,
            HirType::Nullable(inner) => inner.renders_in_print(),
            HirType::Unit
            | HirType::ArenaRef(..)
            | HirType::Ptr(_)
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. } => false,
        }
    }
}
