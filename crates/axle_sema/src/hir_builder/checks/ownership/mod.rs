//! HIR-based ownership diagnostics. One file per rule:
//!
//! - [`mutate`] — **E0281** `mut<T>` parameter declared but never mutated.
//! - [`flow`]   — **E0501-E0508** flow-sensitive ownership tracking
//!   (consume / use-after-free / conditional consume / free balance /
//!   refcount balance).
//!
//! [`check`] is the entry point and runs every wired rule sequentially
//! against each non-native function. The flow tracker is the sole
//! consume analysis: the counter-based predecessor was branch-blind
//! and produced false positives on conditional consume, so its E0280
//! diagnostic has been superseded by the flow tracker's branch-aware
//! E0501.

pub mod flow;
pub mod mutate;

use crate::error::SemanticError;
use axle_hir::HirProgram;

/// Entry point — called by `build_with_ctx` after the HIR is built.
pub(in crate::hir_builder) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in program.iter_user_functions() {
        mutate::check_function(f, errors);
        flow::check_function(program, f, errors);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLocal,
        HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType, LocalId,
    };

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
            params: vec![],
            return_type: HirType::Unit,
            body: HirBlock::new(
                vec![
                    HirStmt::new(HirStmtKind::Free(local_expr.clone()), sp),
                    HirStmt::new(HirStmtKind::Expression(local_expr), sp),
                ],
                sp,
            ),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![HirLocal {
                id: local,
                name: "x".into(),
                ty: HirType::I32,
                span: sp,
                slot_class: axle_hir::SlotClass::default(),
                owns_ffi_string: false,
            }],
            span: sp,
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::default(),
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
            errors
                .iter()
                .any(|e| e.code == crate::error::ErrorCode::E0506),
            "flow tracker must emit E0506 for use-after-free; got {:?}",
            errors
        );
    }
}
