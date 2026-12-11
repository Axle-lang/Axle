//! `axle check --deep` — the analysis half plus a lowering to LLVM IR.
//!
//! Pipeline role: sema accepting a program is a promise codegen can still
//! refuse to keep — an internal error, a module the verifier rejects. A plain
//! check stops before it, so the language server and `axle_check` cannot see
//! those refusals and the first build reports them. `--deep` runs the same
//! front end a build runs, then lowers the HIR with no optimisation and no link
//! and runs `module.verify()`, producing nothing.
//!
//! Entry: a resolved unit, or a resolved workspace. Exit: `Ok(())` when a build
//! would get past codegen, `Err(())` with the diagnostics on stderr otherwise —
//! the same contract as [`super::run_check_pipeline_unit`].

use axle_hir::program::HirProgram;

use axle_sema::UnreachedBodies;

use axle_codegen::CodegenError;

use super::{errors, front, make_compiler, make_profiler, render, PipelineOptions};

/// How far `axle check` takes the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckDepth {
    /// Lex, parse and sema: fast, and what the language server asks.
    SemaOnly,
    /// Sema, then lower to LLVM IR and verify it: what a build would refuse.
    LoweredAndVerified,
}

/// Lower `hir` as a build would, stopping at a verified module.
///
/// `Err` carries the typed codegen errors so a caller picks its own rendering:
/// the CLI prints them against the source index, the MCP tool folds them into
/// its envelope.
pub fn lower_and_verify(
    hir: &HirProgram,
    entry_path: &str,
    opts: &PipelineOptions,
) -> Result<(), Vec<CodegenError>> {
    make_compiler(entry_path, opts).verify_lowering(hir)
}

/// [`super::run_check_pipeline_unit`] followed by [`lower_and_verify`].
#[allow(clippy::result_unit_err)]
pub fn run_deep_check_pipeline_unit(
    files: &[axle_project::unit::UnitFile],
    opts: PipelineOptions,
) -> Result<(), ()> {
    let prof = make_profiler(&opts);
    let (_program, hir, frames) = front::analyse_unit(
        files,
        opts.opt_level,
        &opts.target_facts(),
        opts.simd_capabilities(),
        &prof,
        true,
        UnreachedBodies::Kept,
    )?;
    let Some(entry) = front::entry_frame(&frames) else {
        return Err(());
    };
    let lowered = lower_and_verify(&hir, &entry.path, &opts);
    render(&prof);
    lowered.map_err(|codegen_errors| {
        errors::print_codegen_errors(&front::source_index(&frames, entry), &codegen_errors);
    })
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    /// A one-function program returning `value`.
    fn returning(value: HirExpr) -> HirProgram {
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(value)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        hir
    }

    /// The shape `check` cannot see: a HIR codegen refuses. `lower_and_verify` is the
    /// function `check --deep` and `axle_check { deep }` share, so it must report it.
    #[test]
    fn test_lower_and_verify_reports_a_program_only_codegen_refuses() {
        let refused = returning(HirExpr::error(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
        ));
        let result = lower_and_verify(&refused, "refused.axle", &PipelineOptions::default());
        assert!(result.is_err(), "an Error node must fail the deep check");
    }

    #[test]
    fn test_lower_and_verify_accepts_a_program_that_lowers() {
        let value = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let result = lower_and_verify(&returning(value), "ok.axle", &PipelineOptions::default());
        assert!(result.is_ok(), "{result:?}");
    }
}
