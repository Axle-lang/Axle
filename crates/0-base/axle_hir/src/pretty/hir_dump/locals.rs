//! The `locals:` block of a function: each binding with its type, and the
//! storage and ownership stamps sema put on it.
//!
//! A stamp left at its default is not printed, so a line with no bracket says the
//! binding carries none. How a binding owns its value is part of its type, which
//! is printed with it.

use std::fmt::Write;

use axle_hir_core::verdict::{LaunchJoins, LocalRole, PointerNullability, SlotClass};

use crate::program::{HirLocal, HirProgram};

use super::pretty_stored_type;

/// Print the block, or nothing for a function with no local.
pub(super) fn write_locals(out: &mut String, program: &HirProgram, locals: &[HirLocal]) {
    if locals.is_empty() {
        return;
    }
    out.push_str("      locals:\n");
    for local in locals {
        let _ = write!(
            out,
            "        local#{} {} : {}",
            local.id,
            local.name,
            pretty_stored_type(&program.types, &local.ty),
        );
        let stamps = stamps_of(local);
        if !stamps.is_empty() {
            let _ = write!(out, " [{}]", stamps.join(", "));
        }
        out.push('\n');
    }
}

/// The stamps `local` carries away from their defaults.
///
/// The destructuring names every field, so a stamp added to [`HirLocal`] breaks
/// this until the dump says whether to show it.
fn stamps_of(local: &HirLocal) -> Vec<String> {
    let HirLocal {
        id: _,
        name: _,
        ty: _,
        span: _,
        slot_class,
        owns_ffi_string,
        frame_reclaims_owned_graph,
        static_buf_count,
        load_nonnull,
        nullability,
        refcount_pair_is_net_zero,
        binder_owns_payload,
        payload_moved_out,
        role,
        launch_joins,
    } = local;
    let mut stamps = Vec::new();
    match slot_class {
        SlotClass::Direct => stamps.push("direct".to_owned()),
        SlotClass::Alloca => {}
    }
    let flags = [
        (*owns_ffi_string, "owns_ffi_string"),
        (*frame_reclaims_owned_graph, "frame_reclaims_owned_graph"),
        (*load_nonnull, "load_nonnull"),
        (*refcount_pair_is_net_zero, "refcount_pair_is_net_zero"),
        (*binder_owns_payload, "binder_owns_payload"),
        (*payload_moved_out, "payload_moved_out"),
    ];
    stamps.extend(
        flags
            .into_iter()
            .filter(|(set, _)| *set)
            .map(|(_, name)| name.to_owned()),
    );
    if let Some(count) = static_buf_count {
        stamps.push(format!("static_buf_count={count}"));
    }
    match nullability {
        PointerNullability::NonNull => stamps.push("nonnull".to_owned()),
        PointerNullability::MaybeNull => {}
    }
    match role {
        LocalRole::Binding => {}
        LocalRole::FieldReleaseCopy
        | LocalRole::DepartureFlag
        | LocalRole::DropFlag
        | LocalRole::ArrayWalkIndex
        | LocalRole::WalkedArray
        | LocalRole::TransferredParam
        | LocalRole::LaunchedOwner => stamps.push(format!("role={role:?}")),
    }
    match launch_joins {
        LaunchJoins::Unproven => {}
        LaunchJoins::AwaitedAtEveryNormalExit | LaunchJoins::MayOutliveTheFrame => {
            stamps.push(format!("joins={launch_joins:?}"));
        }
    }
    stamps
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::LocalId;
    use axle_hir_core::ty::HirType;

    use super::*;

    fn block_of(locals: &[HirLocal]) -> String {
        let mut out = String::new();
        write_locals(&mut out, &HirProgram::new(), locals);
        out
    }

    fn local(id: u32, name: &str) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            name: name.to_owned(),
            ty: HirType::I32,
            ..Default::default()
        }
    }

    #[test]
    fn test_write_locals_none_writes_nothing() {
        assert_eq!(block_of(&[]), "");
    }

    /// A binding with every stamp at its default is one bare line.
    #[test]
    fn test_write_locals_default_stamps_are_omitted() {
        assert_eq!(
            block_of(&[local(3, "x")]),
            "      locals:\n        local#3 x : i32\n"
        );
    }

    #[test]
    fn test_write_locals_lists_each_stamp_away_from_its_default() {
        let stamped = HirLocal {
            slot_class: SlotClass::Direct,
            owns_ffi_string: true,
            frame_reclaims_owned_graph: true,
            static_buf_count: Some(8),
            load_nonnull: true,
            nullability: PointerNullability::NonNull,
            refcount_pair_is_net_zero: true,
            binder_owns_payload: true,
            payload_moved_out: true,
            role: LocalRole::DropFlag,
            launch_joins: LaunchJoins::AwaitedAtEveryNormalExit,
            ..local(0, "v")
        };
        assert_eq!(
            block_of(&[stamped]),
            "      locals:\n        local#0 v : i32 [direct, owns_ffi_string, \
             frame_reclaims_owned_graph, load_nonnull, refcount_pair_is_net_zero, \
             binder_owns_payload, payload_moved_out, static_buf_count=8, nonnull, \
             role=DropFlag, joins=AwaitedAtEveryNormalExit]\n"
        );
    }
}
