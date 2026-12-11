//! The attach, round-trip and compile-time-misuse guards of the metadata
//! primitives.

use inkwell::values::InstructionValue;

use axle_common::IntBits;

use super::*;
use crate::calls::FnParams;
use crate::ir::{Cond, Context, Value};

/// The instruction behind the handle. These tests drive `set_metadata`,
/// which is the crate's own plumbing and takes LLVM's own instruction —
/// the one crossing a test makes, written once here rather than at each
/// call.
fn inst_llvm<'ctx>(inst: crate::ir::Instruction<'ctx>) -> InstructionValue<'ctx> {
    use crate::builder::sealed::Wraps;
    inst.llvm()
}

/// A node built by [`md_node`] attaches to a fresh instruction and
/// both the kind and the node's string operand round-trip into the
/// printed IR.
#[test]
fn test_set_metadata_attaches_node_and_round_trips_in_ir() {
    let ctx = Context::new();
    let module = ctx.open_module("md_attach");
    let builder = ctx.open_builder();
    let i32_ty = ctx.types().int(IntBits::B32);
    let signature = FnParams::new().and(i32_ty).and(i32_ty).fn_type(i32_ty);
    let f = module.declare_function("add2", signature, None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    let a = f.param(0).and_then(Value::as_int).expect("p0");
    let b = f.param(1).and_then(Value::as_int).expect("p1");
    let sum = ir.int_add(a, b, "sum").expect("add");
    let inst = sum.instruction().expect("add lowers to an instruction");

    let node = md_node(ctx.llvm(), &[md_string(ctx.llvm(), "marker").into()]);
    set_metadata(inst_llvm(inst), kind_id(ctx.llvm(), "axle.probe"), node)
        .expect("attach must succeed on a fresh instruction");
    ir.ret(Some(sum.into())).expect("ret");

    let ir = module.ir_text();
    assert!(
        ir.contains("!axle.probe"),
        "instruction must carry the attached kind; got:\n{ir}"
    );
    assert!(
        ir.contains("!\"marker\""),
        "the node's string operand must round-trip; got:\n{ir}"
    );
}

// Attaching a bare `md_string` where a node was meant cannot be expressed:
// `set_metadata` takes an `MdNode` and `md_string` returns a `MetadataValue`,
// so the misuse is a *compile* error rather than a runtime `IrError::Shape`.

/// [`branch_weights_node`] prints the fixed `!prof` tuple, and the
/// module carrying it verifies.
#[test]
fn test_branch_weights_node_prints_prof_shape_and_verifies() {
    let ctx = Context::new();
    let module = ctx.open_module("bw");
    let builder = ctx.open_builder();
    let signature = FnParams::new()
        .and(ctx.types().bool())
        .fn_type_void(ctx.types());
    let f = module.declare_function("br", signature, None);
    let ir = builder.ir();
    let entry = ir.append_in(f, "entry");
    let then_bb = ir.append_in(f, "then");
    let else_bb = ir.append_in(f, "else");
    ir.position(entry);
    let cond = Cond::assume(f.param(0).and_then(Value::as_int).expect("p0"));
    let br = ir
        .cond_br(cond, then_bb, else_bb)
        .expect("conditional branch");
    ir.position(then_bb);
    ir.ret(None).expect("ret then");
    ir.position(else_bb);
    ir.ret(None).expect("ret else");

    let node = branch_weights_node(ctx.llvm(), 10, 20);
    set_metadata(inst_llvm(br), kind_id(ctx.llvm(), "prof"), node)
        .expect("attach !prof on the branch");

    let ir = module.ir_text();
    assert!(ir.contains("!prof"), "branch must carry !prof; got:\n{ir}");
    assert!(
        ir.contains("!\"branch_weights\", i32 10, i32 20"),
        "!prof node must be [branch_weights, i32 taken, i32 not_taken]; got:\n{ir}"
    );
    assert!(
        module.verify().is_ok(),
        "module with !prof must verify:\n{}",
        module.ir_text()
    );
}

/// The kind id is stable per name and distinct across names — the
/// contract [`set_metadata`] callers rely on when they resolve a kind
/// once and reuse it.
#[test]
fn test_kind_id_is_stable_per_name_and_distinct_across_names() {
    let ctx = Context::new();
    assert_eq!(
        kind_id(ctx.llvm(), "prof"),
        kind_id(ctx.llvm(), "prof"),
        "the same metadata kind name must resolve to one stable id"
    );
    assert_ne!(
        kind_id(ctx.llvm(), "prof"),
        kind_id(ctx.llvm(), "range"),
        "distinct kind names must resolve to distinct ids"
    );
}

/// The metadata spellings are a table with no duplicates: two constants
/// holding one word would resolve to one kind id, so the layer would attach
/// two differently-named nodes under one name and no caller could tell.
#[test]
fn test_metadata_spellings_are_pairwise_distinct() {
    assert_ne!(
        super::labels::LL_IDENT_METADATA,
        super::labels::LL_BRANCH_WEIGHTS,
        "distinct metadata spellings must not share a word"
    );
}
