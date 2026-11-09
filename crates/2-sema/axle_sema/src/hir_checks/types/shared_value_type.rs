//! `share` of a `struct` or an `enum` value (E0789).
//!
//! # Pipeline role
//!
//! A read-only check over the lowered HIR. `share` moves an owned *pointer*
//! into a refcounted block that holds the object's fields behind its header.
//! A `struct` or an `enum` bound by value (`let p : Point = Point { … }`) has
//! no pointer: it is copied at every assignment and has a single owner, so
//! there is nothing to move and no second owner for the block to count. Codegen
//! has no lowering for the pair, so the shape is refused here, where the author
//! can still be told to declare a `class`.
//!
//! A struct allocated with `new` is an owned pointer and shares like a class;
//! the operand's *type* tells the two apart (`HeapOwned` against bare `User`),
//! which is why `Shared<Point>` as a written type is not refused.
//!
//! The question reads a type *definition*, and while a body lowers a type
//! declared later is still a placeholder, so it is asked once the type table is
//! whole.
//!
//! Entry: the type table is final. Exit: unchanged program; one E0789 per
//! offending `share`.

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirProgram};

use crate::error::SemanticError;
use crate::hir_checks::harness;
use crate::pretty;

/// Refuse every `share` whose operand is a `struct` or `enum` value.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    harness::for_each_user_function(program, errors, |f, errors| {
        let mut verbs = ShareVerbs { program, errors };
        walk_hir_block(&mut verbs, &f.body);
    });
}

struct ShareVerbs<'a> {
    program: &'a HirProgram,
    errors: &'a mut Vec<SemanticError>,
}

impl HirVisit for ShareVerbs<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::ShareOwned(operand) = &expr.kind {
            if self.program.is_bare_value_type(&operand.ty) {
                let pretty = pretty::pretty_type(&self.program.types, &operand.ty);
                self.errors
                    .push(SemanticError::shared_value_type(&pretty, expr.span));
            }
        }
        walk_hir_expr(self, expr);
    }
}
