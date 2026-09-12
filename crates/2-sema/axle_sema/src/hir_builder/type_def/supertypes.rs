//! Which traits a declaration implements — the one supertype-closure walk.
//!
//! Entry: an AST declaration's supertype names plus the unit's trait map. Exit:
//! the transitive trait declarations, in visit order. It reads no trait's HIR,
//! so it is answerable in pass 1 (`preregister_ids`), before any trait is
//! lowered — which is what lets the trait-default graft take its decision
//! before the class it grafts onto exists.
//!
//! Both graft paths ride it, [`super::trait_default`] for classes and
//! [`super::trait_default_value`] for structs and enums. They must agree on
//! which traits a declaration pulls in, for the reason
//! [`axle_hir::program::collect_trait_closure`] gives about its own two
//! consumers: two answers to trait reachability is a declaration that conforms
//! while its default body comes from somewhere else.

use std::collections::HashMap;

use axle_ast::declaration::{ClassDecl, TraitDecl};

use axle_sema_kernel::dataflow::{walk_ordered, Order};

use super::as_named;

/// The traits class `c` implements: the supertype names it lists — base class
/// included, since the parser leaves both in one list — closed under
/// `supertraits`. A name that is not a trait is absent from the map and
/// contributes nothing.
pub(super) fn class_traits<'a>(
    c: &ClassDecl,
    traits: &HashMap<&str, &'a TraitDecl>,
) -> Vec<&'a TraitDecl> {
    reachable(
        c.base_class
            .iter()
            .chain(c.traits.iter())
            .filter_map(|ty| as_named(ty).map(str::to_string)),
        traits,
    )
}

/// The traits a value type implements — its `implements` list, closed under
/// `supertraits`. A value type carries no base chain, so the names are already
/// the seeds.
pub(super) fn value_traits<'a>(
    implements: &[String],
    traits: &HashMap<&str, &'a TraitDecl>,
) -> Vec<&'a TraitDecl> {
    reachable(implements.iter().cloned(), traits)
}

/// The traits reachable from `seeds` through `supertraits`, resolved by name.
///
/// **The visit order is part of the answer.** The graft passes take the body of
/// the *first* trait in this order carrying a default for the method, so
/// `class Combo : A, B` runs B's default — pinned by
/// `test_trait_default_diamond_body_comes_from_the_last_named_trait`. A
/// set-returning closure (`dataflow::propagate`) computes the same reachability
/// and has no order to hand back, which would leave the choice of default body
/// to hash iteration.
///
/// So it rides [`walk_ordered`] with [`Order::Depth`], and the seeds go in
/// **reversed**: that walk visits its first seed first, and the rule here is
/// last-named-wins.
///
/// Termination is by visited set rather than a depth cap: a *wide* closure
/// (`trait I : A, B, C, …`) is walked in full, where a counter would abandon it
/// and drop a default the class is entitled to.
fn reachable<'a>(
    seeds: impl IntoIterator<Item = String>,
    traits: &HashMap<&str, &'a TraitDecl>,
) -> Vec<&'a TraitDecl> {
    let mut seeds: Vec<String> = seeds.into_iter().collect();
    seeds.reverse();
    let supertraits_of = |name: String| {
        traits
            .get(name.as_str())
            .map(|t| {
                t.supertraits
                    .iter()
                    .filter_map(|st| as_named(st).map(str::to_string))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    walk_ordered(seeds, Order::Depth, supertraits_of)
        .into_iter()
        // A name that is not a trait ends the walk and contributes nothing.
        .filter_map(|name| traits.get(name.as_str()).copied())
        .collect()
}
