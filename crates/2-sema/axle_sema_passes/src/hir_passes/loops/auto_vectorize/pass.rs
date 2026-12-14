//! The pass over the program: one [`Vectorizer`] per function, planned for the
//! level that function runs at.

use axle_common::SimdCapabilities;

use axle_hir::program::{HirProgram, TargetTier};
use axle_hir::visitor::HirVisitMut;

use axle_sema_facts::place::counts::BufferCounts;
use axle_sema_kernel::pass::Changed;

use super::Vectorizer;
use crate::hir_passes;
use crate::hir_passes::idioms::array_idioms::alias::AliasMap;

/// Rewrite every vectorisable counted loop in the program, planning each
/// body for the level it runs at: an `x86-64-v3` copy (`simd_multiversion`
/// made it before this pass) for [`SimdCapabilities::upgraded`], an
/// `x86-64-v4` one for [`SimdCapabilities::upgraded_v4`], every other body for
/// `caps`. One plan for all would run a copy's lanes as halves in the
/// original, and a widening conversion pays for that in shuffles.
///
/// [`Changed::Yes`] only when at least one loop was replaced: a program with no
/// vectorisable loop is left exactly as it was.
pub(in crate::hir_passes) fn run(program: &mut HirProgram, caps: SimdCapabilities) -> Changed {
    let mut ids = program.take_node_id_allocator();
    let mut changed = Changed::No;

    // Read before the loop: it borrows the functions mutably.
    let tiers: Vec<TargetTier> = program
        .functions
        .iter()
        .map(|f| program.target_tier(f.id))
        .collect();
    // Per-function so the main loop can register a fresh induction local in
    // `f.locals` (the `for-of` induction is no writable slot, so it cannot
    // serve as a C-style counter). `f.locals` and `f.body` are disjoint, so
    // both borrow.
    for (f, tier) in program.functions.iter_mut().zip(tiers) {
        // A body without a loop has nothing to rewrite: it pays one walk, not
        // the buffer-count and alias tables a candidate needs.
        if !f.body.holds_loop() {
            continue;
        }

        let next_local = hir_passes::mint_seed(f);
        let fp_mode = f.fp_mode;
        let level = match tier {
            TargetTier::Build => caps,
            TargetTier::X86V3 => caps.upgraded(),
            TargetTier::X86V4 => caps.upgraded_v4(),
        };

        // Read off the *pre-rewrite* body: the counts a binding may be trusted
        // with are a question about the source function, and the rewrite adds
        // only locals of its own.
        let counts = BufferCounts::of_function(f);
        let aliases = AliasMap::build(&f.body);

        let mut v = Vectorizer {
            ids: &mut ids,
            locals: &mut f.locals,
            function: f.id,
            counts,
            aliases: &aliases,
            next_local,
            caps: level,
            fp_mode,
            rewrote: Changed::No,
        };
        v.visit_block(&mut f.body);
        let next_local = v.next_local;
        changed = changed.or(v.rewrote);
        f.raise_next_local_id(next_local);
    }
    program.restore_node_id_allocator(ids);
    changed
}
