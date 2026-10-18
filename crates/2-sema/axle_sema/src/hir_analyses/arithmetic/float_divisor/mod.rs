//! Float divisor guard elision — stamp the non-zero half of the division plan on
//! every float `/` and `%` whose divisor is proven not `±0.0` where it is
//! evaluated.
//!
//! Codegen guards a float division with `fcmp oeq divisor, 0.0` and a panic edge,
//! because a zero divisor is an error rather than `±Inf`. The compare is
//! redundant wherever the divisor cannot be zero, and the panic edge it feeds
//! blocks LLVM from vectorising or hoisting the division. A `NaN` divisor passes
//! the guard (`x / NaN` is not a zero-divide), so a proof only has to exclude the
//! two zeros.
//!
//! # What proves a divisor non-zero
//!
//! - a literal that is non-zero in the division's own type;
//! - an integer converted to float whose operand is non-zero (an integer of
//!   magnitude one or more is exactly representable, so it never rounds to zero),
//!   including an operand `range` proved `>= 1` (`(k & 255) + 1`);
//! - a binding a dominating comparison excludes zero from — `if (d > c)`,
//!   `d >= c` with `c > 0`, `d != 0.0`, the early-exit `if (d == 0.0) { return; }`
//!   — and which is not written between the test and the division;
//! - a binding initialised or assigned from any of the above;
//! - a float sum of a strictly positive term and a non-negative one
//!   (`x * x + 1.0`).
//!
//! What it deliberately does not prove: a product of non-zero floats (it can
//! underflow to zero) and a float narrowing (it can flush to zero). See
//! [`condition`] for the comparison rule, [`flow`] for how facts survive control
//! flow and [`proof`] for the expression rules.
//!
//! # Ordering and default
//!
//! Runs after [`crate::hir_analyses::div_guard`], whose assignment resets every
//! division to the fully guarded default, and folds into the plan the way
//! [`crate::hir_analyses::positive_range`] does. The proof rides on the node as
//! the `ProvenPositiveDivisor` half of its `DivGuard`, which on a float division
//! means "not `±0.0`"; the integer-only `INT_MIN / -1` clause has no float
//! counterpart. An un-run pass leaves every float guard in place.

use std::collections::HashSet;

use axle_hir::visitor::HirVisit;
use axle_hir::HirProgram;

use crate::hir_analyses::div_facts::{self, GuardHalf};

mod condition;
mod flow;
mod known;
mod proof;
mod writes;

#[cfg(test)]
mod tests;

use flow::FlowWalk;

/// Stamp the non-zero proof on every float `/` and `%` node whose divisor the
/// flow walk proved not `±0.0`: one walk per user function, then the proven
/// divisions are folded into the division plan.
pub(crate) fn run(program: &mut HirProgram) {
    let mut proven = HashSet::new();
    for function in program.iter_user_functions() {
        let aliased = writes::aliased_in(&function.body);
        FlowWalk::new(&aliased, &program.nonneg_values, &mut proven).visit_block(&function.body);
    }
    div_facts::refine(program, &proven, GuardHalf::ProvenPositive);
}
