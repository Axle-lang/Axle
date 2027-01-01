//! Tests for `InlineRequest`: which requests fold a body into its callers, and the
//! reason each granted or refused fold is recorded under.

use super::InlineRequest;
use crate::stamp::Reason;

const REQUESTS: [InlineRequest; 4] = [
    InlineRequest::Unmarked,
    InlineRequest::Always,
    InlineRequest::Never,
    InlineRequest::Demanded,
];

#[test]
fn test_folds_into_every_caller_the_source_and_the_compiler_both_ask_for_a_fold() {
    assert!(InlineRequest::Always.folds_into_every_caller());
    assert!(InlineRequest::Demanded.folds_into_every_caller());
}

#[test]
fn test_folds_into_every_caller_nothing_asked_or_never_does_not_fold() {
    assert!(!InlineRequest::Unmarked.folds_into_every_caller());
    assert!(!InlineRequest::Never.folds_into_every_caller());
}

#[test]
fn test_folds_into_every_caller_the_default_request_is_unmarked() {
    assert_eq!(InlineRequest::default(), InlineRequest::Unmarked);
    assert!(!InlineRequest::default().folds_into_every_caller());
}

#[test]
fn test_folded_reason_names_who_asked_for_a_granted_fold() {
    assert_eq!(
        InlineRequest::Always.folded_reason(),
        Some(Reason::AuthoredInlineAlways)
    );
    assert_eq!(
        InlineRequest::Demanded.folded_reason(),
        Some(Reason::DemandedInlineAlways)
    );
}

#[test]
fn test_folded_reason_a_request_that_is_not_a_fold_names_no_reason() {
    assert_eq!(InlineRequest::Unmarked.folded_reason(), None);
    assert_eq!(InlineRequest::Never.folded_reason(), None);
}

#[test]
fn test_refused_reason_names_who_asked_for_a_refused_fold() {
    assert_eq!(
        InlineRequest::Always.refused_reason(),
        Some(Reason::AuthoredInlineAlwaysFoldRefused)
    );
    assert_eq!(
        InlineRequest::Demanded.refused_reason(),
        Some(Reason::DemandedInlineFoldRefused)
    );
}

#[test]
fn test_refused_reason_a_request_that_is_not_a_fold_names_no_reason() {
    assert_eq!(InlineRequest::Unmarked.refused_reason(), None);
    assert_eq!(InlineRequest::Never.refused_reason(), None);
}

/// A request that folds is the one a reason is recorded for, and no other.
#[test]
fn test_folded_reason_is_present_exactly_when_the_request_folds() {
    for request in REQUESTS {
        assert_eq!(
            request.folds_into_every_caller(),
            request.folded_reason().is_some(),
            "{request:?}"
        );
    }
}

/// Every request that asks for a fold has a refusal to record, and no other does.
#[test]
fn test_refused_reason_is_present_exactly_when_the_request_folds() {
    for request in REQUESTS {
        assert_eq!(
            request.folds_into_every_caller(),
            request.refused_reason().is_some(),
            "{request:?}"
        );
    }
}
