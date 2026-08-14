# The decision journal — what a pass concluded, and what it refused

## The gap it closes

[`lowering-stamps.md`](lowering-stamps.md) describes the facts sema stamps and
codegen reads. `Stamped<T>` carries the pass and the rule behind each — the
positive half of the record.

The negative half had no representation at all. An optimisation that does not
apply leaves its field at the default, and a default is indistinguishable from a
pass that never looked at the node. "Why is this bounds check still here" was
answerable only by re-running the deciding pass in your head.

One facility said otherwise: `AXLE_REL_TRACE` logs both outcomes of every bounds
obligation. The journal is that idea, generalised into a queryable record.

## The record

`axle_hir::decision`:

```rust
pub struct Decision {
    pub pass: &'static str,     // the schedule label, so one name serves everywhere
    pub function: Option<u32>,
    pub node: Option<u32>,      // HirNodeId
    pub subject: Subject,       // BoundsCheck, DivGuard, AllocationTier, …
    pub outcome: Outcome,
    pub detail: String,         // the obligation as posed, or what was missing
}

pub enum Outcome {
    Applied(Reason),    // the same vocabulary the resulting Stamped field carries
    Declined(Blocker),  // the premise that was missing
}
```

`Blocker` is the added vocabulary and the point of the whole module: the mirror
of `Reason`. `IndexNotProvenNonNegative`, `LengthUnknownAtSite`,
`DivisorNotLiteral`, `BodyTooLarge`, … Each answers `what_would_unblock()` with
the premise a reader could supply, because an answer that only restates the
question sends them back to the pass's source — the trip the journal exists to
save.

**A verdict names its node.** A per-site verdict filed with `node: None` cannot
be reached by `axle_why fn:<name>`, which is the query a reader actually types.
A verdict about a whole function (inlining) names the function instead, and the
`fn:` query matches on either.

## Two tiers, and why neither subsumes the other

Instrumenting a pass costs a hook at each decision point, so it will always
cover the passes someone bothered to instrument. Seventeen carry hooks today,
picked by what a silent refusal costs rather than by where the code was easy:
`escape_promote` (stack or heap — the flagship question of a language with no
GC), `range`, `relational`, `bounds_dom`, `bounds_redundancy`, `len_source`,
`loop_bounds_hoist` (the bounds chain, premise to verdict), `thread_locality`
(atomic refcounts), `zero_init` (a surviving memset), `loop_unroll`,
`trip_count`, `auto_vectorize`, `div_guard`, `alloc_routing`, `assume_utility`,
`inline_decision`, `relational/width_stamp`.

The other tier costs nothing per pass: `PassObserver` (`axle_sema_kernel::pass`)
sits on the single loop that drives all seventy passes and reports, for **every
one of them**, whether it ran, was gated out of this pipeline, or ran and left
every decision field as it found it. `hir_analyses::pass_watch` is the
implementation; the kernel stays language-agnostic because it never inspects
`U`, the caller supplies the fingerprint (R-09, `check_l0_purity.sh`).

| | coverage | answers |
|---|---|---|
| `PassObserver` | every scheduled pass, by construction | *which pass stopped touching my program* |
| per-pass hooks | the seventeen listed above | *which premise was missing* |

The first localises and is total; the second repairs and is deep. Reporting only
the second leaves most of the schedule silent; reporting only the first says a
pass did nothing without ever saying why.

Consumers separate the tiers on `Subject::PassEffect`. The subject is a closed
enumeration rather than a string at each producer, because a misspelled axis
files a verdict no query returns and no reader misses — an empty answer is a
legitimate answer everywhere else in this tool. `Decision::pass` stays a string,
since the schedule table is the single source of those names and a parallel enum
would be a second one to drift against; what holds it is a test asserting every
recorded name is a row the schedule actually ran.

**Where to hook.** At the point a pass *considered a site and concluded* —
recording where it never had a site at all reports the absence of an opportunity
as a refusal. The one exception is a pass that skips a whole function up front
(`len_source`), where the skip is itself the answer a reader needs. Prefer one
hook where the verdict lands over one per exit: `loop_unroll` has eleven
`return`s and one place the value is stamped, and hooking the latter covers
every path by construction.

**One hook at the verdict covers the paths *through* the walk, not the paths
that never enter it.** `loop_bounds_hoist` files a verdict per access from the
walk that rewrites the guards — which runs only on a loop that passed every
soundness gate. A loop rejected *at* a gate recorded nothing, and the pass was
absent from the journal exactly where it was the one that decided: a reader
asking why a counted loop kept its per-iteration guard saw `range` and
`bounds_dom` decline, which they also do on the same loop when the hoist
succeeds. A gate that returns before the stamping walk needs its own hook, filed
once for the region and anchored at the term the reader has to change (the
loop's bound). It is filed only for a loop whose *shape* qualified: a loop that
was never a hoist candidate is not a missing premise, and reporting one for
every loop in the program buries the refusals someone asked for.

### What the fingerprint does and does not claim

It walks `decision::fields::for_each` — the same enumeration the annotated dump
renders — plus each expression's discriminant, so a rewrite that adds or removes
nodes registers even when every surviving stamp is unchanged.

It **under-reports**: a rewrite that leaves every stamp and every shape identical
reads as "changed nothing". That is the safe direction for a debugging aid,
which must never claim an effect that did not happen.

The field enumeration is exhaustive over `HirExprKind` on purpose. A new variant
carrying a stamp breaks the build until someone says what it decides — the
alternative is an annotated dump silent about it and an observer blind to the
pass that writes it.

## Cost

`record` takes a closure and runs it only while a recorder is live, so an
ordinary compilation pays one thread-local read per site. The fingerprint walks
the whole program per pass and therefore runs **only** while recording.

The mechanism — the borrow discipline, the nesting refusal, the destructor —
is `axle_common::journal`, shared with the lowering attribution
([`codegen/introspection.md`](../../codegen/introspection.md)). Thread-local
rather than global because the tooling built on this compiles several variants
to compare them, and two runs on two threads must not interleave their records.

## Guards

| Property | Guard |
|---|---|
| the closure never runs when nobody listens | `decision::tests::test_record_outside_a_recorder_does_not_run_the_closure` |
| a closure may ask `recording()` while it is being recorded | `…::test_record_closure_may_query_the_journal_it_is_writing_to` |
| a stamp change moves the fingerprint | `pass_watch::tests::test_fingerprint_moves_when_only_a_stamp_changes` |
| an uninstrumented pass still reports | `axle_mcp` `test_trace_covers_every_pass_not_only_the_instrumented_ones` |
| a refusal is reachable from `fn:` | `axle_mcp` `test_why_fn_reports_the_bounds_refusal_taken_inside_that_function` |
| a pass that abandons a whole loop still files | `axle_mcp` `test_why_not_names_the_loop_the_hoist_abandoned` |
