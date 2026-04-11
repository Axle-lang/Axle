//! Core code generator orchestration.
//!
//! The `Codegen` struct manages the multi-pass compilation from AST to LLVM IR:
//! 1. Declare all runtime functions (malloc, free, print, etc.)
//! 2. Declare all user-defined types (structs, classes)
//! 3. Declare all user-defined function signatures
//! 4. Generate function bodies
//!
//! State management:
//! - `scope` — variable bindings with proper shadowing
//! - `loop_context` — break/continue target blocks (stack for nested loops)
//! - `defer_stack` — deferred cleanup operations in LIFO order

use crate::error::CodegenError;
use crate::runtime::functions::declare_runtime_functions;
use crate::runtime::stdlib_ffi;
use crate::scope::ScopeStack;
use crate::target::TargetSpec;
use crate::types::TypeMapper;
use axle_ast::{AxleType, DeclarationKind, Program};
use axle_common::NodeKey;
use inkwell::basic_block::BasicBlock;
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::values::{FunctionValue, GlobalValue, PointerValue};
use std::collections::HashMap;

/// Context for break/continue statements in loops.
pub(crate) struct LoopContext<'ctx> {
    /// Basic block where `continue` jumps.
    pub(crate) continue_block: BasicBlock<'ctx>,
    /// Basic block where `break` jumps.
    pub(crate) break_block: BasicBlock<'ctx>,
}

/// Deferred cleanup operation (e.g., free() call).
pub(crate) struct DeferAction<'ctx> {
    /// Pointer to free (or other resource to clean up).
    pub(crate) ptr: PointerValue<'ctx>,
}

/// Main LLVM IR code generator.
pub struct Codegen<'ctx> {
    /// LLVM context (immutable reference, held for lifetime 'ctx).
    pub(crate) context: &'ctx Context,
    /// LLVM module being generated.
    pub(crate) module: Module<'ctx>,
    /// LLVM IR builder.
    pub(crate) builder: Builder<'ctx>,
    /// Type mapper for Axle → LLVM type conversions.
    pub(crate) type_mapper: TypeMapper<'ctx>,

    /// Variable scope stack (supports shadowing).
    pub(crate) scope: ScopeStack<'ctx>,

    /// All declared functions (name → LLVM function).
    pub(crate) functions: HashMap<String, FunctionValue<'ctx>>,
    /// Runtime functions (malloc, free, print, etc.).
    pub(crate) runtime_fns: HashMap<String, FunctionValue<'ctx>>,
    /// String literal constants (deduplicated).
    pub(crate) string_constants: HashMap<String, GlobalValue<'ctx>>,
    /// Type information from semantic analysis (span.start → resolved type).
    pub(crate) type_map: HashMap<NodeKey, AxleType>,

    /// Currently codegen'd function (None at global scope).
    pub(crate) current_function: Option<FunctionValue<'ctx>>,
    /// Break/continue targets (stack for nested loops).
    pub(crate) loop_context: Vec<LoopContext<'ctx>>,
    /// Deferred operations per scope (LIFO).
    pub(crate) defer_stack: Vec<Vec<DeferAction<'ctx>>>,
    /// Lambda function counter for generating unique names.
    pub(crate) lambda_counter: usize,
}

impl<'ctx> Codegen<'ctx> {
    /// Create a new code generator for the given module name with the host platform target.
    ///
    /// This is the standard entry point for native compilation.
    /// For cross-compilation, use `with_target()` instead.
    pub fn new(context: &'ctx Context, module_name: &str) -> Self {
        Self::with_target(context, module_name, TargetSpec::host())
    }

    /// Create a new code generator with an explicit target specification.
    ///
    /// Use this for cross-compilation or when you need to specify the target platform explicitly.
    ///
    /// # Arguments
    /// * `context` - LLVM context
    /// * `module_name` - Name for the generated module
    /// * `target` - Target platform specification (OS, architecture, LLVM triple)
    pub fn with_target(context: &'ctx Context, module_name: &str, target: TargetSpec) -> Self {
        let module = context.create_module(module_name);

        // Set the target triple for the specified platform
        let triple = inkwell::targets::TargetTriple::create(target.triple());
        module.set_triple(&triple);

        let builder = context.create_builder();
        let type_mapper = TypeMapper::new(context);
        let runtime_fns = declare_runtime_functions(context, &module);

        Self {
            context,
            module,
            builder,
            type_mapper,
            scope: ScopeStack::new(),
            functions: HashMap::new(),
            runtime_fns,
            string_constants: HashMap::new(),
            type_map: HashMap::new(),
            current_function: None,
            loop_context: Vec::new(),
            defer_stack: vec![Vec::new()], // Start with one global defer frame
            lambda_counter: 0,
        }
    }

    /// Create a new code generator with preloaded type information.
    ///
    /// Use this when you have type information from semantic analysis and want to
    /// set it up atomically instead of assigning after construction.
    ///
    /// # Arguments
    /// * `context` - LLVM context
    /// * `module_name` - Name for the generated module
    /// * `type_map` - Type information from semantic analysis
    pub fn new_with_types(
        context: &'ctx Context,
        module_name: &str,
        type_map: HashMap<NodeKey, AxleType>,
    ) -> Self {
        let mut codegen = Self::new(context, module_name);
        codegen.type_map = type_map;
        codegen
    }

    /// Compile a program to LLVM IR via a four-pass approach.
    ///
    /// # Passes
    /// 0. Declare stdlib FFI imports (extern "C" functions for Rust stdlib)
    /// 1. Declare all user-defined types (structs, classes)
    /// 2. Declare all user-defined function signatures
    /// 3. Generate function bodies
    ///
    /// # Errors
    /// Returns a list of all errors encountered. An error in any pass stops that pass,
    /// and subsequent passes are skipped.
    pub fn compile(&mut self, program: &Program) -> Result<(), Vec<CodegenError>> {
        let mut errors = Vec::new();

        // Pass 0: Declare stdlib FFI imports
        let stdlib_fns = stdlib_ffi::declare_stdlib_imports(self.context, &self.module, program);
        self.functions.extend(stdlib_fns);

        // Pass 1: Declare all types (structs, classes)
        for decl in &program.declarations {
            match &decl.kind {
                DeclarationKind::Struct(s) => {
                    if let Err(e) = self.declare_struct_type(s) {
                        errors.push(e);
                    }
                }
                DeclarationKind::Class(c) => {
                    if let Err(e) = self.declare_class_type(c) {
                        errors.push(e);
                    }
                }
                _ => {}
            }
        }
        if !errors.is_empty() {
            return Err(errors);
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

    /// Verify that the generated LLVM module is well-formed.
    /// Verify the generated LLVM module is valid.
    pub fn verify(&self) -> Result<(), CodegenError> {
        self.module.verify().map_err(|e| CodegenError::LlvmError {
            message: e.to_string(),
        })
    }

    /// Look up the resolved type of an expression from the type_map.
    /// The type_map is populated by semantic analysis and keyed by expression span.start.
    /// Looks up type information needed to generate correct LLVM IR for an expression.
    pub(crate) fn get_expr_type(
        &self,
        expr: &axle_ast::Expression,
    ) -> Result<AxleType, CodegenError> {
        let key = NodeKey::new(expr.span.start);

        // Try type_map first (primary source of truth from semantic analysis)
        if let Some(ty) = self.type_map.get(&key) {
            return Ok(ty.clone());
        }

        // Fallback to Expression's resolved_type (for unit tests and standalone expressions)
        if let Some(ty) = &expr.resolved_type {
            return Ok(ty.clone());
        }

        // Type information missing: likely a semantic analysis error
        Err(self.type_lookup_error(expr))
    }

    /// Helper: Format a detailed error when expression type information is missing.
    /// Includes expression kind for debugging semantic analysis issues.
    fn type_lookup_error(&self, expr: &axle_ast::Expression) -> CodegenError {
        CodegenError::Internal {
            message: format!(
                "Type not found for expression at byte offset {} (kind: {:?}). \
                This usually means semantic analysis didn't populate type information.",
                expr.span.start, expr.kind
            ),
        }
    }

    /// Compile a program and return LLVM IR as a string.
    /// This method orchestrates compile() → verify() → print_to_string().
    pub fn compile_to_ir(&mut self, program: &Program) -> Result<String, Vec<CodegenError>> {
        self.compile(program)?;
        self.verify().map_err(|e| vec![e])?;
        Ok(self.module().print_to_string().to_string())
    }

    /// Compile a program and emit directly to a native binary.
    /// This method orchestrates compile() → verify() → module_to_binary().
    pub fn compile_to_binary(
        &mut self,
        program: &Program,
        output: &std::path::Path,
    ) -> Result<(), Vec<CodegenError>> {
        self.compile(program)?;
        self.verify().map_err(|e| vec![e])?;
        crate::emit::module_to_binary(self.context, self.module(), output).map_err(|e| {
            vec![CodegenError::LlvmError {
                message: format!("Failed to emit binary: {}", e),
            }]
        })
    }

    /// Call a runtime function by name and return its value.
    ///
    /// This is the canonical way to call runtime functions (malloc, free, etc.).
    /// It handles lookup, error reporting, and return value extraction uniformly.
    ///
    /// # Arguments
    /// * `name` - Name of the runtime function (e.g., from `axle_common::abi::fn_name`)
    /// * `args` - Arguments to pass to the function
    /// * `label` - Human-readable label for the call instruction
    ///
    /// # Errors
    /// Returns an error if the runtime function is not declared or if the call fails.
    pub(crate) fn call_runtime(
        &mut self,
        name: &str,
        args: &[inkwell::values::BasicMetadataValueEnum<'ctx>],
        label: &str,
    ) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
        // Look up the runtime function
        let fn_val = self
            .runtime_fns
            .get(name)
            .copied()
            .ok_or(CodegenError::Internal {
                message: format!("{} runtime function not declared", name),
            })?;

        // Emit the call
        let call_result = self
            .builder
            .build_call(fn_val, args, label)
            .map_err(|_| CodegenError::LlvmError {
                message: format!("Failed to emit call to {}", name),
            })?;

        // Extract the return value (fails if function returns void)
        call_result
            .try_as_basic_value()
            .left()
            .ok_or(CodegenError::Internal {
                message: format!("{} returned void but value was expected", name),
            })
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Program, Span};

    /// Test that an empty program compiles without errors.
    #[test]
    fn test_codegen_empty_program() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");
        let program = Program::empty(Span::dummy());
        assert!(codegen.compile(&program).is_ok());
    }

    /// Test that module verification passes for an empty program.
    #[test]
    fn test_module_verification() {
        let context = Context::create();
        let codegen = Codegen::new(&context, "test");
        assert!(codegen.verify().is_ok());
    }

    /// Test that all runtime functions are declared and available.
    #[test]
    fn test_runtime_functions_declared() {
        let context = Context::create();
        let codegen = Codegen::new(&context, "test");

        assert!(codegen.runtime_fns.contains_key("malloc"));
        assert!(codegen.runtime_fns.contains_key("free"));
        assert!(codegen.runtime_fns.contains_key("memcpy"));
        assert!(codegen.runtime_fns.contains_key("memset"));
    }

    /// Test that the scope stack starts in a valid state.
    #[test]
    fn test_scope_initialized() {
        let context = Context::create();
        let codegen = Codegen::new(&context, "test");
        assert_eq!(
            codegen.scope.depth(),
            1,
            "Scope should start with global frame"
        );
    }

    /// Test that the loop context starts empty (no loops).
    #[test]
    fn test_loop_context_initialized() {
        let context = Context::create();
        let codegen = Codegen::new(&context, "test");
        assert!(
            codegen.loop_context.is_empty(),
            "Loop context should be empty initially"
        );
    }

    /// Test that defer stack starts with one frame.
    #[test]
    fn test_defer_stack_initialized() {
        let context = Context::create();
        let codegen = Codegen::new(&context, "test");
        assert_eq!(
            codegen.defer_stack.len(),
            1,
            "Defer stack should have global frame"
        );
    }
}
