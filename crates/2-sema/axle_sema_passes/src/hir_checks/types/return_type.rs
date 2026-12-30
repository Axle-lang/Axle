//! Return-expression type compatibility.
//!
//! **E0001 return-expression type mismatch** — a `return expr;`, or the
//! expression a body ends on, whose type isn't assignable to the function's
//! declared return type. Uses the canonical
//! `assignability::is_assignable_checked` so `User↔User`
//! honours the class `base` chain.

use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;
use axle_hir::pretty::pretty_type;
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use crate::assignability::{is_assignable_in_program, AssignContext};
use crate::error::SemanticError;
use crate::hir_checks::harness;

pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    harness::for_each_user_function(program, errors, |f, errors| {
        ReturnTypeChecker {
            expected: &f.return_type,
            program,
            errors,
        }
        .check_body(&f.body);
    });
}

struct ReturnTypeChecker<'a> {
    expected: &'a HirType,
    /// The whole program, for the two questions the return slot asks beyond the
    /// type table: the trait application's arguments (the class's clause), and
    /// the coercion box's dispatch row.
    program: &'a HirProgram,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> ReturnTypeChecker<'a> {
    /// Check every `return` of `body`, and the expression it ends on.
    fn check_body(&mut self, body: &HirBlock) {
        self.visit_block(body);
        if let Some(tail) = body.result.as_deref() {
            self.check_tail(tail);
        }
    }

    /// Hold the expression a body ends on to the declared type, as a `return` of it
    /// would be. A `void` function discards it, and a `void` tail in any other is
    /// the missing return `reachable_return` reports.
    fn check_tail(&mut self, tail: &HirExpr) {
        if *self.expected == HirType::Unit || tail.ty == HirType::Unit {
            return;
        }
        self.check_value(tail);
    }

    /// Report `value` when it cannot be returned as the declared type. Between two
    /// user types the class `base` chain decides, so a subclass instance is accepted
    /// and an unrelated class is not.
    fn check_value(&mut self, value: &HirExpr) {
        let program = self.program;
        let fits = self.is_coercion_box_for(&value.ty, self.expected)
            || is_assignable_in_program(program, &value.ty, self.expected, AssignContext::Return);
        if fits {
            return;
        }
        let found = pretty_type(&program.types, &value.ty);
        let expected = pretty_type(&program.types, self.expected);
        // A float into an integer slot is the lossy conversion the surface `as`
        // cast rejects: the same diagnostic keeps the two paths consistent.
        self.errors
            .push(match value.ty.is_float_into_integer(self.expected) {
                true => {
                    SemanticError::implicit_float_to_int_forbidden(&found, &expected, value.span)
                }
                false => SemanticError::return_expr_type_mismatch(&expected, &found, value.span),
            });
    }

    /// `true` when `found` is a primitive→trait coercion box (`HeapOwned<box>`
    /// or `User(box)`) whose recorded dispatch row matches the trait
    /// `expected` (`User(trait)`). Such a box is built by the return-site
    /// coercion and dispatches the trait through its unbox shims.
    fn is_coercion_box_for(&self, found: &HirType, expected: &HirType) -> bool {
        // A box reaches the trait whatever arguments the slot names: the box is
        // synthesised per `(trait, value type)` and its dispatch row is the
        // proof it satisfies the contract.
        let trait_id = match expected {
            HirType::User(trait_id) | HirType::TraitObject { trait_id, .. } => *trait_id,
            _ => return false,
        };
        let Some(box_id) = found.peel_class_id() else {
            return false;
        };
        self.program
            .trait_box_rows
            .iter()
            .any(|r| r.box_class == box_id && r.trait_id == trait_id)
    }
}

impl<'a> HirVisit for ReturnTypeChecker<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            // `return f();` with a `void` `f` is a value of type `void`, which
            // the assignability rule would wave through (`void` to `void`) while
            // a `void` function has no value to hand back.
            if matches!(self.expected, HirType::Unit) {
                let found = pretty_type(&self.program.types, &e.ty);
                self.errors
                    .push(SemanticError::return_value_in_void_function(&found, e.span));
                walk_hir_stmt(self, stmt);
                return;
            }
            self.check_value(e);
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, StringId, TypeId};
    use axle_hir_core::verdict::HirAllocStrategy;

    use axle_hir::expr::HirExprKind;
    use axle_hir::program::HirTypeDef;

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::dummy()
    }

    /// Build a two-class hierarchy `Animal` ← `Cat` so the `User↔User`
    /// subclass path is exercised. Returns `(types, animal_id, cat_id)`.
    fn class_hierarchy() -> (Vec<(TypeId, HirTypeDef)>, TypeId, TypeId) {
        let animal_id = TypeId::new(0);
        let cat_id = TypeId::new(1);
        let class = |name: &str, base: Option<TypeId>| HirTypeDef::Class {
            name: name.into(),
            base,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        };
        let types = vec![
            (animal_id, class("Animal", None)),
            (cat_id, class("Cat", Some(animal_id))),
        ];
        (types, animal_id, cat_id)
    }

    fn return_stmt(value: HirExpr) -> HirBlock {
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(value)), sp())],
            sp(),
        )
    }

    fn run(
        expected: &HirType,
        body: &HirBlock,
        types: &[(TypeId, HirTypeDef)],
    ) -> Vec<SemanticError> {
        // A program holding the fixture's type table: the checker asks it for
        // the class hierarchy, and for the trait edges and coercion boxes a
        // trait-typed slot needs. The fixtures declare neither.
        let mut program = HirProgram::default();
        program.types = types.to_vec();
        let mut errors = Vec::new();
        ReturnTypeChecker {
            expected,
            program: &program,
            errors: &mut errors,
        }
        .check_body(body);
        errors
    }

    /// `return "x";` (String) in a function declared to return `i32`
    /// is a type mismatch — fires E0001.
    #[test]
    fn test_return_type_string_into_i32_reports_mismatch() {
        let body = return_stmt(HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::String,
            HirExprKind::StringLiteral(StringId::new(0)),
        ));
        let errs = run(&HirType::I32, &body, &[]);
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0001);
    }

    /// The expression a body ends on is returned, so it is held to the same rule.
    #[test]
    fn test_tail_string_into_i32_reports_mismatch_and_void_function_discards_it() {
        let text = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::String,
            HirExprKind::StringLiteral(StringId::new(0)),
        );
        let body = HirBlock::with_result(vec![], text, sp());

        let errs = run(&HirType::I32, &body, &[]);
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0001);
        assert!(run(&HirType::Unit, &body, &[]).is_empty());
        assert!(run(&HirType::String, &body, &[]).is_empty());
    }

    /// The valid contrast: `return share new Report(...)` lowers to a
    /// `SharedAlloc` typed `HeapShared<..>`, which flows into the
    /// `Shared<Report>` return slot cleanly (identity) — no E0034.
    #[test]
    fn test_return_shared_alloc_into_shared_is_clean() {
        let report_id = TypeId::new(3);
        let shared_ty = HirType::HeapShared(Box::new(HirType::User(report_id)));
        let alloc = axle_hir::expr::HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ctor_fid: None,
            ty: report_id,
            args: Vec::new(),
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
        };
        let body = return_stmt(HirExpr::new(
            HirNodeId::new(1),
            sp(),
            shared_ty.clone(),
            HirExprKind::SharedAlloc(alloc),
        ));
        let errs = run(&shared_ty, &body, &[]);
        assert!(errs.is_empty(), "a shared allocation is a valid return");
    }

    /// `return cat;` (a `Cat` instance) into a function whose declared
    /// return type is the superclass `Animal` is accepted — the class
    /// `base` chain makes `Cat` assignable to `Animal`.
    #[test]
    fn test_return_type_subclass_into_superclass_is_clean() {
        let (types, animal_id, cat_id) = class_hierarchy();
        let body = return_stmt(HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::User(cat_id),
            HirExprKind::SelfExpr,
        ));
        let errs = run(&HirType::User(animal_id), &body, &types);
        assert!(
            errs.is_empty(),
            "Cat is a subclass of Animal — must be assignable, got {:?}",
            errs
        );
    }

    /// `return 3.9;` (f64) in a function declared to return `i32` is a
    /// lossy implicit float→int conversion — rejected with the dedicated
    /// diagnostic (same verdict as the surface `as` cast), not a silent
    /// truncation.
    #[test]
    fn test_return_type_float_into_int_reports_lossy_conversion() {
        let body = return_stmt(HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::F64,
            HirExprKind::FloatLiteral(3.9),
        ));
        let errs = run(&HirType::I32, &body, &[]);
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0001);
        assert!(
            errs[0].message.contains("the fraction would be lost"),
            "expected the dedicated float-to-int diagnostic, got: {}",
            errs[0].message
        );
    }

    /// The reverse (`return animal;` into a `Cat` slot) is NOT
    /// assignable — an upcast is sound, a downcast is not.
    #[test]
    fn test_return_type_superclass_into_subclass_reports_mismatch() {
        let (types, animal_id, cat_id) = class_hierarchy();
        let body = return_stmt(HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::User(animal_id),
            HirExprKind::SelfExpr,
        ));
        let errs = run(&HirType::User(cat_id), &body, &types);
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0001);
    }
}
