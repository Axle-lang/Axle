//! `loop_bounds_hoist` judging a loop's calls end to end: a callee the front
//! end lowered (a value-position `if`, a field read, a branch that stores a
//! scalar) stays a `Call` in the loop and must still let the guard hoist,
//! while a callee that can move an array, or change a value the precheck read,
//! must not. `InlineTrivial` is off, or the callee would be spliced in and the
//! call gate never asked; `AutoVectorize` is off so the loop reaches the hoist
//! as written.

use axle_hir_core::verdict::BoundsCheckPolicy;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBoundsPrecheck, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};

use axle_sema::Transform;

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
            self.guards.push(i.check.value);
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Index { check, .. } = lvalue {
            self.guards.push(check.value);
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
         fn absAll(mut d : i32[], s : i32[], n : i32) : i32 {\n\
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
         fn quantizeAll(mut d : i32[], s : i32[], q : QTable, n : i32) : i32 {\n\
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

/// `poison` stores a scalar into a field of its parameter. That cannot move
/// `a`, and nothing the precheck reads lives in `b`, so the guard hoists.
#[test]
fn test_loop_hoist_call_to_a_callee_that_stores_a_scalar_through_its_param_elides_the_guard() {
    let h = hoist(
        "class Holder {\n\
             pub(file) x : i32;\n\
             constructor(v : i32) {\n\
                 self.x = v;\n\
             }\n\
         }\n\
         fn poison(mut b : Holder) : i32 {\n\
             b.x = b.x + 1;\n\
             return b.x;\n\
         }\n\
         fn sumWithPoison(a : i32[], mut b : Holder, n : i32) : i32 {\n\
             var total : i32 = 0;\n\
             for (i of 0..n) {\n\
                 total = total + a[i];\n\
                 poison(mut b);\n\
             }\n\
             return total;\n\
         }\n",
        "sumWithPoison",
    );
    assert_eq!(h.prechecks.len(), 1, "one precheck for `a`");
    assert_eq!(h.guards, vec![BoundsCheckPolicy::Elided]);
}

/// A method resolves to one function (class dispatch is static), so a
/// read-only method in the body is judged like a free function.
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
         fn quantizeAll(mut d : i32[], s : i32[], q : Quantizer, n : i32) : i32 {\n\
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

/// A branching method that stores a scalar field in one arm: no purity stamp
/// can hold it (it writes), yet it cannot move `d` or `s`.
#[test]
fn test_loop_hoist_call_to_a_branching_method_that_stores_a_field_elides_the_guard() {
    let h = hoist(
        "class Gate {\n\
             pub(file) hits : i32;\n\
             constructor() {\n\
                 self.hits = 0;\n\
             }\n\
             pub fn pass(mut self, v : i32) : i32 {\n\
                 if (v < 0) {\n\
                     self.hits = self.hits + 1;\n\
                     return 0 - v;\n\
                 }\n\
                 return v;\n\
             }\n\
         }\n\
         fn viaPass(mut d : i32[], s : i32[], mut g : Gate, n : i32) : i32 {\n\
             for (i of 0..n) {\n\
                 d[i] = g.pass(s[i]);\n\
             }\n\
             return n;\n\
         }\n",
        "viaPass",
    );
    assert_eq!(h.prechecks.len(), 2, "one precheck each for `d` and `s`");
    assert!(
        h.guards.iter().all(|g| *g == BoundsCheckPolicy::Elided),
        "{:?}",
        h.guards
    );
}

const CURSOR: &str = "class Cursor {\n\
         pub(file) limit : i32;\n\
         pub(file) hits : i32;\n\
         constructor(l : i32) {\n\
             self.limit = l;\n\
             self.hits = 0;\n\
         }\n\
         pub fn shrink(mut self) : i32 {\n\
             self.limit = self.limit - 1;\n\
             return self.limit;\n\
         }\n\
         pub fn bump(mut self) : i32 {\n\
             self.hits = self.hits + 1;\n\
             return self.hits;\n\
         }\n\
     }\n";

fn cursor_loop(callee: &str) -> Hoist {
    hoist(
        &format!(
            "{CURSOR}\
             fn sum(a : i32[], mut c : Cursor) : i32 {{\n\
                 var total : i32 = 0;\n\
                 var i : i32 = 0;\n\
                 while (i < c.limit) {{\n\
                     total = total + a[i];\n\
                     c.{callee}();\n\
                     i = i + 1;\n\
                 }}\n\
                 return total;\n\
             }}\n"
        ),
        "sum",
    )
}

/// The callee's store is a write of the loop: the bound `c.limit` it moves is
/// no longer the value the precheck read. Its twin, storing a field the loop
/// never reads, hoists, so the refusal is the slot and not the call.
#[test]
fn test_loop_hoist_call_that_stores_the_field_the_bound_reads_keeps_the_guard() {
    let moves = cursor_loop("shrink");
    assert!(
        moves.prechecks.is_empty(),
        "the bound moves every iteration"
    );
    assert_eq!(moves.guards, vec![BoundsCheckPolicy::Checked]);

    let unrelated = cursor_loop("bump");
    assert_eq!(unrelated.prechecks.len(), 1);
    assert_eq!(unrelated.guards, vec![BoundsCheckPolicy::Elided]);
}

const BUF: &str = "class Buf {\n\
         pub(file) data : i32[];\n\
         pub(file) hits : i32;\n\
         constructor(d : i32[]) {\n\
             self.data = d;\n\
             self.hits = 0;\n\
         }\n\
         pub fn grow(mut self) : i32 {\n\
             self.data = [1, 2, 3, 4];\n\
             return 0;\n\
         }\n\
         pub fn touch(mut self) : i32 {\n\
             self.hits = self.hits + 1;\n\
             return 0;\n\
         }\n\
     }\n";

fn buf_loop(callee: &str) -> Hoist {
    hoist(
        &format!(
            "{BUF}\
             fn walk(mut b : Buf, n : i32) : i32 {{\n\
                 var t : i32 = 0;\n\
                 for (i of 0..n) {{\n\
                     t = t + b.data[i];\n\
                     b.{callee}();\n\
                 }}\n\
                 return t;\n\
             }}\n"
        ),
        "walk",
    )
}

/// `grow` re-points the array `b.data[i]` indexes: a precheck taken before the
/// loop would speak for the old buffer. `touch`, storing a scalar beside it,
/// hoists.
#[test]
fn test_loop_hoist_call_to_a_callee_that_reassigns_an_array_field_keeps_the_guard() {
    let grows = buf_loop("grow");
    assert!(grows.prechecks.is_empty());
    assert_eq!(grows.guards, vec![BoundsCheckPolicy::Checked]);

    let touches = buf_loop("touch");
    assert_eq!(touches.prechecks.len(), 1);
    assert_eq!(touches.guards, vec![BoundsCheckPolicy::Elided]);
}

/// A `mut` struct parameter is the caller's value, so `h.data = [..]`
/// re-points the array `h.data[i]` indexes. The twin stores a scalar field
/// beside it and hoists, so the refusal is the store of the indexed field.
#[test]
fn test_loop_hoist_call_that_overwrites_the_indexed_field_of_a_struct_parameter_keeps_the_guard() {
    let walk = |callee: &str| {
        hoist(
            &format!(
                "struct Holder {{ data : i32[]; hits : i32; }}\n\
                 fn overwrite(mut h : Holder) : i32 {{\n\
                     h.data = [1, 2, 3, 4];\n\
                     return 0;\n\
                 }}\n\
                 fn touch(mut h : Holder) : i32 {{\n\
                     h.hits = h.hits + 1;\n\
                     return 0;\n\
                 }}\n\
                 fn walk(mut h : Holder, n : i32) : i32 {{\n\
                     var t : i32 = 0;\n\
                     for (i of 0..n) {{\n\
                         t = t + h.data[i];\n\
                         {callee}(mut h);\n\
                     }}\n\
                     return t;\n\
                 }}\n"
            ),
            "walk",
        )
    };
    let overwrites = walk("overwrite");
    assert!(overwrites.prechecks.is_empty());
    assert_eq!(overwrites.guards, vec![BoundsCheckPolicy::Checked]);

    let touches = walk("touch");
    assert_eq!(touches.prechecks.len(), 1);
    assert_eq!(touches.guards, vec![BoundsCheckPolicy::Elided]);
}

/// A callee with a loop may never return, and the precheck traps before an
/// iteration the program might not reach: only a callee proven to return is
/// admitted. Direct recursion is the same refusal.
#[test]
fn test_loop_hoist_call_to_a_callee_that_may_not_return_keeps_the_guard() {
    let source = "class Gate {\n\
             pub(file) hits : i32;\n\
             constructor() {\n\
                 self.hits = 0;\n\
             }\n\
             pub fn spin(mut self, v : i32) : i32 {\n\
                 var k : i32 = 0;\n\
                 while (k < v) {\n\
                     k = k + 1;\n\
                 }\n\
                 self.hits = k;\n\
                 return k;\n\
             }\n\
         }\n\
         fn depth(n : i32) : i32 {\n\
             if (n <= 0) {\n\
                 return 0;\n\
             }\n\
             return depth(n - 1) + 1;\n\
         }\n\
         fn viaSpin(mut d : i32[], s : i32[], mut g : Gate, n : i32) : i32 {\n\
             for (i of 0..n) {\n\
                 d[i] = g.spin(s[i]);\n\
             }\n\
             return n;\n\
         }\n\
         fn viaDepth(mut d : i32[], s : i32[], n : i32) : i32 {\n\
             for (i of 0..n) {\n\
                 d[i] = depth(s[i]);\n\
             }\n\
             return n;\n\
         }\n";
    for function in ["viaSpin", "viaDepth"] {
        let h = hoist(source, function);
        assert!(h.prechecks.is_empty(), "{function}");
        assert!(
            h.guards.iter().all(|g| *g == BoundsCheckPolicy::Checked),
            "{function}: {:?}",
            h.guards
        );
    }
}
