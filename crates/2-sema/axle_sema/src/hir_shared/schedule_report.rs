//! Shared sink for a malformed pass table — the one place a refusal from the
//! L0 pass driver becomes a sema diagnostic.
//!
//! The pass tables (analyses / transforms / blocking checks) are static data
//! pinned by unit tests, so this path only fires on a table-authoring bug:
//! reported as an internal error rather than run out of order.

use crate::SemanticError;
use axle_diagnostics::Span;
use axle_sema_kernel::error::KernelError;

/// Surface a malformed pass table as an internal diagnostic in `errors`.
pub(crate) fn report_schedule_error(errors: &mut Vec<SemanticError>, e: &KernelError) {
    errors.push(SemanticError::pass_schedule_invalid(
        &e.to_string(),
        Span::new(0, 0),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_report_schedule_error_pushes_internal_diagnostic_with_detail() {
        let mut errors = Vec::new();
        report_schedule_error(
            &mut errors,
            &KernelError::ScheduleMissingRequire {
                pass: "b",
                missing: "a",
            },
        );
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains("internal"));
        assert!(errors[0].message.contains("`b`"));
        assert!(errors[0].message.contains("`a`"));
    }
}
