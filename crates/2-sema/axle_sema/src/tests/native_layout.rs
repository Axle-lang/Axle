//! `native struct` / `native class` — a layout the compiler is told not to
//! touch, checked on real front-end output.
//!
//! Every fixture below is a *pair*: the declaration with the keyword and the
//! identical one without. That is the only shape that can prove anything here,
//! because the assertion is a difference — "this type was not permuted" says
//! nothing unless the same type without the keyword was.

use super::analyze_code;
use axle_hir::{HirProgram, TypeId};

/// The type named `name`, whatever kind of definition it is.
fn type_id(program: &HirProgram, name: &str) -> TypeId {
    program
        .types
        .iter()
        .find(|(_, def)| match def {
            axle_hir::HirTypeDef::Struct { name: n, .. }
            | axle_hir::HirTypeDef::Class { name: n, .. } => n == name,
            _ => false,
        })
        .map(|(id, _)| *id)
        .unwrap_or_else(|| panic!("no type `{name}` in the program"))
}

/// Whether `field_layout` gave `name` a permutation.
fn permuted(source: &str, name: &str) -> bool {
    let program = analyze_code(source).expect("the fixture compiles");
    program.field_slots.contains_key(&type_id(&program, name))
}

/// A declaration whose fields are in the worst possible order for padding:
/// narrow, wide, narrow. `{KW}` is the only difference between the two runs.
fn mixed_struct(kw: &str) -> String {
    format!(
        r#"
{kw}struct Mixed {{ a : i8; w : i64; b : i8; }}
fn use_it() : i64 {{
    let m : Mixed = Mixed {{ a: 1 as i8, w: 2, b: 3 as i8 }};
    return m.w;
}}
"#
    )
}

/// The pair the whole feature is: the same three fields, permuted without the
/// keyword and left alone with it.
#[test]
fn test_native_struct_is_not_permuted() {
    assert!(
        permuted(&mixed_struct(""), "Mixed"),
        "a plain struct in narrow/wide/narrow order is exactly what packing exists for"
    );
    assert!(
        !permuted(&mixed_struct("native "), "Mixed"),
        "`native` means the C layout, so there is nothing for the packing to decide"
    );
}

/// The same statement for a class, which carries the extra machinery (an RTTI
/// header, a constructor) that the struct path does not exercise.
#[test]
fn test_native_class_is_not_permuted() {
    const BODY: &str = r#"
{KW}class Mixed {{
    a : i8;
    w : i64;
    b : i8;
    constructor(x : i8, y : i64, z : i8) {{ self.a = x; self.w = y; self.b = z; }}
}}
fn use_it() : i64 {{
    let m : Mixed = new Mixed(1 as i8, 2, 3 as i8);
    return m.w;
}}
"#;
    let plain = BODY
        .replace("{KW}", "")
        .replace("{{", "{")
        .replace("}}", "}");
    let native = BODY
        .replace("{KW}", "native ")
        .replace("{{", "{")
        .replace("}}", "}");
    assert!(permuted(&plain, "Mixed"), "a plain class is packed");
    assert!(!permuted(&native, "Mixed"), "a `native` class is not");
}

/// A `native` parent holds no folded child. The child would be fine on its own
/// terms — it is the *parent's* offsets that the other side is walking, and
/// folding a sub-object into it moves every field after it.
#[test]
fn test_native_parent_folds_no_child() {
    const PAIR: &str = r#"
class Wrap {{ value : i64; constructor(v : i64) {{ self.value = v; }} }}
{KW}class Holder {{
    a : Wrap;
    constructor(v : i64) {{ self.a = new Wrap(v); }}
}}
fn use_it(v : i64) : i64 {{
    let h : Holder = new Holder(v);
    return h.a.value;
}}
"#;
    let src = |kw: &str| {
        PAIR.replace("{KW}", kw)
            .replace("{{", "{")
            .replace("}}", "}")
    };
    let inlined = |source: &str| {
        let program = analyze_code(source).expect("the fixture compiles");
        let id = type_id(&program, "Holder");
        crate::hir_analyses::field_inline::is_inlined(&program, id, 0)
    };
    assert!(inlined(&src("")), "the plain parent folds its child in");
    assert!(!inlined(&src("native ")), "the `native` parent does not");
}

/// And a `native` child is not folded into an ordinary parent either: the
/// sub-object would then sit at whatever offset the parent's packing gives it,
/// which is not an offset the other side computed.
#[test]
fn test_native_child_is_not_folded_into_a_plain_parent() {
    const SRC: &str = r#"
native class Wrap { value : i64; constructor(v : i64) { self.value = v; } }
class Holder {
    a : Wrap;
    constructor(v : i64) { self.a = new Wrap(v); }
}
fn use_it(v : i64) : i64 {
    let h : Holder = new Holder(v);
    return h.a.value;
}
"#;
    let program = analyze_code(SRC).expect("the fixture compiles");
    let id = type_id(&program, "Holder");
    assert!(!crate::hir_analyses::field_inline::is_inlined(
        &program, id, 0
    ));
}
