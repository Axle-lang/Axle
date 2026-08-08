//! A local `string[]` that owns its payloads releases them per slot.
//!
//! `hir_analyses::ffi_string_ownership::compute_array_elems` upgrades the
//! scope-exit release of such an array from "free the pointer buffer" to
//! "walk the slots, then free the buffer". Neither half of that is
//! observable from a program's output: with the walk the payloads are
//! freed, without it they leak, and both compute the same answer. Only the
//! emitted release statement distinguishes them.
//!
//! The assertion is on the **HIR**, not the IR, because that is where the
//! decision is a decision. In the module the walk has become a loop of
//! `axle_string_free` calls, indistinguishable from the calls a container's
//! own destructor emits for its backing array in the very same program —
//! so an IR-text guard would be reading the wrong array's cleanup and
//! passing for the wrong reason.
//!
//! The control half is what gives the first assertion meaning. The pass
//! shipped once without it and upgraded a container rehash's *bare* free of
//! the old buffer — whose payloads had just been moved into the new table —
//! into a per-slot walk, double-freeing every live key. Seven run samples
//! crashed. A guard that only checked "the walk appears where it should"
//! would have been green through all of it.

use super::support::{emit_hir, workspace_root};

const OWNS: &str = "tests/samples/compile_pass/memory/string_array_local_elements_freed.axle";
const MOVED: &str = "tests/samples/compile_pass/memory/string_array_moved_into_map_not_freed.axle";

/// The release statement carrying a per-slot string free, as the HIR dump
/// prints it. The `local#` is left out: which local it lands on is not the
/// property under test, and pinning the numbering would redden on any
/// unrelated change to the sample.
const ELEMENT_WALK: &str = "[free_string]";

/// A locally-allocated `string[]` of fresh payloads that never leaves the
/// function frees its elements, not just its buffer.
#[test]
fn owned_string_elems_walks_the_slots_of_an_abandoned_local_array() {
    let hir = emit_hir(&workspace_root().join(OWNS)).expect("HIR emit for the owning array");

    let walks: Vec<&str> = hir
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("free_array(local#") && l.contains(ELEMENT_WALK))
        .collect();
    assert!(
        !walks.is_empty(),
        "the abandoned local `string[]` must release its payloads per slot — \
         without it every string it held leaks:\n{hir}"
    );
}

/// The same array shape with its elements moved into a `HashMap` — which now
/// owns them and frees them from its own destructor — must go back to
/// releasing only the pointer buffer. Both spellings of the move are in the
/// sample: the element handed straight to `put`, and the element laundered
/// through a `let k : string = arr[i]` binding first.
#[test]
fn owned_string_elems_leaves_an_array_whose_elements_were_moved_out_alone() {
    let hir = emit_hir(&workspace_root().join(MOVED)).expect("HIR emit for the moved-out array");

    let walks: Vec<&str> = hir
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("free_array(local#") && l.contains(ELEMENT_WALK))
        .collect();
    assert!(
        walks.is_empty(),
        "an array whose elements were moved into a container must not walk its \
         slots — the container frees them, so a second free lands on memory it \
         is still reading. Found: {walks:?}\n{hir}"
    );
}
