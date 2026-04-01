//! LLVM IR code generation for Axle language.
//!
//! Converts typed and safe AST into LLVM IR, then to machine code.

use axle_ast::Program;

/// LLVM code generator.
pub struct CodeGen {
    // TODO: Add LLVM context and module
}

impl CodeGen {
    /// Create a new code generator.
    pub fn new() -> Self {
        Self {
            // TODO: Initialize LLVM
        }
    }

    /// Generate LLVM IR from a program.
    pub fn generate(&self, program: &Program) -> Result<(), String> {
        Ok(())
    }
}

impl Default for CodeGen {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::context::Context;

    #[test]
    fn test_llvm_basic() {
        let context = Context::create();
        let module = context.create_module("test");
        let builder = context.create_builder();

        // Create a simple function main() -> i32
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let function = module.add_function("main", fn_type, None);
        let entry = context.append_basic_block(function, "entry");
        builder.position_at_end(entry);
        builder
            .build_return(Some(&i32_type.const_int(0, false)))
            .unwrap();

        // Verify the module is valid
        assert!(module.verify().is_ok());
    }

    #[test]
    fn test_codegen_creation() {
        let _generator = CodeGen::new();
    }
}
