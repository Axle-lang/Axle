//! `verify()`-backed tests for the IR-assembly kernel.
//!
//! Each test builds a tiny function through [`FnBuilder`](crate::ir::FnBuilder)
//! / [`Diamond`](crate::diamond::Diamond) and asserts the module passes
//! `module.verify()` — the only check that catches invalid-but-linkable
//! IR (an empty φ, a fallthrough into an unterminated block, a φ with a
//! wrong predecessor). Split by concern: [`diamond`] (the φ-seal, the
//! kernel's highest-risk path), [`builder_core`] (guards + downcasts),
//! [`ops_coverage`] (every emitting op builds valid IR).
//!
//! The refusal suites carry the rest of the guarded surface, one file per
//! concern: [`terminators`] (one refusal per terminator-emitting op),
//! [`phi`] (both φ forms' well-formedness), [`downcasts`] (each `expect_*`
//! against every value kind), [`gep`] (the `unsafe` pointer-arithmetic
//! family), [`overflow`] (the `{ iN, i1 }` intrinsic shape), [`casts`]
//! (the sign-flagged width cast), [`vector`] (the SIMD surface),
//! [`mulhi`] (the magic-division primitive, checked against an `i128`
//! reference), [`link`] (module folding and its buffer contract),
//! [`fat_ptr`], [`layout`], [`globals`]. [`position`] pins the
//! insertion-point contract by asserting instruction *order*, the half a
//! `verify()` cannot see. [`emission_text`] reads the printed text itself:
//! what it states (`align`, `!range`), and that two emissions of one sequence
//! are one text.
//!
//! Two suites attack the ops whose failure mode is *valid* IR that does
//! the wrong thing, so they assert the emitted opcode or the instruction's
//! parent block rather than the verifier's verdict: [`arith_ops`] pins each
//! signedness pair (`sdiv`/`udiv`, `ashr`/`lshr`, `sitofp`/`uitofp`) to the
//! instruction it names and sweeps the width guards past their ceiling, and
//! [`ops_gaps`] pins the alignment a load states, the overlap-tolerant
//! `memmove`, the aggregate field indices, and the entry-block call
//! placement.
//!
//! The property suites pin a law rather than a shape: [`abi64`] (an
//! encoding and its decoding are inverses), [`int_flags`] (the requested
//! no-wrap flags, and only those, reach the emitted `add`), [`distinct_md`]
//! (equal properties still yield two identities), [`sizes`] (the ABI
//! measures come out `i64` and a size is not an alignment), [`attr_plan`]
//! (each attribute lands at the position the plan names), [`scoped_cache`]
//! (an invalidation empties exactly the scopes it claims), [`ir_module`] (the
//! module carrier itself: the erase door, linkage, flag idempotence).
//!
//! The rest pin one door each, named for it (`cond` and `instruction_of`
//! likewise): the regions ([`cond_branch`],
//! [`cond_guard`], [`null_guard`], [`counted_loop`], [`fast_path`],
//! [`guard_split`], [`tag_switch`], [`synth_fn`]), addresses and their proofs
//! ([`addr`], [`addr_guards`], [`window`], [`assume_range`],
//! [`proven_alignment`]), calls and constants ([`call_args`], [`checked_alloc`],
//! [`consts_and_types`], [`arith_widths`], [`atomics_coverage`], [`fp_flags`]),
//! annotation ([`attr_plan_builders`], [`md_builder`]), and the module-level
//! machinery ([`link_needed`], [`passes`], [`target`], [`identity`]).
//!
//! Three suites are folders, one file per door family, with the fixtures the
//! family shares at their root: [`repr_and_values`] (representations, values,
//! minted constants, word accesses), [`bounds_and_memory`] (the guard and its
//! evidence, typed addresses, bulk memory, blocks, signatures) and
//! [`annotation_doors`] (metadata, attributes, vector variants, the one- and
//! two-armed regions).

use axle_common::IntBits;

use crate::calls::FnParams;
use crate::ir::{Builder, Context, Function, Instruction};
use crate::module::Module;

/// Assert the module is valid IR, printing it on failure.
macro_rules! assert_valid {
    ($module:expr) => {
        assert!(
            $module.verify().is_ok(),
            "module.verify() rejected the IR:\n{}",
            $module.ir_text()
        );
    };
}

mod abi64;
mod addr;
mod addr_guards;
mod annotation_doors;
mod arith_ops;
mod arith_widths;
mod assume_range;
mod atomics_coverage;
mod attr_plan;
mod attr_plan_builders;
mod attr_plan_range;
mod block_shapes;
mod bounds_and_memory;
mod builder_core;
mod call_args;
mod casts;
mod checked_alloc;
mod cond;
mod cond_branch;
mod cond_guard;
mod consts_and_types;
mod counted_loop;
mod diamond;
mod distinct_md;
mod downcasts;
mod emission_text;
mod fast_path;
mod fat_ptr;
mod folded_arithmetic;
mod fp_flags;
mod gep;
mod globals;
mod guard_chain;
mod guard_split;
mod identity;
mod instruction_of;
mod int_flags;
mod ir_module;
mod layout;
mod link;
mod link_needed;
mod loop_skeleton;
mod md_builder;
mod mulhi;
mod null_guard;
mod operand_refusals;
mod ops_coverage;
mod ops_gaps;
mod overflow;
mod passes;
mod phi;
mod position;
mod proven_alignment;
mod scoped_cache;
mod sizes;
mod synth_fn;
mod tag_switch;
mod target;
mod terminators;
mod unwind;
mod vector;
mod window;

mod attr_and_metadata_edges;
mod dense_and_scoped_edges;
mod global_name_collisions;
mod refusal_changes_nothing;
mod region_edges;
mod repr_and_values;

/// The opcode `inst` was emitted as, read off its printed form.
///
/// Read from the text rather than from LLVM's opcode enum because the enum is
/// a dependency's vocabulary the kernel does not publish, and the printed
/// opcode is the same fact — `sext` against `zext` is exactly what a
/// signedness flag reaching the instruction looks like.
fn opcode_of(inst: Instruction<'_>) -> String {
    let text = inst.text();
    let mut words = text.split_whitespace().skip_while(|w| *w != "=").skip(1);
    words
        .next()
        .or_else(|| text.split_whitespace().next())
        .unwrap_or("")
        .to_string()
}

/// Whether `inst` is the two-edged branch a `!prof` weight profile attaches
/// to. An unconditional `br` prints its single destination and no condition.
fn is_conditional_branch(inst: Instruction<'_>) -> bool {
    let text = inst.text();
    text.split_whitespace().next() == Some("br") && text.contains(" i1 ")
}

/// A `fn f(i64) -> i64` with the builder positioned at a fresh `entry` block —
/// the scaffolding every test in this module would otherwise repeat.
fn i64_fn_fixture(ctx: &Context) -> (Module<'_>, Builder<'_>, Function<'_>) {
    let module = ctx.open_module("t");
    let builder = ctx.open_builder();
    let i64t = ctx.types().int(IntBits::B64);
    let f = module.declare_function("f", FnParams::new().and(i64t).fn_type(i64t), None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    (module, builder, f)
}
