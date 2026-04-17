//! Codegen for `obj.field` — field-access reads.
//!
//! Prefers the sema-side `FieldResolution` entry (precomputed owner +
//! index + type) when available, falling back to a name-based lookup
//! for synthetic field accesses sema never walked.

use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::emit::error_messages;
use axle_ast::Expression;
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Codegen FieldAccess: load a field from a struct/class.
    ///
    /// Preferred path: `access_id` is looked up in
    /// `self.field_resolution`, giving (owner, index, type) without any
    /// string lookups. Falls back to the legacy name-based
    /// [`Self::find_field_index`] / [`Self::get_field_type`] path for
    /// synthetic field accesses that sema never saw (e.g. constructor
    /// bodies until T10 lands).
    pub fn codegen_field_access(
        &mut self,
        access_id: axle_common::NodeId,
        object: &Expression,
        field_name: &str,
        struct_type: &axle_ast::AxleType,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Try the sema-produced FieldResolution first.
        let resolved = self.field_resolution.get(access_id).cloned();

        let (owner_name, field_index, field_type, is_class) = match &resolved {
            Some(r) => {
                let is_class = self.type_mapper.is_class(&r.owner_name);
                // Sema's ResolvedField.field_index is the source-order
                // position (zero-based). Classes in LLVM carry a vtable
                // pointer at index 0, so shift every field index by 1
                // to match the struct layout `find_field_index` would
                // have returned.
                let llvm_index = if is_class { r.field_index + 1 } else { r.field_index };
                (r.owner_name.clone(), llvm_index, r.field_type.clone(), is_class)
            }
            None => {
                // Legacy fallback (synthetic expressions).
                let name = self.type_mapper.extract_named_type_name(struct_type)?;
                let is_class = self.type_mapper.is_class(&name);
                let idx = self.find_field_index(&name, field_name)?;
                let ty = self.get_field_type(&name, field_name)?;
                (name, idx, ty, is_class)
            }
        };

        // Codegen the object expression to get the struct pointer.
        // - Struct (value type): alloca IS the struct → use alloca directly.
        // - Class (reference type): alloca holds a heap pointer → load the pointer first.
        let obj_value = match &object.kind {
            axle_ast::ExpressionKind::Identifier(name) => {
                let alloca = self.scope.lookup_required(name, object.span)?;
                if is_class {
                    let ptr_type = self.context.ptr_type(inkwell::AddressSpace::default());
                    self.builder
                        .build_load(ptr_type, alloca, name)
                        .map_err(|_| crate::error::llvm_err("Failed to load class instance pointer"))?
                        .into()
                } else {
                    alloca.into()
                }
            }
            _ => self.codegen_expression(object)?,
        };

        let llvm_struct =
            self.type_mapper
                .get_struct(&owner_name)
                .ok_or(CodegenError::Internal {
                    message: format!("Unknown struct type: '{}'", owner_name),
                })?;

        let obj_ptr = if obj_value.is_pointer_value() {
            obj_value.into_pointer_value()
        } else {
            return Err(CodegenError::Internal {
                message: error_messages::ERR_FIELD_ON_NON_POINTER.to_string(),
            });
        };

        let field_ptr = self
            .builder
            .build_struct_gep(llvm_struct, obj_ptr, field_index, field_name)
            .map_err(|_| CodegenError::LlvmError {
                message: format!("Failed to get field pointer: {}", field_name),
            })?;

        let llvm_field_type = self.type_mapper.map_type(&field_type)?;

        self.builder
            .build_load(llvm_field_type, field_ptr, field_name)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_LOAD_FIELD))
    }

    /// Helper: Find field index by name in a struct declaration.
    pub fn find_field_index(
        &self,
        struct_name: &str,
        field_name: &str,
    ) -> Result<u32, CodegenError> {
        // For classes, the vtable pointer shift at index 0 is handled
        // transparently by TypeMapper (we registered fields without the
        // vtable).
        self.type_mapper
            .get_field_index(struct_name, field_name)
            .ok_or(CodegenError::Internal {
                message: format!("Field not found: {}.{}", struct_name, field_name),
            })
    }

    /// Helper: Get the type of a field in a struct.
    pub(crate) fn get_field_type(
        &self,
        struct_name: &str,
        field_name: &str,
    ) -> Result<axle_ast::AxleType, CodegenError> {
        self.type_mapper
            .get_field_type_by_name(struct_name, field_name)
            .ok_or(CodegenError::Internal {
                message: format!("Field type not found: {}.{}", struct_name, field_name),
            })
    }
}
