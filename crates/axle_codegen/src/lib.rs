//! LLVM IR code generation for Axle language.
//!
//! Converts typed and safe AST into LLVM IR, then to native machine code.

pub mod binary;
pub mod codegen;
pub mod error;
pub(crate) mod helpers;
pub(crate) mod ir;
pub(crate) mod runtime;
pub(crate) mod scope;
pub mod target;
pub(crate) mod types;

pub use binary::{ir_to_binary, module_to_binary};
pub use codegen::Codegen;
pub use error::CodegenError;
pub use target::{Arch, Platform, TargetSpec};

use axle_ast::Program;
use axle_sema::TypedProgram;
use inkwell::context::Context;
use std::path::Path;

/// Compile a sema-annotated Program to LLVM IR (legacy entry point).
///
/// The program must carry `Expression.resolved_type` populated by
/// `axle_sema::analyze`. Codegen will run without the auxiliary maps
/// (CallGraph, FieldResolution, OwnershipMap); prefer
/// [`compile_typed_program`] when they are available.
pub fn compile_program(program: &Program, module_name: &str) -> Result<String, Vec<CodegenError>> {
    let context = Context::create();
    let mut codegen = Codegen::new(&context, module_name);
    codegen.compile_to_ir(program)
}

/// Compile a full TypedProgram (AST + NodeId-keyed aux maps) to LLVM IR.
///
/// Preferred entry point: codegen consumes FieldResolution and CallGraph
/// directly, avoiding the string-based re-lookups performed by
/// [`compile_program`].
pub fn compile_typed_program(
    typed: &TypedProgram,
    module_name: &str,
) -> Result<String, Vec<CodegenError>> {
    let context = Context::create();
    let mut codegen = Codegen::new(&context, module_name);
    codegen.load_typed_program(typed);
    codegen.compile_to_ir(&typed.program)
}

/// Compile directly to a binary (legacy — AST only).
pub fn compile_and_emit(
    program: &Program,
    module_name: &str,
    output: &Path,
) -> Result<(), Vec<CodegenError>> {
    let context = Context::create();
    let mut codegen = Codegen::new(&context, module_name);
    codegen.compile(program)?;
    codegen.verify().map_err(|e| vec![e])?;
    module_to_binary(&context, codegen.module(), output).map_err(|e| {
        vec![CodegenError::LlvmError {
            message: format!("Failed to emit binary: {}", e),
        }]
    })
}

/// Compile a TypedProgram directly to a binary.
pub fn compile_typed_program_to_binary(
    typed: &TypedProgram,
    module_name: &str,
    output: &Path,
) -> Result<(), Vec<CodegenError>> {
    let context = Context::create();
    let mut codegen = Codegen::new(&context, module_name);
    codegen.load_typed_program(typed);
    codegen.compile(&typed.program)?;
    codegen.verify().map_err(|e| vec![e])?;
    module_to_binary(&context, codegen.module(), output).map_err(|e| {
        vec![CodegenError::LlvmError {
            message: format!("Failed to emit binary: {}", e),
        }]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Program, Span};

    /// Test that we can compile an empty program without errors.
    #[test]
    fn test_codegen_empty_program() {
        let program = Program::empty(Span::dummy());
        let result = compile_program(&program, "test_empty");
        assert!(result.is_ok());
    }

    /// Test that Codegen can be instantiated and is correctly initialized.
    #[test]
    fn test_codegen_creation() {
        let context = Context::create();
        let codegen = Codegen::new(&context, "test");
        assert_eq!(
            codegen.scope.depth(),
            1,
            "Codegen should start with global scope"
        );
    }

    /// Test that an empty program verifies as valid LLVM IR.
    #[test]
    fn test_empty_program_verifies() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");
        let program = Program::empty(Span::dummy());
        assert!(codegen.compile(&program).is_ok());
        assert!(codegen.verify().is_ok());
    }
}
