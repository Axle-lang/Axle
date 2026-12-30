//! The bounds-family rows of the analyses table, split out of [`super::schedule`].
//!
//! [`super::schedule`] holds the ordered table; this module holds the slice of it
//! the bounds family owns, so the table file stays under the line cap. The slice
//! is two runs, not one — `template_body` and `realloc_idiom` sit between them in
//! the table and their position is load-bearing — so each is returned to be
//! spliced at its own point. The rows are verbatim: a reorder is a miscompile, and
//! [`super::schedule`]'s order test is the guard that catches it.

use axle_hir::program::HirProgram;

use axle_sema_kernel::pass::{always, no_hook, PassTier, PipelineEntry, RewritePass, StampPass};

use super::schedule_row::{analysis, optional, rewrite, Row};
use super::*;
use crate::pass::facts::FactSet;

/// The interval and dominance proofs: `range` folds per-value intervals,
/// `bounds_dom` reuses a dominating identical guard, `bounds_redundancy` a
/// dominating affine offset.
pub(super) fn bounds_rows() -> Vec<Row> {
    vec![
        // Interval bounds-check elision; an unproven index keeps `Checked`.
        // Reads the `HirLenSource` `len_source` stamped on each access.
        optional(analysis!("range", range::run, requires = &["len_source"])),
        // Elides a guard a dominating identical one covers; reads `range`'s
        // `check` stamps and the access's stamped `HirLenSource`.
        optional(analysis!(
            "bounds_dom",
            bounds_dom::run,
            requires = &["range", "len_source"]
        )),
        // Elides `arr[v + kA]` under a dominating `arr[v + kD]`, `kD >= kA`.
        // Reads `range`'s `check` stamps and the body's non-negative witness.
        optional(analysis!(
            "bounds_redundancy",
            bounds_redundancy::run,
            requires = &["range", "index_signedness"]
        )),
    ]
}

/// The relational proof and the accessor-fault elisions that read it: the
/// callee write summary its field barrier reads, the accessor-shape stamp, the
/// two rewrites that open a `??` read and drop its box, and the effect
/// recomputation after those rewrites removed calls.
pub(super) fn fault_rows() -> Vec<Row> {
    vec![
        // What a call to each function may write in its caller's memory, a trait
        // call read as unknown: the dispatch rows are not whole until
        // `trait_box_synth`. Floored by `purity` and `nofree`, tainted by
        // `arena_usage`; unrun, every function writes anything.
        optional(analysis!(
            "callee_writes",
            callee_writes::before_dispatch,
            requires = &["purity", "arena_usage", "nofree", "template_body"]
        )),
        // Difference-bound elision where `range`'s intervals fall short. Reads
        // the write summary to lift a field barrier a call no longer justifies;
        // an absent summary is the conservative (barrier kept) answer.
        optional(analysis!(
            "relational",
            relational::run,
            requires = &["range", "callee_writes", "index_signedness"]
        )),
        // Container-accessor shapes; just before its readers (`fault_lower` and
        // `accessor_coalesce`), since the stamp holds cloned subtrees.
        optional(analysis!(
            "accessor_shape",
            relational::stamp_accessor_shapes,
            requires = &["relational"]
        )),
        // `recv.f(i) ?? d` proven in bounds → the unchecked access. Destroys
        // nothing: it touches no allocation.
        optional(rewrite!(
            "fault_lower",
            relational::elide_conditional_faults,
            destroys = FactSet::NONE,
            requires = &["relational", "accessor_shape", "index_signedness"]
        )),
        // The `recv.f(i) ?? d` reads `fault_lower` could not prove become
        // `!guard ? element : d`, so no `T | null` box is built and unpicked.
        // Destroys nothing: it moves no storage and adds no allocation. Skipped
        // at the floor, where the call and its box are the conservative answer.
        optional(rewrite!(
            "accessor_coalesce",
            accessor_coalesce::run,
            destroys = FactSet::NONE,
            requires = &["fault_lower", "accessor_shape"]
        )),
        // `x as i32 as i64` under a proven fit is `x`. After both rewrites above,
        // whose recognisers read the pair. Destroys nothing: a node is replaced
        // by its own operand, no storage moves and no id is minted. Skipped at
        // the floor, where the pair is the conservative answer.
        optional(rewrite!(
            "narrowing_roundtrip",
            narrowing_roundtrip::run,
            destroys = FactSet::NONE,
            requires = &["relational", "fault_lower", "accessor_coalesce"]
        )),
        // `fault_lower` and `accessor_coalesce` remove calls: recompute what may
        // raise, then re-project it onto each call.
        optional(analysis!(
            "may_throw_post_fault",
            may_throw::compute,
            requires = &["fault_lower", "accessor_coalesce", "error_numbering"],
            flips = may_throw
        )),
        // The three rewrites re-mint the nodes they rebuild, so a tail call they
        // moved or copied is a fresh id the first site set never saw. Recomputed
        // on the rewritten bodies; the projection below then stamps every call
        // from this set, both ways.
        optional(analysis!(
            tail_call::AFTER_REWRITES,
            tail_call::compute_after_rewrites,
            requires = &[
                "fault_lower",
                "accessor_coalesce",
                "narrowing_roundtrip",
                "may_throw_post_fault"
            ],
            flips = tail_call
        )),
        // Reads the write summary too: a call to a function that writes nothing
        // keeps the caller's caches across it.
        optional(analysis!(
            "call_effects_post_fault",
            call_effects::run,
            requires = &[
                "may_throw_post_fault",
                "tail_call_post_fault",
                "callee_writes"
            ],
            flips = call_effects
        )),
    ]
}
