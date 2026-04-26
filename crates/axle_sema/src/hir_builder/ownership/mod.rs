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
pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in &program.functions {
        if f.is_native {
            continue;
        }
        consume::check_function(f, errors);
        mutate::check_function(f, errors);
        // Vague 4 (E0506 — use after free): a linear, non-CFG-aware
        // walker that flags the trivial `free(x); ...; use(x);` shape.
        // The richer Consumed/MaybeConsumed/free-balance/refcount-balance
        // diagnostics from the rearchitecture catalog (E0501/E0504/
        // E0505/E0507/E0508) wire in once the CFG meet lands. The
        // current check has no false positives on the existing samples.
        flow::check_function(program, f, errors);
    }
}
