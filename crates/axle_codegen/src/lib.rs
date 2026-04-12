//! LLVM IR code generation for Axle language.
//!
//! Converts typed and safe AST into LLVM IR, then to native machine code.

pub mod codegen;
pub mod emit;
pub mod error;
pub(crate) mod ir;
pub(crate) mod runtime;
pub(crate) mod scope;
pub mod target;
pub(crate) mod types;

pub use codegen::Codegen;
pub use emit::{ir_to_binary, module_to_binary};
pub use error::CodegenError;
pub use target::{Arch, Platform, TargetSpec};

use axle_ast::{AxleType, Program};
use axle_common::NodeKey;
use inkwell::context::Context;
use std::collections::HashMap;
use std::path::Path;

/// Compile an Axle program to LLVM IR.
pub fn compile_program(program: &Program, module_name: &str) -> Result<String, Vec<CodegenError>> {
    compile_program_with_types(program, module_name, &HashMap::new())
}

/// Compile an Axle program with type map information from semantic analysis.
pub fn compile_program_with_types(
    program: &Program,
    module_name: &str,
    type_map: &HashMap<NodeKey, AxleType>,
) -> Result<String, Vec<CodegenError>> {
    let context = Context::create();
    let mut codegen = Codegen::new_with_types(&context, module_name, type_map.clone());
    codegen.compile_to_ir(program)
}

/// Compile directly to a binary, bypassing the IR string round-trip.
pub fn compile_and_emit(
    program: &Program,
    module_name: &str,
    type_map: &HashMap<NodeKey, AxleType>,
    output: &Path,
) -> Result<(), Vec<CodegenError>> {
    let context = Context::create();
    let mut codegen = Codegen::new_with_types(&context, module_name, type_map.clone());
    codegen.compile(program)?;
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
