//! The post-check table.
//!
//! Nothing verifies after this half, so no row here can move a diagnostic and
//! the position argument that pins every pre-check row to
//! [`PassTier::Lower`] does not apply. The tier a row declares is therefore its
//! own removability, and the answer is `Optimise` for all but one:
//! `self_tail_call` turns O(depth) frames into O(1), and a program written
//! against that promise exhausts the stack without it. `TransformsToggle::floor`
//! enables it at `-O0` for that reason, and the row states the same verdict.

use super::*;

/// Phase B (inlining) + Phase C/F — runs **after** the blocking checks.
///
/// # Errors
/// A [`KernelError`] schedule variant when the authored table violates its own `requires`
/// column — a table-authoring bug, unreachable while the pinned-order
/// tests hold.
pub(super) fn post_check_schedule(
) -> Result<Pipeline<HirProgram, XformInputs, TransformsToggle, FactSet>, KernelError> {
    table(vec![
        Row {
            label: "inline_trivial",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |t, _| t.inline_trivial,
            body: RowBody::Rewrite(inline_trivial::run),
        }
        .into_entry(),
        // The one mandatory row of this half: `floor()` enables every `Lower`
        // transform, and this is the one that keeps a self-recursive tail call in
        // one frame. No `requires` on `inline_trivial`, though it does see the
        // post-inline shape: a mandatory row that reads an optional one is
        // mandatory work that disappears with a `-O0`, which the second tier rule
        // rejects. The position is pinned by
        // `test_post_check_schedule_order_is_pinned`.
        Row {
            label: "self_tail_call",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |t, _| t.self_tail_call,
            body: RowBody::Rewrite(self_tail_call::run),
        }
        .into_entry(),
        // `inline_trivial` substitutes an argument for its parameter verbatim, so it
        // manufactures `x + 0` / `2 + 3` after the pre-check fold is over. Same
        // pass, not the same declaration: this run must leave every
        // tier-deciding operand alone, because the drop plan is already drawn.
        Row {
            label: "const_fold_cleanup",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE,
            requires: &["inline_trivial"],
            gate: |t, _| t.const_fold,
            body: RowBody::WithInputs(|p, i| {
                const_fold::fold_program(p, i.lets, AllocationOperands::Keep)
            }),
        }
        .into_entry(),
        // Runs before the `scalar_signedness` analysis: the three-way fold
        // synthesises `CmpBinary` nodes with a `Default` signedness for that
        // analysis to stamp. Cross-table, so a positional test in `whole_order`
        // holds it rather than a `requires` edge.
        Row {
            label: "peephole_cleanup",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE,
            requires: &["const_fold_cleanup"],
            gate: |t, _| t.peephole,
            body: RowBody::Rewrite(peephole::run),
        }
        .into_entry(),
        // After `inline_trivial`, so a receiver substituted inline is seen at its
        // post-inline type. Otherwise order-independent: it only flips an access
        // node's kind.
        Row {
            label: "safe_field_narrow",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE,
            requires: &["inline_trivial"],
            gate: |t, _| t.safe_field_narrow,
            body: RowBody::Rewrite(safe_field_narrow::run),
        }
        .into_entry(),
        // Proves a division's divisor `>= 1` from what the program states (a
        // literal, or a bounded slot nobody writes), so the three motion rows below
        // see a division that cannot trap. After the folds, so a literal divisor
        // is already a literal; before every motion, because a flow fact stays
        // true only at the position it was computed at and `licm` moves positions.
        Row {
            label: "div_guard",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE,
            requires: &["peephole_cleanup"],
            gate: |t, _| t.div_guard,
            body: RowBody::Rewrite(div_guard::compute),
        }
        .into_entry(),
        // A literal vector list over one fixed-size buffer becomes a gather. After
        // `inline_trivial`, so a lane reading through an accessor the inliner
        // opened is seen as the read it is; before the analyses that stamp the
        // buffer's alias class and the reads' guards, which then see the new
        // call. Optional: the list left as written evaluates the same reads.
        Row {
            label: "gather_literal",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE,
            requires: &["peephole_cleanup"],
            gate: |t, _| t.gather_literal,
            body: RowBody::Rewrite(gather_literal::run),
        }
        .into_entry(),
        // A literal vector list of raw reads becomes a gather over their
        // addresses. Same position as `gather_literal`, for the same reason: the
        // wide copy `simd_multiversion` makes must inherit the rewritten list.
        // Optional: the list left as written evaluates the same reads.
        Row {
            label: "gather_addresses",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE,
            requires: &["peephole_cleanup"],
            gate: |t, _| t.gather_addresses,
            body: RowBody::Rewrite(gather_addresses::run),
        }
        .into_entry(),
        // Hoists the canonical shape the cleanup leaves.
        Row {
            label: "licm",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE,
            requires: &["peephole_cleanup", "div_guard"],
            gate: |t, _| t.licm,
            body: RowBody::Rewrite(licm::run),
        }
        .into_entry(),
        Row {
            label: "cse",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE,
            requires: &["licm", "div_guard"],
            gate: |t, _| t.cse,
            body: RowBody::Rewrite(cse::run),
        }
        .into_entry(),
        // A hoisted or CSE'd temp that ends up single-use is cleaned up here.
        Row {
            label: "dce",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE,
            requires: &["licm", "cse"],
            gate: |t, _| t.dce,
            body: RowBody::Rewrite(dce::run),
        }
        .into_entry(),
        // After `dce`, so the region it measures is the final one and a statement about
        // to be deleted does not make it heavy; before the loop-shaping rows,
        // which then see the split bodies. It derives the template, arena and
        // raise-set stamps for its own gate and publishes them as current, so it
        // keeps them: the clearing a changed row triggers runs after the row.
        Row {
            label: "branch_outline",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE.keeping_body_stamps(),
            requires: &["dce"],
            gate: |t, _| t.branch_outline,
            body: RowBody::Rewrite(branch_outline::run),
        }
        .into_entry(),
        // After `dce`, so a bind about to be deleted is not rewritten. Stamps an
        // allocation's initialisation and nothing the template, arena and raise-set
        // stamps read — no allocation tier, no call, no `throw` — so it keeps them.
        Row {
            label: "unzeroed_alloc",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE.keeping_body_stamps(),
            requires: &["dce"],
            gate: |t, _| t.unzeroed_alloc,
            body: RowBody::Rewrite(unzeroed_alloc::run),
        }
        .into_entry(),
        // The predicate must not have been folded out. Turns a guarded body into
        // an early `break` over the same statements in the same `try` frames, so
        // it keeps the template, arena and raise-set stamps.
        Row {
            label: "monotonic_break",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE.keeping_body_stamps(),
            requires: &["inline_trivial", "dce"],
            gate: |t, _| t.monotonic_break,
            body: RowBody::Rewrite(monotonic_break::run),
        }
        .into_entry(),
        // After the rows that restructure a body (`branch_outline`, `dce`,
        // `monotonic_break`) and before `auto_vectorize`: the copy exists
        // first, so the rewrite plans each body for the level it runs at, the
        // copy's 256-bit registers and the build's own. Before the analyses,
        // which then stamp the copy as any other function.
        Row {
            label: "simd_multiversion",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE,
            requires: &["dce", "monotonic_break"],
            gate: |t, _| t.simd_multiversion,
            body: RowBody::WithInputs(|p, x| crate::hir_passes::simd_multiversion::run(p, x.simd)),
        }
        .into_entry(),
        // After the restructuring passes, so it sees the final loop shapes.
        Row {
            label: "auto_vectorize",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE,
            requires: &["dce", "monotonic_break", "div_guard"],
            gate: |t, _| t.auto_vectorize,
            body: RowBody::WithInputs(|p, x| auto_vectorize::run(p, x.simd)),
        }
        .into_entry(),
        // After `auto_vectorize`, because vectorising splits the loop into a main body
        // and a scalar tail, and a hint minted against the pre-split body would sit
        // in a loop that no longer runs those iterations. Before `strength_reduce`:
        // the recognition asks whether an index is affine or scattered, and `i * 8`
        // reduced to `i << 3` would read as a gather and mint a hint that pays
        // nothing.
        Row {
            label: "gather_prefetch",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE,
            requires: &["auto_vectorize"],
            gate: |t, _| t.gather_prefetch,
            body: RowBody::Rewrite(gather_prefetch::run),
        }
        .into_entry(),
        // After `auto_vectorize`: it turns `s[i] * 2` into `s[i] << 1`, and
        // `build_vec` has no `BitBinary` arm, so a shift-reduced body cannot be
        // vectorised. The Vec-typed nodes the rewrite emitted are skipped by its
        // `I8..I64` type gate.
        Row {
            label: "strength_reduce",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE,
            requires: &["auto_vectorize"],
            gate: |t, _| t.strength_reduce,
            body: RowBody::Rewrite(strength_reduce::run),
        }
        .into_entry(),
        // Reshapes an address, not an expression's value: `(p as i64 + k) as ptr<T>`
        // becomes the byte GEP `&(p as ptr<i8>)[k]`. Last and without `requires`:
        // its output is a node no later rewriter has a rule for, so running after
        // the loop-shaping passes keeps the arithmetic they recognise intact.
        // `Optimise` because nothing mandatory reads it and the authored
        // `ptrtoint`/`inttoptr` chain lowers correctly.
        //
        // The one behaviour it opens: its `getelementptr inbounds` is poison where
        // the authored chain was an integer, so a program that forms an
        // out-of-bounds address and never dereferences it reads differently. That
        // address is spellable only inside the `unsafe` block the raw-pointer cast
        // already demands, and the pass stamps `BoundsCheckPolicy::Waived` for it.
        Row {
            label: "ptr_offset",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |t, _| t.ptr_offset,
            body: RowBody::Rewrite(ptr_offset::run),
        }
        .into_entry(),
        // Final annotation: keeps the reassigned induction and shadow locals of `self_tail_call` / `auto_vectorize` as `Alloca`.
        Row {
            label: "slot_class",
            tier: PassTier::Optimise,
            destroys: FactSet::NONE,
            requires: &["self_tail_call", "auto_vectorize"],
            gate: |t, _| t.slot_class,
            body: RowBody::Rewrite(slot_class::run),
        }
        .into_entry(),
    ])
}
