//! Exit and block-termination tests: the zero a promoted function returns on a
//! bare `return`, the `main` exit through the runtime symbol, and the
//! terminator bookkeeping the emitters consult before writing another one.

use axle_common::abi::symbol;
use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::{
    HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType,
};

use axle_codegen_kernel::calls::FnParams;
use axle_codegen_kernel::ir::Context;

use crate::error::CodegenError;
use crate::hir_codegen::test_support::fn_from_stmts;
use crate::hir_codegen::{compile_hir_to_module, CodegenOptions, ProgramCodegen};
use crate::labels;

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

/// The body of `@name`, from its `define` line to the closing brace.
fn function_body(ir: &str, name: &str) -> String {
    let header = format!("@{name}(");
    let mut inside = false;
    let mut body = String::new();
    for line in ir.lines() {
        if !inside {
            inside = line.starts_with("define ") && line.contains(&header);
            continue;
        }
        if line == "}" {
            break;
        }
        body.push_str(line);
        body.push('\n');
    }
    assert!(
        !body.is_empty(),
        "no definition of @{name} in the IR:\n{ir}"
    );
    body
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
