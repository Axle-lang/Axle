//! Type mapping between Axle types and LLVM types.
//!
//! The `TypeMapper` struct owns the registries for named types, fields,
//! sizes, class hierarchy, and class markers. Its method surface is
//! partitioned across thematic sibling modules:
//!
//! - [`registry`] — register/lookup structs and classes, inheritance links.
//! - [`field_layout`] — field index/type lookup walking the inheritance chain.
//! - [`size`] — compute size-in-bytes for malloc.
//! - [`mapper`] — `AxleType` → `BasicTypeEnum` / `FunctionType` conversion.
//! - [`predicates`] — pure predicates (`is_integer_type`, …).
//! - [`defaults`] — build a zero/null value for a type.

mod defaults;
mod field_layout;
mod mapper;
mod predicates;
mod registry;
mod size;

use axle_ast::types::AxleType;
use inkwell::context::Context;
use std::collections::HashMap;

/// Size of a pointer in bytes (64-bit architecture).
pub(super) const PTR_SIZE_BYTES: u64 = 8;

/// Size of String struct in bytes: { ptr<i8> (8 bytes) + i64 length (8 bytes) }.
pub(super) const STRING_STRUCT_SIZE: u64 = 16;

/// Maps Axle types to LLVM types and owns the compile-time registries
/// for named types, fields, sizes, and class hierarchy.
///
/// Fields are `pub(super)` so the sibling modules of [`crate::types`] can
/// access them directly without exposing them beyond the crate.
pub struct TypeMapper<'ctx> {
    pub(super) context: &'ctx Context,
    /// Cache of named types (structs, classes).
    pub(super) named_types: HashMap<String, inkwell::types::StructType<'ctx>>,
    /// Field metadata: struct_name → [(field_name, field_type)].
    pub(super) struct_fields: HashMap<String, Vec<(String, AxleType)>>,
    /// Size cache for structs (computed from field sizes).
    pub(super) struct_sizes: HashMap<String, u64>,
    /// Class inheritance: class_name → parent_class_name.
    pub(super) class_parents: HashMap<String, String>,
    /// Track which named types are classes (have vtable) vs structs.
    pub(super) class_names: std::collections::HashSet<String>,
}

impl<'ctx> TypeMapper<'ctx> {
    /// Create a new type mapper.
    pub(crate) fn new(context: &'ctx Context) -> Self {
        Self {
            context,
            named_types: HashMap::new(),
            struct_fields: HashMap::new(),
            struct_sizes: HashMap::new(),
            class_parents: HashMap::new(),
            class_names: std::collections::HashSet::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TypeMapper;
    use axle_ast::types::AxleType;
    use inkwell::context::Context;

    #[test]
    fn test_map_primitive_types() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        assert!(mapper.map_type(&AxleType::I32).is_ok());
        assert!(mapper.map_type(&AxleType::F64).is_ok());
        assert!(mapper.map_type(&AxleType::Boolean).is_ok());
        assert!(mapper.map_type(&AxleType::Char).is_ok());
    }

    #[test]
    fn test_is_integer_type() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        assert!(mapper.is_integer_type(&AxleType::I32));
        assert!(mapper.is_integer_type(&AxleType::I64));
        assert!(!mapper.is_integer_type(&AxleType::F64));
        assert!(!mapper.is_integer_type(&AxleType::Boolean));
    }

    #[test]
    fn test_is_float_type() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        assert!(mapper.is_float_type(&AxleType::F32));
        assert!(mapper.is_float_type(&AxleType::F64));
        assert!(!mapper.is_float_type(&AxleType::I32));
    }

    #[test]
    fn test_size_of_type() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        assert_eq!(mapper.size_of_type(&AxleType::I8), 1);
        assert_eq!(mapper.size_of_type(&AxleType::I32), 4);
        assert_eq!(mapper.size_of_type(&AxleType::I64), 8);
        assert_eq!(mapper.size_of_type(&AxleType::F64), 8);
        assert_eq!(
            mapper.size_of_type(&AxleType::Pointer(Box::new(AxleType::I32))),
            8
        );
    }

    #[test]
    fn test_pointer_type_mapping() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        assert!(mapper
            .map_type(&AxleType::Pointer(Box::new(AxleType::I32)))
            .is_ok());
        assert!(mapper.is_pointer_type(&AxleType::Pointer(Box::new(AxleType::I32))));
    }

    #[test]
    fn test_string_type_mapping() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        assert!(mapper.map_type(&AxleType::String).is_ok());
    }

    #[test]
    fn test_nullable_pointer() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        let nullable_ptr = AxleType::Nullable(Box::new(AxleType::Pointer(Box::new(AxleType::I32))));
        assert!(mapper.map_type(&nullable_ptr).is_ok());
    }

    #[test]
    fn test_function_type_creation() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        let result = mapper.function_type(&AxleType::I32, &[AxleType::I32, AxleType::I32]);
        assert!(result.is_ok());
    }

    #[test]
    fn test_void_function_type() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        let result = mapper.function_type(&AxleType::Void, &[]);
        assert!(result.is_ok());
    }
}
