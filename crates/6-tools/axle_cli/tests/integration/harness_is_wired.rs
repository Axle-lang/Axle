//! Every module under `tests/integration/` is declared by `integration.rs`.
//!
//! A test file that no `mod` declaration reaches is not a slow test or a
//! failing one — it is not compiled. `cargo test` reports the suite green,
//! the file sits in the directory looking like coverage, and the property it
//! was written to hold is unheld. Three modules were in exactly that state:
//! `field_len_ir`, `codegen_unit_equivalence` and `incremental_workspace` —
//! and `incremental_workspace` was even described in this crate's own header
//! as part of the suite.
//!
//! Reading the directory rather than a list is the point: a list would need
//! the same edit the `mod` declaration needs, so it would be missing in
//! exactly the cases this test exists to catch.
//!
//! A sample's header is held the same way: a claim spelled in a way no runner
//! reads is a claim nobody checks, and the sample is then not even run.

use std::fs;
use std::path::PathBuf;

use super::support::{collect_axle_files, workspace_root};

/// What every header claiming a result starts with. The header is that word up to
/// its colon, so prose naming one is no claim.
const CLAIM_PREFIX: &str = "// EXPECT";

/// The claims a runner reads: `support.rs` here, `tests/samples.rs` in `axle_sema`.
const CLAIMS_READ: [&str; 4] = [
    "// EXPECT_ERROR:",
    "// EXPECTED_EXIT:",
    "// EXPECTED_STDERR:",
    "// EXPECTED_STDOUT:",
];

/// The lines of `source` that claim a result under a header no runner reads.
fn unread_claims(source: &str) -> Vec<&str> {
    source
        .lines()
        .map(str::trim)
        .filter(|line| {
            line.strip_prefix(CLAIM_PREFIX)
                .and_then(|rest| rest.split_whitespace().next())
                .is_some_and(|word| word.ends_with(':'))
        })
        .filter(|line| !CLAIMS_READ.iter().any(|read| line.starts_with(read)))
        .collect()
}

/// `tests/integration/`, from this crate's manifest directory.
fn integration_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("integration")
}

/// Every module the harness declares, by the `#[path]` it declares it with.
fn declared_modules() -> String {
    let entry = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("integration.rs");
    fs::read_to_string(&entry).unwrap_or_else(|e| panic!("read {}: {e}", entry.display()))
}

#[test]
fn every_integration_module_is_declared_by_the_harness() {
    let wiring = declared_modules();
    let dir = integration_dir();
    let mut missing: Vec<String> = Vec::new();

    for entry in fs::read_dir(&dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display())) {
        let path = entry.expect("a directory entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !wiring.contains(&format!("integration/{name}")) {
            missing.push(name.to_string());
        }
    }

    missing.sort();
    assert!(
        missing.is_empty(),
        "these files under tests/integration/ are compiled by nothing, so the \
         properties they assert are unheld and the suite is green anyway — add \
         a `#[path = \"integration/<file>\"] mod <name>;` to tests/integration.rs \
         for each: {missing:?}"
    );
}

#[test]
fn test_unread_claims_a_misspelled_header_is_named_and_a_read_one_is_not() {
    let source = "// EXPECTED_EXIT: 0\n\
                  // EXPECTED_OUTPUT: 7\n\
                  // EXPECT_EXIT: 0\n\
                  // EXPECTED_EXIT is what the runner compares\n";
    assert_eq!(
        unread_claims(source),
        ["// EXPECTED_OUTPUT: 7", "// EXPECT_EXIT: 0"]
    );
}

#[test]
fn test_every_claim_a_sample_makes_is_read_by_a_runner() {
    let mut unread: Vec<String> = Vec::new();
    for path in collect_axle_files(&workspace_root().join("tests/samples")) {
        let source =
            fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        for claim in unread_claims(&source) {
            unread.push(format!("{}: {claim}", path.display()));
        }
    }
    assert!(
        unread.is_empty(),
        "no runner reads these headers, so what they claim is never checked; the \
         ones read are {CLAIMS_READ:?}:\n{}",
        unread.join("\n")
    );
}
