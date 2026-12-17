//! The arms and patterns of a `match` the purity walk folds into its flags.
//!
//! Entry: a `match` reached by [`super::PurityWalker`]. Exit: the walker's
//! flags raised for every arm whose test reads memory or calls out; a pattern
//! that only compares or binds a scalar leaves them as they were.

use axle_hir::expr::HirMatch;
use axle_hir::pattern::HirPattern;

use super::{PurityWalker, Taint};

impl PurityWalker<'_> {
    /// Every arm of a `match`: scrutinee, then each pattern, guard and body.
    pub(super) fn visit_match(&mut self, matched: &HirMatch) {
        self.visit_expr(&matched.scrutinee);
        for arm in &matched.arms {
            self.visit_pattern(&arm.pattern);

            if let Some(guard) = &arm.guard {
                self.visit_expr(guard);
            }
            self.visit_expr(&arm.body);
        }
    }

    /// A pattern is admitted when testing it compares or binds a scalar and
    /// reads no memory: a string pattern compares through a runtime call, a
    /// struct or variant pattern projects out of the scrutinee, and a constant
    /// pattern may be a string — all of them taint the function.
    fn visit_pattern(&mut self, pattern: &HirPattern) {
        match pattern {
            HirPattern::Wildcard
            | HirPattern::Binding(_)
            | HirPattern::IntLiteral(_)
            | HirPattern::BoolLiteral(_)
            | HirPattern::CharLiteral(_)
            | HirPattern::NullLiteral => {}
            HirPattern::Or(branches) => {
                for branch in branches {
                    self.visit_pattern(branch);
                }
            }
            HirPattern::IntRange { lo, hi, .. } => {
                self.visit_expr(lo);
                self.visit_expr(hi);
            }
            HirPattern::StringLiteral { .. }
            | HirPattern::ConstEq { .. }
            | HirPattern::Struct { .. }
            | HirPattern::EnumVariant { .. }
            | HirPattern::Unsupported(_) => self.record_taint(Taint::Pattern),
        }
    }
}
