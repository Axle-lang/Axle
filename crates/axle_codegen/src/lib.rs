//! LLVM IR code generation for Axle language.
//!
//! Converts typed and safe AST into LLVM IR, then to native machine code.
//!
//! # Architecture
//!
//! The codegen pipeline follows a multi-pass approach:
//! 1. Declare all runtime functions (malloc, free, print, etc.)
//! 2. Declare all user-defined types (structs, classes)
//! 3. Declare all user-defined functions (signatures only)
//! 4. Generate function bodies (in topological order)
//! 5. Optimize and emit machine code
//!
//! # LLVM Integration
//!
//! Uses `inkwell` for safe bindings to LLVM 18. Each Axle type maps to a specific LLVM type,
//! and expressions are compiled recursively to LLVM instructions.

pub mod codegen;
pub mod types;
pub mod expressions;
pub mod statements;
pub mod functions;
pub mod runtime;
pub mod error;
pub mod integration_tests;

pub use codegen::Codegen;
pub use error::CodegenError;
pub use types::TypeMapper;
pub use runtime::declare_runtime_functions;

use axle_ast::Program;
use inkwell::context::Context;

/// Compile an Axle program to LLVM IR and optionally to native binary.
pub fn compile_program(program: &Program, module_name: &str) -> Result<String, Vec<CodegenError>> {
    let context = Context::create();
    let mut codegen = Codegen::new(&context, module_name);

    // Run the multi-pass compilation
    codegen.compile(program)?;

    // Return the generated LLVM IR as string
    Ok(codegen.module().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Program, Declaration, DeclarationKind, FunctionDecl, Block};

    #[test]
    fn test_codegen_empty_program() {
        let program = Program {
            declarations: vec![],
        };
        let result = compile_program(&program, "test_empty");
        assert!(result.is_ok());
    }

    #[test]
    fn test_codegen_creation() {
        let context = Context::create();
        let _codegen = Codegen::new(&context, "test");
    }
}
