//! Placeholder lowerings for HIR variants that need runtime
//! support (strings, concurrency, RTTI, lambdas, exceptions).
//!
//! Each of these compiles to a semantically-vapid but
//! LLVM-verifies-clean value so the rest of the dispatcher
//! stays exhaustive. The real lowering needs the runtime
//! library linked in — that's a dedicated phase after the
//! scaffolding is done.

use super::HirCodegen;
use crate::error::CodegenError;
use axle_common::abi::{fn_name, mod_path, stdlib_symbol, symbol};
use axle_hir::{HirExpr, HirType};
use crate::labels;
use inkwell::values::BasicValueEnum;

fn llvm_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError::LlvmError {
        message: e.to_string(),
    }
}

/// `RefcountInc(e)` / `RefcountDec(e)` — compiler-inserted
/// reference-counting glue. We evaluate the inner expression for
/// its side effects and pass its value through unchanged; the
/// actual refcount manipulation is a call to the runtime that
/// lands later.
pub(super) fn refcount_passthrough<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    super::expr::lower(cg, inner)
}

/// `a..b` / `a..=b` — today returns `i8 0` (Unit placeholder).
/// Once `Range<T>` is backed by a stdlib struct, this will lower
/// to an alloca + field stores.
pub(super) fn range_binary<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    lo: &HirExpr,
    hi: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Evaluate both endpoints for side effects.
    let _ = super::expr::lower(cg, lo)?;
    let _ = super::expr::lower(cg, hi)?;
    Ok(cg.context.i8_type().const_zero().into())
}

/// `"a" + "b"` / interpolation — audit §9.3 Class 3 lowering.
///
/// Reduces to repeated calls to
/// `__axle_stdlib_io___string_concat(a, b) -> AxleString`
/// (the symbol exported from `crates/axle_stdlib/native/io.rs` in
/// S.3). For more than two parts we fold left-to-right so a chain
/// of string additions compiles to one call per `+` — matches the
/// shape a user's `"a" + "b" + "c"` would produce.
///
/// An empty `parts` slice produces a null pointer as the "empty
/// string" placeholder; callers who care about identity-empty
/// should rely on the Axle-level `""` literal instead.
pub(super) fn string_concat<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    parts: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if parts.is_empty() {
        return Ok(cg
            .context
            .ptr_type(inkwell::AddressSpace::default())
            .const_null()
            .into());
    }
    let mut acc = super::expr::lower(cg, &parts[0])?;
    for rest in &parts[1..] {
        let next = super::expr::lower(cg, rest)?;
        acc = emit_string_concat_pair(cg, acc, next)?;
    }
    Ok(acc)
}

/// Declare (idempotent) + call the runtime's
/// `__axle_stdlib_io___string_concat`. The FFI uses a simpler
/// signature than the `AxleString` struct-pair from §8.3:
/// `(i8*, i8*) -> i8*`. Reason: the HIR typer flattens
/// `HirType::String` to an opaque pointer in `types.rs::map`,
/// and the rest of the HIR codegen threads that shape through;
/// the `AxleString` 16-byte struct representation only re-emerges
/// on the Rust side of the ABI. The Rust `#[axle_native]` impl
/// has to be ABI-compatible with this flat form (follow-up
/// commit: refit `__axle_stdlib_io___string_concat` on the Rust
/// side to take / return plain `*const u8` once string length
/// plumbing lands on the HIR side). Until then this is the
/// minimal shape that lets the HIR codegen emit a verifying call
/// to a runtime FFI symbol.
fn emit_string_concat_pair<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    a: BasicValueEnum<'ctx>,
    b: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Audit §9.3 — every `+` of strings lowers into a call to
    // `std/io::__string_concat`, whose mangled name is produced
    // by the shared helper (single source of truth — §7).
    let ffi_name = stdlib_symbol::mangle(mod_path::IO, fn_name::STRING_CONCAT_INTERNAL);
    let ptr_ty = cg.context.ptr_type(inkwell::AddressSpace::default());

    let fn_val = match cg.module.get_function(&ffi_name) {
        Some(f) => f,
        None => {
            let fn_type = ptr_ty.fn_type(
                &[
                    inkwell::types::BasicMetadataTypeEnum::PointerType(ptr_ty),
                    inkwell::types::BasicMetadataTypeEnum::PointerType(ptr_ty),
                ],
                false,
            );
            cg.module.add_function(&ffi_name, fn_type, None)
        }
    };

    let call = cg
        .builder
        .build_call(fn_val, &[a.into(), b.into()], labels::LL_STR_CONCAT)
        .map_err(|e| CodegenError::LlvmError {
            message: e.to_string(),
        })?;
    Ok(call
        .try_as_basic_value()
        .left()
        .unwrap_or_else(|| ptr_ty.const_null().into()))
}

/// `spawn e` / `async { block }` / `future.await` — placeholder
/// returning a zero pointer (the future's opaque handle). Real
/// scheduler hookup comes with runtime linking.
pub(super) fn spawn<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let _ = super::expr::lower(cg, inner)?;
    Ok(cg
        .context
        .ptr_type(inkwell::AddressSpace::default())
        .const_null()
        .into())
}

pub(super) fn async_block<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    block: &axle_hir::HirBlock,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    super::stmt::lower_block(cg, block)?;
    Ok(cg
        .context
        .ptr_type(inkwell::AddressSpace::default())
        .const_null()
        .into())
}

pub(super) fn await_expr<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    future: &HirExpr,
    timeout: Option<&HirExpr>,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let _ = super::expr::lower(cg, future)?;
    if let Some(t) = timeout {
        let _ = super::expr::lower(cg, t)?;
    }
    // Return a zero-of-result-type.
    let ty = cg.type_mapper.map(result_ty)?;
    Ok(match ty {
        inkwell::types::BasicTypeEnum::IntType(it) => it.const_zero().into(),
        inkwell::types::BasicTypeEnum::FloatType(ft) => ft.const_zero().into(),
        inkwell::types::BasicTypeEnum::PointerType(pt) => pt.const_null().into(),
        inkwell::types::BasicTypeEnum::ArrayType(at) => at.const_zero().into(),
        inkwell::types::BasicTypeEnum::StructType(st) => st.const_zero().into(),
        inkwell::types::BasicTypeEnum::VectorType(vt) => vt.const_zero().into(),
    })
}

/// `x is T` — placeholder returns `i1 false`. Real RTTI comes when
/// class vtables land.
pub(super) fn type_check<'ctx>(
    cg: &HirCodegen<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Ok(cg.context.bool_type().const_int(0, false).into())
}

/// `match value { arm... }` — chained-compare lowering for literal
/// patterns (audit §5.1 + C.HIR.10e). For each arm we evaluate the
/// pattern as a constant (integer/bool literal today), compare
/// against the scrutinee, and branch to the arm's body on match.
/// Fall-through reaches a default block that returns a zero of
/// the result type (mirrors the legacy match's behaviour when no
/// arm matches).
///
/// Today only `Pattern::Literal(IntLiteral)`, `Pattern::Literal(BoolLiteral)`
/// and `Pattern::Wildcard` are honoured; variant / range / or /
/// binding patterns fall through to the default. Full pattern
/// algebra lands once enum variant lowering is in.
pub(super) fn match_expr<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    scrutinee: &HirExpr,
    arms: &[axle_hir::HirMatchArm],
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    use axle_ast::expression::ExpressionKind as Ast;
    use axle_ast::Pattern;

    let scrutinee_val = super::expr::lower(cg, scrutinee)?;
    let llvm_result_ty = cg.type_mapper.map(result_ty)?;

    let current_fn = cg
        .builder
        .get_insert_block()
        .and_then(|b| b.get_parent())
        .ok_or_else(|| CodegenError::Internal {
            message: "match_expr: builder has no enclosing function".into(),
        })?;

    let merge_bb = cg.context.append_basic_block(current_fn, labels::LL_MATCH_MERGE);
    let merge_alloca = cg
        .builder
        .build_alloca(llvm_result_ty, labels::LL_MATCH_SLOT)
        .map_err(llvm_err)?;
    cg.builder
        .build_store(merge_alloca, zero_of(llvm_result_ty))
        .map_err(llvm_err)?;

    for (i, arm) in arms.iter().enumerate() {
        let arm_body_bb = cg
            .context
            .append_basic_block(current_fn, &format!("match.arm{}", i));
        let next_bb = cg
            .context
            .append_basic_block(current_fn, &format!("match.next{}", i));

        // Pattern → predicate.
        let matches: inkwell::values::IntValue<'ctx> = match &arm.pattern {
            Pattern::Wildcard | Pattern::Binding(_) => cg.context.bool_type().const_int(1, false),
            Pattern::Literal(expr) => match &expr.kind {
                Ast::IntLiteral(n) => {
                    let sv = scrutinee_val.into_int_value();
                    let lit = sv.get_type().const_int(*n as u64, true);
                    cg.builder
                        .build_int_compare(inkwell::IntPredicate::EQ, sv, lit, labels::LL_MATCH_EQ)
                        .map_err(llvm_err)?
                }
                Ast::BoolLiteral(b) => {
                    let sv = scrutinee_val.into_int_value();
                    let lit = sv.get_type().const_int(*b as u64, false);
                    cg.builder
                        .build_int_compare(inkwell::IntPredicate::EQ, sv, lit, labels::LL_MATCH_EQ)
                        .map_err(llvm_err)?
                }
                Ast::CharLiteral(c) => {
                    let sv = scrutinee_val.into_int_value();
                    let lit = sv.get_type().const_int(*c as u64, false);
                    cg.builder
                        .build_int_compare(inkwell::IntPredicate::EQ, sv, lit, labels::LL_MATCH_EQ)
                        .map_err(llvm_err)?
                }
                _ => cg.context.bool_type().const_int(0, false),
            },
            // Variant / Range / Or patterns not yet implemented —
            // they fall through to the next arm.
            _ => cg.context.bool_type().const_int(0, false),
        };

        cg.builder
            .build_conditional_branch(matches, arm_body_bb, next_bb)
            .map_err(llvm_err)?;

        // Arm body: evaluate, store, branch to merge.
        cg.builder.position_at_end(arm_body_bb);
        let body_val = super::expr::lower(cg, &arm.body)?;
        cg.builder
            .build_store(merge_alloca, body_val)
            .map_err(llvm_err)?;
        cg.builder
            .build_unconditional_branch(merge_bb)
            .map_err(llvm_err)?;

        // Continue pattern cascade in the next block.
        cg.builder.position_at_end(next_bb);
    }

    // Fall-through: no arm matched. Leave the pre-initialized zero
    // in the slot and branch to merge.
    cg.builder
        .build_unconditional_branch(merge_bb)
        .map_err(llvm_err)?;

    cg.builder.position_at_end(merge_bb);
    cg.builder
        .build_load(llvm_result_ty, merge_alloca, labels::LL_MATCH_VAL)
        .map_err(llvm_err)
}

fn zero_of(ty: inkwell::types::BasicTypeEnum) -> BasicValueEnum {
    match ty {
        inkwell::types::BasicTypeEnum::IntType(it) => it.const_zero().into(),
        inkwell::types::BasicTypeEnum::FloatType(ft) => ft.const_zero().into(),
        inkwell::types::BasicTypeEnum::PointerType(pt) => pt.const_null().into(),
        inkwell::types::BasicTypeEnum::ArrayType(at) => at.const_zero().into(),
        inkwell::types::BasicTypeEnum::StructType(st) => st.const_zero().into(),
        inkwell::types::BasicTypeEnum::VectorType(vt) => vt.const_zero().into(),
    }
}

/// `Lambda(LambdaId)` — placeholder: return a null pointer.
/// Real lambda lowering walks `HirProgram.lambdas[id]` and emits
/// an LLVM function plus a closure struct.
pub(super) fn lambda<'ctx>(
    cg: &HirCodegen<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Ok(cg
        .context
        .ptr_type(inkwell::AddressSpace::default())
        .const_null()
        .into())
}

/// `free(expr)` statement — emits a real `free(ptr)` call to the
/// libc FFI symbol (audit §7 + C.HIR.10d). Declaration is
/// idempotent; any non-pointer operand is coerced to a pointer
/// via `HirType::map` (pointer-shaped HIR types all lower to the
/// opaque LLVM ptr anyway).
pub(super) fn free_stmt<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    operand: &HirExpr,
) -> Result<(), CodegenError> {
    let v = super::expr::lower(cg, operand)?;
    let ptr_ty = cg.context.ptr_type(inkwell::AddressSpace::default());
    let free_fn = match cg.module.get_function(fn_name::FREE) {
        Some(f) => f,
        None => {
            let fn_type = cg.context.void_type().fn_type(
                &[inkwell::types::BasicMetadataTypeEnum::PointerType(ptr_ty)],
                false,
            );
            cg.module.add_function("free", fn_type, None)
        }
    };
    let arg = match v {
        inkwell::values::BasicValueEnum::PointerValue(p) => p,
        other => {
            // Non-pointer operand shouldn't happen in well-typed
            // HIR, but fall back to a null cast to keep the module
            // verifiable.
            let _ = other;
            ptr_ty.const_null()
        }
    };
    cg.builder
        .build_call(free_fn, &[arg.into()], labels::LL_FREE_CALL)
        .map_err(llvm_err)?;
    Ok(())
}

/// `throw expr` — emits a real `axle_throw(exc)` runtime call
/// followed by an `unreachable` (audit §7 + C.HIR.10f). The
/// runtime is responsible for unwinding to the enclosing
/// try/catch landing pad. For now the HIR codegen emits the
/// call and terminates the block; proper landing-pad wiring
/// lands with C.HIR.10f's extension for try-catch.
pub(super) fn throw_stmt<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    value: &HirExpr,
) -> Result<(), CodegenError> {
    let v = super::expr::lower(cg, value)?;
    let ptr_ty = cg.context.ptr_type(inkwell::AddressSpace::default());
    let throw_fn = match cg.module.get_function(symbol::THROW) {
        Some(f) => f,
        None => {
            let fn_type = cg.context.void_type().fn_type(
                &[inkwell::types::BasicMetadataTypeEnum::PointerType(ptr_ty)],
                false,
            );
            cg.module.add_function(symbol::THROW, fn_type, None)
        }
    };
    let arg = match v {
        inkwell::values::BasicValueEnum::PointerValue(p) => p,
        _ => ptr_ty.const_null(),
    };
    cg.builder
        .build_call(throw_fn, &[arg.into()], labels::LL_THROW_CALL)
        .map_err(llvm_err)?;
    cg.builder.build_unreachable().map_err(llvm_err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::abi::{fn_name, mod_path, stdlib_symbol};
    use axle_common::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt,
        HirStmtKind, HirType,
    };
    use inkwell::context::Context;

    fn str_literal(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::StringLiteral(axle_hir::StringId::new(id)),
        )
    }

    #[test]
    fn string_concat_declares_runtime_ffi_symbol() {
        // fn f() : string { return "a" + "b"; } — the HIR
        // `StringConcat` node must emit an extern declaration for
        // `__axle_stdlib_io___string_concat` and a call to it.
        let ctx = Context::create();
        let concat = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::StringConcat {
                parts: vec![str_literal(0), str_literal(1)],
            },
        );
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::String,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(concat)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        };
        let mut hir = HirProgram::new();
        hir.strings = vec!["a".into(), "b".into()];
        hir.push_function(f);

        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        // The runtime symbol must be declared as an extern — its
        // name is whatever the shared mangler produces for
        // `std/io::__string_concat`.
        let expected =
            stdlib_symbol::mangle(mod_path::IO, fn_name::STRING_CONCAT_INTERNAL);
        assert!(
            module.get_function(&expected).is_some(),
            "string_concat lowering must declare `{}`",
            expected
        );
        module.verify().unwrap();
    }
}
