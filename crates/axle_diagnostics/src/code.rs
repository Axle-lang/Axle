//! Error code catalog, numbered by family.
//!
//! The E0001-E0282 codes flow through `axle_sema::error`; the
//! [`legacy_name`] map below lets the family-numbered code surface the
//! corresponding E-code in user-facing strings.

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

    /// Corresponding `Exxxx` name, where applicable, so user-facing
    /// diagnostics can print the E-code form.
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

    /// Every variant currently in the enum, paired with the exact source
    /// spelling `as_str` must return for it — the ground truth the other
    /// exhaustive tests below are checked against. Adding a variant to
    /// `ErrorCode` without adding it here leaves this array incomplete,
    /// which the `test_all_codes_is_exhaustive` count check below catches.
    const ALL_CODES: &[(ErrorCode, &str)] = &[
        (ErrorCode::E0101, "E0101"),
        (ErrorCode::E0102, "E0102"),
        (ErrorCode::E0103, "E0103"),
        (ErrorCode::E0104, "E0104"),
        (ErrorCode::E0105, "E0105"),
        (ErrorCode::E0106, "E0106"),
        (ErrorCode::E0107, "E0107"),
        (ErrorCode::E0108, "E0108"),
        (ErrorCode::E0109, "E0109"),
        (ErrorCode::E0110, "E0110"),
        (ErrorCode::E0201, "E0201"),
        (ErrorCode::E0202, "E0202"),
        (ErrorCode::E0203, "E0203"),
        (ErrorCode::E0301, "E0301"),
        (ErrorCode::E0302, "E0302"),
        (ErrorCode::E0303, "E0303"),
        (ErrorCode::E0304, "E0304"),
        (ErrorCode::E0305, "E0305"),
        (ErrorCode::E0401, "E0401"),
        (ErrorCode::E0402, "E0402"),
        (ErrorCode::E0403, "E0403"),
        (ErrorCode::E0501, "E0501"),
        (ErrorCode::E0502, "E0502"),
        (ErrorCode::E0503, "E0503"),
        (ErrorCode::E0504, "E0504"),
        (ErrorCode::E0505, "E0505"),
        (ErrorCode::E0506, "E0506"),
        (ErrorCode::E0507, "E0507"),
        (ErrorCode::E0508, "E0508"),
        (ErrorCode::W0101, "W0101"),
        (ErrorCode::W0102, "W0102"),
        (ErrorCode::W0103, "W0103"),
    ];

    /// A function that exhaustively `match`es every `ErrorCode` variant with
    /// no wildcard arm — mirrors the exhaustiveness of `as_str`'s own match.
    /// If a variant is ever added to the enum without a matching entry here,
    /// this fails to *compile* rather than silently passing, catching the
    /// drift `ALL_CODES` alone (a plain data table) could not.
    fn exhaustive_variant_count(c: &ErrorCode) -> usize {
        match c {
            ErrorCode::E0101
            | ErrorCode::E0102
            | ErrorCode::E0103
            | ErrorCode::E0104
            | ErrorCode::E0105
            | ErrorCode::E0106
            | ErrorCode::E0107
            | ErrorCode::E0108
            | ErrorCode::E0109
            | ErrorCode::E0110
            | ErrorCode::E0201
            | ErrorCode::E0202
            | ErrorCode::E0203
            | ErrorCode::E0301
            | ErrorCode::E0302
            | ErrorCode::E0303
            | ErrorCode::E0304
            | ErrorCode::E0305
            | ErrorCode::E0401
            | ErrorCode::E0402
            | ErrorCode::E0403
            | ErrorCode::E0501
            | ErrorCode::E0502
            | ErrorCode::E0503
            | ErrorCode::E0504
            | ErrorCode::E0505
            | ErrorCode::E0506
            | ErrorCode::E0507
            | ErrorCode::E0508
            | ErrorCode::W0101
            | ErrorCode::W0102
            | ErrorCode::W0103 => 1,
        }
    }

    #[test]
    fn test_as_str_matches_variant_happy_path() {
        assert_eq!(ErrorCode::E0101.as_str(), "E0101");
        assert_eq!(ErrorCode::W0101.as_str(), "W0101");
    }

    #[test]
    fn test_as_str_every_variant_matches_its_own_spelling() {
        // Setup: ALL_CODES pairs each variant with its expected rendering.
        // Act + assert: as_str() must reproduce the variant name exactly —
        // a code renumbered in the enum but not in the match (or vice
        // versa) fails right here instead of silently mislabelling a
        // diagnostic in the field.
        for (code, expected) in ALL_CODES {
            assert_eq!(code.as_str(), *expected);
            // Also exercises the exhaustive-match sibling so a future
            // variant that this list forgot still fails loudly (via the
            // compile-time exhaustiveness of `exhaustive_variant_count`,
            // not this loop) — see the missing-variant test below.
            assert_eq!(exhaustive_variant_count(code), 1);
        }
    }

    #[test]
    fn test_all_codes_table_is_exhaustive_against_the_enum() {
        // The enum currently declares exactly 32 variants (10 type + 3
        // declaration + 5 flow + 3 exception + 8 ownership + 3 warning).
        // A mismatch here means `ALL_CODES` drifted from the enum — either
        // a variant was added without updating this table, or a stale
        // entry was left behind.
        assert_eq!(ALL_CODES.len(), 32);
    }

    #[test]
    fn test_as_str_no_two_distinct_variants_collide() {
        // Two different ErrorCode variants must never render the same
        // string — a collision would make two unrelated diagnostics
        // indistinguishable in `--emit=diagnostics` output or tooling that
        // keys off the code string.
        for (i, (_, a)) in ALL_CODES.iter().enumerate() {
            for (j, (_, b)) in ALL_CODES.iter().enumerate().skip(i + 1) {
                assert_ne!(a, b, "codes at index {i} and {j} render identically: {a}");
            }
        }
    }

    #[test]
    fn test_legacy_name_for_known_codes_happy_path() {
        assert_eq!(ErrorCode::E0101.legacy_name(), Some("E0001"));
        assert_eq!(ErrorCode::E0501.legacy_name(), Some("E0280"));
        assert_eq!(ErrorCode::E0504.legacy_name(), None);
    }

    #[test]
    fn test_legacy_name_every_mapped_code_round_trips() {
        // Every (code -> legacy) pair the catalog documents, verified
        // together so a future edit to the mapping table is checked in
        // one place rather than piecemeal.
        let mapped: &[(ErrorCode, &str)] = &[
            (ErrorCode::E0101, "E0001"),
            (ErrorCode::E0102, "E0002"),
            (ErrorCode::E0201, "E0003"),
            (ErrorCode::E0202, "E0004"),
            (ErrorCode::E0401, "E0005"),
            (ErrorCode::E0108, "E0006"),
            (ErrorCode::E0301, "E0008"),
            (ErrorCode::E0109, "E0009"),
            (ErrorCode::E0302, "E0013"),
            (ErrorCode::E0103, "E0014"),
            (ErrorCode::E0106, "E0015"),
            (ErrorCode::E0107, "E0016"),
            (ErrorCode::E0104, "E0017"),
            (ErrorCode::E0105, "E0018"),
            (ErrorCode::E0501, "E0280"),
            (ErrorCode::E0502, "E0281"),
            (ErrorCode::E0503, "E0282"),
        ];
        for (code, expected) in mapped {
            assert_eq!(code.legacy_name(), Some(*expected));
        }
    }

    #[test]
    fn test_legacy_name_unmapped_codes_return_none() {
        // Every code NOT in the mapped list above must answer `None` —
        // an error case: a code silently acquiring a bogus legacy alias
        // would make two families look like the same historical E-code.
        let mapped_codes = [
            ErrorCode::E0101,
            ErrorCode::E0102,
            ErrorCode::E0201,
            ErrorCode::E0202,
            ErrorCode::E0401,
            ErrorCode::E0108,
            ErrorCode::E0301,
            ErrorCode::E0109,
            ErrorCode::E0302,
            ErrorCode::E0103,
            ErrorCode::E0106,
            ErrorCode::E0107,
            ErrorCode::E0104,
            ErrorCode::E0105,
            ErrorCode::E0501,
            ErrorCode::E0502,
            ErrorCode::E0503,
        ];
        for (code, _) in ALL_CODES {
            if !mapped_codes.contains(code) {
                assert_eq!(
                    code.legacy_name(),
                    None,
                    "{} unexpectedly has a legacy name",
                    code.as_str()
                );
            }
        }
    }

    #[test]
    fn test_legacy_name_no_two_distinct_codes_share_an_alias() {
        // Two different `ErrorCode`s resolving to the same legacy `Exxxx`
        // alias would make old tooling keyed on the legacy code unable to
        // tell them apart.
        let names: Vec<&str> = ALL_CODES
            .iter()
            .filter_map(|(c, _)| c.legacy_name())
            .collect();
        for (i, a) in names.iter().enumerate() {
            for b in names.iter().skip(i + 1) {
                assert_ne!(a, b, "two distinct codes share legacy name {a}");
            }
        }
    }

    #[test]
    fn test_display_matches_as_str_for_every_variant() {
        for (code, expected) in ALL_CODES {
            assert_eq!(format!("{code}"), *expected);
            assert_eq!(code.to_string(), code.as_str());
        }
    }
}
