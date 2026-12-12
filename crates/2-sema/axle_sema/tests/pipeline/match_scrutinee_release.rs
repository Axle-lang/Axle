//! What a `return match s { … }` releases of the enum it scrutinises, read off
//! a program the real front end produced.
//!
//! The exit keeps alive whatever the returned value may name. A `match` hands
//! out one of its arm values, so the scrutinee is kept only when one of those
//! still names its storage: through a binder that reads the payload in place,
//! not through a binder the payload was moved to. Keeping it for having been
//! scrutinised leaves the payloads of the variants that did not match with
//! nobody.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use super::{analyze_code, count_stmts};

/// `Slot` with an owning payload in each variant, and the class it holds.
const SLOT: &str = "class Named {\n\
                        pub name : string;\n\
                        pub tags : i64[];\n\
                        constructor(name : string) {\n\
                            self.name = name;\n\
                            self.tags = new i64[4];\n\
                        }\n\
                    }\n\
                    enum Slot {\n\
                        A(Named),\n\
                        B(Named),\n\
                    }\n";

/// How many tag-keyed enum teardowns the named function's body carries.
fn enum_releases(program: &HirProgram, function: &str) -> usize {
    count_stmts(program, function, |kind| {
        matches!(kind, HirStmtKind::DropEnumPayload { .. })
    })
}

/// **An arm that moves its payload out leaves the rest of the enum to its
/// scope exit.**
///
/// `x` takes the payload of `A` and is what the function returns, so nothing
/// the caller receives names `s`. The other arm returns a fresh object, and the
/// payload of `B` is then released by `s`'s own teardown, which must be there.
#[test]
fn test_drop_insertion_returned_match_releases_the_scrutinee_its_value_left() {
    let source = format!(
        "{SLOT}\
         fn pick(other : string) : Named {{\n\
             let s : Slot = Slot::B(new Named(\"held\"));\n\
             return match s {{\n\
                 Slot::A(x) => x,\n\
                 Slot::B(y) => new Named(other),\n\
             }};\n\
         }}\n"
    );
    let program = analyze_code(&source).expect("the fixture compiles");
    assert_eq!(
        enum_releases(&program, "pick"),
        1,
        "the payload no arm handed out is released with `s`"
    );
}

/// **The control: an arm that hands out storage the payload still owns keeps
/// the enum alive.**
///
/// `y.tags` is a buffer `y`'s object owns, and `y` only reads the payload where
/// it sits in `s`. Releasing `s` at this exit would free the buffer the caller
/// is handed.
#[test]
fn test_drop_insertion_returned_match_keeps_a_scrutinee_its_value_names() {
    let source = format!(
        "{SLOT}\
         fn tagsOf() : i64[] {{\n\
             let s : Slot = Slot::B(new Named(\"held\"));\n\
             return match s {{\n\
                 Slot::A(x) => x.tags,\n\
                 Slot::B(y) => y.tags,\n\
             }};\n\
         }}\n"
    );
    let program = analyze_code(&source).expect("the fixture compiles");
    assert_eq!(
        enum_releases(&program, "tagsOf"),
        0,
        "the returned buffer lives in the payload `s` owns"
    );
}
