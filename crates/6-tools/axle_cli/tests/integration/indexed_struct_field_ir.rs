//! IR-text guard for `arr[i].f`: the element is addressed, not loaded.
//!
//! Running `tests/samples/compile_pass/structs/indexed_struct_field_read.axle`
//! cannot tell the two lowerings apart — loading the whole element, spilling it
//! and reading the member from the copy answers the same value. What differs is
//! the module Axle emits: a whole-aggregate load, a `recv.tmp` spill, and a
//! field load that no longer sits on the array's own address.
//!
//! The raw module at `-O0` is the one to read, since even the `-O1` pipeline's
//! `sroa` folds the spill away and leaves only the weaker alias information.

use axle_codegen::OptLevel;

use super::support::raw_ir_at;

const STRUCT_SAMPLE: &str = "tests/samples/compile_pass/structs/indexed_struct_field_read.axle";
const POINTER_SAMPLE: &str = "tests/samples/compile_pass/unsafe/ptr_indexed_struct_field_read.axle";

/// The text of the function whose `define` line names `@main`.
fn main_body(ir: &str) -> String {
    let mut lines = ir
        .lines()
        .skip_while(|l| !(l.starts_with("define") && l.contains("@main(")));
    let mut body = Vec::new();
    for line in lines.by_ref() {
        body.push(line);
        if line == "}" {
            break;
        }
    }
    assert!(!body.is_empty(), "no `main` in the emitted IR:\n{ir}");
    body.join("\n")
}

/// Every `f.load` instruction in `ir`.
fn field_loads(ir: &str) -> Vec<&str> {
    ir.lines()
        .map(str::trim)
        .filter(|l| l.contains("%f.load") && l.contains(" = load "))
        .collect()
}

#[test]
fn test_indexed_struct_field_read_loads_no_aggregate_and_spills_nothing() {
    let ir = raw_ir_at(STRUCT_SAMPLE, OptLevel::O0);
    let main = main_body(&ir);

    assert!(
        !main.contains("%recv.tmp"),
        "`arr[i].f` must read the field in the array, not in a spilled copy of the element:\n{main}"
    );
    let aggregate_loads: Vec<&str> = main
        .lines()
        .filter(|l| l.contains(" = load %T.Entry,"))
        .collect();
    assert!(
        aggregate_loads.is_empty(),
        "reading one member must not load the whole element: {aggregate_loads:?}"
    );
}

#[test]
fn test_indexed_struct_field_read_keeps_its_alias_tag() {
    let ir = raw_ir_at(STRUCT_SAMPLE, OptLevel::O0);
    let body = main_body(&ir);
    let loads = field_loads(&body);

    // Non-vacuity: the sample reads fields off indexed elements, so a module
    // with none would make the assertion below pass on nothing.
    assert!(
        loads.len() >= 4,
        "the sample's field reads must reach the module as `f.load`: {loads:?}"
    );
    for load in &loads {
        assert!(
            load.contains("!tbaa"),
            "a typed field read off an array element must keep its alias tag: {load}"
        );
    }
}

#[test]
fn test_raw_pointer_indexed_field_read_stays_untagged_and_unaligned() {
    let ir = raw_ir_at(POINTER_SAMPLE, OptLevel::O0);
    let loads = field_loads(&ir);

    assert!(
        loads.len() >= 2,
        "the sample reads `p[i].f` through a raw pointer, so its loads must be found: {loads:?}"
    );
    for load in &loads {
        assert!(
            !load.contains("!tbaa"),
            "a raw-pointer field read states nothing about the bytes: {load}"
        );
        assert!(
            load.contains("align 1"),
            "a raw-pointer field read promises no natural alignment: {load}"
        );
    }
}
