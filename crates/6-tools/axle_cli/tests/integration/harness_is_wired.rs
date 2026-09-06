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

use std::fs;
use std::path::PathBuf;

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
