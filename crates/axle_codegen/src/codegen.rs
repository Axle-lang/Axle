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
use axle_sema::ir::{CallGraph, FieldResolution, OwnershipMap};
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
    /// Currently codegen'd function (None at global scope).
    pub(crate) current_function: Option<FunctionValue<'ctx>>,
    /// Break/continue targets (stack for nested loops).
    pub(crate) loop_context: Vec<LoopContext<'ctx>>,
    /// Deferred operations per scope (LIFO).
    pub(crate) defer_stack: Vec<Vec<DeferAction<'ctx>>>,
    /// Lambda function counter for generating unique names.
    pub(crate) lambda_counter: usize,
    /// Parameter types for the current function being codegenned (name → type).
    /// Used to resolve parameter types in synthetic functions that semantic analysis never saw.
    pub(crate) current_param_types: HashMap<String, AxleType>,
    /// Sema-produced FieldAccess resolutions keyed by NodeId. Fed from
    /// `TypedProgram.field_resolution` via [`Codegen::load_typed_program`].
    pub(crate) field_resolution: FieldResolution,
    /// Sema-produced CallGraph keyed by NodeId. Fed from
    /// `TypedProgram.call_graph` via [`Codegen::load_typed_program`].
    pub(crate) call_graph: CallGraph,
    /// Sema-produced ownership decisions keyed by NodeId. Fed from
    /// `TypedProgram.ownership_map`.
    pub(crate) ownership_map: OwnershipMap,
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
            current_function: None,
            loop_context: Vec::new(),
            defer_stack: vec![Vec::new()], // Start with one global defer frame
            lambda_counter: 0,
            current_param_types: HashMap::new(),
            field_resolution: FieldResolution::new(),
            call_graph: CallGraph::new(),
            ownership_map: OwnershipMap::new(),
        }
    }

    /// Load sema auxiliary maps from a [`TypedProgram`] so codegen can
    /// resolve FieldAccess / FunctionCall / allocation decisions via
    /// NodeId lookups instead of re-walking the AST.
    pub fn load_typed_program(&mut self, typed: &axle_sema::TypedProgram) {
        self.field_resolution = typed.field_resolution.clone();
        self.call_graph = typed.call_graph.clone();
        self.ownership_map = typed.ownership_map.clone();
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

        // Pass 3b: historically codegenned the side-band
        // `pending_constructors`. Since T10 sema synthesises constructors
        // as top-level FunctionDecls, they are handled by the main
        // Pass 3 loop above. This block is left as a placeholder so
        // the error propagation shape downstream is unchanged.
        if !errors.is_empty() {
            return Err(errors);
        }

        Ok(())
    }

    /// Get the generated LLVM module.
    pub fn module(&self) -> &Module<'ctx> {
        &self.module
    }

    /// The module's name, as an `&str`.
    ///
    /// LLVM stores the module name as a C string; we passed an `&str`
    /// to `create_module` at construction, so the bytes are valid
    /// UTF-8 by invariant — this helper encodes that invariant in one
    /// place rather than each call site doing a defensive `unwrap_or("")`
    /// that silently hides any real corruption.
    pub(crate) fn module_name(&self) -> &str {
        self.module
            .get_name()
            .to_str()
            .expect("module name is valid UTF-8 by construction")
    }

    /// Verify that the generated LLVM module is well-formed.
    /// Verify the generated LLVM module is valid.
    pub fn verify(&self) -> Result<(), CodegenError> {
        self.module.verify().map_err(|e| CodegenError::LlvmError {
            message: e.to_string(),
        })
    }

    /// Look up the resolved type of an expression.
    ///
    /// Primary source of truth (Phase B): `expr.resolved_type`, populated by
    /// sema for every visited expression. The remaining fallbacks cover
    /// synthetic expressions that sema hasn't walked yet — chiefly the bodies
    /// of class constructors, which are generated by codegen itself and
    /// therefore never received a `resolved_type` annotation. Those fallbacks
    /// will disappear in Phase F once constructors are synthesized during
    /// Pass 1 of sema.
    pub(crate) fn get_expr_type(
        &self,
        expr: &axle_ast::Expression,
    ) -> Result<AxleType, CodegenError> {
        // 1) Primary: resolved_type on the AST node.
        if let Some(ty) = &expr.resolved_type {
            return Ok(ty.clone());
        }

        // 2) Synthetic-expression fallbacks (constructor bodies, ...).
        //    These paths are *not* reached for code that sema walked.

        // FieldAccess: compute type from struct/class definition.
        if let axle_ast::ExpressionKind::FieldAccess { object, field } = &expr.kind {
            let obj_type = self.get_expr_type(object)?;
            return self.get_field_type_from_object(&obj_type, field, expr.span);
        }

        // IndexAccess: derive from element/pointee type.
        if let axle_ast::ExpressionKind::IndexAccess { object, .. } = &expr.kind {
            let obj_type = self.get_expr_type(object)?;
            return match obj_type {
                AxleType::Array { element_type, .. } => Ok(*element_type),
                AxleType::Pointer(inner) => Ok(*inner),
                other => Ok(other),
            };
        }

        // This / identifier: current function's parameter map (synthetic ctors).
        if let axle_ast::ExpressionKind::This = &expr.kind {
            if let Some(ty) = self.current_param_types.get(crate::ir::labels::SELF) {
                return Ok(ty.clone());
            }
        }
        if let axle_ast::ExpressionKind::Identifier(name) = &expr.kind {
            if let Some(ty) = self.current_param_types.get(name) {
                return Ok(ty.clone());
            }
        }

        Err(crate::error::type_not_found_err(expr))
    }

    /// Helper: Get the type of a field from an object type.
    fn get_field_type_from_object(
        &self,
        obj_type: &AxleType,
        field_name: &str,
        _span: axle_ast::Span,
    ) -> Result<AxleType, CodegenError> {
        // Normalize the type (unwrap Pointer if needed)
        let normalized = match obj_type {
            AxleType::Pointer(inner) => inner.as_ref(),
            other => other,
        };

        // Extract struct name
        let struct_name = match normalized {
            AxleType::Named { name, .. } => name,
            _ => return Err(CodegenError::Internal {
                message: format!("Cannot access field on non-struct type: {:?}", obj_type),
            }),
        };

        // Look up the field type from the struct definition
        self.get_field_type(struct_name, field_name)
    }

    /// Compile a program and return LLVM IR as a string.
    /// This method orchestrates compile() → verify() → print_to_string().
    pub fn compile_to_ir(&mut self, program: &Program) -> Result<String, Vec<CodegenError>> {
        self.compile(program)?;
        self.verify().map_err(|e| vec![e])?;
        Ok(self.module().print_to_string().to_string())
    }

    /// Retrieve a runtime function by key from the runtime functions map.
    ///
    /// Consolidates the pattern `runtime_fns.get(key).copied().ok_or(...)` into
    /// a single lookup with standardized error handling.
    ///
    /// # Arguments
    /// * `fn_key` - The key identifying the runtime function (e.g., `fn_name::MALLOC`)
    ///
    /// # Returns
    /// - `Ok(FunctionValue)` if the function is declared
    /// - `Err(CodegenError::Internal)` if the function is not found
    pub(crate) fn get_runtime_function(
        &self,
        fn_key: &str,
    ) -> Result<inkwell::values::FunctionValue<'ctx>, CodegenError> {
        self.runtime_fns
            .get(fn_key)
            .copied()
            .ok_or(CodegenError::Internal {
                message: format!("{} runtime function not declared", fn_key),
            })
    }

    /// Call a runtime function and extract the return value.
    ///
    /// Consolidates the pattern `get_runtime_function + build_call + try_as_basic_value`.
    /// This is used when we expect a function to return a value (not void).
    ///
    /// # Arguments
    /// * `fn_key` - The key identifying the runtime function
    /// * `args` - Arguments to pass to the function
    /// * `call_label` - Label for the call instruction
    /// * `error_msg` - Error message if the call fails
    ///
    /// # Returns
    /// - `Ok(BasicValueEnum)` with the function's return value
    /// - `Err` if the function call fails or returns void
    pub(crate) fn call_runtime_fn_returning_value(
        &mut self,
        fn_key: &str,
        args: &[inkwell::values::BasicMetadataValueEnum<'ctx>],
        call_label: &str,
        error_msg: &str,
    ) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
        let func = self.get_runtime_function(fn_key)?;
        self.builder
            .build_call(func, args, call_label)
            .map_err(|_| crate::error::llvm_err(error_msg))?
            .try_as_basic_value()
            .left()
            .ok_or_else(|| CodegenError::Internal {
                message: format!("{} returned void unexpectedly", fn_key),
            })
    }

    /// Require current function context, or return a contextual error.
    ///
    /// Used throughout the codegen to enforce that certain operations (loops,
    /// control flow) can only be performed inside a function body.
    ///
    /// # Arguments
    /// * `context` - Error message explaining what operation failed
    ///
    /// # Returns
    /// - `Ok(FunctionValue)` if we're currently inside a function
    /// - `Err` if no current function is set
    pub(crate) fn require_current_function(
        &self,
        context: &str,
    ) -> Result<inkwell::values::FunctionValue<'ctx>, CodegenError> {
        self.current_function.ok_or(CodegenError::Internal {
            message: context.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Program, Span};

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
