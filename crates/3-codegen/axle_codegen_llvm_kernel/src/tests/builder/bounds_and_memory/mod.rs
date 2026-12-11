//! The guard, memory and block doors at their edges: what an index proof is
//! allowed to claim, the shape of the abort path a guard emits, the alignment
//! each bulk-memory and unaligned access states, the typed refusals of the
//! address doors, the block and terminator ops, and the signature builders.
//!
//! Every assertion reads structure (the opcode, the block an instruction sits
//! in, an operand order, an alignment attribute) or the refusal value itself,
//! never an SSA register name: a guard that branched the wrong way or an
//! alignment promise taken from the wrong operand is valid IR, and only the
//! structure tells it apart. A refusal must also change nothing, so the
//! refusal tests compare the module text or the block count before and after.

use axle_common::IntBits;

use super::mem::addr::GUARD_LABELS;
use crate::annotate::{ProvenAlignment, MAX_CLAIMABLE_ALIGN};
use crate::bounds::{GuardAbort, InBounds, ProofOrigin, SplitLabels};
use crate::builder::{PHI_DUPLICATE_PRED, PHI_TYPE_MISMATCH, TERMINATED_INSTRUCTION};
use crate::calls::{abi_fn_type, nth_param, AbiParam, AbiReturn, CallArgs, FnParams, ShapedReturn};
use crate::compare::{IntCmp, OrderRel};
use crate::ir::{Block, Cond, Context, FnBuilder, Function, Instruction, Int, IrError, Value};
use crate::module::Module;
use crate::tests::{i64_fn_fixture, opcode_of};
use crate::types::{array_type_of, FloatBits, Packing, Repr};
use crate::widths::SignFill;

/// The length every index guard in this suite compares against.
const LENGTH: u64 = 4;
/// The last index [`LENGTH`] covers.
const LAST_INDEX: u64 = LENGTH - 1;
/// An index past [`LENGTH`], so its unsigned compare folds to constant true.
const PAST_END_INDEX: u64 = 9;
/// The value the store and constant tests write.
const STORED_WORD: u64 = 7;
/// What an `i8` holding all ones reads as when zero-extended.
const BYTE_ALL_ONES_UNSIGNED: u64 = 255;
/// Lanes of the vector the unaligned-load test reads.
const LANE_COUNT: u32 = 4;
/// Bytes the bulk-memory tests move.
const BULK_BYTES: u64 = 8;
/// Alignment the bulk tests claim for the destination.
const DEST_ALIGN: u32 = 8;
/// Alignment the bulk tests claim for the source; different from
/// [`DEST_ALIGN`] so a swapped pair is visible in the text.
const SRC_ALIGN: u32 = 2;
/// An alignment past what any allocator returns, so the claim is capped.
const OVER_CEILING_ALIGN: u32 = 64;
/// An alignment LLVM has no encoding for.
const NOT_A_POWER_OF_TWO: u32 = 3;
/// The alignment the set-alignment tests state on an instruction.
const STATED_ALIGN: u32 = 8;

/// The wording of the refusals matched by text, as the doors raise them.
const STORE_AT_TYPE: &str = "store_at: the value is not what the address holds";
const STRUCT_GEP_POINTEE: &str = "struct_gep: the pointee is not a struct";
const STRUCT_GEP_INDEX: &str = "struct_gep: the struct declares no field at that index";
const LOAD_INT_REFUSED: &str = "load_int_at: the address does not hold an integer";
const LOAD_PTR_REFUSED: &str = "load_ptr_at: the address does not hold a pointer";
const NO_FUNCTION_POSITIONED: &str = "no enclosing function is positioned";
const NO_ENTRY_BLOCK: &str = "the function has no entry block";
const NTH_PARAM_PAST_END: &str = "nth_param: the function has no parameter at that index";
const ARRAY_COUNT_PAST_U32: &str = "array_type_of: the element count exceeds LLVM's u32 bound";

/// The names the guard-split tests open their two blocks under.
const SPLIT: SplitLabels<'static> = SplitLabels {
    abort_block: "guard.abort",
    ok_block: "guard.ok",
};

/// Hand-written IR with one function that has exception-handling pads and a
/// personality, and one that has neither.
const EH_IR: &str = r"
declare i32 @__gxx_personality_v0(...)
declare void @may_throw()
define void @with_pad() personality ptr @__gxx_personality_v0 {
entry:
  invoke void @may_throw() to label %done unwind label %pad
done:
  ret void
pad:
  %caught = landingpad { ptr, i32 } cleanup
  resume { ptr, i32 } %caught
}
define void @plain() {
entry:
  ret void
}
";

/// The fixture's `i64` parameter as an integer operand.
fn i64_param(f: Function<'_>) -> Int<'_> {
    f.param(0)
        .and_then(Value::as_int)
        .expect("the fixture takes one i64")
}

/// A runtime `x < 0` condition over the fixture's parameter, which never folds.
fn negative<'ctx>(fb: &FnBuilder<'ctx, '_>, f: Function<'ctx>, label: &str) -> Cond<'ctx> {
    let zero = fb.types().int(IntBits::B64).const_zero();
    fb.int_compare(IntCmp::signed(OrderRel::Lt), i64_param(f), zero, label)
        .expect("comparing two i64 values builds")
}

/// A `void abort(i64, i64)` declaration — the index and the length.
fn two_word_abort<'ctx>(ctx: &'ctx Context, module: &Module<'ctx>) -> Function<'ctx> {
    let word = ctx.types().int(IntBits::B64);
    let signature = FnParams::new()
        .and(word)
        .and(word)
        .fn_type_void(ctx.types());
    module.declare_function("abort", signature, None)
}

/// The block of `function` printed under `name`.
fn block_named<'ctx>(function: Function<'ctx>, name: &str) -> Block<'ctx> {
    function
        .blocks()
        .find(|block| block.name() == name)
        .expect("the door appended a block under that label")
}

/// `block`'s instructions in order.
fn block_instructions<'ctx>(block: Block<'ctx>) -> Vec<Instruction<'ctx>> {
    let mut found = Vec::new();
    let mut cursor = block.first_instruction();
    while let Some(instruction) = cursor {
        found.push(instruction);
        cursor = instruction.next();
    }
    found
}

/// Unpack a shape refusal, failing the test on any other kind.
fn shape(refusal: IrError) -> (&'static str, Option<String>) {
    match refusal {
        IrError::Shape { invariant, detail } => (invariant, detail),
        IrError::IllegalArgument { what, .. } => {
            panic!("expected a shape refusal, got an illegal argument: {what}")
        }
        IrError::Builder(message) => panic!("expected a shape refusal, LLVM said: {message}"),
    }
}

/// Unpack an illegal-argument refusal, failing the test on any other kind.
fn illegal_argument(refusal: IrError) -> (&'static str, String) {
    match refusal {
        IrError::IllegalArgument { what, got } => (what, got),
        IrError::Shape { invariant, .. } => {
            panic!("expected an illegal argument, got a shape refusal: {invariant}")
        }
        IrError::Builder(message) => {
            panic!("expected an illegal argument, LLVM said: {message}")
        }
    }
}

mod blocks_and_terminators;
mod bulk_memory;
mod guard_abort;
mod guard_skeleton;
mod in_bounds_evidence;
mod instructions;
mod signatures;
mod strings_and_null;
mod typed_addresses;
mod unaligned_access;
