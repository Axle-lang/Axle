//! A numeric value written into a wider numeric slot is cast in the tree.
//!
//! Assignability accepts an `i32` in an `i64` slot. The conversion has to be a
//! node of the HIR: a pass that reasons about widths between lowering and
//! emission can only see what the tree says, and codegen stores the value it
//! is handed at the width it has.

use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use super::analyze_code;

/// How many values a body writes into its slots as an `i32` widened to `i64`:
/// `let` initialisers, assigned values and struct-literal field values.
#[derive(Default)]
struct WidenedWrites {
    lets: usize,
    stores: usize,
    literal_fields: usize,
    else_arms: usize,
    match_arms: usize,
}

impl HirVisit for WidenedWrites {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if decl.init.as_ref().is_some_and(is_i32_widened_to_i64) {
                self.lets += 1;
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(assign) if is_i32_widened_to_i64(&assign.value) => {
                self.stores += 1;
            }
            HirExprKind::Ternary(conditional) if is_i32_widened_to_i64(&conditional.else_expr) => {
                self.else_arms += 1;
            }
            HirExprKind::Match(matched) => {
                self.match_arms += matched
                    .arms
                    .iter()
                    .filter(|arm| is_i32_widened_to_i64(&arm.body))
                    .count();
            }
            HirExprKind::StructInit(literal) => {
                self.literal_fields += literal
                    .fields
                    .iter()
                    .filter(|field| is_i32_widened_to_i64(&field.value))
                    .count();
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

fn function<'a>(program: &'a HirProgram, name: &str) -> &'a HirFunction {
    program
        .functions
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("the fixture declares `{name}`"))
}

fn widened_writes_of(program: &HirProgram, name: &str) -> WidenedWrites {
    let mut written = WidenedWrites::default();
    written.visit_block(&function(program, name).body);
    written
}

/// `true` when `value` is an `i64` produced by widening an `i32`.
fn is_i32_widened_to_i64(value: &HirExpr) -> bool {
    let HirExprKind::Cast(cast) = &value.kind else {
        return false;
    };
    cast.kind == CastKind::IntWidening && value.ty == HirType::I64 && cast.expr.ty == HirType::I32
}

const WIDENING_POSITIONS: &str = "struct Pair { a : i64; b : i64; }
 class Holder {
     pub total : i64;
     constructor() { self.total = 0; }
     pub fn put(mut self, small : i32) : void { self.total = small; }
 }
 fn bind(small : i32) : i64 {
     let wide : i64 = small;
     return wide;
 }
 fn build(small : i32) : i64 {
     let pair : Pair = Pair { a: small, b: 2 };
     return pair.a;
 }
 fn main() : i32 {
     let h : Holder = new Holder();
     h.put(3);
     return (bind(1) + build(2) + h.total) as i32;
 }
";

#[test]
fn test_slot_widening_let_initialiser_is_cast_to_the_declared_width() {
    let program = analyze_code(WIDENING_POSITIONS).expect("the fixture compiles");

    let written = widened_writes_of(&program, "bind");
    assert!(
        written.lets > 0,
        "`let wide : i64 = small` carries the widening as a cast"
    );
}

#[test]
fn test_slot_widening_field_store_is_cast_to_the_field_width() {
    let program = analyze_code(WIDENING_POSITIONS).expect("the fixture compiles");

    let written = widened_writes_of(&program, "Holder.put");
    assert!(
        written.stores > 0,
        "`self.total = small` carries the widening as a cast"
    );
}

#[test]
fn test_slot_widening_struct_literal_field_is_cast_to_the_field_width() {
    let program = analyze_code(WIDENING_POSITIONS).expect("the fixture compiles");

    let written = widened_writes_of(&program, "build");
    assert!(
        written.literal_fields > 0,
        "a struct literal's field carries the widening as a cast"
    );
}

const WIDENING_ARMS: &str = "fn choose(flag : bool, wide : i64, small : i32) : i64 {
     return flag ? wide : small;
 }
 fn select(tag : i32, wide : i64, small : i32) : i64 {
     return match tag {
         0 => wide,
         _ => small,
     };
 }
 fn main() : i32 { return (choose(true, 1, 2) + select(0, 3, 4)) as i32; }
";

/// The then-arm gives an `if` expression its type; the else-arm reaches it as
/// a cast, so the join sees one width in the tree.
#[test]
fn test_slot_widening_else_arm_is_cast_to_the_expression_type() {
    let program = analyze_code(WIDENING_ARMS).expect("the fixture compiles");

    assert!(widened_writes_of(&program, "choose").else_arms > 0);
}

/// The first yielding arm gives a `match` its type; a narrower arm reaches it
/// as a cast.
#[test]
fn test_slot_widening_match_arm_is_cast_to_the_match_type() {
    let program = analyze_code(WIDENING_ARMS).expect("the fixture compiles");

    assert!(widened_writes_of(&program, "select").match_arms > 0);
}

/// A value the slot refuses is left as it is, so the refusal is reported
/// against the value the author wrote and not against a cast.
#[test]
fn test_slot_widening_narrowing_is_still_refused() {
    let errors = analyze_code(
        "fn squeeze(wide : i64) : i32 {
             let small : i32 = wide;
             return small;
         }
         fn main() : i32 { return squeeze(1); }
",
    )
    .expect_err("an `i64` does not fit an `i32` slot");
    assert!(!errors.is_empty());
}
