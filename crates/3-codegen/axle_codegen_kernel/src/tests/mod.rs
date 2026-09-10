//! `verify()`-backed tests for the IR-assembly kernel.
//!
//! Each test builds a tiny function through [`FnBuilder`](crate::ir::FnBuilder)
//! / [`Diamond`](crate::regions::Diamond) and asserts the module passes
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
//! `verify()` cannot see.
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
//! (an invalidation empties exactly the scopes it claims).

use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::values::FunctionValue;

/// Assert the module is valid IR, printing it on failure.
macro_rules! assert_valid {
    ($module:expr) => {
        assert!(
            $module.verify().is_ok(),
            "module.verify() rejected the IR:\n{}",
            $module.print_to_string().to_string()
        );
    };
}

mod abi64;
mod addr;
mod arith_ops;
mod attr_plan;
mod builder_core;
mod call_args;
mod casts;
mod cond;
mod cond_branch;
mod consts_and_types;
mod counted_loop;
mod diamond;
mod distinct_md;
mod downcasts;
mod fast_path;
mod fat_ptr;
mod fp_flags;
mod gep;
mod globals;
mod guard_split;
mod identity;
mod instruction_of;
mod int_flags;
mod layout;
mod link;
mod md_builder;
mod mulhi;
mod ops_coverage;
mod ops_gaps;
mod overflow;
mod passes;
mod phi;
mod position;
mod scoped_cache;
mod sizes;
mod synth_fn;
mod tag_switch;
mod target;
mod terminators;
mod vector;
mod window;

/// A `fn f(i64) -> i64` with the builder positioned at a fresh `entry` block —
/// the scaffolding every test in this module would otherwise repeat.
///
/// Raw inkwell on purpose: it assembles a module and a builder *before* a
/// `FnBuilder` exists to wrap them, which is the one place in these tests where
/// reaching for the kernel's doors would be describing the wrong thing.
fn i64_fn_fixture(ctx: &Context) -> (Module<'_>, Builder<'_>, FunctionValue<'_>) {
    let module = ctx.create_module("t");
    let builder = ctx.create_builder();
    let i64t = ctx.i64_type();
    let f = module.add_function("f", i64t.fn_type(&[i64t.into()], false), None);
    builder.position_at_end(ctx.append_basic_block(f, "entry"));
    (module, builder, f)
}
