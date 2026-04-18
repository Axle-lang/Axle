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
use axle_hir::{HirExpr, HirType};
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
    use axle_common::abi::stdlib_symbol;

    // Audit §9.3 — every `+` of strings lowers into a call to
    // `std/io::__string_concat`, whose mangled name is produced
    // by the shared helper (single source of truth — §7).
    let ffi_name = stdlib_symbol::mangle("std/io", "__string_concat");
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
        .build_call(fn_val, &[a.into(), b.into()], "str.concat")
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

/// `match value { ... }` — placeholder: lower `value` for side
/// effects and return a zero of the result type. Real match dispatch
/// lands with enum variant lowering.
pub(super) fn match_expr<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    scrutinee: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let _ = super::expr::lower(cg, scrutinee)?;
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

/// `free(expr)` statement — lower the expression for side effects;
/// the real `free(ptr)` runtime call will plug in when that FFI is
/// reachable from hir_codegen.
pub(super) fn free_stmt<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    operand: &HirExpr,
) -> Result<(), CodegenError> {
    let _ = super::expr::lower(cg, operand)?;
    Ok(())
}

/// `throw expr` — MVP: lower the expression then emit `unreachable`
/// so the function is well-formed. The real unwind is a runtime
/// call.
pub(super) fn throw_stmt<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    value: &HirExpr,
) -> Result<(), CodegenError> {
    let _ = super::expr::lower(cg, value)?;
    cg.builder
        .build_unreachable()
        .map_err(llvm_err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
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
            axle_common::abi::stdlib_symbol::mangle("std/io", "__string_concat");
        assert!(
            module.get_function(&expected).is_some(),
            "string_concat lowering must declare `{}`",
            expected
        );
        module.verify().unwrap();
    }
}
