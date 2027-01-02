//! A copy of a body in which some names no longer leave.
//!
//! ```text
//!  if (c) { shelf.cards = k; }       if (c) { shelf.cards = null; }
//!  eat(own k);                 ──►   eat(null);
//!  return k[0].cost;                 return k[0].cost;
//! ```
//!
//! What is left says what the body does with the value on the paths that keep it, which
//! is what a release under a drop flag is asked: the flag answers for the others.
//!
//! Entry: a copy no pass emits, and the names. Exit: no operand of a door
//! (`bindings::departure_doors`) reads one of them. A position that is no door still does.

use std::collections::HashSet;

use axle_hir_core::ids::{HirNodeId, LocalId};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use super::departure_doors::DepartureDoors;

/// Replaces each door operand that reads one of `names` by a value that names nothing.
pub(in super::super) struct DoorsTakenOut<'a> {
    pub(in super::super) doors: DepartureDoors<'a>,
    pub(in super::super) names: &'a HashSet<LocalId>,
}

impl HirVisitMut for DoorsTakenOut<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Asked before the operands are visited, while they still read the names.
        for door in self.doors.at(expr) {
            if !self.names.contains(&door.local) {
                continue;
            }
            if let Some(operand) = door.operand_to_replace(expr) {
                let (span, ty) = (operand.span, operand.ty.clone());
                *operand = HirExpr::new(HirNodeId::SYNTHETIC, span, ty, HirExprKind::NullLiteral);
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}
