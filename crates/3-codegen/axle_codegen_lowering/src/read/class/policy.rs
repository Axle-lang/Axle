//! The two per-class layout policies codegen transcribes: whether an instance
//! carries its RTTI header, and whether a fresh one is zeroed before its
//! constructor. Both default to keeping the work, so an unanalysed class keeps
//! its tag and its `memset`.

use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::RttiLayout;

use crate::ProgramCodegen;

/// Whether instances of `id` carry the `__type_id` RTTI header slot.
///
/// Only [`RttiLayout::Tagless`] (stamped by `hir_analyses::rtti_layout`) drops
/// it: no base, no subclass, no trait, never the receiver of `is` or a trait
/// dispatch, not a frozen-layout stdlib class. Anything else keeps the header, a
/// type with no class facts included, since dropping it from something observed
/// through its tag makes every read take the first field as a type id.
///
/// The single reader behind the layout that reserves the slot (`decl_types`) and
/// the addressing that finds it (`rtti_tag`).
pub(crate) fn keeps_rtti_header(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    match cg.type_def(id).and_then(|d| d.class_facts()) {
        Some(facts) => matches!(facts.rtti, RttiLayout::Tagged),
        None => true,
    }
}

/// Whether a fresh instance of `id` needs its pre-constructor `memset(self, 0)`.
///
/// Read off `HirProgram::requires_zero_init` (`hir_analyses::zero_init`). An
/// absent key reads `true`, the analysis's own answer for a type with no
/// constructor or one that does not provably write every field; skipping the
/// zeroing there leaves a field read, or torn down, as a garbage pointer.
///
/// Keyed over every allocatable aggregate, wider than the definitions carrying
/// [`axle_hir::program::ClassFacts`] (an exception and a struct carry none), so reading
/// the facts would re-add a `memset` the analysis proved dead.
pub(crate) fn needs_zero_init(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    cg.hir.requires_zero_init.get(&id).copied().unwrap_or(true)
}
