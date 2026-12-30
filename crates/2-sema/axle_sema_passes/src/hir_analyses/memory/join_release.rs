//! Stamp `HirJoinCreate::elem_drop` — how a join's collector releases a
//! collected result it will not hand on — so codegen reads the release instead
//! of classifying `elem_result` itself (CONV-001).
//!
//! Not written by `machine_lowering`, which stamps the sibling
//! `HirFunction::machine_result_drop`: a join can sit in a function that pass
//! never visits, so this one walks every body.
//!
//! An analysis because it reads the *final* `elem_result`, after every
//! instantiation and transform. Overwritten unconditionally, so a stamp
//! carried in from a serialised program cannot survive. Mandatory: an absent
//! stamp leaks a cancelled join's collected results.
//!
//! The release is kept only when the values the join collects are its own
//! (`HirJoinCreate::collected`, which `drop_insertion` proves on the natural
//! body, where each child's launch is still a call): a child whose target
//! returns an alias (`return h.n;`) hands the collector an object its real
//! owner still releases. Anything not proven stamps `None` — a cancelled join
//! leaks its collected values, never releases one twice.
//!
//! An owned array is released as a buffer: its slots are walked only when they
//! hold counts, since nothing here proves who owns the objects in them.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::verdict::{SlotDropKind, SlotOwnership, ValueRelease};

use axle_hir::expr::{HirExpr, HirExprKind, HirJoinCreate};
use axle_hir::program::HirProgram;
use axle_hir::query::indices::TypeIndices;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

/// Stamp `elem_drop` on every `JoinCreate` in every function body.
pub(crate) fn run(program: &mut HirProgram) {
    let destructors = TypeIndices::compute(program).destructors;
    let mut stamper = JoinReleaseStamper {
        handle_classes: &program.stdlib_handle_classes,
        destructors: &destructors,
    };
    for function in program.functions.iter_mut() {
        stamper.visit_block(&mut function.body);
    }
}

/// Walks the canonical HIR, so a join nested in an operand, an arm or a
/// synthesised machine is reached without a hand-rolled descent.
struct JoinReleaseStamper<'a> {
    /// The program's stdlib handle classes, whose values the classification
    /// must not hand to an object release.
    handle_classes: &'a HashSet<TypeId>,
    /// The classes a last count runs a destructor for.
    destructors: &'a HashMap<TypeId, FunctionId>,
}

impl JoinReleaseStamper<'_> {
    /// The release of one value `join` collected. The children are proven to hand
    /// an array over, and nothing is known of what its slots hold.
    fn release_of_element(&self, join: &HirJoinCreate) -> Option<ValueRelease> {
        match join.collected {
            SlotOwnership::Borrowed => None,
            SlotOwnership::Owned => SlotDropKind::of_value(&join.elem_result, self.handle_classes)
                .map(ValueRelease::Slot)
                .or_else(|| {
                    ValueRelease::of_array_with_unproven_slots(&join.elem_result, |class| {
                        self.destructors.contains_key(&class)
                    })
                }),
        }
    }
}

impl HirVisitMut for JoinReleaseStamper<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::JoinCreate(join) = &mut expr.kind {
            join.set_elem_drop(self.release_of_element(join));
        }
        walk_hir_expr_mut(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::{ArraySize, HirType};
    use axle_hir_core::verdict::{ArrayElementCleanup, UnconsumedArray};

    use axle_hir::expr::HirJoinCreate;
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    /// A program whose one function holds a join over values of type `elem`,
    /// collected as `collected`.
    fn join_returning(elem: HirType, collected: SlotOwnership) -> HirProgram {
        let futures = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::NullLiteral,
        );
        let mut join = HirJoinCreate::new(Box::new(futures), elem);
        join.set_collected(collected);
        let join = HirExpr::new(
            HirNodeId::new(1),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::JoinCreate(join),
        );
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(join), Span::new(0, 1))],
                Span::new(0, 1),
            ),
            ..Default::default()
        });
        program
    }

    fn stamped(program: &HirProgram) -> Option<ValueRelease> {
        let HirStmtKind::Expression(expr) = &program.functions[0].body.stmts[0].kind else {
            panic!("the body is the one join statement");
        };
        let HirExprKind::JoinCreate(join) = &expr.kind else {
            panic!("the statement is the join");
        };
        join.elem_drop.clone()
    }

    #[test]
    fn test_join_release_owned_element_is_stamped_with_its_class() {
        let class = TypeId::new(4);
        let owned = HirType::HeapOwned(Box::new(HirType::User(class)));
        let mut program = join_returning(owned, SlotOwnership::Owned);
        run(&mut program);
        let object = SlotDropKind::Owned(Some(class));
        assert_eq!(stamped(&program), Some(ValueRelease::Slot(object)));
    }

    /// A collected array is released with its buffer; its strings, which no
    /// proof about the children covers, are left alone.
    #[test]
    fn test_join_release_array_element_is_released_through_its_walk() {
        let names = HirType::Array {
            elem: Box::new(HirType::String),
            size: ArraySize::Dynamic,
        };
        let cases = [
            (
                SlotOwnership::Owned,
                Some(ValueRelease::Array(Box::new(UnconsumedArray {
                    array: names.clone(),
                    element_cleanup: ArrayElementCleanup::None,
                }))),
            ),
            (SlotOwnership::Borrowed, None),
        ];
        for (collected, expected) in cases {
            let mut program = join_returning(names.clone(), collected);
            run(&mut program);
            assert_eq!(stamped(&program), expected, "{collected:?}");
        }
    }

    /// A join whose children are not all proven to hand their values over
    /// may hold an object its real owner still releases: a cancelled join
    /// leaves what it collected alone.
    #[test]
    fn test_join_release_values_it_does_not_own_are_left_unreleased() {
        let owned = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(4))));
        let mut program = join_returning(owned, SlotOwnership::Borrowed);
        run(&mut program);
        assert_eq!(stamped(&program), None);
    }

    #[test]
    fn test_join_release_scalar_element_is_left_unreleased() {
        let mut program = join_returning(HirType::I64, SlotOwnership::Owned);
        run(&mut program);
        assert_eq!(stamped(&program), None);
    }
}
