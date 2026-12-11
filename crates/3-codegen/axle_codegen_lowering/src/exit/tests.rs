//! Exit and block-termination tests: the zero a promoted function returns on a
//! bare `return`, the `main` exit through the runtime symbol, and the
//! terminator bookkeeping the emitters consult before writing another one.

use axle_common::abi::symbol;
use axle_diagnostics::Span;
use axle_hir_core::ids::HirNodeId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::calls::FnParams;
use axle_codegen_llvm_kernel::ir::Context;

use crate::error::CodegenError;
use crate::labels;
use crate::test_support::{fn_from_stmts, function_body};
use crate::{compile_hir_to_module, CodegenOptions, ProgramCodegen};

fn sp() -> Span {
    Span::dummy()
}

fn int_lit(value: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I32,
        HirExprKind::IntLiteral(value),
    )
}

/// Compiles `function` alone and answers the module's IR text, after verifying it.
fn module_ir(function: HirFunction) -> String {
    let mut hir = HirProgram::new();
    hir.push_function(function);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("the function compiles");
    module.verify().expect("the emitted IR verifies");
    module.ir_text()
}

/// A `ProgramCodegen` whose builder sits at the entry block of an empty host
/// function, so the terminator queries have a block to inspect.
fn codegen_in_entry_block<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
) -> ProgramCodegen<'ctx, 'hir> {
    let cg = ProgramCodegen::new_with_opts(
        context,
        "exit_test",
        StdlibMetadata::empty(),
        hir,
        CodegenOptions::default(),
    )
    .expect("ProgramCodegen::new_with_opts must succeed for an empty HIR program");
    let host_ty = FnParams::new().fn_type_void(context.types());
    let host = cg.mcg.module.declare_function("exit_host", host_ty, None);
    let entry = cg.ir().append_in(host, labels::LL_ENTRY_BB);
    cg.ir().position(entry);
    cg
}

/// A bare `return;` in a function whose signature promoted its return type to
/// `i32` (the shape a `void main` takes) must return the zero of that type, not
/// fall through to a void `ret`.
#[test]
fn test_return_without_value_in_a_promoted_function_returns_zero_of_the_effective_type() {
    let mut promoted = fn_from_stmts(
        "promoted",
        HirType::Unit,
        vec![HirStmt::new(HirStmtKind::Return(None), sp())],
    );
    promoted.effective_return_type = HirType::I32;
    let body = function_body(&module_ir(promoted), "promoted");
    assert!(
        body.contains("ret i32 0"),
        "a bare return in a promoted function returns the i32 zero — body:\n{body}"
    );
}

/// The program entry leaves through the exit symbol with its status code, never
/// through `ret`: returning from `main` runs the C runtime's teardown, which can
/// block for good.
#[test]
fn test_program_entry_return_exits_through_the_exit_symbol() {
    let mut entry = fn_from_stmts(
        "main",
        HirType::I32,
        vec![HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), sp())],
    );
    entry.effective_return_type = HirType::I32;
    let body = function_body(&module_ir(entry), "main");
    assert!(
        body.contains(&format!("@{}(i32 0)", symbol::EXIT)),
        "main hands its status to the exit symbol — body:\n{body}"
    );
    assert!(
        !body.contains("ret i32"),
        "main never returns through ret — body:\n{body}"
    );
}

#[test]
fn test_current_block_is_terminated_is_false_on_a_fresh_entry_block() {
    let context = Context::new();
    let hir = HirProgram::new();
    let cg = codegen_in_entry_block(&context, &hir);
    assert!(
        !cg.current_block_is_terminated(),
        "an open block takes further instructions"
    );
}

#[test]
fn test_current_block_is_terminated_once_a_return_closes_the_block() {
    let context = Context::new();
    let hir = HirProgram::new();
    let cg = codegen_in_entry_block(&context, &hir);
    cg.ir().ret(None).expect("a return closes the entry block");
    assert!(
        cg.current_block_is_terminated(),
        "a block ended by ret must refuse a second terminator"
    );
}

/// Without a positioned block there is no function to answer for; the query is a
/// typed internal error, not a null function.
#[test]
fn test_current_function_refuses_when_no_block_is_positioned() {
    let context = Context::new();
    let hir = HirProgram::new();
    let cg = ProgramCodegen::new_with_opts(
        &context,
        "exit_test",
        StdlibMetadata::empty(),
        &hir,
        CodegenOptions::default(),
    )
    .expect("ProgramCodegen::new_with_opts must succeed for an empty HIR program");
    assert!(
        matches!(cg.current_function(), Err(CodegenError::Internal { .. })),
        "no insertion block means no enclosing function"
    );
}
