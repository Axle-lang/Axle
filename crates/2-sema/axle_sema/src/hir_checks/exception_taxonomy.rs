//! The class-identity questions the exception walk consults.
//!
//! `exception_check`'s walk decides *where* a throw is covered; these decide
//! *what* is being thrown and *what covers it*. Both halves key on `TypeId`
//! rather than on a simple class name, which is what keeps sema's verdict
//! aligned with codegen's id-based `catch` dispatch — two exception classes
//! sharing a simple name across crates must not cover one another.

use axle_hir::{HirProgram, HirType, HirTypeDef, TypeId};
use std::collections::HashSet;

/// Walk the `thrown` exception's class `base` chain **once**, collecting
/// both the ancestor [`TypeId`]s (every level) and their class names
/// (named levels only), most-derived first. The id-chain drives catch /
/// `throws` coverage (aligned with codegen's id-based dispatch, so a
/// simple class name two crates share cannot spuriously cover a throw);
/// the name-chain feeds the checked-family classification and the
/// diagnostic display name. A single walk serves both, so a deep
/// hierarchy (`FileNotFoundException → IOException → Exception`) is traversed once.
///
/// A free function (it reads only `program`) so both the visitor and the
/// per-function `!` scan share it. Rides `HirProgram::base_chain`, which
/// carries the depth bound every inheritance query shares — so a malformed
/// cyclic HIR cannot spin here either.
///
/// The name list is shorter than the id list when a level has no resolvable
/// name; only the ids are keyed on, the names are for display.
pub(super) fn thrown_chains(program: &HirProgram, thrown: &HirType) -> (Vec<TypeId>, Vec<String>) {
    let Some(root) = thrown.peel_class_id() else {
        return (Vec::new(), Vec::new());
    };
    let ids: Vec<TypeId> = program.base_chain(root).collect();
    let names = ids
        .iter()
        .filter_map(|&id| class_name(program, id))
        .collect();
    (ids, names)
}

/// The class-name chain of `thrown` (named levels, most-derived first) —
/// the name projection of [`thrown_chains`]. Used where only the display
/// name or the checked-family verdict is needed (catch-target display,
/// trait-conformance throws check).
pub(super) fn thrown_name_chain(program: &HirProgram, thrown: &HirType) -> Vec<String> {
    thrown_chains(program, thrown).1
}

/// `true` iff the exception whose ancestry is `chain` (most-derived first, the
/// id projection of [`thrown_chains`]) is **checked**.
///
/// Read off the [`HirTypeDef::Exception::checked`] stamp, which an exception
/// root declares with `@checked` in its own source. Only roots carry it; a
/// subclass is checked because an ancestor is, which is what walking the chain
/// answers — so `exception MyIo : IOException {}` is checked in user code
/// exactly as `FileNotFoundException` is in the stdlib.
///
/// Nothing here holds a list of exception names. A library declares its own
/// checked families, and renaming an exception cannot move one out of the
/// family it declared — which a name match decides, silently, and with no
/// diagnostic to report the contract it dropped.
///
/// Consulted only on the lenient (stdlib) path; user code is strict, where
/// every throwable must be declared or caught regardless.
pub(super) fn is_checked(program: &HirProgram, chain: &[TypeId]) -> bool {
    chain.iter().any(|id| {
        matches!(
            program.type_def(*id),
            HirTypeDef::Exception { checked: true, .. }
        )
    })
}

/// `true` iff any [`TypeId`] in `chain` (the thrown class plus every
/// ancestor) appears in the function's own `throws` set or in any active
/// `catch` frame. Polymorphic upward: catching the parent covers every
/// descendant, but catching the child does NOT cover the parent. Keyed on
/// the id (not the simple name), so a same-named class from another
/// crate cannot spuriously cover the throw.
pub(super) fn is_covered_chain(
    chain: &[TypeId],
    own: &HashSet<TypeId>,
    catch_stack: &[HashSet<TypeId>],
) -> bool {
    chain
        .iter()
        .any(|id| own.contains(id) || catch_stack.iter().any(|frame| frame.contains(id)))
}

/// Map a `HirType` representing an exception type to the class name
/// that appears in throws / catches. Peels through HeapOwned /
/// HeapShared / Borrow / Nullable / ArenaRef wrappers that sema
/// sometimes adds around the underlying `User(TypeId)`, so a
/// `throws SomeException?` clause matches a `catch e : SomeException`
/// shape.
pub(super) fn type_name(program: &HirProgram, ty: &HirType) -> Option<String> {
    ty.peel_class_id().and_then(|id| class_name(program, id))
}

fn class_name(program: &HirProgram, id: TypeId) -> Option<String> {
    // O(1) `type_def` instead of linear `find`.
    if (id.0 as usize) >= program.types.len() {
        return None;
    }
    match program.type_def(id) {
        HirTypeDef::Class { name, .. }
        | HirTypeDef::Exception { name, .. }
        | HirTypeDef::Struct { name, .. }
        | HirTypeDef::Trait { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Alias { name, .. } => Some(name.clone()),
    }
}

/// The name to show for a resolved callee.
///
/// A primitive method resolves to the `__`-prefixed free function it lowers
/// to, and reporting that name tells the author about a symbol they are
/// forbidden to type (E0002 reserves the prefix) instead of about the call
/// they wrote. The table that minted the symbol is asked for the spelling.
pub(super) fn user_facing_callee(resolved: &str) -> &str {
    axle_hir::primitive_methods::method_name_for_symbol(resolved).unwrap_or(resolved)
}
