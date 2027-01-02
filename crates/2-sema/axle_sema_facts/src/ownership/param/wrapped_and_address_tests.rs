//! Twins over what a parameter is carried away by when it is wrapped: a super
//! call, a trait slot, a tuple, an enum. Also the address taken beside another
//! parameter, which keeps nothing of that parameter, against the address of the
//! parameter itself, which is captured. Each pair is one program with one fact
//! changed.

use std::collections::HashMap;

use axle_hir_core::ids::ParamId;

use crate::call::trait_rows::TraitRows;
use crate::ownership::param::capture::{capture_channels, CaptureChannel};
use crate::test_support::analyze_code;

use super::keep::Keep;
use super::store_away::build;

/// What the function named `function` keeps of each of its parameters, the
/// receiver of a constructor first.
fn keeps_of(source: &str, function: &str) -> Vec<Keep> {
    let program = analyze_code(source).unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
    let index = program
        .functions
        .iter()
        .position(|f| f.name == function)
        .expect("the fixture declares it");
    build(&program, &TraitRows::of(&program))[index].clone()
}

/// The channel each captured parameter of `function` left its body by.
fn channels_of(source: &str, function: &str) -> HashMap<ParamId, CaptureChannel> {
    let program = analyze_code(source).unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
    let f = program
        .functions
        .iter()
        .find(|f| f.name == function)
        .expect("the fixture declares it");
    capture_channels(&f.body, None)
}

#[test]
fn test_capture_the_address_of_the_parameter_itself_is_captured() {
    let source = "fn note(own xs : i64[]) : i64 { unsafe { let at = &xs; } return 0; }";
    let channels = channels_of(source, "note");
    assert_eq!(
        channels.get(&ParamId::new(0)),
        Some(&CaptureChannel::AddressTaken)
    );
}

#[test]
fn test_capture_the_address_of_another_parameter_keeps_nothing_of_this_one() {
    let source = "fn note(xs : i64[], ys : i64[]) : i64 { unsafe { let at = &ys; } return 0; }";
    let channels = channels_of(source, "note");
    assert!(!channels.contains_key(&ParamId::new(0)));
    assert_eq!(
        channels.get(&ParamId::new(1)),
        Some(&CaptureChannel::AddressTaken)
    );
}

#[test]
fn test_store_away_an_array_handed_to_a_super_call_is_kept_by_the_derived_constructor() {
    let source = "class Base { pub data : i64[]; Base(xs : i64[], n : i64) { self.data = xs; } }
class Mid extends Base { Mid(xs : i64[], n : i64) { super(xs, n); } }
fn main() : i32 { return 0; }";
    let kept = keeps_of(source, "Mid::__ctor");
    assert!(kept[1].retains());
    assert!(!kept[2].retains());
}

#[test]
fn test_store_away_an_array_the_base_constructor_only_reads_is_not_kept_by_the_derived_one() {
    let source = "class Base { pub data : i64[]; Base(xs : i64[], n : i64) { self.data = new i64[1]; let k : i64 = xs[0]; } }
class Mid extends Base { Mid(xs : i64[], n : i64) { super(xs, n); } }
fn main() : i32 { return 0; }";
    assert!(!keeps_of(source, "Mid::__ctor")[1].retains());
}

#[test]
fn test_store_away_an_array_handed_to_a_trait_slot_with_a_keeping_body_is_kept() {
    let source = "trait Sink { fn take(mut self, xs : i64[]); }
class Keeper : Sink { data : i64[]; Keeper() { self.data = new i64[1]; } fn take(mut self, xs : i64[]) { self.data = xs; } }
fn mid(mut s : Sink, xs : i64[]) { s.take(xs); }
fn main() : i32 { return 0; }";
    assert!(keeps_of(source, "mid")[1].retains());
}

#[test]
fn test_store_away_an_array_handed_to_a_trait_slot_with_a_reading_body_is_not_kept() {
    let source = "trait Sink { fn take(mut self, xs : i64[]); }
class Reader : Sink { data : i64[]; Reader() { self.data = new i64[1]; } fn take(mut self, xs : i64[]) { let k : i64 = xs[0]; } }
fn mid(mut s : Sink, xs : i64[]) { s.take(xs); }
fn main() : i32 { return 0; }";
    assert!(!keeps_of(source, "mid")[1].retains());
}

#[test]
fn test_store_away_an_array_parked_in_a_tuple_field_is_kept() {
    let source =
        "class Holder { pub pair : (i64[], i32); Holder() { self.pair = (new i64[1], 0); } }
fn keep(mut h : Holder, xs : i64[]) : void { h.pair = (xs, 1); }
fn main() : i32 { return 0; }";
    assert!(keeps_of(source, "keep")[1].retains());
}

#[test]
fn test_store_away_an_array_read_into_a_tuple_field_is_not_kept() {
    let source =
        "class Holder { pub pair : (i64[], i32); Holder() { self.pair = (new i64[1], 0); } }
fn keep(mut h : Holder, xs : i64[]) : void { let k : i32 = xs[0] as i32; h.pair = (new i64[1], k); }
fn main() : i32 { return 0; }";
    assert!(!keeps_of(source, "keep")[1].retains());
}

#[test]
fn test_store_away_an_array_parked_in_an_enum_payload_is_kept() {
    let source = "enum Slot { Empty, Full(i64[]) }
class Holder { pub slot : Slot; Holder() { self.slot = Slot::Empty; } }
fn keep(mut h : Holder, xs : i64[]) : void { h.slot = Slot::Full(xs); }
fn main() : i32 { return 0; }";
    assert!(keeps_of(source, "keep")[1].retains());
}

#[test]
fn test_store_away_an_array_read_before_an_empty_enum_is_stored_is_not_kept() {
    let source = "enum Slot { Empty, Full(i64[]) }
class Holder { pub slot : Slot; Holder() { self.slot = Slot::Empty; } }
fn keep(mut h : Holder, xs : i64[]) : void { let k : i64 = xs[0]; h.slot = Slot::Empty; }
fn main() : i32 { return 0; }";
    assert!(!keeps_of(source, "keep")[1].retains());
}
