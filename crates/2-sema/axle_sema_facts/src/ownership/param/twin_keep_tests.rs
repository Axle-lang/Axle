//! Twins over what a function keeps of an argument, and over the channel a
//! parameter leaves by. Each pair of programs differs in one fact (a store, a
//! branch, a recursive call, a constructor that reads or keeps), and the answer
//! flips with it. The programs go through the real front end.

use std::collections::HashMap;

use axle_hir_core::ids::ParamId;

use crate::call::trait_rows::TraitRows;
use crate::ownership::param::capture::{capture_channels, CaptureChannel};
use crate::test_support::analyze_code;

use super::keep::Keep;
use super::store_away::build;

/// The sink most programs here store an array into.
const BOX: &str = "class Box { pub data : i64[]; Box() { self.data = new i64[1]; } }\n";

/// What `function` keeps of each of its parameters, in `functions`.
fn keeps(functions: &str, function: &str) -> Vec<Keep> {
    let source = format!("{BOX}{functions}");
    let program = analyze_code(&source).unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
    let index = program
        .functions
        .iter()
        .position(|f| f.name == function)
        .expect("the fixture declares it");
    build(&program, &TraitRows::of(&program))[index].clone()
}

/// Whether `function` keeps its parameter `index` past the call.
fn keeps_param(functions: &str, function: &str, index: usize) -> bool {
    keeps(functions, function)[index].retains()
}

/// The parameters of `function` the capture walk reports, with the channel each left by.
fn channels_of(functions: &str, function: &str) -> HashMap<ParamId, CaptureChannel> {
    let source = format!("{BOX}{functions}");
    let program = analyze_code(&source).unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
    let f = program
        .functions
        .iter()
        .find(|f| f.name == function)
        .expect("the fixture declares it");
    capture_channels(&f.body, None)
}

#[test]
fn test_store_away_an_array_stored_through_two_local_names_is_kept() {
    let source = "fn keep(mut b : Box, xs : i64[]) : void { let t : i64[] = xs; let u : i64[] = t; b.data = u; }";
    assert!(keeps_param(source, "keep", 1));
}

#[test]
fn test_store_away_an_array_read_through_two_local_names_is_not_kept() {
    let source = "fn keep(mut b : Box, xs : i64[]) : void { let t : i64[] = xs; let u : i64[] = t; let n : i64 = u[0]; b.data = new i64[1]; }";
    assert!(!keeps_param(source, "keep", 1));
}

#[test]
fn test_store_away_an_array_stored_in_one_branch_only_is_kept() {
    let source = "fn keep(mut b : Box, xs : i64[], c : bool) : void { if (c) { b.data = xs; } }";
    assert!(keeps_param(source, "keep", 1));
}

#[test]
fn test_store_away_an_array_read_in_one_branch_and_stored_nowhere_is_not_kept() {
    let source = "fn keep(mut b : Box, xs : i64[], c : bool) : void { if (c) { b.data = new i64[1]; } let n : i64 = xs[0]; }";
    assert!(!keeps_param(source, "keep", 1));
}

#[test]
fn test_store_away_an_array_stored_in_the_else_arm_is_kept() {
    let source = "fn keep(mut b : Box, xs : i64[], c : bool) : void { if (c) { b.data = new i64[1]; } else { b.data = xs; } }";
    assert!(keeps_param(source, "keep", 1));
}

#[test]
fn test_store_away_an_array_read_in_the_else_arm_is_not_kept() {
    let source = "fn keep(mut b : Box, xs : i64[], c : bool) : void { if (c) { b.data = new i64[1]; } else { let n : i64 = xs[0]; } }";
    assert!(!keeps_param(source, "keep", 1));
}

#[test]
fn test_store_away_an_array_stored_inside_a_loop_is_kept() {
    let source = "fn keep(mut b : Box, xs : i64[]) : void { for (i of 0..2) { b.data = xs; } }";
    assert!(keeps_param(source, "keep", 1));
}

#[test]
fn test_store_away_an_array_read_inside_a_loop_is_not_kept() {
    let source = "fn keep(mut b : Box, xs : i64[]) : void { for (i of 0..2) { let n : i64 = xs[0]; } b.data = new i64[1]; }";
    assert!(!keeps_param(source, "keep", 1));
}

#[test]
fn test_store_away_an_array_beside_a_struct_of_its_own_copy_is_not_kept() {
    let source = "struct Holder { pub data : i64[]; }
fn keep(mut b : Box, xs : i64[]) : void { var h = Holder { data: new i64[1] }; let n : i64 = xs[0]; b.data = h.data; h.data = new i64[1]; }";
    assert!(!keeps_param(source, "keep", 1));
}

#[test]
fn test_store_away_an_array_given_to_a_constructor_that_parks_it_is_kept() {
    let source = "class Cell { pub data : i64[]; Cell(data : i64[]) { self.data = data; } }
fn make(xs : i64[]) : Cell { return new Cell(xs); }";
    assert!(keeps_param(source, "make", 0));
}

#[test]
fn test_store_away_a_scalar_given_to_a_constructor_that_parks_it_is_not_kept() {
    let source = "class Counter { pub n : i64; Counter(n : i64) { self.n = n; } }
fn make(n : i64) : Counter { return new Counter(n); }";
    assert!(!keeps_param(source, "make", 0));
}

#[test]
fn test_store_away_an_array_given_to_a_constructor_that_only_reads_it_is_not_kept() {
    let source = "class Probe { pub n : i64; Probe(data : i64[]) { self.n = data[0]; } }
fn make(xs : i64[]) : Probe { return new Probe(xs); }";
    assert!(!keeps_param(source, "make", 0));
}

#[test]
fn test_store_away_an_array_stored_by_a_recursive_call_is_kept() {
    let source = "fn keep(mut b : Box, xs : i64[], n : i64) : void { if (n > 0) { keep(mut b, xs, n - 1); } else { b.data = xs; } }";
    assert!(keeps_param(source, "keep", 1));
}

#[test]
fn test_store_away_an_array_read_by_a_recursive_call_is_not_kept() {
    let source = "fn spin(xs : i64[], n : i64) : void { if (n > 0) { spin(xs, n - 1); } else { let k : i64 = xs[0]; } }";
    assert!(!keeps_param(source, "spin", 0));
}

#[test]
fn test_store_away_an_array_stored_through_mutually_recursive_functions_is_kept() {
    let source = "fn ping(mut b : Box, xs : i64[], n : i64) : void { if (n > 0) { pong(mut b, xs, n - 1); } else { b.data = xs; } }
fn pong(mut b : Box, xs : i64[], n : i64) : void { ping(mut b, xs, n); }";
    assert!(keeps_param(source, "ping", 1));
    assert!(keeps_param(source, "pong", 1));
}

#[test]
fn test_store_away_an_array_read_by_mutually_recursive_functions_is_not_kept() {
    let source = "fn ping(xs : i64[], n : i64) : void { if (n > 0) { pong(xs, n - 1); } else { let k : i64 = xs[0]; } }
fn pong(xs : i64[], n : i64) : void { ping(xs, n); }";
    assert!(!keeps_param(source, "ping", 0));
    assert!(!keeps_param(source, "pong", 0));
}

#[test]
fn test_store_away_the_second_of_two_arrays_stored_is_kept_and_the_first_is_not() {
    let source = "fn keep(mut b : Box, xs : i64[], ys : i64[]) : void { b.data = ys; }";
    assert!(!keeps_param(source, "keep", 1));
    assert!(keeps_param(source, "keep", 2));
}

#[test]
fn test_store_away_the_first_of_two_arrays_stored_is_kept_and_the_second_is_not() {
    let source = "fn keep(mut b : Box, xs : i64[], ys : i64[]) : void { b.data = xs; }";
    assert!(keeps_param(source, "keep", 1));
    assert!(!keeps_param(source, "keep", 2));
}

#[test]
fn test_store_away_an_array_forwarded_to_a_keeper_is_kept_by_the_caller() {
    let source = "fn keep(mut b : Box, xs : i64[]) : void { b.data = xs; }
fn pass(mut b : Box, xs : i64[]) : void { keep(mut b, xs); }";
    assert!(keeps_param(source, "pass", 1));
}

#[test]
fn test_store_away_an_array_forwarded_to_a_reader_is_not_kept_by_the_caller() {
    let source =
        "fn read(mut b : Box, xs : i64[]) : void { let n : i64 = xs[0]; b.data = new i64[1]; }
fn pass(mut b : Box, xs : i64[]) : void { read(mut b, xs); }";
    assert!(!keeps_param(source, "pass", 1));
}

#[test]
fn test_store_away_an_array_kept_two_calls_up_the_chain_is_kept_at_the_top() {
    let source = "fn keep(mut b : Box, xs : i64[]) : void { b.data = xs; }
fn mid(mut b : Box, xs : i64[]) : void { keep(mut b, xs); }
fn top(mut b : Box, xs : i64[]) : void { mid(mut b, xs); }";
    assert!(keeps_param(source, "top", 1));
}

#[test]
fn test_store_away_an_array_read_two_calls_up_the_chain_is_not_kept_at_the_top() {
    let source =
        "fn read(mut b : Box, xs : i64[]) : void { let n : i64 = xs[0]; b.data = new i64[1]; }
fn mid(mut b : Box, xs : i64[]) : void { read(mut b, xs); }
fn top(mut b : Box, xs : i64[]) : void { mid(mut b, xs); }";
    assert!(!keeps_param(source, "top", 1));
}

#[test]
fn test_store_away_a_copy_made_into_a_local_then_stored_is_kept() {
    let source = "fn keep(mut b : Box, xs : i64[]) : void { let t : i64[] = xs; b.data = t; }";
    assert!(keeps_param(source, "keep", 1));
}

#[test]
fn test_store_away_an_element_copied_out_of_an_array_is_not_kept() {
    let source =
        "fn keep(mut b : Box, xs : i64[]) : void { let n : i64 = xs[0]; b.data = new i64[1]; }";
    assert!(!keeps_param(source, "keep", 1));
}

#[test]
fn test_capture_an_array_returned_whole_is_captured_and_the_other_is_not() {
    let source = "fn pick(xs : i64[], ys : i64[]) : i64[] { return ys; }";
    let channels = channels_of(source, "pick");
    assert_eq!(
        channels.get(&ParamId::new(1)),
        Some(&CaptureChannel::Returned)
    );
    assert!(!channels.contains_key(&ParamId::new(0)));
}

#[test]
fn test_capture_an_element_of_an_array_returned_is_not_captured() {
    let source = "fn pick(xs : i64[], ys : i64[]) : i64 { return ys[0]; }";
    assert!(channels_of(source, "pick").is_empty());
}

#[test]
fn test_capture_an_array_stored_into_a_field_leaves_by_the_store() {
    let source = "fn keep(mut b : Box, own xs : i64[]) : void { b.data = xs; }";
    let channels = channels_of(source, "keep");
    assert_eq!(
        channels.get(&ParamId::new(1)),
        Some(&CaptureChannel::StoredAway)
    );
}

#[test]
fn test_capture_an_array_read_and_never_stored_leaves_by_no_channel() {
    let source =
        "fn keep(mut b : Box, xs : i64[]) : void { let n : i64 = xs[0]; b.data = new i64[1]; }";
    assert!(!channels_of(source, "keep").contains_key(&ParamId::new(1)));
}
