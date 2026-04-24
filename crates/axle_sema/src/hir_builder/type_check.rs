//! Return-expression type compatibility.
//!
//! Coherence P-02 / F-02 split the former four-walker
//! `type_check.rs` into this file (one real type rule) plus
//! `flow.rs` (the three control-flow validators +
//! reachability analysis). Keep the files paired in
//! `build_with_ctx` — they both belong to the late-pass batch —
//! but separated so the name on each one matches its content.
//!
//! **E0001 return-expression type mismatch** — a `return expr;`
//! whose expression type isn't assignable to the function's
//! declared return type. Uses the canonical
//! `assignability::is_assignable_with_class_base` so `User↔User`
//! honours the class `base` chain (audit D7 / BUG-SEMA-18).

use crate::assignability::{is_assignable_with_class_base, walk_class_base, AssignContext};
use crate::error::SemanticError;
use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef, TypeId};

pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in &program.functions {
        if f.is_native {
            continue;
        }
        ReturnTypeChecker {
            expected: &f.return_type,
            types: &program.types,
            errors,
        }
        .visit_block(&f.body);
    }
}

struct ReturnTypeChecker<'a> {
    expected: &'a HirType,
    types: &'a [(TypeId, HirTypeDef)],
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> HirVisit for ReturnTypeChecker<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            // Audit D7 / BUG-SEMA-18: when both sides are user types,
            // walk the class `base` chain so
            // `return subclass_instance;` into a superclass slot is
            // accepted but unrelated classes are rejected. The late
            // pass holds only `&[(TypeId, HirTypeDef)]`, so it shares
            // the walk helper with `SemaCtx::is_subclass_or_same`
            // through `assignability::walk_class_base`.
            let types = self.types;
            let ok = is_assignable_with_class_base(
                &e.ty,
                self.expected,
                AssignContext::Return,
                |sub, sup| walk_class_base(types, sub, sup),
            );
            if !ok {
                self.errors.push(SemanticError::return_expr_type_mismatch(
                    &format!("{:?}", self.expected),
                    &format!("{:?}", e.ty),
                    e.span,
                ));
            }
        }
        walk_hir_stmt(self, stmt);
    }
}
