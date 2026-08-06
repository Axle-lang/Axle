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
//! extract the joined value without sealing it. Names only inkwell types (R-09).
//!
//! "Cannot" is load-bearing and needs the `#[must_use]` below to be true. The
//! consuming signature alone leaves one hole: `cg.ir().phi_seal(ty, name)?;` as
//! a statement builds the φ, drops the state unsealed, and compiles — emitting
//! the zero-incoming φ this type exists to refuse, with nothing but a
//! downstream `module.verify()` between it and the object file. `#[must_use]`
//! is what closes it, and `unused_must_use` is denied workspace-wide so the
//! hole is a build failure rather than a warning in a wall of output.

use inkwell::basic_block::BasicBlock;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValue, BasicValueEnum, PhiValue};

use super::{IrError, IrResult};

/// A φ node under construction: [`add_incoming`](Self::add_incoming) the
/// predecessor edges, then [`seal`](Self::seal) to read the joined value
/// (checked non-empty and type-consistent).
///
/// `#[must_use]`: dropping this without sealing leaves a zero-incoming φ in the
/// emitted IR — the exact shape [`seal`](Self::seal) rejects. The attribute is
/// what makes the module doc's "cannot" hold.
#[must_use = "a PhiSeal dropped without `seal()` leaves a zero-incoming φ in the emitted IR"]
pub struct PhiSeal<'ctx> {
    phi: PhiValue<'ctx>,
    ty: BasicTypeEnum<'ctx>,
    count: usize,
    /// Set when an `add_incoming` value's type differed from the φ type.
    /// Surfaced at [`seal`](Self::seal) rather than at `add_incoming` so the
    /// call stays chainable (`add_incoming` returns `&mut Self`, not a
    /// `Result` that would break the fluent two-edge idiom).
    type_mismatch: bool,
}

impl<'ctx> PhiSeal<'ctx> {
    /// Wrap a freshly-built (empty) φ node. Constructed by
    /// [`super::FnBuilder::phi_seal`]. The φ type is read back off the node so
    /// [`add_incoming`](Self::add_incoming) can check each edge against it.
    pub(super) fn new(phi: PhiValue<'ctx>) -> Self {
        Self {
            ty: phi.as_basic_value().get_type(),
            phi,
            count: 0,
            type_mismatch: false,
        }
    }

    /// Add one `(value, block)` incoming edge; chainable. A value whose type
    /// differs from the φ type is recorded and rejected at [`seal`](Self::seal)
    /// (a type-inconsistent φ is invalid IR that only `verify()` would catch).
    pub fn add_incoming(
        &mut self,
        value: &dyn BasicValue<'ctx>,
        block: BasicBlock<'ctx>,
    ) -> &mut Self {
        if value.as_basic_value_enum().get_type() != self.ty {
            self.type_mismatch = true;
        }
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
    /// [`IrError::Shape`] when no incoming edge was added (empty φ) or an
    /// incoming value's type differed from the φ type — both are invalid IR
    /// that only `module.verify()` would reject downstream.
    pub fn seal(self) -> IrResult<BasicValueEnum<'ctx>> {
        if self.count == 0 {
            return Err(IrError::Shape(
                "phi sealed with zero incoming edges (an empty φ is invalid IR)",
            ));
        }
        if self.type_mismatch {
            return Err(IrError::Shape(
                "phi sealed with an incoming value whose type differs from the φ type",
            ));
        }
        Ok(self.phi.as_basic_value())
    }
}
