//! `codegen_identifier` — variable-reference loading, with
//! implicit-self fallback for synthesised methods.
use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use axle_ast::{Expression, ExpressionKind};
use inkwell::values::BasicValueEnum;
impl<'ctx> Codegen<'ctx> {
    pub(super) fn codegen_identifier(
        &mut self,
        name: &str,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Implicit-self fallback: inside a synthesised method, `name`
        // may be a field of `self` with no corresponding local binding.
        // Mirror the sema rule (see expr_identifier::lookup_implicit_self_field)
        // by emitting a GEP-load on `self` when we have a `self` binding
        // and no local one.
        if self.scope.lookup(name).is_none() {
            if let Some(self_binding) = self.scope.lookup_binding("self").cloned() {
                let struct_name =
                    self.type_mapper.extract_named_type_name(&self_binding.ty).unwrap_or_else(|_| String::new());
                if !struct_name.is_empty() && self.type_mapper.is_class(&struct_name) {
                    // Load the actual class pointer from the self alloca.
                    let ptr_ty = self.context.ptr_type(inkwell::AddressSpace::default());
                    let self_ptr = self
                        .builder
                        .build_load(ptr_ty, self_binding.alloca, "self")
                        .map_err(|_| llvm_err("Failed to load self"))?
                        .into_pointer_value();
                    let llvm_struct = self.type_mapper.get_struct(&struct_name).ok_or(
                        CodegenError::Internal {
                            message: format!("Unknown struct: {}", struct_name),
                        },
                    )?;
                    if let Some(idx) = self.type_mapper.get_field_index(&struct_name, name) {
                        let field_ptr = self
                            .builder
                            .build_struct_gep(llvm_struct, self_ptr, idx, name)
                            .map_err(|_| llvm_err("Failed to GEP self field"))?;
                        let field_ty = self
                            .type_mapper
                            .get_field_type_by_name(&struct_name, name)
                            .ok_or(CodegenError::Internal {
                                message: format!(
                                    "Field '{}' not found on class '{}'",
                                    name, struct_name
                                ),
                            })?;
                        let llvm_field_ty = self.type_mapper.map_type(&field_ty)?;
                        return self
                            .builder
                            .build_load(llvm_field_ty, field_ptr, name)
                            .map_err(|_| llvm_err("Failed to load self.field"))
                            .map(|v| v.into());
                    }
                }
            }
        }
        let ptr = self.scope.lookup_required(name, expr.span)?;
        // IMPORTANT: For identifiers, we cannot trust type_map because compound expressions
        // (like binary operations) may have the same span.start as their operand identifiers.
        // Get the identifier's resolved type from semantic analysis.
        let resolved_type = self
            .get_expr_type(expr)
            .map_err(|_| CodegenError::Internal {
                message: format!(
                    "Cannot determine type for identifier '{}' at span {:?}. \
                    Variable exists in scope but type information is missing.",
                    name, expr.span
                ),
            })?;
        // Class instances are stored as pointers in scope (reference semantics).
        // Load as `ptr` instead of as the full struct type.
        let llvm_type = if let axle_ast::AxleType::Named { name: type_name, .. } = &resolved_type {
            if self.type_mapper.is_class(type_name) {
                // Class instances are stored as pointers; load the ptr, not the struct
                inkwell::types::BasicTypeEnum::PointerType(
                    self.context.ptr_type(inkwell::AddressSpace::default()),
                )
            } else {
                self.type_mapper.map_type(&resolved_type)?
            }
        } else {
            self.type_mapper.map_type(&resolved_type)?
        };
        self.builder.build_load(llvm_type, ptr, name).map_err(|_| {
            llvm_err(format!(
                "Failed to load variable '{}' of type {:?}",
                name, resolved_type
            ))
        })
    }
}
