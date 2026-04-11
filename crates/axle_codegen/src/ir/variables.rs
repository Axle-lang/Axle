//! Variable and memory management code generation.
//!
//! Handles variable declarations, defer statements, free operations, and deferred cleanup.

use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::ir::error_messages;
use axle_ast::{Expression, Statement};
use axle_common::abi::fn_name;
use axle_common::NodeKey;
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Look up inferred type for a variable from type_map.
    fn lookup_inferred_type(
        &self,
        var_name: &str,
        span: axle_common::Span,
    ) -> Result<axle_ast::AxleType, CodegenError> {
        let key = NodeKey::new(span.start);
        self.type_map
            .get(&key)
            .cloned()
            .ok_or(CodegenError::Internal {
                message: format!(
                    "Type for variable '{}' not found in type_map at span {:?}",
                    var_name, span
                ),
            })
    }

    /// Codegen for variable declarations with optional initialization.
    pub(crate) fn codegen_variable_decl(
        &mut self,
        var: &axle_ast::declaration::VariableDecl,
    ) -> Result<(), CodegenError> {
        // Get variable type - explicit type annotation takes precedence
        let var_type = if let Some(ty) = &var.var_type {
            if ty == &axle_ast::AxleType::Inferred {
                // Type is inferred, look it up from type_map
                self.lookup_inferred_type(&var.name, var.span)?
            } else {
                // Explicit type annotation - use it directly
                ty.clone()
            }
        } else {
            // No type annotation, must infer from initializer
            self.lookup_inferred_type(&var.name, var.span)?
        };

        let alloca = self.create_entry_block_alloca(&var.name, &var_type)?;

        if let Some(init) = &var.initializer {
            let value = self.codegen_expression(init)?;
            self.builder
                .build_store(alloca, value)
                .map_err(|_| llvm_err("Failed to store variable initializer"))?;
        }

        self.scope.define(var.name.clone(), alloca);
        Ok(())
    }

    /// Codegen for defer statements (push to defer stack for LIFO cleanup).
    pub(crate) fn codegen_defer(&mut self, deferred: &Statement) -> Result<(), CodegenError> {
        // Defer handling: evaluate any initialization now, store cleanup action.
        // For MVP, we defer Free statements by extracting the pointer.
        use axle_ast::StatementKind;
        match &deferred.kind {
            StatementKind::Free(expr) => {
                let ptr = self.codegen_expression(expr)?;
                if let Some(defer_frame) = self.defer_stack.last_mut() {
                    defer_frame.push(crate::codegen::DeferAction {
                        ptr: ptr.into_pointer_value(),
                    });
                }
                Ok(())
            }
            _ => Err(CodegenError::Internal {
                message: error_messages::ERR_ONLY_DEFER_FREE.to_string(),
            }),
        }
    }

    /// Codegen for free statements.
    pub(crate) fn codegen_free(&mut self, expr: &axle_ast::Expression) -> Result<(), CodegenError> {
        let ptr = self.codegen_expression(expr)?;
        let free_fn = self.get_runtime_function(fn_name::FREE)?;

        self.builder
            .build_call(free_fn, &[ptr.into()], "")
            .map_err(|_| llvm_err("Failed to emit free call"))?;

        Ok(())
    }

    /// Emit deferred cleanup operations in LIFO order and pop the defer frame.
    ///
    /// Processes all deferred actions (Free statements) that were queued during
    /// the current scope, emitting them in reverse order (LIFO).
    pub(crate) fn emit_defers(&mut self) -> Result<(), CodegenError> {
        if let Some(defer_frame) = self.defer_stack.pop() {
            for defer in defer_frame.iter().rev() {
                let free_fn = self.get_runtime_function(fn_name::FREE)?;

                self.builder
                    .build_call(free_fn, &[defer.ptr.into()], "")
                    .map_err(|_| llvm_err("Failed to emit deferred free call"))?;
            }
        }
        Ok(())
    }

    /// Codegen unset statement: mark a variable as invalid.
    pub(crate) fn codegen_unset_stmt(
        &mut self,
        name: &str,
        span: axle_common::Span,
    ) -> Result<(), CodegenError> {
        let _ptr = self.scope.lookup_required(name, span)?;

        // Store null/zero value
        let expr = Expression::new(axle_ast::ExpressionKind::Identifier(name.to_string()), span);
        self.codegen_unset(&expr)?;
        Ok(())
    }

    /// Codegen unset expression: return the null/zero value of a variable's type.
    pub fn codegen_unset(
        &mut self,
        target: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if let axle_ast::ExpressionKind::Identifier(name) = &target.kind {
            let ptr = self.scope.lookup_required(name, target.span)?;

            // Get the variable type
            let var_type = self.get_expr_type(target)?;
            let _llvm_type = self.type_mapper.map_type(&var_type)?;

            // Store null/zero value
            let null_val = match var_type {
                axle_ast::AxleType::Pointer(_) => self
                    .context
                    .ptr_type(Default::default())
                    .const_null()
                    .into(),
                _ => self.type_mapper.default_value(&var_type)?,
            };

            self.builder
                .build_store(ptr, null_val)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_STORE_UNSET))?;

            Ok(null_val)
        } else {
            Err(CodegenError::Internal {
                message: error_messages::ERR_UNSET_ONLY_VARIABLES.to_string(),
            })
        }
    }
}
