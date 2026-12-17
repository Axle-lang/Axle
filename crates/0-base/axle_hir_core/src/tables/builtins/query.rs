//! The questions asked of the `BUILTINS` table — name, id, arity, return type,
//! effect — and the classifications the table cannot carry as a column.
//!
//! Beside the table rather than inside it: the rows answer *what a builtin is*,
//! these answer *what a consumer asks about one*, and the file holding the rows
//! grows with every builtin while this one does not.

use axle_common::abi::fn_name;
use axle_common::abi::stdlib_naming;
use axle_common::word_access;

use crate::ids::BuiltinId;
use crate::ty::HirType;

use super::table::{Arity, BuiltinEffect, CallerWrite, BUILTINS};

/// Best-effort lookup of the return type for a builtin call.
///
/// Read straight off the [`BUILTINS`] table's `ret` field.
pub fn return_type_for(id: BuiltinId) -> Option<HirType> {
    BUILTINS
        .get(id.0 as usize)
        .and_then(|spec| spec.ret.clone())
}

/// The argument-count contract for a builtin, or `None` if the id is
/// past the table.
pub fn arity_for(id: BuiltinId) -> Option<Arity> {
    BUILTINS.get(id.0 as usize).map(|spec| spec.arity)
}

/// The declared [`BuiltinEffect`] of a builtin, or `None` if the id is past
/// the table. The typed-effect accessor the two boolean queries share.
pub fn effect_for(id: BuiltinId) -> Option<BuiltinEffect> {
    BUILTINS.get(id.0 as usize).map(|spec| spec.effect)
}

/// The four rendering builtins — `print` / `println` and their stderr twins.
///
/// Every argument of one reaches the typed `axle_printf_*` family, so the
/// caller checks each argument's type has a rendering before the call is built.
/// The set is a classification of table rows the table cannot carry (a
/// `BuiltinSpec` field would have to be written on all of them to say `false`),
/// so it names the four by their own constants here, beside the rows.
const PRINT_FAMILY: [&str; 4] = [
    fn_name::PRINT,
    fn_name::PRINTLN,
    fn_name::EPRINT,
    fn_name::EPRINTLN,
];

/// `true` when `id` is one of the four rendering builtins.
pub fn is_print_family(id: BuiltinId) -> bool {
    name_for(id).is_some_and(|name| PRINT_FAMILY.contains(&name))
}

/// `true` when the builtin `id` may write caller-visible memory (an array
/// realloc through an alias, a caller-visible buffer store). Returns the
/// **pessimistic** `true` for an id past the table — an unknown builtin is
/// assumed to write, so a stale id never under-approximates its effect.
///
/// The SSOT replacing the `HirCallTarget::Builtin(_) => …` spelling test in
/// `call_effects::caches::preserves_caller_locals` and
/// `loop_bounds_hoist::scan::runs_user_code`.
pub fn builtin_writes_caller_memory(id: BuiltinId) -> bool {
    effect_for(id).is_none_or(|e| e.writes != CallerWrite::Nothing)
}

/// The argument position whose buffer the builtin `id` writes, or `None` when
/// it writes nothing it was handed. An id past the table also answers `None`:
/// the position is what a write-through-parameter check needs, and a stale id
/// names no argument to point at; [`builtin_writes_caller_memory`] keeps the
/// pessimistic answer for the analyses that only ask whether memory changes.
pub fn builtin_written_argument(id: BuiltinId) -> Option<usize> {
    match effect_for(id)?.writes {
        CallerWrite::Nothing => None,
        CallerWrite::ThroughArgument(position) => Some(position),
    }
}

/// `true` when the builtin `id` retains / takes ownership of one of its
/// arguments beyond the call. Returns the **pessimistic** `true` for an id
/// past the table — an unknown builtin is assumed to retain, so a borrowed
/// argument is never freed out from under a retaining callee.
///
/// The SSOT replacing the `HirCallTarget::Builtin(_) => false` spelling test
/// in `ffi_string_ownership::facts::moves_string_into_callee`.
pub fn builtin_retains_arg(id: BuiltinId) -> bool {
    effect_for(id).is_none_or(BuiltinEffect::keeps_an_argument)
}

/// The word intrinsic builtin `id` performs, or `None` when it is not one.
pub fn word_intrinsic(id: BuiltinId) -> Option<&'static word_access::WordIntrinsic> {
    word_access::by_builtin(BUILTINS.get(id.0 as usize)?.name)
}

/// The builtin performing `access`.
pub fn word_builtin(access: word_access::WordAccess) -> Option<BuiltinId> {
    id_for(word_access::of(access)?.builtin)
}

/// The id of the builtin whose full (`__`-prefixed) name is `name`.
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
        .position(|spec| spec.name.strip_prefix(stdlib_naming::INTERNAL_PREFIX) == Some(method))
        .map(|i| BuiltinId::new(i as u32))
}

/// Map a bare, receiver-less identifier to its dispatch id — but only for
/// the small subset of builtins flagged `BuiltinSpec::bare_prelude`
/// (`print`, `println`, `eprint`, `eprintln`). Unlike [`id_for_method`],
/// this is the gate a *free-standing* call goes through
/// (`LowerCtx::resolve_callable`'s `bare_callable_builtin`): a builtin whose
/// stripped name collides with a common user identifier (`abs`, `compare`,
/// `sortKey`, …) must stay unreachable this way, which is exactly what the
/// `bare_prelude` flag — read here rather than re-derived from the name —
/// guarantees.
pub fn bare_prelude_id_for(name: &str) -> Option<BuiltinId> {
    BUILTINS
        .iter()
        .position(|spec| {
            spec.bare_prelude
                && spec.name.strip_prefix(stdlib_naming::INTERNAL_PREFIX) == Some(name)
        })
        .map(|i| BuiltinId::new(i as u32))
}

/// The full (`__`-prefixed) name of builtin `id`, or `None` past the table.
pub fn name_for(id: BuiltinId) -> Option<&'static str> {
    BUILTINS.get(id.0 as usize).map(|spec| spec.name)
}
