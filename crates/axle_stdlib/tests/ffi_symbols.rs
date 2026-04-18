//! Audit `AXLE_STDLIB_REFONTE.md` §annexe B item 5 — the stdlib
//! must export at least 50 `__axle_stdlib_*` FFI symbols. The
//! original diagnostic C1 was that the runtime had ≈ 6 plumbed
//! symbols (print, println, exit, sleep, now, __string_concat).
//! After the refonte the target is ≥ 50, with the current inventory
//! sitting at 79 (system=3, io=23, net=18, concurrent=35).
//!
//! This test parses `native/*.rs` with `syn` and counts
//! `#[axle_native]` annotations. The coupling to actual export
//! symbols is guaranteed by two separate mechanisms already under
//! test:
//!
//! - The `#[axle_native]` proc-macro expands to a
//!   `#[no_mangle] pub extern "C"` shim whose name is the mangled
//!   `__axle_stdlib_*` form (verified by
//!   `axle_stdlib_macros/tests/expansion.rs`).
//! - `build.rs` asserts every `native fn` in the `.axle` sibling has
//!   a matching Rust `#[axle_native]` export with the right mangled
//!   name, and fails the build otherwise (§5.5).
//!
//! Together these guarantee "counted `#[axle_native]` == exported
//! `__axle_stdlib_*` symbols". If either mechanism ever breaks the
//! equivalence the build fails before this test runs, so the count
//! here is trustworthy.

use std::fs;
use std::path::PathBuf;

const MIN_EXPECTED: usize = 50;

/// Walk `native/*.rs` and return all function idents whose
/// attribute list contains an `#[axle_native]` entry.
fn collect_axle_native_exports() -> Vec<(PathBuf, String)> {
    let native_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("native");
    let mut out = Vec::new();

    for entry in fs::read_dir(&native_dir).expect("native/ must exist") {
        let entry = entry.expect("readdir");
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("rs") {
            continue;
        }
        let text = fs::read_to_string(&path).expect("read native file");
        let file: syn::File = match syn::parse_str(&text) {
            Ok(f) => f,
            Err(e) => panic!("native/{}: syn parse failed: {}", path.display(), e),
        };
        for item in file.items {
            let syn::Item::Fn(func) = item else { continue };
            let is_native = func.attrs.iter().any(|a| {
                a.path()
                    .segments
                    .last()
                    .map(|seg| seg.ident == "axle_native")
                    .unwrap_or(false)
            });
            if is_native {
                out.push((path.clone(), func.sig.ident.to_string()));
            }
        }
    }
    out
}

#[test]
fn stdlib_exports_at_least_fifty_ffi_symbols() {
    let exports = collect_axle_native_exports();
    assert!(
        exports.len() >= MIN_EXPECTED,
        "audit §annexe B item 5: expected ≥ {} `#[axle_native]` exports, got {}",
        MIN_EXPECTED,
        exports.len(),
    );
}

#[test]
fn stdlib_exports_are_unique() {
    let exports = collect_axle_native_exports();
    let mut seen = std::collections::HashSet::new();
    let mut duplicates = Vec::new();
    for (path, name) in &exports {
        let key = format!("{}::{}", path.file_stem().unwrap().to_string_lossy(), name);
        if !seen.insert(key.clone()) {
            duplicates.push(key);
        }
    }
    assert!(
        duplicates.is_empty(),
        "`#[axle_native]` exports must be unique per file — duplicates: {:?}",
        duplicates,
    );
}
