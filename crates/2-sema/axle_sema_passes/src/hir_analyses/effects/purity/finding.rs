//! What the purity walk concludes about one body, as one value.
//!
//! Entry: a [`PurityWalker`] that has visited a body. Exit: a [`Finding`] —
//! the rule the body's effect was proven under, or the first premise it lacked
//! — from which the stamped [`PurityInfo`] derives. The stamp and the journal
//! both read the [`Classification`], so the line filed is the summary stamped.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::{MemoryEffect, PurityInfo};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter};

use super::PurityWalker;

/// The first premise a body lacked to be classified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Taint {
    /// A loop, or a `break` / `continue`: a loop may never end.
    Loop,
    /// A `throw`, a `try` or a `defer`.
    Unwind,
    /// A free, a destructor, a teardown or a refcount release.
    Release,
    /// A `synchronized` region.
    Synchronize,
    /// A nested block, nested item or base-constructor call.
    OpaqueStatement,
    /// An array fill, copy or move.
    WritesElements,
    /// A `match` pattern that reads memory to be tested.
    Pattern,
    /// An expression outside the effect-free and read-only shapes.
    Expression {
        node: HirNodeId,
        shape: ExpressionShape,
    },
}

/// What the expression that tainted a body is, as far as the repair differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExpressionShape {
    /// An assignment, compound assignment, increment or decrement.
    Write,
    /// A call, with the callee when it is a direct call to a function.
    Call { callee: Option<FunctionId> },
    /// Any other expression.
    Other,
}

impl Taint {
    /// The taint of an expression the walk could not classify.
    pub(super) fn expression(expr: &HirExpr) -> Self {
        Taint::Expression {
            node: expr.id,
            shape: ExpressionShape::of(expr),
        }
    }
}

impl ExpressionShape {
    fn of(expr: &HirExpr) -> Self {
        if let HirExprKind::Call(call) = &expr.kind {
            return ExpressionShape::Call {
                callee: call.target.referenceable_function_id(),
            };
        }
        let writes = matches!(
            &expr.kind,
            HirExprKind::Assign(_) | HirExprKind::Compound(_) | HirExprKind::IncDec(_)
        );
        match writes {
            true => ExpressionShape::Write,
            false => ExpressionShape::Other,
        }
    }
}

/// The rule a body's memory effect was proven under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Proof {
    /// No read and no write: `memory(none)`.
    TouchesNoMemory,
    /// Every read goes through a pointer parameter: `memory(argmem: read)`.
    ReadsThroughParameters,
    /// At least one read is rooted outside the parameters: `memory(read)`.
    ReadsOtherMemory,
}

impl Proof {
    fn memory_effect(self) -> MemoryEffect {
        match self {
            Proof::TouchesNoMemory => MemoryEffect::None,
            Proof::ReadsThroughParameters => MemoryEffect::ArgMemRead,
            Proof::ReadsOtherMemory => MemoryEffect::ReadOnly,
        }
    }

    /// The rule as the journal files it.
    pub(super) fn reason(self) -> Reason {
        match self {
            Proof::TouchesNoMemory => Reason::BodyTouchesNoMemory,
            Proof::ReadsThroughParameters => Reason::BodyReadsOnlyThroughParameters,
            Proof::ReadsOtherMemory => Reason::BodyReadsOtherMemory,
        }
    }
}

/// The walk's conclusion about one body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Finding {
    /// A premise was lacking: the body keeps the conservative effect.
    Refused(Taint),
    /// The body's effect is proven.
    Proven(Proof),
}

/// A body's finding with the two flags that ride beside the effect.
pub(super) struct Classification {
    pub(super) finding: Finding,
    /// `nofree` is claimed only for a body that is not tainted and frees nothing
    /// through a callee it composed: a wrong claim is a use-after-free.
    pub(super) no_free: bool,
    /// `nosync` is claimed on the same terms, against a racy reorder.
    pub(super) no_sync: bool,
}

impl Classification {
    /// Walk `f`'s body against the summaries known so far.
    pub(super) fn of(f: &HirFunction, callees: &HashMap<FunctionId, PurityInfo>) -> Self {
        let mut walker = PurityWalker::new(callees);
        walker.visit_block(&f.body);
        let untainted = walker.taint.is_none();
        Classification {
            finding: walker.finding(f),
            no_free: untainted && !walker.has_free,
            no_sync: untainted && !walker.has_sync,
        }
    }

    /// The summary stamped for the body.
    pub(super) fn info(&self) -> PurityInfo {
        let memory_effect = match self.finding {
            Finding::Refused(_) => MemoryEffect::Unknown,
            Finding::Proven(proof) => proof.memory_effect(),
        };
        PurityInfo {
            memory_effect,
            no_free: self.no_free,
            no_sync: self.no_sync,
        }
    }
}

impl PurityWalker<'_> {
    /// The finding for the body the walk has visited.
    ///
    /// A body that takes a parameter through a pointer (a struct's address, a
    /// `T[N]`, or a `mut` one) never claims `memory(none)`, whether or not the walk
    /// observed a read: a bare use of that parameter is a leaf the walk cannot
    /// tell from a register read, so claiming no memory effect would let the
    /// optimiser drop the store that fills the storage or the copy. The claim
    /// errs towards the weaker `memory(argmem: read)`.
    fn finding(&self, f: &HirFunction) -> Finding {
        if let Some(taint) = self.taint {
            return Finding::Refused(taint);
        }
        let takes_a_parameter_through_a_pointer =
            f.params.iter().any(HirParameter::arrives_as_an_address);
        let proof = match (
            self.observed_memory_read,
            self.observed_non_argmem_read,
            takes_a_parameter_through_a_pointer,
        ) {
            (false, _, false) => Proof::TouchesNoMemory,
            (false, _, true) => Proof::ReadsThroughParameters,
            (true, true, _) => Proof::ReadsOtherMemory,
            (true, false, _) => Proof::ReadsThroughParameters,
        };
        Finding::Proven(proof)
    }
}
