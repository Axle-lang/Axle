//! Which classes carry a destructor — the one derivation, so the passes
//! that gate on it cannot disagree.
//!
//! Four independent copies of this three-line fold had accumulated
//! (`escape::owned_util`, `drop_insertion::fields::field_plan`, `ctor_inline`, and
//! the release lowering that would have been the fourth). They agreed, but
//! nothing made them agree: the set decides whether a class may be
//! arena-promoted, whether a displaced slot runs a destructor before its
//! free, and whether a released value needs one — three answers that must
//! come from one question.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::HirFunctionKind;

use crate::program::HirProgram;

impl HirProgram {
    /// Class `TypeId`s declaring a destructor, user-written **or**
    /// synthesised — both are [`HirFunctionKind::Destructor`] functions, and
    /// no consumer distinguishes them: a synthesised dtor releases owned
    /// fields exactly as a written one does.
    ///
    /// A class in this set is a **non-leaf owned graph**: it must never be
    /// arena-promoted (the arena reset skips per-object destructors), never
    /// counts as a stack-promotable leaf child, and its value cannot be
    /// released by a bare `free` — the destructor has to run first.
    ///
    /// Derived on demand rather than stamped: the set changes when
    /// `synth_destructors` adds a destructor, and a field would then need
    /// invalidating at exactly the point this fold is cheap.
    pub fn destructor_classes(&self) -> HashSet<TypeId> {
        self.functions
            .iter()
            .filter_map(|f| match f.kind {
                HirFunctionKind::Destructor { class, .. } => Some(class),
                // Enumerated, so a new function kind that could carry a
                // destructor's obligations has to decide here rather than
                // fall silently out of the set.
                HirFunctionKind::Free
                | HirFunctionKind::Method { .. }
                | HirFunctionKind::StaticMethod { .. }
                | HirFunctionKind::Constructor { .. } => None,
            })
            .collect()
    }
}
