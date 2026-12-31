//! A pass is tested or it is decoration.
//!
//! Every pass is run against source it **must reject** and source it **must
//! accept**. The pair is the only thing that separates "this pass found
//! nothing" from "this pass looks for nothing", which is the failure that let
//! `check_layers.sh` accept a dependency edge climbing three layers.
//!
//! The source is a **string literal**, and the tree is built in a temporary
//! directory. A fixture committed under `crates/` would be read by this
//! repository's own gates, so a file written to be wrong would fail rules it
//! was never addressed to — the reason `axle_doccheck` does the same, and the
//! reason the shell suite needed two hundred committed files to say what these
//! say in a `&str`.

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use axle_internal_lint::corpus::Corpus;
use axle_internal_lint::passes::hir_module_direction::{HirModuleDirection, Layer};
use axle_internal_lint::passes::hir_shape_free_fn_in_sema::{Ceiling, HirShapeFreeFnInSema};
use axle_internal_lint::passes::runtime_module_cycle::{ListedPair, RuntimeModuleCycle};
use axle_internal_lint::passes::Pass;
use axle_internal_lint::report::{Report, Rule};
use axle_internal_lint::{run, Config};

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
        write_manifest(dir.path(), rel);
    }
    dir
}

/// The `Cargo.toml` that makes `crates/<layer>/<crate>` a workspace crate.
///
/// The corpus reads the manifest to tell a crate from any other directory
/// at that depth. A fixture without one is a tree the
/// corpus declines — which is what `findings`' non-vacuity assertion caught
/// as soon as that rule applies, rather than a suite quietly passing over
/// nothing.
fn write_manifest(root: &Path, rel: &str) {
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.len() < 4 || parts[0] != "crates" {
        return;
    }
    let krate = root.join(parts[0]).join(parts[1]).join(parts[2]);
    let manifest = krate.join("Cargo.toml");
    if manifest.exists() {
        return;
    }
    fs::create_dir_all(&krate).expect("the crate directory is writable");
    fs::write(
        &manifest,
        format!(
            "[package]
name = \"{}\"
",
            parts[2]
        ),
    )
    .expect("the manifest is writable");
}

/// A path under `axle_codegen`, where the CONV-001 / CONV-002 rules apply.
fn cg(name: &str) -> String {
    format!("crates/3-codegen/axle_codegen_lowering/src/{name}")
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

// ── the function table — a name is not an identity ─────────────────────────

/// A `.name` compared off a function the table handed out is the finding —
/// whether the table is walked by a closure or by a `for`.
const NAME_FROM_THE_TABLE: &str = r#"
pub fn is_raw_index(program: &HirProgram) -> bool {
    program.functions.iter().any(|f| f.name == "rawHandle")
}

pub fn find_it(program: &HirProgram) -> Option<u32> {
    for f in program.functions.iter() {
        if f.name == "put" {
            return Some(f.id.0);
        }
    }
    None
}
"#;

/// Through the member door: the comparison is about the *member*, which is what
/// a caller means, and the anchor never sees a raw `.name`.
const MEMBER_THROUGH_THE_DOOR: &str = r#"
pub fn is_raw_index(program: &HirProgram) -> bool {
    program.functions.iter().any(|f| f.member_name() == "rawHandle")
}
"#;

#[test]
fn function_name_as_identity_rejects_a_name_read_from_the_table() {
    let dir = tree(&[("m.rs", NAME_FROM_THE_TABLE)]);
    assert_eq!(
        findings(&dir, Rule::FunctionNameAsIdentity).len(),
        2,
        "one finding per compared name, closure form and `for` form alike"
    );
}

#[test]
fn function_name_as_identity_accepts_the_member_door() {
    let dir = tree(&[("m.rs", MEMBER_THROUGH_THE_DOOR)]);
    assert!(
        findings(&dir, Rule::FunctionNameAsIdentity).is_empty(),
        "a comparison through `member_name` is about the member, not a spelling"
    );
}

// ── one writer of release statements ───────────────────────────────────────

/// Each way a variant becomes a value: a struct literal, a call, a function handed over.
const RELEASES_SPELLED_BY_HAND: &str = r#"
pub fn release(ptr: HirExpr, class: TypeId) -> Vec<HirStmtKind> {
    let object = HirStmtKind::DropOwnedObject { class_id: Some(class), ptr, nullable: true };
    let text = crate::stmt::HirStmtKind::StringFree(object.operand());
    let rest = operands().map(HirStmtKind::Free);
    let count = HirExprKind::RefcountDec { inner: object.operand() };
    vec![object, text]
}
"#;

/// Every way of reading one, and the constructions that release nothing.
const RELEASES_READ: &str = r#"
pub fn reads(stmt: &HirStmtKind) -> Option<&HirExpr> {
    if let HirStmtKind::StringFree(text) = stmt {
        return Some(text);
    }
    let HirStmtKind::Expression(value) = stmt else { return None; };
    match stmt {
        HirStmtKind::Free(ptr) | HirStmtKind::DropOwnedObject { ptr, .. } => Some(ptr),
        HirStmtKind::FreeArray { ptr, element_cleanup: _ } => Some(ptr),
        _ => Some(value),
    }
}

pub fn builds(value: HirExpr, slot: Release) -> Vec<HirStmtKind> {
    vec![HirStmtKind::Expression(value), Free(slot), Other::StringFree(slot)]
}
"#;

#[test]
fn test_release_written_outside_door_every_construction_is_rejected() {
    let dir = tree(&[("m.rs", RELEASES_SPELLED_BY_HAND)]);
    let lines: Vec<usize> = findings(&dir, Rule::ReleaseWrittenOutsideDoor)
        .into_iter()
        .map(|(_, line)| line)
        .collect();
    assert_eq!(lines, [3, 4, 5, 6]);
}

#[test]
fn test_release_written_outside_door_a_reader_is_accepted() {
    let dir = tree(&[("m.rs", RELEASES_READ)]);
    let found = findings(&dir, Rule::ReleaseWrittenOutsideDoor);
    assert!(found.is_empty(), "{found:?}");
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
/// and `.unwrap()` does not sit beside the receiver on any one of them.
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

/// A module that opens with `#![cfg(test)]` is test code whatever its name:
/// the `mod` line gating it sits in another file, where no rule reads it. The
/// same body without the attribute is the control, and it is rejected.
#[test]
fn test_no_unwrap_file_gated_as_a_whole_is_test_code() {
    const BODY: &str = r#"
pub fn first(values: &[u32]) -> u32 {
    values.first().copied().unwrap()
}
"#;
    let gated = format!("#![cfg(test)]\n{BODY}");
    let t = tree(&[("lib.rs", "mod fixtures;\n"), ("fixtures.rs", &gated)]);
    assert!(
        findings(&t, Rule::NoUnwrap).is_empty(),
        "a file gated as a whole is not production"
    );

    let t = tree(&[("lib.rs", "mod fixtures;\n"), ("fixtures.rs", BODY)]);
    assert_eq!(
        findings(&t, Rule::NoUnwrap).len(),
        1,
        "the same file without the gate is production"
    );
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
use axle_hir::expr::{HirExpr, HirExprKind};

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
use axle_hir::expr::{HirExpr, HirExprKind};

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
use axle_hir::expr::{HirExpr, HirExprKind};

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
        "crates/3-codegen/axle_codegen_lowering/src/expr/dispatcher.rs",
        r#"
use axle_hir::expr::{HirExpr, HirExprKind};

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
use axle_hir::program::HirFunction;
use axle_hir_core::verdict::HirFunctionKind;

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
use axle_hir::expr::{HirExpr, HirExprKind};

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
use axle_hir::visitor::HirVisitMut;
use axle_hir_core::ty::HirType;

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
use axle_hir::expr::HirExpr;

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
/// it as an alternative, and until it did, writing `&axle_hir::expr::HirExpr` was
/// enough to leave the gate looking for nothing.
#[test]
fn test_hir_walker_qualified_and_lifetimed_signature_is_rejected() {
    let t = tree_at(&[(
        &cg("optimization/attrs.rs"),
        r#"
pub fn depth<'h>(f: &'h axle_hir::program::HirFunction) -> usize {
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
use axle_hir::expr::HirExpr;
use axle_hir::program::HirFunction;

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

/// The reading surface is the door this rule and the confinement rows share: a
/// fact-shaped signature inside `axle_codegen_lowering/src/read/` is the reader being
/// declared, and indicting it would forbid the folder that hosts every reader.
#[test]
fn test_hir_walker_fact_signature_in_reading_surface_is_accepted() {
    let t = tree_at(&[(
        &cg("read/function.rs"),
        r#"
use axle_hir::program::HirFunction;
use axle_hir_core::ids::TypeId;

pub fn machine_frame(f: &HirFunction) -> Option<TypeId> {
    f.machine_frame()
}
"#,
    )]);
    assert!(
        findings(&t, Rule::HirWalkerInCodegen).is_empty(),
        "the reading surface declares the fact-shape, it does not decide one"
    );
}

/// The same signature outside the reading surface is still the decision the
/// rule forbids — the exemption is the folder, not the shape.
#[test]
fn test_hir_walker_fact_signature_outside_reading_surface_is_rejected() {
    let t = tree_at(&[(
        &cg("optimization/attrs.rs"),
        r#"
use axle_hir::program::HirFunction;
use axle_hir_core::ids::TypeId;

pub fn machine_frame(f: &HirFunction) -> Option<TypeId> {
    f.machine_frame()
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::HirWalkerInCodegen).len(), 1);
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
use axle_hir::facts::of_operand;
use axle_hir::expr::HirExpr;

pub fn keeps_null_guard(inner: &HirExpr) -> Result<bool, String> {
    Ok(of_operand(inner))
}
"#,
        ),
    ]);
    assert_eq!(findings(&t, Rule::HirFactCallInCodegen).len(), 1);
}

/// A method on `HirExpr` takes the node as `&self`, which a scan of the typed
/// parameters alone never sees. `reinterprets_bytes` walked the addressing
/// chain and was called from codegen to decide an access's alias tag.
#[test]
fn test_hir_expr_method_call_from_codegen_is_rejected() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/facts.rs",
            r#"
pub struct HirExpr;

impl HirExpr {
    /// A fact about the node's shape, asked of the node itself.
    pub fn reinterprets_bytes(&self) -> bool {
        false
    }
}
"#,
        ),
        (
            &cg("mem/field.rs"),
            r#"
use axle_hir::expr::HirExpr;

pub fn tag(receiver: &HirExpr) -> Result<bool, String> {
    Ok(receiver.reinterprets_bytes())
}
"#,
        ),
    ]);
    assert_eq!(findings(&t, Rule::HirFactCallInCodegen).len(), 1);
}

/// A derivation handed out through a door the receiver test does not spell is
/// still a derivation. `alias` takes no `&HirExpr` of its own — its receiver is
/// a `HirLValue` — so a signature scan sees nothing; it is reached because the
/// body calls the helper that does take the node. This is the shape a rule
/// keyed on the receiver alone would report OK over, and the private helper
/// that computes the fact carries no finding of its own: codegen cannot name
/// it.
#[test]
fn test_hir_fact_reached_through_another_node_is_rejected() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/facts.rs",
            r#"
pub struct HirExpr;

/// The derivation: it takes the node and answers about it.
fn reaches_bytes(expr: &HirExpr) -> bool {
    let _ = expr;
    false
}

pub struct HirLValue;

impl HirLValue {
    /// The same answer, handed out through a node the receiver test does not
    /// spell.
    pub fn alias(&self) -> bool {
        reaches_bytes(&HirExpr)
    }
}
"#,
        ),
        (
            &cg("optimization/metadata/tbaa/tree.rs"),
            r#"
use axle_hir::expr::HirLValue;

pub fn tag(target: &HirLValue) -> Result<bool, String> {
    Ok(target.alias())
}
"#,
        ),
    ]);
    assert_eq!(findings(&t, Rule::HirFactCallInCodegen).len(), 1);
}

/// A projection over a stamped field is not collected, and the test would be
/// wrong to collect it: it reads the stamp sema left and returns the constant
/// the variant fixes, so there is no fact of the program's shape to re-derive —
/// and the alternative, stamping a constant the variant already determines, is
/// a field for nothing.
#[test]
fn test_hir_stamped_projection_call_is_accepted() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/access_bytes.rs",
            r#"
pub enum AccessBytes {
    Declared,
    Reinterpreted,
}

pub struct HirLValue;

impl HirLValue {
    pub fn access_bytes(&self) -> AccessBytes {
        AccessBytes::Reinterpreted
    }
}
"#,
        ),
        (
            &cg("optimization/metadata/tbaa/tree.rs"),
            r#"
use axle_hir_core::verdict::AccessBytes;
use axle_hir::expr::HirLValue;

pub fn tag(target: &HirLValue) -> AccessBytes {
    target.access_bytes()
}
"#,
        ),
    ]);
    assert!(findings(&t, Rule::HirFactCallInCodegen).is_empty());
}

/// Reachability is a property of a declaration, not of its name. A public
/// `classify` taking a `&HirType` answers for itself, however many private
/// helpers elsewhere in L0 share the name — and it is the `&HirType` that says
/// so, a type being data rather than a node.
#[test]
fn test_hir_fact_name_collision_across_files_is_accepted() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/local_collect.rs",
            r#"
pub struct HirExpr;

pub struct LocalCollector;

impl LocalCollector {
    fn classify(&self, expr: &HirExpr) -> u32 {
        let _ = expr;
        0
    }
}
"#,
        ),
        (
            "crates/0-base/axle_hir/src/element_cleanup.rs",
            r#"
pub struct HirType;

pub struct ElementCleanup;

impl ElementCleanup {
    pub fn classify(ty: &HirType) -> u32 {
        let _ = ty;
        0
    }
}
"#,
        ),
        (
            &cg("stmt/drop_enum.rs"),
            r#"
use axle_hir::ElementCleanup;
use axle_hir_core::ty::HirType;

pub fn cleanup(ty: &HirType) -> Result<u32, String> {
    Ok(ElementCleanup::classify(ty))
}
"#,
        ),
    ]);
    assert!(findings(&t, Rule::HirFactCallInCodegen).is_empty());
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
use axle_hir::facts::width_of;
use axle_hir_core::ty::HirType;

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

/// An argument is a call, not an escape. `is_some_and(leaves_via_jump)` hands
/// the helper to a combinator that invokes it in the same expression; reading
/// that as the derivation leaving the graph refuses idiomatic Rust over a
/// derivation that never left — `arm_leaves_join` in `query/flow/control_flow.rs` is
/// exactly this shape.
#[test]
fn test_hir_fact_passed_to_a_combinator_is_accepted() {
    let t = tree_at(&[(
        "crates/0-base/axle_hir/src/query/flow/control_flow.rs",
        r#"
pub struct HirExpr;
pub struct HirStmt {
    pub expr: HirExpr,
}
pub struct HirBlock {
    pub stmts: Vec<HirStmt>,
}

fn walks_bytes(expr: &HirExpr) -> bool {
    let _ = expr;
    false
}

fn leaves_via_jump(stmt: &HirStmt) -> bool {
    walks_bytes(&stmt.expr)
}

pub fn arm_leaves_join(block: &HirBlock) -> bool {
    block.stmts.last().is_some_and(leaves_via_jump)
}
"#,
    )]);
    let f = findings(&t, Rule::HirFactCallInCodegen);
    assert!(
        f.is_empty(),
        "the combinator invokes the helper in the same expression: {f:?}"
    );
}

/// A helper **bound** rather than called leaves the call graph, and codegen can
/// then reach the derivation through the binding — a value the call-site test
/// has no name for. A gate that cannot decide refuses, here, at the line that
/// holds it.
#[test]
fn test_hir_fact_bound_to_a_local_is_rejected() {
    let t = tree_at(&[(
        "crates/0-base/axle_hir/src/facts.rs",
        r#"
pub struct HirExpr;

pub fn walks_bytes(expr: &HirExpr) -> bool {
    let _ = expr;
    false
}

pub fn tag(expr: &HirExpr) -> bool {
    let f = walks_bytes;
    f(expr)
}
"#,
    )]);
    let f = findings(&t, Rule::HirFactCallInCodegen);
    assert_eq!(f.len(), 1, "the binding must be reported: {f:?}");
    assert!(f[0].0.ends_with("facts.rs"));
}

/// A macro body is raw tokens rather than a call expression, so a derivation
/// reached only from inside one is invisible to a walk over call expressions —
/// and the caller that holds it is then never joined, which loses the reach
/// rather than the finding.
#[test]
fn test_hir_fact_called_only_in_a_macro_is_rejected() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/facts.rs",
            r#"
pub struct HirExpr;
pub struct HirBlock;

pub fn walks_bytes(expr: &HirExpr) -> bool {
    let _ = expr;
    false
}

pub fn terminates(block: &HirBlock) -> bool {
    debug_assert!(walks_bytes(&HirExpr));
    let _ = block;
    true
}
"#,
        ),
        (
            &cg("stmt/terminates.rs"),
            r#"
use axle_hir::facts::terminates;
use axle_hir::stmt::HirBlock;

pub fn arm_done(block: &HirBlock) -> Result<bool, String> {
    Ok(terminates(block))
}
"#,
        ),
    ]);
    assert_eq!(findings(&t, Rule::HirFactCallInCodegen).len(), 1);
}

// ── CONV-024 / CONV-025 / CONV-012 / CONV-005 / CONV-006 — the SSOT lot ────

#[test]
fn test_dummy_span_in_production_is_rejected() {
    let t = tree(&[(
        "err.rs",
        r#"
use axle_diagnostics::Span;

pub fn report() -> Span {
    Span::dummy()
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::NoDummySpan).len(), 1);
}

/// The name in prose is not a construction. The text scanner subtracted lines
/// that *begin* with `//`, so the rule's own explanation, written beside the
/// code it governs, was a finding.
#[test]
fn test_dummy_span_named_in_prose_is_accepted() {
    let t = tree(&[(
        "err.rs",
        r#"
use axle_diagnostics::Span;

/// Never `Span::dummy()` here — a synthesised node carries `RuntimeSynth`.
pub fn report(function: String) -> Span {
    let _ = "Span::dummy() is the tests' spelling";
    Span::RuntimeSynth { function }
}
"#,
    )]);
    assert!(findings(&t, Rule::NoDummySpan).is_empty());
}

#[test]
fn test_typeid_zero_in_both_spellings_is_rejected() {
    let t = tree(&[(
        "lower.rs",
        r#"
use axle_hir_core::ids::TypeId;

pub fn a() -> TypeId {
    TypeId::new(0)
}

pub fn b() -> TypeId {
    TypeId::default()
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::NoTypeIdZero).len(), 2);
}

#[test]
fn test_typeid_of_a_resolved_index_is_accepted() {
    let t = tree(&[(
        "lower.rs",
        r#"
use axle_hir_core::ids::TypeId;

pub fn resolved(index: u32) -> TypeId {
    TypeId::new(index)
}
"#,
    )]);
    assert!(findings(&t, Rule::NoTypeIdZero).is_empty());
}

#[test]
fn test_static_call_with_a_prepended_self_is_rejected() {
    let t = tree_at(&[(
        "crates/2-sema/axle_sema_lowering/src/hir_builder/expr/calls.rs",
        r#"
pub fn dispatch(ctx: &mut Ctx, args: &mut Vec<Expr>, is_static: bool) {
    if is_static {
        args.insert(0, ctx.make_expr(ExprKind::SelfExpr));
    }
}

pub struct Ctx;
pub struct Expr;
pub enum ExprKind {
    SelfExpr,
}

impl Ctx {
    fn make_expr(&mut self, _k: ExprKind) -> Expr {
        Expr
    }
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::StaticFnSelfArg).len(), 1);
}

#[test]
fn test_an_ordinary_insert_at_zero_is_accepted() {
    let t = tree_at(&[(
        "crates/2-sema/axle_sema_lowering/src/hir_builder/expr/calls.rs",
        r#"
pub fn prepend(args: &mut Vec<u32>, first: u32) {
    args.insert(0, first);
}
"#,
    )]);
    assert!(findings(&t, Rule::StaticFnSelfArg).is_empty());
}

/// Every shape an id reaches a declaration in: a field, a parameter, a collection, the
/// key of a map, a short name.
#[test]
fn test_bare_id_carried_as_an_integer_is_rejected() {
    let t = tree_at(&[(
        "crates/2-sema/axle_sema_passes/src/hir_analyses/slots.rs",
        r#"
pub struct Slot {
    pub class_id: u32,
    pub field_index: Option<usize>,
}
pub fn owners(method_ids: &[u32], fid: u32) -> usize {
    let local_ids: std::collections::HashMap<u32, bool> = Default::default();
    method_ids.len() + fid as usize + local_ids.len()
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::BareId).len(), 5);
}

/// A typed id, a count, a domain with no type of its own, a map from an id to a number
/// and a test helper all stand.
#[test]
fn test_bare_id_a_number_that_is_no_id_is_accepted() {
    let t = tree_at(&[(
        "crates/2-sema/axle_sema_passes/src/hir_analyses/slots.rs",
        r#"
pub struct Slot {
    pub class_id: TypeId,
    pub next_local_id: u32,
    pub argument_index: usize,
    pub uses_by_local_id: std::collections::HashMap<LocalId, u32>,
}

#[cfg(test)]
mod tests {
    fn call_of(function_id: u32) -> u32 {
        function_id
    }
}
"#,
    )]);
    assert!(findings(&t, Rule::BareId).is_empty());
}

/// A kernel numbers the nodes of a graph, whatever its caller calls them.
#[test]
fn test_bare_id_in_a_kernel_is_accepted() {
    let t = tree_at(&[(
        "crates/2-sema/axle_sema_kernel/src/graph/nodes.rs",
        "pub fn enter(node_id: u32) -> u32 {\n    node_id\n}\n",
    )]);
    assert!(findings(&t, Rule::BareId).is_empty());
}

/// An ABI symbol has one home, so a second copy is a violation wherever it is
/// written — a private `const` included, because a rename does not reach it.
#[test]
fn test_abi_symbol_literal_is_rejected_even_in_a_const() {
    let t = tree_at(&[(
        &cg("alloc/arena.rs"),
        r#"
const ARENA: &str = "__axle_arena_allocate";

pub fn name() -> &'static str {
    ARENA
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::InlineSymbolLiteral).len(), 1);
}

/// A label spelled straight into a builder call has no author.
#[test]
fn test_label_literal_in_argument_position_is_rejected() {
    let t = tree_at(&[(
        &cg("mem/index.rs"),
        r#"
pub fn emit(b: &mut Vec<String>) {
    b.push(load("arena.fast.ptr"));
}

fn load(name: &str) -> String {
    name.to_string()
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::InlineSymbolLiteral).len(), 1);
}

/// A label bound to a name is the prescribed fix, not the fault: the kernel is
/// language-agnostic and cannot reach `labels/`, so a file-local `const` is
/// exactly what its own gate's message asks for.
#[test]
fn test_label_named_by_a_const_is_accepted() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen_llvm_kernel/src/builder/operators/arith.rs",
        r#"
const MULHI_LO: &str = "mulhi.l128";

pub fn emit(b: &mut Vec<String>) {
    b.push(load(MULHI_LO));
}

fn load(name: &str) -> String {
    name.to_string()
}
"#,
    )]);
    assert!(findings(&t, Rule::InlineSymbolLiteral).is_empty());
}

/// A diagnostic *about* an intrinsic is not a label. Matching a leading
/// `llvm.` rather than the whole string reported three of these.
#[test]
fn test_a_message_about_an_intrinsic_is_accepted() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen_llvm_kernel/src/builder/mem/prefetch.rs",
        r#"
pub fn check(rw: u32) -> Result<(), String> {
    if rw > 1 {
        return Err("llvm.prefetch rw operand is 0 (read) or 1 (write)".to_string());
    }
    Ok(())
}
"#,
    )]);
    assert!(findings(&t, Rule::InlineSymbolLiteral).is_empty());
}

// ── CONV-008 / CONV-009 / CONV-026 / CONV-004 — the structure lot ─────────

/// The four-line lookback becomes the nesting: the `format!` is an argument of
/// the diagnostic construction, however the lines fall.
#[test]
fn test_inline_diagnostic_message_is_rejected() {
    let t = tree(&[(
        "check.rs",
        r#"
pub fn verify(name: &str) -> Result<(), String> {
    Err(format!(
        "the class {name} has no destructor to chain",
    ))
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::DiagMessageInline).len(), 1);
}

#[test]
fn test_a_factory_call_and_a_label_format_are_accepted() {
    let t = tree(&[(
        "check.rs",
        r#"
pub fn verify(name: &str) -> Result<(), String> {
    Err(msg::no_destructor_to_chain(name))
}

/// Not a message: a label, which has no space in it.
pub fn slot(n: u32) -> String {
    format!("heap.slot.{n}")
}

mod msg {
    pub fn no_destructor_to_chain(name: &str) -> String {
        format!("the class {name} has no destructor to chain")
    }
}
"#,
    )]);
    assert!(findings(&t, Rule::DiagMessageInline).is_empty());
}

#[test]
fn test_debug_formatted_type_is_rejected() {
    let t = tree(&[(
        "check.rs",
        r#"
pub struct Slot {
    pub ty: u32,
}

pub fn mismatch(expected: &Slot, found: &Slot) -> String {
    format!("expected {:?}, found {:?}", expected.ty, found.ty)
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::DiagMessageInline).len(), 1);
}

/// CONV-026 forbids restating a *default*, not naming the field. A literal
/// that carries a real value — and `..Default::default()` beside it — is the
/// prescribed shape, and keying on the field name reports every one of them.
#[test]
fn test_handwritten_default_is_rejected_and_a_real_value_is_not() {
    let t = tree(&[(
        "build.rs",
        r#"
use axle_hir_core::verdict::FpMode;
use axle_hir_core::ty::HirType;
use axle_hir::program::HirFunction;

pub fn restates_a_default() -> HirFunction {
    HirFunction {
        uses_arena: false,
        effective_return_type: HirType::Unit,
        ..Default::default()
    }
}

pub fn states_real_facts(symbol: String, fp: FpMode) -> HirFunction {
    HirFunction {
        link_symbol: Some(symbol),
        fp_mode: fp,
        ..Default::default()
    }
}
"#,
    )]);
    let f = findings(&t, Rule::HandwrittenHirFunction);
    assert_eq!(f.len(), 2, "only the two restated defaults: {f:?}");
}

#[test]
fn test_emit_state_mirror_field_is_rejected() {
    let t = tree_at(&[(
        &cg("ctx/emit_state.rs"),
        r#"
use std::collections::HashSet;

pub struct EmitState {
    pub nonneg_locals: HashSet<u32>,
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::EmitStateMirror).len(), 1);
}

/// The name explaining why the mirror is forbidden is not the mirror. The text
/// gate grepped the whole file, so its own rationale failed it.
#[test]
fn test_a_mirror_named_in_prose_is_accepted() {
    let t = tree_at(&[(
        &cg("ctx/emit_state.rs"),
        r#"
/// Carries no `nonneg_locals` map: the fact is read off `HirLocal` through
/// `cg.current_local(id)`, because a codegen cache that re-stores HIR data
/// reopens the drift channel.
pub struct EmitState {
    pub block_depth: u32,
}
"#,
    )]);
    assert!(findings(&t, Rule::EmitStateMirror).is_empty());
}

/// A mirror under another name, on the other carrier: the field carries a fact
/// the node declares, on a struct other than `EmitState`.
#[test]
fn test_a_mirror_under_another_name_is_rejected() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/program/model/binding.rs",
            "pub struct HirLocal {\n    pub slot_class: i32,\n    pub load_nonnull: bool,\n}\n",
        ),
        (
            &cg("ctx/program_codegen.rs"),
            "use std::collections::HashMap;\n\npub struct ProgramCodegen {\n    pub slot_class: HashMap<u32, i32>,\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::EmitStateMirror);
    assert_eq!(f.len(), 1, "the field carries a HIR fact: {f:?}");
}

/// The reordered, qualified spelling — the words of a HIR field in another
/// order, neither an exact name nor one of the listed spellings. The mirror
/// carries every word of `slot_class` and one of its own, so only the derived
/// word-set answers yes: `local_slot_classes` is a listed spelling and this is
/// not, which is what puts the derivation rather than the list under test.
#[test]
fn test_a_reordered_mirror_is_rejected() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/program/model/binding.rs",
            "pub struct HirLocal {\n    pub slot_class: i32,\n}\n",
        ),
        (
            &cg("ctx/emit_state.rs"),
            "use std::collections::HashSet;\n\npub struct EmitState {\n    pub local_adding_slot_class: HashSet<u32>,\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::EmitStateMirror);
    assert_eq!(f.len(), 1, "the words of a HIR field, reordered: {f:?}");
}

/// A data record that merely shares a word with a HIR field is not a mirror of
/// it: only the two emission carriers are caches of the HIR.
#[test]
fn test_a_field_on_a_non_carrier_struct_is_accepted() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/program/model/binding.rs",
            "pub struct HirLocal {\n    pub slot_class: i32,\n}\n",
        ),
        (
            &cg("ctx/local_index.rs"),
            "pub struct LocalIndex {\n    pub slot_class: u32,\n}\n",
        ),
    ]);
    assert!(findings(&t, Rule::EmitStateMirror).is_empty());
}

/// Each listed mirror spelling is rejected on its own, so the derived half can
/// only add faults, never subtract one the listed spellings already catch.
#[test]
fn test_every_legacy_mirror_spelling_is_still_rejected() {
    for name in [
        "nonneg_locals",
        "heap_buf_sizes",
        "local_slot_classes",
        "owned_ffi_string_locals",
    ] {
        let body = format!("pub struct EmitState {{\n    pub {name}: u32,\n}}\n");
        let t = tree_at(&[(&cg("ctx/emit_state.rs"), body.as_str())]);
        assert_eq!(
            findings(&t, Rule::EmitStateMirror).len(),
            1,
            "`{name}` must stay rejected"
        );
    }
}

#[test]
fn test_panicking_downcast_is_rejected_and_the_door_is_not() {
    let bad = tree_at(&[(
        &cg("mem/index.rs"),
        r#"
pub fn width(v: Value) -> u32 {
    let _ = v.into_int_value();
    0
}

pub struct Value;

impl Value {
    fn into_int_value(&self) -> u32 {
        0
    }
}
"#,
    )]);
    assert_eq!(findings(&bad, Rule::PanickingDowncast).len(), 1);

    let door = tree_at(&[(
        &cg("ops/mod.rs"),
        r#"
pub fn width(v: Value) -> u32 {
    v.into_int_value()
}

pub struct Value;

impl Value {
    fn into_int_value(&self) -> u32 {
        0
    }
}
"#,
    )]);
    assert!(findings(&door, Rule::PanickingDowncast).is_empty());
}

#[test]
fn test_production_below_an_inline_test_module_is_rejected() {
    let t = tree(&[(
        "lower.rs",
        r#"
pub fn above() -> u32 {
    1
}

#[cfg(test)]
mod tests {
    #[test]
    fn t() {
        assert_eq!(super::above(), 1);
    }
}

pub fn below() -> u32 {
    2
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::TestModuleIsLast).len(), 1);
}

/// `#[cfg(any(test, feature = "…"))]` compiles into a real build whenever the
/// feature is on, so what it guards is production code and the code beneath it
/// is not "after the test module". Scanning the predicate for the word `test`
/// reported nineteen correctly-written files.
#[test]
fn test_a_feature_gated_mirror_module_is_not_the_test_module() {
    let t = tree(&[(
        "lower.rs",
        r#"
#[cfg(any(test, feature = "test-mirror"))]
mod last_raised {
    pub fn get() -> u32 {
        0
    }
}

pub fn below() -> u32 {
    2
}

#[cfg(test)]
mod tests {
    #[test]
    fn t() {
        assert_eq!(super::below(), 2);
    }
}
"#,
    )]);
    assert!(findings(&t, Rule::TestModuleIsLast).is_empty());
}

/// A hand-rolled two-way branch in a lowerer is rejected, and the finding
/// points at the `cond_br` rather than at the block it appended — that call is
/// what the regions own.
#[test]
fn test_a_hand_rolled_cond_br_in_a_lowerer_is_rejected() {
    let t = tree_at(&[(
        &cg("aggregates/array/fill.rs"),
        r#"
pub fn fill(cg: &mut Cg) -> Result<(), E> {
    let then_bb = cg.ir().append_in(f, "then");
    let else_bb = cg.ir().append_in(f, "else");
    cg.ir().cond_br(cond, then_bb, else_bb)?;
    Ok(())
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::RawCondBrOutsideRegion).len(), 1);
}

/// rustfmt splits a long receiver chain across lines, and the call is the same
/// call. This is the shape the raw-builder gate missed for months — a text gate
/// written against the one-line spelling of what it forbids.
#[test]
fn test_a_cond_br_split_across_lines_is_still_rejected() {
    let t = tree_at(&[(
        &cg("aggregates/array/fill.rs"),
        r#"
pub fn fill(cg: &mut Cg) -> Result<(), E> {
    cg.ir()
        .cond_br(
            cond,
            then_bb,
            else_bb,
        )?;
    Ok(())
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::RawCondBrOutsideRegion).len(), 1);
}

/// A lowerer that opens a region emits no branch of its own — the accepted
/// half, without which the rule could be looking for nothing.
#[test]
fn test_a_lowerer_that_opens_a_region_is_accepted() {
    let t = tree_at(&[(
        &cg("aggregates/array/fill.rs"),
        r#"
use axle_codegen_llvm_kernel::regions::{CondBranch, CondBranchLabels, SynthFn, SynthFnPlan};
use axle_codegen_llvm_kernel::ir::{LlvmTypeIdentity, SsaIdentity};
use axle_codegen_llvm_kernel::types;
use axle_codegen_llvm_kernel::widths::IntWrapFlags;

pub fn fill(cg: &mut Cg) -> Result<(), E> {
    let region = CondBranch::open(
        &cg.ir(),
        cond,
        CondBranchLabels {
            then: "then",
            els: "else",
            join: "join",
        },
    )?;
    region.otherwise(&cg.ir(), None)?.close(&cg.ir())?;
    Ok(())
}
"#,
    )]);
    assert!(findings(&t, Rule::RawCondBrOutsideRegion).is_empty());
}

/// The whitelisted sites keep their branch: each holds a shape no region
/// models, and the entry beside it in the pass says which.
#[test]
fn test_a_whitelisted_site_keeps_its_own_cond_br() {
    let t = tree_at(&[(
        &cg("exceptions/dispatch.rs"),
        r#"
pub fn chain(cg: &mut Cg) -> Result<(), E> {
    cg.ir().cond_br(cond, handler_bb, next_bb)?;
    Ok(())
}
"#,
    )]);
    assert!(findings(&t, Rule::RawCondBrOutsideRegion).is_empty());
}

/// The kernel is where the regions are written, and every one of them ends in
/// the branch this rule keeps out of their callers.
#[test]
fn test_the_kernel_may_emit_its_own_cond_br() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen_llvm_kernel/src/regions/cond_branch/two_way.rs",
        r#"
pub fn open(fb: &FnBuilder) -> Result<(), E> {
    fb.cond_br(cond, then_bb, els_bb)?;
    Ok(())
}
"#,
    )]);
    assert!(findings(&t, Rule::RawCondBrOutsideRegion).is_empty());
}

/// A test that builds a branch by hand is exercising the emitter, not
/// bypassing a region — the rule reads production code only.
#[test]
fn test_a_cond_br_inside_a_test_module_is_accepted() {
    let t = tree_at(&[(
        &cg("aggregates/array/fill.rs"),
        r#"
pub fn fill() -> u32 {
    1
}

#[cfg(test)]
mod tests {
    #[test]
    fn t() {
        let fb = fixture();
        fb.cond_br(cond, a, b).unwrap();
    }
}
"#,
    )]);
    assert!(findings(&t, Rule::RawCondBrOutsideRegion).is_empty());
}

/// Building the pointer type instead of asking for it is rejected, in the
/// import and in the qualified spelling that no import would have reported.
#[test]
fn test_an_address_space_named_in_codegen_is_rejected() {
    let t = tree_at(&[(
        &cg("builtins/hash.rs"),
        r#"
use inkwell::AddressSpace;

pub fn ptr(cg: &Cg) -> PointerType<'_> {
    cg.context.ptr_type(AddressSpace::default())
}

pub fn other(ctx: &Context) -> PointerType<'_> {
    ctx.ptr_type(inkwell::AddressSpace::default())
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::AddressSpaceOutsideKernel).len(), 3);
}

/// The door's two spellings, which is what a lowerer writes instead.
#[test]
fn test_asking_the_kernel_for_the_pointer_type_is_accepted() {
    let t = tree_at(&[(
        &cg("builtins/hash.rs"),
        r#"

pub fn from_carrier(cg: &Cg) -> PointerType<'_> {
    cg.opaque_ptr_type()
}

pub fn from_context(ctx: &Context) -> PointerType<'_> {
    types::opaque_ptr_type(ctx)
}
"#,
    )]);
    assert!(findings(&t, Rule::AddressSpaceOutsideKernel).is_empty());
}

/// A fixture that spells the address space itself and compares against what
/// production emits is a check on the door, not a copy of it — it is what goes
/// red if the door starts answering something else.
#[test]
fn test_an_address_space_inside_a_test_module_is_accepted() {
    let t = tree_at(&[(
        &cg("builtins/hash.rs"),
        r#"
pub fn ptr(cg: &Cg) -> PointerType<'_> {
    cg.opaque_ptr_type()
}

#[cfg(test)]
mod tests {
    use inkwell::AddressSpace;

    #[test]
    fn t() {
        let expected = ctx.ptr_type(AddressSpace::default());
        assert_eq!(super::ptr(&cg), expected);
    }
}
"#,
    )]);
    assert!(findings(&t, Rule::AddressSpaceOutsideKernel).is_empty());
}

/// The three spellings that actually occurred: a file-scope trait import, a
/// `use` inside a function body — which no item walk reaches — and a fully
/// qualified `llvm_sys` path that no import would have reported.
#[test]
fn test_a_raw_llvm_handle_in_codegen_is_rejected() {
    let t = tree_at(&[(
        &cg("loops/range/latch.rs"),
        r#"
use inkwell::types::AsTypeRef;

pub fn key(ty: BasicTypeEnum) -> u64 {
    ty.as_type_ref() as u64
}

pub fn patch(next: IntValue) {
    unsafe {
        use inkwell::values::AsValueRef;

        inkwell::llvm_sys::core::LLVMSetNUW(next.as_value_ref(), 1);
    }
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::RawLlvmHandleInCodegen).len(), 3);
}

/// The kernel doors that answer those three, which is what a lowerer writes.
#[test]
fn test_asking_the_kernel_for_an_identity_or_a_flag_is_accepted() {
    let t = tree_at(&[(
        &cg("loops/range/latch.rs"),
        r#"

pub fn key(ty: BasicTypeEnum) -> LlvmTypeId {
    ty.llvm_type_id()
}

pub fn inc(cg: &Cg, i: IntValue, one: IntValue) -> Result<IntValue, E> {
    Ok(cg.ir().int_arith_flags(FlaggedOp::Add, i, one, IntWrapFlags::NSW_NUW, "inc")?)
}

pub fn cache(p: PointerValue) -> SsaId {
    p.ssa_id()
}
"#,
    )]);
    assert!(findings(&t, Rule::RawLlvmHandleInCodegen).is_empty());
}

/// A helper declared by hand is rejected — the shape whose last step, putting
/// the caller's insertion point back, nothing reports the omission of.
#[test]
fn test_a_hand_declared_helper_function_is_rejected() {
    let t = tree_at(&[(
        &cg("concurrency/launch/thunk.rs"),
        r#"
use inkwell::module::Linkage;

pub fn build(cg: &mut Cg) -> Result<FunctionValue, E> {
    let thunk = cg
        .mcg
        .module
        .add_function(&name, thunk_ty, Some(Linkage::Internal));
    let entry = cg.ir().append_in(thunk, "entry");
    let saved = cg.ir().insert_block();
    cg.ir().position(entry);
    Ok(thunk)
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::SynthFnOutsideRegion).len(), 1);
}

/// The region, which is what a synthesis site writes instead.
#[test]
fn test_opening_a_synth_fn_is_accepted() {
    let t = tree_at(&[(
        &cg("concurrency/launch/thunk.rs"),
        r#"

pub fn build(cg: &mut Cg) -> Result<FunctionValue, E> {
    let synth = SynthFn::open(
        &cg.ir(),
        &cg.mcg.module,
        SynthFnPlan {
            name: &name,
            signature: thunk_ty,
            entry: "entry",
        },
    )?;
    cg.ir().ret(None)?;
    Ok(synth.close(&cg.ir()))
}
"#,
    )]);
    assert!(findings(&t, Rule::SynthFnOutsideRegion).is_empty());
}

/// The user-function door declares what the HIR holds and picks its linkage
/// from whether the function is exported — a decision the region does not
/// offer, which is why it is whitelisted rather than converted.
#[test]
fn test_the_user_function_door_keeps_its_own_declaration() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen_lowering/src/functions/declare.rs",
        r#"
pub fn declare(cg: &mut Cg) -> FunctionValue {
    cg.mcg.module.add_function(llvm_name, fn_ty, linkage)
}
"#,
    )]);
    assert!(findings(&t, Rule::SynthFnOutsideRegion).is_empty());
}

/// A codegen file naming inkwell is reported, with the count, so the reader
/// sees whether it is one import or a drift.
#[test]
fn test_a_codegen_folder_naming_inkwell_is_rejected() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen_lowering/src/closures/adapter.rs",
        r#"
use inkwell::values::{IntValue, PointerValue};

pub fn f(v: inkwell::values::BasicValueEnum) -> IntValue {
    let _ = PointerValue::get_type;
    todo!()
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::InkwellDoesNotGrow).len(), 1);
}

/// Prose naming inkwell is not counted. Explaining why a wrapper exists costs
/// nothing, and taxing the explanation would buy fewer of them.
#[test]
fn test_a_comment_naming_inkwell_is_not_counted() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen_lowering/src/closures/adapter.rs",
        r#"
//! inkwell inkwell inkwell — prose about inkwell, and more inkwell.

/// inkwell inkwell inkwell inkwell inkwell.
pub fn f() -> u32 {
    // inkwell inkwell inkwell inkwell.
    0
}
"#,
    )]);
    assert!(findings(&t, Rule::InkwellDoesNotGrow).is_empty());
}

/// Every folder holds none, a new one included — there is no row to inherit.
#[test]
fn test_a_new_codegen_folder_may_not_name_inkwell_either() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen_lowering/src/brand_new/thing.rs",
        r#"
use inkwell::values::IntValue;

pub fn f() -> IntValue {
    todo!()
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::InkwellDoesNotGrow).len(), 1);
}

// ── raw-builder-in-codegen ───────────────────────────────────────────

const CODEGEN_SRC: &str = "crates/3-codegen/axle_codegen_lowering/src/emit.rs";

#[test]
fn test_an_inline_builder_call_is_a_finding() {
    let t = tree_at(&[(
        CODEGEN_SRC,
        r#"
pub fn f(cg: &mut Cg) {
    cg.mcg.builder.build_int_add(a, b, "sum");
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::RawBuilderInCodegen).len(), 1);
}

/// The shape a grep written against the one-line form cannot see: rustfmt
/// splits a long chain across three lines and none of them holds the dotted
/// path.
#[test]
fn test_a_chain_split_across_lines_is_the_same_finding() {
    let t = tree_at(&[(
        CODEGEN_SRC,
        r#"
pub fn f(cg: &mut Cg) {
    cg.mcg
        .builder
        .build_extract_value(aggregate, index, "field")
        .ok();
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::RawBuilderInCodegen).len(), 1);
}

/// inkwell marks the general-pointer GEP `unsafe` and the kernel forbids
/// `unsafe`, so this one op has nowhere else to live.
#[test]
fn test_the_unsafe_gep_is_the_one_op_left_at_the_site() {
    let t = tree_at(&[(
        CODEGEN_SRC,
        r#"
pub fn f(cg: &mut Cg) {
    // SAFETY: the index is in bounds by the layout above.
    unsafe { cg.mcg.builder.build_in_bounds_gep(ty, ptr, &[i], "elem") };
}
"#,
    )]);
    assert!(findings(&t, Rule::RawBuilderInCodegen).is_empty());
}

/// Handing the builder to a helper moves the unguarded op rather than removing
/// it, so the binding is the finding.
#[test]
fn test_the_builder_handed_to_a_helper_is_a_finding() {
    let t = tree_at(&[(
        CODEGEN_SRC,
        r#"
pub fn f(cg: &mut Cg) {
    emit_with(&cg.mcg.builder, value);
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::RawBuilderInCodegen).len(), 1);
}

#[test]
fn test_a_kernel_builder_call_is_not_a_finding() {
    let t = tree_at(&[(
        CODEGEN_SRC,
        r#"
pub fn f(cg: &mut Cg) {
    cg.ir().int_add(a, b, "sum").ok();
}
"#,
    )]);
    assert!(findings(&t, Rule::RawBuilderInCodegen).is_empty());
}

#[test]
fn test_a_builder_call_under_cfg_test_is_not_a_finding() {
    let t = tree_at(&[(
        CODEGEN_SRC,
        r#"
#[cfg(test)]
mod tests {
    #[test]
    fn t() {
        cg.mcg.builder.build_int_add(a, b, "sum");
    }
}
"#,
    )]);
    assert!(findings(&t, Rule::RawBuilderInCodegen).is_empty());
}

// ── the repository itself ────────────────────────────────────────────────

/// Every rule above is asked of a fixture, which proves the rule works; this
/// asks them of the tree they are for, so the hard `CONV-XXX` are met on a
/// `cargo test --workspace` and not only after a push.
///
/// The file count is asserted for the reason the binary refuses an empty
/// corpus: a clean report over nothing read is not a clean repository.
#[test]
fn test_the_repository_itself_honours_every_rule() {
    let Some(repo) = repo_root() else {
        panic!("the crate must sit inside the repository it checks");
    };
    let outcome = run(&Config::new(repo));
    assert!(
        outcome.files > 1000,
        "only {} files were read — the assertion below would pass by checking almost nothing",
        outcome.files
    );
    assert!(
        outcome.unparsed.is_empty(),
        "a source the parser refuses is a source no rule was asked of:\n{:?}",
        outcome.unparsed
    );
    assert!(
        outcome.report.is_empty(),
        "the repository breaks a CONVENTIONS invariant (reproduce with \
         `cargo run -p axle_internal_lint`):\n{}",
        outcome.report.render()
    );
}

/// The two markers `axle_doccheck` uses, so the tools cannot disagree about
/// where the repository starts.
fn repo_root() -> Option<PathBuf> {
    let mut here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    loop {
        if here.join("Cargo.toml").is_file() && here.join(".claude").is_dir() {
            return Some(here);
        }
        if !here.pop() {
            return None;
        }
    }
}

// ── entry-block allocas ────────────────────────────────────────────────────

/// An `alloca` anywhere in codegen but the door that places it in the entry
/// block. The failure it prevents has no compile-time symptom: the IR verifies,
/// and the generated program overflows its stack after enough iterations.
#[test]
fn test_alloca_outside_entry_body_positioned_call_is_rejected() {
    let t = tree_at(&[(
        &cg("loops/range/body.rs"),
        r#"
pub fn emit(cg: &mut Cg, ty: Ty) -> Slot {
    cg.ir().alloca(ty, "per.iteration")
}
"#,
    )]);
    let f = findings(&t, Rule::AllocaOutsideEntry);
    assert_eq!(
        f.len(),
        1,
        "a body-positioned alloca must be reported: {f:?}"
    );
}

/// The door itself. A rule that reported here would be a rule the one correct
/// site has to be exempted from by name at every call, which is how an
/// allowlist grows into the thing it was guarding.
#[test]
fn test_alloca_outside_entry_the_door_is_accepted() {
    let t = tree_at(&[(
        &cg("alloc/stack.rs"),
        r#"
pub fn entry_slot(cg: &mut Cg, ty: Ty) -> Slot {
    cg.ir().alloca(ty, "entry")
}
"#,
    )]);
    assert!(findings(&t, Rule::AllocaOutsideEntry).is_empty());
}

/// `alloca_in_entry` and `slot_in_entry` are the helpers, and they are
/// different method names rather than the forbidden one with a suffix. A text
/// scanner has to exclude them; asking the syntax tree does not.
#[test]
fn test_alloca_outside_entry_the_entry_helpers_are_accepted() {
    let t = tree_at(&[(
        &cg("mem/index/gep.rs"),
        r#"
pub fn emit(cg: &mut Cg, ty: Ty) -> Slot {
    let a = cg.ir().alloca_in_entry(ty, "a");
    let b = cg.ir().slot_in_entry(ty, "b");
    join(a, b)
}
"#,
    )]);
    assert!(findings(&t, Rule::AllocaOutsideEntry).is_empty());
}

/// The rule's own prose, and the advice it prints, both spell `.alloca(`. A
/// scanner keyed on the characters reports the explanation of the rule.
#[test]
fn test_alloca_outside_entry_a_comment_and_a_literal_are_not_calls() {
    let t = tree_at(&[(
        &cg("loops/range/lower.rs"),
        r#"
/// Never emit `.alloca(` here — see `alloc/stack.rs`.
pub fn advice() -> &'static str {
    // A body-positioned .alloca( is the hazard.
    "use entry_slot instead of .alloca("
}
"#,
    )]);
    assert!(findings(&t, Rule::AllocaOutsideEntry).is_empty());
}

/// Sema allocates nothing through the IR builder, so the rule is codegen's.
#[test]
fn test_alloca_outside_entry_is_not_asked_of_sema() {
    let t = tree(&[(
        "lib.rs",
        r#"
pub fn scratch(v: &mut Vm) -> Slot {
    v.alloca(8)
}
"#,
    )]);
    assert!(findings(&t, Rule::AllocaOutsideEntry).is_empty());
}

// ── CONV-007 — a shared threshold is declared once ─────────────────────────

/// A second literal for a constant `limits.rs` already declares. Sema routes an
/// allocation by one and codegen emits its free by the other, so the two halves
/// of one decision are taken against two numbers.
#[test]
fn test_inline_threshold_a_second_literal_is_rejected() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_common/src/limits.rs",
            "pub const STACK_ALLOC_BYTES_MAX: u64 = 32_768;\n",
        ),
        (
            "crates/2-sema/axle_sema/src/alloc_routing.rs",
            "const STACK_ALLOC_BYTES_MAX: u64 = 32_768;\n",
        ),
    ]);
    let f = findings(&t, Rule::InlineThreshold);
    assert_eq!(f.len(), 1, "the second literal must be reported: {f:?}");
}

/// The same name, initialised *from* the canonical one. It is that constant
/// widened at the site that needs the other type, and it cannot drift — the
/// distinction a name-only comparison cannot draw, and the one that decides
/// whether the rule reports a fix.
#[test]
fn test_inline_threshold_an_alias_of_the_canonical_constant_is_accepted() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_common/src/limits.rs",
            "pub const REFCOUNT_LAST_DROP: u32 = 1;\n",
        ),
        (
            "crates/3-codegen/axle_codegen/src/refcount.rs",
            "use axle_common::limits;\nconst REFCOUNT_LAST_DROP: u64 = limits::REFCOUNT_LAST_DROP as u64;\n",
        ),
    ]);
    assert!(findings(&t, Rule::InlineThreshold).is_empty());
}

/// The canonical home itself. A rule that reported here would report the fix.
#[test]
fn test_inline_threshold_the_canonical_home_is_accepted() {
    let t = tree_at(&[(
        "crates/0-base/axle_common/src/limits.rs",
        "pub const STACK_ALLOC_BYTES_MAX: u64 = 32_768;\n",
    )]);
    assert!(findings(&t, Rule::InlineThreshold).is_empty());
}

/// A crate-local cap nothing else shares is not this rule's subject, whatever
/// its name looks like. Reporting it is how a rule earns a silencer: the lexer's
/// longest literal and a layout pass's recursion bound are correct code.
#[test]
fn test_inline_threshold_a_crate_local_cap_is_accepted() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_common/src/limits.rs",
            "pub const STACK_ALLOC_BYTES_MAX: u64 = 32_768;\n",
        ),
        (
            "crates/1-frontend/axle_lexer/src/literals.rs",
            "const LITERAL_MAX: usize = 4096;\nconst MAX_PARSE_ROUNDS: u32 = 8;\n",
        ),
    ]);
    assert!(findings(&t, Rule::InlineThreshold).is_empty());
}

/// A scratch bound inside a test module is the point of a scratch bound. The
/// exclusion is structural — `#[cfg(test)]` guards an item — so a production
/// `const` written below such a module is still read.
#[test]
fn test_inline_threshold_a_test_scratch_bound_is_accepted() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_common/src/limits.rs",
            "pub const STACK_ALLOC_BYTES_MAX: u64 = 32_768;\n",
        ),
        (
            "crates/2-sema/axle_sema/src/probe.rs",
            r#"
#[cfg(test)]
mod tests {
    const STACK_ALLOC_BYTES_MAX: u64 = 8;

    #[test]
    fn t() {
        assert_eq!(STACK_ALLOC_BYTES_MAX, 8);
    }
}
"#,
        ),
    ]);
    assert!(findings(&t, Rule::InlineThreshold).is_empty());
}

/// A mention is not a declaration: the rule is asked of a `const` item's
/// identifier, not of a line holding the characters.
#[test]
fn test_inline_threshold_a_mention_is_not_a_declaration() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_common/src/limits.rs",
            "pub const STACK_ALLOC_BYTES_MAX: u64 = 32_768;\n",
        ),
        (
            "crates/2-sema/axle_sema/src/route.rs",
            r#"
/// Compared against `STACK_ALLOC_BYTES_MAX` from `axle_common::limits`.
pub fn fits(n: u64) -> bool {
    let stack_alloc_bytes_max = axle_common::limits::STACK_ALLOC_BYTES_MAX;
    n <= stack_alloc_bytes_max
}
"#,
        ),
    ]);
    assert!(findings(&t, Rule::InlineThreshold).is_empty());
}

/// The subject list is read from the canonical file, so a tree without one
/// leaves the rule nothing to look for. It says so rather than answering OK —
/// the failure mode this whole migration is about.
#[test]
fn test_inline_threshold_reports_a_missing_subject_list() {
    let t = tree_at(&[(
        "crates/2-sema/axle_sema/src/route.rs",
        "const STACK_ALLOC_BYTES_MAX: u64 = 32_768;\n",
    )]);
    let f = findings(&t, Rule::InlineThreshold);
    assert_eq!(f.len(), 1, "an empty subject list must be reported: {f:?}");
}

// ── the `.axle` corpus — a handle class with nothing that uses it ──────────

/// A one-crate repository holding `sources` as `.axle` files under the
/// runtime's Axle surface, which is one of the two trees the `.axle` corpus
/// reads.
fn axle_tree(sources: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().expect("a temporary directory is available");
    for (name, body) in sources {
        let path = dir
            .path()
            .join("crates/4-runtime/axle_runtime/axle")
            .join(name);
        fs::create_dir_all(path.parent().expect("the file has a parent"))
            .expect("the fixture tree is writable");
        fs::write(&path, body).expect("the fixture file is writable");
    }
    // The Rust corpus must not be empty either: `run` refuses a tree with no
    // Rust source, and a fixture that tripped that would report the tripwire
    // rather than the rule.
    let rs = dir.path().join("crates/0-base/axle_common/src/lib.rs");
    fs::create_dir_all(rs.parent().expect("the file has a parent")).expect("writable");
    fs::write(&rs, "pub fn anchor() {}\n").expect("writable");
    fs::write(
        dir.path().join("crates/0-base/axle_common/Cargo.toml"),
        "[package]\nname = \"axle_common\"\n",
    )
    .expect("writable");
    dir
}

/// The findings of one `.axle` rule, with the non-vacuity reading its corpus
/// answers for. `findings` asserts the Rust corpus was read; an `.axle` rule
/// over zero `.axle` files is the same failure on the other half.
fn axle_findings(dir: &TempDir, rule: Rule) -> Vec<(String, usize)> {
    let mut cfg = Config::new(dir.path());
    cfg.only = vec![rule];
    let out = run(&cfg);
    assert!(
        out.unparsed.is_empty(),
        "the fixture must parse, or the pass is being asked nothing: {:?}",
        out.unparsed
    );
    assert!(out.axle_files > 0, "no `.axle` source was read at all");
    out.report
        .of(rule)
        .into_iter()
        .map(|f| (f.file.to_string_lossy().replace('\\', "/"), f.line))
        .collect()
}

/// The residue: the field, and no way to open or release what it holds.
#[test]
fn test_vestigial_handle_a_class_with_no_operation_is_rejected() {
    let t = axle_tree(&[("io.axle", "class Socket {\n    handle : i64;\n}\n")]);
    let f = axle_findings(&t, Rule::VestigialHandle);
    assert_eq!(f.len(), 1, "the vestigial class must be reported: {f:?}");
}

/// A handle class with the operations on it — a constructor, a method, a
/// destructor. Any one of them is enough; the rule is about a class with none.
#[test]
fn test_vestigial_handle_a_class_with_an_operation_is_accepted() {
    let t = axle_tree(&[(
        "io.axle",
        "class Socket {\n    handle : i64;\n\n    Socket(fd : i64) {\n        self.handle = fd;\n    }\n}\n\n\
         class Timer {\n    handle : i64;\n\n    pub fn close(self) : void {\n    }\n}\n",
    )]);
    assert!(axle_findings(&t, Rule::VestigialHandle).is_empty());
}

/// `handle : i32` is a layout slot, not an FFI handle: the runtime hands back
/// an `i64`. `axle_runtime`'s `Object` is exactly this — a marker root that
/// deliberately declares no member — and keying on the name alone reports it.
#[test]
fn test_vestigial_handle_an_i32_slot_is_not_a_handle() {
    let t = axle_tree(&[("lang.axle", "class Object {\n    handle : i32;\n}\n")]);
    assert!(axle_findings(&t, Rule::VestigialHandle).is_empty());
}

/// A class carrying no handle at all is not this rule's subject, however few
/// members it has.
#[test]
fn test_vestigial_handle_a_class_without_a_handle_is_accepted() {
    let t = axle_tree(&[(
        "data.axle",
        "class Point {\n    x : i64;\n    y : i64;\n}\n",
    )]);
    assert!(axle_findings(&t, Rule::VestigialHandle).is_empty());
}

/// A brace inside a string literal is where a brace count ends the class
/// early, taking the members with it. The parser has no such reading.
#[test]
fn test_vestigial_handle_a_brace_in_a_literal_does_not_end_the_class() {
    let t = axle_tree(&[(
        "io.axle",
        "class Socket {\n    handle : i64;\n\n    pub fn describe(self) : string {\n        return \"{ closed }\";\n    }\n}\n",
    )]);
    assert!(axle_findings(&t, Rule::VestigialHandle).is_empty());
}

// ── one Axle-side binding per foreign symbol ───────────────────────────────

/// The same, with each `.axle` source at an explicit path under the stdlib.
fn axle_tree_at(sources: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().expect("a temporary directory is available");
    for (rel, body) in sources {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().expect("the file has a parent"))
            .expect("the fixture tree is writable");
        fs::write(&path, body).expect("the fixture file is writable");
    }
    let rs = dir.path().join("crates/0-base/axle_common/src/lib.rs");
    fs::create_dir_all(rs.parent().expect("the file has a parent")).expect("writable");
    fs::write(&rs, "pub fn anchor() {}\n").expect("writable");
    fs::write(
        dir.path().join("crates/0-base/axle_common/Cargo.toml"),
        "[package]\nname = \"axle_common\"\n",
    )
    .expect("writable");
    dir
}

const FFI: &str = "crates/5-stdlib/axle_stdlib/axle/ffi/libc/io.axle";
const OUTSIDE: &str = "crates/5-stdlib/axle_stdlib/axle/io/file.axle";

/// A module outside `std/ffi` re-binding a symbol `std/ffi` owns. The two
/// declarations are two signatures the linker resolves to one body.
#[test]
fn test_single_libc_binding_a_rebinding_outside_ffi_is_rejected() {
    let t = axle_tree_at(&[
        (FFI, "@link(symbol = \"read\")\nextern \"C\" fn libc_read(fd : i32, buf : ptr, n : i64) : i64;\n"),
        (OUTSIDE, "@link(symbol = \"read\")\nextern \"C\" fn read(fd : i32, buf : ptr, n : i64) : i64;\n"),
    ]);
    let f = axle_findings(&t, Rule::SingleLibcBinding);
    assert_eq!(f.len(), 1, "the second binding must be reported: {f:?}");
    assert!(
        f[0].0.contains("io/file.axle"),
        "the report names the copy, not the owner: {f:?}"
    );
}

/// The canonical binding itself, alone in `std/ffi`. A rule that reported here
/// would report the one declaration the convention asks for.
#[test]
fn test_single_libc_binding_the_canonical_binding_is_accepted() {
    let t = axle_tree_at(&[(
        FFI,
        "@link(symbol = \"read\")\nextern \"C\" fn libc_read(fd : i32, buf : ptr, n : i64) : i64;\n",
    )]);
    assert!(axle_findings(&t, Rule::SingleLibcBinding).is_empty());
}

/// A symbol `std/ffi` does not bind is not this rule's subject: the convention
/// is about reaching the canonical surface, not about forbidding a module its
/// own foreign declaration.
#[test]
fn test_single_libc_binding_an_unowned_symbol_is_accepted() {
    let t = axle_tree_at(&[
        (
            FFI,
            "@link(symbol = \"read\")\nextern \"C\" fn libc_read(fd : i32) : i64;\n",
        ),
        (
            OUTSIDE,
            "@link(symbol = \"ioctl\")\nextern \"C\" fn ioctl(fd : i32) : i64;\n",
        ),
    ]);
    assert!(axle_findings(&t, Rule::SingleLibcBinding).is_empty());
}

/// `axle_*` and `__axle_*` are the compiler's own symbols, not foreign ones.
/// Their single authority is `axle_common::abi` and CONV-005 is their rule, so
/// a second Axle-side declaration of one is a different question.
#[test]
fn test_single_libc_binding_the_compiler_s_own_symbols_are_not_foreign() {
    let t = axle_tree_at(&[
        (
            FFI,
            "@link(symbol = \"__axle_alloc\")\nextern \"C\" fn alloc(n : i64) : ptr;\n",
        ),
        (
            OUTSIDE,
            "@link(symbol = \"__axle_alloc\")\nextern \"C\" fn alloc2(n : i64) : ptr;\n",
        ),
    ]);
    assert!(axle_findings(&t, Rule::SingleLibcBinding).is_empty());
}

/// The annotation in a doc comment is prose about the convention, which a text
/// match reads as a binding.
#[test]
fn test_single_libc_binding_a_mention_in_a_comment_is_not_a_binding() {
    let t = axle_tree_at(&[
        (FFI, "@link(symbol = \"read\")\nextern \"C\" fn libc_read(fd : i32) : i64;\n"),
        (
            OUTSIDE,
            "/**\n * Reached through `std::ffi`, which carries the @link(symbol = \"read\") binding.\n */\npub fn readAll(fd : i32) : i64 {\n    return 0;\n}\n",
        ),
    ]);
    assert!(axle_findings(&t, Rule::SingleLibcBinding).is_empty());
}

// ── the codegen `Unsupported` ratchet ──────────────────────────────────────

/// The baseline the pass holds the count to, read off the pass so a fixture
/// states the same number the rule does rather than a copy of it.
const UNSUPPORTED_BASELINE: usize = axle_internal_lint::passes::unsupported_ratchet::BASELINE;

/// A codegen source with `n` `Unsupported` sites, spelled both ways the rule
/// recognises.
fn codegen_with_unsupported(n: usize) -> String {
    let mut body = String::from("use crate::error::{unsupported, msg, CodegenError};\n");
    for i in 0..n {
        if i % 2 == 0 {
            body.push_str(&format!(
                "pub fn refuse_{i}() -> Result<(), CodegenError> {{\n    Err(unsupported(msg::WHATEVER))\n}}\n"
            ));
        } else {
            body.push_str(&format!(
                "pub fn refuse_{i}() -> Result<(), CodegenError> {{\n    Err(CodegenError::Unsupported {{ message: String::new() }})\n}}\n"
            ));
        }
    }
    body
}

/// Exactly the baseline: the debt is what it was declared to be.
#[test]
fn test_unsupported_ratchet_the_baseline_is_accepted() {
    let t = tree_at(&[(
        &cg("refusals.rs"),
        &codegen_with_unsupported(UNSUPPORTED_BASELINE),
    )]);
    assert!(findings(&t, Rule::UnsupportedRatchet).is_empty());
}

/// One more than the baseline: a construct reached the back end that sema
/// should have refused with a span.
#[test]
fn test_unsupported_ratchet_a_new_site_is_rejected() {
    let t = tree_at(&[(
        &cg("refusals.rs"),
        &codegen_with_unsupported(UNSUPPORTED_BASELINE + 1),
    )]);
    let f = findings(&t, Rule::UnsupportedRatchet);
    assert_eq!(f.len(), 1, "the new site must be reported: {f:?}");
}

/// One fewer: the debt shrank and the ratchet did not follow. Reported as
/// loudly as a new site, because a baseline above the real count is room for a
/// removed site to come back with nothing going red.
#[test]
fn test_unsupported_ratchet_a_stale_baseline_is_rejected() {
    let t = tree_at(&[(
        &cg("refusals.rs"),
        &codegen_with_unsupported(UNSUPPORTED_BASELINE - 1),
    )]);
    let f = findings(&t, Rule::UnsupportedRatchet);
    assert_eq!(f.len(), 1, "the stale baseline must be reported: {f:?}");
}

/// `error/` defines the variant and its factory. A definition is not a site,
/// and counting it would make the baseline a number about this rule's own
/// plumbing.
#[test]
fn test_unsupported_ratchet_does_not_count_the_definition() {
    let mut sources = vec![(
        cg("refusals.rs"),
        codegen_with_unsupported(UNSUPPORTED_BASELINE),
    )];
    sources.push((
        "crates/3-codegen/axle_codegen_lowering/src/error/mod.rs".to_string(),
        "pub fn unsupported(m: &str) -> CodegenError {\n    CodegenError::Unsupported { message: m.to_string() }\n}\npub enum CodegenError { Unsupported { message: String } }\n".to_string(),
    ));
    let refs: Vec<(&str, &str)> = sources
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let t = tree_at(&refs);
    assert!(findings(&t, Rule::UnsupportedRatchet).is_empty());
}

/// The word in a comment and in a string is not a call — including the rule's
/// own remedy text.
#[test]
fn test_unsupported_ratchet_a_mention_is_not_a_site() {
    let mut body = codegen_with_unsupported(UNSUPPORTED_BASELINE);
    body.push_str(
        "/// Prefer a spanned E0xxx to an unsupported( … ) here.\npub fn advice() -> &'static str {\n    // never reach for unsupported(\n    \"use unsupported(msg::X) only transitionally\"\n}\n",
    );
    let t = tree_at(&[(&cg("refusals.rs"), &body)]);
    assert!(findings(&t, Rule::UnsupportedRatchet).is_empty());
}

// ── the confinement table ──────────────────────────────────────────────────

/// The object write reached outside the kernel's verifying door. The module it
/// writes was verified by nobody, so the linker accepts an object the produced
/// program does not survive.
#[test]
fn test_object_emit_outside_the_door_is_rejected() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen/src/binary/split.rs",
        "pub fn emit(machine: &Machine, module: &Module, path: &Path) {\n    let _ = machine.write_to_file(module, FileType::Object, path);\n}\n",
    )]);
    let f = findings(&t, Rule::ObjectEmitOutsideDoor);
    assert_eq!(f.len(), 1, "the raw write must be reported: {f:?}");
}

/// The door itself. A rule reporting here would report the one place the write
/// belongs.
#[test]
fn test_object_emit_at_the_door_is_accepted() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen_llvm_kernel/src/machine/emit.rs",
        "pub fn verify_and_write(machine: &Machine, module: &Module, path: &Path) {\n    module.verify().unwrap();\n    let _ = machine.write_to_file(module, FileType::Object, path);\n}\n",
    )]);
    assert!(findings(&t, Rule::ObjectEmitOutsideDoor).is_empty());
}

/// The rule's own prose names the call, and a comment or a string that spells
/// it is not one.
#[test]
fn test_object_emit_in_a_comment_is_not_a_call() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen/src/binary/doc.rs",
        "/// Never call `write_to_file` here — go through `binary::write_module`.\npub fn advice() -> &'static str {\n    \"machine.write_to_file is the kernel's\"\n}\n",
    )]);
    assert!(findings(&t, Rule::ObjectEmitOutsideDoor).is_empty());
}

/// The ladder resolved in full, outside its resolver: one arm per rung, each
/// reaching its own verdict.
#[test]
fn test_visibility_resolved_outside_the_resolver_is_rejected() {
    let t = tree_at(&[(
        "crates/2-sema/axle_sema_passes/src/hir_checks/member_access.rs",
        r#"
pub fn reachable(v: Visibility) -> bool {
    match v {
        Visibility::Derived => true,
        Visibility::File => false,
        Visibility::Crate => true,
        Visibility::Private => false,
    }
}
"#,
    )]);
    let f = findings(&t, Rule::VisibilityResolvedTwice);
    assert_eq!(f.len(), 1, "the second resolution must be reported: {f:?}");
}

/// A **projection** onto a coarser ladder collapses rungs into one arm and
/// decides nothing new. This is the carve-out the rule has always had, and the
/// shape a line scanner reads as a violation whenever the rungs happen to be
/// spelled on separate lines.
#[test]
fn test_visibility_projection_onto_a_coarser_ladder_is_accepted() {
    let t = tree_at(&[(
        "crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/mod.rs",
        r#"
pub fn to_hir(v: Visibility) -> HirVisibility {
    match v {
        Visibility::Public | Visibility::File | Visibility::Crate => HirVisibility::Public,
        Visibility::Derived => HirVisibility::Derived,
        Visibility::Private => HirVisibility::Private,
    }
}
"#,
    )]);
    assert!(findings(&t, Rule::VisibilityResolvedTwice).is_empty());
}

/// A partial reading — two rungs, not three — is not a resolution.
#[test]
fn test_visibility_a_partial_reading_is_accepted() {
    let t = tree_at(&[(
        "crates/2-sema/axle_sema_passes/src/hir_checks/partial.rs",
        r#"
pub fn is_file_scoped(v: Visibility) -> bool {
    match v {
        Visibility::File => true,
        Visibility::Crate => false,
        _ => false,
    }
}
"#,
    )]);
    assert!(findings(&t, Rule::VisibilityResolvedTwice).is_empty());
}

/// The resolver itself.
#[test]
fn test_visibility_the_resolver_is_accepted() {
    let t = tree_at(&[(
        "crates/2-sema/axle_sema_lowering/src/hir_builder/visibility/mod.rs",
        r#"
pub fn is_visible_here(v: Visibility) -> bool {
    match v {
        Visibility::Derived => true,
        Visibility::File => false,
        Visibility::Crate => true,
        Visibility::Private => false,
    }
}
"#,
    )]);
    assert!(findings(&t, Rule::VisibilityResolvedTwice).is_empty());
}

/// The shim's symbol reached outside the kernel's linking door — the call that
/// skips the poison flag stopping a second link on spent state.
#[test]
fn test_lld_reached_outside_the_door_is_rejected() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_link/src/linker.rs",
        "extern \"C\" {\n    fn axle_lld_link_elf(argc: i32) -> i32;\n}\npub fn link() -> i32 {\n    unsafe { axle_lld_link_elf(0) }\n}\n",
    )]);
    let f = findings(&t, Rule::LldReachedOutsideDoor);
    assert!(!f.is_empty(), "the direct reach must be reported: {f:?}");
}

/// The door. A prefix rather than a list of symbol names, so a shim that grows
/// a `_coff` sibling is covered without anything being kept in step.
#[test]
fn test_lld_at_the_door_is_accepted() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen_llvm_kernel/src/machine/lld.rs",
        "extern \"C\" {\n    fn axle_lld_link_elf(argc: i32) -> i32;\n    fn axle_lld_link_coff(argc: i32) -> i32;\n}\n",
    )]);
    assert!(findings(&t, Rule::LldReachedOutsideDoor).is_empty());
}

/// A linker binary handed to `Command::new` — the shape that puts `lld-link`
/// back on the user's PATH as a requirement.
#[test]
fn test_spawning_a_linker_binary_is_rejected() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen/src/binary/windows.rs",
        "pub fn link(args: &[String]) {\n    let _ = Command::new(\"lld-link\").args(args).status();\n}\n",
    )]);
    let f = findings(&t, Rule::LinkerSpawnedAsSubprocess);
    assert_eq!(f.len(), 1, "the spawn must be reported: {f:?}");
}

/// `cc` is not a linker: it is what supplies `crt1.o`, the dynamic loader and
/// the sysroot search paths, none of which this compiler synthesises. Spawning
/// it is the Unix path working as designed.
#[test]
fn test_spawning_the_c_driver_is_accepted() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen/src/binary/unix.rs",
        "pub fn link(args: &[String]) {\n    let _ = Command::new(\"cc\").args(args).status();\n}\n",
    )]);
    assert!(findings(&t, Rule::LinkerSpawnedAsSubprocess).is_empty());
}

/// The linker's name in prose is not a spawn — the shape every one of these
/// scripts needed a comment filter for, each filtering a different set.
#[test]
fn test_a_linker_name_in_a_comment_is_not_a_spawn() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen/src/binary/doc.rs",
        "/// Never `Command::new(\"lld-link\")` — LLD is linked in.\npub fn advice() -> &'static str {\n    \"lld-link is not on the PATH\"\n}\n",
    )]);
    assert!(findings(&t, Rule::LinkerSpawnedAsSubprocess).is_empty());
}

/// A raw bulk write: the caches of every load taken through that buffer stay
/// in flight over memory the write has already moved.
#[test]
fn test_bulk_write_outside_the_facade_is_rejected() {
    let t = tree_at(&[(
        &cg("aggregates/array/fill.rs"),
        "pub fn fill(cg: &mut Cg, dst: Ptr, n: Int) {\n    let _ = cg.ir().memset(dst, 8, zero(), n);\n}\n",
    )]);
    let f = findings(&t, Rule::BulkWriteOutsideFacade);
    assert_eq!(f.len(), 1, "the raw write must be reported: {f:?}");
}

/// The facades are different method names, not the forbidden ones with a
/// suffix, so nothing has to be excluded — the same property that makes
/// `alloca_in_entry` free beside `alloca`.
#[test]
fn test_bulk_write_through_the_facade_is_accepted() {
    let t = tree_at(&[(
        &cg("aggregates/array/fill.rs"),
        "pub fn fill(cg: &mut Cg, dst: Ptr, n: Int) {\n    cg.memset_buffer(dst, n);\n    cg.memcpy_buffer(dst, dst, n);\n    cg.memmove_buffer(dst, dst, n);\n}\n",
    )]);
    assert!(findings(&t, Rule::BulkWriteOutsideFacade).is_empty());
}

/// The file where the three facades call the kernel — the point of that file,
/// not a hole in the rule.
#[test]
fn test_bulk_write_at_the_facade_s_own_door_is_accepted() {
    let t = tree_at(&[(
        &cg("ctx/llvm_helpers.rs"),
        "pub fn memset_buffer(cg: &mut Cg, dst: Ptr, n: Int) {\n    let _ = cg.ir().memset(dst, 8, zero(), n);\n    cg.drop_value_caches();\n}\n",
    )]);
    assert!(findings(&t, Rule::BulkWriteOutsideFacade).is_empty());
}

/// The HIR read outside the reading surface — including through a chain
/// rustfmt broke, which is where a line scanner saw four of fourteen accesses.
#[test]
fn test_hir_read_outside_the_reading_surface_is_rejected() {
    let t = tree_at(&[(
        &cg("expr/leaves/global.rs"),
        "pub fn lower(cg: &Cg, id: GlobalId) -> Value {\n    let g = cg\n        .hir\n        .globals\n        .get(&id);\n    let d = cg.indices.destructors.get(&id);\n    join(g, d)\n}\n",
    )]);
    let f = findings(&t, Rule::HirReadOutsideReadingSurface);
    assert_eq!(f.len(), 2, "both the program and its derived table: {f:?}");
}

/// The reading surface itself, and the addressing layer it is built on.
#[test]
fn test_hir_read_at_its_home_is_accepted() {
    let t = tree_at(&[
        (
            &cg("read/program.rs"),
            "pub fn uses_simd(cg: &Cg) -> bool {\n    cg.hir.uses_simd\n}\n",
        ),
        (
            &cg("ctx/resolve.rs"),
            "pub fn type_def(cg: &Cg, id: TypeId) -> Option<&Def> {\n    cg.hir.types.get(id)\n}\n",
        ),
    ]);
    assert!(findings(&t, Rule::HirReadOutsideReadingSurface).is_empty());
}

/// A proof keyed by node id, read from codegen: the shape that kept an overflow
/// trap or a sign guard on whichever side a rebuilt node's id fell.
#[test]
fn test_node_keyed_proof_table_read_in_codegen_is_rejected() {
    let t = tree_at(&[
        (
            &cg("read/program.rs"),
            "pub fn ceiling(cg: &Cg, id: NodeId) -> Option<Interval> {\n    cg.hir.nonneg_values.get(&id).copied()\n}\n",
        ),
        (
            &cg("mem/new_array.rs"),
            "pub fn bound(cg: &Cg, id: NodeId) -> bool {\n    cg\n        .hir\n        .loop_guard_ranges\n        .contains_key(&id)\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::NodeKeyedProofTableInCodegen);
    assert_eq!(f.len(), 2, "both tables, in every file: {f:?}");
}

/// Reading the stamp off the node is the door the rule points to.
#[test]
fn test_proof_read_off_the_node_is_accepted() {
    let t = tree_at(&[(
        &cg("expr/payload_lowerers.rs"),
        "pub fn lower(cg: &mut Cg, node: &Node) {\n    let ceiling = node.count_ceiling;\n    mem::new_array(cg, ceiling);\n}\n",
    )]);
    assert!(findings(&t, Rule::NodeKeyedProofTableInCodegen).is_empty());
}

/// Building the derived table is not consuming it: the difference is the one
/// between an assignment's two sides, so a lookup added beside it is still
/// caught.
#[test]
fn test_populating_the_derived_table_is_not_a_read() {
    let t = tree_at(&[(
        &cg("ctx/program_codegen.rs"),
        "pub fn finish(cg: &mut Cg, hir: &Hir) {\n    cg.indices = TypeIndices::compute(hir);\n}\n",
    )]);
    assert!(findings(&t, Rule::HirReadOutsideReadingSurface).is_empty());
}

/// And a read written beside that write is caught, which is what keeps the
/// carve-out from being a hole in the file.
#[test]
fn test_a_read_beside_the_population_is_still_caught() {
    let t = tree_at(&[(
        &cg("ctx/program_codegen.rs"),
        "pub fn finish(cg: &mut Cg, hir: &Hir) {\n    cg.indices = TypeIndices::compute(hir);\n    let _ = cg.indices.destructors.len();\n}\n",
    )]);
    let f = findings(&t, Rule::HirReadOutsideReadingSurface);
    assert_eq!(
        f.len(),
        1,
        "the read beside the write must be reported: {f:?}"
    );
}

/// A stamped `HirLocal` field read off the node `current_local` handed out,
/// outside the reading surface. The read names no literal `hir` / `indices`
/// field, so the subject is the fields the node itself declares.
#[test]
fn test_a_hir_node_field_read_through_the_accessor_is_rejected() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/program/model/binding.rs",
            "pub struct HirLocal {\n    pub slot_class: i32,\n    pub load_nonnull: bool,\n}\n",
        ),
        (
            &cg("mem/index/gep.rs"),
            "pub fn class(cg: &Cg, id: LocalId) -> Option<i32> {\n    cg.current_local(id).map(|l| l.slot_class)\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::HirReadOutsideReadingSurface);
    assert_eq!(f.len(), 1, "the stamp read off the node: {f:?}");
}

/// The same read without the `map`: a `let` bound to the node, then read.
#[test]
fn test_a_hir_node_field_read_through_a_binding_is_rejected() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/program/model/binding.rs",
            "pub struct HirLocal {\n    pub load_nonnull: bool,\n}\n",
        ),
        (
            &cg("stmt/var_decl.rs"),
            "pub fn check(cg: &Cg, id: LocalId) -> bool {\n    let local = cg.current_local(id);\n    local.is_some_and(|l| l.load_nonnull)\n}\n",
        ),
    ]);
    assert_eq!(findings(&t, Rule::HirReadOutsideReadingSurface).len(), 1);
}

/// The reading surface is still the home: the same read at the door is fine.
#[test]
fn test_a_hir_node_field_read_at_the_reading_surface_is_accepted() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/program/model/binding.rs",
            "pub struct HirLocal {\n    pub slot_class: i32,\n}\n",
        ),
        (
            &cg("read/locals.rs"),
            "pub fn slot_class(cg: &Cg, id: LocalId) -> Option<i32> {\n    cg.current_local(id).map(|l| l.slot_class)\n}\n",
        ),
    ]);
    assert!(findings(&t, Rule::HirReadOutsideReadingSurface).is_empty());
}

/// The accessor alone is not the shape: a field the node does not declare, read
/// off it, is not this rule's subject.
#[test]
fn test_a_read_of_a_non_hir_field_through_the_accessor_is_accepted() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/program/model/binding.rs",
            "pub struct HirLocal {\n    pub slot_class: i32,\n}\n",
        ),
        (
            &cg("expr/leaves/locals.rs"),
            "pub fn whatever(cg: &Cg, id: LocalId) -> Option<u32> {\n    cg.current_local(id).map(|l| l.whatever)\n}\n",
        ),
    ]);
    assert!(findings(&t, Rule::HirReadOutsideReadingSurface).is_empty());
}

/// A node that arrives as a **parameter** holds a node for the whole body, so
/// the field read off it is the same finding. Anchoring only on the three
/// accessors would bound the rule by how the node arrived, and a lowerer taking
/// `f: &HirFunction` would read every stamp off it with nothing red.
#[test]
fn test_a_hir_node_field_read_off_a_parameter_is_rejected() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/program/model/function.rs",
            "pub struct HirFunction {\n    pub is_native: bool,\n}\n",
        ),
        (
            &cg("functions/decl.rs"),
            "pub fn linkage(f: &HirFunction) -> bool {\n    !f.is_native\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::HirReadOutsideReadingSurface);
    assert_eq!(f.len(), 1, "the stamp read off the parameter: {f:?}");
}

/// The address is not a fact about the node: every node struct declares `id`,
/// and it is what the reading surface's own functions take. A rule flagging it
/// would demand ceremony to reach the door the rule points at.
#[test]
fn test_a_hir_node_s_own_id_read_off_a_parameter_is_accepted() {
    let t = tree_at(&[
        (
            "crates/0-base/axle_hir/src/program/model/function.rs",
            "pub struct HirFunction {\n    pub id: FunctionId,\n    pub is_native: bool,\n}\n",
        ),
        (
            &cg("functions/decl.rs"),
            "pub fn purity(cg: &Cg, f: &HirFunction) -> bool {\n    read::function::may_throw(cg, f.id)\n}\n",
        ),
    ]);
    assert!(findings(&t, Rule::HirReadOutsideReadingSurface).is_empty());
}

const FUNC_MODEL: &str = "crates/0-base/axle_hir/src/program/model/function.rs";
const A_SEMA_PASS: &str = "crates/2-sema/axle_sema_passes/src/hir_analyses/effects/may_throw.rs";

/// A node struct with one fact behind a setter, for the write fixtures below.
const STAMPED_FUNCTION: &str = "pub struct HirFunction {\n    pub may_throw: bool,\n}\n\nimpl HirFunction {\n    pub fn set_may_throw(&mut self, v: bool) {\n        self.may_throw = v;\n    }\n}\n";

/// A stamped fact assigned bare on a node a parameter handed out: the second
/// writer CONV-040 forbids. The setter declared beside the field is the door.
#[test]
fn test_a_stamped_fact_written_off_a_parameter_is_rejected() {
    let t = tree_at(&[
        (FUNC_MODEL, STAMPED_FUNCTION),
        (
            A_SEMA_PASS,
            "pub fn taint(f: &mut HirFunction) {\n    f.may_throw = true;\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::FactWriteOutsideSetter);
    assert_eq!(f.len(), 1, "the bare write must be reported: {f:?}");
}

/// The same fact through a `let`-bound node rather than a parameter.
#[test]
fn test_a_stamped_fact_written_through_a_binding_is_rejected() {
    let t = tree_at(&[
        (FUNC_MODEL, STAMPED_FUNCTION),
        (
            A_SEMA_PASS,
            "pub fn taint(cg: &Cg, id: FunctionId) {\n    let f = cg.current_fn(id);\n    f.may_throw = true;\n}\n",
        ),
    ]);
    assert_eq!(findings(&t, Rule::FactWriteOutsideSetter).len(), 1);
}

/// The loop that fills the table is the shape that concludes most facts here:
/// `for f in program.functions.iter_mut()`. The head binds a node per iteration,
/// so a bare assignment inside it is the same second writer — and the one shape
/// a rule anchored only on parameters and `let` would pass over.
#[test]
fn test_a_stamped_fact_written_inside_a_loop_is_rejected() {
    let t = tree_at(&[
        (FUNC_MODEL, STAMPED_FUNCTION),
        (
            A_SEMA_PASS,
            "pub fn fill(program: &mut HirProgram) {\n    for f in program.functions.iter_mut() {\n        f.may_throw = true;\n    }\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::FactWriteOutsideSetter);
    assert_eq!(f.len(), 1, "the loop write must be reported: {f:?}");
}

/// The declaring folder is the door: the field and its setter are written
/// together there, which is the one place the write belongs.
#[test]
fn test_a_stamped_fact_written_at_the_setter_is_accepted() {
    let t = tree_at(&[(FUNC_MODEL, STAMPED_FUNCTION)]);
    assert!(findings(&t, Rule::FactWriteOutsideSetter).is_empty());
}

/// The anchor is the node, not the field name. `may_throw` is also a program-
/// wide table, filled by the very analysis that concludes the node's flag; a
/// rule keyed on the spelling would refuse the pass its own work.
#[test]
fn test_a_program_table_field_write_is_not_a_node_write() {
    let t = tree_at(&[
        (FUNC_MODEL, STAMPED_FUNCTION),
        (
            A_SEMA_PASS,
            "pub fn fill(program: &mut HirProgram, set: Set) {\n    program.may_throw = set;\n}\n",
        ),
    ]);
    assert!(findings(&t, Rule::FactWriteOutsideSetter).is_empty());
}

/// Reading a stamp is how every consumer works — only the write is confined.
#[test]
fn test_a_stamped_fact_read_is_not_a_write() {
    let t = tree_at(&[
        (FUNC_MODEL, STAMPED_FUNCTION),
        (
            A_SEMA_PASS,
            "pub fn ask(f: &HirFunction) -> bool {\n    !f.may_throw\n}\n",
        ),
    ]);
    assert!(findings(&t, Rule::FactWriteOutsideSetter).is_empty());
}

/// The subject is the fields a setter declares. A node field no setter names is
/// a source fact the builder states once, and the rule has nothing to say about
/// it — demanding a door for every field would be ceremony, not a guarantee.
#[test]
fn test_a_node_field_without_a_setter_is_not_the_subject() {
    let t = tree_at(&[
        (
            FUNC_MODEL,
            "pub struct HirFunction {\n    pub is_native: bool,\n    pub may_throw: bool,\n}\n\nimpl HirFunction {\n    pub fn set_may_throw(&mut self, v: bool) {\n        self.may_throw = v;\n    }\n}\n",
        ),
        (
            A_SEMA_PASS,
            "pub fn mark(f: &mut HirFunction) {\n    f.is_native = true;\n}\n",
        ),
    ]);
    assert!(findings(&t, Rule::FactWriteOutsideSetter).is_empty());
}

/// `axle_hir` is present and declares no setter at all: the subject went
/// missing, so every comparison would answer no. Refuse rather than pass.
#[test]
fn test_a_node_struct_with_no_setter_is_reported_as_no_subject() {
    let t = tree_at(&[
        (
            FUNC_MODEL,
            "pub struct HirFunction {\n    pub may_throw: bool,\n}\n",
        ),
        (
            A_SEMA_PASS,
            "pub fn taint(f: &mut HirFunction) {\n    f.may_throw = true;\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::FactWriteOutsideSetter);
    assert_eq!(f.len(), 1, "the subjectless rule must refuse: {f:?}");
}

const PAYLOAD_MODEL: &str = "crates/0-base/axle_hir/src/expr/mod.rs";

/// An index payload reached through an `HirExprKind` variant, and an lvalue enum
/// whose `Index` variant names its stamps: each has its setter, so `check` is a
/// fact of both.
const STAMPED_PAYLOADS: &str = "pub struct HirIndexExpr {\n    pub check: Policy,\n}\n\npub enum HirExprKind {\n    Index(HirIndexExpr),\n    Local(LocalId),\n}\n\npub enum HirLValue {\n    Index { check: Policy, len: u32 },\n    Local(LocalId),\n}\n\nimpl HirIndexExpr {\n    pub fn set_check(&mut self, v: Policy) {\n        self.check = v;\n    }\n}\n\nimpl HirLValue {\n    pub fn set_index_check(&mut self, v: Policy) {\n        if let Self::Index { check, .. } = self {\n            *check = v;\n        }\n    }\n}\n";

/// The access an `HirExprKind::Index(i)` pattern binds is a payload like a node
/// handed out by an accessor: `i.check = …` is the second writer.
#[test]
fn test_a_payload_stamp_written_off_a_pattern_binding_is_rejected() {
    let t = tree_at(&[
        (PAYLOAD_MODEL, STAMPED_PAYLOADS),
        (
            A_SEMA_PASS,
            "pub fn elide(e: &mut HirExpr) {\n    if let HirExprKind::Index(i) = &mut e.kind {\n        i.check = Policy::Elided;\n    }\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::FactWriteOutsideSetter);
    assert_eq!(f.len(), 1, "the payload write must be reported: {f:?}");
}

/// A struct pattern on an `HirLValue` variant binds the stamp's own place:
/// `*check = …` and `*c = …` through `check: c` both write it.
#[test]
fn test_a_payload_stamp_written_through_its_place_is_rejected() {
    let t = tree_at(&[
        (PAYLOAD_MODEL, STAMPED_PAYLOADS),
        (
            A_SEMA_PASS,
            "pub fn elide(target: &mut HirLValue) {\n    if let HirLValue::Index { check, .. } = target {\n        *check = Policy::Elided;\n    }\n}\n\npub fn renamed(target: &mut HirLValue) {\n    match target {\n        HirLValue::Index { check: c, .. } => *c = Policy::Elided,\n        HirLValue::Local(_) => {}\n    }\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::FactWriteOutsideSetter);
    assert_eq!(f.len(), 2, "both place writes must be reported: {f:?}");
}

/// The setter is the door, a field no setter names is no subject, and a local
/// that happens to be called `check` is not the stamp's place.
#[test]
fn test_a_payload_stamp_through_its_setter_or_a_namesake_is_accepted() {
    let t = tree_at(&[
        (PAYLOAD_MODEL, STAMPED_PAYLOADS),
        (
            A_SEMA_PASS,
            "pub fn elide(e: &mut HirExpr, target: &mut HirLValue, slot: &mut Policy) {\n    if let HirExprKind::Index(i) = &mut e.kind {\n        i.set_check(Policy::Elided);\n    }\n    if let HirLValue::Index { len, .. } = target {\n        *len = 0;\n    }\n    let check = slot;\n    *check = Policy::Checked;\n}\n",
        ),
    ]);
    assert!(findings(&t, Rule::FactWriteOutsideSetter).is_empty());
}

/// A setter on a payload enum that names no variant is still the declaration of
/// a fact: dropping it would leave `len` writable from anywhere with no finding.
#[test]
fn test_a_payload_setter_matching_no_variant_still_confines_its_fact() {
    let model = "pub enum HirLValue {
    Index { check: Policy, len: u32 },
    Local(LocalId),
}

impl HirLValue {
    pub fn set_len(&mut self, v: u32) {
        if let Self::Index { len, .. } = self {
            *len = v;
        }
    }
}
";
    let t = tree_at(&[
        (PAYLOAD_MODEL, model),
        (
            A_SEMA_PASS,
            "pub fn shrink(target: &mut HirLValue) {
    if let HirLValue::Index { len, .. } = target {
        *len = 0;
    }
}
",
        ),
    ]);
    let f = findings(&t, Rule::FactWriteOutsideSetter);
    assert_eq!(f.len(), 1, "the unmatched setter must still confine: {f:?}");
}

/// A fact group the vocabulary crate declares: its setter sits beside the struct
/// in `axle_hir_core`, not in `axle_hir`, and the node reaches it through an
/// accessor.
const DIV_FACTS_MODEL: &str = "crates/0-base/axle_hir_core/src/verdict/arithmetic/div.rs";
const STAMPED_DIV_FACTS: &str = "pub struct DivFacts {\n    pub guard: Stamped<DivGuard>,\n    pub rhs_range: Stamped<ProvenRange>,\n}\n\nimpl DivFacts {\n    pub fn set_guard(&mut self, plan: Stamped<DivGuard>) {\n        self.guard = plan;\n    }\n\n    pub fn set_rhs_range(&mut self, claim: Stamped<ProvenRange>) {\n        self.rhs_range = claim;\n    }\n}\n";

/// A fact of a group declared in `axle_hir_core`, assigned bare through a
/// parameter of the group's type: the second writer CONV-040 forbids. Red when
/// the rule reads `axle_hir` alone, because `guard` is then no subject at all.
#[test]
fn test_a_fact_group_field_written_off_a_parameter_is_rejected() {
    let t = tree_at(&[
        (FUNC_MODEL, STAMPED_FUNCTION),
        (DIV_FACTS_MODEL, STAMPED_DIV_FACTS),
        (
            A_SEMA_PASS,
            "pub fn plan(facts: &mut DivFacts) {\n    facts.guard = Stamped::conservative(DivGuard::Checked);\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::FactWriteOutsideSetter);
    assert_eq!(f.len(), 1, "the bare group write must be reported: {f:?}");
}

/// The shape the passes actually write through: the accessor the arithmetic
/// node hands the group out by, assigned in place and through a binding.
#[test]
fn test_a_fact_group_field_written_through_the_node_accessor_is_rejected() {
    let t = tree_at(&[
        (FUNC_MODEL, STAMPED_FUNCTION),
        (DIV_FACTS_MODEL, STAMPED_DIV_FACTS),
        (
            A_SEMA_PASS,
            "pub fn plan(a: &mut HirArithBinary) {\n    a.div_mut().rhs_range = claim();\n    let div = a.div_mut();\n    div.guard = Stamped::conservative(DivGuard::Checked);\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::FactWriteOutsideSetter);
    assert_eq!(f.len(), 2, "both accessor writes must be reported: {f:?}");
}

/// The setter is the door, reading a group's field is how every consumer works,
/// and a field no setter of the group names is no subject.
#[test]
fn test_a_fact_group_field_through_its_setter_or_read_is_accepted() {
    let t = tree_at(&[
        (FUNC_MODEL, STAMPED_FUNCTION),
        (
            DIV_FACTS_MODEL,
            "pub struct DivFacts {\n    pub guard: Stamped<DivGuard>,\n    pub note: u32,\n}\n\nimpl DivFacts {\n    pub fn set_guard(&mut self, plan: Stamped<DivGuard>) {\n        self.guard = plan;\n    }\n}\n",
        ),
        (
            A_SEMA_PASS,
            "pub fn plan(facts: &mut DivFacts, a: &mut HirArithBinary) -> bool {\n    facts.set_guard(Stamped::conservative(DivGuard::Checked));\n    a.div_mut().set_guard(Stamped::conservative(DivGuard::Checked));\n    facts.note = 1;\n    facts.guard.needs_zero_guard()\n}\n",
        ),
    ]);
    assert!(findings(&t, Rule::FactWriteOutsideSetter).is_empty());
}

// ── every decision axis is answered ────────────────────────────────────────

const SUBJECT_DEF: &str = "crates/2-sema/axle_sema_decisions/src/entry/subject.rs";
const A_PASS: &str = "crates/2-sema/axle_sema_passes/src/hir_passes/tail.rs";

/// A variant nobody files. A reader asking about it gets empty, which is
/// exactly what a *satisfied* query looks like — so the answer reads as
/// "nothing was refused here" when the truth is "nobody wrote any down".
#[test]
fn test_subject_with_no_producer_is_rejected() {
    let t = tree_at(&[
        (
            SUBJECT_DEF,
            "pub enum Subject {\n    TailCall,\n    Inlining,\n}\n",
        ),
        (
            A_PASS,
            "pub fn file(d: &mut D) {\n    d.note(Subject::Inlining, Outcome::Applied);\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::SubjectHasNoProducer);
    assert_eq!(f.len(), 1, "the orphan must be reported: {f:?}");
}

/// Every variant filed by some pass.
#[test]
fn test_every_subject_with_a_producer_is_accepted() {
    let t = tree_at(&[
        (
            SUBJECT_DEF,
            "pub enum Subject {\n    TailCall,\n    Inlining,\n}\n",
        ),
        (
            A_PASS,
            "pub fn file(d: &mut D) {\n    d.note(Subject::Inlining, Outcome::Applied);\n    d.note(Subject::TailCall, Outcome::Declined);\n}\n",
        ),
    ]);
    assert!(findings(&t, Rule::SubjectHasNoProducer).is_empty());
}

/// `PassEffect` is the schedule observer's own, filed once for every pass from
/// a site that answers for all of them.
#[test]
fn test_the_observer_s_own_subject_needs_no_pass_producer() {
    let t = tree_at(&[
        (SUBJECT_DEF, "pub enum Subject {\n    PassEffect,\n}\n"),
        (A_PASS, "pub fn nothing() {}\n"),
    ]);
    assert!(findings(&t, Rule::SubjectHasNoProducer).is_empty());
}

/// A subject list that parsed to nothing would pass this rule over every
/// variant at once, so an empty reading is itself the finding.
#[test]
fn test_a_missing_subject_definition_is_reported() {
    let t = tree_at(&[(A_PASS, "pub fn nothing() {}\n")]);
    let f = findings(&t, Rule::SubjectHasNoProducer);
    assert_eq!(f.len(), 1, "the absent axis must be reported: {f:?}");
}

// ── every refusal a pass can file is filed by some pass ────────────────────

const BLOCKER_DEF: &str = "crates/2-sema/axle_sema_decisions/src/blocker/kind.rs";

/// A `Blocker` variant nobody produces. A reader told this premise was missing
/// can never be told it by any pass: the answer is empty forever, which reads
/// exactly like "nothing was refused here".
#[test]
fn test_blocker_with_no_producer_is_rejected() {
    let t = tree_at(&[
        (
            BLOCKER_DEF,
            "pub enum Blocker {\n    DivNotLiteral,\n    InlineBodyTooBig,\n}\n",
        ),
        (
            A_PASS,
            "pub fn file() -> Outcome {\n    Outcome::Declined(Blocker::InlineBodyTooBig)\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::BlockerHasNoProducer);
    assert_eq!(f.len(), 1, "the orphan must be reported: {f:?}");
    assert_eq!(f[0].1, 2, "and it is the one on the enum's second line");
}

/// Every variant filed by some pass.
#[test]
fn test_every_blocker_with_a_producer_is_accepted() {
    let t = tree_at(&[
        (
            BLOCKER_DEF,
            "pub enum Blocker {\n    DivNotLiteral,\n    InlineBodyTooBig,\n}\n",
        ),
        (
            A_PASS,
            "pub fn a() -> Outcome {\n    Outcome::Declined(Blocker::DivNotLiteral)\n}\n\
             pub fn b() -> Outcome {\n    Outcome::Declined(Blocker::InlineBodyTooBig)\n}\n",
        ),
    ]);
    assert!(findings(&t, Rule::BlockerHasNoProducer).is_empty());
}

/// A variant the rule accounts for — a known debt or a known non-decision —
/// needs no producer, and the fixture reads the name off the rule's own list so
/// it cannot drift from what the rule actually silences.
#[test]
fn test_an_accounted_for_blocker_needs_no_producer() {
    let name = axle_internal_lint::passes::blocker_has_a_producer::DECIDED_BUT_UNFILED[0].0;
    let body = format!("pub enum Blocker {{\n    {name},\n}}\n");
    let t = tree_at(&[
        (BLOCKER_DEF, body.as_str()),
        (A_PASS, "pub fn nothing() {}\n"),
    ]);
    assert!(
        findings(&t, Rule::BlockerHasNoProducer).is_empty(),
        "`{name}` is accounted for and must not be reported"
    );
}

/// A blocker list that parsed to nothing would pass this rule over every
/// variant at once, so an empty reading is itself the finding.
#[test]
fn test_a_missing_blocker_definition_is_reported() {
    let t = tree_at(&[(A_PASS, "pub fn nothing() {}\n")]);
    let f = findings(&t, Rule::BlockerHasNoProducer);
    assert_eq!(f.len(), 1, "the absent list must be reported: {f:?}");
}

// ── the environment is read once, before any thread ────────────────────────

const OS_THREAD: &str = "crates/4-runtime/axle_runtime/src/concurrency/thread/os_thread.rs";
/// The real priming module, verbatim.
///
/// Read from the file rather than transcribed, so a row added to the table is
/// tested against what the runtime really primes; the compile-time path makes
/// a moved module break the build rather than leave a stale copy green.
const PRIMED_SPAWN: &str =
    include_str!("../../../4-runtime/axle_runtime/src/concurrency/thread/os_thread.rs");

const CPU_COUNT: &str = "crates/4-runtime/axle_runtime/src/host/cpu_count.rs";

/// The real primed readers, verbatim, at their repository paths.
///
/// Read from the files for the reason the spawning module is: the rule reports
/// a row whose file is missing or reads nothing, so a fixture without the
/// readers would be judging a table it does not hold.
const PRIMED_READERS: &[(&str, &str)] = &[
    (
        "crates/4-runtime/axle_runtime/src/exception/verbose.rs",
        include_str!("../../../4-runtime/axle_runtime/src/exception/verbose.rs"),
    ),
    (
        "crates/4-runtime/axle_runtime/src/host/llc.rs",
        include_str!("../../../4-runtime/axle_runtime/src/host/llc.rs"),
    ),
    (
        "crates/4-runtime/axle_runtime/src/profile/dump.rs",
        include_str!("../../../4-runtime/axle_runtime/src/profile/dump.rs"),
    ),
    (
        CPU_COUNT,
        include_str!("../../../4-runtime/axle_runtime/src/host/cpu_count.rs"),
    ),
    (
        "crates/4-runtime/axle_runtime/src/simd_dispatch/level_cap.rs",
        include_str!("../../../4-runtime/axle_runtime/src/simd_dispatch/level_cap.rs"),
    ),
];

const ENV_SEAM: &str = "crates/4-runtime/axle_runtime/src/ffi/os_env.rs";

/// The real environment seam, verbatim, for the reason the readers are.
const REAL_ENV_SEAM: &str = include_str!("../../../4-runtime/axle_runtime/src/ffi/os_env.rs");

/// The runtime tree an environment fixture starts from: `spawn` as the
/// spawning module, the real seam (unless `extra` supplies its own), every
/// primed reader but `without`, then `extra`.
fn env_tree(spawn: &str, without: Option<&str>, extra: &[(&str, &str)]) -> TempDir {
    let mut sources = vec![(OS_THREAD, spawn)];
    if !extra.iter().any(|(path, _)| *path == ENV_SEAM) {
        sources.push((ENV_SEAM, REAL_ENV_SEAM));
    }
    sources.extend(
        PRIMED_READERS
            .iter()
            .copied()
            .filter(|(path, _)| Some(*path) != without),
    );
    sources.extend_from_slice(extra);
    tree_at(&sources)
}

/// A third caller: a file reading the environment that no prime fills, so the
/// read happens on whichever thread reaches it first.
#[test]
fn test_an_unprimed_environment_read_is_rejected() {
    let t = env_tree(
        PRIMED_SPAWN,
        None,
        &[(
            "crates/4-runtime/axle_runtime/src/net/proxy.rs",
            "pub fn proxy() -> bool {\n    os_env::is_set(\"AXLE_PROXY\")\n}\n",
        )],
    );
    let f = findings(&t, Rule::EnvReadIsNotPrimed);
    assert_eq!(f.len(), 1, "the third caller must be reported: {f:?}");
}

/// The other spelling of reaching the seam: a `use` that imports it, and a
/// bare call below. A rule reading only qualified calls sees neither.
#[test]
fn test_an_imported_seam_is_still_a_read() {
    let t = env_tree(
        PRIMED_SPAWN,
        None,
        &[(
            "crates/4-runtime/axle_runtime/src/net/proxy.rs",
            "use crate::ffi::os_env;\npub fn proxy() -> bool {\n    false\n}\n",
        )],
    );
    let f = findings(&t, Rule::EnvReadIsNotPrimed);
    assert_eq!(f.len(), 1, "the import must be reported: {f:?}");
}

/// The same read through a *renamed* import: `use …::os_env as env;` is its own
/// tree variant, and the call's owner is then the local name `env`.
#[test]
fn test_a_seam_reached_through_a_renamed_import_is_rejected() {
    let t = env_tree(
        PRIMED_SPAWN,
        None,
        &[(
            "crates/4-runtime/axle_runtime/src/net/proxy.rs",
            "use crate::ffi::os_env as env;\npub fn proxy() -> bool {\n    env::is_set(\"AXLE_PROXY\")\n}\n",
        )],
    );
    let f = findings(&t, Rule::EnvReadIsNotPrimed);
    assert_eq!(
        f.len(),
        2,
        "both the renamed import and the call through it must be reported: {f:?}"
    );
    let mut lines: Vec<usize> = f.iter().map(|(_, line)| *line).collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        vec![1, 3],
        "the `use` on the first line and the call below it are the two sites: {f:?}"
    );
}

/// The boundary: only the seam renamed is an alias. Another module renamed to
/// `env` and called with a reader's name is none of the rule's business.
#[test]
fn test_a_name_that_merely_coincides_with_the_alias_is_accepted() {
    let t = env_tree(
        PRIMED_SPAWN,
        None,
        &[(
            "crates/4-runtime/axle_runtime/src/net/proxy.rs",
            "use crate::net::tuning as env;\npub fn proxy() -> bool {\n    env::is_set(\"AXLE_PROXY\")\n}\n",
        )],
    );
    assert!(findings(&t, Rule::EnvReadIsNotPrimed).is_empty());
}

/// A rename inside a test-gated item names nothing a production call can reach.
/// Collected as an alias, it would make the unrelated `env` that production
/// code calls read as the seam.
#[test]
fn test_a_seam_alias_in_test_code_does_not_taint_production() {
    let t = env_tree(
        PRIMED_SPAWN,
        None,
        &[(
            "crates/4-runtime/axle_runtime/src/net/proxy.rs",
            "use crate::net::tuning as env;\npub fn proxy() -> bool {\n    env::is_set(\"AXLE_PROXY\")\n}\n#[cfg(test)]\nmod tests {\n    use crate::ffi::os_env as env;\n}\n",
        )],
    );
    assert!(findings(&t, Rule::EnvReadIsNotPrimed).is_empty());
}

/// The prime counts where `spawn` runs it. One written in a test-gated item
/// runs in no program, so it must not answer for a prime `spawn` dropped.
#[test]
fn test_a_prime_called_only_from_test_code_is_rejected() {
    let dropped = PRIMED_SPAWN.replacen("cpu_count::prime();", "", 1);
    let with_test_call = format!(
        "{dropped}\n#[cfg(test)]\nmod prime_in_tests {{\n    fn call() {{\n        cpu_count::prime();\n    }}\n}}\n"
    );
    let t = env_tree(&with_test_call, None, &[]);
    let f = findings(&t, Rule::EnvReadIsNotPrimed);
    assert_eq!(f.len(), 1, "the dropped prime must be reported: {f:?}");
}

/// The primed readers, and the seam's own module, which describes the read
/// rather than making one.
#[test]
fn test_the_primed_readers_are_accepted() {
    let t = env_tree(
        PRIMED_SPAWN,
        None,
        &[(
            ENV_SEAM,
            "pub(crate) struct Cached;\npub(crate) struct CachedText;\nfn is_set(k: &str) -> bool {\n    false\n}\nfn read_ascii(k: &str) -> Option<String> {\n    None\n}\n",
        )],
    );
    assert!(findings(&t, Rule::EnvReadIsNotPrimed).is_empty());
}

/// The seam as the runtime really has it: private queries, cache types out.
#[test]
fn test_the_real_environment_seam_is_accepted() {
    let t = env_tree(PRIMED_SPAWN, None, &[]);
    assert!(findings(&t, Rule::EnvReadIsNotPrimed).is_empty());
}

/// A seam that offers a bare read gives every reader a way to skip its cache.
#[test]
fn test_a_seam_offering_a_bare_read_is_rejected() {
    let t = env_tree(
        PRIMED_SPAWN,
        None,
        &[(
            ENV_SEAM,
            "pub(crate) struct Cached;\npub(crate) struct CachedText;\nfn is_set(k: &str) -> bool {\n    false\n}\npub(crate) fn read_ascii(k: &str) -> Option<String> {\n    None\n}\n",
        )],
    );
    let f = findings(&t, Rule::EnvReadIsNotPrimed);
    assert_eq!(f.len(), 1, "the bare reader must be reported: {f:?}");
    assert!(f[0].0.ends_with("os_env.rs"), "{f:?}");
}

/// The presence query is a bare read as much as the value query.
#[test]
fn test_a_seam_offering_a_bare_presence_test_is_rejected() {
    let t = env_tree(
        PRIMED_SPAWN,
        None,
        &[(
            ENV_SEAM,
            "pub(crate) struct Cached;\npub(crate) struct CachedText;\nfn read_ascii(k: &str) -> Option<String> {\n    None\n}\npub fn is_set(k: &str) -> bool {\n    false\n}\n",
        )],
    );
    let f = findings(&t, Rule::EnvReadIsNotPrimed);
    assert_eq!(f.len(), 1, "the bare presence test must be reported: {f:?}");
}

/// A query the seam renamed is a name this half no longer finds: rather than
/// passing in silence over the half's whole subject, it reports the seam.
#[test]
fn test_a_seam_whose_query_is_renamed_is_refused() {
    let t = env_tree(
        PRIMED_SPAWN,
        None,
        &[(
            ENV_SEAM,
            "pub(crate) struct Cached;\npub(crate) struct CachedText;\nfn env_set(k: &str) -> bool {\n    false\n}\nfn read_ascii(k: &str) -> Option<String> {\n    None\n}\n",
        )],
    );
    let f = findings(&t, Rule::EnvReadIsNotPrimed);
    assert_eq!(f.len(), 1, "the renamed query must be refused: {f:?}");
    assert!(f[0].0.ends_with("os_env.rs"), "{f:?}");
}

/// A cache type the seam renamed is a name the cache-shape half no longer
/// finds; it refuses the seam rather than scanning for a type nobody declares.
#[test]
fn test_a_seam_whose_cache_type_is_renamed_is_refused() {
    let t = env_tree(
        PRIMED_SPAWN,
        None,
        &[(
            ENV_SEAM,
            "pub(crate) struct EnvCache;\npub(crate) struct CachedText;\nfn is_set(k: &str) -> bool {\n    false\n}\nfn read_ascii(k: &str) -> Option<String> {\n    None\n}\n",
        )],
    );
    let f = findings(&t, Rule::EnvReadIsNotPrimed);
    assert_eq!(f.len(), 1, "the renamed cache type must be refused: {f:?}");
    assert!(f[0].0.ends_with("os_env.rs"), "{f:?}");
}

/// A seam declaring every query and cache type the two halves read is
/// accepted: the pair of refusals above has its green half.
#[test]
fn test_a_seam_declaring_every_query_and_cache_is_accepted() {
    let t = env_tree(
        PRIMED_SPAWN,
        None,
        &[(
            ENV_SEAM,
            "pub(crate) struct Cached;\npub(crate) struct CachedText<T>(T);\nfn is_set(k: &str) -> bool {\n    false\n}\nfn read_ascii(k: &str) -> Option<String> {\n    None\n}\n",
        )],
    );
    assert!(findings(&t, Rule::EnvReadIsNotPrimed).is_empty());
}

/// Without the seam file the half that holds it would hold nothing.
#[test]
fn test_a_missing_environment_seam_is_reported() {
    let t = tree_at(&[(OS_THREAD, PRIMED_SPAWN)]);
    let f = findings(&t, Rule::EnvReadIsNotPrimed);
    assert!(
        f.iter().any(|(file, _)| file.ends_with("os_env.rs")),
        "the absent seam must be reported: {f:?}"
    );
}

/// A cache built in a local is empty again on the next call: a bare read in a
/// cache's clothes.
#[test]
fn test_a_cache_built_in_a_local_is_rejected() {
    let reader = "use crate::os_env;\npub(crate) fn prime() {\n    let cache = os_env::Cached::new();\n    let _ = cache.is_set(\"X\");\n}\n";
    let t = env_tree(PRIMED_SPAWN, Some(CPU_COUNT), &[(CPU_COUNT, reader)]);
    let f = findings(&t, Rule::EnvReadIsNotPrimed);
    assert_eq!(f.len(), 1, "the local cache must be reported: {f:?}");
    assert!(f[0].0.ends_with("cpu_count.rs"), "{f:?}");
}

/// A `const` is copied into every use, so it is a local at each one.
#[test]
fn test_a_cache_built_in_a_const_is_rejected() {
    let reader = "use crate::os_env;\nconst CACHE: os_env::Cached = os_env::Cached::new();\npub(crate) fn prime() {\n    let _ = CACHE.is_set(\"X\");\n}\n";
    let t = env_tree(PRIMED_SPAWN, Some(CPU_COUNT), &[(CPU_COUNT, reader)]);
    let f = findings(&t, Rule::EnvReadIsNotPrimed);
    assert_eq!(f.len(), 1, "the const cache must be reported: {f:?}");
}

/// A `thread_local!` body is tokens to the parser, so a cache declared there is
/// invisible to a rule reading only `static` items — and it is empty again on
/// every thread, which queries the environment after the window has closed.
#[test]
fn test_a_cache_declared_in_a_thread_local_is_rejected() {
    let reader = "use crate::os_env;\nthread_local! {\n    static CACHE: os_env::Cached = os_env::Cached::new();\n}\npub(crate) fn prime() {\n    let _ = CACHE.with(|c| c.is_set(\"X\"));\n}\n";
    let t = env_tree(PRIMED_SPAWN, Some(CPU_COUNT), &[(CPU_COUNT, reader)]);
    let f = findings(&t, Rule::EnvReadIsNotPrimed);
    assert_eq!(
        f.len(),
        2,
        "the type and the constructor inside the macro are both sites: {f:?}"
    );
    assert!(
        f.iter().all(|(file, _)| file.ends_with("cpu_count.rs")),
        "{f:?}"
    );
}

/// The boundary: a `thread_local!` that holds no cache type is none of the
/// rule's business.
#[test]
fn test_a_thread_local_holding_no_cache_is_accepted() {
    let reader = "use crate::os_env;\nstatic ONE: os_env::Cached = os_env::Cached::new();\nthread_local! {\n    static DEPTH: core::cell::Cell<u8> = const { core::cell::Cell::new(0) };\n}\npub(crate) fn prime() {\n    let _ = ONE.is_set(\"X\");\n}\n";
    let t = env_tree(PRIMED_SPAWN, Some(CPU_COUNT), &[(CPU_COUNT, reader)]);
    assert!(findings(&t, Rule::EnvReadIsNotPrimed).is_empty());
}

/// The language-facing environment seam answers for itself (a write latch, not
/// priming), so its `is_set` is not a bare read of the runtime's own knobs.
#[test]
fn test_the_process_environment_seam_is_outside_the_priming_rule() {
    let t = env_tree(
        PRIMED_SPAWN,
        None,
        &[(
            "crates/4-runtime/axle_runtime/src/ffi/process_env/mod.rs",
            "pub fn is_set(name: &str) -> bool {\n    false\n}\n",
        )],
    );
    assert!(findings(&t, Rule::EnvReadIsNotPrimed).is_empty());
}

/// A `static` — at module level or carried by the function that asks — is the
/// one place a cache may be built.
#[test]
fn test_a_cache_built_in_a_static_is_accepted() {
    let reader = "use crate::os_env;\nstatic ONE: os_env::Cached = os_env::Cached::new();\npub(crate) fn prime() {\n    static OTHER: os_env::CachedText<u8> = os_env::CachedText::new();\n    let _ = ONE.is_set(\"X\");\n}\n";
    let t = env_tree(PRIMED_SPAWN, Some(CPU_COUNT), &[(CPU_COUNT, reader)]);
    assert!(findings(&t, Rule::EnvReadIsNotPrimed).is_empty());
}

/// A cache a test builds runs in no program.
#[test]
fn test_a_cache_built_in_test_code_is_accepted() {
    let reader = "use crate::os_env;\nstatic ONE: os_env::Cached = os_env::Cached::new();\npub(crate) fn prime() {\n    let _ = ONE.is_set(\"X\");\n}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn fresh() {\n        let _ = crate::os_env::Cached::new();\n    }\n}\n";
    let t = env_tree(PRIMED_SPAWN, Some(CPU_COUNT), &[(CPU_COUNT, reader)]);
    assert!(findings(&t, Rule::EnvReadIsNotPrimed).is_empty());
}

/// The cache types are the seam: a file outside the table naming one is a
/// third reader, however it spells the call.
#[test]
fn test_a_cache_reached_outside_the_primed_table_is_rejected() {
    let t = env_tree(
        PRIMED_SPAWN,
        None,
        &[(
            "crates/4-runtime/axle_runtime/src/net/proxy.rs",
            "static PROXY: os_env::Cached = os_env::Cached::new();\n",
        )],
    );
    let f = findings(&t, Rule::EnvReadIsNotPrimed);
    assert_eq!(
        f.len(),
        2,
        "the type path and the constructor path are both sites: {f:?}"
    );
}

/// The second half, and what makes the first mean anything: a reader that
/// stopped being primed is the same defect with the call site left in place.
#[test]
fn test_a_reader_spawn_stopped_priming_is_rejected() {
    let dropped = PRIMED_SPAWN.replacen("cpu_count::prime();", "", 1);
    assert_ne!(
        dropped, PRIMED_SPAWN,
        "the prime must be in the module for dropping it to mean anything"
    );
    let t = env_tree(&dropped, None, &[]);
    let f = findings(&t, Rule::EnvReadIsNotPrimed);
    assert_eq!(f.len(), 1, "the dropped prime must be reported: {f:?}");
}

/// The prime is named as it is *called* — `profile::prime` for
/// `profile/dump.rs` — because a module is reached by the path its parent
/// re-exports it under. A rule deriving the module from the file name looks
/// for `dump::prime` and reports a correctly primed reader.
#[test]
fn test_the_prime_is_matched_by_the_path_it_is_called_through() {
    let t = env_tree(PRIMED_SPAWN, None, &[]);
    assert!(findings(&t, Rule::EnvReadIsNotPrimed).is_empty());
}

/// A row whose reader moved or was deleted licenses nothing real: the next
/// unprimed read written at its path would pass as primed.
#[test]
fn test_a_primed_row_whose_reader_is_gone_is_rejected() {
    let t = env_tree(PRIMED_SPAWN, Some(CPU_COUNT), &[]);
    let f = findings(&t, Rule::EnvReadIsNotPrimed);
    assert_eq!(f.len(), 1, "the stale row must be reported: {f:?}");
    assert!(f[0].0.ends_with("cpu_count.rs"), "{f:?}");
}

/// The same staleness with the file still there: it no longer reads the
/// environment, so its row is a licence nothing uses.
#[test]
fn test_a_primed_row_whose_reader_stopped_reading_is_rejected() {
    let t = env_tree(
        PRIMED_SPAWN,
        Some(CPU_COUNT),
        &[(CPU_COUNT, "pub(crate) fn prime() {}\n")],
    );
    let f = findings(&t, Rule::EnvReadIsNotPrimed);
    assert_eq!(f.len(), 1, "the idle row must be reported: {f:?}");
    assert!(f[0].0.ends_with("cpu_count.rs"), "{f:?}");
}

// ── the runtime leaf carries no panic floor ────────────────────────────────

fn rt(name: &str) -> String {
    format!("crates/4-runtime/axle_runtime/src/{name}")
}

/// The qualified spelling, which needs no import at all.
#[test]
fn test_std_in_runtime_leaf_a_qualified_path_is_rejected() {
    let t = tree_at(&[(
        &rt("diag.rs"),
        "pub fn now() -> u64 {\n    std::time::SystemTime::now().elapsed().unwrap().as_secs()\n}\n",
    )]);
    let f = findings(&t, Rule::StdInRuntimeLeaf);
    assert!(!f.is_empty(), "the qualified edge must be reported: {f:?}");
}

/// The grouped import, which a path-shaped pattern reads straight past.
#[test]
fn test_std_in_runtime_leaf_a_grouped_import_is_rejected() {
    let t = tree_at(&[(&rt("diag.rs"), "use std::{fs, ptr};\n")]);
    let f = findings(&t, Rule::StdInRuntimeLeaf);
    assert_eq!(f.len(), 1, "only `fs` is an edge: {f:?}");
}

/// The same group as rustfmt writes it past the line width: `use std::{` alone,
/// each name on its own line carrying no `std::` — the shape a line rule passes.
#[test]
fn test_std_in_runtime_leaf_a_group_split_across_lines_is_rejected() {
    let t = tree_at(&[(
        &rt("diag.rs"),
        "use std::{\n    fmt,\n    mem,\n    process,\n    ptr,\n};\n",
    )]);
    let f = findings(&t, Rule::StdInRuntimeLeaf);
    assert_eq!(f.len(), 1, "only `process` is an edge: {f:?}");
}

/// `core`'s modules spelled through `std` are not edges: they reach no
/// `panic!` entry point and put nothing on the link line.
#[test]
fn test_std_in_runtime_leaf_core_modules_through_std_are_accepted() {
    let t = tree_at(&[(
        &rt("mem/arena.rs"),
        "use std::{ptr, mem, slice};\nuse std::cmp::Ordering;\npub fn n() -> usize {\n    mem::size_of::<u64>()\n}\n",
    )]);
    assert!(findings(&t, Rule::StdInRuntimeLeaf).is_empty());
}

/// A seam header naming what it replaces. Every one of them does, and the rule
/// is about what the object names.
#[test]
fn test_std_in_runtime_leaf_a_comment_is_not_an_edge() {
    let t = tree_at(&[(
        &rt("concurrency/thread/os_thread.rs"),
        "//! Replaces `std::thread::spawn`, whose body reaches `panic!`.\npub fn spawn() {}\n",
    )]);
    assert!(findings(&t, Rule::StdInRuntimeLeaf).is_empty());
}

/// A glob brings every one of them in at once, so it is reported without
/// needing to name which.
#[test]
fn test_std_in_runtime_leaf_a_glob_is_rejected() {
    let t = tree_at(&[(&rt("diag.rs"), "use std::*;\n")]);
    assert_eq!(findings(&t, Rule::StdInRuntimeLeaf).len(), 1);
}

/// The rule is the runtime's. `axle_stdlib` embeds its dependencies and is the
/// archive the linker loads first, so the measured floor is its — but its own
/// list is not empty, and a gate red on arrival is a gate switched off.
#[test]
fn test_std_in_runtime_leaf_is_not_asked_of_another_crate() {
    let t = tree_at(&[(
        "crates/5-stdlib/axle_stdlib/src/lib.rs",
        "use std::{fs, io};\n",
    )]);
    assert!(findings(&t, Rule::StdInRuntimeLeaf).is_empty());
}

// ── CONV-031 — no temporal or process marker ───────────────────────────────

/// Each of the markers, in a production comment.
#[test]
fn test_temporal_markers_in_production_comments_are_rejected() {
    for marker in [
        "// TODO: widen this",
        "// FIXME later",
        "// XXX broken",
        "/* WIP */",
        "// for now this is enough",
        "// in this commit the field is unused",
        "// a future PR will split it",
        "// audit B7.2 asked for this",
        "// sprint-03 carry-over",
        "// see C-06",
        "// wave S4-9",
    ] {
        let t = tree(&[("lib.rs", &format!("{marker}\npub fn f() {{}}\n"))]);
        let f = findings(&t, Rule::TemporalMarker);
        assert_eq!(f.len(), 1, "{marker} must be reported: {f:?}");
    }
}

/// `R-01`…`R-09` are the permanent layering rules and name nothing dated. They
/// match the shape of an audit id, so they are removed from the line before it
/// is tested.
#[test]
fn test_the_permanent_layering_ids_are_not_markers() {
    let t = tree(&[(
        "lib.rs",
        "// R-04 forbids this edge, and R-09 is why the kernel names no Axle type.\npub fn f() {}\n",
    )]);
    assert!(findings(&t, Rule::TemporalMarker).is_empty());
}

/// Removed, not used to skip: a comment carrying both a permanent id and a real
/// marker is still reported, which a blanket "drop any line naming one" would
/// silence.
#[test]
fn test_a_permanent_id_does_not_shield_a_real_marker() {
    let t = tree(&[(
        "lib.rs",
        "// R-04 holds here — TODO check the other edge.\npub fn f() {}\n",
    )]);
    let f = findings(&t, Rule::TemporalMarker);
    assert_eq!(f.len(), 1, "the TODO beside R-04 must be reported: {f:?}");
}

/// A marker inside a `#[cfg(test)]` module is test code. The exclusion comes
/// from the item's exact span, so a production comment written *below* that
/// module is still read — the failure a first-`#[cfg(test)]` boundary has.
#[test]
fn test_a_marker_in_test_code_is_not_reported_and_one_below_it_is() {
    let t = tree(&[(
        "lib.rs",
        "#[cfg(test)]\nmod tests {\n    // TODO tidy this fixture\n    #[test]\n    fn t() {}\n}\n\n// TODO this one is production\npub fn f() {}\n",
    )]);
    let f = findings(&t, Rule::TemporalMarker);
    assert_eq!(f.len(), 1, "only the production comment: {f:?}");
    assert_eq!(f[0].1, 8, "and it is the one below the module: {f:?}");
}

/// A block comment that spans lines is a comment on every line below its
/// opener, though those lines spell no `//` or `/*` of their own.
#[test]
fn test_a_marker_inside_a_multi_line_block_comment_is_rejected() {
    let t = tree(&[(
        "lib.rs",
        "/*\nTODO: widen this\nthe rest of the note\n*/\npub fn f() {}\n",
    )]);
    let f = findings(&t, Rule::TemporalMarker);
    assert_eq!(f.len(), 1, "the TODO on the block's second line: {f:?}");
    assert_eq!(f[0].1, 2, "and it is the continuation line: {f:?}");
}

/// The state closes when the block does, so a string on the line below is
/// data, not a reported marker.
#[test]
fn test_a_closed_block_leaves_the_line_below_it_code() {
    let t = tree(&[(
        "lib.rs",
        "/* a plain note */\npub const NOTE: &str = \"TODO\";\n",
    )]);
    assert!(
        findings(&t, Rule::TemporalMarker).is_empty(),
        "the string below the closed block is data"
    );
}

/// A `/*` inside a string opens nothing, so the marker in a string one line
/// down stays data.
#[test]
fn test_a_block_opener_inside_a_string_opens_no_block() {
    let t = tree(&[(
        "lib.rs",
        "pub const GLOB: &str = \"a/*b\";\npub const NOTE: &str = \"TODO\";\n",
    )]);
    assert!(
        findings(&t, Rule::TemporalMarker).is_empty(),
        "neither line carries a comment"
    );
}

/// The rule is about comments. A marker inside a string literal is data — an
/// error message, a parser's own vocabulary — and `"https://x"` does not make
/// the rest of the line a comment.
#[test]
fn test_a_marker_in_a_string_is_not_a_comment() {
    let t = tree(&[(
        "lib.rs",
        "pub const HELP: &str = \"write TODO in the ledger, not the code\";\npub const URL: &str = \"https://example.invalid/FIXME\";\n",
    )]);
    assert!(findings(&t, Rule::TemporalMarker).is_empty());
}

/// A `'"'` character literal opens no string. Read as one, the quote hides the
/// comment that follows it on the same line.
#[test]
fn test_a_quote_character_does_not_hide_the_comment_after_it() {
    let t = tree(&[(
        "lib.rs",
        "pub fn quote() -> char { '\"' } // TODO escape it\n",
    )]);
    let f = findings(&t, Rule::TemporalMarker);
    assert_eq!(f.len(), 1, "the TODO after the character literal: {f:?}");
}

/// The escaped spelling `'\"'` is the same literal and closes nothing either.
/// It is what a scan keyed on the bare `'"'` alone lets through.
#[test]
fn test_an_escaped_quote_character_does_not_hide_the_comment_after_it() {
    let t = tree(&[(
        "lib.rs",
        "pub fn quote() -> char { '\\\"' } // TODO escape it\n",
    )]);
    let f = findings(&t, Rule::TemporalMarker);
    assert_eq!(f.len(), 1, "the TODO after the escaped literal: {f:?}");
}

/// A word boundary either side, so a tag is a tag and a name is a name.
#[test]
fn test_a_marker_inside_an_identifier_is_not_a_marker() {
    let t = tree(&[(
        "lib.rs",
        "// The TODOS_FILE path, and the XXXL size class.\npub fn f() {}\n",
    )]);
    assert!(findings(&t, Rule::TemporalMarker).is_empty());
}

/// The same word boundary on the prose markers: `a future primitive` is a
/// sentence, not the marker it begins with.
#[test]
fn test_a_marker_that_prefixes_a_longer_word_is_not_a_marker() {
    let t = tree(&[(
        "lib.rs",
        "// The fallback answers a future primitive that parks here.\npub fn f() {}\n",
    )]);
    assert!(findings(&t, Rule::TemporalMarker).is_empty());
}

/// The marker itself is still reported, whatever punctuation follows it.
#[test]
fn test_a_prose_marker_at_a_word_boundary_is_still_rejected() {
    for marker in [
        "// a future PR will split this",
        "// a future PR.",
        "// a future PR",
        "// for now",
        "// in this commit",
    ] {
        let t = tree(&[("lib.rs", &format!("{marker}\npub fn f() {{}}\n"))]);
        let f = findings(&t, Rule::TemporalMarker);
        assert_eq!(f.len(), 1, "{marker} must be reported: {f:?}");
    }
}

/// A block closed early on a line is not the end of the line's comments: a
/// scan that returns at the first `*/` never reads the `//` after it, nor a
/// second block.
#[test]
fn test_a_marker_after_a_closed_block_on_the_same_line_is_rejected() {
    for line in [
        "/* a plain note */ // TODO widen this",
        "pub fn f() {} /* note */ /* TODO widen this */",
    ] {
        let t = tree(&[("lib.rs", &format!("{line}\n"))]);
        let f = findings(&t, Rule::TemporalMarker);
        assert_eq!(f.len(), 1, "{line} must be reported: {f:?}");
    }
}

/// Block comments nest, so the first `*/` closes only the inner one: the marker
/// after it, on the same line or the next, is still inside the outer comment.
#[test]
fn test_a_marker_inside_a_nested_block_comment_is_rejected() {
    let t = tree(&[(
        "lib.rs",
        "/* outer /* inner */ TODO still a comment */\n/* a\n/* b */\nTODO tail\n*/\npub fn f() {}\n",
    )]);
    let f = findings(&t, Rule::TemporalMarker);
    let lines: Vec<usize> = f.iter().map(|hit| hit.1).collect();
    assert_eq!(lines, [1, 4], "both nested markers: {f:?}");
}

/// A raw string closes at its own delimiter, so a bare quote inside one is
/// data. Read as an ordinary string, the quote closes it and the `//` after it
/// opens a comment that is really literal text.
#[test]
fn test_a_slash_pair_inside_a_raw_string_is_not_a_comment() {
    let t = tree(&[(
        "lib.rs",
        "pub const A: &str = r#\"a \" // TODO inside\"#;\npub const B: &str = r\"x\"; // fine\n",
    )]);
    assert!(
        findings(&t, Rule::TemporalMarker).is_empty(),
        "the text inside the raw string is data"
    );
}

/// A string that runs over a line ending leaves the next line data: the `//`
/// that starts it is part of the literal.
#[test]
fn test_a_slash_pair_inside_a_multi_line_string_is_not_a_comment() {
    let t = tree(&[(
        "lib.rs",
        "pub const A: &str = \"one\n// TODO inside the literal\n\";\npub fn f() {}\n",
    )]);
    assert!(
        findings(&t, Rule::TemporalMarker).is_empty(),
        "the second line is inside the string"
    );
}

/// The raw string ends where its delimiter does, and what follows it is read as
/// code again: a comment right after it is a comment.
#[test]
fn test_a_marker_after_a_raw_string_is_rejected() {
    let t = tree(&[(
        "lib.rs",
        "pub const A: &str = r#\"data\"#; // TODO widen this\n",
    )]);
    let f = findings(&t, Rule::TemporalMarker);
    assert_eq!(f.len(), 1, "the TODO after the raw string: {f:?}");
}

// ── CONV-017 — a production file is at most 450 lines ──────────────────────

/// `n` lines of production code.
fn filler(n: usize) -> String {
    (1..=n)
        .map(|i| format!("pub fn generated_{i}() -> u32 {{ {i} }}\n"))
        .collect()
}

/// Past the cap.
#[test]
fn test_a_production_file_past_the_cap_is_rejected() {
    let t = tree(&[("long.rs", &filler(460))]);
    let f = findings(&t, Rule::FileTooLong);
    assert_eq!(f.len(), 1, "the oversized file must be reported: {f:?}");
}

/// Under it.
#[test]
fn test_a_production_file_under_the_cap_is_accepted() {
    let t = tree(&[("short.rs", &filler(100))]);
    assert!(findings(&t, Rule::FileTooLong).is_empty());
}

/// Bulk inside an inline test module is test code, so the file is short.
#[test]
fn test_bulk_inside_an_inline_test_module_is_not_production() {
    let body = format!(
        "pub fn small() -> u32 {{ 1 }}\n\n#[cfg(test)]\nmod tests {{\n{}}}\n",
        filler(460)
    );
    let t = tree(&[("mostly_tests.rs", &body)]);
    assert!(findings(&t, Rule::FileTooLong).is_empty());
}

/// `#[cfg(test)] mod helper;` is a **file** declaration, not an inline module.
/// Everything below it is production, and a scan that stops there reads a
/// thousand-line file as a handful.
#[test]
fn test_production_below_a_test_module_declaration_is_counted() {
    let body = format!("#[cfg(test)]\nmod helper;\n\n{}", filler(460));
    let t = tree(&[("below_decl.rs", &body)]);
    let f = findings(&t, Rule::FileTooLong);
    assert_eq!(f.len(), 1, "the bulk below the declaration counts: {f:?}");
}

/// And the two together: a test module in the middle, production on both sides,
/// where a first-`#[cfg(test)]` boundary loses the second half.
#[test]
fn test_production_on_both_sides_of_a_test_module_is_counted() {
    let body = format!(
        "{}\n#[cfg(test)]\nmod tests {{\n    #[test]\n    fn t() {{}}\n}}\n\n{}",
        filler(230),
        filler(240)
    );
    let t = tree(&[("both_sides.rs", &body)]);
    let f = findings(&t, Rule::FileTooLong);
    assert_eq!(f.len(), 1, "both halves count: {f:?}");
}

/// A `build.rs` under `src` is an ordinary module that happens to share the name. Read
/// as a build script it would be hidden from every rule at once, which is the
/// direction that costs coverage rather than reporting it.
#[test]
fn test_a_module_named_build_rs_under_src_is_not_a_build_script() {
    let t = tree(&[(
        "build.rs",
        "pub fn f(v: Option<u32>) -> u32 {\n    v.unwrap()\n}\n",
    )]);
    let f = findings(&t, Rule::NoUnwrap);
    assert_eq!(f.len(), 1, "a module under `src/` is production: {f:?}");
}

// ── a codegen SSOT table entry no call site reads ──────────────────────────

const SSOT_MSG: &str = "crates/3-codegen/axle_codegen_lowering/src/error/msg/invariants.rs";
const SSOT_LABELS: &str = "crates/3-codegen/axle_codegen_lowering/src/labels/allocation.rs";
const SSOT_CONSUMER: &str = "crates/3-codegen/axle_codegen_lowering/src/lower.rs";

/// A message read by nothing outside the table — its only mention is the
/// self-test beside it, and a self-test is not a call site. The sibling the
/// consumer names stays live, so the rule reports the orphan and not the table.
#[test]
fn test_dead_ssot_entry_a_message_only_a_self_test_reads_is_rejected() {
    let t = tree_at(&[
        (
            SSOT_MSG,
            "//! Message table.\n\n\
             pub const REACHED: &str = \"reached codegen\";\n\
             pub const ABANDONED: &str = \"abandoned\";\n\n\
             #[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    \
             fn test_abandoned_has_its_text() {\n        assert_eq!(ABANDONED, \"abandoned\");\n    }\n}\n",
        ),
        (
            SSOT_CONSUMER,
            "use crate::error::msg;\n\npub fn emit() -> &'static str {\n    msg::REACHED\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::DeadSsotEntry);
    assert_eq!(f.len(), 1, "exactly the orphan is reported: {f:?}");
    assert_eq!(f[0].0, SSOT_MSG);
}

/// The same question for the label table: a label a sibling pairing in the
/// table itself names is still read by nothing that emits.
#[test]
fn test_dead_ssot_entry_a_label_only_the_table_names_is_rejected() {
    let t = tree_at(&[
        (
            SSOT_LABELS,
            "//! Label table.\n\n\
             pub const LL_EMITTED: &str = \"emitted.block\";\n\
             pub const LL_ABANDONED: &str = \"abandoned.block\";\n",
        ),
        (
            SSOT_CONSUMER,
            "pub fn name() -> &'static str {\n    crate::labels::LL_EMITTED\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::DeadSsotEntry);
    assert_eq!(f.len(), 1, "exactly the orphan is reported: {f:?}");
    assert_eq!(f[0].0, SSOT_LABELS);
}

/// Every entry is named outside the table, so nothing is reported. This is the
/// accept half: a rule that reported here would report the whole table.
#[test]
fn test_dead_ssot_entry_a_named_message_is_accepted() {
    let t = tree_at(&[
        (
            SSOT_MSG,
            "//! Message table.\n\npub const REACHED: &str = \"reached codegen\";\n",
        ),
        (
            SSOT_CONSUMER,
            "use crate::error::msg;\n\npub fn emit() -> &'static str {\n    msg::REACHED\n}\n",
        ),
    ]);
    assert!(findings(&t, Rule::DeadSsotEntry).is_empty());
}

/// A `#[cfg(test)]` label is not a table entry at all — it exists only under
/// the test harness, so the rule must not ask whether an emission reads it.
#[test]
fn test_dead_ssot_entry_a_test_only_label_is_not_a_table_entry() {
    let t = tree_at(&[
        (
            SSOT_LABELS,
            "//! Label table.\n\n\
             pub const LL_LIVE: &str = \"live\";\n\
             #[cfg(test)]\npub const LL_TEST_ONLY: &str = \"t\";\n",
        ),
        (
            SSOT_CONSUMER,
            "pub fn name() -> &'static str {\n    crate::labels::LL_LIVE\n}\n",
        ),
    ]);
    assert!(findings(&t, Rule::DeadSsotEntry).is_empty());
}

// ── the runtime's modules import one way ───────────────────────────────────

const RUNTIME_SRC: &str = "crates/4-runtime/axle_runtime/src";

/// The fixture path of a runtime source file.
fn runtime_file(name: &str) -> String {
    format!("{RUNTIME_SRC}/{name}")
}

/// What the cycle rule says about a runtime tree, judged against `listed`
/// rather than the crate's own list: `(file, line, found)` per finding.
fn cycle_findings(t: &TempDir, listed: &'static [ListedPair]) -> Vec<(String, usize, String)> {
    let corpus = Corpus::collect(t.path());
    assert!(
        corpus.unparsed.is_empty(),
        "the fixture must parse: {:?}",
        corpus.unparsed
    );
    let mut report = Report::default();
    RuntimeModuleCycle::listing(listed).run(&corpus, &mut report);
    report
        .of(Rule::RuntimeModuleCycle)
        .into_iter()
        .map(|f| {
            (
                f.file.to_string_lossy().replace('\\', "/"),
                f.line,
                f.found.clone(),
            )
        })
        .collect()
}

/// A runtime of two modules, `a` and `b`, with the given bodies.
fn two_modules(a: &str, b: &str) -> TempDir {
    tree_at(&[
        (&runtime_file("lib.rs"), "mod a;\nmod b;\n"),
        (&runtime_file("a.rs"), a),
        (&runtime_file("b.rs"), b),
    ])
}

const A_ONLY_NAMES_B: &str = "use crate::b::Thing;\npub fn from_a() -> Thing {\n    Thing\n}\n";
const B_NAMES_A_BACK: &str = "pub struct Thing;\npub fn from_b() {\n    crate::a::from_a();\n}\n";

/// Two modules that name each other and are not on the list: the return edge
/// the rule exists to refuse, reported at the place `a` names `b`.
#[test]
fn test_runtime_module_cycle_an_unlisted_mutual_pair_is_rejected() {
    let t = two_modules(A_ONLY_NAMES_B, B_NAMES_A_BACK);
    let f = cycle_findings(&t, &[]);
    assert_eq!(f.len(), 1, "the pair must be reported once: {f:?}");
    assert_eq!(f[0].0, runtime_file("a.rs"));
    assert_eq!(f[0].1, 1, "at the `use` that names `b`: {f:?}");
    assert!(f[0].2.contains("`a` and `b`"), "{f:?}");
}

/// A listed pair is debt that exists: the same graph answers clean once the row
/// is there.
#[test]
fn test_runtime_module_cycle_a_listed_pair_is_accepted() {
    let t = two_modules(A_ONLY_NAMES_B, B_NAMES_A_BACK);
    let listed = &[ListedPair {
        first: "a",
        second: "b",
        reason: "fixture",
    }];
    assert!(cycle_findings(&t, listed).is_empty());
}

/// The list only shrinks: a row nothing names any more is reported, so a removed
/// edge cannot stay behind as a licence for its return.
#[test]
fn test_runtime_module_cycle_a_stale_row_is_rejected() {
    let t = two_modules(A_ONLY_NAMES_B, "pub struct Thing;\n");
    let listed = &[ListedPair {
        first: "a",
        second: "b",
        reason: "fixture",
    }];
    let f = cycle_findings(&t, listed);
    assert_eq!(f.len(), 1, "the stale row must be reported: {f:?}");
    assert!(f[0].2.contains("listed but no code names"), "{f:?}");
}

/// One direction is the layering the rule protects, not a cycle.
#[test]
fn test_runtime_module_cycle_a_one_way_import_is_accepted() {
    let t = two_modules(A_ONLY_NAMES_B, "pub struct Thing;\n");
    assert!(cycle_findings(&t, &[]).is_empty());
}

/// The back edge written inside `#[cfg(test)]` is a test's, not the module's.
#[test]
fn test_runtime_module_cycle_an_edge_in_test_code_is_not_an_edge() {
    let t = two_modules(
        A_ONLY_NAMES_B,
        "pub struct Thing;\n#[cfg(test)]\nmod tests {\n    use crate::a::from_a;\n}\n",
    );
    assert!(cycle_findings(&t, &[]).is_empty());
}

/// A file counts for the module that owns it, not for the folder it sits in:
/// two modules wired to files under one folder by `#[path]` are still two.
#[test]
fn test_runtime_module_cycle_a_path_wired_module_owns_its_file() {
    let t = tree_at(&[
        (
            &runtime_file("lib.rs"),
            "#[path = \"grp/one.rs\"]\nmod a;\n#[path = \"grp/two.rs\"]\nmod b;\n",
        ),
        (&runtime_file("grp/one.rs"), A_ONLY_NAMES_B),
        (&runtime_file("grp/two.rs"), B_NAMES_A_BACK),
    ]);
    let f = cycle_findings(&t, &[]);
    assert_eq!(f.len(), 1, "the pair across the two files: {f:?}");
}

/// A `mod leaf;` written inside an inline `mod inner { … }` is looked for under
/// `inner/`, and its file sits one `super` deeper per enclosing block: three
/// steps climb from `a::inner::leaf` to the root, so its `super::super::super::b`
/// is the edge to `b`. Read against the declaring file's folder, the file would
/// be unreached; read one level short, the chain would be a step inside `a`.
#[test]
fn test_runtime_module_cycle_a_module_inside_an_inline_block_resolves_and_counts_its_depth() {
    let leaf = runtime_file("a/inner/leaf.rs");
    let t = tree_at(&[
        (&runtime_file("lib.rs"), "mod a;\nmod b;\n"),
        (&runtime_file("a.rs"), "mod inner {\n    mod leaf;\n}\n"),
        (
            &leaf,
            "pub fn from_leaf() {\n    super::super::super::b::from_b();\n}\n",
        ),
        (&runtime_file("b.rs"), B_NAMES_A_BACK),
    ]);
    let f = cycle_findings(&t, &[]);
    assert_eq!(f.len(), 1, "the pair, and no unreached file: {f:?}");
    assert_eq!(f[0].0, leaf, "at the chain that names `b`: {f:?}");
    assert_eq!(f[0].1, 2, "{f:?}");
    assert!(f[0].2.contains("`a` and `b`"), "{f:?}");
}

/// A `#[path]` inside an inline block is relative to the folder the block names
/// under the declaring module's own folder, not to the declaring file's folder.
#[test]
fn test_runtime_module_cycle_a_path_inside_an_inline_block_resolves_under_the_block() {
    let leaf = runtime_file("a/inner/other.rs");
    let t = tree_at(&[
        (&runtime_file("lib.rs"), "mod a;\nmod b;\n"),
        (
            &runtime_file("a.rs"),
            "mod inner {\n    #[path = \"other.rs\"]\n    mod leaf;\n}\n",
        ),
        (&leaf, "pub fn from_leaf() {\n    crate::b::from_b();\n}\n"),
        (&runtime_file("b.rs"), B_NAMES_A_BACK),
    ]);
    let f = cycle_findings(&t, &[]);
    assert_eq!(f.len(), 1, "the pair, and no unreached file: {f:?}");
    assert_eq!(f[0].0, leaf, "{f:?}");
    assert!(f[0].2.contains("`a` and `b`"), "{f:?}");
}

/// A `use` group split across lines names each of its heads, and a path inside
/// a macro body is a mention like any other.
#[test]
fn test_runtime_module_cycle_group_and_macro_mentions_are_edges() {
    let t = tree_at(&[
        (&runtime_file("lib.rs"), "mod a;\nmod b;\nmod c;\n"),
        (
            &runtime_file("a.rs"),
            "use crate::{\n    b::Thing,\n    c::Other,\n};\n",
        ),
        (
            &runtime_file("b.rs"),
            "pub struct Thing;\npub fn from_b() {\n    println!(\"{}\", crate::a::x());\n}\n",
        ),
        (
            &runtime_file("c.rs"),
            "pub struct Other;\npub fn from_c() {\n    crate::a::x();\n}\n",
        ),
    ]);
    let f = cycle_findings(&t, &[]);
    assert_eq!(
        f.len(),
        2,
        "`a`/`b` through the macro, `a`/`c` direct: {f:?}"
    );
}

/// A file the module tree does not reach has its imports unread, so it is
/// reported rather than skipped.
#[test]
fn test_runtime_module_cycle_an_unreached_file_is_rejected() {
    let t = tree_at(&[
        (&runtime_file("lib.rs"), "mod a;\nmod b;\n"),
        (&runtime_file("a.rs"), A_ONLY_NAMES_B),
        (&runtime_file("b.rs"), "pub struct Thing;\n"),
        (&runtime_file("orphan.rs"), "pub fn lost() {}\n"),
    ]);
    let f = cycle_findings(&t, &[]);
    assert_eq!(f.len(), 1, "only the orphan: {f:?}");
    assert_eq!(f[0].0, runtime_file("orphan.rs"));
}

/// A tree with no runtime crate root has nothing for the rule to read, and says
/// so rather than answering clean.
#[test]
fn test_runtime_module_cycle_a_missing_crate_root_is_reported() {
    let t = tree_at(&[(&runtime_file("a.rs"), "pub fn lost() {}\n")]);
    let f = cycle_findings(&t, &[]);
    assert_eq!(f.len(), 1, "the unread crate must be reported: {f:?}");
    assert!(f[0].2.contains("not read"), "{f:?}");
}

/// A name the crate root re-exports is the module it comes from: `crate::Thing`
/// reads `b` as surely as `crate::b::Thing` does, so the pair is still mutual.
#[test]
fn test_runtime_module_cycle_a_root_reexport_is_an_edge() {
    let t = tree_at(&[
        (
            &runtime_file("lib.rs"),
            "mod a;\nmod b;\npub use b::Thing;\n",
        ),
        (
            &runtime_file("a.rs"),
            "use crate::Thing;\npub fn from_a() -> Thing {\n    Thing\n}\n",
        ),
        (&runtime_file("b.rs"), B_NAMES_A_BACK),
    ]);
    let f = cycle_findings(&t, &[]);
    assert_eq!(f.len(), 1, "the pair through the re-export: {f:?}");
    assert!(f[0].2.contains("`a` and `b`"), "{f:?}");
}

/// A root glob brings up names the graph cannot attribute to a module, so the
/// rule says it read less than the crate instead of answering clean.
#[test]
fn test_runtime_module_cycle_a_root_glob_is_reported() {
    let t = tree_at(&[
        (&runtime_file("lib.rs"), "mod a;\nmod b;\npub use b::*;\n"),
        (&runtime_file("a.rs"), "pub fn from_a() {}\n"),
        (&runtime_file("b.rs"), "pub struct Thing;\n"),
    ]);
    let f = cycle_findings(&t, &[]);
    assert_eq!(f.len(), 1, "the glob must be reported: {f:?}");
    assert!(f[0].2.contains("`b::*`"), "{f:?}");
}

// ── the HIR's modules read downward ────────────────────────────────────────

const HIR_SRC: &str = "crates/0-base/axle_hir/src";

/// The fixture path of an `axle_hir` source file.
fn hir_file(name: &str) -> String {
    format!("{HIR_SRC}/{name}")
}

/// Two layers: `low` under `high`.
const TWO_LAYERS: &[Layer] = &[
    Layer {
        holds: "the vocabulary",
        modules: &["low"],
    },
    Layer {
        holds: "the tree",
        modules: &["high"],
    },
];

/// One layer holding both modules.
const ONE_LAYER: &[Layer] = &[Layer {
    holds: "the tree",
    modules: &["low", "high"],
}];

/// What the direction rule says about an `axle_hir` tree, judged against the
/// fixture's own layers: `(file, line, found)` per finding.
fn direction_findings(t: &TempDir, layers: &'static [Layer]) -> Vec<(String, usize, String)> {
    let corpus = Corpus::collect(t.path());
    assert!(
        corpus.unparsed.is_empty(),
        "the fixture must parse: {:?}",
        corpus.unparsed
    );
    let mut report = Report::default();
    HirModuleDirection::judging(layers).run(&corpus, &mut report);
    report
        .of(Rule::HirModuleDirection)
        .into_iter()
        .map(|f| {
            (
                f.file.to_string_lossy().replace('\\', "/"),
                f.line,
                f.found.clone(),
            )
        })
        .collect()
}

/// An `axle_hir` of two modules, `low` and `high`, with the given bodies.
fn low_and_high(low: &str, high: &str) -> TempDir {
    tree_at(&[
        (&hir_file("lib.rs"), "mod high;\nmod low;\n"),
        (&hir_file("low.rs"), low),
        (&hir_file("high.rs"), high),
    ])
}

const LOW_ALONE: &str = "pub struct Word;\n";
const LOW_READS_HIGH: &str =
    "use crate::high::Node;\npub struct Word;\npub fn of(node: &Node) -> Word {\n    Word\n}\n";
const HIGH_ALONE: &str = "pub struct Node;\n";
const HIGH_READS_LOW: &str = "use crate::low::Word;\npub struct Node {\n    pub word: Word,\n}\n";

/// The read the rule exists to refuse: the lower module names the upper one,
/// reported at the `use` that does it.
#[test]
fn test_hir_module_direction_a_climb_is_rejected() {
    let t = low_and_high(LOW_READS_HIGH, HIGH_ALONE);
    let f = direction_findings(&t, TWO_LAYERS);
    assert_eq!(f.len(), 1, "the climb must be reported once: {f:?}");
    assert_eq!(f[0].0, hir_file("low.rs"));
    assert_eq!(f[0].1, 1, "at the `use` that names `high`: {f:?}");
    assert!(f[0].2.contains("`low` reads `high`"), "{f:?}");
}

/// Reading down is the layering itself.
#[test]
fn test_hir_module_direction_a_downward_read_is_accepted() {
    let t = low_and_high(LOW_ALONE, HIGH_READS_LOW);
    assert!(direction_findings(&t, TWO_LAYERS).is_empty());
}

/// Modules of one layer are one subject and may name each other.
#[test]
fn test_hir_module_direction_two_modules_of_one_layer_may_name_each_other() {
    let t = low_and_high(LOW_READS_HIGH, HIGH_READS_LOW);
    assert!(direction_findings(&t, ONE_LAYER).is_empty());
}

/// The crate root's re-exports are the spelling most of the crate uses:
/// `crate::Tree`, the root's re-export of `high::Node`, climbs to `high` exactly
/// as `crate::high::Node` does.
#[test]
fn test_hir_module_direction_a_climb_through_a_root_reexport_is_rejected() {
    let t = tree_at(&[
        (
            &hir_file("lib.rs"),
            "mod high;\nmod low;\npub use high::{Node as Tree, Other};\n",
        ),
        (
            &hir_file("low.rs"),
            "pub struct Word;\npub fn of(node: &crate::Tree) -> Word {\n    Word\n}\n",
        ),
        (
            &hir_file("high.rs"),
            "pub struct Node;\npub struct Other;\n",
        ),
    ]);
    let f = direction_findings(&t, TWO_LAYERS);
    assert_eq!(f.len(), 1, "the climb through the rename: {f:?}");
    assert_eq!(f[0].1, 2, "at the path that names it: {f:?}");
    assert!(f[0].2.contains("`low` reads `high`"), "{f:?}");
}

/// A test may build the tree to exercise the vocabulary: the climb written
/// under `#[cfg(test)]` is the test's.
#[test]
fn test_hir_module_direction_a_climb_in_test_code_is_not_a_climb() {
    let t = low_and_high(
        "pub struct Word;\n#[cfg(test)]\nmod tests {\n    use crate::high::Node;\n}\n",
        HIGH_ALONE,
    );
    assert!(direction_findings(&t, TWO_LAYERS).is_empty());
}

/// A module the table does not name could read anything; its missing row is
/// the finding.
#[test]
fn test_hir_module_direction_a_module_without_a_layer_is_reported() {
    let t = tree_at(&[
        (&hir_file("lib.rs"), "mod high;\nmod low;\nmod stray;\n"),
        (&hir_file("low.rs"), LOW_ALONE),
        (&hir_file("high.rs"), HIGH_READS_LOW),
        (&hir_file("stray.rs"), "pub fn lost() {}\n"),
    ]);
    let f = direction_findings(&t, TWO_LAYERS);
    assert_eq!(f.len(), 1, "the unranked module must be reported: {f:?}");
    assert!(f[0].2.contains("`stray` has no layer"), "{f:?}");
}

/// A layer row for a module that left the crate judges nothing.
#[test]
fn test_hir_module_direction_a_layer_naming_no_module_is_reported() {
    let t = tree_at(&[
        (&hir_file("lib.rs"), "mod low;\nmod other;\n"),
        (&hir_file("low.rs"), LOW_ALONE),
        (&hir_file("other.rs"), "pub fn here() {}\n"),
    ]);
    const LAYERS: &[Layer] = &[
        Layer {
            holds: "the vocabulary",
            modules: &["low", "other"],
        },
        Layer {
            holds: "the tree",
            modules: &["high"],
        },
    ];
    let f = direction_findings(&t, LAYERS);
    assert_eq!(f.len(), 1, "the row without a module: {f:?}");
    assert!(f[0].2.contains("declares no such module"), "{f:?}");
}

/// Without the crate root there is no module tree to rank: the rule says so
/// rather than answering clean.
#[test]
fn test_hir_module_direction_a_missing_crate_root_is_reported() {
    let t = tree_at(&[(&hir_file("low.rs"), LOW_ALONE)]);
    let f = direction_findings(&t, TWO_LAYERS);
    assert_eq!(f.len(), 1, "the unread crate must be reported: {f:?}");
    assert!(f[0].2.contains("not read"), "{f:?}");
}

// ── the runtime-attribute table's claims about bodies ─────────────────────

/// The attribute table, with one row written by the fixture.
const TABLE: &str =
    "crates/3-codegen/axle_codegen_lowering/src/optimization/attrs/runtime_attrs/catalogue.rs";

/// The ABI constants a row draws its symbol from.
const SYMBOLS: &str = "crates/0-base/axle_common/src/abi/symbol.rs";

/// The module several of the same *names* are declared in with the Axle-side
/// spelling: the collision a name-keyed reader would fall into.
const AXLE_NAMES: &str = "crates/0-base/axle_common/src/abi/fn_name.rs";

/// The crate whose bodies the rows describe.
const RUNTIME_BODY: &str = "crates/4-runtime/axle_runtime/src/lib.rs";

/// The `use` the table resolves its rows' symbols through: without it the
/// qualifier `sym` is not a module and no row would resolve.
const TABLE_HEAD: &str = "use axle_common::abi::symbol as sym;\n\n";

/// A table holding exactly `row`, with the symbol constant the row names.
fn attribute_tree(row: &str, symbol: &str, runtime: &str) -> TempDir {
    let table = format!(
        "{TABLE_HEAD}pub(super) const CATALOG: &[(&str, RuntimeAttrSet)] = &[\n{row}\n];\n"
    );
    let symbols = format!("pub const THE_SYMBOL: &str = \"{symbol}\";\n");
    tree_at(&[
        (TABLE, &table),
        (SYMBOLS, &symbols),
        (RUNTIME_BODY, runtime),
    ])
}

/// A table over a symbol whose *name* is declared twice with different values —
/// the shape `fn_name::THROW` / `symbol::THROW` has. The row names `sym`, so it
/// must read `symbol.rs`'s value and not the other module's.
#[test]
fn test_runtime_attr_claim_reads_the_symbol_through_its_alias() {
    let table = format!(
        "{TABLE_HEAD}pub(super) const CATALOG: &[(&str, RuntimeAttrSet)] = &[\n    (\n        sym::CLASHED,\n        RuntimeAttrSet {{\n            nounwind: true,\n            memory: MemoryEffect::None,\n            ..STUB\n        }},\n    ),\n];\n"
    );
    let t = tree_at(&[
        (TABLE, &table),
        (SYMBOLS, "pub const CLASHED: &str = \"the_symbol\";\n"),
        (AXLE_NAMES, "pub const CLASHED: &str = \"the_axle_name\";\n"),
        (
            RUNTIME_BODY,
            "static CACHE: i64 = 0;\n\n#[no_mangle]\npub extern \"C\" fn the_symbol() -> i64 {\n    CACHE\n}\n",
        ),
    ]);
    let f = findings(&t, Rule::RuntimeAttrClaim);
    assert_eq!(
        f.len(),
        1,
        "the row must resolve through `sym` to `the_symbol` and find its body: {f:?}"
    );
}

/// A row whose symbol expression names nothing the corpus declares is reported,
/// not skipped: a claim no reader can hold to a body is the finding.
#[test]
fn test_runtime_attr_claim_an_unresolvable_symbol_is_reported() {
    let t = attribute_tree(
        "    (\n        sym::NO_SUCH_SYMBOL,\n        RuntimeAttrSet {\n            nounwind: true,\n            ..STUB\n        },\n    ),",
        "the_symbol",
        "#[no_mangle]\npub extern \"C\" fn the_symbol() {}\n",
    );
    let f = findings(&t, Rule::RuntimeAttrClaim);
    assert_eq!(f.len(), 1, "an unreadable row must be reported: {f:?}");
}

/// A `willreturn` row whose body calls a value it was handed is rejected: the
/// attribute promises the call comes back, and a callback need not.
#[test]
fn test_runtime_attr_claim_willreturn_over_a_callback_is_rejected() {
    let t = attribute_tree(
        "    (\n        sym::THE_SYMBOL,\n        RuntimeAttrSet {\n            nounwind: true,\n            willreturn: true,\n            ..STUB\n        },\n    ),",
        "the_symbol",
        "#[no_mangle]\npub extern \"C\" fn the_symbol() {\n    drain();\n}\n\nfn drain() {\n    let dtor: extern \"C\" fn(*mut u8) = core::ptr::null;\n    dtor(core::ptr::null_mut());\n}\n",
    );
    let f = findings(&t, Rule::RuntimeAttrClaim);
    assert_eq!(f.len(), 1, "the row must be rejected: {f:?}");
    assert_eq!(f[0].0, TABLE);
}

/// The same body without the claim is accepted: the rule is about the column,
/// not about the call.
#[test]
fn test_runtime_attr_claim_a_callback_without_the_claim_is_accepted() {
    let t = attribute_tree(
        "    (\n        sym::THE_SYMBOL,\n        RuntimeAttrSet {\n            nounwind: true,\n            ..STUB\n        },\n    ),",
        "the_symbol",
        "#[no_mangle]\npub extern \"C\" fn the_symbol() {\n    drain();\n}\n\nfn drain() {\n    let dtor: extern \"C\" fn(*mut u8) = core::ptr::null;\n    dtor(core::ptr::null_mut());\n}\n",
    );
    assert!(
        findings(&t, Rule::RuntimeAttrClaim).is_empty(),
        "a row that withholds the claim says nothing the body denies"
    );
}

/// A `memory(none)` row whose body names a static is rejected: a static is
/// memory the call touches, however private it is.
#[test]
fn test_runtime_attr_claim_memory_none_over_a_static_is_rejected() {
    let t = attribute_tree(
        "    (\n        sym::THE_SYMBOL,\n        RuntimeAttrSet {\n            nounwind: true,\n            memory: MemoryEffect::None,\n            ..STUB\n        },\n    ),",
        "the_symbol",
        "static CACHE: i64 = 0;\n\n#[no_mangle]\npub extern \"C\" fn the_symbol() -> i64 {\n    CACHE\n}\n",
    );
    let f = findings(&t, Rule::RuntimeAttrClaim);
    assert_eq!(f.len(), 1, "the row must be rejected: {f:?}");
}

/// The same claim over a body that reads no static is accepted — the pure
/// transform the column exists for.
#[test]
fn test_runtime_attr_claim_memory_none_over_a_pure_body_is_accepted() {
    let t = attribute_tree(
        "    (\n        sym::THE_SYMBOL,\n        RuntimeAttrSet {\n            nounwind: true,\n            memory: MemoryEffect::None,\n            ..STUB\n        },\n    ),",
        "the_symbol",
        "#[no_mangle]\npub extern \"C\" fn the_symbol(d: i64) -> i64 {\n    d + 1\n}\n",
    );
    assert!(
        findings(&t, Rule::RuntimeAttrClaim).is_empty(),
        "a body that touches no memory supports the claim"
    );
}

// ── the rule table is not a hand-kept copy that fell behind ───────────────

/// `Rule::ALL` exists so the CLI enumerates rather than carrying a hand-kept
/// copy that can fall behind the enum. This is what holds it: a pass whose rule
/// no `ALL` entry names cannot be asked for by `--only`, and a rule added to
/// the enum without a row here is one nothing can select.
#[test]
fn test_every_registered_pass_is_listed_in_rule_all() {
    let listed: Vec<Rule> = Rule::ALL.to_vec();
    let missing: Vec<&'static str> = axle_internal_lint::passes::all()
        .iter()
        .map(|pass| pass.rule())
        .filter(|rule| !listed.contains(rule))
        .map(Rule::key)
        .collect();
    assert!(
        missing.is_empty(),
        "these rules no `Rule::ALL` entry names, so `--only` cannot reach them: {missing:?}"
    );
}

// ── the `int_to_ptr` sites ─────────────────────────────────────────────────

/// A codegen file rebuilding a pointer from an integer, off the allow-list.
#[test]
fn test_int_to_ptr_sites_a_new_codegen_site_is_rejected() {
    let t = tree_at(&[(
        &cg("loops/range/body.rs"),
        r#"
pub fn cell(cg: &mut Cg, raw: u64) -> Result<u32, E> {
    let p = cg.ir().int_to_ptr(raw, cg.pointer_type(), "cell")?;
    Ok(cg.tag(p))
}
"#,
    )]);
    let f = findings(&t, Rule::IntToPtrSites);
    assert_eq!(f.len(), 1, "the new site must be reported: {f:?}");
}

/// The kernel's raw builder behind the door is the same reconstruction, and a
/// new file exercising it is the same finding.
#[test]
fn test_int_to_ptr_sites_a_new_kernel_build_call_is_rejected() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen_llvm_kernel/src/builder/brand_new.rs",
        r#"
impl FnBuilder<'_> {
    pub fn rebuild(&self, raw: Int) -> Result<Pointer, IrError> {
        self.emit(|b| b.build_int_to_ptr(raw.llvm(), self.pointer_type().llvm(), "p"))
    }
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::IntToPtrSites).len(), 1);
}

/// The allow-listed doors keep their call — the frontier `Abi64` decode and the
/// kernel's own emitter, where the `i64` is real.
#[test]
fn test_int_to_ptr_sites_the_doors_are_accepted() {
    let t = tree_at(&[
        (
            "crates/3-codegen/axle_codegen_llvm_kernel/src/builder/operators/abi64.rs",
            r#"
impl FnBuilder<'_> {
    fn decode(&self, raw: Int) -> Result<Pointer, IrError> {
        self.emit(|b| b.build_int_to_ptr(raw.llvm(), self.pointer_type().llvm(), "d"))
    }
}
"#,
        ),
        (
            &cg("concurrency/await_op.rs"),
            r#"
pub fn box_ptr(cg: &mut Cg, raw: IntValue) -> Result<u32, E> {
    Ok(cg.ir().int_to_ptr(raw, ptr_ty, "await")?)
}
"#,
        ),
    ]);
    assert!(
        findings(&t, Rule::IntToPtrSites).is_empty(),
        "the door files hold the call on purpose"
    );
}

/// A name in prose — a comment or a diagnostic's advice — is not a call, and a
/// differently-named method is a different call.
#[test]
fn test_int_to_ptr_sites_a_mention_and_another_method_are_accepted() {
    let t = tree_at(&[(
        &cg("mem/index.rs"),
        r#"
/// Never rebuild the address here — `int_to_ptr` is the provenance loss.
pub fn advice() -> &'static str {
    // `cg.ir().int_to_ptr(raw, ty, "p")` is what this replaced.
    "fold the offset instead of calling int_to_ptr("
}

pub fn elem(cg: &mut Cg, i: u64) -> Result<u32, E> {
    Ok(cg.ir().element_addr(i)?)
}
"#,
    )]);
    assert!(findings(&t, Rule::IntToPtrSites).is_empty());
}

/// A call inside a `#[cfg(test)]` module is the fixture asserting on the door,
/// not a site the back end reaches — in a file that is not itself allow-listed,
/// so the exclusion is what is under test.
#[test]
fn test_int_to_ptr_sites_a_call_in_a_test_module_is_accepted() {
    let t = tree_at(&[(
        &cg("loops/range/body.rs"),
        r#"
pub fn lower(cg: &mut Cg) -> Result<u32, E> {
    Ok(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn t() {
        let p = cg.ir().int_to_ptr(raw, ty, "x").unwrap();
        assert_eq!(p, expected);
    }
}
"#,
    )]);
    assert!(findings(&t, Rule::IntToPtrSites).is_empty());
}

// ── the handle-slot list sweeps every classified variant ───────────────────

const SLOT_CLASSIFIER_PATH: &str = "crates/0-base/axle_hir_core/src/ty/classify/storage.rs";
const SLOT_LIST_PATH: &str =
    "crates/3-codegen/axle_codegen_lowering/src/concurrency/contract_tests.rs";

/// A classifier naming five variants across its arms, or-patterns included.
const SLOT_CLASSIFIER: &str = r#"
impl HirType {
    pub fn is_handle_portable(&self) -> bool {
        match self {
            HirType::I32 | HirType::Bool => true,
            HirType::Array { .. } => true,
            HirType::Vec { .. } | HirType::Error => false,
        }
    }
}
"#;

/// A list holding one row per variant of [`SLOT_CLASSIFIER`].
const SLOT_LIST_COMPLETE: &str = r#"
fn every_hir_type_variant(user: TypeId) -> Vec<(&'static str, HirType)> {
    vec![
        ("I32", HirType::I32),
        ("Bool", HirType::Bool),
        (
            "Array",
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: 4,
            },
        ),
        (
            "Vec",
            HirType::Vec {
                elem: Box::new(HirType::F32),
                lanes: 4,
            },
        ),
        ("Error", HirType::Error),
    ]
}
"#;

/// The same list with the `Error` row forgotten: the shape the gap has.
const SLOT_LIST_FORGOTTEN: &str = r#"
fn every_hir_type_variant(user: TypeId) -> Vec<(&'static str, HirType)> {
    vec![
        ("I32", HirType::I32),
        ("Bool", HirType::Bool),
        ("Array", HirType::Array { elem: Box::new(HirType::I32), size: 4 }),
        ("Vec", HirType::Vec { elem: Box::new(HirType::F32), lanes: 4 }),
    ]
}
"#;

/// A forgotten row hidden by a duplicate: the count still matches.
const SLOT_LIST_DUPLICATED: &str = r#"
fn every_hir_type_variant(user: TypeId) -> Vec<(&'static str, HirType)> {
    vec![
        ("I32", HirType::I32),
        ("Bool", HirType::Bool),
        ("Array", HirType::Array { elem: Box::new(HirType::I32), size: 4 }),
        ("Vec", HirType::Vec { elem: Box::new(HirType::F32), lanes: 4 }),
        ("Bool again", HirType::Bool),
    ]
}
"#;

/// A row for a variant the classifier does not name.
const SLOT_LIST_STALE: &str = r#"
fn every_hir_type_variant(user: TypeId) -> Vec<(&'static str, HirType)> {
    vec![
        ("I32", HirType::I32),
        ("Bool", HirType::Bool),
        ("Array", HirType::Array { elem: Box::new(HirType::I32), size: 4 }),
        ("Vec", HirType::Vec { elem: Box::new(HirType::F32), lanes: 4 }),
        ("Error", HirType::Error),
        ("Gone", HirType::Gone),
    ]
}
"#;

/// The text of every finding of a rule over a tree.
fn found_texts(dir: &TempDir, rule: Rule) -> Vec<String> {
    let mut cfg = Config::new(dir.path());
    cfg.only = vec![rule];
    run(&cfg)
        .report
        .of(rule)
        .into_iter()
        .map(|f| f.found.clone())
        .collect()
}

#[test]
fn test_handle_slot_list_matching_the_classifier_is_accepted() {
    let t = tree_at(&[
        (SLOT_CLASSIFIER_PATH, SLOT_CLASSIFIER),
        (SLOT_LIST_PATH, SLOT_LIST_COMPLETE),
    ]);
    assert!(findings(&t, Rule::HandleSlotListArity).is_empty());
}

/// The gap itself: every other guard stays green over a forgotten row.
#[test]
fn test_handle_slot_list_missing_a_classified_variant_is_rejected() {
    let t = tree_at(&[
        (SLOT_CLASSIFIER_PATH, SLOT_CLASSIFIER),
        (SLOT_LIST_PATH, SLOT_LIST_FORGOTTEN),
    ]);
    let found = found_texts(&t, Rule::HandleSlotListArity);
    assert_eq!(
        found.len(),
        1,
        "the forgotten row must be reported: {found:?}"
    );
    assert!(
        found[0].contains("missing Error"),
        "the report must name the variant: {found:?}"
    );
}

/// Equal counts prove nothing: the sets are compared, not the lengths alone.
#[test]
fn test_handle_slot_list_with_a_duplicate_hiding_a_gap_is_rejected() {
    let t = tree_at(&[
        (SLOT_CLASSIFIER_PATH, SLOT_CLASSIFIER),
        (SLOT_LIST_PATH, SLOT_LIST_DUPLICATED),
    ]);
    let found = found_texts(&t, Rule::HandleSlotListArity);
    assert_eq!(found.len(), 1, "the hidden gap must be reported: {found:?}");
    assert!(found[0].contains("missing Error"), "{found:?}");
}

#[test]
fn test_handle_slot_list_row_for_an_unclassified_variant_is_rejected() {
    let t = tree_at(&[
        (SLOT_CLASSIFIER_PATH, SLOT_CLASSIFIER),
        (SLOT_LIST_PATH, SLOT_LIST_STALE),
    ]);
    let found = found_texts(&t, Rule::HandleSlotListArity);
    assert_eq!(found.len(), 1, "the stale row must be reported: {found:?}");
    assert!(found[0].contains("not classified Gone"), "{found:?}");
}

/// A side that cannot be read is a refusal, never a pass.
#[test]
fn test_handle_slot_list_without_its_classifier_is_refused() {
    let t = tree_at(&[(SLOT_LIST_PATH, SLOT_LIST_COMPLETE)]);
    assert_eq!(findings(&t, Rule::HandleSlotListArity).len(), 1);
}

#[test]
fn test_handle_slot_list_without_its_list_is_refused() {
    let t = tree_at(&[(SLOT_CLASSIFIER_PATH, SLOT_CLASSIFIER)]);
    assert_eq!(findings(&t, Rule::HandleSlotListArity).len(), 1);
}

/// A refusal points at the file where the missing side is expected, never at a
/// function name standing in a path field.
#[test]
fn test_handle_slot_refusal_points_at_the_expected_file() {
    let t = tree_at(&[(SLOT_LIST_PATH, SLOT_LIST_COMPLETE)]);
    let f = findings(&t, Rule::HandleSlotListArity);
    assert_eq!(f, vec![(SLOT_CLASSIFIER_PATH.to_string(), 0)]);

    let t = tree_at(&[(SLOT_CLASSIFIER_PATH, SLOT_CLASSIFIER)]);
    let f = findings(&t, Rule::HandleSlotListArity);
    assert_eq!(f, vec![(SLOT_LIST_PATH.to_string(), 0)]);
}

/// A second function of the same name, here a test double beside the real
/// classifier, would otherwise be skipped silently in favour of the first.
#[test]
fn test_handle_slot_classifier_declared_twice_is_refused() {
    let doubled = format!(
        "{SLOT_CLASSIFIER}\nimpl HirType {{\n    fn is_handle_portable(&self) -> bool {{\n        match self {{\n            HirType::I32 => true,\n        }}\n    }}\n}}\n"
    );
    let t = tree_at(&[
        (SLOT_CLASSIFIER_PATH, &doubled),
        (SLOT_LIST_PATH, SLOT_LIST_COMPLETE),
    ]);
    let found = found_texts(&t, Rule::HandleSlotListArity);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("more than once"), "{found:?}");
}

#[test]
fn test_handle_slot_list_declared_twice_is_refused() {
    let t = tree_at(&[
        (SLOT_CLASSIFIER_PATH, SLOT_CLASSIFIER),
        (SLOT_LIST_PATH, SLOT_LIST_COMPLETE),
        (
            "crates/3-codegen/axle_codegen_lowering/src/concurrency/other_tests.rs",
            SLOT_LIST_FORGOTTEN,
        ),
    ]);
    let found = found_texts(&t, Rule::HandleSlotListArity);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("more than once"), "{found:?}");
}

/// The rule reads the repository's own classifier and list, not only the
/// miniatures above: a reshaped function would be refused here.
#[test]
fn test_handle_slot_list_reads_the_real_classifier_and_list() {
    let t = tree_at(&[
        (
            SLOT_CLASSIFIER_PATH,
            include_str!("../../../0-base/axle_hir_core/src/ty/classify/storage.rs"),
        ),
        (
            SLOT_LIST_PATH,
            include_str!(
                "../../../3-codegen/axle_codegen_lowering/src/concurrency/contract_tests.rs"
            ),
        ),
    ]);
    assert!(findings(&t, Rule::HandleSlotListArity).is_empty());
}

// ── a question about an HIR shape is a method of the HIR ───────────────────

/// Two functions the rule counts, with a lifetime, a module path and an inline
/// module between them and the plain spelling.
const TWO_SHAPE_QUESTIONS: &str = r#"
pub(super) fn sole<'a>(block: &'a axle_hir::stmt::HirBlock) -> Option<&'a HirExpr> { None }
mod inner {
    fn same(a: &HirExpr, b: &HirType) -> bool { true }
}
"#;

/// Everything the rule leaves alone: a method, a rewrite, a function that knows
/// more than the node, one that answers nothing, and a test helper.
const NO_SHAPE_QUESTION: &str = r#"
impl Pass { fn reads(e: &HirExpr) -> bool { true } }
fn rewrite(e: &mut HirExpr) -> bool { true }
fn owned(program: &HirProgram, ty: &HirType) -> bool { true }
fn named(e: &HirExpr, local: LocalId) -> bool { true }
fn visit(e: &HirExpr) {}
fn fresh() -> bool { true }
#[cfg(test)]
mod tests { fn is_call(e: &HirExpr) -> bool { true } }
"#;

/// The findings of the rule over `source`, held to `functions`.
fn shape_findings(source: &str, ceilings: &'static [Ceiling]) -> Vec<String> {
    let t = tree(&[("lib.rs", source)]);
    let corpus = Corpus::collect(t.path());
    assert!(corpus.unparsed.is_empty(), "{:?}", corpus.unparsed);

    let mut report = Report::default();
    HirShapeFreeFnInSema::judging(ceilings).run(&corpus, &mut report);
    let found = report.of(Rule::HirShapeFreeFnInSema);
    found.into_iter().map(|f| f.found.clone()).collect()
}

const NONE_ALLOWED: &[Ceiling] = &[Ceiling {
    crate_name: "axle_sema",
    functions: 0,
}];

const TWO_ALLOWED: &[Ceiling] = &[Ceiling {
    crate_name: "axle_sema",
    functions: 2,
}];

#[test]
fn test_hir_shape_free_fn_a_new_question_is_rejected() {
    let found = shape_findings(TWO_SHAPE_QUESTIONS, NONE_ALLOWED);
    assert_eq!(found.len(), 1, "one finding for the crate: {found:?}");
    assert!(
        found[0].contains("holds 2") && found[0].contains("above"),
        "{found:?}"
    );
}

#[test]
fn test_hir_shape_free_fn_the_ceiling_is_accepted() {
    assert!(shape_findings(TWO_SHAPE_QUESTIONS, TWO_ALLOWED).is_empty());
}

/// A question moved to the HIR takes its place in the ceiling with it.
#[test]
fn test_hir_shape_free_fn_a_stale_ceiling_is_rejected() {
    let found = shape_findings(NO_SHAPE_QUESTION, TWO_ALLOWED);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].contains("holds 0") && found[0].contains("below"),
        "{found:?}"
    );
}

#[test]
fn test_hir_shape_free_fn_leaves_alone_what_knows_more_than_the_node() {
    assert!(shape_findings(NO_SHAPE_QUESTION, NONE_ALLOWED).is_empty());
}
