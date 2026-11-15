//! The standing proof that every spelling still resolves: each attribute is
//! attached and read back out of the printed IR.

mod call_site;
mod function;
mod parameter;
mod vector_variant;

use axle_common::IntBits;

use super::align::ProvenAlignment;
use super::alloc_kind::*;
use super::call_site::*;
use super::declare::*;
use super::effects::*;
use super::kind::*;
use super::labels::*;
use crate::builder::call_site_basic;
use crate::calls::{CallArgs, FnParams};
use crate::ir::{Context, Function, Value};
use crate::module::Module;

/// A `void(ptr, ptr)` function so param-position attributes are legal.
fn two_ptr_fn<'ctx>(ctx: &'ctx Context, module: &Module<'ctx>, name: &str) -> Function<'ctx> {
    let ptr = ctx.types().pointer();
    let ty = FnParams::new().and(ptr).and(ptr).fn_type_void(ctx.types());
    module.declare_function(name, ty, None)
}

/// A `void(ptr)` DEFINITION (one param, a body) so param-position
/// attributes print against a named `%0`.
fn defined_one_ptr_fn<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    name: &str,
) -> Function<'ctx> {
    let signature = FnParams::new()
        .and(ctx.types().pointer())
        .fn_type_void(ctx.types());
    let f = module.declare_function(name, signature, None);
    let builder = ctx.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    ir.ret(None).expect("ret void");
    f
}
