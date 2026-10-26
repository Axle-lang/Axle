//! Shared sink for a schedule that cannot run as asked.
//!
//! Two shapes: a malformed pass table (an authoring bug — the tables are static
//! data pinned by unit tests) and a refused request to disable a mandatory
//! transform (a caller bug, from the public `AnalyzeOptions` surface). Neither has
//! a source position to point at, so the internal code and the program-level span
//! are decided here once instead of at each site.

use axle_sema_kernel::error::KernelError;

use crate::error::program_start_span;
use crate::hir_passes::transform::MandatoryTransform;
use crate::SemanticError;

/// Surface a malformed pass table as an internal diagnostic in `errors`.
pub(crate) fn report_schedule_error(errors: &mut Vec<SemanticError>, e: &KernelError) {
    errors.push(SemanticError::pass_schedule_invalid(
        &e.to_string(),
        program_start_span(),
    ));
}

/// Surface a refused request to leave out a mandatory transform: the caller asked
/// for a configuration in which no reading of the HIR is correct.
pub(crate) fn report_mandatory_transform(
    errors: &mut Vec<SemanticError>,
    refused: &MandatoryTransform,
) {
    errors.push(SemanticError::pass_schedule_invalid(
        &refused.to_string(),
        program_start_span(),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Transform;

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

    #[test]
    fn test_report_mandatory_transform_names_the_pass_and_its_tier() {
        let mut errors = Vec::new();
        report_mandatory_transform(
            &mut errors,
            &MandatoryTransform {
                transform: Transform::EscapePromote,
            },
        );
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains("internal"));
        assert!(errors[0].message.contains("escape_promote"));
        assert!(errors[0].message.contains("Lower"));
    }
}
