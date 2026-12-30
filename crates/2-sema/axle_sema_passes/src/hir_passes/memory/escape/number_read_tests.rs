//! A read that yields only numbers leaves its container in the frame, whatever the
//! type is called: a number, an `enum` without a payload, a struct of plain data.

use super::tests::{tiers, HEAP, STACK};
use crate::tests::{analyze_code, user_fn};

const READS: &str = "\
enum Fault { None, Low }
enum Held { Empty, Full(string) }
struct Point { x : i32; y : i32; }
struct Label { text : string; rank : i32; }
class Sensor {
    pub fault : Fault = Fault::None;
    pub faults : Fault[2];
    pub at : Point;
    pub label : Label;
    pub held : Held = Held::Empty;
    Sensor(n : i32) {
        self.at = Point { x: n, y: n };
        self.label = Label { text: \"n${n}\", rank: n };
        self.faults = [Fault::None, Fault::Low];
    }
}
";

/// The tiers of the allocations of `scenario`, declared by `function` over [`READS`].
fn tiers_in(function: &str) -> Vec<&'static str> {
    let source = format!("{READS}{function}\nfn main() : i32 {{ return 0; }}\n");
    let program = analyze_code(&source).expect("the fixture compiles");
    tiers(user_fn(&program, "scenario"))
}

#[test]
fn test_escape_a_returned_payloadless_enum_leaves_its_object_in_the_frame() {
    let body = "fn scenario() : Fault { let s = new Sensor(1); return s.fault; }";
    assert_eq!(tiers_in(body), vec![STACK]);
}

#[test]
fn test_escape_an_enum_read_as_a_number_leaves_its_object_in_the_frame() {
    let body = "fn scenario() : i32 { let s = new Sensor(1); return s.fault as i32; }";
    assert_eq!(tiers_in(body), vec![STACK]);
}

/// The name holds the number, not the object it was read from.
#[test]
fn test_escape_an_enum_read_into_a_name_leaves_its_object_in_the_frame() {
    let declared = "fn scenario() : Fault { let s = new Sensor(1); let f = s.fault; return f; }";
    let stored = "fn scenario() : Fault {
    let s = new Sensor(1);
    var f = Fault::Low;
    f = s.fault;
    return f;
}";
    assert_eq!(tiers_in(declared), vec![STACK]);
    assert_eq!(tiers_in(stored), vec![STACK]);
}

/// One step deeper: an element of an array the object holds.
#[test]
fn test_escape_an_enum_read_from_a_slot_leaves_its_object_in_the_frame() {
    let body = "fn scenario() : Fault { let s = new Sensor(1); return s.faults[1]; }";
    assert_eq!(tiers_in(body), vec![STACK]);
}

#[test]
fn test_escape_a_returned_struct_of_numbers_leaves_its_object_in_the_frame() {
    let body = "fn scenario() : Point { let s = new Sensor(1); return s.at; }";
    assert_eq!(tiers_in(body), vec![STACK]);
}

/// A string in the value names a buffer the object frees: the object leaves with it.
#[test]
fn test_escape_a_returned_value_holding_a_string_keeps_its_object_off_the_stack() {
    let of_struct = "fn scenario() : Label { let s = new Sensor(1); return s.label; }";
    let of_enum = "fn scenario() : Held { let s = new Sensor(1); return s.held; }";
    assert_eq!(tiers_in(of_struct), vec![HEAP]);
    assert_eq!(tiers_in(of_enum), vec![HEAP]);
}
