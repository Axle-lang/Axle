//! The callee-side facts the owned-string analysis reads.
//!
//! Snapshotted once per program under a shared borrow, before the mutable
//! per-function loop that stamps the flag — the registries this reads are
//! program-wide and never change while a function is being annotated.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::strings::OwnedStringProducers;
use axle_sema_facts::place::escape::trivial_struct_types;

use crate::hir_analyses::memory::launch_result::{CalleeVerdicts, ResultProofs};

/// The callee facts the candidate and disqualifier walks share.
pub(crate) struct OwnedStringFacts {
    /// The owned-buffer producer sets — native shims handing back a
    /// malloc-backed `AxleString`, and user functions proven to transfer their
    /// result. Held as the shared pair rather than rebuilt here: the two are
    /// only meaningful together and a local rebuild drops the exclusion that
    /// keeps a receiver-field return out (see
    /// [`axle_sema_facts::ownership::strings`]).
    pub(super) producers: OwnedStringProducers,
    /// Shared call-target resolution + per-parameter `own` lookup.
    pub(super) ownership: OwnershipFacts,
    /// What a launch's proof reads for a value other than a `string` — read
    /// off the stamps `drop_insertion` left, when it has run.
    callees: CalleeVerdicts,
    /// Struct value types with no registered teardown. A value of one lives in
    /// its frame and releases nothing it holds, which is what lets a candidate
    /// stored into it stay freeable — the same fact the escape analysis reads.
    trivial_structs: HashSet<TypeId>,
}

impl OwnedStringFacts {
    /// Snapshot every callee fact this pass reads.
    pub(crate) fn build(program: &HirProgram) -> Self {
        Self {
            producers: OwnedStringProducers::build(program),
            ownership: OwnershipFacts::build(program),
            callees: CalleeVerdicts::from_stamps(program),
            trivial_structs: trivial_struct_types(program),
        }
    }

    /// The callee argument-ownership facts this snapshot was built on, for a
    /// pass that reads both and must not derive them twice.
    pub(crate) fn ownership(&self) -> &OwnershipFacts {
        &self.ownership
    }

    /// `true` when `ty` is a struct **value** whose type carries no teardown.
    pub(super) fn is_trivial_struct(&self, ty: &HirType) -> bool {
        matches!(ty, HirType::User(id) if self.trivial_structs.contains(id))
    }

    /// `true` when `init` is a struct literal whose value is trivially
    /// finalized — the one aggregate a candidate may be stored into and still
    /// be freed at scope exit.
    ///
    /// Only that shape releases nothing it holds. An enum payload owns its
    /// string unconditionally (`DropEnumPayload`), a dynamic array's
    /// `FreeArray` walks its elements, and a dtor-bearing struct frees what its
    /// fields own — confining any of those would free the candidate twice.
    pub(super) fn confines_aggregate(&self, init: &HirExpr) -> bool {
        matches!(&init.kind, HirExprKind::StructInit(_)) && self.is_trivial_struct(&init.ty)
    }

    /// What decides whether an awaited value is the awaiter's.
    pub(super) fn result_proofs(&self) -> ResultProofs<'_> {
        ResultProofs {
            ownership: &self.ownership,
            strings: &self.producers,
            callees: &self.callees,
        }
    }

    /// `true` when passing a candidate as argument `i` of `target` moves the
    /// buffer out, so that the caller must drop its owned-string flag.
    ///
    /// A trait slot always does: a stdlib build cannot see the classes a user
    /// will declare behind it, and one of them may keep the string.
    pub(crate) fn moves_string_into_callee(&self, target: &HirCallTarget, i: usize) -> bool {
        matches!(target, HirCallTarget::TraitMethod { .. })
            || self.ownership.retains_arg_or_frames_it(target, i)
    }
}
