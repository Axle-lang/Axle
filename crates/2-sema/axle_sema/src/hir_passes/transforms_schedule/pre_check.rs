//! The pre-check table — canonicalisation, inlining and the escape verdict,
//! all of it upstream of the blocking checks.
//!
//! Every row here declares [`PassTier::Lower`], and the tier is a statement
//! about **position** before it is one about worth: this half runs ahead of the
//! verifiers, and `check_order`'s first tier rule refuses an optional row there,
//! because a diagnostic that depends on the optimisation level is a diagnostic
//! nobody can read. Two rows earn the tier a second time on their own account —
//! `const_fold` and `array_idioms` rewrite the allocation shape `alloc_routing`
//! and the drop passes read, which is why those two declare
//! [`SemaFact::DropPlan`](crate::pass::facts::SemaFact::DropPlan).
//!
//! Split from its sibling half because the two run at different times for
//! different reasons, and reading either should not mean scrolling past the
//! other. The helpers, the drivers and the order specs stay in [`super`].

use super::*;

/// Phase A + Phase B (allocation) — runs **before** the blocking checks.
///
/// # Errors
/// [`OrderError`] when the authored table violates its own `requires`
/// column — a table-authoring bug, unreachable while the pinned-order
/// tests hold.
pub(super) fn pre_check_schedule(
) -> Result<Pipeline<HirProgram, XformInputs, TransformsToggle, FactSet>, KernelError> {
    table(vec![
        // Declares the drop plan on a narrow verdict: `fold_program` answers
        // `Yes` only when a fold made an allocation's count or fill constant —
        // the one rewrite here `alloc_routing` reads.
        xform_input(
            "const_fold",
            PassTier::Lower,
            drops_plan(),
            &[],
            |t, _| t.const_fold,
            |p, i| const_fold::fold_program(p, i.lets),
        ),
        // `peephole`, `abs_idiom` and `array_idioms` are sibling
        // canonicalisation passes sharing the `peephole` toggle.
        xform(
            "peephole",
            PassTier::Lower,
            FactSet::NONE,
            |t, _| t.peephole,
            peephole::run,
        ),
        xform(
            "abs_idiom",
            PassTier::Lower,
            FactSet::NONE,
            |t, _| t.peephole,
            abs_idiom::run,
        ),
        xform(
            "array_idioms",
            PassTier::Lower,
            drops_plan(),
            |t, _| t.peephole,
            array_idioms::run,
        ),
        // Factory inlining runs before ctor inlining, which runs before
        // `escape_promote`. The order is the pipeline it builds: splicing
        // `let a = make(i)` into `let a = new Node(i)` produces exactly the
        // site `ctor_inline` then opens in turn, and what both leave behind is
        // the intra-function allocation the escape pass promotes.
        //
        // No `requires`: nothing here reads what an earlier row produced. The
        // position is stated by the authored order, and spelling a position as
        // a dependency is what the tier rules reject.
        xform(
            "factory_inline",
            PassTier::Lower,
            drops_plan(),
            |t, _| t.factory_inline,
            factory_inline::run,
        ),
        // Ctor inlining runs before `escape_promote`: the spliced
        // `p.field = new Child(...)` stores (local receiver) are what the
        // stack / arena promotion must see, turning an owned-object graph
        // the arena cannot otherwise reach into the intra-function pattern
        // it already promotes. (The trivial-call inliner stays in the
        // post-check half; only ctor inlining must precede the checks.)
        //
        // No `requires`, and `array_idioms` in particular is not one: nothing
        // here reads what it produced. "Runs after the canonicalisation passes"
        // is a position, which the authored row order already states, and
        // spelling a position as a dependency is what the tier rules reject —
        // a mandatory row may not require an optional one.
        xform(
            "ctor_inline",
            PassTier::Lower,
            drops_plan(),
            |t, _| t.ctor_inline,
            ctor_inline::run,
        ),
        // The inliner itself moves to the post-check half so its
        // substituted bodies don't bypass the ownership / flow checks.
        //
        // The escape work is two rows because it is two things. The stamp is
        // the fact `drop_insertion` reads and runs at every level; the
        // promotion acts on it and does not. Written as one row, the fact was
        // only ever available when the optimisation ran.
        XformEntry {
            // Publishes the proof `drop_insertion` reads. Through the row's hook
            // so a gated-out run cannot leave the fact claimed.
            on_ran: |p: &mut HirProgram| p.analyses_run.escape_analysis = true,
            ..xform_req(
                "escape_analyse",
                PassTier::Lower,
                drops_plan(),
                // The edge belongs to the **stamp** rather than to the
                // promotion below it: `ctor_inline` splices the
                // `p.field = new Child(...)` stores, and a verdict taken before
                // them is a verdict about a different program. Both rows are
                // `Lower`, so the tier rules admit the dependency — and stating
                // it is what lets `Pipeline::try_new` validate the position
                // instead of it surviving as an order in a `Vec`.
                &["ctor_inline"],
                |t, _| t.escape_analyse,
                escape::stamp_escapes,
            )
        },
        xform_req(
            "escape_promote",
            PassTier::Lower,
            drops_plan(),
            &["escape_analyse"],
            |t, _| t.escape_promote,
            escape::promote_stack_allocations,
        ),
    ])
}
