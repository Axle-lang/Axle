//! IR guard: the owned children of a spliced container that the arena takes are
//! bump-allocated beside it, and a container that leaves the frame keeps both on
//! the allocator.
//!
//! The placement does not survive in a program's output. A child on the allocator
//! and a child in the arena read the same and exit with the same code, so the
//! samples beside this guard cannot tell them apart; the difference is an
//! allocator round trip per child, and a destructor registered with the rewind
//! that frees the child a second time if it ever lands in a block of the arena.
//! The guard reads the module codegen emitted.
//!
//! The control half is the non-vacuity half: a container that is returned must
//! reach the allocator and carry no arena value, or a compiler that stopped
//! calling `malloc` everywhere would pass the first test.

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{call_needle, function_body, raw_ir_at};

/// The sample whose containers outlive their iteration but not their frame.
const SPLICED: &str = "tests/samples/compile_pass/memory/arena_spliced_container_children.axle";

/// The sample whose container is returned to its caller.
const RETURNED: &str =
    "tests/samples/compile_pass/memory/arena_spliced_container_children_returned.axle";

/// The allocator entries a child placed in the arena must never reach.
const ALLOCATOR_CALLS: [&str; 5] = [
    symbol::MALLOC,
    symbol::CALLOC,
    symbol::FREE,
    symbol::HUGE_ALLOC,
    symbol::HUGE_FREE,
];

/// `true` when `body` calls `callee`, the `declare` of it elsewhere in the module
/// not being a site.
fn calls(body: &str, callee: &str) -> bool {
    body.lines()
        .any(|line| line.contains("call ") && line.contains(&call_needle(callee)))
}

/// `true` when `body` computes any `arena.*` value.
fn uses_the_arena(body: &str) -> bool {
    body.lines()
        .any(|line| line.trim_start().starts_with("%arena."))
}

/// The containers and their children are all bump allocations: the function
/// calls no allocator entry, registers no finalizer for a destructor that would
/// free what the rewind reclaims, and still computes arena values — without which
/// the absences above would prove nothing.
#[test]
fn test_spliced_container_children_are_bumped_and_reach_no_allocator() {
    let ir = raw_ir_at(SPLICED, OptLevel::O0);
    let body = function_body(&ir, "gather");
    assert!(
        uses_the_arena(body),
        "the sample's containers outlive their iteration, which is an arena bump:\n{body}"
    );
    for callee in ALLOCATOR_CALLS {
        assert!(
            !calls(body, callee),
            "a child of a spliced arena container must be bumped, but `gather` calls \
             `{callee}`:\n{body}"
        );
    }
    assert!(
        !calls(body, symbol::ARENA_PUSH_FINALIZER),
        "a container whose children share its tier registers no destructor:\n{body}"
    );
}

/// A returned container is built by the allocator, children included: an arena
/// block returned to the caller would dangle past the rewind.
#[test]
fn test_returned_spliced_container_keeps_its_children_on_the_allocator() {
    let ir = raw_ir_at(RETURNED, OptLevel::O0);
    let body = function_body(&ir, "build");
    assert!(
        calls(body, symbol::MALLOC) || calls(body, symbol::CALLOC),
        "a container that leaves the frame is allocated by the allocator:\n{body}"
    );
    assert!(
        !uses_the_arena(body),
        "nothing a returned container holds may be an arena value:\n{body}"
    );
}
