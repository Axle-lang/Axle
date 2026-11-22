//! The pre-check table — canonicalisation, inlining and the escape verdict,
//! all of it upstream of the blocking checks.
//!
//! Every row here declares [`PassTier::Lower`], and for most of them the tier
//! is a statement about **position** before it is one about worth: this half
//! runs ahead of the verifiers, and `check_order`'s first tier rule refuses an
//! optional row there, because a diagnostic that depends on the optimisation
//! level is a diagnostic nobody can read.
//!
//! That makes the row tier and `Transform::tier` diverge on purpose for the
//! four canonicalisers (`const_fold`, `peephole`, `abs_idiom`, `array_idioms`):
//! their toggles are `Optimise`, so the `-O0` floor skips them. What lets them
//! sit upstream of a verifier anyway is that skipping them moves no
//! diagnostic, a claim `axle_sema/tests/transform_independence.rs` holds. Only
//! `const_fold` and `array_idioms` rewrite the allocation shape `alloc_routing`
//! and the drop passes read, so they declare
//! [`SemaFact::DropPlan`](crate::pass::facts::SemaFact::DropPlan); the other
//! two carry no fact past themselves. The remaining rows (`for_of_range_end`,
//! `retention`, `result_alias`, `factory_inline`, `ctor_inline`,
//! `escape_analyse`, `escape_promote`) are `Lower` in both senses and stay on at
//! the floor.

use super::*;

/// Publishes the proof `drop_insertion` reads. Hooked on the row so a gated-out
/// run cannot leave the fact claimed.
fn publish_escape_proof(program: &mut HirProgram) {
    program.record_escape_analysis_ran();
}

/// Phase A + Phase B (allocation) — runs **before** the blocking checks.
///
/// # Errors
/// [`OrderError`] when the authored table violates its own `requires`
/// column — a table-authoring bug, unreachable while the pinned-order
/// tests hold.
pub(super) fn pre_check_schedule(
) -> Result<Pipeline<HirProgram, XformInputs, TransformsToggle, FactSet>, KernelError> {
    table(vec![
        // How each parameter crosses the call boundary, and the place each
        // by-address argument is lent. First, so every pass below reads the
        // call in the shape codegen emits, and after `bound-dispatch`, which
        // settles the body a trait call reaches.
        Row {
            label: "param_passing",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |t, _| t.param_passing,
            body: RowBody::Rewrite(param_passing::run),
        }
        .into_entry(),
        // The end of each range `for-of` bound once where a second evaluation
        // could answer differently. Not in the HIR builder: the rule reads which
        // bindings the whole function hands the address of, a fact a body still
        // being lowered does not have. After `param_passing`, whose lent
        // `&place` arguments are part of that fact; ahead of every other row and
        // every check, so each reads the loop as the program runs it, and ahead
        // of every elision analysis, which judge afresh the accesses whose
        // lowering proof it withdraws with the end. `Lower`: left out, an end
        // the body rewrites through a pointer is read again and the trip count
        // changes. It moves no owned value, so it destroys nothing.
        Row {
            label: "for_of_range_end",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &["param_passing"],
            gate: |_, _| true,
            body: RowBody::Rewrite(for_of_range_end::run),
        }
        .into_entry(),
        // Declares the drop plan on a narrow verdict: `fold_program` answers
        // `Yes` only when a fold made an allocation's count or fill constant —
        // the one rewrite here `alloc_routing` reads.
        Row {
            label: "const_fold",
            tier: PassTier::Lower,
            destroys: drops_plan(),
            requires: &[],
            gate: |t, _| t.const_fold,
            body: RowBody::WithInputs(|p, i| {
                const_fold::fold_program(p, i.lets, AllocationOperands::Fold)
            }),
        }
        .into_entry(),
        // `peephole`, `abs_idiom` and `array_idioms` are sibling
        // canonicalisation passes sharing the `peephole` toggle.
        Row {
            label: "peephole",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |t, _| t.peephole,
            body: RowBody::Rewrite(peephole::run),
        }
        .into_entry(),
        Row {
            label: "abs_idiom",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |t, _| t.peephole,
            body: RowBody::Rewrite(abs_idiom::run),
        }
        .into_entry(),
        Row {
            label: "array_idioms",
            tier: PassTier::Lower,
            destroys: drops_plan(),
            requires: &[],
            gate: |t, _| t.peephole,
            body: RowBody::Rewrite(array_idioms::run),
        }
        .into_entry(),
        // What each constructor does with its receiver, stamped before the two
        // inliners below splice bodies into constructors: the escape stamp and
        // the allocation lowering read this one verdict, so it is taken over the
        // bodies as written rather than over whichever rewrite each reader ran
        // after. `Lower`: the raising-constructor release frees a block only on
        // this verdict. Stamps a function fact and moves no binding, so it
        // destroys nothing.
        Row {
            label: "retention",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |_, _| true,
            body: RowBody::WithInputs(|p, i| retention::run(p, &mut i.faults)),
        }
        .into_entry(),
        // Which argument each function's result names, taken over the bodies as
        // written like `retention`. `Lower`: the escape stamp and `drop_insertion`
        // follow a call result back to its argument on this verdict.
        Row {
            label: "result_alias",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &["retention"],
            gate: |_, _| true,
            body: RowBody::Rewrite(result_alias::run),
        }
        .into_entry(),
        // Factory inlining, then ctor inlining, then `escape_promote`: splicing
        // `let a = make(i)` into `let a = new Node(i)` produces the site
        // `ctor_inline` opens in turn, and what both leave behind is the
        // intra-function allocation the escape pass promotes. Each is a
        // position, so none declares a `requires`: spelling a position as a
        // dependency is what the tier rules reject.
        Row {
            label: "factory_inline",
            tier: PassTier::Lower,
            destroys: drops_plan(),
            requires: &[],
            gate: |t, _| t.factory_inline,
            body: RowBody::Rewrite(factory_inline::run),
        }
        .into_entry(),
        // Its spliced `p.field = new Child(...)` stores are what stack / arena
        // promotion must see. The trivial-call inliner stays post-check, so its
        // substituted bodies do not bypass the ownership and flow checks.
        Row {
            label: "ctor_inline",
            tier: PassTier::Lower,
            destroys: drops_plan(),
            requires: &[],
            gate: |t, _| t.ctor_inline,
            body: RowBody::Rewrite(ctor_inline::run),
        }
        .into_entry(),
        // The escape work is two rows because it is two things: the stamp is the
        // fact `drop_insertion` reads and runs at every level; the promotion
        // acts on it and does not. The edge belongs to the stamp, since a verdict
        // taken before `ctor_inline` splices its stores is about another program.
        XformEntry {
            on_ran: publish_escape_proof,
            ..Row {
                label: "escape_analyse",
                tier: PassTier::Lower,
                destroys: drops_plan(),
                requires: &["ctor_inline"],
                gate: |t, _| t.escape_analyse,
                body: RowBody::Rewrite(escape::stamp_escapes),
            }
            .into_entry()
        },
        Row {
            label: "escape_promote",
            tier: PassTier::Lower,
            destroys: drops_plan(),
            requires: &["escape_analyse"],
            gate: |t, _| t.escape_promote,
            body: RowBody::Rewrite(escape::promote_stack_allocations),
        }
        .into_entry(),
    ])
}
