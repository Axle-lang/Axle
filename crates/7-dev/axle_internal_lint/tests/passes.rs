//! A pass is tested or it is decoration.
//!
//! Every pass is run against source it **must reject** and source it **must
//! accept**. The pair is the only thing that separates "this pass found
//! nothing" from "this pass looks for nothing" — the failure that let
//! the raw-builder gate report OK over sixty-eight violations, and that left
//! `check_layers.sh` accepting a dependency edge climbing three layers.
//!
//! The source is a **string literal**, and the tree is built in a temporary
//! directory. A fixture committed under `crates/` would be read by this
//! repository's own gates, so a file written to be wrong would fail rules it
//! was never addressed to — the reason `axle_doccheck` does the same, and the
//! reason the shell suite needed two hundred committed files to say what these
//! say in a `&str`.

use std::fs;

use axle_internal_lint::report::Rule;
use axle_internal_lint::{run, Config};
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
        write_manifest(dir.path(), rel);
    }
    dir
}

/// The `Cargo.toml` that makes `crates/<layer>/<crate>` a workspace crate.
///
/// The corpus reads the manifest to tell a member from `crates/axle_fuzz`,
/// which carries its own one level up. A fixture without one is a tree the
/// corpus declines — which is what `findings`' non-vacuity assertion caught
/// as soon as that rule applies, rather than a suite quietly passing over
/// nothing.
fn write_manifest(root: &std::path::Path, rel: &str) {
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
/// and `.unwrap()` does not sit beside the receiver on any one of them. This is
/// the exact failure that kept the raw-builder gate green over sixty-eight
/// violations, asked of the rule it would hit here.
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
use axle_hir::TypeId;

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
use axle_hir::TypeId;

pub fn resolved(index: u32) -> TypeId {
    TypeId::new(index)
}
"#,
    )]);
    assert!(findings(&t, Rule::NoTypeIdZero).is_empty());
}

#[test]
fn test_static_call_with_a_prepended_self_is_rejected() {
    let t = tree(&[(
        "hir_builder/expr/calls.rs",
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
    let t = tree(&[(
        "hir_builder/expr/calls.rs",
        r#"
pub fn prepend(args: &mut Vec<u32>, first: u32) {
    args.insert(0, first);
}
"#,
    )]);
    assert!(findings(&t, Rule::StaticFnSelfArg).is_empty());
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
/// language-agnostic and cannot reach `labels.rs`, so a file-local `const` is
/// exactly what its own gate's message asks for.
#[test]
fn test_label_named_by_a_const_is_accepted() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen_kernel/src/builder/arith.rs",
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
        "crates/3-codegen/axle_codegen_kernel/src/builder/prefetch.rs",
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
use axle_hir::{FpMode, HirFunction, HirType};

pub fn restates_a_default() -> HirFunction {
    HirFunction {
        may_throw: false,
        effective_return_type: HirType::Unit,
        ..Default::default()
    }
}

pub fn states_real_facts(symbol: String, fp: FpMode) -> HirFunction {
    HirFunction {
        link_name: Some(symbol),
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
use axle_codegen_kernel::{CondBranch, CondBranchLabels};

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
        "crates/3-codegen/axle_codegen_kernel/src/cond_branch/two_way.rs",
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
use axle_codegen_kernel::opaque_ptr_type;

pub fn from_carrier(cg: &Cg) -> PointerType<'_> {
    cg.opaque_ptr_type()
}

pub fn from_context(ctx: &Context) -> PointerType<'_> {
    opaque_ptr_type(ctx)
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
use axle_codegen_kernel::{IntWrapFlags, LlvmTypeIdentity, SsaIdentity};

pub fn key(ty: BasicTypeEnum) -> LlvmTypeId {
    ty.llvm_type_id()
}

pub fn inc(cg: &Cg, i: IntValue, one: IntValue) -> Result<IntValue, E> {
    Ok(cg.ir().int_add_flags(i, one, IntWrapFlags::NSW_NUW, "inc")?)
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
        &cg("concurrency/thunk.rs"),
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
        &cg("concurrency/thunk.rs"),
        r#"
use axle_codegen_kernel::{SynthFn, SynthFnPlan};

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
        "crates/3-codegen/axle_codegen/src/hir_codegen/functions/declare.rs",
        r#"
pub fn declare(cg: &mut Cg) -> FunctionValue {
    cg.mcg.module.add_function(llvm_name, fn_ty, linkage)
}
"#,
    )]);
    assert!(findings(&t, Rule::SynthFnOutsideRegion).is_empty());
}

/// A folder over its ceiling is reported, with both numbers, so the reader
/// sees whether it is one import or a drift.
#[test]
fn test_a_folder_over_its_inkwell_ceiling_is_rejected() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen/src/hir_codegen/closures/adapter.rs",
        r#"
use inkwell::values::IntValue;
use inkwell::values::PointerValue;

pub fn f(v: inkwell::values::BasicValueEnum) -> IntValue {
    let _ = PointerValue::get_type;
    todo!()
}
"#,
    )]);
    assert_eq!(findings(&t, Rule::InkwellDoesNotGrow).len(), 1);
}

/// At the ceiling it passes: the rule is a ratchet, not a ban — the target is
/// zero, and the way there is one reduction at a time.
#[test]
fn test_a_folder_at_its_inkwell_ceiling_is_accepted() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen/src/hir_codegen/closures/adapter.rs",
        r#"
use inkwell::values::IntValue;

pub fn f() -> IntValue {
    todo!()
}
"#,
    )]);
    assert!(findings(&t, Rule::InkwellDoesNotGrow).is_empty());
}

/// Prose naming inkwell is not counted. Explaining why a wrapper exists costs
/// nothing, and taxing the explanation would buy fewer of them.
#[test]
fn test_a_comment_naming_inkwell_is_not_counted() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen/src/hir_codegen/closures/adapter.rs",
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

/// A folder with no row holds none and may hold none: a new folder starts at
/// zero rather than at whatever it happened to be written with.
#[test]
fn test_a_folder_with_no_ceiling_may_name_inkwell_at_all() {
    let t = tree_at(&[(
        "crates/3-codegen/axle_codegen/src/hir_codegen/brand_new/thing.rs",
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

const CODEGEN_SRC: &str = "crates/3-codegen/axle_codegen/src/hir_codegen/emit.rs";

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

/// The shape the shell gate could not see. rustfmt splits a long chain across
/// three lines and no line holds the dotted path, which is how sixty-eight
/// calls survived a grep written against the one-line form.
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
        "the repository breaks a CONVENTIONS invariant:\n{}",
        outcome.report.render()
    );
}

/// The two markers `axle_doccheck` uses, so the tools cannot disagree about
/// where the repository starts.
fn repo_root() -> Option<std::path::PathBuf> {
    let mut here = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    loop {
        if here.join("Cargo.toml").is_file() && here.join(".claude").is_dir() {
            return Some(here);
        }
        if !here.pop() {
            return None;
        }
    }
}
