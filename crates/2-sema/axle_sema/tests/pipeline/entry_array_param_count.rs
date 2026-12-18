//! An array parameter's element count at entry, from what every caller passes:
//! the length source of an access through the parameter reads that constant
//! when all the sites agree on it, and stays on the header read otherwise.
//!
//! Each fixture keeps the callee out of its callers (inlining off), so the
//! access under test sits in a function that only learns the count from its
//! call sites. The negative cases are twins the pass must refuse: a site with
//! another count, a site whose buffer it cannot name, a callee that copies the
//! parameter into a local and re-binds that. A twin that granted would remove a guard in front of a real
//! out-of-bounds read.

use axle_hir_core::verdict::HirLenSource;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};

use axle_sema::Transform;

use super::analyze_code_without_transforms;

/// The count every agreeing caller below passes.
const PASSED_COUNT: u64 = 8;

fn lowered(source: &str) -> HirProgram {
    analyze_code_without_transforms(
        source,
        &[
            Transform::InlineTrivial,
            Transform::Dce,
            Transform::AutoVectorize,
        ],
    )
    .expect("the fixture lowers without a diagnostic")
}

/// The length sources of every indexed read in `function`, in walk order.
fn len_sources_in(program: &HirProgram, function: &str) -> Vec<HirLenSource> {
    struct Reads(Vec<HirLenSource>);

    impl HirVisit for Reads {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Index(index) = &expr.kind {
                self.0.push(index.len_source);
            }
            walk_hir_expr(self, expr);
        }
    }

    let f = program
        .functions
        .iter()
        .find(|f| f.name == function)
        .expect("the fixture declares the function");
    let mut reads = Reads(Vec::new());
    walk_hir_function(&mut reads, f);
    reads.0
}

const PICK: &str = r#"
fn pick(a : i64[], i : i64) : i64 {
    return a[i & 7];
}
"#;

fn with_main(callee: &str, main_body: &str) -> String {
    format!("{callee}\nfn main() : i32 {{\n{main_body}\n}}\n")
}

#[test]
fn test_entry_count_every_site_passes_the_same_count_reads_a_constant() {
    let source = with_main(
        PICK,
        "let a = new i64[8];\n let b = new i64[8];\n return (pick(a, 1) + pick(b, 2)) as i32;",
    );
    assert_eq!(
        len_sources_in(&lowered(&source), "pick"),
        vec![HirLenSource::Const(PASSED_COUNT)]
    );
}

#[test]
fn test_entry_count_flows_down_a_chain_of_calls() {
    let source = with_main(
        &format!("{PICK}\nfn mid(a : i64[]) : i64 {{ return pick(a, 3) + pick(a, 4); }}\n"),
        "let a = new i64[8];\n return mid(a) as i32;",
    );
    assert_eq!(
        len_sources_in(&lowered(&source), "pick"),
        vec![HirLenSource::Const(PASSED_COUNT)]
    );
}

#[test]
fn test_entry_count_sites_that_disagree_keep_the_header() {
    let source = with_main(
        PICK,
        "let a = new i64[8];\n let b = new i64[16];\n return (pick(a, 1) + pick(b, 2)) as i32;",
    );
    assert_eq!(
        len_sources_in(&lowered(&source), "pick"),
        vec![HirLenSource::Header]
    );
}

#[test]
fn test_entry_count_a_site_with_an_unnamed_buffer_keeps_the_header() {
    let source = with_main(
        &format!("{PICK}\nfn make() : i64[] {{ return new i64[8]; }}\n"),
        "let a = new i64[8];\n return (pick(a, 1) + pick(make(), 2)) as i32;",
    );
    assert_eq!(
        len_sources_in(&lowered(&source), "pick"),
        vec![HirLenSource::Header]
    );
}

/// A parameter cannot be re-assigned (E0004), so the callee that wants another
/// buffer copies it into a local first: the access then goes through the local,
/// which carries no declared count, and the parameter's grant is never read for it.
#[test]
fn test_entry_count_a_copy_the_callee_rebinds_keeps_the_header() {
    let source = with_main(
        r#"
fn pick(a : i64[], i : i64) : i64 {
    var left = a;
    left = new i64[2];
    return left[i & 1];
}
"#,
        "let a = new i64[8];\n return pick(a, 1) as i32;",
    );
    assert_eq!(
        len_sources_in(&lowered(&source), "pick"),
        vec![HirLenSource::Header]
    );
}
