//! Core code generator orchestration.

use crate::error::CodegenError;
use crate::runtime::declare_runtime_functions;
use crate::types::TypeMapper;
use axle_ast::{Declaration, DeclarationKind, Program};
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::Module;
use std::collections::HashMap;

/// Main code generator.
pub struct Codegen<'ctx> {
    pub context: &'ctx Context,
    pub module: Module<'ctx>,
    pub builder: Builder<'ctx>,
    pub type_mapper: TypeMapper<'ctx>,

    // Lookup tables
    pub variables: HashMap<String, inkwell::values::PointerValue<'ctx>>,
    pub functions: HashMap<String, inkwell::values::FunctionValue<'ctx>>,
    pub runtime_functions: HashMap<String, inkwell::values::FunctionValue<'ctx>>,
    pub string_constants: HashMap<String, inkwell::values::GlobalValue<'ctx>>,

    // Current context
    pub current_function: Option<inkwell::values::FunctionValue<'ctx>>,
}

impl<'ctx> Codegen<'ctx> {
    /// Create a new code generator.
    pub fn new(context: &'ctx Context, module_name: &str) -> Self {
        let module = context.create_module(module_name);
        let builder = context.create_builder();
        let type_mapper = TypeMapper::new(context);

        let runtime_functions = declare_runtime_functions(context, &module);

        Self {
            context,
            module,
            builder,
            type_mapper,
            variables: HashMap::new(),
            functions: HashMap::new(),
            runtime_functions,
            string_constants: HashMap::new(),
            current_function: None,
        }
    }

    /// Compile a program to LLVM IR.
    pub fn compile(&mut self, program: &Program) -> Result<(), Vec<CodegenError>> {
        let mut errors = Vec::new();

        // Pass 1: Declare all types (structs, classes)
        for decl in &program.declarations {
            if let DeclarationKind::Struct(_s) = &decl.kind {
                // TODO: Declare struct types
            }
            if let DeclarationKind::Class(_c) = &decl.kind {
                // TODO: Declare class types
            }
        }

        // Pass 2: Declare all function signatures
        for decl in &program.declarations {
            if let DeclarationKind::Function(f) = &decl.kind {
                if let Err(e) = self.declare_function(f) {
                    errors.push(e);
                }
            }
        }

        if !errors.is_empty() {
            return Err(errors);
        }

        // Pass 3: Generate function bodies
        for decl in &program.declarations {
            if let DeclarationKind::Function(f) = &decl.kind {
                if let Err(e) = self.codegen_function(f) {
                    errors.push(e);
                }
            }
        }

        if !errors.is_empty() {
            return Err(errors);
        }

        Ok(())
    }

    /// Get the generated LLVM module.
    pub fn module(&self) -> &Module<'ctx> {
        &self.module
    }

    /// Verify the generated module.
    pub fn verify(&self) -> Result<(), String> {
        self.module.verify().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Block, FunctionDecl};
    use axle_ast::types::AxleType;
    use axle_ast::span::Span;

    #[test]
    fn test_codegen_empty_program() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");
        let program = Program {
            declarations: vec![],
        };
        assert!(codegen.compile(&program).is_ok());
    }

    #[test]
    fn test_codegen_simple_function() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        let func = FunctionDecl {
            name: "test".to_string(),
            params: vec![],
            return_type: AxleType::I32,
            body: Block { statements: vec![] },
            span: Span::new(0, 1),
        };

        let decl = Declaration {
            kind: DeclarationKind::Function(Box::new(func)),
            span: Span::new(0, 1),
        };

        let program = Program {
            declarations: vec![decl],
        };

        assert!(codegen.compile(&program).is_ok());
    }

    #[test]
    fn test_module_verification() {
        let context = Context::create();
        let codegen = Codegen::new(&context, "test");
        assert!(codegen.verify().is_ok());
    }

    #[test]
    fn test_runtime_functions_declared() {
        let context = Context::create();
        let codegen = Codegen::new(&context, "test");

        assert!(codegen.runtime_functions.contains_key("malloc"));
        assert!(codegen.runtime_functions.contains_key("free"));
        assert!(codegen.runtime_functions.contains_key("memcpy"));
        assert!(codegen.runtime_functions.contains_key("memset"));
        assert!(codegen.runtime_functions.contains_key("printf"));
    }
}
