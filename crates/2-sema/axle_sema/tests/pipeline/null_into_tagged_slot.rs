//! A bare `null` stored into a tagged `T | null` reaches codegen as that type.
//!
//! The literal is a null address. A payload laid out inline keeps its absence in a flag
//! beside it, so the store needs the `{ present, value }` pair, and only a cast to the
//! slot's type says so. A payload that is an address takes the literal as it is.

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::{analyze_code, user_fn};

const TYPES: &str = "struct Point { pub x : i32; pub y : i32; }
enum Shape { Dot, Circle(i32) }
class Node { pub v : i32; Node(v : i32) { self.v = v; } }
fn work() : i32 { return 1; }
";

/// The type of every `null` a function assigns.
#[derive(Default)]
struct AssignedNulls {
    found: Vec<HirType>,
}

impl HirVisit for AssignedNulls {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            if assign.value.is_null_literal() {
                self.found.push(assign.value.ty.clone());
            }
        }
        walk_hir_expr(self, expr);
    }
}

fn analysed(store: &str) -> HirProgram {
    let source = format!(
        "{TYPES}fn emptied(k : i32) : i32 {{ {store} return 0; }}
fn main() : i32 {{ return emptied(1); }}
"
    );
    analyze_code(&source).unwrap_or_else(|errors| panic!("`{store}` compiles: {errors:?}"))
}

fn assigned_nulls(program: &HirProgram) -> Vec<HirType> {
    let mut nulls = AssignedNulls::default();
    nulls.visit_block(&user_fn(program, "emptied").body);
    nulls.found
}

#[test]
fn test_null_store_into_a_tagged_slot_takes_the_type_of_the_slot() {
    let stores = [
        "var a : i32 | null = k; a = null; if (a != null) { return 1; }",
        "var a : bool | null = true; a = null; if (a != null) { return 1; }",
        "var a : f64 | null = 1.5; a = null; if (a != null) { return 1; }",
        "var a : (i32, i32) | null = (k, k); a = null; if (a != null) { return 1; }",
        "var a : Point | null = Point { x: k, y: k }; a = null; if (a != null) { return 1; }",
        "var a : Shape | null = Shape::Circle(k); a = null; if (a != null) { return 1; }",
        "var a : Future<i32> | null = spawn work(); a = null; if (a != null) { return 1; }",
        "let a = new (i32 | null)[3]; a[k] = null; if (a[k] != null) { return 1; }",
    ];
    for store in stores {
        let program = analysed(store);
        let nulls = assigned_nulls(&program);
        assert_eq!(nulls.len(), 1, "`{store}` assigns one null");
        assert!(
            program.is_tagged_nullable(&nulls[0]),
            "`{store}` stores {:?} where the pair is held",
            nulls[0]
        );
    }
}

#[test]
fn test_null_store_into_an_address_slot_stays_the_bare_literal() {
    let stores = [
        "var a : Node | null = new Node(k); a = null; if (a != null) { return 1; }",
        "var a : string | null = \"x\"; a = null; if (a != null) { return 1; }",
    ];
    for store in stores {
        let program = analysed(store);
        let nulls = assigned_nulls(&program);
        assert_eq!(nulls.len(), 1, "`{store}` assigns one null");
        assert!(
            !program.is_tagged_nullable(&nulls[0]),
            "`{store}` stores {:?} where an address is held",
            nulls[0]
        );
    }
}
