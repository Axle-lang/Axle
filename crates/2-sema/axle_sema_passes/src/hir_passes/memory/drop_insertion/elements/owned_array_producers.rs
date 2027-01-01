//! Callees whose every return is a fresh array whose live slots nobody else
//! owns.
//!
//! # Pipeline role
//!
//! Two readers ask it. `elem_ownership` accepts a buffer a call hands back as a
//! candidate for the per-slot walk — the callee proved the slots are the
//! caller's, so their teardown here is their only release. `exit_retention`
//! prunes the operands of such a call at an exit: a fresh array built over
//! objects nobody else holds can name none of the storage those operands own.
//!
//! # Which functions are asked
//!
//! Every function returning a `T[]` of class objects, whether or not `T` has a
//! destructor ([`AskedOf::ObjectArrays`]). The verdict is about what the result
//! can *name*, and a result built over fresh objects names no operand's storage
//! either way; only the first reader, a candidate for the per-slot walk, also
//! needs a teardown to run, and it asks that of the binding itself.
//!
//! # Why the verdict is per callee and not per call
//!
//! A call site cannot see what the callee filled its slots with. The callee's
//! own element-ownership proof can: `sole_object_owners` already refuses a
//! buffer whose objects a second name reaches, and its candidate rule refuses
//! anything that did not allocate the buffer here. A return that hands back one
//! of those buffers — or a direct allocation, whose unset slots are null — leaves
//! the caller their sole owner.
//!
//! # Why every candidate is assumed first
//!
//! `return rows(n - 1);` inside `rows` rests on the verdict of `rows`. The set is
//! therefore the largest one whose members all hold over that very set, and a
//! recursive builder stays in it unless another of its paths refuses
//! (`program::returns_fresh` states why the assumption is sound).
//!
//! Which way it errs: towards refusing, so towards leaking. A callee that builds
//! its result from an operand, parks it anywhere, or fills a slot with a
//! projection is not in the set.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;

use axle_hir::expr::{HirCallTarget, StorageOrigin};
use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_kernel::dataflow::refine_greatest_fixpoint_batch;

use super::body_values::BodyValues;
use super::elem_ownership::ElementTables;
use super::slot_shapes::AskedOf;

/// The functions whose every return path hands back a fresh array whose live
/// slots are the caller's alone.
#[derive(Clone, Default, PartialEq, Eq)]
pub(in super::super) struct OwnedArrayProducers {
    functions: HashSet<FunctionId>,
}

#[cfg(test)]
impl OwnedArrayProducers {
    /// A table naming exactly `callees`: the exit rule's tests stage a proven
    /// producer without re-deriving the verdict here.
    pub(in super::super) fn with_proven(callees: &[u32]) -> Self {
        Self {
            functions: callees.iter().copied().map(FunctionId::new).collect(),
        }
    }
}

impl OwnedArrayProducers {
    /// The producers of `program`: every candidate that holds while the others that
    /// hold are believed.
    ///
    /// Only the verdict of a call moves between two rounds, so what a body awaits
    /// is followed once, and only in a body that returns an array of objects.
    pub(in super::super) fn compute(program: &HirProgram, tables: ElementTables<'_>) -> Self {
        let candidates: Vec<Candidate<'_>> = program
            .functions
            .iter()
            .filter(|f| f.reads_as_written())
            .filter(|f| tables.slots.covers(AskedOf::ObjectArrays, &f.return_type))
            .map(|f| Candidate {
                function: f,
                values: BodyValues::of(f, tables.results),
            })
            .collect();
        let standing = refine_greatest_fixpoint_batch(candidates.len(), |standing| {
            let believed = Self::still_standing(&candidates, standing);
            candidates
                .iter()
                .zip(standing)
                .map(|(candidate, &stands)| {
                    stands && candidate.hands_back_owned_array(&tables, &believed)
                })
                .collect()
        });
        Self::still_standing(&candidates, &standing)
    }

    fn still_standing(candidates: &[Candidate<'_>], standing: &[bool]) -> Self {
        let kept = candidates
            .iter()
            .zip(standing)
            .filter(|(_, &stands)| stands);
        Self {
            functions: kept.map(|(candidate, _)| candidate.function.id).collect(),
        }
    }

    /// `true` when `function` is one of them.
    pub(in super::super) fn contains(&self, function: FunctionId) -> bool {
        self.functions.contains(&function)
    }

    /// `true` when `target` resolves to one of them.
    pub(in super::super) fn call_returns(
        &self,
        target: &HirCallTarget,
        facts: &OwnershipFacts,
    ) -> bool {
        facts.resolve(target).is_some_and(|fid| self.contains(fid))
    }
}

/// A function returning an array of objects, asked again each round.
struct Candidate<'a> {
    function: &'a HirFunction,
    values: BodyValues<'a>,
}

impl Candidate<'_> {
    /// Every return path hands back a buffer `sole_object_owners` proved, a direct
    /// allocation, or what a producer returned.
    fn hands_back_owned_array(
        &self,
        tables: &ElementTables<'_>,
        believed: &OwnedArrayProducers,
    ) -> bool {
        let f = self.function;
        let element = tables.element_facts(f, &self.values, believed, AskedOf::ObjectArrays);
        let sole = element.sole_object_owners_handed_over(f);
        f.returns_every(|value| {
            let value = value.peel_transparent();
            element.allocates_fresh_buffer(value)
                || element.is_returned_by_a_producer(value)
                || matches!(value.storage_origin(), StorageOrigin::LocalRead(id) if sole.contains(&id))
        })
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::verdict::ArrayElementCleanup;

    use crate::hir_passes::memory::drop_insertion::test_support::with_program_tables;
    use crate::tests;

    const ITEM: &str = "class Item {
    pub v : i32;
    Item(v : i32) { self.v = v; }
    drop() { self.v = 0; }
}
";

    /// Whether the caller of `name` owns every slot of the array it gets.
    fn is_producer(body: &str, name: &str) -> bool {
        let program = tests::analyze_code_uninlined(&format!("{ITEM}{body}"));
        with_program_tables(&program, |tables| {
            let id = tests::user_fn(&program, name).id;
            tables.owned_arrays.contains(id)
        })
    }

    /// Each caller is written before its callee, the order that judges a link ahead of
    /// what it rests on.
    const CHAIN: &str = "@inline(never)
fn outer() : Item[] { return middle(); }
@inline(never)
fn middle() : Item[] { return inner(); }
@inline(never)
fn inner() : Item[] {
    var items : Item[] = new Item[1];
    items[0] = new Item(3);
    return items;
}
fn main() : i32 { return outer()[0].v - 3; }
";

    #[test]
    fn test_owned_array_producers_chain_written_backwards_is_proven_to_its_end() {
        for name in ["inner", "middle", "outer"] {
            assert!(is_producer(CHAIN, name), "{name}");
        }
    }

    /// What each function's stamp says of the array it returns: an array of the
    /// caller's releases its slots under the producer's proof, and an array
    /// somebody else holds is stamped nothing.
    #[test]
    fn test_returned_array_cleanup_follows_both_proofs() {
        let program = tests::analyze_code_uninlined(&format!(
            "{ITEM}class Shelf {{ pub items : i32[]; Shelf() {{ self.items = new i32[2]; }} }}
fn numbers() : i32[] {{ return new i32[3]; }}
fn items() : Item[] {{ return [new Item(1)]; }}
fn given(own item : Item) : Item[] {{ return [item]; }}
fn held(shelf : Shelf) : i32[] {{ return shelf.items; }}
fn count() : i32 {{ return 3; }}
fn main() : i32 {{
    let shelf = new Shelf();
    let item = new Item(2);
    return numbers()[0] + items()[0].v + given(own item)[0].v + held(shelf)[0] + count();
}}
"
        ));
        let stamp = |name: &str| {
            tests::user_fn(&program, name)
                .returned_array_cleanup
                .clone()
        };
        assert_eq!(stamp("numbers"), Some(ArrayElementCleanup::None));
        assert!(matches!(
            stamp("items"),
            Some(ArrayElementCleanup::DtorThenFree(_))
        ));
        assert!(matches!(
            stamp("given"),
            Some(ArrayElementCleanup::DtorThenFree(_))
        ));
        assert_eq!(stamp("held"), None);
        assert_eq!(stamp("count"), None);
    }

    #[test]
    fn test_owned_array_producers_array_of_a_parameter_is_refused() {
        let body = "@inline(never)
fn same(items : Item[]) : Item[] { return items; }
@inline(never)
fn relay(items : Item[]) : Item[] { return same(items); }
fn main() : i32 {
    var items : Item[] = new Item[1];
    items[0] = new Item(3);
    return relay(items)[0].v - 3;
}
";
        for name in ["same", "relay"] {
            assert!(!is_producer(body, name), "{name}");
        }
    }

    /// A builder that calls itself is judged by its other paths, and a cycle falls
    /// whole with the one function that returns somebody else's array.
    #[test]
    fn test_owned_array_producers_recursion_is_judged_by_its_other_paths() {
        let cycle = |last: &str| {
            format!(
                "@inline(never)
fn made() : Item[] {{
    var fresh : Item[] = new Item[1];
    fresh[0] = new Item(1);
    return fresh;
}}
@inline(never)
fn rows(items : Item[], n : i32) : Item[] {{
    if (n == 0) {{ return made(); }}
    return rows(items, n - 1);
}}
@inline(never)
fn even(items : Item[], n : i32) : Item[] {{
    if (n == 0) {{ return rows(items, n); }}
    return odd(items, n - 1);
}}
@inline(never)
fn odd(items : Item[], n : i32) : Item[] {{
    if (n == 0) {{ return {last}; }}
    return even(items, n - 1);
}}
fn main() : i32 {{
    var items : Item[] = new Item[1];
    items[0] = new Item(3);
    return rows(items, 2)[0].v + even(items, 3)[0].v;
}}
"
            )
        };
        let built = cycle("made()");
        let borrowed = cycle("items");
        for name in ["rows", "even", "odd"] {
            assert!(is_producer(&built, name), "{name}");
        }
        assert!(is_producer(&borrowed, "rows"));
        for name in ["even", "odd"] {
            assert!(!is_producer(&borrowed, name), "{name}");
        }
    }

    /// An awaited array is the frame's own, and the local that keeps the handle is
    /// followed though the function returns no handle.
    #[test]
    fn test_owned_array_producers_awaited_array_is_proven_through_its_handle() {
        let body = "@inline(never)
fn make() : Item[] {
    var items : Item[] = new Item[1];
    items[0] = new Item(3);
    return items;
}
@inline(never)
fn wait() : Item[] {
    var handle : Future<Item[]> = spawn make();
    return await handle;
}
fn main() : i32 { return wait()[0].v - 3; }
";
        assert!(is_producer(body, "make"));
        assert!(is_producer(body, "wait"));
    }
}
