//! The teardown a folded child no longer owns.
//!
//! A child folded into its parent is a sub-object of the parent's storage, and
//! the parent's own teardown covers it. An arena site that still named a
//! destructor for it would register one over an interior address, so the finalizer
//! the arena pass stamped is cleared on the one node that constructs it.
//!
//! Entry: [`HirProgram::inline_fields`] is settled. Exit: no arena allocation
//! stored into an inlined field carries a finalizer, which is what lets codegen
//! construct the sub-object from the node as it stands.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{HirExpr, HirExprKind, HirLValue, HirProgram, TypeId};

/// Clear the finalizer of every arena allocation stored into an inlined field.
pub(super) fn clear_folded_finalizers(program: &mut HirProgram) {
    let HirProgram {
        functions,
        lambdas,
        inline_fields,
        ..
    } = program;
    let mut clearing = FoldedFinalizers { inline_fields };
    for function in functions.iter_mut() {
        clearing.visit_block(&mut function.body);
    }
    for lambda in lambdas.iter_mut() {
        clearing.visit_block(&mut lambda.body);
    }
}

struct FoldedFinalizers<'a> {
    inline_fields: &'a HashMap<TypeId, HashSet<u32>>,
}

impl FoldedFinalizers<'_> {
    /// Whether `target` names a field some class folded into its parent.
    fn is_inlined(&self, target: &HirLValue) -> bool {
        match target {
            HirLValue::Field { origin, index, .. } => self
                .inline_fields
                .get(origin)
                .is_some_and(|fields| fields.contains(index)),
            HirLValue::Local(_)
            | HirLValue::Param(_)
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => false,
        }
    }
}

impl HirVisitMut for FoldedFinalizers<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        let HirExprKind::Assign(assign) = &mut expr.kind else {
            return;
        };
        if !self.is_inlined(&assign.target) {
            return;
        }
        if let HirExprKind::ArenaAlloc(arena) = &mut assign.value.kind {
            arena.set_finalizer(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArenaId, CtorDisposition, FunctionId, HirAllocStrategy, HirArenaAllocation,
        HirAssignExpr, HirBlock, HirFunction, HirNodeId, HirStmt, HirStmtKind, HirType, LocalId,
    };

    use super::*;

    const PARENT: TypeId = TypeId::new(0);
    const CHILD: TypeId = TypeId::new(1);
    const FOLDED_FIELD: u32 = 0;
    const POINTER_FIELD: u32 = 1;
    const CHILD_DESTRUCTOR: FunctionId = FunctionId::new(9);

    /// `p.field<index> = <arena Child registering a destructor>`.
    fn store_arena_child(index: u32) -> HirStmt {
        let child = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::User(CHILD))),
            HirExprKind::ArenaAlloc(HirArenaAllocation {
                ty: CHILD,
                args: Vec::new(),
                arena: ArenaId::FRAME,
                strategy: HirAllocStrategy::ArenaBump,
                unwind: Default::default(),
                finalizer: Some(CHILD_DESTRUCTOR),
                ctor_fid: None,
                ctor: CtorDisposition::Invoked,
            }),
        );
        let receiver = HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::User(PARENT))),
            HirExprKind::Local(LocalId::new(0)),
        );
        let assign = HirExpr::new(
            HirNodeId::new(3),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(receiver),
                    index,
                    origin: PARENT,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(child),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())
    }

    fn program_folding_field_zero() -> HirProgram {
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            name: "f".into(),
            body: HirBlock::new(
                vec![
                    store_arena_child(FOLDED_FIELD),
                    store_arena_child(POINTER_FIELD),
                ],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        });
        program
            .inline_fields
            .entry(PARENT)
            .or_default()
            .insert(FOLDED_FIELD);
        program
    }

    fn finalizer_of_store(program: &HirProgram, statement: usize) -> Option<FunctionId> {
        let HirStmtKind::Expression(expr) = &program.functions[0].body.stmts[statement].kind else {
            panic!("the fixture holds an expression statement at {statement}");
        };
        let HirExprKind::Assign(assign) = &expr.kind else {
            panic!("the statement at {statement} is an assignment");
        };
        let HirExprKind::ArenaAlloc(arena) = &assign.value.kind else {
            panic!("the stored value is an arena allocation");
        };
        arena.finalizer
    }

    /// A child folded into its parent is a sub-object: it registers nothing.
    #[test]
    fn test_folded_child_arena_site_loses_its_finalizer() {
        let mut program = program_folding_field_zero();
        clear_folded_finalizers(&mut program);
        assert_eq!(finalizer_of_store(&program, 0), None);
    }

    /// The control: a field that stays a pointer is a separate arena object and
    /// keeps the destructor it registers.
    #[test]
    fn test_unfolded_child_arena_site_keeps_its_finalizer() {
        let mut program = program_folding_field_zero();
        clear_folded_finalizers(&mut program);
        assert_eq!(finalizer_of_store(&program, 1), Some(CHILD_DESTRUCTOR));
    }
}
