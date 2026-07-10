//! Single source of truth for builtin names.
//! Index in `BUILTIN_NAMES` == numeric value of `BuiltinId`.
//! Append-only: reordering or removing breaks serialised HIR.

use crate::BuiltinId;
use axle_common::abi::fn_name;

pub const BUILTIN_NAMES: &[&str] = &[
    fn_name::PRINT,
    fn_name::PRINTLN,
    fn_name::ABS,
    fn_name::HASH_KEY,
    fn_name::CTTZ_I32,
    fn_name::CTTZ_I64,
    fn_name::CTLZ_I32,
    fn_name::CTLZ_I64,
    fn_name::POPCNT_I32,
    fn_name::POPCNT_I64,
    fn_name::STRING_BYTE_AT,
    fn_name::STRING_BYTE_LEN,
    fn_name::BITREVERSE_I64,
    fn_name::BSWAP_I64,
    fn_name::ROTL_I64,
    fn_name::ROTR_I64,
    fn_name::COMPARE,
];

/// Best-effort lookup of the return type for a builtin call.
///
/// `__print` / `__println` are `Unit`-returning; everything else
/// here is a typed intrinsic whose return shape sema's
/// `resolve_return_type` would otherwise degrade to `Unit` at the
/// call site, breaking downstream type checks. SIMD lanes,
/// bit-count widths, hash, and string-byte primitives all need
/// explicit listings below.
pub fn return_type_for(id: BuiltinId) -> Option<crate::HirType> {
    use crate::HirType;
    let name = name_for(id)?;
    if name == fn_name::HASH_KEY {
        Some(HirType::I64)
    } else if name == fn_name::CTTZ_I32
        || name == fn_name::CTLZ_I32
        || name == fn_name::POPCNT_I32
        || name == fn_name::STRING_BYTE_AT
        || name == fn_name::COMPARE
    {
        Some(HirType::I32)
    } else if name == fn_name::CTTZ_I64
        || name == fn_name::CTLZ_I64
        || name == fn_name::POPCNT_I64
        || name == fn_name::STRING_BYTE_LEN
        || name == fn_name::BITREVERSE_I64
        || name == fn_name::BSWAP_I64
        || name == fn_name::ROTL_I64
        || name == fn_name::ROTR_I64
    {
        Some(HirType::I64)
    } else {
        None
    }
}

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
