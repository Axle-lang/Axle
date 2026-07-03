//! `PhiSeal` — a consuming type-state over a two-phase φ node.
//!
//! The loop-header / conditional-join φ pattern builds an empty `phi`, hands
//! its SSA value to the body (a loop induction reads it before the back-edge
//! predecessor exists), then adds the incoming edges once the predecessor
//! blocks are materialised. The load-bearing precondition — at least one
//! incoming edge before the φ is used as a value — is invalid IR when
//! violated and only LLVM's `verify()` catches it today.
//!
//! `PhiSeal` makes it structural: [`PhiSeal::seal`] consumes the state and
//! refuses a zero-incoming φ with [`IrError::Shape`], so a caller cannot
//! extract the joined value without either sealing (checked) or leaving the
//! binding visibly unused. Names only inkwell types (R-09).

use inkwell::basic_block::BasicBlock;
use inkwell::values::{BasicValue, BasicValueEnum, PhiValue};

use super::{IrError, IrResult};

/// A φ node under construction: [`add_incoming`](Self::add_incoming) the
/// predecessor edges, then [`seal`](Self::seal) to read the joined value
/// (checked non-empty).
pub struct PhiSeal<'ctx> {
    phi: PhiValue<'ctx>,
    count: usize,
}

impl<'ctx> PhiSeal<'ctx> {
    /// Wrap a freshly-built (empty) φ node. Constructed by
    /// [`super::FnBuilder::phi_seal`].
    pub(super) fn new(phi: PhiValue<'ctx>) -> Self {
        Self { phi, count: 0 }
    }

    /// Add one `(value, block)` incoming edge; chainable.
    pub fn add_incoming(
        &mut self,
        value: &dyn BasicValue<'ctx>,
        block: BasicBlock<'ctx>,
    ) -> &mut Self {
        self.phi.add_incoming(&[(value, block)]);
        self.count += 1;
        self
    }

    /// The φ's SSA value, for a body that must read it *before* the back-edge
    /// incoming exists (a loop induction variable). The value is only
    /// well-formed once [`seal`](Self::seal) has confirmed ≥1 incoming.
    pub fn value(&self) -> BasicValueEnum<'ctx> {
        self.phi.as_basic_value()
    }

    /// Consume the state and return the joined value.
    ///
    /// # Errors
    /// [`IrError::Shape`] when no incoming edge was added — an empty φ is
    /// invalid IR.
    pub fn seal(self) -> IrResult<BasicValueEnum<'ctx>> {
        if self.count == 0 {
            return Err(IrError::Shape(
                "phi sealed with zero incoming edges (an empty φ is invalid IR)",
            ));
        }
        Ok(self.phi.as_basic_value())
    }
}
