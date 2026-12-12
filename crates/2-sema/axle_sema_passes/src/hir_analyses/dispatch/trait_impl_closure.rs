//! Trait implementer closure — per trait, every concrete type whose
//! runtime `__type_id` implements it.
//!
//! Drives codegen's `x is Trait` membership test: a value typed as one
//! trait (or a base class) may be queried at runtime for a *different*
//! trait capability (`if (m is Flies) { … }`). The test loads the
//! object's leading `__type_id` tag and accepts it iff the tag names a
//! concrete type in this set. Recomputing the set per `is` site by
//! filtering `trait_dispatch_rows` would repeat the scan at every site; the
//! set is shape-stable once `trait_dispatch_rows` (and the value-box synthesis
//! that extends it) are finalised, so it is computed once here and
//! codegen reads `program.trait_impl_closure(trait)` by lookup — the
//! trait-side mirror of `subclass_closure` for the class hierarchy.
//!
//! # Source of truth
//!
//! Every `(trait, concrete)` pair with a dispatch row in `trait_dispatch_rows`
//! is an implementer — that table already unifies class implementers,
//! inherited implementations, grafted trait defaults, and the primitive/
//! struct/enum coercion boxes `trait_box_synth` materialises. Deriving
//! the implementer set from its keys keeps the `is`-membership tag set
//! and the trait-dispatch switch over identical concrete types: a type
//! reaches `x is Trait` as `true` exactly when a trait call on it has a
//! row to dispatch to.
//!
//! # Order
//!
//! Each `trait_impl_closure[trait]` is sorted by `TypeId.0` so the
//! emitted `(tag == c1) || …` chain is deterministic and the build is
//! bit-reproducible — the boolean result is order-independent (`||` is
//! commutative), matching `subclass_closure::descendants_within`.

use std::collections::HashMap;

use axle_hir_core::ids::TypeId;

use axle_hir::program::HirProgram;

/// Fill `program.trait_impl_closure` with one entry per trait that has
/// at least one concrete implementer. Idempotent: clears the map first
/// so repeated runs don't accumulate.
pub(crate) fn run(program: &mut HirProgram) {
    program.trait_impl_closure.clear();
    let mut closure: HashMap<TypeId, Vec<TypeId>> = HashMap::new();
    for (trait_id, concrete) in program.trait_dispatch_rows.keys() {
        closure.entry(*trait_id).or_default().push(*concrete);
    }
    for ids in closure.values_mut() {
        ids.sort_unstable();
    }
    program.trait_impl_closure = closure;
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{FunctionId, TypeId};

    use axle_hir::program::HirProgram;

    use super::*;

    /// Two classes implementing one trait yield both, sorted by id.
    #[test]
    fn test_trait_impl_closure_collects_sorted_implementers() {
        let mut p = HirProgram::new();
        let iface = TypeId::new(0);
        let a = TypeId::new(5);
        let b = TypeId::new(2);
        p.trait_dispatch_rows
            .insert((iface, a), vec![FunctionId::new(1)]);
        p.trait_dispatch_rows
            .insert((iface, b), vec![FunctionId::new(2)]);
        run(&mut p);
        assert_eq!(p.trait_impl_closure(iface), vec![b, a]);
    }

    /// A trait with no dispatch row has an empty closure — `x is Trait`
    /// folds to a constant `false`.
    #[test]
    fn test_trait_impl_closure_empty_for_unimplemented_trait() {
        let mut p = HirProgram::new();
        run(&mut p);
        assert!(p.trait_impl_closure(TypeId::new(3)).is_empty());
    }

    /// Rows for two different traits are partitioned by trait id.
    #[test]
    fn test_trait_impl_closure_partitions_by_trait() {
        let mut p = HirProgram::new();
        let mob = TypeId::new(0);
        let flies = TypeId::new(1);
        let bird = TypeId::new(4);
        let dog = TypeId::new(5);
        p.trait_dispatch_rows
            .insert((mob, bird), vec![FunctionId::new(1)]);
        p.trait_dispatch_rows
            .insert((mob, dog), vec![FunctionId::new(2)]);
        p.trait_dispatch_rows
            .insert((flies, bird), vec![FunctionId::new(3)]);
        run(&mut p);
        assert_eq!(p.trait_impl_closure(mob), vec![bird, dog]);
        assert_eq!(p.trait_impl_closure(flies), vec![bird]);
    }
}
