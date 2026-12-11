//! What an assignment target may claim about the bytes it writes: the
//! `AccessBytes` its variant carries, or the answer its shape implies.

use axle_hir_core::verdict::AccessBytes;

use crate::expr::HirLValue;

impl HirLValue {
    /// What a write here may claim about the bytes it lands in.
    ///
    /// A projection reads its stamp, and a named slot holds the type it was
    /// declared at.
    ///
    /// `*p = v` states nothing whatever `p` is, where the read side asks the
    /// operand's type. Which way it runs: an untagged store is one LLVM assumes
    /// may touch anything, so it blocks a forwarding the read's tag would have
    /// allowed — a lost optimisation. The reverse pairing, a tagged store over
    /// an untagged read, is the one that deletes a write.
    pub fn access_bytes(&self) -> AccessBytes {
        match self {
            HirLValue::Field { bytes, .. } | HirLValue::Index { bytes, .. } => *bytes,
            HirLValue::Deref(_) => AccessBytes::Reinterpreted,
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => AccessBytes::Declared,
        }
    }
}
