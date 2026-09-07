//! The post-check table.
//!
//! Every row is optional: nothing verifies after them, so what they rewrite
//! changes no diagnostic.
//!
//! Split from its sibling half because the two run at different times for
//! different reasons, and reading either should not mean scrolling past the
//! other. The helpers, the drivers and the order specs stay in [`super`].

use super::*;

/// Phase B (inlining) + Phase C/F — runs **after** the blocking checks.
///
/// # Errors
/// [`OrderError`] when the authored table violates its own `requires`
/// column — a table-authoring bug, unreachable while the pinned-order
/// tests hold.
pub(super) fn post_check_schedule(
) -> Result<Pipeline<HirProgram, XformInputs, TransformsToggle, FactSet>, KernelError> {
    table(vec![
        xform(
            "inline_trivial",
            PassTier::Optimise,
            FactSet::NONE,
            |t, _| t.inline_trivial,
            inline_trivial::run,
        ),
        // Runs after `inline_trivial` (sees the post-inline shape).
        xform_req(
            "self_tail_call",
            PassTier::Optimise,
            FactSet::NONE,
            &["inline_trivial"],
            |t, _| t.self_tail_call,
            self_tail_call::run,
        ),
        // The canonicalisation catalogue runs a second time here because
        // `inline_trivial` creates work for it after its pre-check turn is
        // over. Substituting an argument for its parameter is verbatim, so
        // inlining `addk(x, 0)` whose body is `a + k` yields `x + 0`, and a
        // callee body `2 + k` reached with a const-propagated `3` yields
        // `2 + 3`. Neither the pre-check `const_fold` nor the pre-check
        // `peephole` ever sees those shapes, and at -O0 LLVM runs no
        // instcombine to catch them, so they reach the emitted IR.
        // Same pass, **not** the same declaration, and the difference is the
        // position. Before the checks, freezing an allocation's count is free —
        // no plan exists to invalidate. Here the plan is drawn, and a frozen
        // count can move the buffer to the frame while a `FreeArray` already
        // stands for it. So this run leaves every tier-deciding operand alone
        // and destroys nothing; what it is here for — the `x + 0` and `2 + 3`
        // that `inline_trivial` creates after the pre-check fold is over — is
        // untouched by that refusal.
        xform_input(
            "const_fold_cleanup",
            PassTier::Optimise,
            FactSet::NONE,
            &["inline_trivial"],
            |t, _| t.const_fold,
            |p, i| const_fold::fold_program_preserving_allocations(p, i.const_propagate_let),
        ),
        // Runs before the `scalar_signedness` analysis: the three-way fold
        // synthesises `CmpBinary` nodes with a `Default` signedness for that
        // analysis to stamp. Cross-table, so prose here and a positional
        // test in `whole_order` rather than a `requires` edge.
        xform_req(
            "peephole_cleanup",
            PassTier::Optimise,
            FactSet::NONE,
            &["const_fold_cleanup"],
            |t, _| t.peephole,
            peephole::run,
        ),
        // Narrow `obj?.field` → `obj.field` on a proven-non-null receiver.
        // Runs after `inline_trivial` so a receiver substituted inline
        // (a `new T()` argument replacing a nullable parameter) is seen at
        // its post-inline type. Order-independent otherwise: it only flips
        // an access node's kind, leaving types and control flow untouched.
        xform_req(
            "safe_field_narrow",
            PassTier::Optimise,
            FactSet::NONE,
            &["inline_trivial"],
            |t, _| t.safe_field_narrow,
            safe_field_narrow::run,
        ),
        // Runs after the cleanup so it hoists the canonical shape.
        xform_req(
            "licm",
            PassTier::Optimise,
            FactSet::NONE,
            &["peephole_cleanup"],
            |t, _| t.licm,
            licm::run,
        ),
        // Runs after `licm`.
        xform_req(
            "cse",
            PassTier::Optimise,
            FactSet::NONE,
            &["licm"],
            |t, _| t.cse,
            cse::run,
        ),
        // `cse`/`licm` both run before `dce` (a hoisted/CSE'd temp that ends
        // up single-use is then cleaned up).
        xform_req(
            "dce",
            PassTier::Optimise,
            FactSet::NONE,
            &["licm", "cse"],
            |t, _| t.dce,
            dce::run,
        ),
        // Runs after DCE (so an about-to-be-deleted bind isn't rewritten).
        xform_req(
            "uninit_alloc",
            PassTier::Optimise,
            FactSet::NONE,
            &["dce"],
            |t, _| t.uninit_alloc,
            uninit_alloc::run,
        ),
        // Runs after `inline_trivial` / `dce` (predicate not folded out).
        xform_req(
            "monotonic_break",
            PassTier::Optimise,
            FactSet::NONE,
            &["inline_trivial", "dce"],
            |t, _| t.monotonic_break,
            monotonic_break::run,
        ),
        // Runs after the restructuring passes (sees final loop shapes).
        xform_input(
            "auto_vectorize",
            PassTier::Optimise,
            FactSet::NONE,
            &["dce", "monotonic_break"],
            |t, _| t.auto_vectorize,
            |p, x| {
                auto_vectorize::run(p, x.simd);
                Changed::Yes
            },
        ),
        // Anticipate the gather the hardware cannot predict. After
        // `auto_vectorize`, because the loop shape it recognises must be the
        // final one: vectorising splits the loop into a main body and a scalar
        // tail, and a hint minted against the pre-split body would sit in a
        // loop that no longer runs those iterations.
        //
        // And deliberately *before* `strength_reduce`. The recognition asks
        // whether an index is affine or scattered, and it asks that of
        // arithmetic — `i * 8` reduced to `i << 3` is the same index wearing a
        // shape the classifier does not read, which turns a hardware-predicted
        // walk into an apparent gather and mints a hint that pays nothing.
        xform_req(
            "gather_prefetch",
            PassTier::Optimise,
            FactSet::NONE,
            &["auto_vectorize"],
            |t, _| t.gather_prefetch,
            gather_prefetch::run,
        ),
        // Last rewriter, and deliberately after `auto_vectorize`: it turns
        // `s[i] * 2` into `s[i] << 1`, and `build_vec` has no `BitBinary`
        // arm (nor does codegen's `ops::bit` have a vector path), so a
        // shift-reduced body cannot be vectorised. Reducing the scalar tail
        // afterwards costs nothing, and the Vec-typed nodes the rewrite
        // emitted are skipped by `strength_reduce`'s `I8..I64` type gate.
        xform_req(
            "strength_reduce",
            PassTier::Optimise,
            FactSet::NONE,
            &["auto_vectorize"],
            |t, _| t.strength_reduce,
            strength_reduce::run,
        ),
        // Final annotation: after `self_tail_call` / `auto_vectorize` so it
        // keeps their reassigned induction/shadow locals as `Alloca`.
        xform_req(
            "slot_class",
            PassTier::Optimise,
            FactSet::NONE,
            &["self_tail_call", "auto_vectorize"],
            |t, _| t.slot_class,
            slot_class::run,
        ),
    ])
}
