/// Semantic Validation Pass (Phase 4)
///
/// Final validation that all nodes have valid types (never Inferred).
/// Acts as a checkpoint before code generation.

use crate::{NodeRegistry, SemanticError, SemanticResult};
use axle_ast::{AxleType, Program, DeclarationKind, Statement, StatementKind};

/// Validate that all registered nodes have valid (non-Inferred) types.
///
/// Accumulates ALL type inference errors before returning, so the user gets a
/// complete report of all problematic nodes at once (not just the first one).
pub fn validate_types(node_registry: &NodeRegistry) -> SemanticResult<()> {
    let mut errors = Vec::new();

    for node_info in node_registry.all() {
        if matches!(node_info.inferred_type, AxleType::Inferred) {
            errors.push(SemanticError::new(
                crate::ErrorCode::E0007,
                format!(
                    "Cannot infer type for node at {}:{}",
                    node_info.span.start, node_info.span.end
                ),
                node_info.span,
            ));
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Check that all code paths in all functions return the correct type
pub fn check_all_paths_return(program: &Program) -> SemanticResult<()> {
    let mut errors = Vec::new();

    for decl in &program.declarations {
        if let DeclarationKind::Function(func) = &decl.kind {
            // Skip void functions - they don't need to return
            if matches!(func.return_type, AxleType::Void) {
                continue;
            }

            // Non-void functions must return on all paths
            if !block_always_returns(&func.body) {
                errors.push(SemanticError::new(
                    crate::ErrorCode::E0008,
                    format!(
                        "Function '{}' must return {} on all code paths",
                        func.name,
                        func.return_type
                    ),
                    decl.span,
                ));
            }
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Check if a block always returns (all code paths have explicit return)
fn block_always_returns(block: &axle_ast::Block) -> bool {
    if block.statements.is_empty() {
        return false;
    }

    // Check the last statement - if it guarantees a return, the block returns
    if let Some(last_stmt) = block.statements.last() {
        statement_always_returns(last_stmt)
    } else {
        false
    }
}

/// Check if a statement always returns
fn statement_always_returns(stmt: &Statement) -> bool {
    match &stmt.kind {
        StatementKind::Return(_) => true,

        // If statement: both branches must return (or there's an else_if chain that covers all)
        StatementKind::If {
            condition: _,
            then_block,
            else_block,
            else_if,
        } => {
            let then_returns = block_always_returns(then_block);

            // Check if we have a fallback path that returns
            match (else_block, else_if) {
                (Some(else_body), None) => {
                    // Simple else - both must return
                    then_returns && block_always_returns(else_body)
                }
                (None, Some(else_if_stmt)) => {
                    // else if - then must return and else_if must cover all paths
                    then_returns && statement_always_returns(else_if_stmt)
                }
                (Some(_), Some(else_if_stmt)) => {
                    // Both else and else_if (shouldn't happen but handle it)
                    then_returns && statement_always_returns(else_if_stmt)
                }
                (None, None) => {
                    // No else - there's a path that doesn't return
                    false
                }
            }
        }

        // Match: harder to analyze since bodies are expressions, not statements
        // For now, we don't guarantee return for match statements
        StatementKind::Match { .. } => false,

        // Do-while always executes at least once, then checks condition
        // But the body must guarantee return for the loop to guarantee return
        StatementKind::DoWhile {
            body,
            condition: _,
        } => block_always_returns(body),

        // Other statements don't guarantee return
        _ => false,
    }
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
