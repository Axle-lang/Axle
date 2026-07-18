//! Single source of truth for builtins — one declarative [`BuiltinSpec`]
//! per builtin.
//!
//! Index in [`BUILTINS`] == numeric value of [`BuiltinId`]. Append-only:
//! reordering or removing an entry breaks serialised HIR (the id is
//! serialised, not the name). Every lookup — name, id, return type,
//! arity — derives from this one table, so the name array and the
//! `return_type_for` if-else chain no longer drift.

use crate::BuiltinId;
use axle_common::abi::fn_name;

/// Argument-count contract for a builtin. Mirrored onto the codegen
/// kernel's own `Arity` at the L3 registration point (the kernel keeps a
/// separate copy so it depends on no domain crate).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arity {
    /// Exactly `n` arguments.
    Exact(u8),
    /// At least `n` arguments.
    AtLeast(u8),
    /// Any number of arguments, including zero.
    Variadic,
}

/// One builtin's declarative surface: its reserved dispatch name, its
/// argument-count contract, and the return type sema stamps at the call
/// site (`None` when the return shape is `Unit` or is inferred from the
/// operand rather than fixed by the builtin).
pub struct BuiltinSpec {
    /// The `__`-prefixed reserved dispatch name (e.g. `__println`).
    pub name: &'static str,
    /// How many arguments the codegen lowering accepts.
    pub arity: Arity,
    /// The return type sema stamps, if the builtin fixes one.
    pub ret: Option<crate::HirType>,
}

/// The builtin table — one entry per builtin, index == [`BuiltinId`].
///
/// `arity` is the argument count each codegen lowering enforces;
/// `ret` is the return type sema's `resolve_return_type` would otherwise
/// degrade to `Unit` at the call site (SIMD lanes, bit-count widths,
/// hash, three-way compare, and string-byte primitives all need an
/// explicit listing). `__print` / `__println` are `Unit`-returning and
/// `abs`'s result type follows its operand, so both carry `ret = None`.
pub const BUILTINS: &[BuiltinSpec] = &[
    BuiltinSpec {
        name: fn_name::PRINT,
        arity: Arity::Variadic,
        ret: None,
    },
    BuiltinSpec {
        name: fn_name::PRINTLN,
        arity: Arity::Variadic,
        ret: None,
    },
    BuiltinSpec {
        name: fn_name::ABS,
        arity: Arity::Exact(1),
        ret: None,
    },
    BuiltinSpec {
        name: fn_name::HASH_KEY,
        arity: Arity::Exact(1),
        ret: Some(crate::HirType::I64),
    },
    BuiltinSpec {
        name: fn_name::CTTZ_I32,
        arity: Arity::Exact(1),
        ret: Some(crate::HirType::I32),
    },
    BuiltinSpec {
        name: fn_name::CTTZ_I64,
        arity: Arity::Exact(1),
        ret: Some(crate::HirType::I64),
    },
    BuiltinSpec {
        name: fn_name::CTLZ_I32,
        arity: Arity::Exact(1),
        ret: Some(crate::HirType::I32),
    },
    BuiltinSpec {
        name: fn_name::CTLZ_I64,
        arity: Arity::Exact(1),
        ret: Some(crate::HirType::I64),
    },
    BuiltinSpec {
        name: fn_name::POPCNT_I32,
        arity: Arity::Exact(1),
        ret: Some(crate::HirType::I32),
    },
    BuiltinSpec {
        name: fn_name::POPCNT_I64,
        arity: Arity::Exact(1),
        ret: Some(crate::HirType::I64),
    },
    BuiltinSpec {
        name: fn_name::STRING_BYTE_AT,
        arity: Arity::Exact(2),
        ret: Some(crate::HirType::I32),
    },
    BuiltinSpec {
        name: fn_name::STRING_BYTE_LEN,
        arity: Arity::Exact(1),
        ret: Some(crate::HirType::I64),
    },
    BuiltinSpec {
        name: fn_name::BITREVERSE_I64,
        arity: Arity::Exact(1),
        ret: Some(crate::HirType::I64),
    },
    BuiltinSpec {
        name: fn_name::BSWAP_I64,
        arity: Arity::Exact(1),
        ret: Some(crate::HirType::I64),
    },
    BuiltinSpec {
        name: fn_name::ROTL_I64,
        arity: Arity::Exact(2),
        ret: Some(crate::HirType::I64),
    },
    BuiltinSpec {
        name: fn_name::ROTR_I64,
        arity: Arity::Exact(2),
        ret: Some(crate::HirType::I64),
    },
    BuiltinSpec {
        name: fn_name::COMPARE,
        arity: Arity::Exact(2),
        ret: Some(crate::HirType::I32),
    },
    BuiltinSpec {
        name: fn_name::SORT_KEY,
        arity: Arity::Exact(1),
        ret: Some(crate::HirType::I64),
    },
];

/// Best-effort lookup of the return type for a builtin call.
///
/// Read straight off the [`BUILTINS`] table's `ret` field.
pub fn return_type_for(id: BuiltinId) -> Option<crate::HirType> {
    BUILTINS
        .get(id.0 as usize)
        .and_then(|spec| spec.ret.clone())
}

/// The argument-count contract for a builtin, or `None` if the id is
/// past the table.
pub fn arity_for(id: BuiltinId) -> Option<Arity> {
    BUILTINS.get(id.0 as usize).map(|spec| spec.arity)
}

pub fn id_for(name: &str) -> Option<BuiltinId> {
    BUILTINS
        .iter()
        .position(|spec| spec.name == name)
        .map(|i| BuiltinId::new(i as u32))
}

/// Map a bare class-method name to its `__`-prefixed dispatch id
/// (e.g. `"println"` → `BuiltinId::PRINTLN`). No allocation.
pub fn id_for_method(method: &str) -> Option<BuiltinId> {
    BUILTINS
        .iter()
        .position(|spec| spec.name.strip_prefix(crate::naming::INTERNAL_PREFIX) == Some(method))
        .map(|i| BuiltinId::new(i as u32))
}

pub fn name_for(id: BuiltinId) -> Option<&'static str> {
    BUILTINS.get(id.0 as usize).map(|spec| spec.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_for_all_builtins() {
        for (i, spec) in BUILTINS.iter().enumerate() {
            let id = BuiltinId::new(i as u32);
            assert_eq!(id_for(spec.name), Some(id));
            assert_eq!(name_for(id), Some(spec.name));
            assert_eq!(arity_for(id), Some(spec.arity));
        }
    }

    #[test]
    fn unknown_inputs_return_none() {
        assert_eq!(id_for("ghost"), None);
        assert_eq!(id_for(""), None);
        assert_eq!(name_for(BuiltinId::new(99)), None);
        assert_eq!(arity_for(BuiltinId::new(99)), None);
        assert_eq!(return_type_for(BuiltinId::new(99)), None);
    }

    #[test]
    fn return_types_match_the_declared_specs() {
        // print / println / abs fix no return type; the rest do.
        assert_eq!(return_type_for(id_for(fn_name::PRINT).unwrap()), None);
        assert_eq!(return_type_for(id_for(fn_name::ABS).unwrap()), None);
        assert_eq!(
            return_type_for(id_for(fn_name::HASH_KEY).unwrap()),
            Some(crate::HirType::I64)
        );
        assert_eq!(
            return_type_for(id_for(fn_name::COMPARE).unwrap()),
            Some(crate::HirType::I32)
        );
    }
}
