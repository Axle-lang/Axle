/// Semantic Validation Pass (Phase 4)
///
/// Final validation that all nodes have valid types (never Inferred).
/// Acts as a checkpoint before code generation.

use crate::{NodeRegistry, SemanticError, SemanticResult};
use axle_ast::{AxleType, Program};

/// Validate that all registered nodes have valid (non-Inferred) types
pub fn validate_types(node_registry: &NodeRegistry) -> SemanticResult<()> {
    for node_info in node_registry.all() {
        if matches!(node_info.inferred_type, AxleType::Inferred) {
            return Err(vec![SemanticError::new(
                crate::ErrorCode::E0007,
                format!(
                    "Cannot infer type for node at {}:{}",
                    node_info.span.start, node_info.span.end
                ),
                node_info.span,
            )]);
        }
    }
    Ok(())
}

/// Check that all code paths in all functions return the correct type
pub fn check_all_paths_return(_program: &Program) -> SemanticResult<()> {
    // TODO: Implement in Phase 4
    // This should walk the function bodies and verify that:
    // - All paths terminate with a return statement of correct type
    // - Void functions may omit the final return
    // - Non-void functions must return on all paths
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_empty_registry_validates() {
        let registry = NodeRegistry::new();
        assert!(validate_types(&registry).is_ok());
    }

    #[test]
    fn test_all_inferred_fails() {
        let mut registry = NodeRegistry::new();

        // Allocate node with Inferred type
        registry.allocate(
            crate::ExprKey::IntLiteral { value: 42 },
            AxleType::Inferred,
            axle_ast::Span::dummy(),
            None,
        );

        let result = validate_types(&registry);
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains("Cannot infer"));
    }

    #[test]
    fn test_valid_types_pass() {
        let mut registry = NodeRegistry::new();

        registry.allocate(
            crate::ExprKey::IntLiteral { value: 42 },
            AxleType::I32,
            axle_ast::Span::dummy(),
            None,
        );

        registry.allocate(
            crate::ExprKey::StringLiteral {
                value: "hello".to_string(),
            },
            AxleType::String,
            axle_ast::Span::dummy(),
            None,
        );

        assert!(validate_types(&registry).is_ok());
    }

    #[test]
    fn test_check_all_paths_return_stub() {
        let program = Program {
            declarations: vec![],
            span: axle_ast::Span::dummy(),
        };
        assert!(check_all_paths_return(&program).is_ok());
    }
}
