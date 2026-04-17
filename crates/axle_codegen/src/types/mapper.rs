//! `AxleType` → `BasicTypeEnum` / `FunctionType` conversion.

use super::TypeMapper;
use crate::error::CodegenError;
use axle_ast::types::AxleType;
use inkwell::types::{BasicType, BasicTypeEnum, FunctionType};

impl<'ctx> TypeMapper<'ctx> {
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
            AxleType::Named { name, .. } => self.get_struct(name).map(|t| t.into()).ok_or(
                CodegenError::TypeMappingError {
                    message: format!("Unknown named type: '{}'", name),
                    span: None,
                },
            ),

            // Future types (represented as opaque pointers to runtime handle)
            AxleType::Future(_) => Ok(self.context.ptr_type(Default::default()).into()),

            // AsyncFuture types (represented as opaque pointers to state machine)
            AxleType::AsyncFuture(_) => Ok(self.context.ptr_type(Default::default()).into()),

            // Range<T> — { start: T, end: T } packed struct. Element type
            // `T` drives both fields; matches the (i64, i64) layout emitted
            // by `codegen_range` for today's for-of loops.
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
}
