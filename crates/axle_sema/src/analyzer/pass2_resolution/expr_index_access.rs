//! Index access resolution: `object[index]`.
//!
//! Extracts the element type from an array or pointer. Falls through to
//! `Inferred` for types we don't yet model (future: `HashMap`, tuples, …).
//! Numeric-index validation is delegated to the caller.

use crate::SemanticResult;
use axle_ast::AxleType;

/// Resolve the type of `object[index]` from the object's type.
pub fn check(object_type: &AxleType) -> SemanticResult<AxleType> {
    match object_type {
        AxleType::Array { element_type, .. } => Ok((**element_type).clone()),
        AxleType::Pointer(inner) => Ok((**inner).clone()),
        _ => Ok(AxleType::Inferred),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn array_returns_element_type() {
        let ty = AxleType::Array {
            element_type: Box::new(AxleType::I32),
            size: None,
        };
        assert_eq!(check(&ty).unwrap(), AxleType::I32);
    }

    #[test]
    fn pointer_returns_inner() {
        let ty = AxleType::Pointer(Box::new(AxleType::F64));
        assert_eq!(check(&ty).unwrap(), AxleType::F64);
    }

    #[test]
    fn other_falls_to_inferred() {
        assert_eq!(check(&AxleType::I32).unwrap(), AxleType::Inferred);
    }
}
