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

// ── CONV-022 / CONV-023 — the panic family, and the hollow `.expect("")` ───

#[test]
fn test_no_panic_family_every_macro_is_rejected() {
    let t = tree(&[(
        "lib.rs",
        r#"
pub fn classify(kind: u32) -> &'static str {
    match kind {
        0 => "leaf",
        1 => panic!("unknown kind"),
        2 => unreachable!("no caller passes two"),
        3 => todo!(),
        _ => unimplemented!(),
    }
}
"#,
    )]);
    let f = findings(&t, Rule::NoPanicFamily);
    assert_eq!(f.len(), 4, "one per macro: {f:?}");
}

#[test]
fn test_no_panic_family_hollow_expect_is_rejected() {
    let t = tree(&[(
        "lib.rs",
        r#"
pub fn read(v: Option<u32>) -> u32 {
    v.expect("")
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::NoPanicFamily).len(), 1);
}

/// A panic the compiler evaluates is a build failure, not a crash. The rule's
/// rationale — a crash with no diagnostic, whose unwind can cross the FFI
/// boundary — does not reach it, and modelling it as a typed error would move
/// a build failure to runtime.
///
/// The text scanner needed a hand-kept allowlist of blessed lines to say this,
/// plus a staleness check so an entry that stopped matching failed the run.
/// Here it is the structure: the walk knows it is inside a `const` because it
/// entered through one.
#[test]
fn test_no_panic_family_const_initialiser_is_accepted() {
    let t = tree(&[(
        "lib.rs",
        r#"
use std::alloc::Layout;

const CHUNK_SIZE: usize = 64 * 1024;
const ALIGN: usize = 16;

const CHUNK_LAYOUT: Layout = match Layout::from_size_align(CHUNK_SIZE, ALIGN) {
    Ok(l) => l,
    Err(_) => panic!("arena chunk layout is statically invalid"),
};

static FALLBACK: usize = match CHUNK_SIZE.checked_mul(2) {
    Some(n) => n,
    None => panic!("the chunk size doubles within a usize"),
};

pub fn layout() -> Layout {
    let _ = FALLBACK;
    CHUNK_LAYOUT
}
"#,
    )]);
    assert!(
        findings(&t, Rule::NoPanicFamily).is_empty(),
        "a compile-time panic is a build failure, not a crash"
    );
}

/// The exemption is a property of the expression, not of the file that holds
/// it. An allowlist keyed on a path would have granted the whole file the
/// moment one line in it was justified.
#[test]
fn test_no_panic_family_runtime_panic_beside_a_const_is_rejected() {
    let t = tree(&[(
        "lib.rs",
        r#"
const LIMIT: usize = match 8usize.checked_mul(2) {
    Some(n) => n,
    None => panic!("the limit doubles within a usize"),
};

pub fn at(index: usize) -> usize {
    if index >= LIMIT {
        panic!("index out of range");
    }
    index
}
"#,
    )]);
    let f = findings(&t, Rule::NoPanicFamily);
    assert_eq!(f.len(), 1, "only the runtime one: {f:?}");
    assert_eq!(f[0].1, 9, "and it is the one inside the function");
}

#[test]
fn test_no_panic_family_typed_error_and_named_invariant_are_accepted() {
    let t = tree(&[(
        "lib.rs",
        r#"
pub fn classify(kind: u32) -> Result<&'static str, String> {
    match kind {
        0 => Ok("leaf"),
        other => Err(format!("unclassified node kind {other}")),
    }
}

pub fn asserted(v: Option<u32>) -> u32 {
    v.expect("the seed is filed before any node reads it")
}

pub fn checked(lo: u32, hi: u32) -> u32 {
    debug_assert!(lo <= hi, "an interval is built low-first");
    assert!(hi >= lo);
    hi - lo
}
"#,
    )]);
    assert!(findings(&t, Rule::NoPanicFamily).is_empty());
}

#[test]
fn test_no_panic_family_inside_a_test_module_is_accepted() {
    let t = tree(&[(
        "lib.rs",
        r#"
pub fn f() -> u32 {
    0
}

#[cfg(test)]
mod tests {
    #[test]
    #[should_panic(expected = "not built yet")]
    fn t() {
        todo!("not built yet")
    }
}
"#,
    )]);
    assert!(findings(&t, Rule::NoPanicFamily).is_empty());
}
