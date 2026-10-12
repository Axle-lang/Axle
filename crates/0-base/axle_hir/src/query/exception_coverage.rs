//! The class-identity questions an exception question is answered with.
//!
//! Two halves, and both key on [`TypeId`] rather than on a simple class name:
//! [`thrown_chains`] says *what* a thrown type is — its ancestry, most-derived
//! first — and [`is_covered_chain`] says *what covers it*, walking that chain
//! against a function's own `!` set and the `catch` frames active at a site.
//! Keying on the id keeps a verdict aligned with codegen's id-based `catch`
//! dispatch, so two exception classes sharing a simple name across crates
//! cannot cover one another.
//!
//! Both readers live outside this crate and must not drift apart: the
//! checker that charges an escaping exception (**E0005**) and the
//! call-fact builder that records whether a site's exceptions are caught
//! where the call is written read the same two functions from here.

use std::collections::HashSet;

use crate::{primitive_methods, HirProgram, HirType, HirTypeDef, TypeId};

/// Walk the `thrown` exception's class `base` chain **once**, collecting
/// both the ancestor [`TypeId`]s (every level) and their class names
/// (named levels only), most-derived first. The id-chain drives catch /
/// `throws` coverage (aligned with codegen's id-based dispatch, so a
/// simple class name two crates share cannot spuriously cover a throw);
/// the name-chain is the diagnostic display name, and the term a
/// trait-conformance throws check compares against a contract. A single walk
/// serves both, so a deep
/// hierarchy (`FileNotFoundException → IOException → Exception`) is traversed once.
///
/// A free function (it reads only `program`) so every reader shares it. Rides
/// [`HirProgram::base_chain`], which carries the depth bound every inheritance
/// query shares — so a malformed cyclic HIR cannot spin here either.
///
/// The name list is shorter than the id list when a level has no resolvable
/// name; only the ids are keyed on, the names are for display.
pub fn thrown_chains(program: &HirProgram, thrown: &HirType) -> (Vec<TypeId>, Vec<String>) {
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
/// the name projection of [`thrown_chains`]. Used where only the name is
/// needed (catch-target display, the trait-conformance throws check — which
/// compares by name because a stdlib exception class synthesised in two units
/// carries two distinct `TypeId`s).
pub fn thrown_name_chain(program: &HirProgram, thrown: &HirType) -> Vec<String> {
    thrown_chains(program, thrown).1
}

/// `true` iff any [`TypeId`] in `chain` (the thrown class plus every
/// ancestor) appears in the function's own `throws` set or in any active
/// `catch` frame. Polymorphic upward: catching the parent covers every
/// descendant, but catching the child does NOT cover the parent. Keyed on
/// the id (not the simple name), so a same-named class from another
/// crate cannot spuriously cover the throw.
pub fn is_covered_chain(
    chain: &[TypeId],
    own: &HashSet<TypeId>,
    catch_stack: &[HashSet<TypeId>],
) -> bool {
    chain
        .iter()
        .any(|id| own.contains(id) || catch_stack.iter().any(|frame| frame.contains(id)))
}

/// `true` when every exception `declared` names is caught by `catch_stack`.
///
/// The question a **call site** asks: the callee can raise what its `!` set
/// says, and everything it says is handled right here. An empty `declared`
/// answers `false` — a call that names nothing to catch is never covered,
/// which is the direction that keeps a site whose callee raises through a path
/// no declaration describes (a dynamic verb, an opaque target) from reading as
/// handled.
pub fn caught_here(
    program: &HirProgram,
    declared: &[HirType],
    catch_stack: &[HashSet<TypeId>],
) -> bool {
    let own: HashSet<TypeId> = HashSet::new();
    !declared.is_empty()
        && declared.iter().all(|thrown| {
            let (ids, _) = thrown_chains(program, thrown);
            !ids.is_empty() && is_covered_chain(&ids, &own, catch_stack)
        })
}

/// Map a `HirType` representing an exception type to the class name
/// that appears in throws / catches. Peels through HeapOwned /
/// HeapShared / Borrow / Nullable / ArenaRef wrappers that sema
/// sometimes adds around the underlying `User(TypeId)`, so a
/// `throws SomeException?` clause matches a `catch e : SomeException`
/// shape.
pub fn type_name(program: &HirProgram, ty: &HirType) -> Option<String> {
    ty.peel_class_id().and_then(|id| class_name(program, id))
}

/// The class name [`TypeId`] declares, when it declares one.
pub fn class_name(program: &HirProgram, id: TypeId) -> Option<String> {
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
pub fn user_facing_callee(resolved: &str) -> &str {
    primitive_methods::method_name_for_symbol(resolved).unwrap_or(resolved)
}
