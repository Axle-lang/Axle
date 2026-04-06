//! Type mapping between Axle types and LLVM types.

use crate::error::CodegenError;
use axle_ast::types::AxleType;
use inkwell::context::Context;
use inkwell::types::{BasicType, BasicTypeEnum, FunctionType};
use inkwell::values::BasicValueEnum;
use std::collections::HashMap;

/// Maps Axle types to LLVM types.
pub struct TypeMapper<'ctx> {
    context: &'ctx Context,
    /// Cache of named types (structs, classes)
    named_types: HashMap<String, inkwell::types::StructType<'ctx>>,
}

impl<'ctx> TypeMapper<'ctx> {
    /// Create a new type mapper.
    pub fn new(context: &'ctx Context) -> Self {
        Self {
            context,
            named_types: HashMap::new(),
        }
    }

    /// Register a named type (struct or class).
    pub fn register_struct(&mut self, name: String, struct_type: inkwell::types::StructType<'ctx>) {
        self.named_types.insert(name, struct_type);
    }

    /// Get a previously registered named type.
    pub fn get_struct(&self, name: &str) -> Option<inkwell::types::StructType<'ctx>> {
        self.named_types.get(name).copied()
    }

    /// Map an Axle type to an LLVM BasicType.
    pub fn map_type(&self, ty: &AxleType) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
        match ty {
            // Primitive integer types
            AxleType::Byte => Ok(self.context.i8_type().into()),
            AxleType::Short => Ok(self.context.i16_type().into()),
            AxleType::Int => Ok(self.context.i32_type().into()),
            AxleType::Long => Ok(self.context.i64_type().into()),

            // Floating point types
            AxleType::Float => Ok(self.context.f32_type().into()),
            AxleType::Double => Ok(self.context.f64_type().into()),

            // Boolean
            AxleType::Boolean => Ok(self.context.bool_type().into()),

            // Character (Unicode codepoint as i32)
            AxleType::Char => Ok(self.context.i32_type().into()),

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
                // Dynamic arrays are represented as pointers; actual length tracking
                // is handled at the runtime/semantic level
                Ok(self.context.ptr_type(Default::default()).into())
            }

            // String type: { ptr<i8>, i64 length }
            AxleType::StringType => {
                let ptr_type = self.context.ptr_type(Default::default());
                let i64_type = self.context.i64_type();
                Ok(self
                    .context
                    .struct_type(&[ptr_type.into(), i64_type.into()], false)
                    .into())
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

            // Unsupported types
            AxleType::Void => Err(CodegenError::TypeMappingError {
                message: "Void is not a basic type".to_string(),
                span: None,
            }),
            AxleType::Inferred => Err(CodegenError::TypeMappingError {
                message: "Inferred types must be resolved before codegen".to_string(),
                span: None,
            }),
            AxleType::Tuple(_) => Err(CodegenError::TypeMappingError {
                message: "Tuple types not yet implemented".to_string(),
                span: None,
            }),
            AxleType::Function { .. } => Err(CodegenError::TypeMappingError {
                message: "Function types not yet implemented".to_string(),
                span: None,
            }),
            AxleType::Error => Err(CodegenError::TypeMappingError {
                message: "Error type should not reach codegen".to_string(),
                span: None,
            }),
        }
    }

    /// Check if a type is an integer type.
    pub fn is_integer_type(&self, ty: &AxleType) -> bool {
        matches!(
            ty,
            AxleType::Byte
                | AxleType::Short
                | AxleType::Int
                | AxleType::Long
        )
    }

    /// Check if a type is a floating-point type.
    pub fn is_float_type(&self, ty: &AxleType) -> bool {
        matches!(ty, AxleType::Float | AxleType::Double)
    }

    /// Check if a type is a pointer type.
    pub fn is_pointer_type(&self, ty: &AxleType) -> bool {
        matches!(ty, AxleType::Pointer(_))
    }

    /// Check if a type is a signed integer type.
    pub fn is_signed(&self, ty: &AxleType) -> bool {
        matches!(ty, AxleType::Byte | AxleType::Short | AxleType::Int | AxleType::Long)
    }

    /// Get the size of a type in bytes (for malloc operations).
    pub fn size_of_type(&self, ty: &AxleType) -> u64 {
        match ty {
            AxleType::Byte => 1,
            AxleType::Short => 2,
            AxleType::Int => 4,
            AxleType::Long => 8,
            AxleType::Float => 4,
            AxleType::Double => 8,
            AxleType::Boolean => 1,
            AxleType::Char => 4,
            AxleType::Pointer(_) => 8,
            AxleType::StringType => 16, // 8 bytes ptr + 8 bytes len
            _ => 0,                     // Should not happen after semantic analysis
        }
    }

    /// Create a default value for a given type (zero/null/false).
    pub fn default_value(&self, ty: &AxleType) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match ty {
            AxleType::Byte => Ok(self.context.i8_type().const_zero().into()),
            AxleType::Short => Ok(self.context.i16_type().const_zero().into()),
            AxleType::Int => Ok(self.context.i32_type().const_zero().into()),
            AxleType::Long => Ok(self.context.i64_type().const_zero().into()),
            AxleType::Float => Ok(self.context.f32_type().const_zero().into()),
            AxleType::Double => Ok(self.context.f64_type().const_zero().into()),
            AxleType::Boolean => Ok(self.context.bool_type().const_zero().into()),
            AxleType::Char => Ok(self.context.i32_type().const_zero().into()),
            AxleType::Pointer(_) | AxleType::Nullable(_) | AxleType::Future(_) | AxleType::AsyncFuture(_) => Ok(self
                .context
                .ptr_type(Default::default())
                .const_null()
                .into()),
            AxleType::Void
            | AxleType::Inferred
            | AxleType::Tuple(_)
            | AxleType::Function { .. }
            | AxleType::Error => Err(CodegenError::TypeMappingError {
                message: format!("Cannot create default value for type: {:?}", ty),
                span: None,
            }),
            _ => Err(CodegenError::TypeMappingError {
                message: format!("Unhandled type in default_value: {:?}", ty),
                span: None,
            }),
        }
    }

    /// Create a function type from return type and parameter types.
    pub fn function_type(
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_map_primitive_types() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        assert!(mapper.map_type(&AxleType::Int).is_ok());
        assert!(mapper.map_type(&AxleType::Double).is_ok());
        assert!(mapper.map_type(&AxleType::Boolean).is_ok());
        assert!(mapper.map_type(&AxleType::Char).is_ok());
    }

    #[test]
    fn test_is_integer_type() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        assert!(mapper.is_integer_type(&AxleType::Int));
        assert!(mapper.is_integer_type(&AxleType::Long));
        assert!(!mapper.is_integer_type(&AxleType::Double));
        assert!(!mapper.is_integer_type(&AxleType::Boolean));
    }

    #[test]
    fn test_is_float_type() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        assert!(mapper.is_float_type(&AxleType::Float));
        assert!(mapper.is_float_type(&AxleType::Double));
        assert!(!mapper.is_float_type(&AxleType::Int));
    }

    #[test]
    fn test_size_of_type() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        assert_eq!(mapper.size_of_type(&AxleType::Byte), 1);
        assert_eq!(mapper.size_of_type(&AxleType::Int), 4);
        assert_eq!(mapper.size_of_type(&AxleType::Long), 8);
        assert_eq!(mapper.size_of_type(&AxleType::Double), 8);
        assert_eq!(
            mapper.size_of_type(&AxleType::Pointer(Box::new(AxleType::Int))),
            8
        );
    }

    #[test]
    fn test_pointer_type_mapping() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        assert!(mapper
            .map_type(&AxleType::Pointer(Box::new(AxleType::Int)))
            .is_ok());
        assert!(mapper.is_pointer_type(&AxleType::Pointer(Box::new(AxleType::Int))));
    }

    #[test]
    fn test_string_type_mapping() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        assert!(mapper.map_type(&AxleType::StringType).is_ok());
    }

    #[test]
    fn test_nullable_pointer() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        let nullable_ptr = AxleType::Nullable(Box::new(AxleType::Pointer(Box::new(AxleType::Int))));
        assert!(mapper.map_type(&nullable_ptr).is_ok());
    }

    #[test]
    fn test_function_type_creation() {
        let context = Context::create();
        let mapper = TypeMapper::new(&context);

        let result = mapper.function_type(&AxleType::Int, &[AxleType::Int, AxleType::Int]);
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
