//! Fixtures shared by the codegen unit-test modules: one `HirFunction` builder,
//! and the readers that pick a function, a block or an instruction out of a
//! module's printed IR, so every suite asks the text the same question.

#![cfg(test)]

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;
use crate::error::CodegenError;

/// A free `HirFunction` named `name` returning `ret` with `stmts` as its body;
/// analysis-phase fields keep their defaults.
pub(crate) fn fn_from_stmts(name: &str, ret: HirType, stmts: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        name: name.into(),
        return_type: ret,
        body: HirBlock::new(stmts, Span::dummy()),
        ..Default::default()
    }
}

/// What compiling `hir` refuses, empty when it compiles.
pub(crate) fn compile_errors(hir: &HirProgram) -> Vec<CodegenError> {
    let ctx = Context::new();
    // Bound first: the module borrows the context, which must outlive it.
    let outcome = compile_hir_to_module(hir, &ctx, "t");
    outcome.err().unwrap_or_default()
}

/// The IR text of `hir` as the lowering wrote it, before any pass.
pub(crate) fn module_ir(hir: &HirProgram) -> String {
    let ctx = Context::new();
    // Bound first: the module borrows the context, which must outlive it.
    let module = compile_hir_to_module(hir, &ctx, "t").expect("the program lowers");
    module.ir_text()
}

/// The body of `@name`, from its `define` line to the closing brace.
pub(crate) fn function_body(ir: &str, name: &str) -> String {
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

/// The instructions of the block labelled `label`, up to the next label.
pub(crate) fn block_text(body: &str, label: &str) -> String {
    let header = format!("{label}:");
    let mut inside = false;
    let mut text = String::new();
    for line in body.lines() {
        if !inside {
            inside = line.starts_with(&header);
            continue;
        }
        let starts_next_block = !line.is_empty() && !line.starts_with(' ');
        if starts_next_block {
            break;
        }
        text.push_str(line);
        text.push('\n');
    }
    assert!(!text.is_empty(), "no block `{label}` in the body:\n{body}");
    text
}

/// The line that defines the named value `register`.
pub(crate) fn defining_line<'a>(ir: &'a str, register: &str) -> &'a str {
    let prefix = format!("%{register} = ");
    ir.lines()
        .map(str::trim_start)
        .find(|line| line.starts_with(&prefix))
        .unwrap_or_else(|| panic!("no instruction defines %{register} — IR:\n{ir}"))
}

/// The byte offset of `needle` in `text`, which orders two instructions.
pub(crate) fn position_of(text: &str, needle: &str) -> usize {
    text.find(needle)
        .unwrap_or_else(|| panic!("`{needle}` is missing — text:\n{text}"))
}
