//! `verify()`-backed tests for the IR-assembly kernel.
//!
//! Each test builds a tiny function through [`FnBuilder`](crate::ir::FnBuilder)
//! and asserts the module passes `module.verify()` — the only check that
//! catches invalid-but-linkable IR (an empty φ, a fallthrough into an
//! unterminated block, a φ with a wrong predecessor).
//!
//! The tree mirrors the sources, one folder per namespace:
//!
//! | Folder | Holds |
//! |---|---|
//! | `builder/carrier` | the guards and downcasts of the carrier, its insertion point, the printed text |
//! | `builder/operators` | arithmetic, casts, flags, lanes, the magic-division primitive |
//! | `builder/mem` | addresses, the `unsafe` pointer-arithmetic family, atomics, proven alignment |
//! | `builder/guards` | the range guards and their evidence |
//! | `builder/blocks` | terminators, both φ forms, block shapes |
//! | `builder/values` | constants, the `expect_*` matrix, sizes, the fat pointer |
//! | `builder/calls` | a call's operands and the signature they imply |
//! | `regions` | each control-flow region, its edges, and that a refusal changes nothing |
//! | `annotate` | attribute plans, metadata nodes, the doors that stamp them |
//! | `module` | the module carrier, globals, folding foreign bitcode |
//! | `machine` | the target machine, its layout, the pass pipeline |
//! | `ir`, `heap` | the cache identities; the checked allocation |
//!
//! Three kinds of assertion, by what a failure looks like:
//!
//! - **The verifier's verdict**, for the shapes LLVM itself rejects.
//! - **The emitted opcode or the instruction's parent block**, for the ops
//!   whose failure mode is *valid* IR that does the wrong thing: a signedness
//!   pair (`sdiv` / `udiv`, `ashr` / `lshr`), the alignment a load states, the
//!   order two instructions land in.
//! - **A law**, for the property suites: an encoding and its decoding are
//!   inverses, only the requested no-wrap flags reach the `add`, equal
//!   properties still yield two metadata identities.
//!
//! `builder/repr_and_values`, `builder/bounds_and_memory` and
//! `annotate/annotation_doors` are folders of their own, one file per door
//! family, with the fixtures the family shares at their root.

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

mod annotate;
mod builder;
mod heap;
mod ir;
mod machine;
mod module;
mod regions;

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
