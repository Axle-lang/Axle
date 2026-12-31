//! Ownership diagnostics — one file per rule, each naming its own `E0xxx`.
//!
//! [`check`] is the entry point and runs every wired rule against each
//! non-native function.

pub mod borrow_escape;
mod borrowed_values;
pub mod closeable_check;
pub(crate) mod final_exit;
pub mod flow;
pub mod launch_borrow;
mod lent_result;
mod loop_size;
pub mod mut_value;
pub mod mutate;
mod place_aliases;
mod projection;
pub mod receiver_move;
pub mod receiver_mut;
mod shared_view;

use axle_hir::program::HirProgram;

use axle_sema_facts::ownership::retention::lent_results::LentResults;
use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::place::result_sources::ResultSources;

use super::harness;
use crate::error::SemanticError;

/// Entry point — a row of the blocking-check table, run after the HIR is built.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    // Built once for the whole program: the tables cover every callee, so a
    // per-function build would re-derive them once per function checked.
    let facts = OwnershipFacts::build(program);
    // Likewise one table of what each callee's result names.
    let sources = ResultSources::of_program(program);
    let lent_results = LentResults::of_program(program, &facts);
    harness::for_each_user_function(program, errors, |f, errors| {
        // A carried generic-collection body was ownership-checked at the stdlib
        // build; its per-instance clone carries compiler-managed refcount (a
        // cross-function retain/release pair), so re-checking would flag that
        // co-ownership as a use after move.
        if f.carried_body {
            return;
        }
        mutate::check_function(program, &sources, f, errors);
        flow::check_function(&facts, &sources, program, f, errors);
        borrow_escape::check_function(program, f, errors);
        lent_result::check_function(&facts, &lent_results, f, errors);
        launch_borrow::check_function(program, &facts, &lent_results, f, errors);
        receiver_move::check_function(program, &facts, f, errors);
        receiver_mut::check_function(program, &sources, f, errors);
        mut_value::check_function(program, f, errors);
        shared_view::check_function(&facts, f, errors);
    });
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{HirFunctionKind, SlotClass};

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirLocal, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;
    use crate::error::ErrorCode;

    /// Synthetic `drop x; x;` that the flow tracker flags as E0506.
    fn program_with_free_then_use() -> HirProgram {
        let sp = Span::new(0, 1);
        let local = LocalId::new(0);
        let local_expr = HirExpr::new(
            HirNodeId::new(0),
            sp,
            HirType::I32,
            HirExprKind::Local(local),
        );
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            body: HirBlock::new(
                vec![
                    HirStmt::new(HirStmtKind::Free(local_expr.clone()), sp),
                    HirStmt::new(HirStmtKind::Expression(local_expr), sp),
                ],
                sp,
            ),
            locals: vec![HirLocal {
                id: local,
                name: "x".into(),
                ty: HirType::I32,
                span: sp,
                slot_class: SlotClass::default(),
                owns_ffi_string: false,
                static_buf_count: None,
                load_nonnull: false,
                ..Default::default()
            }],
            span: sp,
            ..Default::default()
        };
        let mut p = HirProgram::new();
        p.push_function(f);
        p
    }

    /// Flow tracker is wired unconditionally and emits E0506 for
    /// the canonical use-after-free shape.
    #[test]
    fn use_after_free_emits_e0506() {
        let p = program_with_free_then_use();
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0506),
            "flow tracker must emit E0506 for use-after-free; got {:?}",
            errors
        );
    }
}
