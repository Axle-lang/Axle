//! Error code catalog. Renumbered by family for the rearchitecture.
//!
//! The legacy E0001-E0282 codes still flow through `axle_sema::error`
//! during the migration; the [`legacy_name`] map below lets the new
//! code surface the old code in user-facing strings until vague 6
//! switches the call sites over.

use std::fmt;

/// Every error / warning code Axle emits. Renumbered by family
/// (1xx types, 2xx declarations, 3xx flow, 4xx exceptions, 5xx
/// ownership, W0xxx warnings).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorCode {
    // ── Types (1xx) ────────────────────────────────────────────
    /// Type mismatch in assignment / call arg / etc.
    E0101,
    /// Undefined variable.
    E0102,
    /// Undefined type.
    E0103,
    /// Undefined namespace.
    E0104,
    /// Callee expression not callable.
    E0105,
    /// Method not found on type.
    E0106,
    /// Field not found on type.
    E0107,
    /// Wrong number of arguments.
    E0108,
    /// Return type mismatch (return e where e: T1 fn -> T2).
    E0109,
    /// Non-bool condition (if / while / for).
    E0110,

    // ── Declarations (2xx) ─────────────────────────────────────
    /// Duplicate declaration.
    E0201,
    /// Cannot assign to immutable.
    E0202,
    /// Visibility violation.
    E0203,

    // ── Control flow (3xx) ─────────────────────────────────────
    E0301, // Break outside loop
    E0302, // Continue outside loop
    E0303, // Missing return statement
    E0304, // Missing return value
    E0305, // Range outside for-of

    // ── Exceptions (4xx) ───────────────────────────────────────
    E0401, // Unhandled exception
    E0402, // Throw on non-throwable
    E0403, // Catch on non-class

    // ── Ownership / memory (5xx) ───────────────────────────────
    E0501, // own<T> consumed multiple times
    // RESERVED_FUTURE: E0502 / E0503 / E0507 are defined but
    // **never emitted today**. They are slots for flow-sensitive
    // checks that depend on infra Axle hasn't shipped yet
    // (definite-assignment for E0502 unused-mut, refcount-type
    // tracking for E0503, full reachability for E0507). Rationale
    // is also documented in `axle_sema/src/error/code.rs` top-doc;
    // keeping the variants stable means the eventual implementation
    // can land without a code-renumbering churn for downstream
    // tooling / docs.
    E0502, // mut<T> never mutated                      [RESERVED_FUTURE]
    E0503, // Refcount op on non-refcounted type        [RESERVED_FUTURE]
    E0504, // own<T> argument from borrowed binding
    E0505, // Conditional consume
    E0506, // Use after free
    E0507, // Free in unreachable branch                [RESERVED_FUTURE]
    E0508, // Refcount imbalance

    // ── Warnings (W) ───────────────────────────────────────────
    W0101, // Unreachable code
    W0102, // Unused variable
    W0103, // Dead function
}

impl ErrorCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            ErrorCode::E0101 => "E0101",
            ErrorCode::E0102 => "E0102",
            ErrorCode::E0103 => "E0103",
            ErrorCode::E0104 => "E0104",
            ErrorCode::E0105 => "E0105",
            ErrorCode::E0106 => "E0106",
            ErrorCode::E0107 => "E0107",
            ErrorCode::E0108 => "E0108",
            ErrorCode::E0109 => "E0109",
            ErrorCode::E0110 => "E0110",
            ErrorCode::E0201 => "E0201",
            ErrorCode::E0202 => "E0202",
            ErrorCode::E0203 => "E0203",
            ErrorCode::E0301 => "E0301",
            ErrorCode::E0302 => "E0302",
            ErrorCode::E0303 => "E0303",
            ErrorCode::E0304 => "E0304",
            ErrorCode::E0305 => "E0305",
            ErrorCode::E0401 => "E0401",
            ErrorCode::E0402 => "E0402",
            ErrorCode::E0403 => "E0403",
            ErrorCode::E0501 => "E0501",
            ErrorCode::E0502 => "E0502",
            ErrorCode::E0503 => "E0503",
            ErrorCode::E0504 => "E0504",
            ErrorCode::E0505 => "E0505",
            ErrorCode::E0506 => "E0506",
            ErrorCode::E0507 => "E0507",
            ErrorCode::E0508 => "E0508",
            ErrorCode::W0101 => "W0101",
            ErrorCode::W0102 => "W0102",
            ErrorCode::W0103 => "W0103",
        }
    }

    /// Old-style `Exxxx` name, where applicable. Used during the
    /// migration so user-facing diagnostics keep printing the legacy
    /// code until vague 6 cuts over.
    pub fn legacy_name(&self) -> Option<&'static str> {
        match self {
            ErrorCode::E0101 => Some("E0001"),
            ErrorCode::E0102 => Some("E0002"),
            ErrorCode::E0201 => Some("E0003"),
            ErrorCode::E0202 => Some("E0004"),
            ErrorCode::E0401 => Some("E0005"),
            ErrorCode::E0108 => Some("E0006"),
            ErrorCode::E0301 => Some("E0008"),
            ErrorCode::E0109 => Some("E0009"),
            ErrorCode::E0302 => Some("E0013"),
            ErrorCode::E0103 => Some("E0014"),
            ErrorCode::E0106 => Some("E0015"),
            ErrorCode::E0107 => Some("E0016"),
            ErrorCode::E0104 => Some("E0017"),
            ErrorCode::E0105 => Some("E0018"),
            ErrorCode::E0501 => Some("E0280"),
            ErrorCode::E0502 => Some("E0281"),
            ErrorCode::E0503 => Some("E0282"),
            _ => None,
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_str_matches_variant() {
        assert_eq!(ErrorCode::E0101.as_str(), "E0101");
        assert_eq!(ErrorCode::W0101.as_str(), "W0101");
    }

    #[test]
    fn legacy_name_for_known_codes() {
        assert_eq!(ErrorCode::E0101.legacy_name(), Some("E0001"));
        assert_eq!(ErrorCode::E0501.legacy_name(), Some("E0280"));
        assert_eq!(ErrorCode::E0504.legacy_name(), None);
    }
}
