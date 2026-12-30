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
//! Which way it errs: towards refusing, so towards leaking. A callee that builds
//! its result from an operand, parks it anywhere, or fills a slot with a
//! projection is not in the set.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;

use axle_hir::expr::{HirCallTarget, StorageOrigin};
use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_kernel::dataflow::iterate_to_fixpoint;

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
    /// The producers of `program`, as a monotone fixpoint: a chained one
    /// (`return make(n)`) is proven once its callee is.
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
        let rounds = u32::try_from(candidates.len()).unwrap_or(u32::MAX);
        iterate_to_fixpoint(Self::default(), rounds.saturating_add(1), |proven| Self {
            functions: candidates
                .iter()
                .filter(|candidate| {
                    proven.contains(candidate.function.id)
                        || candidate.hands_back_owned_array(&tables, proven)
                })
                .map(|candidate| candidate.function.id)
                .collect(),
        })
        .widened()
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
    /// allocation, or what a proven producer returned.
    fn hands_back_owned_array(
        &self,
        tables: &ElementTables<'_>,
        proven: &OwnedArrayProducers,
    ) -> bool {
        let f = self.function;
        let element = tables.element_facts(f, &self.values, proven, AskedOf::ObjectArrays);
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

    /// Each caller is written before its callee, so a round proves one more link
    /// and the chain needs as many rounds as it has links.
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
