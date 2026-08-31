//! How a vector builtin reaches its implementation.
//!
//! Destined for [`crate::HirCallTarget::VectorBuiltin`]; written by the
//! `axle_sema` vector resolver, read by codegen's vector-builtin lowering.

use serde::{Deserialize, Serialize};

/// The emission path a vector builtin takes.
///
/// Three genuinely different shapes of code come out of a vector builtin: an
/// inline machine-level operation, an LLVM intrinsic call, and an indirect call
/// through a CPU-dispatched runtime kernel. The choice depends on the
/// `(element, lanes)` shape and the operation, which sema resolves — so it is
/// stamped once rather than re-decided by a predicate at emission time and then
/// re-refined by a second match on the operation further down.
///
/// # Which way "conservative" runs
///
/// [`VectorDispatch::LlvmIntrinsic`] is the default: it is the path that works
/// for every shape, because LLVM legalises an intrinsic the host cannot execute
/// natively. Routing to a runtime kernel that was never registered is a link
/// error, so the default fails toward the always-available path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum VectorDispatch {
    /// An LLVM intrinsic over the vector type. Legalised by the backend for any
    /// shape, which is why it is the default.
    #[default]
    LlvmIntrinsic,
    /// A native machine-level operation — a shuffle, an element insert, a
    /// compare and select. No call, no dispatch.
    NativeInstruction,
    /// A multi-versioned runtime kernel: the CPU is probed once at startup and
    /// each kernel's implementation pointer selected, then called indirectly.
    /// The symbol follows from the operation and the shape already on the node.
    RuntimeKernel,
}

impl VectorDispatch {
    /// Whether emission goes through the runtime's dispatched kernel rather than
    /// staying inside this module's instruction stream.
    pub fn is_runtime_kernel(self) -> bool {
        matches!(self, VectorDispatch::RuntimeKernel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vector_dispatch_default_is_the_always_legal_intrinsic_path() {
        // Failing toward the runtime kernel would be a link error for any shape
        // the runtime does not register.
        let d = VectorDispatch::default();
        assert_eq!(d, VectorDispatch::LlvmIntrinsic);
        assert!(!d.is_runtime_kernel());
    }

    #[test]
    fn test_vector_dispatch_runtime_kernel_is_the_only_indirect_path() {
        assert!(VectorDispatch::RuntimeKernel.is_runtime_kernel());
        assert!(!VectorDispatch::NativeInstruction.is_runtime_kernel());
    }

    #[test]
    fn test_vector_dispatch_round_trips_through_bincode() {
        let cfg = bincode::config::standard();
        for d in [
            VectorDispatch::LlvmIntrinsic,
            VectorDispatch::NativeInstruction,
            VectorDispatch::RuntimeKernel,
        ] {
            let bytes = bincode::serde::encode_to_vec(d, cfg).expect("encode");
            let (back, _): (VectorDispatch, usize) =
                bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
            assert_eq!(back, d);
        }
    }
}
