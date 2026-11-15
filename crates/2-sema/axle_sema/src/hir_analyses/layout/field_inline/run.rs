//! The pass body: candidate fields, the scan that qualifies them, and the
//! cycle filter, written to `HirProgram::inline_fields`.

use axle_hir::{HirProgram, TypeId};

/// One field of one class, named the way both the analysis and codegen name it.
pub(super) type FieldRef = (TypeId, u32);

/// Fill [`HirProgram::inline_fields`] with every field whose child can live
/// inside its parent. Idempotent over an unchanged program.
pub(crate) fn run(program: &mut HirProgram) {
    program.inline_fields.clear();
    // A stdlib build bakes its layouts into `stdlib.bc`; a user unit must
    // reproduce them exactly, and the cheapest guarantee is that neither side
    // inlines anything into a stdlib class.
    if program.is_stdlib_build {
        return;
    }
    let candidates = super::gate::candidates(program);
    if candidates.is_empty() {
        return;
    }
    let observed = super::scan::observe(program, &candidates);
    // Both halves are required, and neither implies the other: a field nothing
    // ever writes has no fresh child to inline, and a field written freshly
    // once may still be handed out somewhere else.
    let mut chosen: Vec<FieldRef> = candidates
        .keys()
        .copied()
        .filter(|f| observed.initialised.contains(f) && !observed.disqualified.contains(f))
        .collect();
    // Sorted before the cycle filter so the edge it drops is a function of the
    // program, not of the map's iteration order — two runs over one program
    // must inline the same set.
    chosen.sort_unstable();
    super::gate::drop_cycles(&mut chosen, &candidates);

    for (parent, index) in chosen {
        program
            .inline_fields
            .entry(parent)
            .or_default()
            .insert(index);
    }
    super::fold::clear_folded_finalizers(program);
}

/// Whether `program` decided to inline `index` of `parent`.
pub fn is_inlined(program: &HirProgram, parent: TypeId, index: u32) -> bool {
    program
        .inline_fields
        .get(&parent)
        .is_some_and(|set| set.contains(&index))
}
