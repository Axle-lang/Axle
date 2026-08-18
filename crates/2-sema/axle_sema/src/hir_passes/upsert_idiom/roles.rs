//! Resolving declared roles into the five slots the rewrite emits.
//!
//! Every container type in the program is offered its own method table: each
//! method that declared an [`UpsertRole`] claims one of the five parts, and a
//! type that filled all five gets an entry. **No method name is read** — the
//! roles are what the authors wrote, and a container that declared nothing is
//! simply absent, which is what leaves its calls alone.

use axle_hir::{HirProgram, HirTypeDef, MapUpsertOps, MethodId, TypeId, UpsertRole};
use std::collections::HashMap;

/// Which container types offered a complete set of roles, and in which slots.
pub(super) type UpsertOps = HashMap<TypeId, MapUpsertOps>;

/// Resolve every container in `program` that declared all five roles.
///
/// A type that declared some but not all is left out: the rewrite needs all
/// three emit targets, and recognising a pair it cannot replace would be work
/// with no result. Two methods claiming the same role is the same case — the
/// container did not say which, so nothing here decides for it.
pub(super) fn resolve(program: &HirProgram) -> UpsertOps {
    program
        .types
        .iter()
        .filter_map(|(id, def)| Some((*id, ops_of(program, methods_of(def)?)?)))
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
/// exactly one method per role.
fn ops_of(program: &HirProgram, methods: &[axle_hir::FunctionId]) -> Option<MapUpsertOps> {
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
    Some(MapUpsertOps {
        lookup: *claimed.get(&UpsertRole::Lookup)?,
        update: *claimed.get(&UpsertRole::Insert)?,
        locate: *claimed.get(&UpsertRole::Probe)?,
        value_at: *claimed.get(&UpsertRole::SlotRead)?,
        set_value_at: *claimed.get(&UpsertRole::SlotWrite)?,
    })
}
