//! Multi-crate (workspace) sema tests — cross-crate `use` / qualified
//! calls, `pub` visibility enforcement, and collision-freedom between
//! crates that declare the same bare name.

use axle_hir::CrateId;

use axle_lexer::tokenize;
use axle_parser::parse;

use crate::{analyze_workspace, AnalyzeOptions, CrateInput, ErrorCode};

fn crate_input(id: u32, name: &str, deps: &[(&str, u32)], src: &str) -> CrateInput {
    let tokens = tokenize(src).expect("lex");
    let program = parse(tokens).expect("parse");
    // The crate that declares dependencies is the entry bin in these
    // fixtures; a leaf lib declares none.
    let is_root = !deps.is_empty();
    CrateInput {
        id: CrateId::new(id),
        name: name.to_string(),
        deps: deps
            .iter()
            .map(|(a, c)| (a.to_string(), CrateId::new(*c)))
            .collect(),
        is_root,
        program,
    }
}

fn analyze(crates: Vec<CrateInput>) -> Result<crate::HirProgram, Vec<crate::SemanticError>> {
    analyze_workspace(
        &crates,
        AnalyzeOptions::with_stdlib(super::stdlib_metadata()).with_require_main(false),
    )
}

#[test]
fn test_workspace_cross_crate_use_resolves() {
    // `app` imports `triple` from dependency `mathx` and calls it.
    let lib = crate_input(
        0,
        "mathx",
        &[],
        "pub fn triple(x : i32) : i32 { return x * 3; }\n",
    );
    let app = crate_input(
        1,
        "app",
        &[("mathx", 0)],
        "use mathx::triple;\nfn run() : i32 { return triple(7); }\n",
    );
    let hir = analyze(vec![lib, app]).expect("workspace should analyze");
    // Both crates' functions live in the one merged program.
    assert!(hir.functions.iter().any(|f| f.name == "triple"));
    assert!(hir.functions.iter().any(|f| f.name == "run"));
}

/// A `pub exception` is a type a dependent crate can name, like a `pub class`.
/// The export table is keyed by `type_decl_name`, and an `exception` must be
/// keyed there too: otherwise `use lib::ConfigError` resolves to nothing, and
/// the failure reads as a name the dependent crate cannot see rather than as
/// anything that reports itself.
#[test]
fn test_workspace_cross_crate_exception_is_exported() {
    let lib = crate_input(
        0,
        "libx",
        &[],
        // Self-rooted: this fixture's stdlib metadata carries no `Exception`,
        // and what is under test is the export of the name, not the hierarchy.
        "pub exception Exception {}
pub exception ConfigError : Exception {}
",
    );
    let app = crate_input(
        1,
        "app",
        &[("libx", 0)],
        "use libx::ConfigError;
fn run() : void ! ConfigError { }
",
    );
    let hir = analyze(vec![lib, app]).expect("workspace should analyze");
    assert!(
        hir.types
            .iter()
            .any(|(_, d)| matches!(d, axle_hir::HirTypeDef::Exception { name, .. } if name == "ConfigError")),
        "the dependency's exception must reach the merged program"
    );
}

#[test]
fn test_workspace_cross_crate_qualified_call_resolves() {
    // The qualified form `mathx::triple(..)` resolves without a `use`.
    let lib = crate_input(
        0,
        "mathx",
        &[],
        "pub fn triple(x : i32) : i32 { return x * 3; }\n",
    );
    let app = crate_input(
        1,
        "app",
        &[("mathx", 0)],
        "fn run() : i32 { return mathx::triple(7); }\n",
    );
    analyze(vec![lib, app]).expect("qualified cross-crate call should analyze");
}

#[test]
fn test_workspace_two_crates_same_fn_name_coexist() {
    // Two independent libs each declare `add`; `app` depends on both and
    // calls each via its qualified path — no collision.
    let a = crate_input(
        0,
        "a",
        &[],
        "pub fn add(x : i32, y : i32) : i32 { return x + y; }\n",
    );
    let b = crate_input(
        1,
        "b",
        &[],
        "pub fn add(x : i32, y : i32) : i32 { return x - y; }\n",
    );
    let app = crate_input(
        2,
        "app",
        &[("a", 0), ("b", 1)],
        "fn run() : i32 { return a::add(4, 1) + b::add(4, 1); }\n",
    );
    let hir = analyze(vec![a, b, app]).expect("same-named items across crates must coexist");
    // Two distinct `add` functions survive into the merged program.
    let adds = hir.functions.iter().filter(|f| f.name == "add").count();
    assert_eq!(adds, 2, "each crate keeps its own `add`");
}

#[test]
fn test_workspace_non_pub_item_is_rejected() {
    // `secret` is not `pub`, so `app` cannot import it (E0028).
    let lib = crate_input(0, "mathx", &[], "fn secret() : i32 { return 42; }\n");
    let app = crate_input(
        1,
        "app",
        &[("mathx", 0)],
        "use mathx::secret;\nfn run() : i32 { return secret(); }\n",
    );
    let errs = analyze(vec![lib, app]).expect_err("importing a private item must fail");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0028),
        "expected E0028 (item not public), got {:?}",
        errs.iter().map(|e| e.code).collect::<Vec<_>>()
    );
}

#[test]
fn test_workspace_missing_cross_crate_item_is_rejected() {
    // `mathx` exposes no `nope` item (E0036).
    let lib = crate_input(
        0,
        "mathx",
        &[],
        "pub fn triple(x : i32) : i32 { return x * 3; }\n",
    );
    let app = crate_input(
        1,
        "app",
        &[("mathx", 0)],
        "use mathx::nope;\nfn run() : i32 { return 0; }\n",
    );
    let errs = analyze(vec![lib, app]).expect_err("importing a missing item must fail");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0036),
        "expected E0036 (item not found), got {:?}",
        errs.iter().map(|e| e.code).collect::<Vec<_>>()
    );
}

#[test]
fn test_workspace_intra_crate_pub_global_is_not_flagged() {
    // A `pub const` used *within* its own crate is legal and needs no
    // import to be so. `mathx` declares `pub const SCALE` and reads it
    // internally; `app` calls a fn and never names the global.
    let lib = crate_input(
        0,
        "mathx",
        &[],
        "pub const SCALE : i32 = 3;\npub fn triple(x : i32) : i32 { return x * SCALE; }\n",
    );
    let app = crate_input(
        1,
        "app",
        &[("mathx", 0)],
        "use mathx::triple;\nfn run() : i32 { return triple(7); }\n",
    );
    let hir = analyze(vec![lib, app]).expect("an intra-crate pub const must not error");
    assert!(hir.functions.iter().any(|f| f.name == "triple"));
}

#[test]
fn test_workspace_cross_crate_global_import_binds_the_dependencys_slot() {
    // A library publishes a constant and a dependent reads it. The two
    // crates lower into one program, so the global already had a slot; what
    // was missing was the export entry that lets a `use` find it. Without
    // this, every library that wanted to publish a constant had to wrap it
    // in a class of static accessors.
    let lib = crate_input(0, "mathx", &[], "pub const SCALE : i32 = 3;\n");
    let app = crate_input(
        1,
        "app",
        &[("mathx", 0)],
        "use mathx::SCALE;\nfn run() : i32 { return SCALE; }\n",
    );
    let hir = analyze(vec![lib, app]).expect("a cross-crate global import resolves");
    assert!(hir.functions.iter().any(|f| f.name == "run"));
}

#[test]
fn test_workspace_cross_crate_private_global_import_is_rejected() {
    // The export is what `pub` grants: a global without it is private to
    // its crate, and reads as private (E0028) rather than as absent —
    // which is the difference between "you may not" and "it is not there".
    let lib = crate_input(0, "mathx", &[], "const SCALE : i32 = 3;\n");
    let app = crate_input(
        1,
        "app",
        &[("mathx", 0)],
        "use mathx::SCALE;\nfn run() : i32 { return SCALE; }\n",
    );
    let errs = analyze(vec![lib, app]).expect_err("a private global stays private");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0028),
        "expected E0028 (not public), got {:?}",
        errs.iter().map(|e| e.code).collect::<Vec<_>>()
    );
}

/// A `pub static` on a `pub exception` rides with it into a dependent crate,
/// exactly as the same field on a `pub class` does.
///
/// The two spell one class body, so the export walk reads the body rather than
/// one of the two nodes: keyed on the class variant alone, an exception's
/// statics were registered in the dependency's own program with real slots and
/// simply never published, which is a constant readable only by the crate that
/// declares it and no diagnostic saying so.
#[test]
fn test_workspace_cross_crate_exception_static_is_exported() {
    let lib = crate_input(
        0,
        "libx",
        &[],
        "pub exception Exception {}
pub exception ConfigError : Exception {
    pub static CODE : i32 = 7;
}
",
    );
    let app = crate_input(
        1,
        "app",
        &[("libx", 0)],
        "use libx::ConfigError;
fn run() : i32 { return ConfigError::CODE; }
",
    );
    let hir = analyze(vec![lib, app]).expect("an exception's pub static must be readable");
    assert!(
        hir.functions.iter().any(|f| f.name == "run"),
        "the dependent's function must survive into the merged program"
    );
}
