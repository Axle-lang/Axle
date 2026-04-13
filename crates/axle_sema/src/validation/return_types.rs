/// Return type validation (Phase 4)
///
/// Validates that all code paths in functions return the correct type.
/// Currently a stub for future implementation.

use crate::SemanticResult;
use axle_ast::Program;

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
    fn test_stub_passes() {
        let program = axle_ast::Program {
            declarations: vec![],
            span: axle_ast::Span::dummy(),
        };
        assert!(check_all_paths_return(&program).is_ok());
    }
}
