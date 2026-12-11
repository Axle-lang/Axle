//! The annotation doors and the one-armed and two-armed regions, pinned on what
//! they print and on what a refusal leaves behind.
//!
//! Every assertion reads the printed module, a block's name or the refusal's
//! shape. `verify()` accepts a metadata operand one width off, an attribute on
//! the return slot instead of a parameter, a φ whose incomings are swapped and a
//! guard opened on the wrong edge, so none of those is checked by validity alone.

use std::num::NonZeroU32;

use inkwell::attributes::Attribute;

use axle_common::{IntBits, IntKind};

use crate::annotate::attributes::{
    apply_fn_allocsize, apply_fn_attr, apply_fn_string, apply_param_align, apply_param_attr,
    apply_param_dereferenceable, apply_return_align, apply_return_attr,
    apply_return_dereferenceable, enum_kind_id, set_call_conv,
};
use crate::annotate::{
    name_vector_variants, remove_fn_attr, AttrKind, MdBuilder, MdOperand, ProvenAlignment,
    VectorVariant,
};
use crate::calls::{CallArgs, FnParams};
use crate::compare::{IntCmp, OrderRel};
use crate::downcast::call_site_basic;
use crate::ir::{
    Addr, CallSite, Cond, Context, FnBuilder, Function, Instruction, Int, IrError, IrResult,
    Pointer, Value,
};
use crate::module::Module;
use crate::regions::{
    CondBranch, CondBranchLabels, CondGuard, CondGuardLabels, GuardedEdge, NullGuard,
    NullGuardLabels,
};
use crate::tests::{i64_fn_fixture, is_conditional_branch};
use crate::types::{FloatBits, FnRepr};
use crate::widths::SignFill;

/// The value every integer operand under test carries.
const SAMPLE: u64 = 5;

/// The metadata kind the operand probes are stamped under.
const PROBE_KIND: &str = "axle.probe.operand";

/// The metadata kind a type claim rides on; the door is under test, not the
/// back end's spelling.
const TYPE_KIND: &str = "axle.probe.bytes_type";

/// The value stored by the access fixtures.
const STORED: u64 = 7;

/// Element sizes that are not one byte, including the two ends of the domain.
const NON_BYTE_ELEMENTS: [u32; 5] = [0, 2, 4, 8, u32::MAX];

/// The weight of the edge a profile calls hot.
const HOT_WEIGHT: u32 = 90;

/// The weight of the edge a profile calls cold.
const COLD_WEIGHT: u32 = 10;

/// `coldcc`'s numeric calling-convention id.
const COLDCC: u32 = 9;

/// The default C calling-convention id.
const C_CONVENTION: u32 = 0;

/// A byte count wider than a `u32`, to catch a truncated operand.
const BEYOND_U32: u64 = 1 << 32;

/// A byte count the parameter and return doors print.
const DEREFERENCEABLE_BYTES: u64 = 24;

/// The alignment the position tests claim.
const CLAIMED_ALIGN: u32 = 8;

/// Lanes of the wide fixture routine.
const WIDE_LANES: u32 = 4;

/// Lanes of the narrow fixture routine.
const NARROW_LANES: u32 = 2;

/// The wide fixture routine's link symbol.
const WIDE_ROUTINE: &str = "sine_x4";

/// The narrow fixture routine's link symbol.
const NARROW_ROUTINE: &str = "sine_x2";

/// The refusal behind an `Err`, for the types that are not `Debug` and so have
/// no `expect_err`.
fn refusal<T>(outcome: IrResult<T>) -> IrError {
    match outcome {
        Ok(_) => panic!("the door was expected to refuse"),
        Err(refused) => refused,
    }
}

/// Whether `error` is a structural refusal whose invariant mentions `words`.
fn shape_names(error: &IrError, words: &str) -> bool {
    matches!(error, IrError::Shape { invariant, .. } if invariant.contains(words))
}

/// The line the module prints for the declaration of `name`.
fn declaration_line(ir: &str, name: &str) -> String {
    let needle = format!("@{name}(");
    ir.lines()
        .find(|line| line.contains(&needle))
        .unwrap_or_default()
        .to_string()
}

/// A block's names in layout order.
fn block_names(function: Function<'_>) -> Vec<String> {
    function.blocks().map(|block| block.name()).collect()
}

/// The name of the block the builder writes into.
fn current_block_name(fb: &FnBuilder<'_, '_>) -> String {
    fb.insert_block()
        .map(|block| block.name())
        .expect("the builder sits in a block")
}

/// The fixture's single `i64` parameter.
fn argument(function: Function<'_>) -> Int<'_> {
    function
        .param(0)
        .and_then(Value::as_int)
        .expect("the fixture takes one i64")
}

/// `x > 0`, named `positive`.
fn is_positive<'ctx>(ctx: &'ctx Context, fb: &FnBuilder<'ctx, '_>, x: Int<'ctx>) -> Cond<'ctx> {
    let zero = ctx.types().int(IntBits::B64).const_zero();
    fb.int_compare(IntCmp::signed(OrderRel::Gt), x, zero, "positive")
        .expect("the condition")
}

/// A pointer read out of a stack slot, so nothing folds its nullness away.
fn loaded_pointer<'ctx>(ctx: &'ctx Context, fb: &FnBuilder<'ctx, '_>) -> Pointer<'ctx> {
    let ptr_ty = ctx.types().pointer();
    let holder = fb.alloca_in_entry(ptr_ty, "holder").expect("a slot");
    fb.load_at(Addr::assume(holder, ptr_ty), "p")
        .expect("a load")
        .as_pointer()
        .expect("a pointer")
}

fn guard_labels() -> CondGuardLabels<'static> {
    CondGuardLabels {
        work: "work",
        join: "after",
    }
}

fn null_labels() -> NullGuardLabels<'static> {
    NullGuardLabels {
        compare: "isnull",
        work: "work",
        join: "after",
    }
}

fn branch_labels() -> CondBranchLabels<'static> {
    CondBranchLabels {
        then: "yes",
        els: "no",
        join: "join",
    }
}

/// An `i32` function holding one `add`, returned with that instruction so a test
/// stamps it and reads the module back.
fn module_with_an_add(ctx: &Context) -> (Module<'_>, Instruction<'_>) {
    let module = ctx.open_module("annotation_add");
    let builder = ctx.open_builder();
    let i32_ty = ctx.types().int(IntBits::B32);
    let f = module.declare_function("add1", FnParams::new().and(i32_ty).fn_type(i32_ty), None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    let a = f
        .param(0)
        .and_then(Value::as_int)
        .expect("the fixture takes one i32");
    let sum = ir
        .int_add(a, i32_ty.const_bits(1, SignFill::Zeroed), "sum")
        .expect("add");
    let inst = sum.instruction().expect("an add is an instruction");
    ir.ret(Some(sum.into())).expect("ret");
    (module, inst)
}

/// A void function ending in a conditional branch on its flag parameter.
fn module_with_a_branch(ctx: &Context) -> (Module<'_>, Instruction<'_>) {
    let module = ctx.open_module("annotation_branch");
    let builder = ctx.open_builder();
    let signature = FnParams::new()
        .and(ctx.types().bool())
        .fn_type_void(ctx.types());
    let f = module.declare_function("choose", signature, None);
    let ir = builder.ir();
    let entry = ir.append_in(f, "entry");
    let then_block = ir.append_in(f, "then");
    let else_block = ir.append_in(f, "else");
    ir.position(entry);
    let flag = Cond::assume(
        f.param(0)
            .and_then(Value::as_int)
            .expect("the fixture takes one flag"),
    );
    let branch = ir
        .cond_br(flag, then_block, else_block)
        .expect("conditional branch");
    ir.position(then_block);
    ir.ret(None).expect("ret then");
    ir.position(else_block);
    ir.ret(None).expect("ret else");
    (module, branch)
}

/// The memory accesses a type claim may or may not be stamped on.
struct AccessFixture<'ctx> {
    module: Module<'ctx>,
    natural_store: Instruction<'ctx>,
    unaligned_store: Instruction<'ctx>,
    unaligned_byte_store: Instruction<'ctx>,
    unaligned_load: Instruction<'ctx>,
}

fn access_fixture(ctx: &Context) -> AccessFixture<'_> {
    let module = ctx.open_module("annotation_accesses");
    let builder = ctx.open_builder();
    let i32_ty = ctx.types().int(IntBits::B32);
    let i8_ty = ctx.types().int(IntBits::B8);
    let f = module.declare_function("touch", FnParams::new().fn_type(i32_ty), None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));

    let word = ir.alloca_in_entry(i32_ty, "word").expect("a word slot");
    let byte = ir.alloca_in_entry(i8_ty, "byte").expect("a byte slot");
    let natural_store = ir
        .store(word, i32_ty.const_zero())
        .expect("plain store builds");
    let unaligned_store = ir
        .store_unaligned(word, i32_ty.const_bits(STORED, SignFill::Zeroed))
        .expect("unaligned word store builds");
    let unaligned_byte_store = ir
        .store_unaligned(byte, i8_ty.const_bits(STORED, SignFill::Zeroed))
        .expect("unaligned byte store builds");
    let loaded = ir
        .load_unaligned(i32_ty, word, "loose")
        .expect("unaligned load builds");
    let unaligned_load = loaded.instruction().expect("a load is an instruction");
    ir.ret(Some(loaded.into())).expect("ret builds");

    AccessFixture {
        module,
        natural_store,
        unaligned_store,
        unaligned_byte_store,
        unaligned_load,
    }
}

/// The printed module after stamping the fixture `add` with the operands `build`
/// produces.
fn stamped_text(build: impl for<'c> Fn(MdBuilder<'c>) -> Vec<MdOperand<'c>>) -> String {
    let ctx = Context::new();
    let (module, inst) = module_with_an_add(&ctx);
    let md = MdBuilder::new(&ctx);
    md.stamp(inst, PROBE_KIND, &build(md))
        .expect("an add takes any stamp");
    module.ir_text()
}

fn width(bits: u32) -> NonZeroU32 {
    NonZeroU32::new(bits).expect("a fixture width is not zero")
}

fn two_ptr_declaration<'c>(ctx: &'c Context, module: &Module<'c>, name: &str) -> Function<'c> {
    let ptr = ctx.types().pointer();
    let signature = FnParams::new().and(ptr).and(ptr).fn_type_void(ctx.types());
    module.declare_function(name, signature, None)
}

fn two_ptr_definition<'c>(ctx: &'c Context, module: &Module<'c>, name: &str) -> Function<'c> {
    let f = two_ptr_declaration(ctx, module, name);
    let builder = ctx.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    ir.ret(None).expect("ret void");
    f
}

/// `ptr (ptr)`, defined so its parameter prints as a named value.
fn pointer_identity<'c>(ctx: &'c Context, module: &Module<'c>, name: &str) -> Function<'c> {
    let ptr = ctx.types().pointer();
    let f = module.declare_function(name, FnParams::new().and(ptr).fn_type(ptr), None);
    let builder = ctx.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    ir.ret(f.param(0)).expect("returns its parameter");
    f
}

/// `ptr (ptr)` left as a declaration, for the return-position doors.
fn pointer_declaration<'c>(ctx: &'c Context, module: &Module<'c>, name: &str) -> Function<'c> {
    let ptr = ctx.types().pointer();
    module.declare_function(name, FnParams::new().and(ptr).fn_type(ptr), None)
}

/// `ptr (i64, i64)`, the shape an allocator declares.
fn allocator_declaration<'c>(ctx: &'c Context, module: &Module<'c>, name: &str) -> Function<'c> {
    let i64_ty = ctx.types().int(IntBits::B64);
    let ptr = ctx.types().pointer();
    let signature = FnParams::new().and(i64_ty).and(i64_ty).fn_type(ptr);
    module.declare_function(name, signature, None)
}

mod attribute_kinds;
mod cond_branch;
mod function_position;
mod md_builder;
mod one_armed_guards;
mod parameter_position;
mod vector_variants;
