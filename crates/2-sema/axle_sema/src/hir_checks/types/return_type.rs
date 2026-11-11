//! Return-expression type compatibility.
//!
//! **E0001 return-expression type mismatch** — a `return expr;`
//! whose expression type isn't assignable to the function's
//! declared return type. Uses the canonical
//! `assignability::is_assignable_checked` so `User↔User`
//! honours the class `base` chain.

use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{HirProgram, HirStmt, HirStmtKind, HirType};

use crate::assignability::{is_assignable_in_program, plain_new_into_shared, AssignContext};
use crate::error::SemanticError;
use crate::hir_checks::harness;
use crate::pretty::{pretty_type, pretty_type_id};

pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    harness::for_each_user_function(program, errors, |f, errors| {
        ReturnTypeChecker {
            expected: &f.return_type,
            program,
            errors,
        }
        .visit_block(&f.body);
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
            // A plain `return new T(...)` into a `Shared<T>` slot is an unsound
            // tier promotion — the owned allocation carries no refcount header.
            // The pointer-peeling assignability rules would accept it (the return
            // type keeps a redundant `Shared<T*>` layer), so reject it here with
            // the `share new` hint before the generic check waves it through.
            if let Some(class_id) = plain_new_into_shared(e, self.expected) {
                let name = pretty_type_id(&self.program.types, class_id);
                self.errors
                    .push(SemanticError::plain_new_into_shared(&name, e.span));
                walk_hir_stmt(self, stmt);
                return;
            }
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
            // When both sides are user types, walk the class `base`
            // chain so `return subclass_instance;` into a superclass
            // slot is accepted but unrelated classes are rejected.
            let program = self.program;
            let ok = self.is_coercion_box_for(&e.ty, self.expected)
                || is_assignable_in_program(program, &e.ty, self.expected, AssignContext::Return);
            if !ok {
                let found = pretty_type(&self.program.types, &e.ty);
                let expected = pretty_type(&self.program.types, self.expected);
                // `return <float>;` into an integer slot is the lossy conversion
                // the surface `as` cast rejects: give it the dedicated diagnostic
                // so the implicit and explicit paths stay consistent.
                let err = if e.ty.is_float() && self.expected.is_integer() {
                    SemanticError::implicit_float_to_int_forbidden(&found, &expected, e.span)
                } else {
                    SemanticError::return_expr_type_mismatch(&expected, &found, e.span)
                };
                self.errors.push(err);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirAllocStrategy, HirBlock, HirExpr, HirExprKind, HirNodeId, HirStmt, HirTypeDef, StringId,
        TypeId,
    };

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
        .visit_block(body);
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

    /// `return new Report(...)` (a plain `HeapAlloc`) into a
    /// `Shared<Report>` return slot is the unsound tier promotion — a
    /// non-shared allocation has no refcount header. It is rejected with
    /// the dedicated E0034 (carrying the `share new` hint), even though
    /// the signature's `HeapShared<HeapOwned<..>>` shape would let the
    /// pointer-peeling assignability rule wave it through.
    #[test]
    fn test_return_plain_new_into_shared_reports_e0034() {
        let report_id = TypeId::new(3);
        let alloc = axle_hir::HirAllocation {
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
            HirType::HeapOwned(Box::new(HirType::User(report_id))),
            HirExprKind::HeapAlloc(alloc),
        ));
        let expected = HirType::HeapShared(Box::new(HirType::HeapOwned(Box::new(HirType::User(
            report_id,
        )))));
        let errs = run(&expected, &body, &[]);
        assert_eq!(errs.len(), 1, "exactly one diagnostic");
        assert_eq!(errs[0].code, ErrorCode::E0034);
        assert!(errs[0].hint.is_some(), "E0034 carries the `share new` hint");
    }

    /// The valid contrast: `return share new Report(...)` lowers to a
    /// `SharedAlloc` typed `HeapShared<..>`, which flows into the
    /// `Shared<Report>` return slot cleanly (identity) — no E0034.
    #[test]
    fn test_return_shared_alloc_into_shared_is_clean() {
        let report_id = TypeId::new(3);
        let shared_ty = HirType::HeapShared(Box::new(HirType::User(report_id)));
        let alloc = axle_hir::HirAllocation {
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
            errs[0].message.contains("float-to-int"),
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
