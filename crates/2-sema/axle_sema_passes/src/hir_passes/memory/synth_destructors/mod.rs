//! Gives every type that owns something the destructor that releases it.
//!
//! ```text
//!  strings, shared slots ─► field_payloads     what each field owns of what it holds
//!                                │ stamped
//!                                ▼
//!                           TeardownSet        which types end with a destructor
//!                                │
//!                                ▼
//!                         PlannedTeardowns     what each one does       (reads the program)
//!                                │
//!                                ▼
//!                           write_into         the functions and tails  (writes it)
//!                                │
//!                                ▼
//!                              stamp           who wrote it, and whether it does anything
//! ```
//!
//! `drop_insertion` releases locals, never the fields of an object: without a destructor a
//! class that holds a `T[]` and declares no `drop()` leaks it.
//!
//! | The type | Gets |
//! |---|---|
//! | declares `drop()` | a tail after its body ([`explicit_tail`]) |
//! | owns a field and declares none | a whole destructor ([`plan`]) |
//! | is the base of a class with more to release | a function that asks the object which it is ([`runtime_class`]) |
//!
//! A destructor releases the fields of its own class only, then calls the one of its nearest
//! ancestor on the same object. An enum field is released as a candidate, which
//! `drop_insertion` takes back when a second holder is found ([`enum_teardown`]).
//!
//! Entry: AST→HIR is complete and the naming table is frozen; a function appended here takes
//! the next id, so none already handed out moves. Exit: every destructor is on the program,
//! before the escape, arena and drop passes read which types have one.
//!
//! The design is in `docs/internal/memory/runtime/synthesised-destructors.md`.

use axle_hir::program::HirProgram;

use crate::hir_analyses::ffi_string_ownership::OwnedStringFacts;

mod class_crates;
pub(crate) mod enum_teardown;
mod explicit_tail;
pub(crate) mod field_cleanup;
pub(crate) mod field_payloads;
pub(crate) mod field_teardown;
pub(crate) mod owned_string_fields;
mod plan;
mod planned;
mod runtime_class;
pub(crate) mod shared_slots;
mod stamp;
mod teardown_set;

use planned::PlannedTeardowns;
use teardown_set::TeardownSet;

/// Give `program` the destructors it is owed.
pub(crate) fn run(program: &mut HirProgram) {
    let strings = OwnedStringFacts::build(program);

    let payloads = field_payloads::decide(program, &strings);
    let teardowns = TeardownSet::of(program, &payloads.owned_strings);
    program.set_field_payloads(payloads);

    let planned = PlannedTeardowns::of(program, &teardowns, strings.ownership());
    let synthesised = planned.synthesised();
    planned.write_into(program);

    stamp::stamp_dtor_origins(program, &synthesised);
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
