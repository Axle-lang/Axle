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
//! refuses a zero-incoming φ with [`IrError::Shape`](crate::ir::IrError::Shape), so a caller cannot
//! extract the joined value without sealing it. Names only inkwell types (R-09).
//!
//! "Cannot" is load-bearing and needs the `#[must_use]` below to be true. The
//! consuming signature alone leaves one hole: `cg.ir().phi_seal(ty, name)?;` as
//! a statement builds the φ, drops the state unsealed, and compiles — emitting
//! the zero-incoming φ this type exists to refuse, with nothing but a
//! downstream `module.verify()` between it and the object file. `#[must_use]`
//! is what closes it, and `unused_must_use` is denied workspace-wide so the
//! hole is a build failure rather than a warning in a wall of output.

use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValue, BasicValueEnum, PhiValue};

use crate::builder::sealed::Wraps;
use crate::builder::{
    Block, IrError, IrResult, Value, PHI_DUPLICATE_PRED, PHI_EMPTY, PHI_TYPE_MISMATCH,
};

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
    /// Every `(block, value)` edge added so far, in order. Kept so a second
    /// edge from an already-seen predecessor can be compared against the
    /// first: same value is legal, a different one is not. A handful of
    /// entries per φ, so the linear scan costs less than a set would.
    edges: Vec<(Block<'ctx>, BasicValueEnum<'ctx>)>,
    /// The type of the first `add_incoming` value that differed from the φ
    /// type. Surfaced at [`seal`](Self::seal) rather than at `add_incoming`
    /// so the call stays chainable (`add_incoming` returns `&mut Self`, not a
    /// `Result` that would break the fluent two-edge idiom). Holding the
    /// offending *type* rather than a flag is what lets the refusal say which
    /// one it was — the seal is the last point where that is known.
    type_mismatch: Option<BasicTypeEnum<'ctx>>,
    /// The first predecessor block that carried two different values.
    /// Latched and surfaced at [`seal`](Self::seal) for the same
    /// chainability reason as `type_mismatch`.
    duplicate_pred: Option<Block<'ctx>>,
}

impl<'ctx> PhiSeal<'ctx> {
    /// Wrap a freshly-built (empty) φ node. Constructed by
    /// [`crate::builder::FnBuilder::phi_seal`]. The φ type is read back off the node so
    /// [`add_incoming`](Self::add_incoming) can check each edge against it.
    pub(in crate::builder) fn new(phi: PhiValue<'ctx>) -> Self {
        Self {
            ty: phi.as_basic_value().get_type(),
            phi,
            edges: Vec::new(),
            type_mismatch: None,
            duplicate_pred: None,
        }
    }

    /// Add one `(value, block)` incoming edge; chainable.
    ///
    /// Two shapes are recorded and rejected at [`seal`](Self::seal), both
    /// invalid IR that only `verify()` would catch: a value whose type differs
    /// from the φ type, and a second edge from an already-added predecessor
    /// carrying a *different* value (that edge would have no defined value).
    /// Re-adding the same block with the same value is legal — LLVM wants one
    /// entry per predecessor edge — and is left alone.
    pub fn add_incoming(&mut self, value: impl Into<Value<'ctx>>, block: Block<'ctx>) -> &mut Self {
        let v = value.into().llvm();
        if v.get_type() != self.ty && self.type_mismatch.is_none() {
            self.type_mismatch = Some(v.get_type());
        }
        if self.duplicate_pred.is_none()
            && self
                .edges
                .iter()
                .any(|(seen_bb, seen_v)| *seen_bb == block && *seen_v != v)
        {
            self.duplicate_pred = Some(block);
        }
        self.phi
            .add_incoming(&[(&v as &dyn BasicValue<'ctx>, block.llvm())]);
        self.edges.push((block, v));
        self
    }

    /// The φ's SSA value, for a body that must read it *before* the back-edge
    /// incoming exists (a loop induction variable). The value is only
    /// well-formed once [`seal`](Self::seal) has confirmed ≥1 incoming.
    pub fn value(&self) -> Value<'ctx> {
        Value::wrap(self.phi.as_basic_value())
    }

    /// Consume the state and return the joined value.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when no incoming edge was added (empty φ), an
    /// incoming value's type differed from the φ type, or two edges from one
    /// predecessor carried different values — all three are invalid IR that
    /// only `module.verify()` would reject downstream.
    pub fn seal(self) -> IrResult<Value<'ctx>> {
        if self.edges.is_empty() {
            return Err(IrError::shape(PHI_EMPTY));
        }
        if let Some(got) = self.type_mismatch {
            return Err(IrError::shape_detail(
                PHI_TYPE_MISMATCH,
                format!("an edge carries {got}, the φ is {}", self.ty),
            ));
        }
        if let Some(bb) = self.duplicate_pred {
            return Err(IrError::shape_detail(
                PHI_DUPLICATE_PRED,
                format!("predecessor `{}`", bb.name()),
            ));
        }
        Ok(Value::wrap(self.phi.as_basic_value()))
    }
}
