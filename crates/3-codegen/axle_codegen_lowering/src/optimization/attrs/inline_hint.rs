//! The LLVM inlining attribute a sema-stamped [`InlineHint`] earns.
//!
//! Sema's `Always` tier says a body is small enough to fold. Whether LLVM must
//! be *forced* to depends on whether a cost model is there to decide instead:
//!
//! - at `-O0` no pass runs, so the stamp is a record the unoptimised module
//!   carries and nothing consumes it;
//! - from `-O1` the cost-model inliner runs and sees what sema cannot: how many
//!   sites call the body, how hot they are, and what the caller has already
//!   grown to. Forcing there removes its say. Every small function folds into
//!   every caller whatever the caller has become, so a startup routine ends up
//!   as one enormous body, and — with no InstCombine or
//!   GVN in the `-O1` pipeline — the guard each inlined copy re-emits is never
//!   folded back. `inlinehint` keeps the nudge toward folding and leaves the
//!   verdict to the model.
//!
//! A body whose fold was demanded, by the author (`@inline(always)`) or by the
//! compiler for a copy it made, stays `alwaysinline` at every level: that is a
//! demand, not an estimate.
//!
//! The codegen unit a body is defined in changes nothing. Forcing the copies a split
//! build makes looks like the way to keep its folds, and is how it explodes: each
//! forced body lands in the next one up the chain, and the growth multiplies at every
//! level.
//!
//! "Is this small?" is sema's (`axle_sema_passes::hir_analyses::inline_decision::run`)
//! and is stamped on `HirFunction::inline_hint`; this reads the stamp, the
//! request and the level, and names the matching attribute — no HIR-shape
//! inspection, "codegen reads, sema decides".
//!
//! One function over an exhaustive `match`, because the variants are one
//! decision: a fourth lands here as a compile error rather than as an arm
//! nobody wrote.

use axle_hir_core::verdict::{InlineHint, InlineRequest};

use axle_hir::program::HirFunction;

use axle_codegen_llvm_kernel::annotate::AttrKind;

use crate::opt_level::OptLevel;
use crate::{read, ProgramCodegen};

/// The attribute `f`'s stamped hint earns at the level being built, or `None`
/// for a body sema left to the inliner's own judgement.
pub(crate) fn attr(cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Option<AttrKind> {
    earned(
        read::function::inline_hint(f),
        read::function::inline_request(f),
        cg.opts.opt_level,
    )
}

/// [`attr`] over its inputs, so the table can be read and tested without a
/// program.
fn earned(hint: InlineHint, request: InlineRequest, level: OptLevel) -> Option<AttrKind> {
    match hint {
        InlineHint::Always if request.folds_into_every_caller() => Some(AttrKind::Alwaysinline),
        InlineHint::Always if level.runs_cost_model_inliner() => Some(AttrKind::Inlinehint),
        InlineHint::Always => Some(AttrKind::Alwaysinline),
        InlineHint::Hint => Some(AttrKind::Inlinehint),
        InlineHint::None => None,
        InlineHint::Never => Some(AttrKind::Noinline),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNMARKED: InlineRequest = InlineRequest::Unmarked;

    /// `-O0` runs no pass, so the forced attribute is inert metadata — the
    /// record the unoptimised module carries, not a decision anything acts on.
    /// It is the only level that forces a size-derived `Always`.
    #[test]
    fn test_earned_size_derived_always_is_forced_only_at_o0() {
        assert_eq!(
            earned(InlineHint::Always, UNMARKED, OptLevel::O0),
            Some(AttrKind::Alwaysinline),
            "O0 runs no pass, so the stamp stays a record"
        );
    }

    #[test]
    fn test_earned_size_derived_always_is_a_hint_where_the_cost_model_runs() {
        for level in [
            OptLevel::O1,
            OptLevel::O2,
            OptLevel::O3,
            OptLevel::Os,
            OptLevel::Oz,
        ] {
            assert_eq!(
                earned(InlineHint::Always, UNMARKED, level),
                Some(AttrKind::Inlinehint),
                "{level:?} runs the cost model, which must keep its verdict"
            );
        }
    }

    /// An author's `@inline(always)` and the compiler's own demand for a copy it
    /// made are both demands, not estimates.
    #[test]
    fn test_earned_a_demand_is_forced_at_every_level() {
        for request in [InlineRequest::Always, InlineRequest::Demanded] {
            for level in [
                OptLevel::O0,
                OptLevel::O1,
                OptLevel::O2,
                OptLevel::O3,
                OptLevel::Os,
                OptLevel::Oz,
            ] {
                assert_eq!(
                    earned(InlineHint::Always, request, level),
                    Some(AttrKind::Alwaysinline),
                    "{request:?} at {level:?}"
                );
            }
        }
    }

    #[test]
    fn test_earned_the_other_tiers_do_not_depend_on_the_level() {
        for level in [OptLevel::O0, OptLevel::O2] {
            assert_eq!(
                earned(InlineHint::Hint, UNMARKED, level),
                Some(AttrKind::Inlinehint)
            );
            assert_eq!(earned(InlineHint::None, UNMARKED, level), None);
            assert_eq!(
                earned(InlineHint::Never, UNMARKED, level),
                Some(AttrKind::Noinline)
            );
        }
    }
}
