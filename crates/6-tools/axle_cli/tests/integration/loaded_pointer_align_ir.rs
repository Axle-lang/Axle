//! IR-text guard for the `!align` a loaded pointer may state.
//!
//! `!align N` on a load claims the address the loaded pointer *holds* is a
//! multiple of `N`. An arena object, an owned child folded into its parent and
//! a promoted stack object are placed at their own ABI alignment only, which for
//! a class of `i32` fields is 4 — so a pointer to one is not 8-aligned, and LLVM
//! is entitled to fold `ptr & 7` and widen accesses on the strength of the
//! claim. The converse failure is a lost optimisation: a `Shared` handle is
//! always the payload of a 16-aligned block and keeps its claim.
//!
//! The two halves are asserted over two samples, because a rule that dropped
//! every claim would pass the first alone. Read from the module **as codegen
//! emitted it**: a later LLVM pass may infer an alignment itself, and this guard
//! is about what Axle states.

use super::support::raw_ir;

/// Arena objects of an `i32`-only class, a borrow of an inlined child and a
/// promoted stack object, all read back through pointer loads.
const UNPROVEN: &str =
    "tests/samples/compile_pass/memory/loaded_pointer_states_no_unproven_alignment.axle";
/// A `Shared<T>` handle read from a field and from a parameter.
const SHARED: &str = "tests/samples/compile_pass/memory/shared_handle_calls_payload_methods.axle";

fn pointer_loads(ir: &str) -> Vec<&str> {
    ir.lines()
        .map(str::trim)
        .filter(|line| line.contains(" = load ptr,"))
        .collect()
}

#[test]
fn test_pointer_loads_of_unproven_storage_state_no_alignment() {
    let ir = raw_ir(UNPROVEN);
    let loads = pointer_loads(&ir);
    assert!(
        !loads.is_empty(),
        "the sample reads pointers back from slots, so it must contain pointer loads:\n{ir}"
    );
    let claiming: Vec<&&str> = loads.iter().filter(|l| l.contains("!align")).collect();
    assert!(
        claiming.is_empty(),
        "a pointer to arena, inlined or stack storage may be only 4-aligned, so no \
         load of one may state `!align`:\n  {}",
        claiming
            .iter()
            .map(|l| **l)
            .collect::<Vec<_>>()
            .join("\n  ")
    );
}

/// The contrast: the proven case keeps its claim, at the allocator's alignment.
#[test]
fn test_shared_handle_load_keeps_its_allocator_alignment() {
    let ir = raw_ir(SHARED);
    let claiming: Vec<&str> = pointer_loads(&ir)
        .into_iter()
        .filter(|l| l.contains("!align"))
        .collect();
    assert!(
        !claiming.is_empty(),
        "a `Shared` handle is the payload of a 16-aligned block, so its loads state `!align`:\n{ir}"
    );
    for line in claiming {
        let node: String = line
            .rsplit_once("!align !")
            .map(|(_, rest)| rest.chars().take_while(char::is_ascii_digit).collect())
            .unwrap_or_default();
        assert!(
            ir.contains(&format!("!{node} = !{{i64 16}}")),
            "the claim is the allocator's alignment, not the slot's pointer width:\n  {line}\n{ir}"
        );
    }
}
