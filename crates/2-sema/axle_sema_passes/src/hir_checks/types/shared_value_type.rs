//! `share` of a `struct` or an `enum` value (E0789).
//!
//! # Pipeline role
//!
//! A read-only check over the lowered HIR. `share` moves an owned *pointer*
//! into a refcounted block that holds the object's fields behind its header.
//!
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
//! Entry: the type table is final.
//!
//! Exit: unchanged program; one E0789 per offending `share`.

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::pretty;
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use crate::error::SemanticError;
use crate::hir_checks::harness;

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

#[cfg(test)]
mod tests {
    use crate::error::{ErrorCode, SemanticError};
    use crate::tests::analyze_code_recovering;

    /// Every diagnostic `source` draws. The fixture must lex and parse, so an
    /// accepted program is never an empty list born of a broken fixture.
    fn refusals(source: &str) -> Vec<SemanticError> {
        analyze_code_recovering(source).1
    }

    fn count(errors: &[SemanticError], code: ErrorCode) -> usize {
        errors.iter().filter(|e| e.code == code).count()
    }

    #[test]
    fn test_shared_value_type_struct_share_refused_once_at_the_share() {
        let source = r#"struct P { pub x : i32; }
fn main() : i32 {
    let p = P { x: 1 };
    let s = share p;
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, ErrorCode::E0789);
        let at = source.find("share p").expect("the fixture shares p") as u32;
        assert_eq!(errors[0].span.start(), at);
    }

    /// `share new T(…)` moves an owned pointer, which is the shape `share` exists for.
    #[test]
    fn test_shared_value_type_class_allocation_share_is_accepted() {
        let source = r#"class Cell {
    pub(file) n : i32;
    constructor(v : i32) { self.n = v; }
}
fn main() : i32 {
    let c = share new Cell(1);
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0789), 0, "{errors:?}");
    }

    #[test]
    fn test_shared_value_type_enum_value_share_refused_once() {
        let source = r#"enum Color { Red, Green }
fn main() : i32 {
    let c = share Color::Red;
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0789), 1, "{errors:?}");
    }

    /// The nullable wrapper does not turn a value into an object: a `T | null`
    /// over a tag-only enum is still a value to share.
    #[test]
    fn test_shared_value_type_nullable_enum_share_refused_once() {
        let source = r#"enum Color { Red, Green }
fn main() : i32 {
    let c : Color | null = Color::Red;
    let s = share c;
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0789), 1, "{errors:?}");
    }
}
