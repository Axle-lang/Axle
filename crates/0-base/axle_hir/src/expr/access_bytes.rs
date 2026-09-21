//! Which accesses may say what their bytes hold.
//!
//! A `ptr<T>` is the language's reinterpretation tool: the pointee type is how
//! this access *reads* the bytes, not a claim about what is stored there. So
//! an access reached through one promises nothing — neither the alias class
//! (`axle_codegen`'s `!tbaa`, whose tree is flat, so two leaves are always
//! told they are disjoint) nor the natural alignment of an address the program
//! computed as a byte offset.
//!
//! The verdict is an [`AccessBytes`] stamped on every field and index access,
//! read and write, by `axle_sema::hir_analyses::access_bytes`; codegen reads
//! the stamp. A store tagged `i32` that a byte load is told cannot see it is
//! the miscompile this rule exists for, and it takes only one of the two
//! halves to be wrong.
//!
//! Which way conservative runs: towards **stating nothing**, which is why that
//! is the default a node carries until the analysis stamps it. A false
//! `Reinterpreted` costs an optimisation on one access; a false `Declared` is
//! a store the optimiser may drop.

use super::HirLValue;

/// What an access may claim about the bytes it touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum AccessBytes {
    /// The address holds the Axle type the access names: it may carry an
    /// alias tag, a value range and its type's natural alignment.
    Declared,
    /// The bytes were reached through a raw pointer and may be read under
    /// another type: the access states nothing about them.
    #[default]
    Reinterpreted,
}

impl HirLValue {
    /// What a write here may claim about the bytes it lands in.
    ///
    /// A projection reads its stamp. `*p = v` states nothing whatever `p` is,
    /// where the read side asks the operand's type: a write through a typed
    /// pointer is a store that could be tagged and is not, which costs an
    /// optimisation and states nothing false — an untagged store is one LLVM
    /// assumes may touch anything, so it blocks a forwarding the read's tag
    /// would have allowed, and the reverse pairing is the one that deletes a
    /// write. A named slot holds the type it was declared at.
    pub fn access_bytes(&self) -> AccessBytes {
        match self {
            HirLValue::Field { bytes, .. } | HirLValue::Index { bytes, .. } => *bytes,
            HirLValue::Deref(_) => AccessBytes::Reinterpreted,
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => AccessBytes::Declared,
        }
    }
}
