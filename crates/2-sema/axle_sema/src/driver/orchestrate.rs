//! `SemaPipeline` — the driver of a whole sema run: the lowering, then the
//! pass pipeline over what it produced.
//!
//! [`SemaPipeline::run_recovering`] encodes the one ordering this crate owns
//! and its gate — the passes run only on a program lowering left clean — and
//! always returns the lowered HIR, even on error, for tooling;
//! [`SemaPipeline::run`] wraps it into the strict `Result` the codegen path
//! consumes. What lowering does is `axle_sema_lowering::lowering::Lowering`;
//! everything after it is `axle_sema_passes::pipeline::ProgramRun`.

use std::mem;

use axle_common::Profiler;

use axle_hir::program::HirProgram;

use axle_sema_lowering::lowering::{Lowered, Lowering};
use axle_sema_passes::pipeline::{self, PipelineConfig, ProgramRun, RunRequest};

use crate::SemanticError;

/// One run: the lowering to perform, what the caller asked of the passes, and
/// the diagnostics gathered so far.
pub(crate) struct SemaPipeline<'a> {
    lowering: Lowering<'a>,
    /// What the caller asked of the pass tables, and the configuration it
    /// selects: both fixed before lowering starts.
    request: RunRequest,
    config: PipelineConfig,
    /// Holds the refusals of the request itself until lowering adds its own.
    errors: Vec<SemanticError>,
    /// Pass profiler, threaded to the transform / analysis drivers so
    /// each sub-pass records its own timing + RSS. `None` on every
    /// path but `axle build --verbose` (zero overhead then).
    profiler: Option<&'a Profiler>,
}

impl<'a> SemaPipeline<'a> {
    pub(crate) fn new(
        lowering: Lowering<'a>,
        request: RunRequest,
        profiler: Option<&'a Profiler>,
    ) -> Self {
        let mut errors = Vec::new();
        let config = request.config(&mut errors);
        Self {
            lowering,
            request,
            config,
            errors,
            profiler,
        }
    }

    /// Refusals found before the lowering ran — the pre-lowering vetting of the
    /// AST — join the run's error list, so the pass pipeline's gate sees them
    /// the way it sees the lowering's own.
    pub(crate) fn with_prior_refusals(mut self, refusals: Vec<SemanticError>) -> Self {
        self.errors.extend(refusals);
        self
    }

    /// Drive the full pipeline: name registration always runs. The passes run
    /// only while the error list is empty — the request's and the order
    /// table's findings, the lowering's, then each pass step's own, re-tested
    /// between steps by `ProgramRun`. Diagnostics are sorted on every exit
    /// path.
    pub(crate) fn run(self) -> Result<HirProgram, Vec<SemanticError>> {
        let (program, errors) = self.run_recovering();
        if errors.is_empty() {
            Ok(program)
        } else {
            Err(errors)
        }
    }

    /// Like [`Self::run`] but **always** returns the lowered HIR, even when
    /// lowering or the blocking checks reported errors. The passes after the
    /// lowering still run only on a clean program. Tooling — notably the LSP — uses
    /// this so hover / go-to-definition / completion keep working on a
    /// mid-edit file that doesn't yet compile (the returned HIR may carry
    /// `HirType::Error` nodes and lacks the late analysis stamps, which is
    /// fine for read-only IDE queries). Never call it on the
    /// codegen path: a non-empty error list means the HIR is not safe to
    /// lower to LLVM.
    pub(crate) fn run_recovering(self) -> (HirProgram, Vec<SemanticError>) {
        let Self {
            lowering,
            request,
            config,
            mut errors,
            profiler,
        } = self;
        // Before any table runs: is the order they will run in well-formed as one sequence?
        // Each table validates itself at construction, which says nothing about the two global
        // tier rules — "no optional pass before a verifier" is vacuous inside a table holding
        // no verifier. Computed once per process.
        pipeline::report_if_invalid(&mut errors);
        let Lowered {
            mut program,
            errors: lowering_errors,
        } = lowering.run(profiler);
        // Append rather than assign: an assignment discards the request and
        // whole-order findings pushed into this same vector above.
        errors.extend(lowering_errors);

        if errors.is_empty() {
            let run = ProgramRun {
                program: &mut program,
                errors: &mut errors,
                request: &request,
                config: &config,
                profiler,
            };
            run.run();
        }
        sort_errors(&mut errors);
        (program, mem::take(&mut errors))
    }
}

/// Stable sort by `(span.start, code)` so the diagnostic order is
/// deterministic across pass reshuffles — LSP / CLI consumers and
/// tests can rely on it matching source order.
fn sort_errors(errors: &mut [SemanticError]) {
    errors.sort_by_key(|e| (e.span.start(), e.code as u32));
}
