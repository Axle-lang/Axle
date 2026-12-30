//! `share`, `unshare`, `downgrade`, `upgrade` lower to the transition nodes of the
//! `Shared<T>` / `Weak<T>` handles.
//!
//! The assertions read the HIR the real front end produced, not a hand-built
//! tree: the verbs add syntax, not a node, so what must hold is that each one
//! lands on exactly the existing node whose lowering already carries the checks
//! and the codegen.

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};

use super::analyze_code;
use crate::error::ErrorCode;

const CELL: &str = "class Cell {
    pub n : i32;
    Cell(n : i32) { self.n = n; }
}\n";

struct Find {
    wanted: fn(&HirExpr) -> bool,
    hits: usize,
}

impl HirVisit for Find {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if (self.wanted)(expr) {
            self.hits += 1;
        }
        walk_hir_expr(self, expr);
    }
}

fn count_in_main(body: &str, wanted: fn(&HirExpr) -> bool) -> usize {
    let source = format!("{CELL}fn main() : i32 {{ {body} return 0; }}");
    let program = analyze_code(&source).expect("the fixture compiles");
    let main: &HirFunction = program
        .functions
        .iter()
        .find(|f| f.name == "main")
        .expect("the fixture defines main");
    let mut find = Find { wanted, hits: 0 };
    walk_hir_function(&mut find, main);
    find.hits
}

fn codes(body: &str) -> Vec<ErrorCode> {
    let source = format!("{CELL}fn main() : i32 {{ {body} return 0; }}");
    match analyze_code(&source) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.iter().map(|e| e.code).collect(),
    }
}

#[test]
fn test_share_of_an_owned_value_is_one_share_owned() {
    let hits = count_in_main("let c = new Cell(1); let s = share c;", |e| {
        matches!(e.kind, HirExprKind::ShareOwned(_))
    });
    assert_eq!(hits, 1);
}

#[test]
fn test_share_new_is_the_shared_allocation_itself() {
    let allocations = count_in_main("let s = share new Cell(1);", |e| {
        matches!(e.kind, HirExprKind::SharedAlloc(_))
    });
    let copies = count_in_main("let s = share new Cell(1);", |e| {
        matches!(e.kind, HirExprKind::ShareOwned(_))
    });
    assert_eq!(allocations, 1, "one shared block");
    assert_eq!(copies, 0, "and no copy of an object into it");
}

#[test]
fn test_share_yields_a_shared_handle_type() {
    let typed = count_in_main("let s = share new Cell(1);", |e| {
        matches!(e.kind, HirExprKind::SharedAlloc(_)) && matches!(e.ty, HirType::HeapShared(_))
    });
    assert_eq!(typed, 1);
}

#[test]
fn test_unshare_is_a_try_unwrap_returning_a_nullable_owner() {
    let hits = count_in_main("let s = share new Cell(1); let u = unshare s;", |e| {
        matches!(e.kind, HirExprKind::TryUnwrapShared(_))
            && matches!(&e.ty, HirType::Nullable(inner) if matches!(**inner, HirType::HeapOwned(_)))
    });
    assert_eq!(hits, 1);
}

#[test]
fn test_downgrade_is_a_weak_view_of_the_block() {
    let hits = count_in_main("let s = share new Cell(1); let w = downgrade s;", |e| {
        matches!(e.kind, HirExprKind::Downgrade(_)) && matches!(e.ty, HirType::HeapWeak(_))
    });
    assert_eq!(hits, 1);
}

#[test]
fn test_upgrade_is_a_nullable_shared_handle() {
    let hits = count_in_main(
        "let s = share new Cell(1); let w = downgrade s; let b = upgrade w;",
        |e| {
            matches!(e.kind, HirExprKind::UpgradeWeak(_))
                && matches!(&e.ty, HirType::Nullable(inner) if matches!(**inner, HirType::HeapShared(_)))
        },
    );
    assert_eq!(hits, 1);
}

#[test]
fn test_downgrade_and_upgrade_leave_their_operand_readable() {
    let found = codes(
        "let s = share new Cell(1); let w = downgrade s; let b = upgrade w; \
         let n : i32 = s.n; let again = upgrade w;",
    );
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn test_reading_a_handle_after_unshare_is_a_use_after_consume() {
    let found = codes("let s = share new Cell(1); let u = unshare s; let n : i32 = s.n;");
    assert!(found.contains(&ErrorCode::E0501), "{found:?}");
}

#[test]
fn test_reading_an_owner_after_share_is_a_use_after_consume() {
    let found = codes("let c = new Cell(1); let s = share c; let n : i32 = c.n;");
    assert!(found.contains(&ErrorCode::E0501), "{found:?}");
}

#[test]
fn test_share_of_a_value_without_a_class_is_refused() {
    let found = codes("let n : i32 = 4; let s = share n;");
    assert!(found.contains(&ErrorCode::E0039), "{found:?}");
}

fn codes_with_values(body: &str) -> Vec<ErrorCode> {
    let source = format!(
        "struct Point {{ x : i32; y : i32; }}
enum Mode {{ Fast, Slow }}
{CELL}fn main() : i32 {{ {body} return 0; }}"
    );
    match analyze_code(&source) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.iter().map(|e| e.code).collect(),
    }
}

#[test]
fn test_share_of_a_struct_or_an_enum_is_refused_once() {
    for body in [
        "let p : Point = Point { x: 1, y: 2 }; let s = share p;",
        "let s = share Point { x: 1, y: 2 };",
        "let m : Mode = Mode::Fast; let s = share m;",
        "let p : Point | null = Point { x: 1, y: 2 }; let s = share p;",
    ] {
        let found = codes_with_values(body);
        assert_eq!(found, vec![ErrorCode::E0789], "{body}: {found:?}");
    }
}

/// A struct allocated with `new` is an owned pointer: it shares like a class and
/// `Shared<Point>` stays a writable type.
#[test]
fn test_share_of_an_allocated_struct_is_not_refused_as_a_value() {
    let found =
        codes_with_values("let s : Shared<Point> = share new Point(); let t : Shared<Point> = s;");
    assert!(found.is_empty(), "{found:?}");
}

/// An enum is one of its variants: `new` has nothing to build, shared or not.
#[test]
fn test_new_of_an_enum_is_refused_once() {
    for body in ["let m = new Mode();", "let s = share new Mode();"] {
        let found = codes_with_values(body);
        assert_eq!(found, vec![ErrorCode::E0741], "{body}: {found:?}");
    }
}

/// The kind of a type declared below its use is known there.
#[test]
fn test_new_of_an_enum_declared_below_is_refused() {
    let source = "fn main() : i32 { let p = new Late(); return 0; }
                  enum Late { Early, Later }";
    let errors = analyze_code(source).expect_err("an enum is not built with `new`");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, ErrorCode::E0741);
}

#[test]
fn test_new_of_a_trait_is_refused_once() {
    let source = "trait Named { fn name(self) : string; }
                  class Dog : Named { pub fn name(self) : string { return \"dog\"; } }
                  fn main() : i32 { let n = new Named(); return 0; }";
    let errors = analyze_code(source).expect_err("a trait is not built with `new`");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, ErrorCode::E0741);
}

#[test]
fn test_share_of_a_class_is_not_refused_as_a_value() {
    let found = codes_with_values("let s = share new Cell(1);");
    assert!(found.is_empty(), "{found:?}");
}

/// A name that merely spells a verb is a name: a function called `upgrade` keeps
/// its call, and a local called `share` keeps its value.
#[test]
fn test_names_spelled_like_the_verbs_still_compile() {
    let source = "fn upgrade(x : i32) : i32 { return x + 1; }\n\
                  fn main() : i32 { let share : i32 = 2; let downgrade : i32 = upgrade(share); return downgrade - 3; }";
    analyze_code(source).expect("names that look like verbs stay names");
}

/// `Shared::wrap(x)` and `malloc<T>(n)` are calls to functions that do not exist,
/// not a second way to share or to allocate.
#[test]
fn test_retired_static_spellings_are_not_transitions() {
    for body in [
        "let c = new Cell(1); let s = Shared::wrap(c);",
        "let s = share new Cell(1); let u = Shared::try_unwrap(s);",
        "let s = share new Cell(1); let w = Shared::downgrade(s);",
        "let a : i32[] = malloc<i32>(4);",
    ] {
        let source = format!("{CELL}fn main() : i32 {{ {body} return 0; }}");
        assert!(analyze_code(&source).is_err(), "{body}");
    }
}
