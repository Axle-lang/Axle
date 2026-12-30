//! The loop bounds hoist against the programs that must defeat it: a body that
//! can leave early, a bound or an index another statement rewrites, a callee that
//! throws or stores the field an index reads, an array declared inside the
//! region, an index that reads another array. Each program is lowered through the
//! front end and the guard of every access, with the loop's precheck, is read back.
//!
//! Every refusal is paired with a twin that differs by the defeating statement
//! alone, so a refusal is read as the analysis refusing and not as a hoist that
//! never fires for an unrelated reason.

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

/// The hoist state of `source`'s `function`, with inlining and vectorisation held
/// off so the loop body keeps the `Call` and the shape each fixture names.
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

const ELIDED: BoundsCheckPolicy = BoundsCheckPolicy::Elided;
const CHECKED: BoundsCheckPolicy = BoundsCheckPolicy::Checked;

/// The induction step the step-two loops below advance by.
const PAIRED_STEP: u32 = 2;

/// The bound `i32::MAX`, spelled as the literal the source carries.
const I32_MAX_LITERAL: &str = "2147483647";

/// A literal bound with room under the maximum for a step of two.
const ROOM_UNDER_THE_MAXIMUM: &str = "1000";

const CURSOR: &str = r#"class Cursor {
    pub(file) limit : i32;
    pub(file) start : i32;
    pub(file) hits : i32;
    Cursor(l : i32) {
        self.limit = l;
        self.start = 0;
        self.hits = 0;
    }
    pub fn shrink(mut self) : i32 {
        self.limit = self.limit - 1;
        return self.limit;
    }
    pub fn advance(mut self) : i32 {
        self.start = self.start + 1;
        return self.start;
    }
    pub fn touch(mut self) : i32 {
        self.hits = self.hits + 1;
        return self.hits;
    }
}
"#;

fn with_cursor(body: &str) -> String {
    format!("{CURSOR}{body}")
}

/// A `break` before the access leaves the body on the iteration that takes it, so
/// the access is not one every iteration reaches and no precheck may speak for it.
#[test]
fn test_loop_hoist_break_before_the_access_keeps_the_guard() {
    let h = hoist(
        r#"fn f(a : i32[], n : i32) : i32 {
               var total : i32 = 0;
               for (i of 0..n) {
                   if (total > 9) { break; }
                   total = total + a[i];
               }
               return total;
           }"#,
        "f",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// The access is reached on the iterations before the `break`, but the body can
/// still be left early, and a precheck would trap an iteration the loop never runs.
#[test]
fn test_loop_hoist_break_after_the_access_keeps_the_guard() {
    let h = hoist(
        r#"fn f(a : i32[], n : i32) : i32 {
               var total : i32 = 0;
               for (i of 0..n) {
                   total = total + a[i];
                   if (total > 9) { break; }
               }
               return total;
           }"#,
        "f",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// A `continue` skips the access on the iteration it fires, so the access is not
/// unconditional.
#[test]
fn test_loop_hoist_continue_before_the_access_keeps_the_guard() {
    let h = hoist(
        r#"fn f(a : i32[], n : i32) : i32 {
               var total : i32 = 0;
               for (i of 0..n) {
                   if (i == 2) { continue; }
                   total = total + a[i];
               }
               return total;
           }"#,
        "f",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// The hoist state of a loop that runs `before`, reads `a[i]`, then runs `after`.
fn hoist_of_a_loop_around(before: &str, after: &str) -> Hoist {
    let source = format!(
        "fn f(a : i32[], n : i32) : i32 {{ var total : i32 = 0; \
         for (i of 0..n) {{ {before} total = total + a[i]; {after} }} return total; }}"
    );
    hoist(&source, "f")
}

/// An exit counts wherever it is written: in an arm of a `match`, and in one whose value
/// something reads.
#[test]
fn test_loop_hoist_an_exit_in_a_match_arm_keeps_the_guard() {
    let around = [
        ("match i { 4 => { return total; }, _ => { }, }", ""),
        ("match i { 4 => { break; }, _ => { }, }", ""),
        ("match i { 4 => { continue; }, _ => { }, }", ""),
        ("", "match i { 3 => { return total; }, _ => { }, }"),
        ("let k = match i { 4 => { return total; }, _ => 1, };", ""),
        ("let k = match i { 4 => { break; }, _ => 1, };", ""),
        (
            "total = total + match i { 4 => { return total; }, _ => 1, };",
            "",
        ),
    ];
    for (before, after) in around {
        let h = hoist_of_a_loop_around(before, after);
        assert!(h.prechecks.is_empty(), "{before} {after}");
        assert_eq!(h.guards, vec![CHECKED], "{before} {after}");
    }
}

/// The twin: arms that all go on to the rest of the iteration leave the loop its hoist.
#[test]
fn test_loop_hoist_a_match_no_arm_leaves_elides_the_guard() {
    let choice = "match i { 4 => { total = total + 2; }, _ => { }, }";
    for (before, after) in [(choice, ""), ("", choice)] {
        let h = hoist_of_a_loop_around(before, after);
        assert_eq!(h.prechecks.len(), 1, "{before} {after}");
    }
}

/// A `return` on the top level of the body ends the loop after its first
/// iteration, so the loop does not run the iterations its header promises.
#[test]
fn test_loop_hoist_top_level_return_in_the_body_keeps_the_guard() {
    let h = hoist(
        r#"fn f(a : i32[], n : i32) : i32 {
               var total : i32 = 0;
               for (i of 0..n) {
                   total = total + a[i];
                   return total;
               }
               return total;
           }"#,
        "f",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// An access only the `if` reaches is not one every iteration makes.
#[test]
fn test_loop_hoist_access_only_under_a_branch_keeps_the_guard() {
    let h = hoist(
        r#"fn f(a : i32[], n : i32) : i32 {
               var total : i32 = 0;
               for (i of 0..n) {
                   if (n > 2) { total = total + a[i]; }
               }
               return total;
           }"#,
        "f",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// The twin: the same access moved out of the branch is unconditional, so its
/// group is prechecked and the guard flips.
#[test]
fn test_loop_hoist_unconditional_access_beside_a_branch_elides_the_guard() {
    let h = hoist(
        r#"fn f(a : i32[], n : i32) : i32 {
               var total : i32 = 0;
               for (i of 0..n) {
                   total = total + a[i];
                   if (n > 2) { total = total + 1; }
               }
               return total;
           }"#,
        "f",
    );
    assert_eq!(h.prechecks.len(), 1);
    assert_eq!(h.guards, vec![ELIDED]);
}

/// Each arm reaches the access, neither arm is on every path: no arm's access
/// may ride a precheck.
#[test]
fn test_loop_hoist_access_in_both_arms_of_an_if_keeps_both_guards() {
    let h = hoist(
        r#"fn f(a : i32[], n : i32) : i32 {
               var total : i32 = 0;
               for (i of 0..n) {
                   if (total > 3) { total = total + a[i]; } else { total = total - a[i]; }
               }
               return total;
           }"#,
        "f",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED, CHECKED]);
}

/// The same `break` refusal, read through the `while` form: its body leaves the
/// loop early before the access.
#[test]
fn test_loop_hoist_while_break_before_the_access_keeps_the_guard() {
    let h = hoist(
        r#"fn g(a : i32[], n : i32) : i32 {
               var total : i32 = 0;
               var i : i32 = 0;
               while (i < n) {
                   if (total > 9) { break; }
                   total = total + a[i];
                   i = i + 1;
               }
               return total;
           }"#,
        "g",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// The bound `n` is rewritten inside the body, so the loop's limit is not the
/// value the precheck would read at the preheader.
#[test]
fn test_loop_hoist_while_bound_reassigned_in_the_body_keeps_the_guard() {
    let h = hoist(
        r#"fn g(a : i32[], n : i32) : i32 {
               var curN = n;
               var total : i32 = 0;
               var i : i32 = 0;
               while (i < curN) {
                   total = total + a[i];
                   curN = curN - 1;
                   i = i + 1;
               }
               return total;
           }"#,
        "g",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// The twin: the same loop with the bound never written is invariant and hoists.
#[test]
fn test_loop_hoist_while_bound_never_written_elides_the_guard() {
    let h = hoist(
        r#"fn g(a : i32[], n : i32) : i32 {
               var total : i32 = 0;
               var i : i32 = 0;
               while (i < n) {
                   total = total + a[i];
                   i = i + 1;
               }
               return total;
           }"#,
        "g",
    );
    assert_eq!(h.prechecks.len(), 1);
    assert_eq!(h.guards, vec![ELIDED]);
}

/// The bound is an element of an array the body stores into: the element store
/// leaves the binding alone, so only the read of the bound shows the bound moves.
#[test]
fn test_loop_hoist_while_bound_read_from_an_element_the_body_writes_hoists_nothing() {
    let h = hoist(
        r#"fn g(a : i32[], mut sizes : i32[]) : i32 {
               var total : i32 = 0;
               var i : i32 = 0;
               while (i < sizes[0]) {
                   total = total + a[i];
                   sizes[0] = sizes[0] - 1;
                   i = i + 1;
               }
               return total;
           }"#,
        "g",
    );
    assert!(h.prechecks.is_empty());
    // The array read the loop could have hoisted keeps its guard; a repeated
    // read of the bound element is dominated by the condition's own read.
    assert_eq!(&h.guards[..2], &[CHECKED, CHECKED], "{:?}", h.guards);
}

/// A bound copied into a local before the loop is a value the body never touches,
/// so a callee storing the field it came from does not move it.
#[test]
fn test_loop_hoist_bound_copied_before_the_loop_survives_a_field_store_by_a_callee() {
    let h = hoist(
        &with_cursor(
            r#"fn sum(a : i32[], mut c : Cursor) : i32 {
                   var total : i32 = 0;
                   var i : i32 = 0;
                   let bound : i32 = c.limit;
                   while (i < bound) {
                       total = total + a[i];
                       c.shrink();
                       i = i + 1;
                   }
                   return total;
               }"#,
        ),
        "sum",
    );
    assert_eq!(h.prechecks.len(), 1);
    assert_eq!(h.guards, vec![ELIDED]);
}

/// The bound field is rewritten by a statement of the body itself, not through a
/// callee: the direct store moves the bound every iteration.
#[test]
fn test_loop_hoist_bound_field_stored_directly_in_the_body_keeps_the_guard() {
    let h = hoist(
        &with_cursor(
            r#"fn sum(a : i32[], mut c : Cursor) : i32 {
                   var total : i32 = 0;
                   var i : i32 = 0;
                   while (i < c.limit) {
                       total = total + a[i];
                       c.limit = c.limit - 1;
                       i = i + 1;
                   }
                   return total;
               }"#,
        ),
        "sum",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// The index reads `c.start`, which a callee stores. The precheck would speak for
/// the start the first iteration saw, so the access keeps its guard.
#[test]
fn test_loop_hoist_index_field_stored_by_a_callee_keeps_the_guard() {
    let h = hoist(
        &with_cursor(
            r#"fn walk(a : i32[], mut c : Cursor, n : i32) : i32 {
                   var total : i32 = 0;
                   for (i of 0..n) {
                       total = total + a[c.start + i];
                       c.advance();
                   }
                   return total;
               }"#,
        ),
        "walk",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// The twin: the callee stores `hits`, which the index never reads, so the
/// index's start is invariant and the access hoists.
#[test]
fn test_loop_hoist_index_field_untouched_by_a_callee_elides_the_guard() {
    let h = hoist(
        &with_cursor(
            r#"fn walk(a : i32[], mut c : Cursor, n : i32) : i32 {
                   var total : i32 = 0;
                   for (i of 0..n) {
                       total = total + a[c.start + i];
                       c.touch();
                   }
                   return total;
               }"#,
        ),
        "walk",
    );
    assert_eq!(h.prechecks.len(), 1);
    assert_eq!(h.guards, vec![ELIDED]);
}

/// `d` and `c` are one object at run time: a store through `d` reaches the field
/// `c.limit` names, whichever receiver spells it.
#[test]
fn test_loop_hoist_bound_field_stored_through_another_receiver_keeps_the_guard() {
    let h = hoist(
        &with_cursor(
            r#"fn sum(a : i32[], c : Cursor, mut d : Cursor) : i32 {
                   var total : i32 = 0;
                   var i : i32 = 0;
                   while (i < c.limit) {
                       total = total + a[i];
                       d.shrink();
                       i = i + 1;
                   }
                   return total;
               }"#,
        ),
        "sum",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// The array is declared inside the body, so it does not exist at the preheader
/// where the precheck would read its length. A static array, so no release of the
/// buffer at the end of the body refuses the loop for another reason.
#[test]
fn test_loop_hoist_array_declared_inside_the_body_keeps_the_guard() {
    let h = hoist(
        r#"fn f(n : i32) : i32 {
               var total : i32 = 0;
               for (i of 0..n) {
                   let t : i32[4] = i32[4](1);
                   total = total + t[i];
               }
               return total;
           }"#,
        "f",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// The outer index `b[i]` is itself an access the loop reads, so the outer access
/// `a[...]` forms an index no canonical recurrence describes and keeps its guard,
/// while the inner `b[i]` is an ordinary strided read and is prechecked.
#[test]
fn test_loop_hoist_index_read_from_an_array_keeps_the_outer_guard_only() {
    let h = hoist(
        r#"fn f(a : i32[], b : i32[], n : i32) : i32 {
               var total : i32 = 0;
               for (i of 0..n) {
                   total = total + a[b[i]];
               }
               return total;
           }"#,
        "f",
    );
    assert_eq!(h.prechecks.len(), 1, "one precheck, for `b`");
    assert_eq!(h.guards, vec![CHECKED, ELIDED]);
}

/// A callee that may throw leaves the loop early on an iteration the precheck
/// would already have trapped for, so the call refuses the hoist.
#[test]
fn test_loop_hoist_call_to_a_throwing_callee_keeps_the_guard() {
    let h = hoist(
        r#"fn boom(x : i32) : i32 ! ArithmeticException {
               if (x > 100) { throw ArithmeticException("big"); }
               return x;
           }
           fn walk(a : i32[], n : i32) : i32 ! ArithmeticException {
               var total : i32 = 0;
               for (i of 0..n) {
                   total = total + a[i];
                   total = total + boom(i);
               }
               return total;
           }"#,
        "walk",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// The twin: a callee that cannot throw is a stable call, and the access hoists.
#[test]
fn test_loop_hoist_call_to_a_non_throwing_callee_elides_the_guard() {
    let h = hoist(
        r#"fn safe(x : i32) : i32 {
               return x;
           }
           fn walk(a : i32[], n : i32) : i32 ! ArithmeticException {
               var total : i32 = 0;
               for (i of 0..n) {
                   total = total + a[i];
                   total = total + safe(i);
               }
               return total;
           }"#,
        "walk",
    );
    assert_eq!(h.prechecks.len(), 1);
    assert_eq!(h.guards, vec![ELIDED]);
}

/// The bound `i32::MAX` with a step of two: the last step past the bound wraps the
/// induction, so the counted loop is not exact and nothing is prechecked.
#[test]
fn test_loop_hoist_while_bound_at_i32_max_with_a_wide_step_keeps_the_guard() {
    let source = format!(
        r#"fn f(a : i32[]) : i32 {{
               var total : i32 = 0;
               var i : i32 = 0;
               while (i < {I32_MAX_LITERAL}) {{
                   total = total + a[i];
                   i = i + {PAIRED_STEP};
               }}
               return total;
           }}"#
    );
    let h = hoist(&source, "f");
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// The twin: a literal bound with room under the maximum for the same step is
/// exact, and the precheck counts the step.
#[test]
fn test_loop_hoist_while_bound_with_room_under_the_maximum_elides_at_its_step() {
    let source = format!(
        r#"fn f(a : i32[]) : i32 {{
               var total : i32 = 0;
               var i : i32 = 0;
               while (i < {ROOM_UNDER_THE_MAXIMUM}) {{
                   total = total + a[i];
                   i = i + {PAIRED_STEP};
               }}
               return total;
           }}"#
    );
    let h = hoist(&source, "f");
    assert_eq!(h.prechecks.len(), 1);
    assert_eq!(h.prechecks[0].levels[0].step, PAIRED_STEP);
    assert_eq!(h.guards, vec![ELIDED]);
}

/// The induction steps only on some iterations: the body writes it twice, so the
/// step is not the one write the counted shape needs.
#[test]
fn test_loop_hoist_induction_stepped_on_some_iterations_keeps_the_guard() {
    let h = hoist(
        r#"fn f(a : i32[], n : i32) : i32 {
               var total : i32 = 0;
               var i : i32 = 0;
               while (i < n) {
                   total = total + a[i];
                   if (total > 3) { i = i + 2; }
                   i = i + 1;
               }
               return total;
           }"#,
        "f",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// The inner bound is the outer induction: the inner loop is its own counted
/// level whose limit is invariant for the inner loop's whole run, so its access
/// hoists against that limit.
#[test]
fn test_loop_hoist_triangular_inner_loop_elides_against_the_outer_induction() {
    let h = hoist(
        r#"fn f(a : i32[], n : i32) : i32 {
               var total : i32 = 0;
               for (i of 0..n) {
                   for (j of 0..i) {
                       total = total + a[j];
                   }
               }
               return total;
           }"#,
        "f",
    );
    assert_eq!(h.prechecks.len(), 1);
    assert_eq!(h.guards, vec![ELIDED]);
}

/// `k` is read from an array element, which has no canonical form, so `b[k]`
/// keeps its guard while the element read `a[i]` that feeds `k` is still hoisted.
#[test]
fn test_loop_hoist_index_derived_from_an_element_keeps_its_own_guard() {
    let h = hoist(
        r#"fn f(a : i32[], b : i32[], n : i32) : i32 {
               var total : i32 = 0;
               var k : i32 = 0;
               for (i of 0..n) {
                   k = a[i];
                   total = total + b[k];
               }
               return total;
           }"#,
        "f",
    );
    assert_eq!(h.prechecks.len(), 1, "one precheck, for `a`");
    assert_eq!(h.guards, vec![ELIDED, CHECKED]);
}

/// The right operand of `&&` runs only when the left one holds, so its access is
/// not one every iteration makes.
#[test]
fn test_loop_hoist_access_in_the_right_operand_of_and_keeps_the_guard() {
    let h = hoist(
        r#"fn f(a : i32[], n : i32) : i32 {
               var total : i32 = 0;
               for (i of 0..n) {
                   if (total >= 0 && a[i] > 0) { total = total + 1; }
               }
               return total;
           }"#,
        "f",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// A ternary arm runs only when its condition selects it.
#[test]
fn test_loop_hoist_access_in_a_ternary_arm_keeps_the_guard() {
    let h = hoist(
        r#"fn f(a : i32[], n : i32) : i32 {
               var total : i32 = 0;
               for (i of 0..n) {
                   let v : i32 = a[i] > 0 ? 1 : 0;
                   total = total + v;
               }
               return total;
           }"#,
        "f",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}

/// A store into a field array's element is an access like any other; it flips to
/// `Elided` with the precheck that covers it, since an element store leaves the
/// length of the array it writes alone.
#[test]
fn test_loop_hoist_element_store_into_a_field_array_elides_the_guard() {
    let h = hoist(
        r#"class Buf {
               pub(file) data : i32[];
               Buf(d : i32[]) {
                   self.data = d;
               }
           }
           fn fill(mut b : Buf, n : i32) : i32 {
               for (i of 0..n) {
                   b.data[i] = i;
               }
               return n;
           }"#,
        "fill",
    );
    assert_eq!(h.prechecks.len(), 1);
    assert_eq!(h.guards, vec![ELIDED]);
}

/// An inclusive `i <= n` reaches `n` itself, one past the last index of a
/// length-`n` array; the counted-loop recogniser takes only the strict forms, so
/// the loop is not counted and no precheck can stand in for its guards.
#[test]
fn test_loop_hoist_inclusive_while_bound_is_not_counted_and_keeps_the_guard() {
    let h = hoist(
        r#"fn f(a : i32[], n : i32) : i32 {
               var total : i32 = 0;
               var i : i32 = 0;
               while (i <= n) {
                   total = total + a[i];
                   i = i + 1;
               }
               return total;
           }"#,
        "f",
    );
    assert!(h.prechecks.is_empty());
    assert_eq!(h.guards, vec![CHECKED]);
}
