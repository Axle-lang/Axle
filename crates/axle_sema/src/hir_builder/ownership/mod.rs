//! HIR-based ownership diagnostics.
//!
//! Vague 3 of the rearchitecture (cf. `AXLE_REARCHITECTURE.md` §2.7 / F-26)
//! split the former monolithic `ownership_check.rs` into one file per
//! rule:
//!
//! - [`consume`] — **E0280** `own<T>` parameter consumed more than once
//!   (counter-based; refined by [`flow`] when ready).
//! - [`mutate`] — **E0281** `mut<T>` parameter declared but never mutated.
//! - [`flow`]   — **E0501-E0508** flow-sensitive ownership tracking
//!   (consume / use-after-free / conditional consume / free balance /
//!   refcount balance). Skeleton for vague 4 of the rearchitecture
//!   (cf. AXLE_REARCHITECTURE.md §3.7) — not yet wired into [`check`]
//!   to avoid false positives on the existing samples; lands behind a
//!   feature flag once validated.
//!
//! [`check`] is the entry point and runs every wired rule sequentially
//! against each non-native function.

pub mod consume;
pub mod flow;
pub mod mutate;

use crate::error::SemanticError;
use axle_hir::HirProgram;

/// Entry point — called by `build_with_ctx` after the HIR is built.
///
/// `check_flow` toggles the flow-sensitive tracker
/// ([`flow::check_function`]). Off by default until its loop
/// fixpoint lands; the CLI surfaces the toggle as
/// `--check-flow-ownership`.
pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>, check_flow: bool) {
    for f in &program.functions {
        if f.is_native {
            continue;
        }
        consume::check_function(f, errors);
        mutate::check_function(f, errors);
        if check_flow {
            // Vague 4 (E0501/E0504/E0505/E0506/E0508 …): linear walk
            // with `meet` at if/else joins, **no** loop fixpoint yet
            // — gated until the CFG fixpoint lands so existing
            // samples don't get false positives.
            flow::check_function(program, f, errors);
        }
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
    /// Used to verify the `check_flow` gate without depending on the
    /// full sema pipeline.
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
            }],
            span: sp,
        };
        let mut p = HirProgram::new();
        p.push_function(f);
        p
    }

    /// W1.2: with the flow tracker off, the `free(x); x;` shape
    /// produces no diagnostic — the gated walker is silent.
    #[test]
    fn flow_off_produces_no_use_after_free_diagnostic() {
        let p = program_with_free_then_use();
        let mut errors = Vec::new();
        check(&p, &mut errors, /* check_flow = */ false);
        assert!(
            !errors
                .iter()
                .any(|e| e.code == crate::error::ErrorCode::E0506),
            "flow gate is off, E0506 must not fire; got {:?}",
            errors
        );
    }

    /// W1.2: with the flow tracker on, the same HIR fires E0506 —
    /// proves the toggle actually wires the walker.
    #[test]
    fn flow_on_emits_use_after_free_diagnostic() {
        let p = program_with_free_then_use();
        let mut errors = Vec::new();
        check(&p, &mut errors, /* check_flow = */ true);
        assert!(
            errors
                .iter()
                .any(|e| e.code == crate::error::ErrorCode::E0506),
            "flow gate is on, expected E0506; got {:?}",
            errors
        );
    }
}
