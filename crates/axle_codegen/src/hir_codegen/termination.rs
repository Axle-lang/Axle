//! Block-termination + current-function helpers — extracted from
//! `mod.rs` (audit W3.7).
//!
//! LLVM rejects emission past a terminator (`ret`, `br`,
//! `unreachable`). Several lowering paths (return, break, defer
//! flush, error placeholder) check whether the active block is
//! already sealed and short-circuit if so. Centralising the
//! check + the "what function are we in?" lookup means a single
//! point of truth for every "we may have just terminated"
//! decision.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use inkwell::values::FunctionValue;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// `true` iff the builder's current insertion block already
    /// carries a terminator (`ret`, `br`, `unreachable`, …).
    /// Callers consult this before emitting a fall-through branch
    /// that LLVM would reject on a block that is already sealed.
    pub(crate) fn current_block_is_terminated(&self) -> bool {
        self.mcg
            .builder
            .get_insert_block()
            .and_then(|b| b.get_terminator())
            .is_some()
    }

    /// The LLVM `FunctionValue` of the block currently being
    /// lowered. Fails with `CodegenError::Internal` if no block
    /// is positioned — a programming error, not a user-facing
    /// one.
    pub(crate) fn current_function(&self) -> Result<FunctionValue<'ctx>, CodegenError> {
        self.mcg
            .builder
            .get_insert_block()
            .and_then(|b| b.get_parent())
            .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))
    }
}
