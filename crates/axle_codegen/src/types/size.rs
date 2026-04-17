//! Compute the size in bytes of an Axle type (for malloc).

use super::{PTR_SIZE_BYTES, STRING_STRUCT_SIZE, TypeMapper};
use axle_ast::types::AxleType;

impl<'ctx> TypeMapper<'ctx> {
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
            // Simplified: could be ptr or bool+value struct (TODO: fix in Phase 9)
            AxleType::Nullable(_) => PTR_SIZE_BYTES,
            AxleType::Array {
                element_type,
                size: Some(n),
            } => self.size_of_type(element_type) * n,
            AxleType::Named { name, .. } => {
                // Look up precomputed size from struct_sizes.
                self.struct_sizes.get(name).copied().unwrap_or(0)
            }
            // Void, Inferred, Tuple, Array(dynamic), Function, Error, Future, AsyncFuture
            _ => 0,
        }
    }
}
