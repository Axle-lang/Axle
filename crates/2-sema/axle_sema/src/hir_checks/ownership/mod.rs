//! HIR-based ownership diagnostics. One file per rule:
//!
//! - [`mutate`] — **E0281** `mut<T>` parameter declared but never mutated.
//! - [`flow`]   — **E0501-E0508** flow-sensitive ownership tracking
//!   (consume / use-after-free / conditional consume / free balance /
//!   refcount balance).
//! - [`borrow_escape`] — **E0513** a `borrowed`/`mut` reference binding, or
//!   an owning field read out of one, that escapes its owner (returned, or
//!   stored into a field).
//! - [`receiver_move`] — **E0765** a field of `self` handed to a new owner
//!   while `self` keeps it.
//!
//! [`check`] is the entry point and runs every wired rule sequentially
//! against each non-native function. The flow tracker is the sole
//! consume analysis: the counter-based predecessor was branch-blind
//! and produced false positives on conditional consume, so its E0280
//! diagnostic has been superseded by the flow tracker's branch-aware
//! E0501.

pub mod borrow_escape;
pub mod flow;
pub mod mutate;
mod projection;
pub mod receiver_move;
pub mod receiver_mut;

use axle_hir::HirProgram;
use axle_hir_facts::ownership::retention::OwnershipFacts;

use super::harness;
use crate::error::SemanticError;

/// Entry point — called by `build_with_ctx` after the HIR is built.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    // Built once for the whole program: the tables cover every callee, so a
    // per-function build would re-derive them once per function checked.
    let facts = OwnershipFacts::build(program);
    harness::for_each_user_function(program, errors, |f, errors| {
        // A carried generic-collection body is stdlib-authored Axle that was
        // already ownership-checked at the stdlib build (on the template); its
        // per-instance clone carries compiler-managed refcount (the
        // `element_ownership` store-inc + the synthesised destructor's
        // per-element dec — a legitimate cross-function retain/release pair the
        // in-function E0508 balance check cannot see). Re-checking it here is
        // redundant and would flag that escaping co-ownership as an imbalance.
        if f.carried_body {
            return;
        }
        mutate::check_function(f, errors);
        flow::check_function(&facts, f, errors);
        borrow_escape::check_function(program, f, errors);
        receiver_move::check_function(program, &facts, f, errors);
        receiver_mut::check_function(program, f, errors);
    });
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLocal,
        HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType, LocalId, SlotClass,
    };

    use super::*;
    use crate::error::ErrorCode;

    /// Synthetic `free(x); x;` that the flow tracker flags as E0506.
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
