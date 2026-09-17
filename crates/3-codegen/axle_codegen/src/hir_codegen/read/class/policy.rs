//! The two per-class layout policies codegen transcribes: whether an instance
//! carries its RTTI header, and whether a fresh one is zeroed before its
//! constructor runs.
//!
//! Both are stamped verdicts with a conservative default, and both defaults
//! keep the work: an unanalysed class keeps its tag and gets its `memset`.

use axle_hir::{RttiLayout, TypeId};

use crate::hir_codegen::ProgramCodegen;

/// Whether instances of `id` carry the `__type_id` RTTI header slot.
///
/// Read off [`RttiLayout`], stamped by sema's `hir_analyses::rtti_layout`.
/// [`RttiLayout::Tagless`] is a *proof* — no base, no subclass, no trait, never
/// the receiver of an `is` check or a trait dispatch, and not a frozen-layout
/// stdlib class — and only that proof drops the slot. Everything else keeps the
/// header, including a type carrying no class facts at all: dropping the header
/// from something observed through its tag makes every read take whatever the
/// first field happens to be as a type id.
///
/// This is the single reader behind both the layout that reserves the slot
/// (`decl_types`) and the addressing that finds it (`rtti_tag`), so the two can
/// only ever agree.
pub(in crate::hir_codegen) fn keeps_rtti_header(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    match cg.type_def(id).and_then(|d| d.class_facts()) {
        Some(facts) => matches!(facts.rtti, RttiLayout::Tagged),
        None => true,
    }
}

/// Whether a fresh instance of `id` needs its pre-constructor `memset(self, 0)`.
///
/// Read off `HirProgram::requires_zero_init`, stamped by sema's
/// `hir_analyses::zero_init`. An **absent key reads as `true`** — the same
/// conservative answer the analysis stamps for a type with no constructor, or
/// one whose constructor does not provably write every field. Skipping the
/// zeroing for such a type leaves a field to be read — or torn down — as a
/// garbage pointer.
///
/// The map is keyed over every aggregate the allocator can be handed, which is
/// wider than the set of definitions carrying [`axle_hir::ClassFacts`]: an
/// exception and a struct are both allocated through the same pipeline and
/// neither carries them. Reading the facts here would answer `Required` for
/// those, re-adding a `memset` the analysis proved dead.
pub(in crate::hir_codegen) fn needs_zero_init(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    cg.hir.requires_zero_init.get(&id).copied().unwrap_or(true)
}
