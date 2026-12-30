//! What a `return match s { … }` releases of the enum it scrutinises, read off
//! a program the real front end produced.
//!
//! The exit keeps alive whatever the returned value may name. A `match` hands
//! out one of its arm values, so the scrutinee is kept only when one of those
//! still names its storage: through a binder that reads the payload in place,
//! not through a binder the payload was moved to. Keeping it for having been
//! scrutinised leaves the payloads of the variants that did not match with
//! nobody.

use axle_hir::expr::HirExprKind;
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, HirVisit};

use super::{analyze_code, count_stmts};

/// `Slot` with an owning payload in each variant, and the class it holds.
const SLOT: &str = "class Named {\n\
                        pub name : string;\n\
                        pub tags : i64[];\n\
                        Named(name : string) {\n\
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

/// The blocks that release something and still compute their result after it.
#[derive(Default)]
struct ComputedTooLate {
    blocks: usize,
    releases: usize,
}

impl HirVisit for ComputedTooLate {
    fn visit_block(&mut self, block: &HirBlock) {
        let mut released = false;
        for stmt in &block.stmts {
            match &stmt.kind {
                HirStmtKind::FreeArray { .. }
                | HirStmtKind::DropArray { .. }
                | HirStmtKind::DropOwnedObject { .. }
                | HirStmtKind::StackDtor { .. } => {
                    released = true;
                    self.releases += 1;
                }
                HirStmtKind::Return(Some(value)) if released => {
                    let is_ready = matches!(value.kind, HirExprKind::Local(_));
                    self.blocks += usize::from(!is_ready);
                }
                _ => {}
            }
        }
        walk_hir_block(self, block);
    }
}

/// What `f`, of body `body`, computes after a release.
fn computed_too_late(body: &str) -> ComputedTooLate {
    let source = format!(
        "class Box {{ pub v : i32; Box(v : i32) {{ self.v = v; }} drop() {{ self.v = 0; }} }}
class Shelf {{ pub box : Box; pub boxes : Box[];
    Shelf(v : i32) {{ self.box = new Box(v); self.boxes = new Box[1]; self.boxes[0] = new Box(v); }} }}
@inline(never) fn twin(b : Box) : Box {{ return new Box(b.v + 1); }}
@inline(never) fn made(v : i32) : Box {{ return new Box(v); }}
fn f(n : i32) : Box {{ {body} }}
fn main() : i32 {{ return f(1).v; }}"
    );
    let program = analyze_code(&source).expect("the fixture compiles");
    let mut late = ComputedTooLate::default();
    let functions = program.functions.iter();
    for function in functions.filter(|function| function.name == "f") {
        late.visit_block(&function.body);
    }
    late
}

/// A binder over a slot or a field names its holder: what the arm makes from it is made
/// before the holder is released.
#[test]
fn test_drop_insertion_an_arm_reading_a_slot_is_computed_before_the_release() {
    let array = "let w = new Box[1]; w[0] = made(n);";
    let shelf = "let s = new Shelf(n);";
    let bodies = [
        format!("{array} return match w[0] {{ o => twin(o), }};"),
        format!("{array} return match w[0] {{ o => new Box(o.v), }};"),
        format!("{array} return match w[0] {{ o => match o {{ q => twin(q), }}, }};"),
        format!("{array} return match w[0] {{ o => {{ let q = o; twin(q); }}, }};"),
        format!("{array} return match w[0] {{ o if o.v > 3 => twin(o), q => new Box(q.v), }};"),
        format!("{array} match w[0] {{ o => {{ return twin(o); }}, }}"),
        format!("{shelf} return match s.box {{ o => twin(o), }};"),
        format!("{shelf} return match s.boxes[0] {{ o => twin(o), }};"),
    ];
    for body in bodies {
        assert_eq!(computed_too_late(&body).blocks, 0, "{body}");
    }
}

/// An arm that reads nothing of the array does not hold it back.
#[test]
fn test_drop_insertion_an_arm_reading_no_binder_still_releases_the_array() {
    let body = "let w = new Box[1]; w[0] = made(n); return match w[0] { o => made(n), };";
    assert!(computed_too_late(body).releases > 0);
}
