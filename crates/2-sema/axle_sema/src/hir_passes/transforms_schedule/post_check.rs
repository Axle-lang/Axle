//! The post-check table.
//!
//! Nothing verifies after this half, so no row here can move a diagnostic and
//! the position argument that pins every pre-check row to
//! [`PassTier::Lower`] does not apply. The tier a row declares is therefore its
//! own removability, and the answer is `Optimise` for all but one:
//! `self_tail_call` turns O(depth) frames into O(1), and a program written
//! against that promise exhausts the stack without it. Losing it is a program
//! that stops running, not an optimisation forgone — `TransformsToggle::floor`
//! enables it at `-O0` for that reason, and the row states the same verdict
//! here rather than leaving the two declarations to disagree.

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
        // The one mandatory row of this half: `floor()` enables every `Lower`
        // transform, and this is the transform that keeps a self-recursive tail
        // call inside one frame.
        //
        // No `requires` on `inline_trivial`, though it does see the post-inline
        // shape. "Runs after" is a position, which the authored row order
        // already states; spelling it as a dependency is what the second tier
        // rule rejects, because a mandatory row that reads an optional one is
        // mandatory work that disappears with a `-O0`. The position is pinned
        // by `test_post_check_schedule_order_is_pinned` instead.
        xform(
            "self_tail_call",
            PassTier::Lower,
            FactSet::NONE,
            |t, _| t.self_tail_call,
            self_tail_call::run,
        ),
        // The catalogue's second turn: `inline_trivial` substitutes an argument
        // for its parameter verbatim, so it manufactures `x + 0` / `2 + 3` after
        // the pre-check fold is over. Same pass, **not** the same declaration —
        // this run must leave every tier-deciding operand alone, because the
        // plan is already drawn.
        xform_input(
            "const_fold_cleanup",
            PassTier::Optimise,
            FactSet::NONE,
            &["inline_trivial"],
            |t, _| t.const_fold,
            |p, i| const_fold::fold_program_preserving_allocations(p, i.lets),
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
        // After `dce`, so the region it measures is the final one and a
        // statement about to be deleted does not make it heavy; before the
        // loop-shaping rows, which then see the split bodies.
        xform_req(
            "branch_outline",
            PassTier::Optimise,
            FactSet::NONE,
            &["dce"],
            |t, _| t.branch_outline,
            branch_outline::run,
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
        // Reshapes an address, not an expression's value: `(p as i64 + k) as
        // ptr<T>` becomes the byte GEP `&(p as ptr<i8>)[k]`. Deliberately last,
        // and with no `requires`: the fold's output is a node no later rewriter
        // has a rule for, so running it after the loop-shaping passes keeps the
        // arithmetic those passes recognise intact. It carries no fact, nothing
        // mandatory reads it, and the chain it leaves below — the authored
        // `ptrtoint`/`inttoptr` — lowers correctly, which is what makes the row
        // `Optimise`.
        //
        // The one behaviour the fold opens, named so the tier claim stays
        // honest: its `getelementptr inbounds` is poison where the authored
        // chain was an integer, so a program that forms an out-of-bounds address
        // and never dereferences it reads differently. Writing that address out
        // is spellable only inside the `unsafe` block the raw-pointer cast
        // already demands, and the pass stamps `BoundsCheckPolicy::Waived` for
        // it — sema proved nothing there, and says so.
        xform(
            "ptr_offset",
            PassTier::Optimise,
            FactSet::NONE,
            |t, _| t.ptr_offset,
            ptr_offset::run,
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
