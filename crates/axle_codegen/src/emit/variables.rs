//! Variable and memory management code generation.
//!
//! Handles variable declarations, defer statements, free operations, and deferred cleanup.

use crate::codegen::Codegen;
use crate::error::{internal_err, llvm_err, CodegenError};
use crate::emit::error_messages;
use axle_ast::{Expression, Statement};
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Fetch the inferred type for a variable declaration from its
    /// initializer's `resolved_type` (populated by sema).
    fn lookup_inferred_type(
        &self,
        var: &axle_ast::declaration::VariableDecl,
    ) -> Result<axle_ast::AxleType, CodegenError> {
        var.initializer
            .as_ref()
            .and_then(|init| init.resolved_type.clone())
            .ok_or_else(|| {
                internal_err(format!(
                    "Type for variable '{}' could not be inferred: initializer has no resolved_type",
                    var.name
                ))
            })
    }

    /// Widen / narrow an integer value to match the alloca's declared
    /// integer type. Axle's parser always types a bare integer literal
    /// as i32, so `let x : i64 = 42` would otherwise store an i32 into
    /// an i64 slot. We detect the size mismatch and emit a sext (for
    /// signed widening) or trunc (narrowing) before the store.
    ///
    /// Non-integer types fall through unchanged — float, pointer,
    /// struct stores are handled by the normal build_store path.
    pub(crate) fn coerce_int_to_declared(
        &self,
        value: BasicValueEnum<'ctx>,
        declared: &axle_ast::AxleType,
        debug_name: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if !value.is_int_value() {
            return Ok(value);
        }
        if !self.type_mapper.is_integer_type(declared) {
            return Ok(value);
        }
        let src = value.into_int_value();
        let src_ty = src.get_type();
        let dst_basic = self.type_mapper.map_type(declared)?;
        let dst_ty = match dst_basic {
            inkwell::types::BasicTypeEnum::IntType(t) => t,
            _ => return Ok(value),
        };
        let src_bits = src_ty.get_bit_width();
        let dst_bits = dst_ty.get_bit_width();
        if src_bits == dst_bits {
            return Ok(value);
        }
        if src_bits < dst_bits {
            let ext = self
                .builder
                .build_int_s_extend(src, dst_ty, &format!("{}_sext", debug_name))
                .map_err(|_| llvm_err("Failed to sign-extend integer"))?;
            return Ok(ext.into());
        }
        let trunc = self
            .builder
            .build_int_truncate(src, dst_ty, &format!("{}_trunc", debug_name))
            .map_err(|_| llvm_err("Failed to truncate integer"))?;
        Ok(trunc.into())
    }

    /// Codegen for variable declarations with optional initialization.
    pub(crate) fn codegen_variable_decl(
        &mut self,
        var: &axle_ast::declaration::VariableDecl,
    ) -> Result<(), CodegenError> {
        // Get variable type - explicit type annotation takes precedence
        let var_type = if let Some(ty) = &var.var_type {
            if ty == &axle_ast::AxleType::Inferred {
                // Type is inferred: read it off the initializer's resolved_type.
                self.lookup_inferred_type(var)?
            } else {
                // Explicit type annotation - use it directly
                ty.clone()
            }
        } else {
            // No type annotation, must infer from initializer
            self.lookup_inferred_type(var)?
        };

        // Class instances are reference types (like Java): store as pointer alloca.
        // `new ClassName(...)` returns a heap pointer; the alloca must hold a ptr.
        let alloca_type = if let axle_ast::AxleType::Named { name, .. } = &var_type {
            if self.type_mapper.is_class(name) {
                axle_ast::AxleType::Pointer(Box::new(var_type.clone()))
            } else {
                var_type.clone()
            }
        } else {
            var_type.clone()
        };
        let alloca = self.create_entry_block_alloca(&var.name, &alloca_type)?;

        if let Some(init) = &var.initializer {
            let value = self.codegen_expression(init)?;
            // Integer-literal widening: `let x : i64 = 42` parses the
            // literal as i32 but we must sign-extend before storing
            // into an i64 alloca. Same for narrower→wider int casts.
            let value = self.coerce_int_to_declared(value, &alloca_type, &var.name)?;
            self.builder
                .build_store(alloca, value)
                .map_err(|_| llvm_err(error_messages::ERR_STORE_VAR_INIT))?;
        }

        // Store the full binding so identifier-load sites don't need to
        // re-resolve the variable's type via get_expr_type.
        self.scope.define_binding(
            var.name.clone(),
            crate::scope::VariableBinding {
                alloca,
                ty: alloca_type.clone(),
                mutability: var.mutability.clone(),
            },
        );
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
    pub(crate) fn codegen_free(&mut self, expr: &Expression) -> Result<(), CodegenError> {
        let ptr = self.codegen_expression(expr)?;
        self.emit_free_ptr(ptr.into_pointer_value(), "", error_messages::ERR_EMIT_FREE)
    }

    /// Emit deferred cleanup operations in LIFO order and pop the defer frame.
    ///
    /// Processes all deferred actions (Free statements) that were queued during
    /// the current scope, emitting them in reverse order (LIFO).
    pub(crate) fn emit_defers(&mut self) -> Result<(), CodegenError> {
        if let Some(defer_frame) = self.defer_stack.pop() {
            for defer in defer_frame.iter().rev() {
                self.emit_free_ptr(defer.ptr, "", error_messages::ERR_EMIT_DEFERRED_FREE)?;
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
        let expr = Expression::new(axle_ast::ExpressionKind::Identifier(name.to_string()), span, axle_common::NodeId::synthetic());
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
