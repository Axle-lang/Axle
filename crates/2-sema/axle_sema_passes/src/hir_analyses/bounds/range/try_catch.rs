//! The environments a `try` statement's handlers and `finally` start from.
//!
//! A throw can leave a `try` block at any statement, so no single program
//! point stands for "where the handler was entered from".
//!
//! What is known at every such point is that a local the block never writes
//! still holds its pre-`try` value; the entry states here are the pre-`try`
//! environment with everything else forgotten.
//!
//! Entry: `env` is the state before the `try`. Exit: the state after the whole
//! statement on the fall-through path, with every loop jump out of it already
//! handed to the enclosing loop.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_interval::Interval;

use axle_hir::stmt::HirTryCatchStmt;

use crate::hir_analyses::range::env::{env_set, join_env, Env};
use crate::hir_analyses::range::interp::exec_block;
use crate::hir_analyses::range::jumps::{collect_jumps, forward_through_finally};
use crate::hir_analyses::range::{RangeCtx, RangeMode};

/// Interpret a `try` / `catch` / `finally`.
///
/// A throw can leave the `try` block at any point, and at every such point a
/// local the block never writes still holds its pre-`try` value while any
/// other may hold anything. A handler therefore starts from the pre-`try`
/// environment with the block's written locals forgotten.
///
/// The same reasoning over the handlers too covers every way into the `finally`
/// — fall-through, an exception nothing catches, a `return`, a loop jump — so
/// the `finally` is stamped under that state joined with the fall-through one,
/// and each loop jump reaches its target only after the `finally` has run on
/// it.
pub(super) fn exec_try_catch(
    ctx: &RangeCtx,
    tc: &mut HirTryCatchStmt,
    env: Env,
    mode: RangeMode,
) -> Env {
    let mut written = tc.try_block.binding_writes().locals;
    let thrown = forget(ctx, &env, &written);
    let (merged, jumps) = collect_jumps(ctx, || {
        let mut merged = exec_block(ctx, &mut tc.try_block, env.clone(), mode);
        for clause in &mut tc.catches {
            let handled = exec_block(ctx, &mut clause.body, thrown.clone(), mode);
            merged = join_env(&merged, &handled);
        }
        merged
    });
    let Some(finally) = &mut tc.finally_block else {
        forward_through_finally(ctx, jumps, |state| state);
        return merged;
    };
    for clause in &tc.catches {
        written.extend(clause.body.binding_writes().locals);
    }
    let escaped = forget(ctx, &env, &written);
    forward_through_finally(ctx, jumps, |state| {
        exec_block(ctx, finally, state, RangeMode::Measure)
    });
    let _ = exec_block(ctx, finally, join_env(&merged, &escaped), mode);
    exec_block(ctx, finally, merged, RangeMode::Measure)
}

/// `env` with every local in `written` back to ⊤, and every expression over one of
/// them forgotten with it: a write the block may have made is a write the
/// handler cannot rule out.
fn forget(ctx: &RangeCtx, env: &Env, written: &HashSet<LocalId>) -> Env {
    let mut out = env.clone();
    for id in written {
        env_set(&mut out, ctx, *id, Interval::top());
    }
    out
}

#[cfg(test)]
mod tests {
    use axle_hir_core::verdict::BoundsCheckPolicy;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    use crate::tests::analyze_code_without_transforms;
    use crate::Transform;

    /// The bounds policy of every `arr[i]` read, in body order.
    struct IndexReads(Vec<BoundsCheckPolicy>);

    impl HirVisit for IndexReads {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Index(i) = &expr.kind {
                self.0.push(i.check.value);
            }
            walk_hir_expr(self, expr);
        }
    }

    /// The policies of the reads in `function` of `source`, lowered through the
    /// front end. Inlining and vectorisation are held off so the handler and the
    /// `finally` keep the shape each fixture writes.
    fn index_read_checks(source: &str, function: &str) -> Vec<BoundsCheckPolicy> {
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
        let mut reads = IndexReads(Vec::new());
        reads.visit_block(&f.body);
        reads.0
    }

    /// The throw leaves the `try` after the write, so the handler runs with
    /// `i = 100`; a handler that starts from the pre-`try` value would elide a
    /// read that is out of bounds.
    #[test]
    fn test_try_catch_write_before_the_throw_is_not_carried_into_the_handler() {
        let checks = index_read_checks(
            r#"fn f() : i32 {
                   let arr : i32[8] = i32[8](0);
                   var i : i32 = 0;
                   try {
                       i = 100;
                       throw RuntimeException("x");
                   } catch e : RuntimeException {
                       return arr[i];
                   }
                   return 0;
               }"#,
            "f",
        );
        assert_eq!(checks, vec![BoundsCheckPolicy::Checked]);
    }

    /// The twin: a local the `try` never writes still holds its pre-`try` value in
    /// the handler, so the same read is in bounds and is elided. Without this a
    /// handler that forgot every local would pass the test above for the wrong
    /// reason.
    #[test]
    fn test_try_catch_local_the_try_never_writes_keeps_its_value_in_the_handler() {
        let checks = index_read_checks(
            r#"fn f() : i32 {
                   let arr : i32[8] = i32[8](0);
                   let i : i32 = 3;
                   var out : i32 = 0;
                   try {
                       out = 1;
                       throw RuntimeException("x");
                   } catch e : RuntimeException {
                       return arr[i];
                   }
                   return out;
               }"#,
            "f",
        );
        assert_eq!(checks, vec![BoundsCheckPolicy::Elided]);
    }

    /// A handler is interpreted in the stamping round like any other block: an
    /// index it proves in bounds is elided, so the handler is not a region the
    /// pass skips.
    #[test]
    fn test_try_catch_handler_index_proven_in_bounds_is_elided() {
        let checks = index_read_checks(
            r#"fn f() : i32 {
                   let arr : i32[8] = i32[8](0);
                   var k : i32 = 0;
                   var out : i32 = 0;
                   try {
                       throw RuntimeException("x");
                   } catch e : RuntimeException {
                       k = 7;
                       out = arr[k];
                   }
                   return out;
               }"#,
            "f",
        );
        assert_eq!(checks, vec![BoundsCheckPolicy::Elided]);
    }

    /// The `try` writes `i` and may throw before its last write, so the `finally`
    /// is entered with `i = 9` on the escaping path. The escape state forgets what
    /// the block wrote, so the read keeps its guard.
    #[test]
    fn test_try_catch_finally_entered_by_an_escape_after_a_write_keeps_the_index_checked() {
        let checks = index_read_checks(
            r#"fn f(flag : bool) : i32 ! RuntimeException {
                   let arr : i32[8] = i32[8](0);
                   var i : i32 = 0;
                   var out : i32 = 0;
                   try {
                       i = 9;
                       if (flag) { throw RuntimeException("x"); }
                       i = 3;
                   } finally {
                       out = arr[i];
                   }
                   return out;
               }"#,
            "f",
        );
        assert_eq!(checks, vec![BoundsCheckPolicy::Checked]);
    }

    /// The twin for the `finally`: a local nothing in the block writes holds the
    /// same value on every route into the `finally`, so its read is elided. This
    /// is what keeps the `finally` stamped at all.
    #[test]
    fn test_try_catch_finally_index_on_an_unwritten_local_is_elided() {
        let checks = index_read_checks(
            r#"fn f() : i32 ! RuntimeException {
                   let arr : i32[8] = i32[8](0);
                   let k : i32 = 2;
                   var out : i32 = 0;
                   try {
                       out = 1;
                       throw RuntimeException("x");
                   } finally {
                       out = arr[k];
                   }
                   return out;
               }"#,
            "f",
        );
        assert_eq!(checks, vec![BoundsCheckPolicy::Elided]);
    }

    /// A write made by a loop inside the `try` is a write of the block as much as
    /// a straight-line one: the loop leaves `i = 9`, and the handler must not see
    /// the pre-`try` `i = 0`.
    #[test]
    fn test_try_catch_loop_writing_the_index_inside_try_is_forgotten_in_the_handler() {
        let checks = index_read_checks(
            r#"fn f() : i32 {
                   let arr : i32[8] = i32[8](0);
                   var i : i32 = 0;
                   var out : i32 = 0;
                   try {
                       while (i < 9) { i = i + 1; }
                       throw RuntimeException("x");
                   } catch e : RuntimeException {
                       out = arr[i];
                   }
                   return out;
               }"#,
            "f",
        );
        assert_eq!(checks, vec![BoundsCheckPolicy::Checked]);
    }

    /// A write inside a nested `try` reaches the outer handler: the outer block's
    /// written set covers its inner blocks, so the outer handler forgets `i`.
    #[test]
    fn test_try_catch_nested_try_write_is_forgotten_in_the_outer_handler() {
        let checks = index_read_checks(
            r#"fn f() : i32 {
                   let arr : i32[8] = i32[8](0);
                   var i : i32 = 0;
                   var out : i32 = 0;
                   try {
                       try {
                           i = 9;
                           throw RuntimeException("a");
                       } catch inner : RuntimeException {
                           out = 1;
                       }
                       throw RuntimeException("b");
                   } catch outer : RuntimeException {
                       out = arr[i];
                   }
                   return out;
               }"#,
            "f",
        );
        assert_eq!(checks, vec![BoundsCheckPolicy::Checked]);
    }

    /// The write sits under a branch that throws, so the handler may run with the
    /// write done and the reassignment after it not yet made: the write is
    /// forgotten, and the read keeps its guard.
    #[test]
    fn test_try_catch_conditional_throw_after_a_write_keeps_the_handler_index_checked() {
        let checks = index_read_checks(
            r#"fn f(flag : bool) : i32 {
                   let arr : i32[8] = i32[8](0);
                   var i : i32 = 0;
                   var out : i32 = 0;
                   try {
                       i = 9;
                       if (flag) { throw RuntimeException("x"); }
                       i = 3;
                   } catch e : RuntimeException {
                       out = arr[i];
                   }
                   return out;
               }"#,
            "f",
        );
        assert_eq!(checks, vec![BoundsCheckPolicy::Checked]);
    }
}
