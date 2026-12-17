//! The pass over the program: one [`Vectorizer`] per function.

use axle_common::SimdCapabilities;

use axle_hir::program::HirProgram;
use axle_hir::visitor::HirVisitMut;

use axle_sema_facts::place::counts::BufferCounts;
use axle_sema_kernel::pass::Changed;

use super::Vectorizer;
use crate::hir_passes;
use crate::hir_passes::idioms::array_idioms::alias::AliasMap;

/// Rewrite every vectorisable counted loop in the program, planned for `caps`.
///
/// [`Changed::Yes`] only when at least one loop was replaced: a program with no
/// vectorisable loop is left exactly as it was.
pub(in crate::hir_passes) fn run(program: &mut HirProgram, caps: SimdCapabilities) -> Changed {
    let mut ids = program.take_node_id_allocator();
    let mut changed = Changed::No;

    // Per-function so the main loop can register a fresh induction local in
    // `f.locals` (the `for-of` induction is no writable slot, so it cannot
    // serve as a C-style counter). `f.locals` and `f.body` are disjoint, so
    // both borrow.
    for f in program.functions.iter_mut() {
        // A body without a loop has nothing to rewrite: it pays one walk, not
        // the buffer-count and alias tables a candidate needs.
        if !f.body.holds_loop() {
            continue;
        }

        let next_local = hir_passes::mint_seed(f);
        let fp_mode = f.fp_mode;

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
            caps,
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
