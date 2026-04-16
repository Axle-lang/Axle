/// Field Access Type Inference (CRITICAL for Phase 3)
///
/// Infers the type of `object.field` expressions with explicit error handling.
/// **Guarantees:** Never returns `AxleType::Inferred` silently. Returns error or correct type.

use crate::{SemanticError, SemanticResult, SymbolKind, SymbolTable};
use axle_ast::{AxleType, Span};

/// Infer the type of a field access expression: `object.field`
///
/// # Arguments
/// * `field_name` - The name of the accessed field
/// * `struct_type` - The inferred type of the object being accessed
/// * `symbol_table` - The symbol table for struct definition lookup
/// * `span` - Source location for error reporting
///
/// # Returns
/// - `Ok(AxleType)` — the type of the field (never `Inferred`)
/// - `Err(Vec<SemanticError>)` — field not found, wrong type, etc.
pub fn infer_field_type(
    field_name: &str,
    struct_type: &AxleType,
    symbol_table: &SymbolTable,
    span: Span,
) -> SemanticResult<AxleType> {
    // Step 1: Normalize type (unwrap one level of Pointer if needed)
    let normalized_type = normalize_type(struct_type);

    // Step 2: Extract struct name from AxleType::Named
    let struct_name = match &normalized_type {
        AxleType::Named { name, .. } => name.clone(),
        AxleType::Pointer(inner) => match inner.as_ref() {
            AxleType::Named { name, .. } => name.clone(),
            _ => {
                return Err(vec![SemanticError::new(
                    crate::ErrorCode::E0001,
                    format!(
                        "Cannot access field '{}' on pointer to non-struct type: {:?}",
                        field_name, struct_type
                    ),
                    span,
                )]);
            }
        },
        _ => {
            return Err(vec![SemanticError::new(
                crate::ErrorCode::E0001,
                format!(
                    "Cannot access field '{}' on non-struct type: {:?}",
                    field_name, struct_type
                ),
                span,
            )]);
        }
    };

    // Step 3: Lookup struct definition in symbol table
    let struct_symbol = symbol_table.lookup(&struct_name).ok_or_else(|| {
        vec![SemanticError::new(
            crate::ErrorCode::E0014,
            format!("Struct '{}' not found", struct_name),
            span,
        )]
    })?;

    // Step 4: Extract fields from struct definition (and base class name if any)
    let (fields, base_name) = match &struct_symbol.kind {
        SymbolKind::Struct { fields, .. } => (fields.clone(), None),
        SymbolKind::Class { fields, base, .. } => (fields.clone(), base.clone()),
        _ => {
            return Err(vec![SemanticError::new(
                crate::ErrorCode::E0001,
                format!("'{}' is not a struct or class", struct_name),
                span,
            )]);
        }
    };

    // Step 5: Find field by name in this class
    if let Some((_, ftype)) = fields.iter().find(|(fname, _)| fname == field_name) {
        return Ok(ftype.clone());
    }

    // Step 6: If class has a base, search parent class recursively
    if let Some(parent_name) = base_name {
        let parent_type = AxleType::Named {
            name: parent_name,
            generic_args: vec![],
        };
        return infer_field_type(field_name, &parent_type, symbol_table, span);
    }

    // Field not found in this class or any parent
    Err(vec![SemanticError::new(
        crate::ErrorCode::E0014,
        format!(
            "Field '{}' not found in struct '{}'",
            field_name, struct_name
        ),
        span,
    )])
}

/// Normalize a type by unwrapping one level of nullable or pointer
fn normalize_type(ty: &AxleType) -> AxleType {
    match ty {
        AxleType::Nullable(inner) => inner.as_ref().clone(),
        AxleType::Pointer(inner) => inner.as_ref().clone(),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_type() {
        let naked = AxleType::I32;
        assert_eq!(normalize_type(&naked), AxleType::I32);

        let nullable = AxleType::Nullable(Box::new(AxleType::I32));
        assert_eq!(normalize_type(&nullable), AxleType::I32);

        let ptr = AxleType::Pointer(Box::new(AxleType::I32));
        assert_eq!(normalize_type(&ptr), AxleType::I32);
    }

    #[test]
    fn test_field_type_inference_not_found() {
        let mut sym_table = crate::SymbolTable::new();

        // Register a struct
        let struct_symbol = crate::Symbol {
            name: "Point".to_string(),
            kind: SymbolKind::Struct {
                fields: vec![
                    ("x".to_string(), AxleType::I32),
                    ("y".to_string(), AxleType::I32),
                ],
                implements: vec![],
            },
            symbol_type: AxleType::Named {
                name: "Point".to_string(),
                generic_args: vec![],
            },
            span: Span::dummy(),
            mutability: axle_ast::Mutability::Const,
            is_shared: false,
            is_initialized: true,
        };
        sym_table.define(struct_symbol).ok();

        let struct_type = AxleType::Named {
            name: "Point".to_string(),
            generic_args: vec![],
        };

        // Try to access non-existent field 'z'
        let result = infer_field_type("z", &struct_type, &sym_table, Span::dummy());
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains("not found"));
    }

    #[test]
    fn test_field_type_inference_valid() {
        let mut sym_table = crate::SymbolTable::new();

        // Register a struct
        let struct_symbol = crate::Symbol {
            name: "Point".to_string(),
            kind: SymbolKind::Struct {
                fields: vec![
                    ("x".to_string(), AxleType::I32),
                    ("y".to_string(), AxleType::F64),
                ],
                implements: vec![],
            },
            symbol_type: AxleType::Named {
                name: "Point".to_string(),
                generic_args: vec![],
            },
            span: Span::dummy(),
            mutability: axle_ast::Mutability::Const,
            is_shared: false,
            is_initialized: true,
        };
        sym_table.define(struct_symbol).ok();

        let struct_type = AxleType::Named {
            name: "Point".to_string(),
            generic_args: vec![],
        };

        // Access 'x' field
        let result = infer_field_type("x", &struct_type, &sym_table, Span::dummy());
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), AxleType::I32);

        // Access 'y' field
        let result = infer_field_type("y", &struct_type, &sym_table, Span::dummy());
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), AxleType::F64);
    }

    #[test]
    fn test_field_on_non_struct() {
        let sym_table = crate::SymbolTable::new();

        // Try to access field on primitive type
        let result = infer_field_type("x", &AxleType::I32, &sym_table, Span::dummy());
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors[0].message.contains("non-struct"));
    }
}
