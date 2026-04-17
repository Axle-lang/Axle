//! Pure type predicates: integer / float / pointer classification.
//!
//! These take `&self` only for API symmetry with the other `TypeMapper`
//! methods; they don't touch any state and could equally be free
//! functions. The `impl` form keeps call sites uniform.

use super::TypeMapper;
use axle_ast::types::AxleType;

impl<'ctx> TypeMapper<'ctx> {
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
}
