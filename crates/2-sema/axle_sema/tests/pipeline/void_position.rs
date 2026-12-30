//! `void` says that a function hands nothing back. Anything that holds a value refuses
//! it, once, wherever it is written.

use super::analyze_code;
use crate::error::ErrorCode;

fn codes(source: &str) -> Vec<ErrorCode> {
    match analyze_code(source) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.iter().map(|e| e.code).collect(),
    }
}

/// Each declaration followed by an empty `main`.
fn codes_of_declaration(declaration: &str) -> Vec<ErrorCode> {
    codes(&format!("{declaration}\nfn main() : i32 {{ return 0; }}"))
}

#[test]
fn test_void_where_a_value_is_held_is_refused_once() {
    let declarations = [
        "fn f(x : void) : i32 { return 1; }",
        "fn f(x : void[]) : i32 { return 1; }",
        "fn f(x : void[3]) : i32 { return 1; }",
        "fn f(x : void | null) : i32 { return 1; }",
        "fn f(x : (void, i32)) : i32 { return 1; }",
        "fn f(x : (void) => i32) : i32 { return 1; }",
        "fn f(x : Shared<void>) : i32 { return 1; }",
        "fn f() : void | null { return null; }",
        "struct P { x : void; }",
        "class P { pub x : void; }",
        "trait T { fn m(self, x : void) : i32; }",
        "extern \"C\" fn q(x : void) : i32;",
        "class C { pub fn m(self, x : void) : i32 { return 1; } }",
        "type Nothing = void;",
    ];
    for declaration in declarations {
        let found = codes_of_declaration(declaration);
        assert_eq!(found, vec![ErrorCode::E0001], "{declaration}: {found:?}");
    }
}

#[test]
fn test_void_local_or_element_is_refused_once() {
    let bodies = [
        "let x : void;",
        "let a = new void[3];",
        "let g = (x : void) => 1;",
    ];
    for body in bodies {
        let found = codes(&format!("fn main() : i32 {{ {body} return 0; }}"));
        assert_eq!(found, vec![ErrorCode::E0001], "{body}: {found:?}");
    }
}

/// A call to a function whose parameter was refused is not reported again.
#[test]
fn test_void_parameter_is_not_reported_again_at_the_call() {
    let found = codes(
        "fn f(x : void) : i32 { return 1; }
         fn main() : i32 { return f(4); }",
    );
    assert_eq!(found, vec![ErrorCode::E0001], "{found:?}");
}

#[test]
fn test_void_as_a_result_is_accepted() {
    let declarations = [
        "fn f() : void { }",
        "fn run(g : () => void) : void { g(); }",
        "fn work() : void { }\nfn go() : void { let t : Future<void> = spawn work(); await t; }",
        "trait T { fn m(self) : void; }",
        "extern \"C\" fn q() : void;",
    ];
    for declaration in declarations {
        let found = codes_of_declaration(declaration);
        assert!(found.is_empty(), "{declaration}: {found:?}");
    }
}
