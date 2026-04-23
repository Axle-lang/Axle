//! `HirType` — the fully-resolved type representation used by the
//! HIR.
//!
//! Unlike `axle_ast::AxleType`, `HirType`:
//!
//! - Has **no `Inferred` variant** — by the time sema produces HIR,
//!   every expression carries a concrete type.
//! - Has a dedicated [`HirType::Error`] variant (audit C1 /
//!   BUG-CG-10): distinct from `Unit` so `Unit` means real `void`
//!   return and `Error` signals "sema emitted a diagnostic; don't
//!   cascade further type errors from this subtree".
//! - Gives **memory-aware pointer variants** (`ArenaRef`, `HeapOwned`,
//!   `HeapShared`, `Borrow`) rather than a single ambiguous
//!   `Pointer(Box<AxleType>)`.
//! - References user-defined types by [`TypeId`] (interned key), not
//!   by string name.
//!
//! See audit §3.2 for the full spec and §S4.4 for why the pointer
//! split matters.

use crate::ids::{ArenaId, TypeId};

/// Compile-time array size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArraySize {
    /// Fixed-size array known at compile time.
    Static(u64),
    /// Dynamic-length array (length lives at runtime alongside the ptr).
    Dynamic,
}

/// Signature of a function-typed value: parameter types + return type.
///
/// Note: this describes a first-class function value. The declared
/// signature of a top-level function lives on [`crate::HirFunction`]
/// directly.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionSig {
    pub params: Vec<HirType>,
    pub return_type: Box<HirType>,
    pub is_async: bool,
    pub is_variadic: bool,
}

/// Fully-resolved HIR type.
///
/// Note: `PartialEq` but not `Eq` — `Function` and `Tuple` carry
/// `Vec<HirType>` so strict `Eq` on floating-point-embedded types
/// would need more care. Callers that key maps on types should
/// intern via [`TypeId`] instead.
#[derive(Debug, Clone, PartialEq)]
pub enum HirType {
    // === Primitives ===
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    Bool,
    /// Unicode codepoint (32 bits).
    Char,
    /// Unit / void — emitted whenever a statement needs an expression.
    Unit,
    /// Runtime-managed string ({ ptr<i8>, i64 length }).
    String,

    // === Memory-aware pointer variants ===
    /// Reference into an arena scope — freed when the arena resets.
    ArenaRef(Box<HirType>, ArenaId),
    /// Owning heap allocation — freed by `free()` / drop.
    HeapOwned(Box<HirType>),
    /// Reference-counted shared heap allocation.
    HeapShared(Box<HirType>),
    /// Borrowed reference (`&T`) — transient, non-owning.
    Borrow(Box<HirType>),

    // === Composites ===
    Array {
        elem: Box<HirType>,
        size: ArraySize,
    },
    Tuple(Vec<HirType>),
    Function(FunctionSig),

    // === Async ===
    Future(Box<HirType>),
    AsyncFuture(Box<HirType>),

    // === Nullable wrapper ===
    Nullable(Box<HirType>),

    // === Range (as produced by `start..end` / `start..=end`) ===
    Range(Box<HirType>),

    // === User-defined types ===
    /// Reference to a Struct/Class/Interface/Enum/Alias by interned id.
    User(TypeId),

    // === Error recovery ===
    /// Placeholder for already-errored subtrees. Distinct from
    /// [`HirType::Unit`] so `Unit` can continue to mean "real void"
    /// for `fn f() : void { … }` signatures. Sema emits this after
    /// pushing a diagnostic; downstream passes short-circuit on it
    /// instead of cascading follow-up errors. Codegen must never see
    /// it — it would have bailed out before then.
    Error,
}

impl HirType {
    /// `true` for any signed integer primitive.
    pub fn is_integer(&self) -> bool {
        matches!(
            self,
            HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64
        )
    }

    /// `true` for `f32` or `f64`.
    pub fn is_float(&self) -> bool {
        matches!(self, HirType::F32 | HirType::F64)
    }

    /// `true` if the type is numeric (integer or float).
    pub fn is_numeric(&self) -> bool {
        self.is_integer() || self.is_float()
    }

    /// `true` for `Bool`.
    pub fn is_bool(&self) -> bool {
        matches!(self, HirType::Bool)
    }

    /// `true` for `String`.
    pub fn is_string(&self) -> bool {
        matches!(self, HirType::String)
    }

    /// `true` for any of the memory-aware pointer variants.
    pub fn is_pointer_like(&self) -> bool {
        matches!(
            self,
            HirType::ArenaRef(..)
                | HirType::HeapOwned(_)
                | HirType::HeapShared(_)
                | HirType::Borrow(_)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primitives_classification() {
        assert!(HirType::I32.is_integer());
        assert!(HirType::F64.is_float());
        assert!(HirType::I8.is_numeric());
        assert!(!HirType::Bool.is_numeric());
        assert!(HirType::Bool.is_bool());
    }

    #[test]
    fn pointer_like_classification() {
        let arena = HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0));
        assert!(arena.is_pointer_like());
        assert!(!HirType::I32.is_pointer_like());
    }

    #[test]
    fn array_roundtrip() {
        let a = HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Static(10),
        };
        let b = a.clone();
        assert_eq!(a, b);
    }

    #[test]
    fn function_sig_struct() {
        let sig = FunctionSig {
            params: vec![HirType::I32, HirType::String],
            return_type: Box::new(HirType::Bool),
            is_async: false,
            is_variadic: false,
        };
        assert_eq!(sig.params.len(), 2);
    }
}
