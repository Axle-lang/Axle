//! A derived class's constructor skips the zero-fill when the base constructor it
//! calls writes every base field and it writes the rest itself, and keeps it when
//! the base constructor can reach an override or leaves a field unwritten.

use axle_hir::program::HirProgram;

use super::analyze_code;

/// Whether the constructor of `class` is stamped as writing every field.
fn constructor_is_total(program: &HirProgram, class: &str) -> bool {
    let name = format!("{class}::__ctor");
    program
        .functions
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("the fixture declares a constructor of {class}"))
        .ctor_inits_all
}

const TOTAL_BASE: &str = r#"
class Base {
    pub a : i32;
    pub b : i32;
    constructor(a : i32) { self.a = a; self.b = 2; }
}
class Derived extends Base {
    pub c : i32;
    pub d : i32;
    constructor(a : i32) { super(a); self.c = 3; self.d = 4; }
}
fn main() : i32 {
    var s : i32 = 0;
    for (i of 0..10) { let o = new Derived(i); s = s + o.a + o.c + o.d; }
    return s & 1;
}
"#;

#[test]
fn test_derived_constructor_after_a_total_base_constructor_skips_the_zero_fill() {
    let program = analyze_code(TOTAL_BASE).expect("the fixture compiles");
    assert!(constructor_is_total(&program, "Base"));
    assert!(constructor_is_total(&program, "Derived"));
}

const PARTIAL_BASE: &str = r#"
class Base {
    pub a : i32;
    pub b : i32;
    constructor(a : i32) { self.a = a; }
}
class Derived extends Base {
    pub c : i32;
    constructor(a : i32) { super(a); self.c = 3; }
}
fn main() : i32 {
    let o = new Derived(1);
    return o.a + o.c;
}
"#;

#[test]
fn test_derived_constructor_after_a_partial_base_constructor_keeps_the_zero_fill() {
    let program = analyze_code(PARTIAL_BASE).expect("the fixture compiles");
    assert!(!constructor_is_total(&program, "Base"));
    assert!(!constructor_is_total(&program, "Derived"));
}

const BASE_CALLS_A_METHOD: &str = r#"
class Base {
    pub a : i32;
    constructor(a : i32) { self.a = a; self.describe(); }
    pub fn describe(self) : void { }
}
class Derived extends Base {
    pub c : i32;
    constructor(a : i32) { super(a); self.c = 3; }
}
fn main() : i32 {
    let o = new Derived(1);
    return o.a + o.c;
}
"#;

#[test]
fn test_derived_constructor_keeps_the_zero_fill_when_the_base_calls_a_method_on_self() {
    let program = analyze_code(BASE_CALLS_A_METHOD).expect("the fixture compiles");
    assert!(!constructor_is_total(&program, "Derived"));
}
