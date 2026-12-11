//! IR guard: a `new T[k]` buffer that never leaves its frame is a slot in
//! that frame, not an allocation.
//!
//! The placement does not survive in a program's output. A buffer that went to
//! the heap and one that stayed in the frame fill and sum to the same number and
//! exit with the same code, so the sample beside this guard cannot tell them
//! apart; the difference is one allocator round trip per call. The guard reads
//! the module codegen emitted for the allocator call and the slot, and the
//! optimised module for the call surviving the pipeline.
//!
//! The escaping twins are the non-vacuity half: a frame-resident buffer that was
//! handed to an `own` parameter, handed back, freed by hand or re-bound would be a dangling pointer
//! or a `free` of a stack address, so each must still reach the allocator. A
//! guard that only looked at the confined functions would pass on a compiler
//! that stopped calling `malloc` everywhere.

use axle_codegen::OptLevel;

use axle_common::abi::symbol;

use axle_codegen_lowering::labels;

use super::support::{call_needle, function_body, ir_at, raw_ir_at};

const SAMPLE: &str = "tests/samples/compile_pass/memory/\
     new_array_buffer_confined_to_its_frame_lives_in_the_frame.axle";

/// The functions whose buffer only the frame reaches.
/// `lent_to_a_reader` passes its buffer to a callee that only reads it.
const CONFINED: [&str; 3] = ["indexed_sum", "indexed_per_round", "lent_to_a_reader"];

/// The functions that keep the buffer on the heap, one reason each.
const ESCAPING: [&str; 4] = ["handed_on", "handed_back", "freed_by_hand", "rebound"];

/// `true` when `body` calls `callee`, the `declare` of it elsewhere in the module
/// not being a site.
fn calls(body: &str, callee: &str) -> bool {
    body.lines()
        .any(|line| line.contains("call ") && line.contains(&call_needle(callee)))
}

/// `true` when `body` reserves the frame slot of a `new T[k]` buffer.
fn reserves_the_frame_slot(body: &str) -> bool {
    body.lines()
        .any(|line| line.contains(labels::LL_FRAME_ARRAY_REGION) && line.contains(" = alloca "))
}

#[test]
fn test_frame_buffer_confined_function_reserves_a_slot_and_calls_no_allocator() {
    let ir = raw_ir_at(SAMPLE, OptLevel::O3);
    for name in CONFINED {
        let body = function_body(&ir, name);
        assert!(
            reserves_the_frame_slot(body),
            "`{name}` holds a frame-confined buffer, which is an entry-block slot:\n{body}"
        );
        for allocator in [symbol::MALLOC, symbol::CALLOC, symbol::HUGE_ALLOC] {
            assert!(
                !calls(body, allocator),
                "`{name}` allocates a buffer the frame already holds through `{allocator}`:\n{body}"
            );
        }
        for release in [symbol::FREE, symbol::HUGE_FREE] {
            assert!(
                !calls(body, release),
                "`{name}` releases a buffer the frame reclaims through `{release}`:\n{body}"
            );
        }
    }
}

#[test]
fn test_frame_buffer_escaping_twin_keeps_its_allocation() {
    let ir = raw_ir_at(SAMPLE, OptLevel::O3);
    for name in ESCAPING {
        let body = function_body(&ir, name);
        assert!(
            calls(body, symbol::MALLOC) || calls(body, symbol::CALLOC),
            "`{name}` hands its buffer to a name that outlives the frame, so it stays on the heap:\n{body}"
        );
        assert!(
            !reserves_the_frame_slot(body),
            "`{name}` must not place an escaping buffer in the frame:\n{body}"
        );
    }
}

#[test]
fn test_frame_buffer_confined_function_has_no_allocator_call_after_the_pipeline() {
    let ir = ir_at(SAMPLE, OptLevel::O3);
    for name in CONFINED {
        let body = function_body(&ir, name);
        for callee in [
            symbol::MALLOC,
            symbol::CALLOC,
            symbol::FREE,
            symbol::HUGE_FREE,
        ] {
            assert!(
                !calls(body, callee),
                "`{name}` still calls `{callee}` at -O3:\n{body}"
            );
        }
    }
}
