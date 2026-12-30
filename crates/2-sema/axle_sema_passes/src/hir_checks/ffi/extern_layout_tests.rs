//! `extern "C" struct` / `extern "C" class` — a layout the compiler is told
//! not to touch, checked on real front-end output.
//!
//! Every fixture below is a *pair*: the declaration with the marker and the
//! identical one without. That is the only shape that can prove anything here,
//! because the assertion is a difference — "this type was not permuted" says
//! nothing unless the same type without the marker was.

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;

use axle_hir::program::{HirProgram, HirTypeDef};

use crate::error::ErrorCode;
use crate::hir_analyses::field_inline;
use crate::tests::analyze_code;

/// The type named `name`, whatever kind of definition it is.
fn type_id(program: &HirProgram, name: &str) -> TypeId {
    program
        .types
        .iter()
        .find(|(_, def)| match def {
            HirTypeDef::Struct { name: n, .. } | HirTypeDef::Class { name: n, .. } => n == name,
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
{kw}struct Mixed {{ a : i8; pub(file) w : i64; b : i8; }}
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
fn test_extern_struct_is_not_permuted() {
    assert!(
        permuted(&mixed_struct(""), "Mixed"),
        "a plain struct in narrow/wide/narrow order is exactly what packing exists for"
    );
    assert!(
        !permuted(&mixed_struct("extern \"C\" "), "Mixed"),
        "`extern \"C\"` means the C layout, so there is nothing for the packing to decide"
    );
}

/// The same statement for a class, which carries the extra machinery (an RTTI
/// header, a constructor) that the struct path does not exercise.
#[test]
fn test_extern_class_is_not_permuted() {
    const BODY: &str = r#"
{KW}class Mixed {{
    a : i8;
    pub(file) w : i64;
    b : i8;
    Mixed(x : i8, y : i64, z : i8) {{ self.a = x; self.w = y; self.b = z; }}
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
    let external = BODY
        .replace("{KW}", "extern \"C\" ")
        .replace("{{", "{")
        .replace("}}", "}");
    assert!(permuted(&plain, "Mixed"), "a plain class is packed");
    assert!(
        !permuted(&external, "Mixed"),
        "an `extern \"C\"` class is not"
    );
}

/// An `extern "C"` parent cannot hold a class field at all, so no program
/// reaches the question "does it fold the child in".
///
/// The parent's offsets are what the other side walks, and a class field is a
/// pointer into a refcounted allocation — an address C can read and a value it
/// cannot. E0749 refuses it before layout runs. The assertion is the refusal
/// rather than the folding, because a test that built the program and then
/// checked `is_inlined` would be checking a pass over a program the compiler
/// never produces.
///
/// The plain half is the control: the identical declaration without the marker
/// compiles, and folds.
#[test]
fn test_extern_parent_refuses_a_class_field() {
    const PAIR: &str = r#"
class Wrap {{ pub(file) value : i64; Wrap(v : i64) {{ self.value = v; }} }}
{KW}class Holder {{
    pub(file) a : Wrap;
    Holder(v : i64) {{ self.a = new Wrap(v); }}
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

    let plain = analyze_code(&src("")).expect("the unmarked fixture compiles");
    let id = type_id(&plain, "Holder");
    assert!(
        field_inline::is_inlined(&plain, id, FieldIndex::new(0)),
        "the plain parent folds its child in"
    );

    let errors = analyze_code(&src("extern \"C\" ")).expect_err("the marked one does not compile");
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0749),
        "an `extern \"C\"` record with a class field earns E0749, got {errors:?}"
    );
}

/// And an `extern "C"` child is not folded into an ordinary parent either: the
/// sub-object would then sit at whatever offset the parent's packing gives it,
/// which is not an offset the other side computed.
#[test]
fn test_extern_child_is_not_folded_into_a_plain_parent() {
    const SRC: &str = r#"
extern "C" class Wrap { pub(file) value : i64; Wrap(v : i64) { self.value = v; } }
class Holder {
    pub(file) a : Wrap;
    Holder(v : i64) { self.a = new Wrap(v); }
}
fn use_it(v : i64) : i64 {
    let h : Holder = new Holder(v);
    return h.a.value;
}
"#;
    let program = analyze_code(SRC).expect("the fixture compiles");
    let id = type_id(&program, "Holder");
    assert!(!field_inline::is_inlined(&program, id, FieldIndex::new(0)));
}
