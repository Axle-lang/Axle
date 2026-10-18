//! `loop_bounds_hoist` reading `purity`'s callee stamp end to end: a callee
//! the front end lowered (a value-position `if`, a field read) stays a `Call`
//! in the loop and must still let the guard hoist. `InlineTrivial` is off, or
//! the callee would be spliced in and the call gate never asked;
//! `AutoVectorize` is off so the loop reaches the hoist as written.

use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};
use axle_hir::{
    BoundsCheckPolicy, HirBoundsPrecheck, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind,
};

use crate::Transform;

use super::analyze_code_without_transforms;

/// Every precheck stamped and every access's guard policy, in body order.
#[derive(Default)]
struct Hoist {
    prechecks: Vec<HirBoundsPrecheck>,
    guards: Vec<BoundsCheckPolicy>,
}

impl HirVisit for Hoist {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::ForOf(fo) => self.prechecks.extend(fo.bounds_prechecks.iter().cloned()),
            HirStmtKind::While(w) => self.prechecks.extend(w.bounds_prechecks.iter().cloned()),
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Index(i) = &expr.kind {
            self.guards.push(i.check);
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Index { check, .. } = lvalue {
            self.guards.push(*check);
        }
        walk_hir_lvalue(self, lvalue);
    }
}

/// The hoist state of `source`'s `function`, with inlining and
/// vectorisation held off so the loop body keeps the `Call` this file reads.
fn hoist(source: &str, function: &str) -> Hoist {
    let program = analyze_code_without_transforms(
        source,
        &[Transform::AutoVectorize, Transform::InlineTrivial],
    )
    .expect("the fixture compiles");
    let f = program
        .functions
        .iter()
        .find(|f| f.name == function)
        .unwrap_or_else(|| panic!("no function named {function}"));
    let mut hoist = Hoist::default();
    hoist.visit_block(&f.body);
    hoist
}

/// `f` is `x < 0 ? -x : x`: `MemoryEffect::None` only if the ternary is unwound.
#[test]
fn test_loop_hoist_call_to_a_ternary_pure_callee_elides_the_guard() {
    let h = hoist(
        "fn f(x : i32) : i32 {\n\
             return x < 0 ? -x : x;\n\
         }\n\
         fn absAll(d : i32[], s : i32[], n : i32) : i32 {\n\
             for (i of 0..n) {\n\
                 let v : i32 = s[i];\n\
                 d[i] = f(v);\n\
             }\n\
             return n;\n\
         }\n",
        "absAll",
    );
    assert_eq!(
        h.prechecks.len(),
        2,
        "one precheck each for `d` and `s`, both direct-form"
    );
    assert_eq!(h.guards.len(), 2, "one guard each for `s[i]` and `d[i]`");
    assert!(
        h.guards.iter().all(|g| *g == BoundsCheckPolicy::Elided),
        "every per-iteration guard hoists: {:?}",
        h.guards
    );
}

/// `quantize` reads a field of its parameter in one branch: `ArgMemRead`, which
/// needs both the ternary unwound and the gate admitting `ArgMemRead`.
#[test]
fn test_loop_hoist_call_to_an_arg_mem_read_callee_elides_the_guard() {
    let h = hoist(
        "class QTable {\n\
             pub(file) half : i32;\n\
             pub(file) step : i32;\n\
             constructor(h : i32, s : i32) {\n\
                 self.half = h;\n\
                 self.step = s;\n\
             }\n\
         }\n\
         fn quantize(v : i32, q : QTable) : i32 {\n\
             return v < 0 ? -((-v + q.half) / q.step) : (v + q.half) / q.step;\n\
         }\n\
         fn quantizeAll(d : i32[], s : i32[], q : QTable, n : i32) : i32 {\n\
             for (i of 0..n) {\n\
                 let v : i32 = s[i];\n\
                 d[i] = quantize(v, q);\n\
             }\n\
             return n;\n\
         }\n",
        "quantizeAll",
    );
    assert_eq!(
        h.prechecks.len(),
        2,
        "one precheck each for `d` and `s`, both direct-form"
    );
    assert_eq!(h.guards.len(), 2, "one guard each for `s[i]` and `d[i]`");
    assert!(
        h.guards.iter().all(|g| *g == BoundsCheckPolicy::Elided),
        "every per-iteration guard hoists: {:?}",
        h.guards
    );
}

/// `poison` writes through its parameter: a relocator, so the whole loop keeps
/// every guard.
#[test]
fn test_loop_hoist_call_to_a_callee_that_writes_through_a_param_keeps_the_guard() {
    let h = hoist(
        "class Holder {\n\
             pub(file) x : i32;\n\
             constructor(v : i32) {\n\
                 self.x = v;\n\
             }\n\
         }\n\
         fn poison(b : Holder) : i32 {\n\
             b.x = b.x + 1;\n\
             return b.x;\n\
         }\n\
         fn sumWithPoison(a : i32[], b : Holder, n : i32) : i32 {\n\
             let mut total : i32 = 0;\n\
             for (i of 0..n) {\n\
                 total = total + a[i];\n\
                 poison(b);\n\
             }\n\
             return total;\n\
         }\n",
        "sumWithPoison",
    );
    assert!(
        h.prechecks.is_empty(),
        "a callee that writes through its own parameter keeps every guard"
    );
    assert_eq!(h.guards, vec![BoundsCheckPolicy::Checked]);
}

/// A method resolves to one function (class dispatch is static), so a read-only
/// method in the body is judged by its stamp like a free function.
#[test]
fn test_loop_hoist_call_to_a_read_only_method_elides_the_guard() {
    let h = hoist(
        "class Quantizer {\n\
             pub(file) step : i32;\n\
             constructor(s : i32) {\n\
                 self.step = s;\n\
             }\n\
             pub fn apply(self, v : i32) : i32 {\n\
                 return v / self.step;\n\
             }\n\
         }\n\
         fn quantizeAll(d : i32[], s : i32[], q : Quantizer, n : i32) : i32 {\n\
             for (i of 0..n) {\n\
                 d[i] = q.apply(s[i]);\n\
             }\n\
             return n;\n\
         }\n",
        "quantizeAll",
    );
    assert_eq!(
        h.prechecks.len(),
        2,
        "one precheck each for `d` and `s`, both direct-form"
    );
    assert!(
        h.guards.iter().all(|g| *g == BoundsCheckPolicy::Elided),
        "every per-iteration guard hoists: {:?}",
        h.guards
    );
}

/// The contrast: a method that writes a field has no write-free stamp, so the
/// loop keeps every guard.
#[test]
fn test_loop_hoist_call_to_a_method_that_writes_a_field_keeps_the_guard() {
    let h = hoist(
        "class Counter {\n\
             pub(file) hits : i32;\n\
             constructor(s : i32) {\n\
                 self.hits = s;\n\
             }\n\
             pub fn note(mut self, v : i32) : i32 {\n\
                 self.hits = self.hits + 1;\n\
                 return v;\n\
             }\n\
         }\n\
         fn countAll(d : i32[], s : i32[], c : Counter, n : i32) : i32 {\n\
             for (i of 0..n) {\n\
                 d[i] = c.note(s[i]);\n\
             }\n\
             return n;\n\
         }\n",
        "countAll",
    );
    assert!(
        h.prechecks.is_empty(),
        "a method that writes memory keeps every guard"
    );
    assert!(h.guards.iter().all(|g| *g == BoundsCheckPolicy::Checked));
}
