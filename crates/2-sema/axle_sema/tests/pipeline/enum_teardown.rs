//! What an enum releases when a value of it dies, read off a program the real
//! front end produced: the shape stamped per payload.

use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::{ArrayElementCleanup, ReleaseShape};

use axle_hir::program::{HirProgram, HirTypeDef};

use super::analyze_code;

/// The program declaring a class `Quiet`, `declarations` and nothing else.
fn analyzed(declarations: &str) -> HirProgram {
    analyze_code(&format!(
        "class Quiet {{ pub v : i32; Quiet(v : i32) {{ self.v = v; }} }}\n{declarations}"
    ))
    .expect("the fixture compiles")
}

fn type_named(program: &HirProgram, name: &str) -> TypeId {
    program
        .types
        .iter()
        .find(|(_, def)| def.name() == name)
        .map(|(id, _)| *id)
        .expect("the fixture declares the type")
}

/// The shapes stamped on the enum `name`, in declaration order, none for an enum
/// that releases nothing.
fn shapes_of(program: &HirProgram, name: &str) -> Vec<ReleaseShape> {
    program
        .enum_teardowns
        .get(&type_named(program, name))
        .map(|teardown| teardown.shapes().cloned().collect())
        .unwrap_or_default()
}

#[test]
fn test_enum_teardown_names_how_each_payload_is_released() {
    let program = analyzed(
        "enum Held {\n\
             Nothing,\n\
             Text(string),\n\
             One(i32, Quiet),\n\
             Handle(Shared<Quiet>),\n\
             Many(Quiet[], bool, i64[]),\n\
         }\n\
         fn main() : i32 { let h : Held = Held::Text(\"a\"); return 0; }\n",
    );
    let quiet = type_named(&program, "Quiet");
    assert_eq!(
        shapes_of(&program, "Held"),
        [
            ReleaseShape::String,
            ReleaseShape::Object(Some(quiet)),
            ReleaseShape::Shared(Some(quiet)),
            ReleaseShape::Array(ArrayElementCleanup::DtorThenFree(quiet)),
            ReleaseShape::Array(ArrayElementCleanup::None),
        ]
    );
}

/// Building the variant moves the array in, and nothing proves that the array was
/// the owner of its strings: they stay.
#[test]
fn test_enum_teardown_leaves_the_strings_of_an_array_payload() {
    let program = analyzed(
        "enum Names { Unknown, All(string[]) }\n\
         fn main() : i32 { let n : Names = Names::Unknown; return 0; }\n",
    );
    assert_eq!(
        shapes_of(&program, "Names"),
        [ReleaseShape::Array(ArrayElementCleanup::None)]
    );
}

/// A slot typed by a trait can hold any class that declares it, so its release is
/// chosen by the object.
#[test]
fn test_enum_teardown_of_a_trait_array_dispatches_on_each_object() {
    let program = analyzed(
        "trait Shape { fn area(self) : i32; }\n\
         class Square : Shape {\n\
             pub side : i32;\n\
             Square(side : i32) { self.side = side; }\n\
             fn area(self) : i32 { return self.side; }\n\
         }\n\
         enum Drawing { Blank, Of(Shape[]) }\n\
         fn main() : i32 { let d : Drawing = Drawing::Blank; return 0; }\n",
    );
    let shape = type_named(&program, "Shape");
    assert_eq!(
        shapes_of(&program, "Drawing"),
        [ReleaseShape::Array(ArrayElementCleanup::TraitObject(shape))]
    );
}

/// A release naming an enum with no entry is an internal error, so every enum
/// that owns a payload has one and no other enum does.
#[test]
fn test_enum_teardown_has_an_entry_for_exactly_the_owning_enums() {
    let program = analyzed(
        "enum Level { Low, High }\n\
         enum Reading { None, At(i32, f64) }\n\
         enum Slot { Empty, Full(Quiet) }\n\
         fn main() : i32 { let l = Level::Low; return 0; }\n",
    );
    for (id, def) in &program.types {
        let owns = match def {
            HirTypeDef::Enum { variants, .. } => variants
                .iter()
                .flat_map(|variant| &variant.fields)
                .any(|payload| payload.enum_payload_owns_resource()),
            HirTypeDef::Class { .. }
            | HirTypeDef::Struct { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Alias { .. } => false,
        };
        assert_eq!(
            program.enum_teardowns.contains_key(id),
            owns,
            "`{}`",
            def.name()
        );
    }
}
