//! Bounds-check elision — which `arr[i]` was *proven* in range, and by what
//! argument.
//!
//! Four systems, each admitting a shape the previous cannot: `range` folds
//! per-value intervals, `bounds_dom` reuses a dominating identical guard,
//! `bounds_redundancy` a dominating affine offset, `relational` a difference
//! chain over a runtime length. All four write only [`Elided`]; an access none
//! proves keeps its guard.
//!
//! `accessor_coalesce` is the odd one out: it proves nothing, and instead opens
//! a bounded-read call under a `??` into the callee's own guard, so the check
//! that stays is not wrapped in a nullable.
//!
//! [`Elided`]: axle_hir_core::verdict::BoundsCheckPolicy::Elided

pub(crate) mod accessor_coalesce;
pub(crate) mod bounds_dom;
pub(crate) mod bounds_redundancy;
pub(crate) mod narrowing_roundtrip;
pub(crate) mod range;
pub(crate) mod relational;

#[cfg(test)]
mod adversarial_tests {
    //! Real-source probes of the four elision systems. Each program is lowered
    //! through the front end and the stamp is read off the function it names, so a
    //! claim is checked against what sema emits, not against a hand-built model. A
    //! probe that the analyses should refuse is paired with a twin they must elide:
    //! a probe that never sees a stamp would otherwise pass as a proof.

    use axle_hir_core::stamp::{PassId, Stamped};
    use axle_hir_core::verdict::BoundsCheckPolicy;

    use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_lvalue, HirVisit};

    use crate::tests::analyze_code_without_transforms;
    use crate::Transform;

    /// The program lowered as written. Inlining and dead-code removal are the two
    /// transforms that could move or delete the accesses a probe is about, so they
    /// are off and the stamp read back is the one on the source as spelled.
    fn lowered(source: &str) -> HirProgram {
        analyze_code_without_transforms(source, &[Transform::InlineTrivial, Transform::Dce])
            .expect("the probe program lowers without a diagnostic")
    }

    /// The user function `name`, or the method whose last segment is `name`.
    fn function_named<'a>(program: &'a HirProgram, name: &str) -> &'a HirFunction {
        let suffix = format!(".{name}");
        let mut candidates = program
            .iter_user_functions()
            .filter(|f| f.name == name || f.name.ends_with(&suffix));
        let found = candidates
            .next()
            .unwrap_or_else(|| panic!("no user function `{name}`"));
        assert!(
            candidates.next().is_none(),
            "`{name}` names more than one function"
        );
        found
    }

    /// Every read `arr[i]` and every element store `arr[i] = …` in `name`, in the
    /// order the walk reaches them, with the policy each carries. A store's target
    /// is an lvalue, not an expression, so both shapes are collected.
    fn checks_in(program: &HirProgram, name: &str) -> Vec<BoundsCheckPolicy> {
        struct Checks {
            policies: Vec<BoundsCheckPolicy>,
        }
        impl HirVisit for Checks {
            fn visit_expr(&mut self, expr: &HirExpr) {
                if let HirExprKind::Index(index) = &expr.kind {
                    self.policies.push(index.check.value);
                }
                walk_hir_expr(self, expr);
            }
            fn visit_lvalue(&mut self, lvalue: &HirLValue) {
                if let HirLValue::Index { check, .. } = lvalue {
                    self.policies.push(check.value);
                }
                walk_hir_lvalue(self, lvalue);
            }
        }
        let mut checks = Checks {
            policies: Vec::new(),
        };
        walk_hir_block(&mut checks, &function_named(program, name).body);
        checks.policies
    }

    /// The number of accesses in `name` that carry the elided policy.
    fn elided_count_in(program: &HirProgram, name: &str) -> usize {
        checks_in(program, name)
            .iter()
            .filter(|check| **check == BoundsCheckPolicy::Elided)
            .count()
    }

    /// The system each elided access in `name` names as its prover, in walk
    /// order. An access still guarded names nothing.
    fn provers_in(program: &HirProgram, name: &str) -> Vec<PassId> {
        struct Provers {
            passes: Vec<PassId>,
        }
        impl Provers {
            fn note(&mut self, check: &Stamped<BoundsCheckPolicy>) {
                if check.value == BoundsCheckPolicy::Elided {
                    self.passes.push(check.by);
                }
            }
        }
        impl HirVisit for Provers {
            fn visit_expr(&mut self, expr: &HirExpr) {
                if let HirExprKind::Index(index) = &expr.kind {
                    self.note(&index.check);
                }
                walk_hir_expr(self, expr);
            }
            fn visit_lvalue(&mut self, lvalue: &HirLValue) {
                if let HirLValue::Index { check, .. } = lvalue {
                    self.note(check);
                }
                walk_hir_lvalue(self, lvalue);
            }
        }
        let mut provers = Provers { passes: Vec::new() };
        walk_hir_block(&mut provers, &function_named(program, name).body);
        provers.passes
    }

    /// Each system records itself on the access it proved, so a guard that
    /// disappears can be traced to the proof it rests on.
    #[test]
    fn test_each_elision_system_names_itself_on_its_probe() {
        let p = lowered(
            r#"
fn probeLiteral() : i32 {
    let a : i32[8] = i32[8];
    return a[3];
}
fn probeDominated(i : i64) : i32 {
    let a : i32[8] = i32[8];
    let x : i32 = a[i];
    let y : i32 = a[i];
    return x + y;
}
fn probeRelational(a : i32[], n : i64) : i64 {
    var s : i64 = 0;
    if (n <= a.length) {
        for (var i : i64 = 0; i < n; i = i + 1) {
            s = s + (a[i] as i64);
        }
    }
    return s;
}
"#,
        );
        assert_eq!(provers_in(&p, "probeLiteral"), vec![PassId::Lowering]);
        assert_eq!(provers_in(&p, "probeDominated"), vec![PassId::BoundsDom]);
        assert_eq!(provers_in(&p, "probeRelational"), vec![PassId::Relational]);
    }

    // ---- relational: a C-style loop under a dominating length guard ----------

    #[test]
    fn test_relational_loop_under_length_guard_elides_the_access() {
        // The twin: `n <= a.length` dominates the loop and `i < n` bounds `i`, so
        // `a[i]` needs no guard. The shape the optimize sample pins.
        let p = lowered(
            r#"
fn probeCovered(a : i32[], n : i64) : i64 {
    var s : i64 = 0;
    if (n <= a.length) {
        for (var i : i64 = 0; i < n; i = i + 1) {
            s = s + (a[i] as i64);
        }
    }
    return s;
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeCovered"),
            vec![BoundsCheckPolicy::Elided]
        );
    }

    #[test]
    fn test_relational_narrow_counter_under_its_own_header_elides_the_access() {
        // The twin of the wrapping probe below: an `i32` counter compared against
        // an `i32` bound in its own width cannot step past its maximum, whatever
        // the width, so the lower half of the guard is provable.
        let p = lowered(
            r#"
fn probeNarrowGuarded(a : i32[], n : i32) : i64 {
    var s : i64 = 0;
    if (n as i64 <= a.length) {
        var i : i32 = 0;
        while (i < n) {
            s = s + (a[i] as i64);
            i = i + 1;
        }
    }
    return s;
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeNarrowGuarded"),
            vec![BoundsCheckPolicy::Elided]
        );
    }

    #[test]
    fn test_relational_narrow_counter_compared_in_a_wider_type_keeps_the_check() {
        // `i < n` is read in `i64`, so it says nothing about the `i8`'s own
        // maximum: the counter wraps to -128 and the guard still holds.
        let p = lowered(
            r#"
fn probeNarrowWraps(a : i32[], n : i64) : i64 {
    var s : i64 = 0;
    if (n <= a.length) {
        var i : i8 = 0;
        while (i < n) {
            s = s + (a[i] as i64);
            i += 1;
        }
    }
    return s;
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeNarrowWraps"),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_relational_narrow_counter_stepped_twice_keeps_the_check() {
        // The second step runs on a value the header never saw.
        let p = lowered(
            r#"
fn probeSteppedTwice(a : i32[], n : i32) : i64 {
    var s : i64 = 0;
    if (n as i64 <= a.length) {
        var i : i32 = 0;
        while (i < n) {
            s = s + (a[i] as i64);
            i += 1;
            i += 1;
        }
    }
    return s;
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeSteppedTwice"),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_relational_inclusive_bound_past_the_length_keeps_the_check() {
        // `i <= n` lets `i` reach `n == a.length`, one past the last element.
        let p = lowered(
            r#"
fn probeInclusive(a : i32[], n : i64) : i64 {
    var s : i64 = 0;
    if (n <= a.length) {
        for (var i : i64 = 0; i <= n; i = i + 1) {
            s = s + (a[i] as i64);
        }
    }
    return s;
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeInclusive"),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_relational_bound_grown_in_the_loop_keeps_the_check() {
        // The guard constrains `n` only until the body rebinds it: `n = n + 1`
        // lets `i` run past the length the guard measured.
        let p = lowered(
            r#"
fn probeGrownBound(a : i32[], n : i64) : i64 {
    var curN = n;
    var s : i64 = 0;
    if (curN <= a.length) {
        for (var i : i64 = 0; i < curN; i = i + 1) {
            s = s + (a[i] as i64);
            curN = curN + 1;
        }
    }
    return s;
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeGrownBound"),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_relational_array_reallocated_in_the_loop_keeps_the_check() {
        // `a = new i32[1]` replaces the buffer the guard measured; the next read
        // is against a one-element array.
        let p = lowered(
            r#"
fn probeReallocated(mut a : i32[], n : i64) : i64 {
    var curA = a;
    var s : i64 = 0;
    if (n <= curA.length) {
        for (var i : i64 = 0; i < n; i = i + 1) {
            curA = new i32[1];
            s = s + (curA[i] as i64);
        }
    }
    return s;
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeReallocated"),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    // ---- for-of over a length: the lowering-time bound ----------------------

    #[test]
    fn test_for_of_length_bound_of_the_same_array_elides() {
        // The twin: `for (i of 0..a.length)` bounds `i` by `a` itself.
        let p = lowered(
            r#"
fn probeForOfSame(a : i32[]) : i64 {
    var s : i64 = 0;
    for (i of 0..a.length) {
        s = s + (a[i] as i64);
    }
    return s;
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeForOfSame"),
            vec![BoundsCheckPolicy::Elided]
        );
    }

    #[test]
    fn test_for_of_array_reallocated_in_the_body_keeps_the_check() {
        // The range was taken from the old length; `a = new i32[1]` in the body
        // invalidates the bound before the read it would have covered.
        let p = lowered(
            r#"
fn probeForOfRealloc(mut a : i32[]) : i64 {
    var curA = a;
    var s : i64 = 0;
    for (i of 0..a.length) {
        curA = new i32[1];
        s = s + (curA[i] as i64);
    }
    return s;
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeForOfRealloc"),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    // ---- while over a dynamic array: the induction moves inside the body ----

    #[test]
    fn test_while_increment_before_the_read_keeps_the_check() {
        // The guard `i < n` holds before the increment; the read after it sees
        // `i == n`, which the array may not hold.
        let p = lowered(
            r#"
fn probeWhileIncrement(a : i32[], n : i64) : i64 {
    var s : i64 = 0;
    var i : i64 = 0;
    while (i < n) {
        i = i + 1;
        s = s + (a[i] as i64);
    }
    return s;
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeWhileIncrement"),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_while_decrement_below_zero_keeps_the_check() {
        // `i >= 0` holds before the decrement; the read after it can see `-1`.
        let p = lowered(
            r#"
fn probeWhileDecrement(a : i32[], n : i64) : i64 {
    var s : i64 = 0;
    var i : i64 = n;
    while (i >= 0) {
        i = i - 1;
        s = s + (a[i] as i64);
    }
    return s;
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeWhileDecrement"),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    // ---- static arrays: range and the dominating-guard system ---------------

    #[test]
    fn test_static_parameter_index_keeps_the_check() {
        // An unknown index into a fixed array: no range, no dominating guard.
        let p = lowered(
            r#"
fn probeStaticParam(i : i64) : i32 {
    let a : i32[8] = i32[8];
    return a[i];
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeStaticParam"),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_static_repeated_read_elides_the_second() {
        // The twin: the second read of `a[i]` is dominated by the first, which
        // ran on every path to it.
        let p = lowered(
            r#"
fn probeStaticTwice(i : i64) : i32 {
    let a : i32[8] = i32[8];
    let x : i32 = a[i];
    let y : i32 = a[i];
    return x + y;
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeStaticTwice"),
            vec![BoundsCheckPolicy::Checked, BoundsCheckPolicy::Elided]
        );
    }

    #[test]
    fn test_static_index_rebound_between_reads_keeps_the_check() {
        // `j = i + 1` changes the value the second read indexes with.
        let p = lowered(
            r#"
fn probeStaticRebound(i : i64) : i32 {
    var j : i64 = i;
    let a : i32[8] = i32[8];
    let x : i32 = a[j];
    j = i + 1;
    let z : i32 = a[j];
    return x + z;
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeStaticRebound"),
            vec![BoundsCheckPolicy::Checked, BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_static_element_store_keeps_the_index_proof() {
        // The positive twin of the rebinding case: `a[0] = 5` writes an element,
        // which moves neither the base, the index nor the length, so the read of
        // `a[i]` after it stays dominated by the first read.
        let p = lowered(
            r#"
fn probeStaticStoreKeeps(i : i64) : i32 {
    var a : i32[8] = i32[8];
    let x : i32 = a[i];
    a[0] = 5;
    let y : i32 = a[i];
    return x + y;
}
"#,
        );
        let checks = checks_in(&p, "probeStaticStoreKeeps");
        assert_eq!(checks.first(), Some(&BoundsCheckPolicy::Checked));
        assert_eq!(
            checks.last(),
            Some(&BoundsCheckPolicy::Elided),
            "the read after an element store is still dominated"
        );
    }

    // ---- a field-rooted array: the header proof and the call barrier --------

    const PROBE_CLASS_HEAD: &str = r#"
class Probe {
    buf : i64[];
    constructor() {
        self.buf = new i64[16];
    }
"#;

    #[test]
    fn test_field_read_twice_elides_the_second() {
        // The twin: `self.buf[i]` read twice with no write or call between.
        let source = format!(
            "{PROBE_CLASS_HEAD}{}",
            r#"
    pub fn probeTwice(self, i : i64) : i64 {
        let x : i64 = self.buf[i];
        let y : i64 = self.buf[i];
        return x + y;
    }
    pub fn regrow(mut self) : void {
        self.buf = new i64[32];
    }
}
"#
        );
        let p = lowered(&source);
        assert_eq!(
            checks_in(&p, "probeTwice"),
            vec![BoundsCheckPolicy::Checked, BoundsCheckPolicy::Elided]
        );
    }

    #[test]
    fn test_field_read_after_a_method_call_keeps_the_check() {
        // `regrow` replaces `self.buf`, so the second read indexes a new buffer
        // whose header the first guard never saw.
        let source = format!(
            "{PROBE_CLASS_HEAD}{}",
            r#"
    pub fn probeAcrossCall(mut self, i : i64) : i64 {
        let x : i64 = self.buf[i];
        self.regrow();
        let y : i64 = self.buf[i];
        return x + y;
    }
    pub fn regrow(mut self) : void {
        self.buf = new i64[32];
    }
}
"#
        );
        let p = lowered(&source);
        assert_eq!(
            checks_in(&p, "probeAcrossCall"),
            vec![BoundsCheckPolicy::Checked, BoundsCheckPolicy::Checked]
        );
    }

    // ---- branches: a proof lives in the region that made it -----------------

    #[test]
    fn test_read_in_a_branch_does_not_cover_the_read_after_the_join() {
        // The then arm may not run, so its read is not a proof for the read after
        // the join; the second read is the first one of its signature on the
        // path where the arm was skipped.
        let p = lowered(
            r#"
fn probeBranch(a : i32[], i : i64, c : i64) : i64 {
    var s : i64 = 0;
    if (c > 0) {
        s = a[i] as i64;
    }
    s = s + (a[i] as i64);
    return s;
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeBranch"),
            vec![BoundsCheckPolicy::Checked, BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_read_in_an_else_arm_keeps_the_check_after_the_join() {
        let p = lowered(
            r#"
fn probeElseJoin(a : i32[], i : i64, c : i64) : i64 {
    var s : i64 = 0;
    if (c > 0) {
        s = c;
    } else {
        s = a[i] as i64;
    }
    let t : i64 = a[i] as i64;
    return s + t;
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeElseJoin"),
            vec![BoundsCheckPolicy::Checked, BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_condition_read_covers_the_then_body_write() {
        // The dijkstra shape: `if (v < a[i]) { a[i] = v; }`. The condition runs
        // on every path, so its read dominates the store in the body and the
        // read after the `if` as well; an element store moves neither the array,
        // the index nor the length, so nothing invalidates the proof.
        let p = lowered(
            r#"
fn probeCondWrite(mut a : i32[], i : i64, v : i32) : i32 {
    if (v < a[i]) {
        a[i] = v;
    }
    return a[i];
}
"#,
        );
        assert_eq!(
            checks_in(&p, "probeCondWrite"),
            vec![
                BoundsCheckPolicy::Checked,
                BoundsCheckPolicy::Elided,
                BoundsCheckPolicy::Elided
            ]
        );
    }

    #[test]
    fn test_condition_read_covers_the_else_arm_read() {
        // The condition runs before either arm, so the else read is dominated by
        // the same guard; only one access in the function is elided.
        let p = lowered(
            r#"
fn probeCondElse(a : i32[], i : i64, c : i32) : i32 {
    var s : i32 = 0;
    if (a[i] > c) {
        s = 1;
    } else {
        s = a[i];
    }
    return s;
}
"#,
        );
        assert_eq!(elided_count_in(&p, "probeCondElse"), 1);
        assert_eq!(
            checks_in(&p, "probeCondElse"),
            vec![BoundsCheckPolicy::Checked, BoundsCheckPolicy::Elided]
        );
    }

    // ---- relational: an index masked by a literal against a prechecked length ---

    /// A read of `table[<index>]` under a dominating `table.length < <floor>`
    /// early return, the index being `<index>` over `src`'s elements.
    fn masked_read(index: &str, floor: u32) -> String {
        format!(
            r#"
fn probeMasked(src : i32[], table : f32[], i : i64) : f32 {{
    if (table.length < {floor}) {{ return 0.0; }}
    let p : i32 = src[0];
    let x : i32 = src[i];
    return table[{index}];
}}
"#
        )
    }

    #[test]
    fn test_relational_masked_index_under_a_length_floor_is_elided() {
        // `x & 255` lies in `[0, 255]` whatever `x` is, and `table.length >= 256`
        // holds on the path: both halves of the guard are discharged.
        for index in ["x & 255", "(x >>> 8) & 255", "255 & x", "(p >>> 16) & 0xFF"] {
            let p = lowered(&masked_read(index, 256));
            assert_eq!(
                provers_in(&p, "probeMasked"),
                vec![PassId::Relational],
                "{index}"
            );
        }
    }

    #[test]
    fn test_relational_masked_index_one_past_the_length_floor_keeps_its_guard() {
        // `table.length >= 255` leaves slot 255 out of range: the mask's ceiling is
        // 255 and an off-by-one in the proof would elide a trap that can fire.
        let p = lowered(&masked_read("x & 255", 255));
        assert_eq!(
            checks_in(&p, "probeMasked"),
            vec![
                BoundsCheckPolicy::Checked,
                BoundsCheckPolicy::Checked,
                BoundsCheckPolicy::Checked
            ]
        );
    }

    #[test]
    fn test_relational_masked_index_without_a_length_floor_keeps_its_guard() {
        let p = lowered(
            r#"
fn probeUnguarded(src : i32[], table : f32[], i : i64) : f32 {
    let x : i32 = src[i];
    return table[x & 255];
}
"#,
        );
        assert!(!checks_in(&p, "probeUnguarded").is_empty());
        assert_eq!(elided_count_in(&p, "probeUnguarded"), 0);
    }
}
