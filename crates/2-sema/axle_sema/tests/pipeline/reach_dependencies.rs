//! Which bodies a build of several crates judges, read off two-crate programs
//! the real front end produced.
//!
//! The crate being built is judged whole. A dependency is judged where the
//! entry or the built crate reaches it, and the rest of it is dropped before
//! the checks. Each test holds one side of that line with a function that is
//! wrong: whether its error is reported says whether it was judged.

use axle_hir::program::HirProgram;
use axle_hir_core::ids::CrateId;
use axle_hir_core::verdict::Reach;
use axle_lexer::tokenize;
use axle_parser::parse;

use axle_sema::{analyze_workspace, AnalyzeOptions, CrateInput, UnreachedBodies};

use super::stdlib_metadata;
use crate::error::SemanticError;

const DEPENDENCY: CrateId = CrateId::new(0);
const BUILT: CrateId = CrateId::new(1);

/// The code of a function whose declared `i32` is never returned.
const MISSING_RETURN: &str = "E0009";

/// A dependency with one sound function and one that returns nothing.
const LIBRARY: &str = "pub fn sound() : i32 { return 1; }
pub fn broken() : i32 { let k : i32 = 1; }
";

fn crate_of(id: CrateId, name: &str, deps: &[(&str, CrateId)], source: &str) -> CrateInput {
    let tokens = tokenize(source).expect("the fixture lexes");
    CrateInput {
        id,
        name: name.to_string(),
        deps: deps
            .iter()
            .map(|(alias, target)| (alias.to_string(), *target))
            .collect(),
        is_root: id == BUILT,
        program: parse(tokens).expect("the fixture parses"),
    }
}

/// Analyse `library` and the `app` that depends on it.
fn analyze(
    library: &str,
    app: &str,
    bodies: UnreachedBodies,
) -> Result<HirProgram, Vec<SemanticError>> {
    let crates = [
        crate_of(DEPENDENCY, "dep", &[], library),
        crate_of(BUILT, "app", &[("dep", DEPENDENCY)], app),
    ];
    analyze_workspace(
        &crates,
        AnalyzeOptions::with_stdlib(stdlib_metadata()).with_unreached_bodies(bodies),
    )
}

fn codes(errors: &[SemanticError]) -> Vec<String> {
    errors.iter().map(|e| e.code.to_string()).collect()
}

fn reach_of(program: &HirProgram, name: &str) -> Reach {
    program
        .functions
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("the fixture declares `{name}`"))
        .reach
}

#[test]
fn test_dependency_function_nothing_reaches_is_dropped_unjudged() {
    let program = analyze(
        LIBRARY,
        "use dep::sound;\nfn main() : i32 { return sound(); }\n",
        UnreachedBodies::Dropped,
    )
    .expect("the wrong function is one the program never reaches");

    assert_eq!(reach_of(&program, "sound"), Reach::Reached);
    assert_eq!(reach_of(&program, "broken"), Reach::Unreached);
}

#[test]
fn test_dependency_function_the_entry_reaches_is_judged() {
    let errors = analyze(
        LIBRARY,
        "use dep::broken;\nfn main() : i32 { return broken(); }\n",
        UnreachedBodies::Dropped,
    )
    .expect_err("the program runs the wrong function");

    assert!(codes(&errors).contains(&MISSING_RETURN.to_string()));
}

/// A function of the built crate is judged whether or not anything calls it.
#[test]
fn test_built_crate_function_nothing_calls_is_still_judged() {
    let errors = analyze(
        LIBRARY,
        "use dep::sound;
fn orphan() : i32 { let k : i32 = 2; }
fn main() : i32 { return sound(); }
",
        UnreachedBodies::Dropped,
    )
    .expect_err("an uncalled function of the built crate is still refused");

    assert!(codes(&errors).contains(&MISSING_RETURN.to_string()));
}

/// The built crate's functions are roots of the first verdict: what one of
/// them calls is judged, even when the entry never runs the caller.
#[test]
fn test_dependency_function_only_an_uncalled_built_function_calls_is_judged() {
    let errors = analyze(
        LIBRARY,
        "use dep::{sound, broken};
fn orphan() : i32 { return broken(); }
fn main() : i32 { return sound(); }
",
        UnreachedBodies::Dropped,
    )
    .expect_err("the built crate names the wrong function");

    assert!(codes(&errors).contains(&MISSING_RETURN.to_string()));
}

/// The twin: the same chain with nothing wrong compiles, and the second
/// verdict drops both ends of it, since the entry runs neither.
#[test]
fn test_chain_only_an_uncalled_built_function_reaches_is_dropped_after_the_checks() {
    let program = analyze(
        "pub fn sound() : i32 { return 1; }\npub fn spare() : i32 { return 3; }\n",
        "use dep::{sound, spare};
fn orphan() : i32 { return spare(); }
fn main() : i32 { return sound(); }
",
        UnreachedBodies::Dropped,
    )
    .expect("nothing is wrong");

    assert_eq!(reach_of(&program, "orphan"), Reach::Unreached);
    assert_eq!(reach_of(&program, "spare"), Reach::Unreached);
    assert_eq!(reach_of(&program, "sound"), Reach::Reached);
}

/// A build that keeps every body judges every body: this is what checks a
/// dependency whole.
#[test]
fn test_kept_bodies_judge_a_dependency_function_nothing_reaches() {
    let errors = analyze(
        LIBRARY,
        "use dep::sound;\nfn main() : i32 { return sound(); }\n",
        UnreachedBodies::Kept,
    )
    .expect_err("with every body kept, the unreached function is judged");

    assert!(codes(&errors).contains(&MISSING_RETURN.to_string()));
}

/// A dependency's destructor is reached through the type of a value, with no
/// call to it written: the first verdict must keep it for the checks and the
/// transforms that place the release.
#[test]
fn test_dependency_destructor_of_a_constructed_class_is_kept_before_the_checks() {
    let program = analyze(
        "pub class Handle {
    pub(crate) fd : i32;
    constructor(fd : i32) { self.fd = fd; }
    drop() { self.fd = 0; }
}
pub class Spare {
    pub(crate) fd : i32;
    constructor(fd : i32) { self.fd = fd; }
    drop() { self.fd = 0; }
}
",
        "use dep::Handle;
fn main() : i32 {
    let h = new Handle(3);
    return 0;
}
",
        UnreachedBodies::Dropped,
    )
    .expect("the program compiles");

    let destructor_reach = |class: &str| {
        let class_id = program
            .types
            .iter()
            .find(|(_, def)| def.name() == class)
            .map(|(id, _)| *id)
            .unwrap_or_else(|| panic!("the fixture declares `{class}`"));
        program
            .functions
            .iter()
            .find(|f| f.kind.destructor_class() == Some(class_id))
            .unwrap_or_else(|| panic!("`{class}` has a destructor"))
            .reach
    };
    assert_eq!(destructor_reach("Handle"), Reach::Reached);
    assert_eq!(destructor_reach("Spare"), Reach::Unreached);
}
