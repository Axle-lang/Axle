//! Field metadata registration and lookup (by name and index), walking
//! the class-inheritance chain so inherited fields resolve transparently.

use super::{PTR_SIZE_BYTES, TypeMapper};
use axle_ast::types::AxleType;

impl<'ctx> TypeMapper<'ctx> {
    /// Register field metadata for a struct (names and types of fields).
    pub(crate) fn register_struct_fields(&mut self, name: String, fields: Vec<(String, AxleType)>) {
        // Compute size: sum of field sizes (for structs).
        let size: u64 = fields.iter().map(|(_, ty)| self.size_of_type(ty)).sum();
        self.struct_sizes.insert(name.clone(), size);
        self.struct_fields.insert(name, fields);
    }

    /// Register field metadata for a class (includes vtable pointer in size).
    pub(crate) fn register_class_fields(&mut self, name: String, fields: Vec<(String, AxleType)>) {
        // Compute size: vtable pointer + sum of field sizes.
        let fields_size: u64 = fields.iter().map(|(_, ty)| self.size_of_type(ty)).sum();
        let total_size = PTR_SIZE_BYTES + fields_size;
        self.struct_sizes.insert(name.clone(), total_size);
        self.struct_fields.insert(name, fields);
    }

    /// Find the index of a field by name in a struct/class.
    ///
    /// For classes, adds 1 to account for the vtable pointer at index 0.
    /// Walks the inheritance chain (`class_parents`) when the field isn't
    /// declared directly on `struct_name`, so inherited fields resolve
    /// transparently. The returned index is interpreted against the class
    /// whose body declares the field. Callers that need the owner name
    /// should use [`Self::resolve_owner_and_index`].
    pub(crate) fn get_field_index(&self, struct_name: &str, field_name: &str) -> Option<u32> {
        self.resolve_owner_and_index(struct_name, field_name)
            .map(|(_, idx)| idx)
    }

    /// Walk the inheritance chain and return `(owner_class, index)` for
    /// the first class in the chain that declares `field_name`.
    pub(crate) fn resolve_owner_and_index(
        &self,
        struct_name: &str,
        field_name: &str,
    ) -> Option<(String, u32)> {
        let mut current = Some(struct_name.to_string());
        while let Some(name) = current {
            if let Some(pos) = self
                .struct_fields
                .get(&name)
                .and_then(|fs| fs.iter().position(|(n, _)| n == field_name))
            {
                let idx = pos as u32;
                let offset = if self.is_class(&name) { idx + 1 } else { idx };
                return Some((name, offset));
            }
            current = self.get_class_parent(&name);
        }
        None
    }

    /// Get the type of a field by name in a struct/class.
    ///
    /// Walks the inheritance chain so inherited fields resolve.
    pub(crate) fn get_field_type_by_name(
        &self,
        struct_name: &str,
        field_name: &str,
    ) -> Option<AxleType> {
        let mut current = Some(struct_name.to_string());
        while let Some(name) = current {
            if let Some(ty) = self
                .struct_fields
                .get(&name)
                .and_then(|fs| fs.iter().find(|(n, _)| n == field_name))
                .map(|(_, t)| t.clone())
            {
                return Some(ty);
            }
            current = self.get_class_parent(&name);
        }
        None
    }
}
