//! `spawn expr` lowering — argument evaluation, packing into a heap
//! struct, and the runtime call to `axle_spawn_i64`.
//!
//! The matching thunk that runs on the spawned thread (unpacking
//! the args, dispatching to the target, freeing the struct, widening
//! the result) lives in [`super::thunk`]. The two modules share
//! [`SpawnKind`] and [`SpawnArgsPlan`] — `resolve_target` builds them
//! here and `build_thunk` consumes them across the boundary.

use super::super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::{HirCallTarget, HirExpr, HirExprKind, HirType};
use inkwell::types::StructType;
use inkwell::values::{BasicValueEnum, FunctionValue, PointerValue};
use inkwell::AddressSpace;

/// What the thunk actually invokes. Plain function calls and
/// methods both route through `SpawnKind::Function` because the
/// receiver — when present — is already encoded as `args[0]` per
/// the method-call HIR contract; `spawn new Class(args)` needs an
/// allocate-then-ctor sequence that only `SpawnKind::Constructor`
/// carries enough information to emit.
pub(super) enum SpawnKind<'ctx> {
    /// Direct call to a top-level user function or class method.
    /// Methods carry the receiver as `args[0]` so the thunk's
    /// pack/unpack walk handles them with no extra plumbing.
    Function(FunctionValue<'ctx>),
    /// `spawn new Class(args)` — allocate the class struct inside
    /// the thunk via `@malloc`, zero it, call `Class::__ctor(self, args…)`,
    /// then widen `self` (a pointer) to `i64` for the handle.
    Constructor {
        ctor: FunctionValue<'ctx>,
        struct_ty: StructType<'ctx>,
    },
}

/// Layout plan for a spawn site. `arg_exprs` points at the original
/// HIR args; `arg_llvm_tys` mirrors their LLVM lowered types for
/// both the struct construction at the spawn site and the GEP-based
/// unpacking inside the thunk.
pub(super) struct SpawnArgsPlan<'a, 'ctx> {
    pub(super) arg_exprs: &'a [HirExpr],
    pub(super) arg_llvm_tys: Vec<inkwell::types::BasicTypeEnum<'ctx>>,
}

pub(in crate::hir_codegen) fn spawn_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let (kind, fut_ty, args_plan) = resolve_target(cg, inner)?;

    // Evaluate arguments at the spawn site (not inside the thunk) so
    // they observe the caller's stack frame and local values.
    let evaluated_args = lower_spawn_args(cg, args_plan.arg_exprs)?;

    // Pack into a heap struct (or use null when no args).
    let (args_ptr, args_struct_size) = pack_args(cg, &args_plan.arg_llvm_tys, &evaluated_args)?;

    let thunk = super::thunk::build_thunk(cg, kind, fut_ty, &args_plan, args_struct_size)?;

    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let spawn_fn_ty = i64_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false);
    let spawn_fn = cg.declare_runtime_fn(symbol::SPAWN_I64, spawn_fn_ty);

    let thunk_ptr = thunk.as_global_value().as_pointer_value();
    let site = cg.mcg.builder.build_call(
        spawn_fn,
        &[thunk_ptr.into(), args_ptr.into()],
        labels::LL_SPAWN_CALL,
    )?;
    cg.call_basic_value(site, "axle_spawn_i64 must return an i64")
}

/// Validate `inner` as a spawnable call and collect the target,
/// the outer (future-wrapped) HIR type, and the args plan.
///
/// Accepts three shapes:
///
///   1. `HirExprKind::Call` targeting a top-level function.
///   2. `HirExprKind::Call` targeting a method (audit W5.6) — the
///      receiver is `args[0]` per the method-call HIR contract,
///      so it's packed into the thunk's args struct alongside
///      the user-supplied parameters with no special handling.
///      Stdlib handle classes' methods fall back to `Unsupported`
///      because the receiver is an i32 registry handle and its
///      methods take that as first arg in a different ABI shape.
///   3. `HirExprKind::HeapAlloc` for `spawn new Class(args)`.
fn resolve_target<'a, 'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    inner: &'a HirExpr,
) -> Result<(SpawnKind<'ctx>, HirType, SpawnArgsPlan<'a, 'ctx>), CodegenError> {
    match &inner.kind {
        HirExprKind::Call(call) => {
            let target_fn = match call.target {
                HirCallTarget::Function(fid) => cg.resolve_function(fid)?,
                HirCallTarget::Method { class, method } => {
                    // Audit W5.6: stdlib handle classes use a
                    // distinct i32-handle ABI; their methods take
                    // the handle as `i32` first arg, not a pointer.
                    // The thunk's GEP unpack assumes pointer-typed
                    // receivers, so reject the handle classes
                    // explicitly with a pointed diagnostic.
                    if cg.hir.stdlib_handle_classes.contains(&class) {
                        return Err(unsupported(
                            "spawn on a stdlib handle-class method is not supported — \
                             call the method outside the spawn and pass the result",
                        ));
                    }
                    cg.resolve_method(class, method)?
                }
                HirCallTarget::Constructor(_)
                | HirCallTarget::Builtin(_)
                | HirCallTarget::Lambda(_)
                | HirCallTarget::Import(_) => {
                    return Err(unsupported(
                        "spawn supports top-level functions, methods, and \
                         `spawn new Class(args)` — this call shape is not handled",
                    ));
                }
            };
            let arg_llvm_tys = lower_arg_types(cg, &call.args)?;
            Ok((
                SpawnKind::Function(target_fn),
                inner.ty.clone(),
                SpawnArgsPlan {
                    arg_exprs: &call.args,
                    arg_llvm_tys,
                },
            ))
        }
        HirExprKind::HeapAlloc(alloc) => {
            if cg.hir.stdlib_handle_classes.contains(&alloc.ty) {
                return Err(unsupported(
                    "spawn on a stdlib handle class is not supported — \
                     construct it outside the spawn and pass the handle",
                ));
            }
            let struct_ty = cg
                .mcg
                .type_mapper
                .user_type(alloc.ty.0)
                .ok_or_else(|| internal_err(msg::struct_layout_missing(alloc.ty)))?;
            let &ctor_fid = cg.indices.constructors.get(&alloc.ty).ok_or_else(|| {
                unsupported(
                    "spawn on a class with no constructor is not supported — \
                     default-init isn't defined for concurrent construction",
                )
            })?;
            let ctor = cg.resolve_function(ctor_fid)?;
            let arg_llvm_tys = lower_arg_types(cg, &alloc.args)?;
            Ok((
                SpawnKind::Constructor { ctor, struct_ty },
                inner.ty.clone(),
                SpawnArgsPlan {
                    arg_exprs: &alloc.args,
                    arg_llvm_tys,
                },
            ))
        }
        _ => Err(unsupported(
            "spawn expression must be a direct function call or constructor — \
             closure capture not yet implemented",
        )),
    }
}

fn lower_arg_types<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Vec<inkwell::types::BasicTypeEnum<'ctx>>, CodegenError> {
    let mut out = Vec::with_capacity(args.len());
    for a in args {
        out.push(cg.mcg.type_mapper.map(&a.ty)?);
    }
    Ok(out)
}

/// Eagerly evaluate each argument expression. Values are produced
/// in the caller's context and packed into the heap struct before
/// the thread is spawned.
fn lower_spawn_args<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Vec<BasicValueEnum<'ctx>>, CodegenError> {
    let mut out = Vec::with_capacity(args.len());
    for a in args {
        out.push(cg.lower_expr(a)?);
    }
    Ok(out)
}

/// Allocate the heap args struct if there are any args, store each
/// arg into it, and return the pointer plus the struct size. Zero
/// args → `(null, 0)`.
fn pack_args<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arg_llvm_tys: &[inkwell::types::BasicTypeEnum<'ctx>],
    evaluated: &[BasicValueEnum<'ctx>],
) -> Result<(PointerValue<'ctx>, u64), CodegenError> {
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    if arg_llvm_tys.is_empty() {
        return Ok((ptr_ty.const_null(), 0));
    }

    let struct_ty = cg.context.struct_type(arg_llvm_tys, false);
    let size_const = struct_ty
        .size_of()
        .ok_or_else(|| internal_err("spawn args struct has no computable size"))?;

    // Compile-time size of the *whole* struct, padding included,
    // so the thunk-side `axle_raw_free` releases the same number
    // of bytes that `axle_raw_alloc` reserved. A naïve
    // `arg_tys.iter().map(size_of).sum()` ignores inter-field
    // padding — e.g. `(i8, i64)` would advertise 9 bytes for a
    // 16-byte allocation, causing the freelist to corrupt.
    // Fall back to `1` when LLVM cannot fold the size constant
    // (variable-length types we don't expect for spawn args today).
    let size_guess: u64 = size_const.get_zero_extended_constant().unwrap_or(0);

    let i64_ty = cg.context.i64_type();
    let alloc_fn_ty = ptr_ty.fn_type(&[i64_ty.into()], false);
    let alloc_fn = cg.declare_runtime_fn(symbol::RAW_ALLOC, alloc_fn_ty);
    let alloc_site =
        cg.mcg
            .builder
            .build_call(alloc_fn, &[size_const.into()], labels::LL_SPAWN_ARGS_ALLOC)?;
    let ptr = cg
        .call_basic_value(alloc_site, "axle_raw_alloc must return a pointer")?
        .into_pointer_value();

    for (i, value) in evaluated.iter().enumerate() {
        let field_ptr = cg.mcg.builder.build_struct_gep(
            struct_ty,
            ptr,
            i as u32,
            &labels::ll_spawn_arg_ptr(i),
        )?;
        cg.mcg.builder.build_store(field_ptr, *value)?;
    }

    Ok((ptr, size_guess.max(1)))
}
