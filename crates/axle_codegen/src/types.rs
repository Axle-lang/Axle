//! Type mapping between Axle types and LLVM types.

use crate::error::{CodegenError, internal_err};
use crate::ir::error_messages;
use axle_ast::types::AxleType;
use inkwell::context::Context;
use inkwell::types::{BasicType, BasicTypeEnum, FunctionType};
use inkwell::values::BasicValueEnum;
use std::collections::HashMap;

/// Size of a pointer in bytes (64-bit architecture)
const PTR_SIZE_BYTES: u64 = 8;

/// Size of String struct in bytes: { ptr<i8> (8 bytes) + i64 length (8 bytes) }
const STRING_STRUCT_SIZE: u64 = 16;

/// Maps Axle types to LLVM types.
pub struct TypeMapper<'ctx> {
    context: &'ctx Context,
    /// Cache of named types (structs, classes)
    named_types: HashMap<String, inkwell::types::StructType<'ctx>>,
    /// Field metadata: struct_name → [(field_name, field_type)]
    struct_fields: HashMap<String, Vec<(String, AxleType)>>,
    /// Size cache for structs (computed from field sizes)
    struct_sizes: HashMap<String, u64>,
    /// Class inheritance: class_name → parent_class_name
    class_parents: HashMap<String, String>,
    /// Track which named types are classes (have vtable) vs structs
    class_names: std::collections::HashSet<String>,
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

    /// Register field metadata for a struct/class (names and types of fields).
    pub(crate) fn register_struct_fields(&mut self, name: String, fields: Vec<(String, AxleType)>) {
        // Compute size: sum of field sizes (for structs)
        let size: u64 = fields.iter().map(|(_, ty)| self.size_of_type(ty)).sum();
        self.struct_sizes.insert(name.clone(), size);
        self.struct_fields.insert(name, fields);
    }

    /// Register field metadata for a class (includes vtable pointer in size).
    pub(crate) fn register_class_fields(&mut self, name: String, fields: Vec<(String, AxleType)>) {
        // Compute size: vtable pointer + sum of field sizes
        let fields_size: u64 = fields.iter().map(|(_, ty)| self.size_of_type(ty)).sum();
        let total_size = PTR_SIZE_BYTES + fields_size;
        self.struct_sizes.insert(name.clone(), total_size);
        self.struct_fields.insert(name, fields);
    }

    /// Find the index of a field by name in a struct/class.
    /// For classes, adds 1 to account for the vtable pointer at index 0.
    ///
    /// Walks the inheritance chain (`class_parents`) when the field
    /// isn't declared directly on `struct_name`, so inherited fields
    /// resolve transparently. The returned index is always interpreted
    /// against the class whose body was used to declare the field
    /// (i.e. it addresses that class's LLVM struct, not the derived
    /// one). Callers that need the owner name should use
    /// [`Self::resolve_owner_and_index`].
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

    /// Map an Axle type to an LLVM BasicType.
    pub(crate) fn map_type(&self, ty: &AxleType) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
        match ty {
            // Axle low-level primitive integer types
            AxleType::I8 => Ok(self.context.i8_type().into()),
            AxleType::I16 => Ok(self.context.i16_type().into()),
            AxleType::I32 => Ok(self.context.i32_type().into()),
            AxleType::I64 => Ok(self.context.i64_type().into()),

            // Axle low-level floating point types
            AxleType::F32 => Ok(self.context.f32_type().into()),
            AxleType::F64 => Ok(self.context.f64_type().into()),

            // Boolean
            AxleType::Boolean => Ok(self.context.bool_type().into()),

            // Character (Unicode codepoint as i32)
            AxleType::Char => Ok(self.context.i32_type().into()),

            // String type: { ptr<i8>, i64 length }
            AxleType::String => Ok(self.string_struct_type().into()),

            // Void (unit type, represented as empty struct)
            AxleType::Void => Ok(self.context.struct_type(&[], false).into()),

            // Pointer types (all map to opaque pointer in LLVM 15+)
            AxleType::Pointer(_) => Ok(self.context.ptr_type(Default::default()).into()),

            // Array types (fixed size)
            AxleType::Array {
                element_type,
                size: Some(n),
            } => {
                let elem = self.map_type(element_type)?;
                Ok(elem.array_type(*n as u32).into())
            }

            // Dynamic arrays (size unknown at compile time) - represented as pointers
            AxleType::Array {
                element_type: _,
                size: None,
            } => {
                // TODO(dynamic-arrays): Dynamic arrays currently represented as raw pointers.
                // Limitation: No length tracking at codegen level — length information is lost.
                // Future implementation: Represent as {ptr<T>, i64 length} struct similar to String,
                // or use runtime-managed heap metadata. This requires:
                // (1) Updating codegen for array indexing to check bounds
                // (2) Tracking length through assignments and function calls
                // (3) Integrating with memory management (malloc/free to include length)
                Ok(self.context.ptr_type(Default::default()).into())
            }

            // Nullable types
            AxleType::Nullable(inner) => {
                if matches!(inner.as_ref(), AxleType::Pointer(_)) {
                    // Nullable pointers are just pointers (null value = null pointer)
                    Ok(self.context.ptr_type(Default::default()).into())
                } else {
                    // Nullable non-pointers: { bool has_value, T value }
                    let inner_llvm = self.map_type(inner)?;
                    Ok(self
                        .context
                        .struct_type(&[self.context.bool_type().into(), inner_llvm], false)
                        .into())
                }
            }

            // Named types (structs, classes)
            AxleType::Named { name, .. } => {
                self.get_struct(name)
                    .map(|t| t.into())
                    .ok_or(CodegenError::TypeMappingError {
                        message: format!("Unknown named type: '{}'", name),
                        span: None,
                    })
            }

            // Future types (represented as opaque pointers to runtime handle)
            AxleType::Future(_) => Ok(self.context.ptr_type(Default::default()).into()),

            // AsyncFuture types (represented as opaque pointers to state machine)
            AxleType::AsyncFuture(_) => Ok(self.context.ptr_type(Default::default()).into()),

            // Range<T> — { start: T, end: T } packed struct. Element type
            // `T` drives both fields; matches the (i64, i64) layout
            // emitted by `codegen_range` for today's for-of loops.
            AxleType::Range(inner) => {
                let elem = self.map_type(inner)?;
                Ok(self.context.struct_type(&[elem, elem], false).into())
            }

            // Unsupported types
            AxleType::Inferred => Err(CodegenError::TypeMappingError {
                message: "Inferred types must be resolved before codegen".to_string(),
                span: None,
            }),
            AxleType::Tuple(_) => Err(CodegenError::TypeMappingError {
                message: "TODO(tuple-types): Tuple types not yet implemented. \
                           Implementation plan: (1) Define StructType for each unique tuple layout, \
                           (2) Register in struct_types map, (3) Handle element access via GEP indices, \
                           (4) Support tuple destructuring in pattern matching"
                    .to_string(),
                span: None,
            }),
            AxleType::Function { .. } => Err(CodegenError::TypeMappingError {
                message: "TODO(first-class-fns): Function types (first-class functions) not yet implemented. \
                           Implementation plan: (1) Store function pointers as i8* or FunctionType values, \
                           (2) Support function calls through function pointers, \
                           (3) Implement closures with captured environment, \
                           (4) Handle function type inference and generic function specialization"
                    .to_string(),
                span: None,
            }),
            AxleType::Error => Err(CodegenError::TypeMappingError {
                message: "Error type should not reach codegen".to_string(),
                span: None,
            }),
        }
    }

    /// Check if a type is an integer type.
    pub(crate) fn is_integer_type(&self, ty: &AxleType) -> bool {
        matches!(
            ty,
            AxleType::I8 | AxleType::I16 | AxleType::I32 | AxleType::I64
        )
    }

    /// Check if a type is a floating-point type.
    pub(crate) fn is_float_type(&self, ty: &AxleType) -> bool {
        matches!(ty, AxleType::F32 | AxleType::F64)
    }

    /// Check if a type is a pointer type.
    pub(crate) fn is_pointer_type(&self, ty: &AxleType) -> bool {
        matches!(ty, AxleType::Pointer(_))
    }

    /// Get the size of a type in bytes (for malloc operations).
    pub(crate) fn size_of_type(&self, ty: &AxleType) -> u64 {
        match ty {
            AxleType::I8 => 1,
            AxleType::I16 => 2,
            AxleType::I32 => 4,
            AxleType::I64 => 8,
            AxleType::F32 => 4,
            AxleType::F64 => 8,
            AxleType::Boolean => 1,
            AxleType::Char => 4,
            AxleType::String => STRING_STRUCT_SIZE,
            AxleType::Pointer(_) => PTR_SIZE_BYTES,
            AxleType::Nullable(_) => PTR_SIZE_BYTES, // Simplified: could be ptr or bool+value struct (TODO: fix in Phase 9)
            AxleType::Array {
                element_type,
                size: Some(n),
            } => self.size_of_type(element_type) * n,
            AxleType::Named { name, .. } => {
                // Look up precomputed size from struct_sizes
                self.struct_sizes.get(name).copied().unwrap_or(0)
            }
            _ => 0, // Void, Inferred, Tuple, Array(dynamic), Function, Error, Future, AsyncFuture
        }
    }

    /// Create a default value for a given type (zero/null/false).
    pub(crate) fn default_value(
        &self,
        ty: &AxleType,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match ty {
            AxleType::I8 => Ok(self.context.i8_type().const_zero().into()),
            AxleType::I16 => Ok(self.context.i16_type().const_zero().into()),
            AxleType::I32 => Ok(self.context.i32_type().const_zero().into()),
            AxleType::I64 => Ok(self.context.i64_type().const_zero().into()),
            AxleType::F32 => Ok(self.context.f32_type().const_zero().into()),
            AxleType::F64 => Ok(self.context.f64_type().const_zero().into()),
            AxleType::Boolean => Ok(self.context.bool_type().const_zero().into()),
            AxleType::Char => Ok(self.context.i32_type().const_zero().into()),
            AxleType::String => {
                // String default: null pointer + 0 length
                Ok(self.string_struct_type().const_zero().into())
            }
            AxleType::Pointer(_)
            | AxleType::Nullable(_)
            | AxleType::Future(_)
            | AxleType::AsyncFuture(_) => Ok(self
                .context
                .ptr_type(Default::default())
                .const_null()
                .into()),
            AxleType::Named { name, .. } => self
                .get_struct(name)
                .map(|struct_type| struct_type.const_zero().into())
                .ok_or(CodegenError::TypeMappingError {
                    message: format!("Unknown struct type for default value: '{}'", name),
                    span: None,
                }),
            AxleType::Range(inner) => {
                let elem = self.map_type(inner)?;
                let rng_ty = self.context.struct_type(&[elem, elem], false);
                Ok(rng_ty.const_zero().into())
            }
            AxleType::Void
            | AxleType::Inferred
            | AxleType::Tuple(_)
            | AxleType::Array { .. }
            | AxleType::Function { .. }
            | AxleType::Error => Err(CodegenError::TypeMappingError {
                message: format!("Cannot create default value for type: {:?}", ty),
                span: None,
            }),
        }
    }

    /// Create a function type from return type and parameter types.
    pub(crate) fn function_type(
        &self,
        return_type: &AxleType,
        param_types: &[AxleType],
    ) -> Result<FunctionType<'ctx>, CodegenError> {
        let params: Result<Vec<_>, _> = param_types.iter().map(|p| self.map_type(p)).collect();
        let params = params?;

        let param_metadata: Vec<_> = params.iter().map(|p| (*p).into()).collect();

        Ok(if *return_type == AxleType::Void {
            self.context.void_type().fn_type(&param_metadata, false)
        } else {
            self.map_type(return_type)?.fn_type(&param_metadata, false)
        })
    }

    /// Get the LLVM struct type for Axle strings: { ptr<i8>, i64 length }.
    /// This is the canonical representation used everywhere strings are handled.
    pub(crate) fn string_struct_type(&self) -> inkwell::types::StructType<'ctx> {
        let ptr_type = self.context.ptr_type(Default::default());
        let i64_type = self.context.i64_type();
        self.context
            .struct_type(&[ptr_type.into(), i64_type.into()], false)
    }

    /// Extract name from a Named type or return an error.
    ///
    /// # Arguments
    /// * `ty` - The type to extract the name from
    ///
    /// # Returns
    /// - `Ok(String)` if the type is a Named type (or Pointer to a Named type)
    /// - `Err` if the type is not a Named type
    pub(crate) fn extract_named_type_name(
        &self,
        ty: &AxleType,
    ) -> Result<String, CodegenError> {
        match ty {
            AxleType::Named { name, .. } => Ok(name.clone()),
            AxleType::Pointer(inner) => {
                match inner.as_ref() {
                    AxleType::Named { name, .. } => Ok(name.clone()),
                    _ => Err(internal_err(error_messages::ERR_FIELD_ACCESS_REQUIRES_NAMED)),
                }
            }
            _ => Err(internal_err(error_messages::ERR_FIELD_ACCESS_REQUIRES_NAMED)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
