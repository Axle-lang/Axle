//! A pass is tested or it is decoration.
//!
//! Every pass is run against source it **must reject** and source it **must
//! accept**. The pair is the only thing that separates "this pass found
//! nothing" from "this pass looks for nothing" — the failure that let
//! `check_no_burst_builder.sh` report OK over sixty-eight violations, and that
//! left `check_layers.sh` accepting a dependency edge climbing three layers.
//!
//! The source is a **string literal**, and the tree is built in a temporary
//! directory. A fixture committed under `crates/` would be read by this
//! repository's own gates, so a file written to be wrong would fail rules it
//! was never addressed to — the reason `axle_doccheck` does the same, and the
//! reason the shell suite needed two hundred committed files to say what these
//! say in a `&str`.

use axle_lint::report::Rule;
use axle_lint::{run, Config};
use std::fs;
use tempfile::TempDir;

/// A one-crate repository holding `sources` as `crates/2-sema/axle_sema/src/…`.
///
/// The layout matters: the corpus selects by depth, exactly as the shell
/// suite's `workspace_src_dirs` does, so a fixture that flattened it would
/// exercise nothing.
fn tree(sources: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().expect("a temporary directory is available");
    for (name, body) in sources {
        let path = dir.path().join("crates/2-sema/axle_sema/src").join(name);
        fs::create_dir_all(path.parent().expect("the file has a parent"))
            .expect("the fixture tree is writable");
        fs::write(&path, body).expect("the fixture file is writable");
    }
    dir
}

/// The findings of one rule over a tree, as `(file, line)` pairs.
fn findings(dir: &TempDir, rule: Rule) -> Vec<(String, usize)> {
    let mut cfg = Config::new(dir.path());
    cfg.only = vec![rule];
    let out = run(&cfg);
    assert!(
        out.unparsed.is_empty(),
        "the fixture must parse, or the pass is being asked nothing: {:?}",
        out.unparsed
    );
    assert!(out.files > 0, "the fixture tree was not read at all");
    out.report
        .of(rule)
        .into_iter()
        .map(|f| (f.file.to_string_lossy().replace('\\', "/"), f.line))
        .collect()
}

// ── CONV-021 — no `.unwrap()` in production ────────────────────────────────

#[test]
fn test_no_unwrap_production_call_is_rejected() {
    let t = tree(&[(
        "lib.rs",
        r#"
pub fn read(v: Option<u32>) -> u32 {
    v.unwrap()
}
"#,
    )]);
    let f = findings(&t, Rule::NoUnwrap);
    assert_eq!(f.len(), 1, "the production call must be reported: {f:?}");
}

/// The shape a text scanner loses: rustfmt breaks a long chain across lines,
/// and `.unwrap()` no longer sits beside the receiver on one of them. This is
/// the exact failure that kept `check_no_burst_builder.sh` green over sixty-
/// eight violations, asked of the rule it would hit here.
#[test]
fn test_no_unwrap_call_split_across_lines_is_still_rejected() {
    let t = tree(&[(
        "lib.rs",
        r#"
pub fn read(v: Option<u32>) -> u32 {
    v
        .map(|n| n + 1)
        .filter(|n| *n > 0)
        .unwrap()
}
"#,
    )]);
    let f = findings(&t, Rule::NoUnwrap);
    assert_eq!(f.len(), 1, "a reformatted chain is the same call: {f:?}");
}

/// Production code written *below* an inline test module is production code.
/// A line scanner that took "everything after the first `#[cfg(test)]`" as
/// test code hid exactly this from every gate at once.
#[test]
fn test_no_unwrap_production_after_a_test_module_is_rejected() {
    let t = tree(&[(
        "lib.rs",
        r#"
#[cfg(test)]
mod tests {
    #[test]
    fn t() {
        let v: Option<u32> = Some(1);
        let _ = v.unwrap();
    }
}

pub fn later(v: Option<u32>) -> u32 {
    v.unwrap()
}
"#,
    )]);
    let f = findings(&t, Rule::NoUnwrap);
    assert_eq!(
        f.len(),
        1,
        "only the production call below the test module: {f:?}"
    );
    assert_eq!(f[0].1, 12, "and it is the one on the production line");
}

#[test]
fn test_no_unwrap_documented_alternatives_are_accepted() {
    let t = tree(&[(
        "lib.rs",
        r#"
pub fn a(v: Option<u32>) -> u32 {
    v.unwrap_or(0)
}

pub fn b(v: Option<u32>) -> u32 {
    v.unwrap_or_else(|| 0)
}

pub fn c(v: Option<u32>) -> u32 {
    v.unwrap_or_default()
}

pub fn d(v: Option<u32>) -> u32 {
    v.expect("the seed is filed before any node reads it")
}
"#,
    )]);
    assert!(findings(&t, Rule::NoUnwrap).is_empty());
}

#[test]
fn test_no_unwrap_inside_a_test_module_is_accepted() {
    let t = tree(&[(
        "lib.rs",
        r#"
pub fn f(v: Option<u32>) -> u32 {
    v.unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn t() {
        let v: Option<u32> = Some(1);
        assert_eq!(v.unwrap(), 1);
    }
}
"#,
    )]);
    assert!(findings(&t, Rule::NoUnwrap).is_empty());
}

#[test]
fn test_no_unwrap_in_a_test_file_is_accepted() {
    let t = tree(&[(
        "tests/helpers.rs",
        r#"
pub fn build() -> u32 {
    Some(1u32).unwrap()
}
"#,
    )]);
    assert!(findings(&t, Rule::NoUnwrap).is_empty());
}

/// The false positive the text scanner produced on this repository's own
/// source: the advice string of a diagnostic that tells the reader not to
/// write `.unwrap()`. A rule that reports correct code is a rule somebody
/// appends `|| true` to, which is why this is asserted and not merely
/// expected.
#[test]
fn test_no_unwrap_inside_a_string_literal_is_accepted() {
    let t = tree(&[(
        "lib.rs",
        r#"
pub fn advice() -> &'static str {
    "replace .unwrap() with ? or .expect(\"<invariant>\")"
}
"#,
    )]);
    assert!(
        findings(&t, Rule::NoUnwrap).is_empty(),
        "a call is a call; text that spells one is not"
    );
}

/// The same, in the other place a text scanner cannot tell code from prose.
#[test]
fn test_no_unwrap_inside_a_doc_comment_is_accepted() {
    let t = tree(&[(
        "lib.rs",
        r#"
/// What this replaces.
///
/// ```ignore
/// let n = maybe().unwrap();
/// ```
pub fn documented() -> u32 {
    0
}

pub fn trailing() -> u32 {
    7 // a note mentioning .unwrap() after code on the same line
}
"#,
    )]);
    assert!(findings(&t, Rule::NoUnwrap).is_empty());
}
