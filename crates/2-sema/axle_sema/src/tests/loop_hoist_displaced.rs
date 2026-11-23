//! The bounds hoist, read off programs the real front end produced: the
//! invariance of what a precheck reads rests on a scan no hand-built fixture
//! reproduces, and the shapes — cursors, windows, products, nests — are the
//! ones the language actually lowers.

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
            HirStmtKind::ForLoop(fl) => self.prechecks.extend(fl.bounds_prechecks.iter().cloned()),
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

/// The hoist state of `source`'s `function`, with `auto_vectorize` off so the
/// loop reaches the hoist as written rather than as a vector loop and tail.
fn hoist(source: &str, function: &str) -> Hoist {
    let program = analyze_code_without_transforms(source, &[Transform::AutoVectorize])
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

fn strides(pre: &HirBoundsPrecheck) -> Vec<i64> {
    pre.levels.iter().map(|l| l.stride).collect()
}

const ELIDED: BoundsCheckPolicy = BoundsCheckPolicy::Elided;
const CHECKED: BoundsCheckPolicy = BoundsCheckPolicy::Checked;

/// `base` is `Param(1)` and `n` is `Param(2)`, the ids sema minted.
#[test]
fn test_loop_hoist_displaced_access_is_prechecked_from_its_first_index() {
    let h = hoist(
        "fn f(a : i32[], base : i32, n : i32) : i32 {\n\
             let mut total : i32 = 0;\n\
             for (i of 0..n) {\n\
                 total = total + a[base + i];\n\
             }\n\
             return total;\n\
         }\n",
        "f",
    );
    assert_eq!(h.prechecks.len(), 1, "one array, one precheck");
    let pre = &h.prechecks[0];
    assert!(
        matches!(&pre.levels[0].limit.kind, HirExprKind::Param(id) if id.0 == 2),
        "the precheck counts the loop's own bound"
    );
    assert_eq!(strides(pre), vec![1]);
    assert!(
        matches!(&pre.base.kind, HirExprKind::ArithBinary(_)),
        "the base is the index itself with the induction at its first value"
    );
    assert_eq!(pre.index_limit, Some(1 << 31), "an i32 sum wraps at 2^31");
    assert_eq!(h.guards, vec![ELIDED]);
}

/// `a[i + i]` reads like an offset; read as one, the precheck would miss the
/// tail of the range.
#[test]
fn test_loop_hoist_doubled_induction_is_prechecked_at_stride_two() {
    let h = hoist(
        "fn f(a : i32[], n : i32) : i32 {\n\
             let mut total : i32 = 0;\n\
             for (i of 0..n) {\n\
                 total = total + a[i + i];\n\
             }\n\
             return total;\n\
         }\n",
        "f",
    );
    assert_eq!(h.prechecks.len(), 1);
    assert_eq!(strides(&h.prechecks[0]), vec![2]);
    assert_eq!(h.guards, vec![ELIDED]);
}

/// `base + i * K` with `const K`: `const_fold` hands the hoist the literal.
#[test]
fn test_loop_hoist_const_global_stride_is_the_literal() {
    let h = hoist(
        "const K : i32 = 4;\n\
         fn f(a : i32[], base : i32, n : i32) : i32 {\n\
             let mut total : i32 = 0;\n\
             for (i of 0..n) {\n\
                 total = total + a[base + i * K];\n\
             }\n\
             return total;\n\
         }\n",
        "f",
    );
    assert_eq!(h.prechecks.len(), 1);
    assert_eq!(strides(&h.prechecks[0]), vec![4]);
    assert_eq!(h.guards, vec![ELIDED]);
}

/// Two strides over one array are two groups, each with its own precheck.
#[test]
fn test_loop_hoist_two_strides_on_one_array_are_two_groups() {
    let h = hoist(
        "fn f(a : i32[], n : i32) : i32 {\n\
             let mut total : i32 = 0;\n\
             for (i of 0..n) {\n\
                 total = total + a[i];\n\
                 total = total + a[i * 4];\n\
             }\n\
             return total;\n\
         }\n",
        "f",
    );
    assert_eq!(h.prechecks.len(), 2);
    assert_eq!(h.guards, vec![ELIDED, ELIDED]);
}

/// Three reads through a cursor stepped once per iteration: one group, one
/// window `[0, 2]`, the cursor's stride.
#[test]
fn test_loop_hoist_cursor_window_is_one_precheck() {
    let h = hoist(
        "fn f(px : i32[], n : i32) : i32 {\n\
             let mut total : i32 = 0;\n\
             let mut source : i32 = 0;\n\
             for (i of 0..n) {\n\
                 total = total + px[source] + px[source + 1] + px[source + 2];\n\
                 source = source + 3;\n\
             }\n\
             return total;\n\
         }\n",
        "f",
    );
    assert_eq!(h.prechecks.len(), 1, "one group spans the three reads");
    let pre = &h.prechecks[0];
    assert_eq!(strides(pre), vec![3]);
    assert_eq!((pre.window.lo, pre.window.hi), (0, 2));
    assert_eq!(h.guards, vec![ELIDED, ELIDED, ELIDED]);
}

/// `out[pos++] = v`: the read is the cursor's value before the step.
#[test]
fn test_loop_hoist_post_increment_store_is_a_cursor() {
    let h = hoist(
        "fn f(mut out : i32[], n : i32) : i32 {\n\
             let mut pos : i32 = 0;\n\
             for (i of 0..n) {\n\
                 out[pos++] = i;\n\
             }\n\
             return pos;\n\
         }\n",
        "f",
    );
    assert_eq!(h.prechecks.len(), 1);
    assert_eq!(strides(&h.prechecks[0]), vec![1]);
    assert_eq!(h.guards, vec![ELIDED]);
}

/// `(y * 8 + x) * 16 + lane`: a product over a sum, across a nest of three
/// counted loops, prechecked once on the outermost.
#[test]
fn test_loop_hoist_nest_product_over_a_sum_is_one_precheck() {
    let h = hoist(
        "fn f(samples : i32[], lane : i32, rows : i32, cols : i32) : i32 {\n\
             let mut total : i32 = 0;\n\
             for (y of 0..rows) {\n\
                 for (x of 0..cols) {\n\
                     total = total + samples[(y * 8 + x) * 16 + lane];\n\
                 }\n\
             }\n\
             return total;\n\
         }\n",
        "f",
    );
    assert_eq!(h.prechecks.len(), 1, "the nest is prechecked once");
    assert_eq!(strides(&h.prechecks[0]), vec![128, 16]);
    assert_eq!(h.guards, vec![ELIDED]);
}

/// A local derived afresh each iteration from the counter is read through.
#[test]
fn test_loop_hoist_derived_local_is_read_through() {
    let h = hoist(
        "fn f(a : i32[], first : i32, n : i32) : i32 {\n\
             let mut total : i32 = 0;\n\
             for (lane of 0..n) {\n\
                 let mut at : i32 = first + lane * 64;\n\
                 total = total + a[at + 5];\n\
             }\n\
             return total;\n\
         }\n",
        "f",
    );
    assert_eq!(h.prechecks.len(), 1);
    assert_eq!(strides(&h.prechecks[0]), vec![64]);
    assert_eq!(h.guards, vec![ELIDED]);
}

/// An index running down the array is prechecked by its minimum.
#[test]
fn test_loop_hoist_negative_stride_is_prechecked() {
    let h = hoist(
        "fn f(a : i32[], n : i32) : i32 {\n\
             let mut total : i32 = 0;\n\
             for (i of 0..n) {\n\
                 total = total + a[n - 1 - i];\n\
             }\n\
             return total;\n\
         }\n",
        "f",
    );
    assert_eq!(h.prechecks.len(), 1);
    assert_eq!(strides(&h.prechecks[0]), vec![-1]);
    assert_eq!(h.guards, vec![ELIDED]);
}

/// A conditional access is covered only inside the window the unconditional
/// ones drew.
#[test]
fn test_loop_hoist_conditional_access_rides_only_inside_the_window() {
    let h = hoist(
        "fn f(a : i32[], n : i32) : i32 {\n\
             let mut total : i32 = 0;\n\
             for (i of 0..n) {\n\
                 total = total + a[i] + a[i + 2];\n\
                 if (total > 9) { total = total + a[i + 1]; }\n\
                 if (total > 99) { total = total + a[i + 3]; }\n\
             }\n\
             return total;\n\
         }\n",
        "f",
    );
    assert_eq!(h.prechecks.len(), 1);
    assert_eq!(h.guards, vec![ELIDED, ELIDED, ELIDED, CHECKED]);
}

/// An offset written only under a branch is no cursor and no invariant.
#[test]
fn test_loop_hoist_offset_written_under_a_branch_leaves_every_guard() {
    let h = hoist(
        "fn drift(a : i32[], base : i32, n : i32) : i32 {\n\
             let mut total : i32 = 0;\n\
             let mut at : i32 = base;\n\
             for (i of 0..n) {\n\
                 total = total + a[at + i];\n\
                 if (total > 3) { at = at + 1; }\n\
             }\n\
             return total;\n\
         }\n",
        "drift",
    );
    assert!(h.prechecks.is_empty(), "a written offset is not invariant");
    assert_eq!(h.guards, vec![CHECKED]);
}

#[test]
fn test_loop_hoist_counted_while_reads_its_first_value_at_the_preheader() {
    let h = hoist(
        "fn g(a : i32[], base : i32, n : i32) : i32 {\n\
             let mut total : i32 = 0;\n\
             let mut i : i32 = 0;\n\
             while (i < n) {\n\
                 total = total + a[base + i];\n\
                 i = i + 1;\n\
             }\n\
             return total;\n\
         }\n",
        "g",
    );
    assert_eq!(h.prechecks.len(), 1, "the while shape hoists like the for");
    assert!(matches!(
        h.prechecks[0].levels[0].first.kind,
        HirExprKind::Local(_)
    ));
    assert_eq!(h.guards, vec![ELIDED]);
}

/// A step of three past a bound of the induction's own width can jump its
/// maximum: the induction is not exact and the guard stays.
#[test]
fn test_loop_hoist_stepped_while_over_a_full_width_bound_keeps_its_guards() {
    let h = hoist(
        "fn g(a : i32[], n : i32) : i32 {\n\
             let mut total : i32 = 0;\n\
             let mut i : i32 = 0;\n\
             while (i < n) {\n\
                 total = total + a[i];\n\
                 i = i + 3;\n\
             }\n\
             return total;\n\
         }\n",
        "g",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// The same step under a bound that leaves room is exact: the precheck counts
/// the iterations the step really takes.
#[test]
fn test_loop_hoist_stepped_while_under_a_narrow_bound_is_prechecked() {
    let h = hoist(
        "fn g(a : i32[], n : i16) : i32 {\n\
             let mut total : i32 = 0;\n\
             let mut i : i32 = 0;\n\
             while (i < (n as i32)) {\n\
                 total = total + a[i];\n\
                 i = i + 3;\n\
             }\n\
             return total;\n\
         }\n",
        "g",
    );
    assert_eq!(h.prechecks.len(), 1);
    assert_eq!(h.prechecks[0].levels[0].step, 3);
    assert_eq!(h.guards, vec![ELIDED]);
}

/// `i: i8 < n: i32` wraps the induction before it can reach `n`.
#[test]
fn test_loop_hoist_while_narrower_than_its_bound_keeps_its_guards() {
    let h = hoist(
        "fn g(a : i32[], n : i32) : i32 {\n\
             let mut total : i32 = 0;\n\
             let mut i : i8 = 0 as i8;\n\
             while (i < n) {\n\
                 total = total + a[i];\n\
                 i = i + (1 as i8);\n\
             }\n\
             return total;\n\
         }\n",
        "g",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// An `i16` sum under an `i32` one: the narrow node wraps where the wide one
/// does not, and no single width describes the index.
#[test]
fn test_loop_hoist_mixed_width_index_keeps_its_guards() {
    let h = hoist(
        "fn f(a : i32[], off : i16, n : i32) : i32 {\n\
             let mut total : i32 = 0;\n\
             let mut c : i16 = off;\n\
             for (i of 0..n) {\n\
                 total = total + a[(c + (1 as i16)) as i32 + i];\n\
                 c = c + (1 as i16);\n\
             }\n\
             return total;\n\
         }\n",
        "f",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// An unsigned narrow index wraps into the valid range instead of below it: a
/// precheck would trap a program that never did.
#[test]
fn test_loop_hoist_unsigned_narrow_sum_keeps_its_guards() {
    let h = hoist(
        "fn f(a : i32[], off : u8, n : u8) : i32 {\n\
             let mut total : i32 = 0;\n\
             for (i of 0..n) {\n\
                 total = total + a[off + i];\n\
             }\n\
             return total;\n\
         }\n",
        "f",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

#[test]
fn test_loop_hoist_direct_access_starts_at_the_range_start() {
    let h = hoist(
        "fn at(a : i32[], n : i32) : i32 {\n\
             let mut total : i32 = 0;\n\
             for (i of 2..n) {\n\
                 total = total + a[i];\n\
             }\n\
             return total;\n\
         }\n",
        "at",
    );
    assert_eq!(h.prechecks.len(), 1, "the range is still prechecked once");
    assert!(matches!(
        h.prechecks[0].base.kind,
        HirExprKind::IntLiteral(2)
    ));
    assert_eq!(
        h.prechecks[0].index_limit, None,
        "a bare induction is exact"
    );
    assert_eq!(h.guards, vec![ELIDED]);
}
