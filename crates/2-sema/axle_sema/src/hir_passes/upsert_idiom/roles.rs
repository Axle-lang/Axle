//! Resolving declared roles into the five slots the rewrite emits.
//!
//! Every container type in the program is offered its own method table: each
//! method that declared an [`UpsertRole`] claims one of the five parts, and a
//! type that filled all five **and proved the two that matter** gets an entry.
//! **No method name is read** — the roles are what the authors wrote, and a
//! container that declared nothing is simply absent, which is what leaves its
//! calls alone.
//!
//! A declaration says *which* method plays a part. It does not say the part is
//! safe to play: the rewrite carries a slot index across the read and the write,
//! so a `slot_read` or `slot_write` that rehashed would have it write through a
//! stale index. That is the one thing here that is not taken on the author's
//! word — [`slot_preserving`](crate::hir_analyses::slot_preserving) proves it,
//! and a container whose claim is not proven is absent exactly like one that
//! declared nothing.

use axle_hir::{FunctionId, HirProgram, HirTypeDef, MapUpsertOps, MethodId, TypeId, UpsertRole};
use std::collections::{HashMap, HashSet};

/// Which container types offered a complete set of roles, and in which slots.
pub(super) type UpsertOps = HashMap<TypeId, MapUpsertOps>;

/// Resolve every container in `program` that declared all five roles.
///
/// A type that declared some but not all is left out: the rewrite needs all
/// three emit targets, and recognising a pair it cannot replace would be work
/// with no result. Two methods claiming the same role is the same case — the
/// container did not say which, so nothing here decides for it.
pub(super) fn resolve(program: &HirProgram, preserving: &HashSet<FunctionId>) -> UpsertOps {
    program
        .types
        .iter()
        .filter_map(|(id, def)| Some((*id, ops_of(program, methods_of(def)?, preserving)?)))
        .collect()
}

/// A type definition's method table, for the definitions that have one.
fn methods_of(def: &HirTypeDef) -> Option<&[axle_hir::FunctionId]> {
    match def {
        HirTypeDef::Class { methods, .. } | HirTypeDef::Struct { methods, .. } => Some(methods),
        _ => None,
    }
}

/// The five slots this method table declares, or `None` if it does not declare
/// exactly one method per role — or if the two that run against a live slot are
/// not proven to leave it addressing what it addressed.
fn ops_of(
    program: &HirProgram,
    methods: &[FunctionId],
    preserving: &HashSet<FunctionId>,
) -> Option<MapUpsertOps> {
    let mut claimed: HashMap<UpsertRole, MethodId> = HashMap::new();
    for (slot, fid) in methods.iter().enumerate() {
        let Some(role) = program
            .functions
            .get(fid.0 as usize)
            .and_then(|f| f.upsert_role)
        else {
            continue;
        };
        // A second claimant makes the role ambiguous, and picking either would
        // be this pass deciding what the container declined to.
        if claimed.insert(role, MethodId::new(slot as u32)).is_some() {
            return None;
        }
    }
    let ops = MapUpsertOps {
        lookup: *claimed.get(&UpsertRole::Lookup)?,
        update: *claimed.get(&UpsertRole::Insert)?,
        locate: *claimed.get(&UpsertRole::Probe)?,
        value_at: *claimed.get(&UpsertRole::SlotRead)?,
        set_value_at: *claimed.get(&UpsertRole::SlotWrite)?,
    };

    // The probe hands the index out and the insert runs on the arm that has
    // none, so those two are free to rehash. The read and the write run with the
    // index live, and only they need the proof.
    let proven = |slot: MethodId| {
        methods
            .get(slot.0 as usize)
            .is_some_and(|fid| preserving.contains(fid))
    };
    if !proven(ops.value_at) || !proven(ops.set_value_at) {
        return None;
    }
    // And the three the rewrite synthesises calls to must have the shape it
    // calls them with — nothing has type-checked those calls, because they do
    // not exist until this pass writes them.
    if !super::shape::is_callable(program, methods, &ops) {
        return None;
    }
    Some(ops)
}
