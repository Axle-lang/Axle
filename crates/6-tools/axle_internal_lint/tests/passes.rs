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

use axle_internal_lint::report::Rule;
use axle_internal_lint::{run, Config};
use std::fs;
use tempfile::TempDir;

/// A one-crate repository holding `sources` as `crates/2-sema/axle_sema/src/…`.
///
/// The layout matters: the corpus selects by depth, exactly as the shell
/// suite's `workspace_src_dirs` does, so a fixture that flattened it would
/// exercise nothing.
fn tree(sources: &[(&str, &str)]) -> TempDir {
    let placed: Vec<(String, &str)> = sources
        .iter()
        .map(|(n, b)| (format!("crates/2-sema/axle_sema/src/{n}"), *b))
        .collect();
    let refs: Vec<(&str, &str)> = placed.iter().map(|(n, b)| (n.as_str(), *b)).collect();
    tree_at(&refs)
}

/// The same, with each source at an explicit repository-relative path.
///
/// Several rules are about *which crate* code sits in — codegen may not walk
/// the HIR, sema must — so those fixtures place their files themselves.
fn tree_at(sources: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().expect("a temporary directory is available");
    for (rel, body) in sources {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().expect("the file has a parent"))
            .expect("the fixture tree is writable");
        fs::write(&path, body).expect("the fixture file is writable");
    }
    dir
}

/// A path under `axle_codegen`, where the CONV-001 / CONV-002 rules apply.
fn cg(name: &str) -> String {
    format!("crates/3-codegen/axle_codegen/src/hir_codegen/{name}")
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

// ── CONV-002 — a match on a HIR expr/stmt kind, outside the dispatchers ────

#[test]
fn test_kind_match_outside_a_dispatcher_is_rejected() {
    let t = tree_at(&[(
        &cg("optimization/attrs.rs"),
        r#"
use axle_hir::{HirExpr, HirExprKind};

pub fn width(expr: &HirExpr) -> u32 {
    match &expr.kind {
        HirExprKind::Unit => 1,
        _ => 0,
    }
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::KindMatchOutsideDispatcher).len(), 1);
}

/// The shape rustfmt produces past the width: the scrutinee on its own line.
/// A pattern anchored on `match &<ident>.kind` looks for a spelling the
/// formatter is free not to produce — planted in the real tree, the text gate
/// passed and this rule reported it.
#[test]
fn test_kind_match_split_across_lines_is_still_rejected() {
    let t = tree_at(&[(
        &cg("optimization/attrs.rs"),
        r#"
use axle_hir::{HirExpr, HirExprKind};

pub fn width(expr: &HirExpr) -> u32 {
    match
        &expr.kind
    {
        HirExprKind::Unit => 1,
        _ => 0,
    }
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::KindMatchOutsideDispatcher).len(), 1);
}

#[test]
fn test_kind_matches_macro_is_rejected() {
    let t = tree_at(&[(
        &cg("optimization/attrs.rs"),
        r#"
use axle_hir::{HirExpr, HirExprKind};

pub fn is_unit(expr: &HirExpr) -> bool {
    matches!(&expr.kind, HirExprKind::Unit)
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::KindMatchOutsideDispatcher).len(), 1);
}

#[test]
fn test_kind_match_in_the_declared_dispatcher_is_accepted() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen/src/hir_codegen/expr/dispatcher.rs",
        r#"
use axle_hir::{HirExpr, HirExprKind};

pub fn lower(expr: &HirExpr) -> u32 {
    match &expr.kind {
        HirExprKind::Unit => 1,
        _ => 0,
    }
}
"#,
    )]);
    assert!(findings(&t, Rule::KindMatchOutsideDispatcher).is_empty());
}

/// A stamped classification is not an expression shape. Keyed on the field
/// name instead of the variant, this rule reported `is_fastcc_eligible` — a
/// predicate over stamped scalars that the sibling rule explicitly tolerates.
#[test]
fn test_kind_match_on_a_stamped_classification_is_accepted() {
    let t = tree_at(&[(
        &cg("optimization/attrs.rs"),
        r#"
use axle_hir::{HirFunction, HirFunctionKind};

pub fn is_free(f: &HirFunction) -> bool {
    matches!(f.kind, HirFunctionKind::Free)
}
"#,
    )]);
    assert!(
        findings(&t, Rule::KindMatchOutsideDispatcher).is_empty(),
        "CONV-002 is about expression and statement shapes, not every field named `kind`"
    );
}

/// Sema matches on these variants constantly, and must: it is the side that
/// decides. The rule is a codegen discipline.
#[test]
fn test_kind_match_in_sema_is_accepted() {
    let t = tree(&[(
        "lower.rs",
        r#"
use axle_hir::{HirExpr, HirExprKind};

pub fn stamp(expr: &HirExpr) -> u32 {
    match &expr.kind {
        HirExprKind::Unit => 1,
        _ => 0,
    }
}
"#,
    )]);
    assert!(findings(&t, Rule::KindMatchOutsideDispatcher).is_empty());
}

// ── CONV-001 / CONV-028 — no HIR visitor in codegen ────────────────────────

/// An import inside a module body is indented, so a `^use` anchor never sees
/// it. Planted in the real tree, the text gate passed.
#[test]
fn test_hir_visit_imported_inside_a_module_is_rejected() {
    let t = tree_at(&[(
        &cg("optimization/attrs.rs"),
        r#"
mod inner {
    use axle_hir::visitor::HirVisit;

    pub struct W;
    impl<'ast> HirVisit<'ast> for W {}
}
"#,
    )]);
    assert_eq!(
        findings(&t, Rule::HirVisitInCodegen).len(),
        2,
        "the import and the impl are both declarations of the same walk"
    );
}

#[test]
fn test_hir_visit_in_a_grouped_import_is_rejected() {
    let t = tree_at(&[(
        &cg("optimization/attrs.rs"),
        r#"
use axle_hir::{visitor::HirVisitMut, HirType};

pub fn f(_t: &HirType) -> u32 {
    0
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::HirVisitInCodegen).len(), 1);
}

#[test]
fn test_hir_visit_in_sema_is_accepted() {
    let t = tree(&[(
        "walk.rs",
        r#"
use axle_hir::visitor::HirVisit;

pub struct W;
impl<'ast> HirVisit<'ast> for W {}
"#,
    )]);
    assert!(findings(&t, Rule::HirVisitInCodegen).is_empty());
}

// ── CONV-001 — no codegen signature deriving a fact from an HIR node ───────

#[test]
fn test_hir_walker_fact_signature_is_rejected() {
    let t = tree_at(&[(
        &cg("optimization/attrs.rs"),
        r#"
use axle_hir::HirExpr;

pub fn is_constant(
    expr: &HirExpr,
) -> bool {
    let _ = expr;
    false
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::HirWalkerInCodegen).len(), 1);
}

/// The qualified spelling is the same signature. The text pattern had to name
/// it as an alternative, and until it did, writing `&axle_hir::HirExpr` was
/// enough to leave the gate looking for nothing.
#[test]
fn test_hir_walker_qualified_and_lifetimed_signature_is_rejected() {
    let t = tree_at(&[(
        &cg("optimization/attrs.rs"),
        r#"
pub fn depth<'h>(f: &'h axle_hir::HirFunction) -> usize {
    let _ = f;
    0
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::HirWalkerInCodegen).len(), 1);
}

#[test]
fn test_hir_walker_lowering_and_allowlisted_predicate_are_accepted() {
    let t = tree_at(&[(
        &cg("optimization/attrs.rs"),
        r#"
use axle_hir::{HirExpr, HirFunction};

/// A lowering emits IR; it does not answer a question.
pub fn lower(expr: &HirExpr) -> Result<u32, String> {
    let _ = expr;
    Ok(0)
}

/// On the allowlist, and it reads stamped scalars rather than a shape.
pub fn emits_a_body(f: &HirFunction) -> bool {
    !f.is_native
}
"#,
    )]);
    assert!(findings(&t, Rule::HirWalkerInCodegen).is_empty());
}

// ── CONV-001 at the call — no codegen call to an axle_hir fact helper ──────

#[test]
fn test_hir_fact_call_from_codegen_is_rejected() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/facts.rs",
            r#"
pub struct HirExpr;

/// A fact about an expression's shape, hosted in L0 and still a fact.
pub fn of_operand(expr: &HirExpr) -> bool {
    let _ = expr;
    false
}
"#,
        ),
        (
            &cg("alloc/transitions.rs"),
            r#"
use axle_hir::{facts::of_operand, HirExpr};

pub fn keeps_null_guard(inner: &HirExpr) -> Result<bool, String> {
    Ok(of_operand(inner))
}
"#,
        ),
    ]);
    assert_eq!(findings(&t, Rule::HirFactCallInCodegen).len(), 1);
}

/// A helper taking `&HirType` is not collected: a type is data codegen must
/// read to choose its LLVM types. That is the line CONV-001 draws, and it is
/// drawn on the parameter.
#[test]
fn test_hir_type_helper_call_is_accepted() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/facts.rs",
            r#"
pub struct HirType;

pub fn width_of(ty: &HirType) -> u32 {
    let _ = ty;
    0
}
"#,
        ),
        (
            &cg("alloc/transitions.rs"),
            r#"
use axle_hir::{facts::width_of, HirType};

pub fn slot(ty: &HirType) -> Result<u32, String> {
    Ok(width_of(ty))
}
"#,
        ),
    ]);
    assert!(findings(&t, Rule::HirFactCallInCodegen).is_empty());
}

/// The name in prose is not a call. The text gate matched the name followed by
/// an opening parenthesis, which a comment and a string both produce.
#[test]
fn test_hir_fact_name_in_prose_is_accepted() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/facts.rs",
            r#"
pub struct HirExpr;

pub fn of_operand(expr: &HirExpr) -> bool {
    let _ = expr;
    false
}
"#,
        ),
        (
            &cg("alloc/transitions.rs"),
            r#"
/// The verdict this reads was stamped upstream; codegen never calls
/// `of_operand(expr)` itself.
pub fn keeps_null_guard(stamped: bool) -> Result<bool, String> {
    let _ = "of_operand(expr) is what this replaced";
    Ok(stamped)
}
"#,
        ),
    ]);
    assert!(findings(&t, Rule::HirFactCallInCodegen).is_empty());
}
