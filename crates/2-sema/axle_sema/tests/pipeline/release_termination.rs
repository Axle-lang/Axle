//! What a release may run counts against the proof that a function returns: a
//! `drop()` that spins keeps every function releasing such an object unproven,
//! whichever way it is held.

use axle_hir::program::HirProgram;

use super::{analyze_code, user_fn};

/// Whether `body` is proven to return, `Spins` having a `drop()` that never does
/// and `Quiet` having none.
fn returns(declarations: &str, body: &str) -> bool {
    let source = format!(
        "class Spins {{\n\
             pub v : i32;\n\
             Spins(v : i32) {{ self.v = v; }}\n\
             drop() {{ while (true) {{ }} }}\n\
         }}\n\
         class Quiet {{ pub v : i32; Quiet(v : i32) {{ self.v = v; }} }}\n\
         {declarations}\n\
         fn job() : void {{ {body} }}\n\
         fn main() : i32 {{ job(); return 0; }}\n"
    );
    let program: HirProgram = analyze_code(&source).expect("the fixture compiles");
    program
        .termination
        .get(&user_fn(&program, "job").id)
        .is_some_and(|proof| proof.will_return)
}

/// Whether a reference is the last one is decided at run time, so each release of
/// a handle may run the `drop()`.
#[test]
fn test_termination_counts_the_drop_behind_a_shared_handle() {
    assert!(!returns(
        "",
        "let held : Shared<Spins> = share new Spins(1);"
    ));
    assert!(returns(
        "",
        "let held : Shared<Quiet> = share new Quiet(1);"
    ));
}

#[test]
fn test_termination_counts_the_drop_behind_an_array_of_handles() {
    assert!(!returns("", "let held = new Shared<Spins>[2];"));
    assert!(returns("", "let held = new Shared<Quiet>[2];"));
}

/// Whichever payload the enum holds: an object, the slots of an array, a handle.
#[test]
fn test_termination_counts_the_drops_a_dying_enum_runs() {
    let object = "enum Held { Empty, Of(Spins) }";
    let slots = "enum Held { Empty, Of(Spins[]) }";
    let handle = "enum Held { Empty, Of(Shared<Spins>) }";
    let numbers = "enum Held { Empty, Of(i64[]) }";

    assert!(!returns(object, "let h : Held = Held::Of(new Spins(1));"));
    assert!(!returns(slots, "let h : Held = Held::Of(new Spins[2]);"));
    assert!(!returns(
        handle,
        "let h : Held = Held::Of(share new Spins(1));"
    ));
    assert!(returns(numbers, "let h : Held = Held::Of(new i64[2]);"));
}
