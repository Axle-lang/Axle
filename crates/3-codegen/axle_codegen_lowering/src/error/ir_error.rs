//! The kernel's [`IrError`] as a back-end error: a builder refusal stays an
//! LLVM error, a structural or argument fault is a typed internal error.

use axle_codegen_llvm_kernel::ir::IrError;

use super::{internal_err, msg, CodegenError};

impl From<IrError> for CodegenError {
    fn from(e: IrError) -> Self {
        match e {
            // LLVM's own refusal keeps its `LlvmError` mapping.
            IrError::Builder(message) => CodegenError::LlvmError { message },

            // A structural violation the kernel refused to assemble is a
            // sema↔codegen contract breach → a typed internal error.
            IrError::Shape { invariant, detail } => match detail {
                Some(d) => internal_err(msg::ir_shape_violation_detailed(invariant, &d)),
                None => internal_err(msg::ir_shape_violation(invariant)),
            },

            // A call the kernel is not defined on — same typed internal error,
            // because both are a compiler fault the user can do nothing about,
            // but the message carries the argument so the report names the call
            // site's mistake rather than the IR it would have produced.
            IrError::IllegalArgument { what, got } => {
                internal_err(msg::ir_shape_violation_detailed(what, &got))
            }
        }
    }
}
