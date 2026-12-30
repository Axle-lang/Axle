# The pass driver — `axle_sema_kernel::pass`

The L0 driver every sema pass table rides. It knows nothing about Axle.

A table is a sequence of entries over an opaque unit `U`, a sink `S`, a context `C` and an invalidation domain `Inv`. The driver validates the table's shape and runs it in declared order.

Which facts exist, and what a pass does, are the consumer's questions (R-09, `check_l0_purity.sh`).

**What it is.** A table of passes, validated once and then run in order. **Why it matters.** A rewrite makes facts derived from the old shape stale; the driver is the one place that invalidates them, so no pass can forget. **How to read it.** The diagram shows the run loop; the tier and adapter tables say what each row may do; the refusal table says what a malformed table never becomes.

```
table (authored order)
   │
   ├─ Pipeline::try_new ──▶ check_order ──┬─ ok ─────▶ Pipeline
   │                                       └─ Err(OrderError) ─▶ refused, every build profile
   ▼
Pipeline::run ──▶ for each entry, in order
                     ├─ gate(ctx, sink) == false ─▶ skipped
                     └─ true ─▶ pass.run(unit, sink) ──▶ Changed
                                     │
                                     ├─ Changed::Yes ─▶ apply the entry's declared invalidation
                                     └─ Changed::No  ─▶ nothing invalidated
                                     └─ then on_ran(unit) publishes what the pass produced
```

## Where the code is

| File | Holds |
|---|---|
| `pass/order.rs` | `PassTier`, `OrderSpec`, `check_order`, `OrderError` — the table's well-formedness rules |
| `pass/pipeline.rs` | `Pipeline`, `PipelineEntry`, `Drive`, the run loop and the invalidation call |
| `pass/contract.rs` | `ScheduledPass`, `Changed`, and the four adapters |
| `pass.rs` | the module surface, and `PassObserver` |
| `error.rs` | `KernelError`, and the `From<OrderError>` mapping |

## An entry

`PipelineEntry<U, S, C, Inv>` — the row. Its order-relevant face is projected onto
`OrderSpec` so the ordering rules live in one walk rather than one copy per
scheduler:

| Field | Role |
|---|---|
| `label` | stable id; what `requires` / `forbids` / `provides` name |
| `tier` | what the row is permitted to do — see below |
| `requires` | labels that must be available before this row runs |
| `provides` | labels this row makes available beyond its own |
| `forbids` | labels that must **not** run earlier in the table — a negative precondition |
| `gate` | whether this row runs: a predicate over the context and the sink so far |
| `pass` | the body, built from one of four adapters |
| `on_ran` | publishes what the pass produced, so the fact is set by the row rather than by a statement someone can forget |

## The three tiers

`PassTier` is the axis the two ordering rules are stated over. The field has no
default, so every row states a tier.

| Tier | Permitted | Meaning |
|---|---|---|
| `Verify` | reads the unit, reports into the sink, **rewrites nothing** | a check. Structural, not a label: a `Verify` row is built from `VerifyPass`, whose body takes `&U` — a check that tried to rewrite would not compile |
| `Lower` | rewrites, and runs in **every** configuration | the unit is not correct without it. Also the tier of a pass whose output some *mandatory* pass reads — that dependency is what makes it mandatory, whatever the pass would otherwise be called |
| `Optimise` | rewrites, and is **removable** | with the row absent the result is still correct and every `Verify` row reports the same thing. A pass that cannot claim that is `Lower` |

### The two rules `check_order` holds

- **No `Optimise` row precedes a `Verify` row.** A verifier reports on the unit as
  it was authored; one downstream of an optional rewrite reports on what the
  configuration produced, so the set of units it accepts becomes a function of
  which passes were enabled — and no report can say that happened.
- **No `Verify` or `Lower` row `requires` an `Optimise` row.** This is what
  removability *means*: if mandatory work reads what an optional pass produced,
  disabling that pass removes a fact rather than a refinement.

## The four adapters

The tier is structural because the adapter constrains the body's signature.

| Adapter | Body sees | Declares invalidation | For |
|---|---|---|---|
| `VerifyPass` | `&U`, `&mut S` (the sink is written, the unit is not) | no (`Changed::No` by construction) | a check — cannot rewrite, by type |
| `StampPass` | `&mut U` | no (empty by construction) | a pass that derives facts and writes them onto the unit; reports `Changed::No`, which invalidates exactly as much as `Yes` would |
| `RewritePass` | `&mut U` | **yes**, on every run | a pass that rewrites and must say what that destroys |
| `FnPass` | `&mut U`, `&mut S` | **yes**, on a real rewrite | both derives and rewrites, or has something to report |

`StampPass` reporting `Changed::No` is not a white lie: `Changed::Yes` means
"apply my declared invalidation", not "did I touch anything". A stamping pass
declares nothing, so there is nothing to apply — and the answer is a consequence
rather than a claim.

## Refusal, not panic

`Pipeline::try_new` is the sole constructor and returns `Result<_, KernelError>`,
which carries the table's `OrderError` through its `From` impl. The refusal holds
in **every** build profile rather than behind a `debug_assert!`. The
five refusals:

| `OrderError` | Rejected because |
|---|---|
| `MissingRequire` | a required label is never declared, declared later, or only as a later row's `provides` |
| `DuplicateLabel` | the label is the row id, or one a row `provides` that is already available, so a duplicate makes any `requires` on it ambiguous — a dependency could be satisfied by the wrong homonym |
| `ForbiddenPredecessor` | a `forbids` label already ran: whatever this row reads has been rewritten out from under it |
| `OptimiseBeforeVerify` | rule one above |
| `RequiresOptionalPass` | rule two above |

The kernel never panics on a malformed table. Axle's side turns the error into
the internal diagnostic `SemanticError::pass_schedule_invalid` through
`axle_sema_passes::pass::report`.

`check_order` walks the table once, in run order. A row's `requires` are checked
against the labels already seen and their tiers, then its `forbids`, then its own
tier rule; only then does its label join the seen set. A refused row therefore
contributes nothing to the rows behind it.

Guard: `crates/2-sema/axle_sema_kernel/src/pass/order.rs` (the rule tests) and `crates/2-sema/axle_sema_passes/src/pipeline/whole_order.rs` (the cross-table order).

## Observation

The `PassObserver<U>` trait sits on the run loop (`run_observed`, which takes a
`Drive`) and reports, per row, whether it ran, was gated out, or ran and left every
decision field as it found it. The kernel stays language-agnostic because it never
inspects `U` — the caller supplies the fingerprint. See
[`../../sema/analyses/decision-journal.md`](../../sema/analyses/decision-journal.md).

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Cross-phase `requires` across the four sema tables (`alloc_routing` after `unzeroed_alloc`, `trip_count` after `auto_vectorize`, `realloc_idiom` after `drop_insertion`, `positive_range` after `div_guard`) | Stated in row comments only. `whole_order` checks the concatenated specs, but these four edges are not `requires` entries; its positional tests pin `div_guard` ahead of `range` and `positive_range`, and that no flow-fact writer precedes a motion row (`licm`, `cse`, `auto_vectorize`). | One table in which the barriers between the four become rows, so the rows can name each other. |
| Driver statements outside every table | Not ordered by `check_order`. `tools/watchdogs/check_pass_is_scheduled.sh` stops a new one from joining them. | Rows in one of the four schedule tables. |

What the driver does not check by itself:

- **Invalidation detects; it does not repair.** Applying a declared invalidation
  clears the fact's bit and nothing re-runs the pass that produced it. Where an
  invalidation lands therefore decides what it costs: before the producer it is a
  statement with no consequence, after the last producer the bit reaches the end
  of the run false and a debug invariant names it.
- **The tier is a claim about a table, checked structurally where it can be.**
  The adapter enforces "a check cannot rewrite"; nothing mechanically proves that
  an `Optimise` row is genuinely removable. Axle holds that half with two
  differential tests (see CONV-037), and holds the converse by refusing a caller's
  request to drop a `Lower` pass rather than granting it.
- **A row's `Changed` is honest, or the unit carries facts about a shape it no
  longer has.** The driver invalidates on `Yes` and only on `Yes`, so an
  unconditional `Yes` costs every fact on every run, and a `No` on a rewrite is a
  miscompile.

## See also

- [`dataflow.md`](dataflow.md) — the fixpoint engines a pass body may use
- [`induction.md`](induction.md) — the index algebra a bounds pass proves its precheck with
- [`../../sema/pipeline/overview.md`](../../sema/pipeline/overview.md) — the four Axle tables that ride this driver
- [`../../sema/transforms/overview.md`](../../sema/transforms/overview.md) — how `PassTier` and `Transform::tier` differ, and why
- [`../../sema/analyses/decision-journal.md`](../../sema/analyses/decision-journal.md) — what the observer reports
