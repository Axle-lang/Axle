//! `super(...)` is a call whose receiver is not written down, and the ABI
//! attributes on that receiver must know it.
//!
//! Its companion is the hand-built unit test in
//! [`hir_shared::param_capture`](crate::hir_shared::param_capture) and the
//! end-to-end sample `compile_pass/optimize/super_call_writes_through_self`.
//! The unit test proves the walk agrees with a model of sema; this one compiles
//! source, so the two together say the attribute is both right and reached; and
//! the sample runs the binary, which is the only half that shows what a wrong
//! `readonly` costs.

use super::analyze_code;
use axle_hir::{HirFunction, HirProgram};

/// The receiver's stamped `(readonly, nocapture)` for the named function.
fn receiver_attrs(program: &HirProgram, name: &str) -> (bool, bool) {
    let f: &HirFunction = program
        .functions
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no function named {name}"));
    let recv = f
        .receiver_param()
        .unwrap_or_else(|| panic!("{name} has no receiver parameter"));
    let p = f
        .params
        .iter()
        .find(|p| p.id == recv)
        .unwrap_or_else(|| panic!("{name}'s receiver id is not among its parameters"));
    (p.abi_attrs.readonly, p.abi_attrs.nocapture)
}

/// A constructor that delegates and stores nothing of its own writes through
/// `self` all the same — the base constructor does it.
///
/// The body contains no occurrence of `self` at all: `HirSuperCall` carries the
/// arguments only. A `readonly` here is permission for `-O2` to answer a later
/// read of the base's field with the zero-initialiser, which is what it did.
#[test]
fn test_param_ref_attrs_super_only_ctor_receiver_is_not_readonly() {
    let program = analyze_code(
        "class Base { tag : i64; constructor(tag : i64) { self.tag = tag; } }\n\
         class Mid : Base { mark : i64; constructor(tag : i64) { super(tag); } }\n",
    )
    .expect("the fixture compiles");

    let (readonly, nocapture) = receiver_attrs(&program, "Mid::__ctor");
    assert!(
        !readonly,
        "the base constructor writes `tag` through this pointer"
    );
    assert!(
        !nocapture,
        "the pointer is handed to a callee, which is what `nocapture` denies"
    );
}

/// The other half of the same claim: a constructor that writes the field
/// *itself* is not readonly either, and one that does neither still is.
///
/// Without this pair the first test cannot separate "reads the super call" from
/// "never stamps a constructor readonly".
#[test]
fn test_param_ref_attrs_stamps_a_receiver_that_only_reads() {
    let program = analyze_code(
        "class Base { tag : i64; constructor(tag : i64) { self.tag = tag; } }\n\
         class Peek { v : i64; constructor(v : i64) { self.v = v; } fn get(self) : i64 { return self.v; } }\n",
    )
    .expect("the fixture compiles");

    let (writes, _) = receiver_attrs(&program, "Base::__ctor");
    assert!(
        !writes,
        "a constructor storing its own field is not readonly"
    );

    let (reads_only, nocapture) = receiver_attrs(&program, "Peek.get");
    assert!(
        reads_only,
        "a method that only loads through `self` keeps its `readonly`"
    );
    assert!(
        nocapture,
        "and keeps its `nocapture` — nothing hands the pointer anywhere"
    );
}
