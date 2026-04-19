//! Canonical builtin-function registry for the HIR layer (audit D-03).
//!
//! Single source of truth for the ordered list of user-visible builtin
//! names. Both `axle_sema` (which assigns `BuiltinId`s) and
//! `axle_codegen` (which dispatches on them) reference this module —
//! previously each crate maintained its own list, which could drift.
//!
//! The index in `BUILTIN_NAMES` is the numeric value of `BuiltinId`.
//! Appending a new name is the only permitted change; reordering or
//! removing breaks existing serialised HIR.

use axle_common::abi::fn_name;

use crate::BuiltinId;

/// Ordered list of builtin names. `BuiltinId(i)` corresponds to
/// `BUILTIN_NAMES[i]`. Consumers must call [`id_for`] / [`name_for`]
/// rather than indexing directly so we can enforce bounds centrally.
pub const BUILTIN_NAMES: &[&str] = &[
    fn_name::PRINT,   // 0
    fn_name::PRINTLN, // 1
    fn_name::EXIT,    // 2
    fn_name::SLEEP,   // 3
    fn_name::NOW,     // 4
];

/// Return the `BuiltinId` for a given source-level name, or `None`.
pub fn id_for(name: &str) -> Option<BuiltinId> {
    BUILTIN_NAMES
        .iter()
        .position(|n| *n == name)
        .map(|i| BuiltinId::new(i as u32))
}

/// Return the canonical source-level name for a `BuiltinId`, or
/// `None` if the id is out of range.
pub fn name_for(id: BuiltinId) -> Option<&'static str> {
    BUILTIN_NAMES.get(id.0 as usize).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_for_all_builtins() {
        for (i, &name) in BUILTIN_NAMES.iter().enumerate() {
            let id = BuiltinId::new(i as u32);
            assert_eq!(id_for(name), Some(id));
            assert_eq!(name_for(id), Some(name));
        }
    }

    #[test]
    fn unknown_name_is_none() {
        assert_eq!(id_for("ghost"), None);
        assert_eq!(id_for(""), None);
    }

    #[test]
    fn out_of_range_id_is_none() {
        assert_eq!(name_for(BuiltinId::new(99)), None);
    }
}
