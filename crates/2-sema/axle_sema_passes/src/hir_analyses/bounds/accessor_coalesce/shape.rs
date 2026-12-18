//! The bounded-read accessors a `??` can be opened through, and the opening.
//!
//! The accessor stamp (`HirFunction::accessor`) says a function *is* a bounded
//! read; the one thing it does not carry is the callee's fault guard, which comes
//! from the same `fault_summaries` the stamp's recogniser read it from. The guard
//! is re-checked against the stamp's index parameter and bound field, so a body
//! the stamp and the summary disagree about is not an accessor.

use std::collections::HashMap;

use axle_diagnostics::Span;
use axle_hir_core::ids::FunctionId;
use axle_hir_core::ops::{CmpOp, UnaryOp};
use axle_hir_core::ty::HirType;

use axle_hir::build::refresh_subtree_ids;
use axle_hir::expr::{HirExpr, HirExprKind, HirUnaryExpr};
use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};

use crate::hir_analyses::relational::fault_lower::{
    bounded_read_stamp, oob_guard_shape, substitute,
};
use crate::hir_analyses::relational::fault_summary::{fault_summaries, FaultSummary};

/// What is known about the index actual of one call.
#[derive(Clone, Copy)]
pub(super) enum IndexLowerBound {
    /// Nothing: the callee's `index < 0` half of the guard stays.
    Unproved,
    /// A range proof says the actual is `>= 0`, so that half is dead.
    ProvedNonNegative,
}

/// One call opened into the callee's own check.
pub(super) struct OpenedRead {
    /// `!<guard>` over the call's actuals: the index is in range.
    pub(super) in_range: HirExpr,
    /// The non-fault value over the call's actuals.
    pub(super) element: HirExpr,
}

/// A bounded-read accessor of an ownership-free scalar element.
pub(super) struct BoundedReadAccessor {
    arity: usize,
    index_param: usize,
    /// `index < 0 || (index as W) >= self.<F>`, over `self` and the parameters.
    guard: HirExpr,
    /// The non-fault value, with the nullable slot the accessor wraps it in
    /// peeled. A numeric narrowing stays under the peel so the scalar gate sees it.
    element: HirExpr,
}

impl BoundedReadAccessor {
    /// Every user method the accessor stamp marks a bounded read of a scalar.
    pub(super) fn all(program: &HirProgram) -> HashMap<FunctionId, Self> {
        let summaries = fault_summaries(program);
        program
            .iter_user_functions()
            .filter_map(|f| Some((f.id, Self::of(f, summaries.get(&f.id)?)?)))
            .collect()
    }

    fn of(f: &HirFunction, summary: &FaultSummary) -> Option<Self> {
        // The one gate `fault_lower` also applies: a shape this module admitted
        // and the retarget refused would bound an index whose width is unproven.
        let (spec, happy_path) = bounded_read_stamp(f)?;
        let guard = summary.null_guard.as_ref()?;
        let proved =
            oob_guard_shape(guard, f.receiver_param()).map(|g| (g.index_position(), g.bound_field));
        if proved != Some((spec.index_param, spec.length_field)) {
            return None;
        }
        let element = happy_path.peel_nullable_wrap();
        // Only an ownership-free value may be read out unchecked and handed to a
        // plain binding.
        if !element.ty.is_value_primitive() {
            return None;
        }
        Some(Self {
            arity: f.params.len(),
            index_param: spec.index_param,
            guard: guard.clone(),
            element: element.clone(),
        })
    }

    /// Number of actuals a call carries, receiver included.
    pub(super) fn arity(&self) -> usize {
        self.arity
    }

    /// Position of the index among a call's actuals.
    pub(super) fn index_param(&self) -> usize {
        self.index_param
    }

    /// The guard and the happy path with `args` substituted, every node re-minted
    /// so no id-keyed table sees a node twice. `None` for a call with no receiver.
    pub(super) fn open(
        &self,
        args: &[HirExpr],
        lower_bound: IndexLowerBound,
        call_span: Span,
        ids: &mut NodeIdAllocator,
    ) -> Option<OpenedRead> {
        let receiver = args.first()?;
        let template = match lower_bound {
            IndexLowerBound::Unproved => &self.guard,
            IndexLowerBound::ProvedNonNegative => upper_bound_half(&self.guard)?,
        };
        // One clone per arm: the templates are shared by every call site of the
        // accessor, and each site substitutes its own actuals into a private copy.
        let mut guard = template.clone();
        let mut element = self.element.clone();
        for arm in [&mut guard, &mut element] {
            substitute(arm, receiver, args);
            refresh_subtree_ids(arm, ids);
        }
        let in_range = HirExpr::new(
            ids.fresh(),
            call_span,
            HirType::Bool,
            HirExprKind::Unary(HirUnaryExpr {
                exactness: Default::default(),
                op: UnaryOp::LogicalNot,
                operand: Box::new(guard),
            }),
        );
        Some(OpenedRead { in_range, element })
    }
}

/// The `>=` operand of the guard's `||`.
fn upper_bound_half(guard: &HirExpr) -> Option<&HirExpr> {
    let HirExprKind::LogicBinary(either) = &guard.kind else {
        return None;
    };
    [&*either.lhs, &*either.rhs].into_iter().find(|half| {
        matches!(&half.kind, HirExprKind::CmpBinary(cmp) if matches!(cmp.op, CmpOp::GreaterEq))
    })
}
