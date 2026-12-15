//! Stamp `HirFunction::inline_hint` for every function.
//!
//! One rule per tier, each reading the count its own question needs:
//!
//! | tier | condition | why that count |
//! |---|---|---|
//! | `Always` | `@inline(always)` or a demanded fold (`InlineRequest::Demanded`), or body ≤ [`INLINE_ALWAYS_STMT_THRESHOLD`] within the growth budget | sema's *offer*, not the verdict: codegen forces it only at `-O0`, where no pass runs, and for a requested fold (`@inline(always)` or `InlineRequest::Demanded`); from `-O1` it is an `inlinehint` the cost model weighs against the call it removes |
//! | `Hint` | expanded ≤ [`INLINE_HINT_STMT_THRESHOLD`] | LLVM's cost model sees the body *after* its `Always` callees have landed in it, so that is the size worth suggesting on |
//! | `None` | anything larger | |
//! | `Never` | a body `branch_outline` split out of its caller, or one declared `@heat(cold)` or `@inline(never)` | none — size is not the question: folding either back puts rarely-run code on a hot path |
//!
//! The body threshold is local — the callee's size — and a body above
//! [`INLINE_ALWAYS_UNCONDITIONAL_STMT_THRESHOLD`] also answers to the global
//! count: folded at every site, its expanded size times the sites past the first
//! must stay under [`INLINE_GROWTH_BUDGET`] ([`inline_expansion::over_budget`]),
//! else it takes `Hint`. A withdrawn body is unfoldable for the expansion table
//! too, so the tier and the size it predicts read one predicate.
//!
//! There is no shape recognition: a `return <leaf>`, a `return g(args)` wrapper
//! and an `if (c) return X; return Y` all measure few enough for the body budget,
//! which covers them under the *same* gates a shape test would have bypassed.
//!
//! Entry: a whole [`HirProgram`] with `call_graph` and `inline_expansion` built.
//! Exit: [`HirFunction::inline_hint`] on every function, read by codegen when it
//! chooses whether to emit a call or the callee's body inline. `Never` is the
//! only tier that removes a fold LLVM would otherwise make on its own, so it is
//! reserved for the two cases where size is not the question.
//!
//! [`INLINE_ALWAYS_UNCONDITIONAL_STMT_THRESHOLD`]: axle_common::limits::INLINE_ALWAYS_UNCONDITIONAL_STMT_THRESHOLD
//! [`INLINE_GROWTH_BUDGET`]: axle_common::limits::INLINE_GROWTH_BUDGET

use std::collections::HashSet;

use axle_common::limits::{INLINE_ALWAYS_STMT_THRESHOLD, INLINE_HINT_STMT_THRESHOLD};
use axle_hir_core::ids::FunctionId;
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::{Heat, InlineHint, InlineRequest};

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use crate::hir_analyses::call_graph;
use crate::hir_analyses::inline_expansion::{self, ExpandedSizes};

/// The schedule row's label, shared by the row and the decision journal.
pub(crate) const PASS_NAME: &str = "inline_decision";

/// Build the direct-call cycle set once, then stamp `inline_hint` for
/// every function against it.
pub(crate) fn run(program: &mut HirProgram) {
    let recursive = call_graph::recursive_functions(program);
    let folded_by_size = inline_expansion::expanded_sizes(program, &recursive);
    let mut unfoldable = inline_expansion::over_budget(program, &recursive, &folded_by_size);
    unfoldable.extend(recursive);
    let sizes = inline_expansion::expanded_sizes(program, &unfoldable);
    for f in program.functions.iter_mut() {
        let hint = decide(f, &unfoldable, &sizes);
        f.set_inline_hint(hint);
        // The same table, kept rather than dropped: codegen weighs a function's share
        // of backend work by it when splitting across codegen units, and no other pass
        // computes an expanded count. Saturating — a partition weight only needs an
        // ordering, and a body past `u32::MAX` statements is the largest either way.
        f.expanded_size = expanded_size(f, &sizes).try_into().unwrap_or(u32::MAX);
    }
}

/// Per-function rule. `unfoldable` is the set of functions that can never be
/// `Always`: the members of a direct-call cycle ([`crate::hir_analyses::call_graph`] — LLVM
/// rejects `alwaysinline` on a recursive function) and the bodies over the
/// growth budget. Passed in (rather than recomputed per function) so `run`
/// builds it once, and so test fixtures can drive either case with an explicit
/// set.
///
/// `sizes` is the per-program expanded-count table; a function it does not name
/// falls back to its own body count, which is never the smaller answer.
///
/// The tiers and the count each reads are in the module header.
pub(in crate::hir_analyses) fn decide(
    f: &HirFunction,
    unfoldable: &HashSet<FunctionId>,
    sizes: &ExpandedSizes,
) -> InlineHint {
    let Verdict { hint, applied } = verdict(f, unfoldable, sizes);
    // Recorded on every path, a body kept out of line included: "why was this
    // not inlined" has no other answer than this function's source and a
    // threshold constant.
    let fid = f.id;
    let expanded = expanded_size(f, sizes);
    record(move || Decision {
        pass: PASS_NAME,
        function: Some(fid),
        node: None,
        subject: Subject::Inline,
        outcome: match applied {
            Some(reason) => Outcome::Applied(reason),
            None => Outcome::Declined(decline_blocker(f)),
        },
        detail: format!("expanded body is {expanded} statement(s)"),
    });
    hint
}

/// A tier, and — where the body is folded — the rule that folded it.
///
/// The two are computed together so the recorded rule cannot drift from the
/// tier: a size rule that moves here moves the reason with it.
struct Verdict {
    hint: InlineHint,
    /// The rule behind an `Always` or `Hint`. `None` for a body kept out of
    /// line, whose blocker [`decline_blocker`] derives from what kept it.
    applied: Option<Reason>,
}

/// The tier itself, with no recording — kept apart so the decision reads as one
/// expression and the journal cannot change it.
fn verdict(f: &HirFunction, unfoldable: &HashSet<FunctionId>, sizes: &ExpandedSizes) -> Verdict {
    if f.is_native || f.is_async {
        return Verdict {
            hint: InlineHint::None,
            applied: None,
        };
    }
    if f.is_kept_out_of_line() {
        return Verdict {
            hint: InlineHint::Never,
            applied: None,
        };
    }
    if folds_into_caller(f, unfoldable) {
        let reason = match f.inline_request {
            InlineRequest::Always => Reason::AuthoredInlineAlways,
            InlineRequest::Demanded => Reason::DemandedInlineAlways,
            InlineRequest::Unmarked | InlineRequest::Never => {
                Reason::BodyWithinUnconditionalInlineThreshold
            }
        };
        return Verdict {
            hint: InlineHint::Always,
            applied: Some(reason),
        };
    }
    // Reachable only where folding was refused. A demanded fold stays the
    // strongest claim left, whether the author wrote `@inline(always)` or the
    // compiler asked it of a copy it made; a body that measures within the
    // unconditional threshold yet sits in `unfoldable` — a call-cycle member,
    // or a fold the growth budget withdrew — is hinted; anything else is hinted
    // only for measuring small.
    let refused_demand = match f.inline_request {
        InlineRequest::Always => Some(Reason::AuthoredInlineAlwaysFoldRefused),
        InlineRequest::Demanded => Some(Reason::DemandedInlineFoldRefused),
        InlineRequest::Unmarked | InlineRequest::Never => None,
    };
    if let Some(rule) = refused_demand {
        return Verdict {
            hint: InlineHint::Hint,
            applied: Some(rule),
        };
    }
    let held_by_a_gate =
        unfoldable.contains(&f.id) && f.body.stmt_count() <= INLINE_ALWAYS_STMT_THRESHOLD;
    if held_by_a_gate {
        return Verdict {
            hint: InlineHint::Hint,
            applied: Some(Reason::BodyWithinAlwaysThresholdHeldToHint),
        };
    }
    if expanded_size(f, sizes) <= INLINE_HINT_STMT_THRESHOLD {
        return Verdict {
            hint: InlineHint::Hint,
            applied: Some(Reason::BodyWithinHintThreshold),
        };
    }
    Verdict {
        hint: InlineHint::None,
        applied: None,
    }
}

/// The premise a body kept out of line lacked.
///
/// Reached only where [`verdict`] records no rule: a native or async body, a
/// body an annotation keeps out of line, or one too large for either tier.
fn decline_blocker(f: &HirFunction) -> Blocker {
    if f.is_native || f.is_async {
        Blocker::BodyNotAnalysable
    } else if f.heat == Heat::Cold {
        Blocker::DeclaredCold
    } else if f.inline_request == InlineRequest::Never {
        Blocker::DeclaredNeverInline
    } else if f.split_from.is_some() {
        Blocker::SplitOutOfItsCaller
    } else {
        Blocker::BodyTooLarge
    }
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
/// Granted to a requested fold (`@inline(always)` or a demanded
/// [`InlineRequest::Demanded`]) and to a body within
/// [`INLINE_ALWAYS_STMT_THRESHOLD`].
///
/// The readers of that tier ask it here. [`decide`] asks about the function
/// under judgement; [`crate::hir_analyses::inline_expansion`] asks whether one callee's body
/// arrives in its caller, which is the same predicate seen from the other end.
/// Written twice, the two can drift apart while each looks right on its own —
/// and then the tier that stamps `alwaysinline` and the budget that predicts the
/// stamped size disagree about what a body costs.
///
/// `alwaysinline` on a member of a direct-call cycle is an LLVM hard error, and
/// an arena body folded into its caller merges the two arena scopes; a native or
/// async body has no Axle-side body to fold at all, and a body
/// [`HirFunction::is_kept_out_of_line`] would undo the split or the annotation. The gates bind
/// a requested fold too; [`verdict`] then gives it `Hint`. `unfoldable` carries
/// the cycle members and the bodies over the growth budget — never a requested
/// one for the budget's reason, since the request is a stated measurement.
pub(in crate::hir_analyses) fn folds_into_caller(
    f: &HirFunction,
    unfoldable: &HashSet<FunctionId>,
) -> bool {
    if f.is_native
        || f.is_async
        || f.uses_arena
        || f.is_kept_out_of_line()
        || unfoldable.contains(&f.id)
    {
        return false;
    }
    f.inline_request.folds_into_every_caller()
        || f.body.stmt_count() <= INLINE_ALWAYS_STMT_THRESHOLD
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use axle_hir::expr::HirCallTarget;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    /// A body past **every** budget, so neither tier can fire on size. Sized off
    /// the widest threshold rather than a literal, so raising a budget cannot
    /// quietly turn this into a `Hint` body and take the `None` case with it.
    fn large_body() -> HirBlock {
        let stmts = (0..(INLINE_HINT_STMT_THRESHOLD + 3))
            .map(|_| HirStmt::new(HirStmtKind::Break, Span::dummy()))
            .collect();
        HirBlock::new(stmts, Span::dummy())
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

    fn requesting(request: InlineRequest) -> HirFunction {
        HirFunction {
            body: large_body(),
            inline_request: request,
            ..Default::default()
        }
    }

    /// Pairs with `test_decide_large_body_is_none`: same body.
    #[test]
    fn test_decide_inline_always_on_large_body_is_always() {
        let f = requesting(InlineRequest::Always);
        assert_eq!(
            decide(&f, &HashSet::new(), &ExpandedSizes::new()),
            InlineHint::Always
        );
    }

    /// `alwaysinline` on a cycle member is an LLVM hard error.
    #[test]
    fn test_decide_inline_always_on_cycle_is_hint() {
        let id = FunctionId::new(4);
        let f = HirFunction {
            id,
            ..requesting(InlineRequest::Always)
        };
        let recursive = HashSet::from([id]);
        assert_eq!(
            decide(&f, &recursive, &ExpandedSizes::new()),
            InlineHint::Hint
        );
    }

    /// Folding would merge the two arena scopes.
    #[test]
    fn test_decide_inline_always_on_arena_body_is_hint() {
        let f = HirFunction {
            uses_arena: true,
            ..requesting(InlineRequest::Always)
        };
        assert_eq!(
            decide(&f, &HashSet::new(), &ExpandedSizes::new()),
            InlineHint::Hint
        );
    }

    fn rule_of(f: &HirFunction, unfoldable: &HashSet<FunctionId>) -> Option<Reason> {
        verdict(f, unfoldable, &ExpandedSizes::new()).applied
    }

    /// The journal names who asked: a source `@inline(always)` and the
    /// compiler's own demand fold the same body and file different rules.
    #[test]
    fn test_verdict_names_who_asked_for_the_fold() {
        assert_eq!(
            rule_of(&requesting(InlineRequest::Always), &HashSet::new()),
            Some(Reason::AuthoredInlineAlways)
        );
        assert_eq!(
            rule_of(&requesting(InlineRequest::Demanded), &HashSet::new()),
            Some(Reason::DemandedInlineAlways)
        );
    }

    #[test]
    fn test_verdict_names_who_asked_when_a_gate_refuses_the_fold() {
        let id = FunctionId::new(4);
        let recursive = HashSet::from([id]);
        let authored = HirFunction {
            id,
            ..requesting(InlineRequest::Always)
        };
        let demanded = HirFunction {
            id,
            ..requesting(InlineRequest::Demanded)
        };
        assert_eq!(
            rule_of(&authored, &recursive),
            Some(Reason::AuthoredInlineAlwaysFoldRefused)
        );
        assert_eq!(
            rule_of(&demanded, &recursive),
            Some(Reason::DemandedInlineFoldRefused)
        );
    }

    /// The demand folds as far as the source's request does.
    #[test]
    fn test_decide_a_demanded_fold_on_a_large_body_is_always() {
        assert_eq!(
            decide(
                &requesting(InlineRequest::Demanded),
                &HashSet::new(),
                &ExpandedSizes::new()
            ),
            InlineHint::Always
        );
    }

    /// `@inline(never)` outranks the size rule that would fold a small body.
    #[test]
    fn test_decide_inline_never_on_small_body_is_never() {
        let f = HirFunction {
            inline_request: InlineRequest::Never,
            ..Default::default()
        };
        assert_eq!(
            decide(&f, &HashSet::new(), &ExpandedSizes::new()),
            InlineHint::Never
        );
        assert!(!folds_into_caller(&f, &HashSet::new()));
    }

    #[test]
    fn test_decide_native_inline_always_stays_none() {
        let f = HirFunction {
            is_native: true,
            ..requesting(InlineRequest::Always)
        };
        assert_eq!(
            decide(&f, &HashSet::new(), &ExpandedSizes::new()),
            InlineHint::None
        );
    }

    #[test]
    fn test_decide_large_body_is_none() {
        let f = HirFunction {
            body: large_body(),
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
        use axle_hir_core::ids::HirNodeId;
        use axle_hir_core::ty::HirType;

        use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind};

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
        use axle_hir_core::ids::HirNodeId;
        use axle_hir_core::ty::HirType;

        use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind};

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
        use axle_hir_core::ids::HirNodeId;
        use axle_hir_core::ty::HirType;

        use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind};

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
