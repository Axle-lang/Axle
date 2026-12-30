//! What one function names, beyond the bodies it calls.
//!
//! The call graph answers "which body does this call run". Two more kinds of
//! reference keep a body alive without a call to it being written: a function
//! taken as a **value** (a function reference, a closure, a coroutine's resume
//! function, an arena finaliser), and a **type**, whose destructor and dispatch
//! rows codegen emits calls to wherever a value of that type is released or
//! dispatched on. Types are collected from every place a value has one — the
//! signature, the locals, each expression — so a release the compiler inserts
//! is covered by the type of what it releases, whatever statement carries it.

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

/// The functions and types a function names outside its call sites.
#[derive(Debug, Default)]
pub(in crate::hir_passes) struct BodyReferences {
    pub(in crate::hir_passes) functions: Vec<FunctionId>,
    pub(in crate::hir_passes) types: HashSet<TypeId>,
}

impl BodyReferences {
    /// Everything `function` names: its signature, its locals, its body.
    pub(in crate::hir_passes) fn of(function: &HirFunction) -> Self {
        let mut references = Self::default();
        references.note_signature(function);
        references.visit_block(&function.body);
        references
    }

    fn note_signature(&mut self, function: &HirFunction) {
        function
            .params
            .iter()
            .for_each(|param| self.note_type(&param.ty));
        function
            .locals
            .iter()
            .for_each(|local| self.note_type(&local.ty));
        function.throws.iter().for_each(|ty| self.note_type(ty));
        self.note_type(&function.return_type);
        self.types.extend(function.kind.class());
        self.types.extend(function.machine_frame());
    }

    fn note_type(&mut self, ty: &HirType) {
        ty.for_each_named_type(&mut |id| {
            self.types.insert(id);
        });
    }
}

impl HirVisit for BodyReferences {
    fn visit_expr(&mut self, expr: &HirExpr) {
        self.note_type(&expr.ty);
        if let HirExprKind::FnValue(function) = &expr.kind {
            self.functions.push(*function);
        }
        if let HirExprKind::Closure(closure) = &expr.kind {
            self.functions.push(closure.fid);
        }
        if let HirExprKind::CoroCreate(coroutine) = &expr.kind {
            self.functions.push(coroutine.resume);
            self.types.insert(coroutine.frame_type);
        }
        if let HirExprKind::ArenaAlloc(allocation) = &expr.kind {
            self.functions.extend(allocation.finalizer);
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};

    use axle_hir::program::{HirLocal, HirParameter};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    const CLASS: TypeId = TypeId::new(7);
    const TRAIT: TypeId = TypeId::new(9);
    const TARGET: FunctionId = FunctionId::new(3);

    fn span() -> Span {
        Span::new(0, 1)
    }

    fn body_of(expr: HirExpr) -> HirFunction {
        HirFunction {
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(expr), span())],
                span(),
            ),
            ..Default::default()
        }
    }

    #[test]
    fn test_body_references_function_taken_as_a_value_is_named() {
        let function = body_of(HirExpr::new(
            HirNodeId::new(0),
            span(),
            HirType::Unit,
            HirExprKind::FnValue(TARGET),
        ));

        assert_eq!(BodyReferences::of(&function).functions, vec![TARGET]);
    }

    /// A type is named wherever a value has one: an expression, a parameter, a
    /// local, and inside a wrapper.
    #[test]
    fn test_body_references_types_are_collected_from_every_typed_place() {
        let mut function = body_of(HirExpr::new(
            HirNodeId::new(0),
            span(),
            HirType::HeapOwned(Box::new(HirType::User(CLASS))),
            HirExprKind::Error,
        ));
        function.params.push(HirParameter {
            ty: HirType::Nullable(Box::new(HirType::User(TRAIT))),
            ..Default::default()
        });
        function.locals.push(HirLocal {
            id: LocalId::new(0),
            ty: HirType::User(TypeId::new(11)),
            ..Default::default()
        });

        let types = BodyReferences::of(&function).types;

        assert!(types.contains(&CLASS));
        assert!(types.contains(&TRAIT));
        assert!(types.contains(&TypeId::new(11)));
    }

    #[test]
    fn test_body_references_scalar_body_names_nothing() {
        let function = body_of(HirExpr::new(
            HirNodeId::new(0),
            span(),
            HirType::I32,
            HirExprKind::Error,
        ));

        let references = BodyReferences::of(&function);

        assert!(references.functions.is_empty());
        assert!(references.types.is_empty());
    }
}
