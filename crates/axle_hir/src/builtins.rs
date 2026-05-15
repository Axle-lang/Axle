//! Single source of truth for builtin names.
//! Index in `BUILTIN_NAMES` == numeric value of `BuiltinId`.
//! Append-only: reordering or removing breaks serialised HIR.

use crate::BuiltinId;
use axle_common::abi::fn_name;

pub const BUILTIN_NAMES: &[&str] = &[
    fn_name::PRINT,
    fn_name::PRINTLN,
    fn_name::EXIT,
    fn_name::SLEEP,
    fn_name::NOW,
    // Synthesised by sema's `transforms::peephole::run` when it
    // collapses `let v = x % c; if v < 0 { v = -v; }` into
    // `let v = abs(x % c)`. Index 5 — append-only.
    fn_name::ABS,
];

pub fn id_for(name: &str) -> Option<BuiltinId> {
    BUILTIN_NAMES
        .iter()
        .position(|n| *n == name)
        .map(|i| BuiltinId::new(i as u32))
}

/// Map a bare class-method name to its `__`-prefixed dispatch id
/// (e.g. `"println"` → `BuiltinId::PRINTLN`). No allocation.
pub fn id_for_method(method: &str) -> Option<BuiltinId> {
    BUILTIN_NAMES
        .iter()
        .position(|n| n.strip_prefix(crate::naming::INTERNAL_PREFIX) == Some(method))
        .map(|i| BuiltinId::new(i as u32))
}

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
    fn unknown_inputs_return_none() {
        assert_eq!(id_for("ghost"), None);
        assert_eq!(id_for(""), None);
        assert_eq!(name_for(BuiltinId::new(99)), None);
    }
}
