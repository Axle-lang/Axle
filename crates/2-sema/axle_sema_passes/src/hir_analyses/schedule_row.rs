//! The row vocabulary of the analyses table: the run context, the row type, the
//! `optional` marker, and the two macros that write a row.
//!
//! Kept apart from [`super::schedule`], which is the ordered data: a reader of the
//! table should meet rows, not the machinery that qualifies them. The macros live
//! here so the table and its split-off slice ([`super::schedule_bounds`]) build
//! rows the same way.

use axle_hir::program::HirProgram;

use axle_sema_kernel::pass::{PassTier, PipelineEntry};

use crate::pass::facts::FactSet;

/// What the analyses phase needs from the run: whether the optional rows run at
/// all. `-O0` clears it and every row marked `optional` is skipped.
pub(super) struct AnalysesCtx {
    pub(super) run_optional: bool,
}

/// The analyses table's row type: it derives onto the program and reports
/// nothing.
pub(super) type Row = PipelineEntry<HirProgram, (), AnalysesCtx, FactSet>;

/// Mark a row optional: `PassTier::Optimise`, and skipped at the floor.
///
/// A claim, not a convenience: the row asserts that skipping it still compiles
/// to correct code, because each stamp it would have written defaults to the
/// conservative answer — which is why its row below names that answer. Held by
/// two differential guards at the floor: identical diagnostics
/// (`axle_sema/tests/transform_independence.rs`) and identical runtime behaviour
/// (`axle_cli`'s `opt_floor_equivalence`).
///
/// A wrapper rather than a macro argument because `optional(analysis!(…))` reads
/// as what it is at the call site.
pub(super) fn optional(row: Row) -> Row {
    Row {
        tier: PassTier::Optimise,
        gate: |c: &AnalysesCtx, _: &()| c.run_optional,
        ..row
    }
}

/// One analysis row: its label, its intra-phase `requires`, the compute entry
/// point, and the `analyses_run` bit it flips on completion.
///
/// Mandatory by default; a row opts out through [`optional`]. Forgetting the
/// marker costs a pass that runs when it need not, while a wrong `optional` is a
/// `-O0` that miscompiles.
///
/// The names the expansion uses (`PipelineEntry`, `PassTier`, `StampPass`,
/// `always`, `no_hook`) resolve at the invocation site, so each table module
/// imports them; `$crate` cannot reach kernel types.
macro_rules! analysis {
    ($label:literal, $run:path $(, requires = $req:expr)? $(, flips = $flip:ident)?) => {
        PipelineEntry {
            label: $label,
            tier: PassTier::Lower,
            requires: analysis!(@req $($req)?),
            provides: &[],
            forbids: &[],
            gate: always,
            pass: Box::new(StampPass::new($run)),
            on_ran: analysis!(@flip $($flip)?),
        }
    };
    (@req $req:expr) => { $req };
    (@req) => { &[] };
    (@flip $flip:ident) => { |p: &mut HirProgram| p.mark_analysis_ran(|ran| &mut ran.$flip) };
    (@flip) => { no_hook };
}

/// A row that **rewrites** the HIR rather than only deriving onto it.
///
/// A rewrite cannot claim the `StampPass` adapter's "only ever adds", so it
/// declares its invalidation set instead.
macro_rules! rewrite {
    ($label:literal, $run:path, destroys = $facts:expr
     $(, requires = $req:expr)? $(, flips = $flip:ident)?) => {
        PipelineEntry {
            label: $label,
            tier: PassTier::Lower,
            requires: analysis!(@req $($req)?),
            provides: &[],
            forbids: &[],
            gate: always,
            pass: Box::new(RewritePass::new($run, $facts)),
            on_ran: analysis!(@flip $($flip)?),
        }
    };
}

pub(super) use analysis;
pub(super) use rewrite;
