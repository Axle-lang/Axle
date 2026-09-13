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
//!
//! A container is not the retainer the control needs. `put` / `add` acquire a
//! `__string_clone` of the element, so an array whose elements reach a `HashMap`
//! keeps releasing its own — that case is a *positive* assertion here. The
//! negative one is a user method that parks the element in a field, which
//! genuinely takes the pointer with no acquisition of its own.

use std::collections::HashSet;

use super::support::{emit_hir, workspace_root};

const OWNS: &str = "tests/samples/compile_pass/memory/string_array_local_elements_freed.axle";
const KEPT: &str =
    "tests/samples/compile_pass/memory/string_array_elements_kept_by_a_field_are_not_freed.axle";
const INTO_MAP: &str =
    "tests/samples/compile_pass/memory/string_array_freed_even_when_elements_reach_a_map.axle";

/// The release statement carrying a per-slot string free, as the HIR dump
/// prints it. The `local#` is left out: which local it lands on is not the
/// property under test, and pinning the numbering would redden on any
/// unrelated change to the sample.
const ELEMENT_WALK: &str = "[free_string]";

/// Every per-slot element walk the dump emits **for a user array**: the
/// `free_array(local#…) [free_string]` releases inside a plain top-level
/// function, excluding the identical loops a container's synthesised destructor
/// emits for its own backing store.
///
/// That exclusion is the whole point of this helper. Filtering the dump flat
/// counts `HashMap<string, i64>::__dtor`'s walks too — so an assertion of the
/// form "some walk exists" passes on a program where *no* user array is walked,
/// which is exactly how the map-fed half of this file certified a disqualified
/// array. A synthesised method's name carries a `.` or a `::`; a user function's
/// does not, which is the discriminator used here.
///
/// The dump lists one function per `    <id>: <name> {` header, so a function's
/// body runs from its header to the next one.
fn element_walks(hir: &str) -> Vec<&str> {
    let mut walks = Vec::new();
    let mut in_user_fn = false;
    for line in hir.lines() {
        let trimmed = line.trim();
        if let Some(name) = fn_header_name(line) {
            in_user_fn = !name.contains('.') && !name.contains("::");
            continue;
        }
        if in_user_fn && trimmed.starts_with("free_array(local#") && trimmed.contains(ELEMENT_WALK)
        {
            walks.push(trimmed);
        }
    }
    walks
}

/// The function name of a `    <id>: <name> {` dump header, if `line` is one.
fn fn_header_name(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("    ")?;
    let (id, rest) = rest.split_once(": ")?;
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(rest.strip_suffix(" {")?.trim())
}

/// A locally-allocated `string[]` of fresh payloads that never leaves the
/// function frees its elements, not just its buffer.
#[test]
fn owned_string_elems_walks_the_slots_of_an_abandoned_local_array() {
    let hir = emit_hir(&workspace_root().join(OWNS)).expect("HIR emit for the owning array");

    assert!(
        !element_walks(&hir).is_empty(),
        "the abandoned local `string[]` must release its payloads per slot — \
         without it every string it held leaks:\n{hir}"
    );
}

/// The control: an array one of whose elements a user method parked in a field
/// it owns. That method takes the pointer with no acquisition of its own, so
/// the array must go back to releasing only its buffer — a second free would
/// land on memory the object is still reading.
///
/// This is the assertion that keeps the pass honest now that containers clone.
/// Without a negative half, a pass that walked *every* local `string[]` would
/// pass the two positive tests below and double-free here.
#[test]
fn owned_string_elems_leaves_an_array_whose_element_a_field_kept_alone() {
    let hir = emit_hir(&workspace_root().join(KEPT)).expect("HIR emit for the retained array");

    let walks = element_walks(&hir);
    assert!(
        walks.is_empty(),
        "an array whose element a field retained must not walk its slots — the \
         object frees that payload, so a second free lands on memory it is \
         still reading. Found: {walks:?}\n{hir}"
    );
}

/// The regression guard for the acquisition rule: an array whose elements are
/// *also* handed to a `HashMap` still walks its own slots, because the map
/// acquired copies rather than the array's pointers.
///
/// Both spellings are in the sample and **both** must be walked: the element
/// passed straight to `put`, and the element laundered through a
/// `let k : string = arr[i]` binding first. Two arrays, so two distinct release
/// statements — counting them is what makes this non-vacuous, since asserting
/// "some walk exists" passed while the laundered array was still disqualified.
///
/// It fails in two directions. If the element acquisition stops cloning, both
/// arrays are disqualified and every payload leaks. If the laundering alias
/// stops being tracked, only the direct one survives — and nothing in the
/// program's output shows either.
#[test]
fn owned_string_elems_walks_both_the_direct_and_the_laundered_array() {
    let hir = emit_hir(&workspace_root().join(INTO_MAP)).expect("HIR emit for the map-fed array");

    let walked: HashSet<&str> = element_walks(&hir).into_iter().collect();
    assert!(
        walked.len() >= 2,
        "both the directly-passed and the laundered array must release their \
         payloads — {} distinct walk(s) found, so an array was disqualified and \
         its strings leak:\n{hir}",
        walked.len()
    );
}
