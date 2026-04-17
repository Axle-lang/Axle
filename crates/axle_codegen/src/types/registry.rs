//! Register and look up named types (structs / classes) and their
//! inheritance relationships.

use super::TypeMapper;
use crate::error::{CodegenError, internal_err};
use crate::emit::error_messages;
use axle_ast::types::AxleType;

impl<'ctx> TypeMapper<'ctx> {
    /// Register a named type (struct or class).
    pub(crate) fn register_struct(
        &mut self,
        name: String,
        struct_type: inkwell::types::StructType<'ctx>,
    ) {
        self.named_types.insert(name, struct_type);
    }

    /// Get a previously registered named type.
    pub(crate) fn get_struct(&self, name: &str) -> Option<inkwell::types::StructType<'ctx>> {
        self.named_types.get(name).copied()
    }

    /// Register a class's parent class.
    pub(crate) fn register_class_parent(&mut self, class_name: String, parent_name: String) {
        self.class_parents.insert(class_name, parent_name);
    }

    /// Mark a named type as a class (has vtable pointer).
    pub(crate) fn mark_as_class(&mut self, class_name: String) {
        self.class_names.insert(class_name);
    }

    /// Check if a named type is a class (has vtable pointer).
    pub(crate) fn is_class(&self, name: &str) -> bool {
        self.class_names.contains(name)
    }

    /// Get a class's parent class name.
    pub(crate) fn get_class_parent(&self, class_name: &str) -> Option<String> {
        self.class_parents.get(class_name).cloned()
    }

    /// Extract name from a Named type or return an error.
    ///
    /// Returns `Ok(String)` if the type is Named (or a pointer to a Named),
    /// `Err` otherwise.
    pub(crate) fn extract_named_type_name(
        &self,
        ty: &AxleType,
    ) -> Result<String, CodegenError> {
        match ty {
            AxleType::Named { name, .. } => Ok(name.clone()),
            AxleType::Pointer(inner) => match inner.as_ref() {
                AxleType::Named { name, .. } => Ok(name.clone()),
                _ => Err(internal_err(error_messages::ERR_FIELD_ACCESS_REQUIRES_NAMED)),
            },
            _ => Err(internal_err(error_messages::ERR_FIELD_ACCESS_REQUIRES_NAMED)),
        }
    }
}
