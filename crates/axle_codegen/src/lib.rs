//! LLVM IR code generation for Axle language.
//!
//! Converts typed and safe AST into LLVM IR, then to native machine
//! code. The public entry point is the [`Compiler`] builder; see its
//! module-level docs for usage.

pub mod binary;
pub mod codegen;
mod compiler;
pub mod error;
pub(crate) mod helpers;
pub(crate) mod emit;
pub mod hir_codegen;
pub(crate) mod runtime;
pub(crate) mod scope;
pub mod target;
pub(crate) mod types;

pub use binary::{ir_to_binary, module_to_binary};
pub use codegen::Codegen;
pub use compiler::Compiler;
pub use error::CodegenError;
pub use target::{Arch, Platform, TargetSpec};

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Program, Span};
    use inkwell::context::Context;

    /// Test that we can compile an empty program without errors.
    #[test]
    fn test_codegen_empty_program() {
        let program = Program::empty(Span::dummy());
        let result = Compiler::new("test_empty").compile_ast_to_ir(&program);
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
