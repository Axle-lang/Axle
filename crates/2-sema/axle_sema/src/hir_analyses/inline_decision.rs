//! Stamp `HirFunction::inline_hint` for every function.
//!
//! One rule per tier, and each reads the count its own question needs:
//!
//! | tier | condition | why that count |
//! |---|---|---|
//! | `Always` | `inline fn`, or body ≤ [`INLINE_ALWAYS_STMT_THRESHOLD`] within the growth budget | at `-O0` nothing but `always-inline` runs, so this *is* the decision — there is no cost model behind it to weigh code growth against the call it removes |
//! | `Hint` | expanded ≤ [`INLINE_HINT_STMT_THRESHOLD`] | LLVM's cost model sees the body *after* its `Always` callees have landed in it, so that is the size worth suggesting on |
//! | `None` | anything larger | |
//! | `Never` | a body `branch_outline` split out of its caller, or one declared `@heat(cold)` | none — size is not the question: folding either back puts rarely-run code on a hot path (`inline fn` beside `@heat(cold)` is refused before this runs) |
//!
//! `inline fn` takes `Always` whatever the body measures: `Hint` only tilts
//! LLVM's cost model, which may decline, and the keyword is the language's only
//! spelling for "fold this" (a literal `stride` argument, say).
//!
//! The expanded count is [`super::inline_expansion`]'s: what a body becomes once
//! every `Always` callee is folded in. It does not decide the `Always` tier on
//! its own — a small body whose expansion is pathological is one `-O0` still
//! wants folded; it only bounds how often a larger one is folded (below).
//! `StringBuilder.append` reads as 6 statements and expands to 17, and
//! withdrawing its stamp is a large regression on an append-heavy program.
//!
//! What it *does* fix is the `Hint` tier, which used to count top-level
//! statements only. Two tiers then ranked the same body on two scales, and the
//! softer one ended up stricter than the harder one — reachable only by a body
//! whose nesting hid its size: `dijkstra_heap`'s `heap_pop` earned a hint from 5
//! top-level statements while measuring 20 of its own and expanding to 32. On one
//! scale the pair reads correctly — `heap_push` takes `Always` because its body is
//! smaller (10), `heap_pop` takes `Hint`.
//!
//! There is no shape recognition here. A `return <leaf>`, a `return g(args)`
//! wrapper and an `if (c) return X; return Y` all measure 1 to 4 statements, so
//! the body budget already covers them — and it covers them under the *same*
//! gates, where the shape test bypassed both: a trivial body using an arena took
//! `Always` and had its arena scope merged into every caller's.
//!
//! The body threshold is local — the callee's size — and says nothing of how
//! often it is folded. A body above [`INLINE_ALWAYS_UNCONDITIONAL_STMT_THRESHOLD`]
//! also answers to the global count: folded at every site, its expanded size
//! times the sites past the first must stay under [`INLINE_GROWTH_BUDGET`]
//! ([`inline_expansion::over_budget`]), else it takes `Hint`. A withdrawn body
//! is unfoldable for the expansion table too, so the tier and the size it
//! predicts read one predicate.
//!
//! [`INLINE_ALWAYS_UNCONDITIONAL_STMT_THRESHOLD`]: axle_common::limits::INLINE_ALWAYS_UNCONDITIONAL_STMT_THRESHOLD
//! [`INLINE_GROWTH_BUDGET`]: axle_common::limits::INLINE_GROWTH_BUDGET
//!
//! Note what this does **not** claim. A wrapper is judged by its own body, so
//! `return g(args)` is `Always` however large `g` is. Charging it what `g` brings
//! is what the expanded count would do, and measurement forbids it here: at `-O0`
//! that is the difference between a fold and a call, with nothing to weigh it
//! against.

use std::collections::HashSet;

use axle_common::limits::{INLINE_ALWAYS_STMT_THRESHOLD, INLINE_HINT_STMT_THRESHOLD};
use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::{FunctionId, Heat, HirFunction, HirProgram, InlineHint, Reason};

use crate::hir_analyses::call_graph;
use crate::hir_analyses::inline_expansion::{self, ExpandedSizes};

/// Build the direct-call cycle set once, then stamp `inline_hint` for
/// every function against it.
pub(crate) fn run(program: &mut HirProgram) {
    let recursive = call_graph::recursive_functions(program);
    let folded_by_size = inline_expansion::expanded_sizes(program, &recursive);
    let mut unfoldable = inline_expansion::over_budget(program, &recursive, &folded_by_size);
    unfoldable.extend(recursive);
    let sizes = inline_expansion::expanded_sizes(program, &unfoldable);
    for f in program.functions.iter_mut() {
        f.inline_hint = decide(f, &unfoldable, &sizes);
        // The same table, kept rather than dropped: codegen weighs a function's
        // share of backend work by it when it splits a program across codegen
        // units, and no other pass computes an expanded count. Saturating,
        // because a partition weight only needs an ordering — a body past
        // `u32::MAX` statements is the largest either way.
        f.expanded_size = expanded_size(f, &sizes).try_into().unwrap_or(u32::MAX);
    }
}

/// Per-function rule. `unfoldable` is the set of functions that can never be
/// `Always`: the members of a direct-call cycle ([`super::call_graph`] — LLVM
/// rejects `alwaysinline` on a recursive function) and the bodies over the
/// growth budget. Passed in (rather than recomputed per function) so `run`
/// builds it once, and so test fixtures can drive either case with an explicit
/// set.
///
/// `sizes` is the per-program expanded-count table; a function it does not name
/// falls back to its own body count, which is never the smaller answer.
///
/// The tiers and the count each reads are in the module header.
pub(super) fn decide(
    f: &HirFunction,
    unfoldable: &HashSet<FunctionId>,
    sizes: &ExpandedSizes,
) -> InlineHint {
    let hint = verdict(f, unfoldable, sizes);
    // Recorded on every path, `None` included: "why was this not inlined" has
    // no other answer than this function's source and a threshold constant.
    let fid = f.id;
    let expanded = expanded_size(f, sizes);
    let opaque = f.is_native || f.is_async;
    record(move || Decision {
        pass: "inline_decision",
        function: Some(fid),
        node: None,
        subject: Subject::Inline,
        outcome: match hint {
            InlineHint::Always => Outcome::Applied(Reason::NonRetainingAndCallerDominated),
            InlineHint::Hint => Outcome::Applied(Reason::ProvenBoundIsInert),
            InlineHint::None if opaque => Outcome::Declined(Blocker::BodyNotAnalysable),
            InlineHint::None => Outcome::Declined(Blocker::BodyTooLarge),
            InlineHint::Never if f.heat == Heat::Cold => Outcome::Declined(Blocker::DeclaredCold),
            InlineHint::Never => Outcome::Declined(Blocker::SplitOutOfItsCaller),
        },
        detail: format!("expanded body is {expanded} statement(s)"),
    });
    hint
}

/// `true` for a function that must keep its own body: a cold path split out of
/// its caller, or one the source declares `@heat(cold)`. Opening either at a
/// call site puts back in the hot path the code the split or the annotation
/// took out of it. `inline_trivial` reads the same answer, so the sema-side
/// substitution and the LLVM hint cannot disagree.
pub(crate) fn kept_out_of_line(f: &HirFunction) -> bool {
    f.split_from.is_some() || f.heat == Heat::Cold
}

/// The tier itself, with no recording — kept apart so the verdict reads as one
/// expression and the journal cannot change it.
fn verdict(f: &HirFunction, unfoldable: &HashSet<FunctionId>, sizes: &ExpandedSizes) -> InlineHint {
    if f.is_native || f.is_async {
        return InlineHint::None;
    }
    if kept_out_of_line(f) {
        return InlineHint::Never;
    }
    if folds_into_caller(f, unfoldable) {
        return InlineHint::Always;
    }
    // An `inline fn` reaches here only where folding was refused (a cycle, an
    // arena body); `Hint` is the strongest claim left, as it is for a body the
    // growth budget withdrew — whatever its expansion measures, since the
    // budget withdrew it for the sites it would be folded at, not for its size.
    let withdrawn =
        unfoldable.contains(&f.id) && f.body.stmt_count() <= INLINE_ALWAYS_STMT_THRESHOLD;
    if f.is_inline || withdrawn || expanded_size(f, sizes) <= INLINE_HINT_STMT_THRESHOLD {
        return InlineHint::Hint;
    }
    InlineHint::None
}

/// What the body reaches once every `Always` callee has been folded in,
/// computed once per program by [`inline_expansion`]. A function the table does
/// not name falls back to its own count — never a smaller answer.
fn expanded_size(f: &HirFunction, sizes: &ExpandedSizes) -> usize {
    sizes
        .get(&f.id)
        .copied()
        .unwrap_or_else(|| f.body.stmt_count())
}

/// `true` when `f`'s body lands in **every** caller — the `Always` tier, asked as
/// one question.
///
/// Granted to an explicit `inline fn` and to a body within
/// [`INLINE_ALWAYS_STMT_THRESHOLD`].
///
/// The readers of that tier ask it here. [`decide`] asks about the function
/// under judgement; [`super::inline_expansion`] asks whether one callee's body
/// arrives in its caller, which is the same predicate seen from the other end.
/// Written twice, the two can drift apart while each looks right on its own —
/// and then the tier that stamps `alwaysinline` and the budget that predicts the
/// stamped size disagree about what a body costs.
///
/// `alwaysinline` on a member of a direct-call cycle is an LLVM hard error, and
/// an arena body folded into its caller merges the two arena scopes; a native or
/// async body has no Axle-side body to fold at all, and a body
/// [`kept_out_of_line`] would undo the split or the annotation. The gates bind an
/// explicit `inline fn` too; [`verdict`] then gives it `Hint`. `unfoldable`
/// carries the cycle members and the bodies over the growth budget — never an
/// `inline fn` for the budget's reason, since the keyword is the author's own
/// measurement.
pub(super) fn folds_into_caller(f: &HirFunction, unfoldable: &HashSet<FunctionId>) -> bool {
    if f.is_native
        || f.is_async
        || f.uses_arena
        || kept_out_of_line(f)
        || unfoldable.contains(&f.id)
    {
        return false;
    }
    f.is_inline || f.body.stmt_count() <= INLINE_ALWAYS_STMT_THRESHOLD
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirCallTarget, HirStmt, HirStmtKind};

    use super::*;

    /// A body past **every** budget, so neither tier can fire on size and the
    /// `is_inline` escalation and the `None` fallback are isolated. Sized off
    /// the widest threshold rather than a literal, so raising a budget cannot
    /// quietly turn this into a `Hint` body and take the `None` case with it.
    fn large_body() -> HirBlock {
        let stmts = (0..(INLINE_HINT_STMT_THRESHOLD + 3))
            .map(|_| HirStmt::new(HirStmtKind::Break, Span::dummy()))
            .collect();
        HirBlock::new(stmts, Span::dummy())
    }

    /// Pairs with `test_decide_large_body_without_inline_is_none`: same body.
    #[test]
    fn test_decide_inline_keyword_on_large_body_is_always() {
        let f = HirFunction {
            body: large_body(),
            is_inline: true,
            ..Default::default()
        };
        assert_eq!(
            decide(&f, &HashSet::new(), &ExpandedSizes::new()),
            InlineHint::Always
        );
    }

    /// The expansion table and the growth budget ask this predicate; a cold body
    /// counted as folded would inflate its callers' sizes while `decide` keeps
    /// it out of line.
    #[test]
    fn test_folds_into_caller_small_cold_body_is_false() {
        let f = HirFunction {
            heat: Heat::Cold,
            ..Default::default()
        };
        assert!(!folds_into_caller(&f, &HashSet::new()));
    }

    /// `alwaysinline` on a cycle member is an LLVM hard error.
    #[test]
    fn test_decide_inline_keyword_on_cycle_is_hint() {
        let id = FunctionId::new(4);
        let f = HirFunction {
            id,
            body: large_body(),
            is_inline: true,
            ..Default::default()
        };
        let recursive = HashSet::from([id]);
        assert_eq!(
            decide(&f, &recursive, &ExpandedSizes::new()),
            InlineHint::Hint
        );
    }

    /// Folding would merge the two arena scopes.
    #[test]
    fn test_decide_inline_keyword_on_arena_body_is_hint() {
        let f = HirFunction {
            body: large_body(),
            is_inline: true,
            uses_arena: true,
            ..Default::default()
        };
        assert_eq!(
            decide(&f, &HashSet::new(), &ExpandedSizes::new()),
            InlineHint::Hint
        );
    }

    #[test]
    fn test_decide_large_body_without_inline_is_none() {
        let f = HirFunction {
            body: large_body(),
            ..Default::default()
        };
        assert_eq!(
            decide(&f, &HashSet::new(), &ExpandedSizes::new()),
            InlineHint::None
        );
    }

    #[test]
    fn test_decide_native_inline_stays_none() {
        let f = HirFunction {
            body: large_body(),
            is_inline: true,
            is_native: true,
            ..Default::default()
        };
        assert_eq!(
            decide(&f, &HashSet::new(), &ExpandedSizes::new()),
            InlineHint::None
        );
    }

    /// Shape 4: a small non-recursive, non-arena body with a loop (which
    /// shapes 1–3 never match) is stamped `Always` — the `-O0` lever.
    #[test]
    fn test_decide_small_loop_body_is_always() {
        let body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Break, Span::dummy()),
                HirStmt::new(HirStmtKind::Break, Span::dummy()),
            ],
            Span::dummy(),
        );
        let f = HirFunction {
            body,
            ..Default::default()
        };
        assert_eq!(
            decide(&f, &HashSet::new(), &ExpandedSizes::new()),
            InlineHint::Always
        );
    }

    /// A body small enough to be `Always` stays out of line once the source
    /// declares it `@heat(cold)`: the rare path must not land in its hot caller.
    #[test]
    fn test_decide_small_cold_body_is_never() {
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Break, Span::dummy())],
            Span::dummy(),
        );
        let f = HirFunction {
            body,
            heat: Heat::Cold,
            ..Default::default()
        };
        assert_eq!(
            decide(&f, &HashSet::new(), &ExpandedSizes::new()),
            InlineHint::Never
        );
    }

    /// The same small body, but the function sits on a call cycle: it must
    /// NOT be `Always` (LLVM rejects `alwaysinline` on a recursive fn).
    #[test]
    fn test_decide_small_body_on_cycle_is_not_always() {
        let id = FunctionId::new(3);
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Break, Span::dummy())],
            Span::dummy(),
        );
        let f = HirFunction {
            id,
            body,
            ..Default::default()
        };
        let recursive = HashSet::from([id]);
        assert_eq!(
            decide(&f, &recursive, &ExpandedSizes::new()),
            InlineHint::Hint
        );
    }

    /// A small `uses_arena` body is excluded from shape-4 `Always`
    /// (inlining could merge its arena scope and defeat the per-call
    /// reset) — it falls back to the size-based `Hint`.
    #[test]
    fn test_decide_small_arena_body_is_not_always() {
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Break, Span::dummy())],
            Span::dummy(),
        );
        let f = HirFunction {
            body,
            uses_arena: true,
            ..Default::default()
        };
        assert_eq!(
            decide(&f, &HashSet::new(), &ExpandedSizes::new()),
            InlineHint::Hint
        );
    }

    /// `return f(arg);` where `f` is the function itself (direct
    /// self-recursion) must NOT be stamped `Always` — `alwaysinline`
    /// on a self-recursive function is an LLVM hard error. The body is
    /// small, so it falls back to `Hint`, not `Always`.
    #[test]
    fn test_decide_direct_self_recursive_wrapper_is_not_always() {
        use axle_hir::{HirCallExpr, HirExpr, HirExprKind, HirNodeId, HirType};

        let self_id = FunctionId::new(7);
        let arg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(1),
        );
        let recursive_call = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(self_id),
                args: vec![arg],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(recursive_call)),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let f = HirFunction {
            id: self_id,
            body,
            return_type: HirType::I64,
            ..Default::default()
        };
        // The call graph places a direct self-recursive function on a
        // cycle; the cycle set (not the shape check) is what forbids
        // `Always` and keeps it at the size-based `Hint`.
        let recursive = HashSet::from([self_id]);
        assert_eq!(
            decide(&f, &recursive, &ExpandedSizes::new()),
            InlineHint::Hint
        );
    }

    /// The same thin-wrapper shape forwarding to a *different* function
    /// stays `Always` — only self-recursion is excluded.
    #[test]
    fn test_decide_thin_wrapper_to_other_fn_stays_always() {
        use axle_hir::{HirCallExpr, HirExpr, HirExprKind, HirNodeId, HirType};

        let self_id = FunctionId::new(7);
        let other = FunctionId::new(8);
        let arg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(1),
        );
        let call = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(other),
                args: vec![arg],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(call)), Span::dummy())],
            Span::dummy(),
        );
        let f = HirFunction {
            id: self_id,
            body,
            return_type: HirType::I64,
            ..Default::default()
        };
        assert_eq!(
            decide(&f, &HashSet::new(), &ExpandedSizes::new()),
            InlineHint::Always
        );
    }

    /// A trivial body that uses an arena must not claim `Always`.
    ///
    /// The shape test ran *before* the `uses_arena` gate, so a one-liner reaching
    /// into an arena was folded into every caller — merging the callee's arena
    /// scope into the caller's and defeating its per-call reset. The gates now
    /// apply to every candidate, because there is only one route to the tier.
    #[test]
    fn test_decide_trivial_arena_body_is_not_always() {
        let f = HirFunction {
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Break, Span::dummy())],
                Span::dummy(),
            ),
            uses_arena: true,
            ..Default::default()
        };
        let sizes = ExpandedSizes::from([(f.id, 1)]);
        assert_ne!(
            decide(&f, &HashSet::new(), &sizes),
            InlineHint::Always,
            "an arena body folded into its caller merges the two arena scopes"
        );
    }

    /// A body the growth budget withdrew is not folded, but stays suggested.
    #[test]
    fn test_decide_body_over_the_growth_budget_is_hint() {
        let f = HirFunction {
            id: FunctionId::new(3),
            body: HirBlock::new(
                (0..INLINE_ALWAYS_STMT_THRESHOLD)
                    .map(|_| HirStmt::new(HirStmtKind::Break, Span::dummy()))
                    .collect(),
                Span::dummy(),
            ),
            ..Default::default()
        };
        let sizes = ExpandedSizes::from([(f.id, INLINE_ALWAYS_STMT_THRESHOLD)]);
        assert_eq!(decide(&f, &HashSet::new(), &sizes), InlineHint::Always);
        let withdrawn = HashSet::from([f.id]);
        assert_eq!(decide(&f, &withdrawn, &sizes), InlineHint::Hint);
        // Withdrawn for the sites it would be folded at, not for its size: a
        // body whose expansion passes the hint threshold keeps the hint too.
        let grown = ExpandedSizes::from([(f.id, INLINE_HINT_STMT_THRESHOLD + 4)]);
        assert_eq!(decide(&f, &withdrawn, &grown), InlineHint::Hint);
    }

    /// The budget reads the number of sites: one caller costs nothing, many
    /// callers of a mid-sized body cost past it, and a tiny body is never
    /// charged.
    #[test]
    fn test_over_budget_counts_sites_past_the_first() {
        use axle_common::limits::INLINE_ALWAYS_UNCONDITIONAL_STMT_THRESHOLD;
        use axle_hir::{HirCallExpr, HirExpr, HirExprKind, HirNodeId, HirType};

        fn body(n: usize) -> HirBlock {
            HirBlock::new(
                (0..n)
                    .map(|_| HirStmt::new(HirStmtKind::Break, Span::dummy()))
                    .collect(),
                Span::dummy(),
            )
        }
        fn caller_of(id: u32, callee: FunctionId, calls: usize) -> HirFunction {
            let call = || {
                HirStmt::new(
                    HirStmtKind::Expression(HirExpr::new(
                        HirNodeId::new(0),
                        Span::dummy(),
                        HirType::Unit,
                        HirExprKind::Call(HirCallExpr {
                            target: HirCallTarget::Function(callee),
                            args: Vec::new(),
                            callee_span: Span::dummy(),
                            effect: Default::default(),
                        }),
                    )),
                    Span::dummy(),
                )
            };
            HirFunction {
                id: FunctionId::new(id),
                body: HirBlock::new((0..calls).map(|_| call()).collect(), Span::dummy()),
                ..Default::default()
            }
        }
        let mid = FunctionId::new(0);
        let tiny = FunctionId::new(1);
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            body: body(INLINE_ALWAYS_STMT_THRESHOLD),
            ..Default::default()
        });
        program.push_function(HirFunction {
            body: body(INLINE_ALWAYS_UNCONDITIONAL_STMT_THRESHOLD),
            ..Default::default()
        });
        let many = axle_common::limits::INLINE_GROWTH_BUDGET;
        program.push_function(caller_of(2, mid, many));
        program.push_function(caller_of(3, tiny, many));
        let recursive = HashSet::new();
        let sizes = inline_expansion::expanded_sizes(&program, &recursive);
        let withdrawn = inline_expansion::over_budget(&program, &recursive, &sizes);
        assert!(withdrawn.contains(&mid), "{withdrawn:?}");
        assert!(!withdrawn.contains(&tiny), "a tiny body is never charged");

        let mut once = HirProgram::new();
        once.push_function(HirFunction {
            body: body(INLINE_ALWAYS_STMT_THRESHOLD),
            ..Default::default()
        });
        once.push_function(caller_of(1, mid, 1));
        let sizes = inline_expansion::expanded_sizes(&once, &recursive);
        assert!(inline_expansion::over_budget(&once, &recursive, &sizes).is_empty());
    }

    /// The two tiers rank one body on one scale, so the softer tier can never be
    /// the stricter one: any body `Always` accepts, `Hint` accepts too.
    #[test]
    fn test_decide_always_bodies_are_a_subset_of_hint_bodies() {
        for n in 0..=INLINE_HINT_STMT_THRESHOLD + 4 {
            let f = HirFunction {
                body: HirBlock::new(
                    (0..n)
                        .map(|_| HirStmt::new(HirStmtKind::Break, Span::dummy()))
                        .collect(),
                    Span::dummy(),
                ),
                ..Default::default()
            };
            let sizes = ExpandedSizes::from([(f.id, n)]);
            let tier = decide(&f, &HashSet::new(), &sizes);
            if n <= INLINE_ALWAYS_STMT_THRESHOLD {
                assert_eq!(tier, InlineHint::Always, "body of {n} statements");
            } else if n <= INLINE_HINT_STMT_THRESHOLD {
                assert_eq!(tier, InlineHint::Hint, "body of {n} statements");
            } else {
                assert_eq!(tier, InlineHint::None, "body of {n} statements");
            }
        }
    }
}
