//! What an assignment target may claim about the bytes it writes: the
//! `AccessBytes` its variant carries, or the answer its shape implies.

use axle_hir_core::verdict::AccessBytes;

use crate::expr::HirLValue;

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
