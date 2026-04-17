//! Build a zero/null/false default value for a given type.

use super::TypeMapper;
use crate::error::CodegenError;
use axle_ast::types::AxleType;
use inkwell::values::BasicValueEnum;

impl<'ctx> TypeMapper<'ctx> {
    /// Create a default value for a given type (zero / null / false).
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
                // String default: null pointer + 0 length.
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
}
