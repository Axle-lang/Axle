//! The pre-check table.
//!
//! Two rows, and both are here because a *mandatory* pass downstream reads
//! what they produced.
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
            |p, i| const_fold::fold_program(p, i.const_propagate_let),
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
        // Ctor inlining runs before `escape_promote`: the spliced
        // `p.field = new Child(...)` stores (local receiver) are what the
        // stack / arena promotion must see, turning an owned-object graph
        // the arena cannot otherwise reach into the intra-function pattern
        // it already promotes. (The trivial-call inliner stays in the
        // post-check half; only ctor inlining must precede the checks.)
        //
        // No `requires`. It used to name `array_idioms`, and that edge was a
        // position wearing a dependency's clothes — nothing here reads what
        // `array_idioms` produced; it meant "runs after the canonicalisation
        // passes", which the authored row order already says. The tier rules
        // reported it while both rows briefly carried their removability
        // verdict, and it is wrong under any tiering.
        xform(
            "ctor_inline",
            PassTier::Lower,
            drops_plan(),
            |t, _| t.ctor_inline,
            ctor_inline::run,
        ),
        // The inliner itself moves to the post-check half so its
        // substituted bodies don't bypass the ownership / flow checks.
        XformEntry {
            // Publishes the proof `drop_insertion` reads. Through the row's hook
            // so a gated-out run cannot leave the fact claimed.
            on_ran: |p: &mut HirProgram| p.analyses_run.escape_promotion = true,
            ..xform_req(
                "escape_promote",
                PassTier::Lower,
                drops_plan(),
                &["ctor_inline"],
                |t, _| t.escape_promote,
                escape::promote_stack_allocations,
            )
        },
    ])
}
