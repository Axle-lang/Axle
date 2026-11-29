# Deciders scan — `hir_analyses/**` and `axle_hir_facts/**` (ownership excluded)

> Last review: 2026-11-29

Date: 2026-11-18. Read-only scan, by reading; nothing was built or run. Every
"S1" below is a **reading claim**: each one names the sample that would
confirm or clear it.

Re-check 2026-11-29 (findery and Grep against the tree): the landed rows and consolidations are removed, section 4 names the outcome, and the open items are in the Limits table.

Follow-up, same day: F1 (the box rows) and F2a (the narrow counter) were
**reproduced** and fixed — `compile_pass/oop/trait_dispatch_boxed_value_impl_throws`
exited 3 before the fix, `compile_pass/arrays/index_i8_counter_wraps_negative_traps`
ran past the array at `-O2`. F2a needed a second condition the audit did not
name: restricting the induction rule to 64-bit counters alone cost every `i32`
`while (i < n)` its lower-bound elision, so a counted loop's own header
(`guarded_steps`) is the other way a step is admitted. F5's seven writers go
through `BoundsCheckPolicy::elide`; the proof tag is not stored. F12 holds
over the corpus (`arena_stamp_agreement`: no disagreement, floor above zero). The
CONV-040 gaps of F2/F4/F14 are closed. F10, F7, F11 and the provenance of F5 remain.

Follow-up (lot 5): F2's last two recomputing consumers (`loop_bounds_hoist`,
`strength_reduce`) read the one door, `proven_nonneg_locals(body)`, which unions both
engines over the body handed in. Over the sema corpus the door agreed with the old
stamp-plus-relational union at every one of its 13 584 calls (723 with a non-empty
stamp), so recomputing the literal half moved no answer.

Follow-up (lot 5): F11's second recogniser is gone. `termination/counted_for.rs`
asks `axle_hir_facts::loops::counted::of_for_either_way` (the shape, either
direction) and keeps only its rigour on top: a loop-owned induction, a unit step,
a header compared in the induction's own type (a check the old recogniser did not
make), an invariant limit. Over the sema corpus the two agreed on all 190 C-style
`for` loops, 10 proven by both.

Follow-up (lot 5): F7 has one read door. `axle_hir_facts::place::counts::BufferCounts`
reads the declared count against the body's writes and answers `Trusted(n)` or
`Rebound`; `len_source`, `auto_vectorize` and `array_idioms` all read it, and the
`buf_count` repair is deleted, since nothing read the field after `len_source`. The
field now holds the declaring count for the whole pipeline, and no reader sees it
raw.

The question asked of each fact: how many places answer it, at which point in
the pipeline, through which carrier, and who reads it.

Pipeline points referred to below (`hir_analyses/schedule.rs`,
`schedule_bounds.rs`):

```
error_numbering ─► may_throw ─► tail_call ─► call_effects ─► purity ─► termination
 ─► cold_fn ─► arena_usage ─► nofree ─► ctor_init ─► zero_init ─► loop_shape
 ─► alloc_routing ─► loop_arena_scope ─► trip_count ─► loop_unroll ─► len_source
 ─► buf_count ─► field_len ─► index_signedness ─► scalar_signedness ─► div_guard
 ─► range ─► bounds_dom ─► bounds_redundancy ─► template_body ─► realloc_idiom (R)
 ─► relational ─► accessor_shape ─► fault_lower (R) ─► accessor_coalesce (R)
 ─► narrowing_roundtrip (R) ─► may_throw_post_fault ─► call_effects_post_fault
 ─► positive_range … inline_decision ─► subclass_closure ─► trait_dispatch_rows
 ─► thread_locality ─► trait_box_synth ─► … ─► loop_bounds_hoist … ─► nonneg_params
 ─► short_trip ─► unpredictable_branch ─► array_count_check_downgrade
 ─► assume_utility ─► mersenne_modulo (R) ─► access_bytes ─► monitor_exclusion
 ─► hash_key_usage
(R) = RewritePass: it rewrites bodies after the stamps above it were computed
```

---

## 1. Fact inventory

| # | Fact (the question in plain words) | Decider(s) | Carrier | Readers | Duplicates / re-derivations | Risk |
|---|---|---|---|---|---|---|
| F2 | Is this local `>= 0` (per-function set)? | `arithmetic/index_signedness/nonneg.rs:40` `compute_nonneg_locals` (literal seed, any write demotes); `bounds/relational/dataflow/nonneg.rs` (least fixpoint plus self-induction) | one door, `proven_nonneg_locals(body, premise)` (`bounds/relational/dataflow/nonneg.rs:112`), which recomputes both engines over the body it is handed; `HirFunction::nonneg_locals` is stamped by `index_signedness/run.rs:21` through `set_nonneg_locals`, for the introspection tools | the consumers call the door: `bounds_redundancy/run.rs:22`, `loop_bounds_hoist/run.rs:58`, `accessor_coalesce/rewrite.rs:44`, `hir_passes/numeric/strength_reduce.rs:87` | The two engines still use different write scans: `relational/dataflow/nonneg/def_scan.rs` (`DefScan`) classifies writes by hand, not through `ExprWrite` | S3 (the two scans can disagree on a new place kind). **Open**, see Limits |
| F10 | Does a call leave caller-visible memory untouched? | `CalleeWrites` (`axle_hir/src/verdict/writes.rs`), stamped as `HirFunction::writes_when_called` by `effects/callee_writes.rs`, and read by `call_effects.rs` (`preserves_caller_locals`, `caller_buffers`), `loop_bounds_hoist/stable_callees.rs` and `relational/graph/field_barrier.rs` (`WriteFacts`); `effects/nofree.rs`; LICM `hir_passes/loops/licm/invariance.rs` (`is_hoistable_call`, purity `memory(none)`); `fault_lower/write.rs:316` `is_pure` (expression whitelist) | `HirFunction::writes_when_called`; `HirProgram::purity` | codegen load caches; relational barrier; hoist admission; LICM; fault_lower | The write summary is one door now. Still read beside it: LICM's purity test and fault_lower's expression whitelist. The divergence between the hoist and the barrier is closed by the shared summary (its agreement test is `tests/callee_writes_agreement.rs`). | S3. **Open** in part, see Limits |
| F13 | Does the ctor initialise every field? / does the class need the pre-ctor memset? | `memory/ctor_init.rs:103`; `memory/zero_init.rs` | `HirFunction::ctor_inits_all` (setter); `HirProgram::requires_zero_init` | codegen `read/class/policy.rs:37` | Single writer. Reads the pre-fault may_throw (conservative). | S3 |
| F15 | Is a `synchronized` monitor uncontendable? | `memory/monitor_exclusion.rs:42` (escape `Confined` + `SlotClass::Direct`) | `HirSynchronizedStmt` exclusion (setter) | codegen `synchronized` | Reads the existing proofs; does not re-derive them. Uses bare `HashSet<u32>` local ids (CONV-016). A third "can another thread see it" decider beside `thread_locality` and `AllocEscape`, at a different granularity. | S3 |
| F16 | Is this function a bounded-read/write accessor? | `relational/interproc/accessor_stamp.rs:33` (stamp); `fault_summaries` recomputed in `accessor_coalesce/shape.rs:53` | `HirFunction::accessor` (setter) | fault_lower `recognise.rs:94`, `write.rs:68`; accessor_coalesce | Summary recomputed after fault_lower rewrote bodies. Mitigated by a cross-check at `shape.rs:65`. | S3 |
| F17 | Divisor proven `>= 1` / magic multiply | `div_guard.rs`, `positive_range.rs`, `loop_invariant_divisor.rs` through `shared/div_facts` | `Stamped<DivGuard>` with a `PassId` | codegen division | Three writers, but **one mechanism with recorded provenance**: the model the others should copy. | — |
| F18 | Which call sites reach a function? (needed for parameter facts) | `shared/enumerated_calls.rs` (walks `program.types`) **and** the stamped `address_taken` / `subclass_closure` / `trait_dispatch_rows` | recomputed + union | nonneg_params, relational interproc | Duplicated on purpose: its doc (`:36-44`) says the stamped tables are written after the earliest consumer. This is a schedule-forced duplicate. | S3 |
| F19 | Loop guard ranges / class invariants / call interface facts / discharged faults | `range` driver, `nonneg_params`, `relational` | `HashMap<HirNodeId, …>` side tables (`fact_doors.rs:107-172`) | fault_lower `lower.rs:83`, short_trip, codegen none | Read only before the rewrites that re-mint ids, except `loop_guard_ranges` (short_trip, after them). A miss there is conservative. | S3 |
| F20 | Cold `if` arm / unpredictable branch | `cold_fn`, `unpredictable_branch` | `HashMap<HirNodeId, ColdArm>`, `HashSet<HirNodeId>` | codegen `read/program.rs:58,67`, `stmt/if_stmt.rs:55` | `cold_if_arms` is keyed before the rewrites; a miss drops metadata only. | S3 |
| F21 | Index / scalar signedness | `index_signedness`, `scalar_signedness` | node fields with setters | codegen `gep.rs`, ops | Single writer each. | — |

Facts scanned on 2026-11-18: **21** (F1–F21). Answered in two or more places then: **11**.
Rows removed by the 2026-11-29 re-check (landed): F1, F2a, F3, F4, F5, F6, F7, F8, F9, F11, F12, F14. Their codegen re-derivations are gone (`count_is_nonneg`, `nonneg_values` and `BoundsCheckPolicy::elide` have no reader in `axle_codegen` or the sema passes now), and the bare writes of `check`, `strategy` and `fill_byte` go through setter doors.
Partial `_ =>` deciding a fact: `relational/dataflow/nonneg.rs:241` (`_ => false`, conservative) and `fault_lower/write.rs:334` (`_ => false`, conservative). Both err the safe way, so neither is flagged.

---

## 2. The patterns behind the duplicates

| Pattern | Instances | Why it happens |
|---|---|---|
| **A fact needed before its writer runs.** A consumer rebuilds the fact from a pure builder or a walk, because the stamped table is written later. | F1 (`build_by_trait` vs `TraitRows`), F18 (`enumerated_calls`), F10 (`call_effects` blind to purity) | The schedule order is a list. Nothing makes the early consumer and the late table share one builder, so the rebuilt copy drifts. F1 already has. |
| **Two engines, then a union at each consumer.** | F2 (landed: the union is one door, `proven_nonneg_locals`) | The union was not a fact anybody owned, so each consumer decided which engines count. |
| **A stamp that lies until it is repaired.** | F7 (`static_buf_count`) | The raw value is written at lowering, then corrected by an analysis. Transforms that run in between must remember to read the projection. |
| **Codegen asks the interval table directly.** | F3, F4 | sema has one reader (`nonneg_facts`), but `axle_codegen` cannot link it (layer law), so it re-spells the test. |
| **Monotone verdicts written bare by many passes.** | F5, F14 | "Only ever elide" makes the writes look harmless, so no setter was added. The *proofs* still differ per writer. |

---

## 3. Consolidation list (highest risk first)

### C3. One non-negative-local door (F2) — S1/S3

- **Status:** landed in part. The one door `proven_nonneg_locals(body, premise)` (`bounds/relational/dataflow/nonneg.rs:120`) is in place, and every consumer recomputes through it. The index-only stamp `set_nonneg_locals` (`index_signedness/run.rs:21`) is written by one pass and read by no consumer.
- **Why the stamp is not read:** the door's doc says the consumers may run before `index_signedness` stamps the set (`strength_reduce`, a lambda body) or after a rewrite of the body, so both engines are recomputed on the body handed in. The earlier plan to union the stamp into every consumer is withdrawn.
- **Open:** the relational `DefScan` write set, which still matches `HirExprKind` by hand instead of reading `ExprWrite` (ledger §903).
- **Guard for the open part:** an agreement test over the corpus that every local `ExprWrite` reports as written is a definition or an exclusion in `DefScan`.

## 4. Open after this re-check

- The consolidations C1, C2, C4 to C9 and the top-five risks of the first scan (F1, F2a, F3, F4, F5, F7, F8, F9, F11, F12, F14) landed; their rows and sections are removed. The verdicts in section 5 keep the outcome.
- Still open: the relational `DefScan` write scan (C3, Limits), the `analysis!` row of `loop_bounds_hoist` that writes `check` (§449), and the `HirNodeId`-keyed side tables (Limits).

---

## 5. Verdicts

- **C8 (F9, the tail half of F8).** Confirmed by reading, not by a corpus program:
  `call_effects` only ever set `Tail`, so its rerun after `fault_lower` could not
  clear one, and the site set it projected was the one built before the
  rewrites re-minted their nodes. No corpus sample moves a tail call through
  those rewrites, so the corpus sweep stays green with the old one-way stamp.
  `tail_call_post_fault` recomputes the set on the rewritten bodies and
  `call_effects` stamps both ways; a unit test of the pass pins the clearing
  (seen red with the one-way stamp), and `axle_sema/tests/stamp_freshness.rs`
  holds every `Tail` reaching codegen to the final set.
- **C8 (`ctor_inits_all`, `no_free`).** Not recomputed: `ctor_init` is a `Lower`
  row, so a rerun after the rewrites would be a mandatory one, and the stale
  direction of both keeps a memset or withholds a `nofree`. Held instead by the
  same sweep, each with a floor: no constructor claims every field written
  while its mask lets something out, and no `no_free` function releases or
  resets an arena in the body codegen receives; each seen red by dropping the
  `may_throw()` guard of `ctor_init` and by stamping every function `no_free`.
  `cold_fn` and `nofree` never read `may_throw`, though the ledger line said
  they did; `cold_functions` stays unrechecked by design, an advisory layout
  hint.
- **F8 (the carriers).** One carrier: `HirFunction::escapes`. The program set
  left first (no reader kept it; `HirFunction::may_throw()` and
  `HirProgram::may_throw_for` project the mask), then the serialised bool with
  the v85 schema bump. A test pins both doors to the mask on a real program,
  seen red with `may_throw_for` answering false.
- **C5 (F5).** Done as `check: Stamped<BoundsCheckPolicy>` on both node shapes,
  one door each, the protocol in `Stamped::concluded` (replaced whole only when
  the policy moves, so the first prover is recorded). `BoundsCheckPolicy::elide`
  is gone: the four helpers that took a pattern-bound `&mut` policy return a
  `#[must_use]` verdict, and their callers write it through the door. Every
  writer names its system (`PassId::FaultLower`, `Reason::AuthorWaived` and
  `Reason::SynthesisedInBounds` appended, schema 85). Guards: the `concluded`
  tests, a metadata round-trip of the provenance (red under `#[serde(skip)]`),
  and `test_each_elision_system_names_itself_on_its_probe` in the adversarial
  module (`hir_analyses/bounds/mod.rs`) (red when `concluded` replaces unconditionally: the literal probe then
  names `Range`). `fact-write-outside-setter` now follows the pattern bindings
  (`HirExprKind::Index(i)`, `HirLValue::Index { check, .. }`), so a bare
  `*check = …` is refused.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| The relational least-fixpoint write scan `DefScan` (`hir_analyses/bounds/relational/dataflow/nonneg/def_scan.rs`) classifies writes with its own `HirExprKind` match; the shared classifier `ExprWrite` (`axle_hir/src/expr/writes.rs`), which `bounds-and-length.md` names as the one the relational kill sets read, is not used there | Not finished | `ExprWrite` (`axle_hir::expr::writes`) | §903 (staged) |
| `loop_bounds_hoist` is an `analysis!` row (`hir_analyses/schedule.rs:288-289`) that writes `check` through `set_check` (`loops/loop_bounds_hoist/groups.rs:335`) | Not finished | a `rewrite!` row (`hir_analyses/schedule_row.rs:77`), or a destroys set that names the bounds stamps | §449 (`refactor.md:L1556`) |
| `nonneg_values` and `discharged_faults` are `HirNodeId`-keyed side tables written beside the node fields | Not finished | the node fields, as `set_check` did for the bounds verdict | §16.6 (`tooling.md:L725`), §32 (`refactor.md:L527`) |
| The write effect beyond `CalleeWrites`: LICM `is_hoistable_call` tests `purity` (`memory(none)`), and `fault_lower/write.rs:315` `is_pure` is an expression whitelist | Not finished | `CalleeWrites` (`axle_hir/src/verdict/writes.rs`) | §653 (`refactor.md:L2590`) |
| `monitor_exclusion` keys its sets on bare `HashSet<u32>` local ids (`hir_analyses/memory/monitor_exclusion.rs:44`) | Not finished | a `LocalId` newtype (CONV-016) | §904 (staged) |

Not re-checked this lot: the `cold_if_arms` and `unpredictable_branch` keys (F20), and the `_ =>` arms at `relational/dataflow/nonneg.rs:241` and `fault_lower/write.rs:334`.
