# Deciders scan — `hir_analyses/**` and `axle_hir_facts/**` (ownership excluded)

Date: 2026-11-18. Read-only scan, by reading; nothing was built or run. Every
"S1" below is a **reading claim**: each one names the sample that would
confirm or clear it.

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
| F1 | Which bodies can a trait slot reach? | `axle_hir_facts/src/call/trait_rows.rs:51` `build_by_trait` (class rows only) **and** `trait_rows.rs:94` `TraitRows::of` (class rows plus box rows) **and** the published table `dispatch/trait_dispatch_rows.rs:39`, extended by `trait_box_synth.rs:31` | recomputed (pure value) + `HirProgram::trait_dispatch_rows` | may_throw `effects/may_throw.rs:70` (**no box rows**); termination `effects/termination/compute.rs:21` (box rows); loop_bounds_hoist `loops/loop_bounds_hoist/run.rs:42` (box rows); `hir_passes/reach/reached.rs:69`, `reach/type_edges.rs:98`, `hir_checks/concurrency/async_check.rs:67` (no box rows); codegen switch = published table (box rows) | **Two answers.** `from_hir.rs:280-300` treats a trait that has *some* rows as complete. If a trait has both class implementers and a boxed primitive implementer, may_throw never sees the box shim. | **S1**: a throwing primitive impl reached through a trait call is marked non-throwing (no unwind, wrong `call_effects`) |
| F2 | Is this local `>= 0` (per-function set)? | `arithmetic/index_signedness/nonneg.rs:40` `compute_nonneg_locals` (literal seed, any write demotes); `bounds/relational/dataflow/nonneg.rs:85` `nonneg_locals` (least fixpoint plus self-induction) | `HirFunction::nonneg_locals`, assigned bare at `index_signedness/run.rs:18`, **plus** recomputed sets | bounds_redundancy `bounds_redundancy/run.rs:22` (stamp only); relational `dataflow/units.rs:104` (union); fault_lower `fault_lower/run.rs:31` (union); accessor_coalesce `accessor_coalesce/rewrite.rs:46` (union); loop_bounds_hoist `loop_bounds_hoist/run.rs:59` (seed scan only, recomputed); `hir_passes/numeric/strength_reduce.rs:79` (recomputed) | Two engines and three call shapes (stamp, union, recompute). The union is computed three times. The two engines use different write scans: `axle_hir::collect_binding_writes` vs a hand-rolled `DefScan` (`relational/dataflow/nonneg.rs:128`). | **S1** (see F2a), S3 (consumers prove different amounts) |
| F2a | Does `i = i + c` / `i += c` / `i++` keep `i >= 0`? | `relational/dataflow/nonneg.rs:190` `is_induction_step`; `:158` Compound `+=` literal; `:167` IncDec | recomputed | the F2 unions → drop the `index < 0` half (fault_lower, accessor_coalesce), relational lower bound | The rule takes "~2^63 increments to wrap" as given (`:187`). It checks neither the local's width (i8/i16/i32 wrap after 2^7/2^15/2^31 steps) nor the size of `c` (`i += 2^62` wraps in two steps). | **S1**: an elided lower-bound check on a wrapped negative index |
| F3 | Is this *node's* value `>= 0` / in `[lo, hi]`? | `bounds/range/driver.rs:37` (replace), `arithmetic/nonneg_params/tours.rs:133` (extend), single reader `shared/nonneg_facts.rs` `interval_proves_nonneg` | `HirProgram::nonneg_values: HashMap<HirNodeId, Interval>` (side table) | sema: `array_count_check_downgrade.rs:77` (reader), `positive_range.rs:90`, `assume_utility/filter.rs:66` (`contains_key`, withhold direction), `accessor_coalesce/rewrite.rs:68`, `nonneg_params/call_sites.rs:47`. codegen: `read/program.rs:90` `proven_count_ceiling`, `read/program.rs:109` `count_is_nonneg` | **Codegen bypasses the one reader.** It tests `lo >= 0` itself instead of `bounds::is_nonneg`. Side table keyed by `HirNodeId`, read after four rewrites (realloc_idiom, fault_lower, accessor_coalesce, mersenne_modulo). They re-mint or drop ids, so a lookup misses: conservative. | S2/S3 now. S1 if a depositor ever parks a non-`SRC_RANGE` interval (the sema reader filters by source; codegen does not) |
| F4 | Does `new T[n]` / `[v; n]` need the negative-count guard? | sema: `memory/alloc_routing/strategy.rs:195` (literal), `memory/array_count_check_downgrade.rs:86` (range). **codegen**: `aggregates/array/repeat.rs:176` for `ArrayRepeat` | `HirNewArray::runtime_check` (bare writes at `alloc_routing/router.rs:51` and `array_count_check_downgrade.rs:86`); none for `ArrayRepeat` | `mem/new_array.rs:99` | **CONV-001**: one question, decided in sema for `NewArray` and in codegen for `ArrayRepeat`. The two use different predicates (sema: tagged reader, skipped on a stdlib build; codegen: raw interval, no stdlib exclusion). | S2 (guard kept or dropped inconsistently), S1 if the predicates diverge on a `⊥`-adjacent case |
| F5 | Which accesses `arr[i]` are proven in bounds? | `range/place.rs:86`, `bounds_dom/sig.rs:150`, `bounds_redundancy/spine.rs:111`, `relational/graph/cfg/expr.rs:208`, `fault_lower/write.rs:388`, `loop_bounds_hoist/groups.rs:328,352`; lowering-time `hir_builder/bounds/mod.rs:159,171` | `HirIndexExpr::check` / `HirLValue::Index.check` (on the node) | codegen `mem/index/gep.rs` via `IndexAccess.check` | Seven analysis writers plus one at lowering, **all bare `*check = Elided` assignments: no `set_check`** (CONV-040). Each writer carries its own kill set (reassignment, call, address-of). The writes only ever elide, so they cannot conflict, but no proof is recorded beside the verdict. | **S1** if any one of the seven kill sets is short (a single hole un-guards the access) |
| F6 | What is this access's length source? | `hir_builder` `len_source_of(ty)` (`hir_builder/bounds/mod.rs:142`); `length/len_source.rs:284,300,311` (Const/Header); `length/field_len/stamp.rs:78,92` | `HirLenSource` on the node, through `set_len_source` / `set_index_len_source` | codegen `mem/index/length.rs:85`, `loops/precheck.rs:101`, `mem/prefetch.rs:115`; sema bounds_dom, range, relational, loop_bounds_hoist | **CONV-001**: codegen `mem/index/gep.rs:68` `IndexAccess::unchecked` derives a `len_source` for vector builtins from `receiver.kind` + `static_buf_count`. No stamp exists on the vector-builtin call. | S3 (GEP shape); S1 if `static_buf_count` were stale (it is repaired, see F7) |
| F7 | What is this local's buffer count, as long as it names its first buffer? | stamp `hir_builder/stmt/var_decl.rs:99` (raw); repair `length/buf_count.rs:57` (an analysis); projection for transforms `axle_hir_facts/src/place/counts.rs:43`; `len_source.rs:87-104` (`DeclaredCounts` + `rebound`, its own table); `relational/invariant/static_lengths.rs` | `HirLocal::static_buf_count` (lies until `buf_count` runs) | `hir_passes/idioms/array_idioms/mod.rs:100`, `auto_vectorize`, codegen `read::local::static_buffer_count` (`gep.rs:69`) | Four places answer "trusted count". The field is **unsound until it is repaired**: transforms have to remember to read the projection instead. | S1 class (memory `stale-static-buf-count`), held today by the repair |
| F8 | Can this function raise? | `effects/may_throw.rs:65` run twice (`may_throw`, `may_throw_post_fault`) | `HirFunction::may_throw` **and** `HirProgram::may_throw` (two carriers, one writer; agreement asserted in a test at `may_throw.rs:1019`) | `call_effects.rs:51`, ctor_init (requires), loop_bounds_hoist (`may_throw_post_fault`), codegen through `call.effect` | Recomputed after fault_lower/accessor_coalesce. ctor_init, zero_init, cold_fn and nofree keep the **pre-rewrite** answer. That is a superset, so the error is conservative. F1 breaks the superset claim. | S3, S1 through F1 |
| F9 | Is a call in tail position? | `effects/tail_call.rs` | `HirProgram::tail_call_sites: HashSet<HirNodeId>` → projected onto `call.effect` by `call_effects.rs:400` | codegen `tail` qualifier through `CallEffect` | Projected twice (pre- and post-fault). The set is keyed by `HirNodeId` and computed **before** three rewrites. A re-minted call misses: conservative (no `tail`). | S3 |
| F10 | Does a call leave caller-visible memory untouched? | `call_effects.rs:426` `preserves_caller_locals` (types + may_throw); `effects/purity.rs` (`memory_effect`); `effects/nofree.rs:53` (`no_free`); `relational/graph/field_barrier.rs:66` (purity && no_free); `loop_bounds_hoist/callee_stores.rs:36` + `scan.rs` (own body walk); `fault_lower/write.rs:315` `is_pure` (expression whitelist) | `CallEffect::preserves_caller_locals`; `HirProgram::purity`; recomputed walks | codegen load caches; relational barrier; hoist admission; fault_lower | **At least five deciders.** `call_effects.rs:423-425` states it cannot read purity because of schedule order, and the post-fault rerun keeps that blind rule. The hoist's walk and the relational barrier answer the same "may this callee move my array?" question with different rules. | S1 if hoist and barrier diverge on a store; S3 otherwise |
| F11 | Does this loop terminate / is it counted? | `effects/termination/counted_for.rs` (own `Root`, strict `<`, ±1); `axle_hir_facts/src/loops/counted.rs` (`CountedShape`, used by hoist/short_trip/array_idioms/unzeroed_alloc); `loops/trip_count.rs:140` (literal range), `shared/mul_induction` | `mustprogress` stamp; `HirLoopMeta::trip_count`; recomputed shapes | codegen `mustprogress`, `!prof`; hoist; short_trip | termination does **not** use `counted::CountedShape`: two recognisers for "counted loop". Each is one-sided, but `mustprogress` on a loop that does not end is UB. | S1 (low probability), S3 |
| F12 | Does the function use the arena? | `effects/arena_usage.rs:39` through `axle_hir::block_contains_arena_alloc` | `HirFunction::uses_arena` + `HirProgram::uses_arena` | codegen arena reset; `nofree.rs:80`; `inline_decision.rs:229` | Computed once, **before** four RewritePasses. Every rewrite declares `destroys = FactSet::NONE`, and none of them mints an `ArenaAlloc` today. Nothing guards that. | S1 latent (missed reset = UAF, `schedule.rs:70-71`) |
| F13 | Does the ctor initialise every field? / does the class need the pre-ctor memset? | `memory/ctor_init.rs:103`; `memory/zero_init.rs` | `HirFunction::ctor_inits_all` (setter); `HirProgram::requires_zero_init` | codegen `read/class/policy.rs:37` | Single writer. Reads the pre-fault may_throw (conservative). | S3 |
| F14 | Allocation tier / fill byte | `memory/alloc_routing/router.rs:34-87` | `HirAllocStrategy` on the node; `ArrayRepeat.strategy`, `fill_byte`, `HeapArrayInit.strategy`, `ArrayConcat.strategy` assigned **bare** (`router.rs:61,66,79,87`) | codegen alloc lowerers | One decider. The comment at `router.rs:30-33` relies on codegen short-circuiting the FFI-handle classes, which is a decision taken in codegen. CONV-040 gap on the bare fields. | S3 |
| F15 | Is a `synchronized` monitor uncontendable? | `memory/monitor_exclusion.rs:42` (escape `Confined` + `SlotClass::Direct`) | `HirSynchronizedStmt` exclusion (setter) | codegen `synchronized` | Reads the existing proofs; does not re-derive them. Uses bare `HashSet<u32>` local ids (CONV-016). A third "can another thread see it" decider beside `thread_locality` and `AllocEscape`, at a different granularity. | S3 |
| F16 | Is this function a bounded-read/write accessor? | `relational/interproc/accessor_stamp.rs:56` (stamp); `fault_summaries` recomputed in `accessor_coalesce/shape.rs:53` | `HirFunction::accessor` (setter) | fault_lower `recognise.rs:94`, `write.rs:68`; accessor_coalesce | Summary recomputed after fault_lower rewrote bodies. Mitigated by a cross-check at `shape.rs:65`. | S3 |
| F17 | Divisor proven `>= 1` / magic multiply | `div_guard.rs`, `positive_range.rs`, `loop_invariant_divisor.rs` through `shared/div_facts` | `Stamped<DivGuard>` with a `PassId` | codegen division | Three writers, but **one mechanism with recorded provenance**: the model the others should copy. | — |
| F18 | Which call sites reach a function? (needed for parameter facts) | `shared/enumerated_calls.rs` (walks `program.types`) **and** the stamped `address_taken` / `subclass_closure` / `trait_dispatch_rows` | recomputed + union | nonneg_params, relational interproc | Duplicated on purpose: its doc (`:36-44`) says the stamped tables are written after the earliest consumer. This is a schedule-forced duplicate. | S3 |
| F19 | Loop guard ranges / class invariants / call interface facts / discharged faults | `range` driver, `nonneg_params`, `relational` | `HashMap<HirNodeId, …>` side tables (`fact_doors.rs:107-172`) | fault_lower `lower.rs:83`, short_trip, codegen none | Read only before the rewrites that re-mint ids, except `loop_guard_ranges` (short_trip, after them). A miss there is conservative. | S3 |
| F20 | Cold `if` arm / unpredictable branch | `cold_fn`, `unpredictable_branch` | `HashMap<HirNodeId, ColdArm>`, `HashSet<HirNodeId>` | codegen `read/program.rs:58,67`, `stmt/if_stmt.rs:55` | `cold_if_arms` is keyed before the rewrites; a miss drops metadata only. | S3 |
| F21 | Index / scalar signedness | `index_signedness`, `scalar_signedness` | node fields with setters | codegen `gep.rs`, ops | Single writer each. | — |

Facts scanned: **21** (F1–F21).
Facts answered in two or more places: **11** (F1, F2, F2a, F3, F4, F5, F6, F7, F10, F11, F18).
Codegen re-derivations: **3** (`repeat.rs:176`, `gep.rs:68`, `read/program.rs:109`/`:90` testing the interval without the reader).
CONV-040 gaps (bare writes): `check` (7 sites), `nonneg_locals` (`index_signedness/run.rs:18`), `runtime_check` (`router.rs:51`, `array_count_check_downgrade.rs:86`), the `ArrayRepeat`/`HeapArrayInit`/`ArrayConcat` strategy and `fill_byte` (`router.rs:61-87`).
Partial `_ =>` deciding a fact: `relational/dataflow/nonneg.rs:238` (`_ => top`, conservative) and `fault_lower/write.rs:334` (`_ => false`, conservative). Both err the safe way, so neither is flagged.

---

## 2. The patterns behind the duplicates

| Pattern | Instances | Why it happens |
|---|---|---|
| **A fact needed before its writer runs.** A consumer rebuilds the fact from a pure builder or a walk, because the stamped table is written later. | F1 (`build_by_trait` vs `TraitRows`), F18 (`enumerated_calls`), F10 (`call_effects` blind to purity) | The schedule order is a list. Nothing makes the early consumer and the late table share one builder, so the rebuilt copy drifts. F1 already has. |
| **Two engines, then a union at each consumer.** | F2 (three sites union the two sets by hand, a fourth uses one engine only) | The union is not a fact anybody owns, so each consumer decides which engines count. |
| **A stamp that lies until it is repaired.** | F7 (`static_buf_count`) | The raw value is written at lowering, then corrected by an analysis. Transforms that run in between must remember to read the projection. |
| **Codegen asks the interval table directly.** | F3, F4 | sema has one reader (`nonneg_facts`), but `axle_codegen` cannot link it (layer law), so it re-spells the test. |
| **Monotone verdicts written bare by many passes.** | F5, F14 | "Only ever elide" makes the writes look harmless, so no setter was added. The *proofs* still differ per writer. |

---

## 3. Consolidation list (highest risk first)

### C1. One trait-reach answer (F1) — S1

- **Becomes:** `TraitRows::of` is the only builder. `build_by_trait` becomes private, and `TraitPolicy::Expand` takes `&TraitRows`, so the box rows cannot be left out by construction.
- **Removes:** the `build_by_trait` calls at `may_throw.rs:70`, `hir_passes/reach/reached.rs:69`, `reach/type_edges.rs:98`, `hir_checks/concurrency/async_check.rs:67`, and `axle_stdlib/build_modules/wait_export.rs`.
- **Guard:**
  - a `compile_pass` sample: a trait with one class implementer that does not throw and one primitive `impl` that throws, called through the trait inside `catch`; `EXPECTED_EXIT` must be the caught path;
  - a corpus agreement test: for every `TraitSlot` edge, `may_throw`'s expansion equals `trait_dispatch_rows[...]` after `trait_box_synth`;
  - non-vacuity floor: at least one trait in the corpus has both class rows and box rows.

### C2. Width-aware self-induction (F2a) — S1

- **Becomes:** the induction rule moves into the kernel transfer table as a loop-bound obligation, not a consumer exception. At a minimum it is admitted only for an `i64`/`u64` local and a step `c <= 1`. Anything else answers ⊤.
- **Removes:** the policy at `relational/dataflow/nonneg.rs:190` and the `+= literal` and `++` exemptions at `:158` and `:167` as written.
- **Guard:** an `i8` counter `while (i < n) { s += a.get(i) ?? 0; i++ }` with `n > 127` must keep the lower guard and trap (or read the `??` default), never read `a[-128]`. Red today if the reading is right. Floor: the `i64` twin still elides.

### C3. One non-negative-local set, stamped once (F2) — S1/S3

- **Becomes:** `index_signedness` stamps `HirFunction::nonneg_locals` as the union of both engines, through a new `set_nonneg_locals`. The unions at `units.rs:104`, `fault_lower/run.rs:31` and `accessor_coalesce/rewrite.rs:46`, and the recomputation at `loop_bounds_hoist/run.rs:59`, read the stamp. The relational `DefScan` takes its write set from `axle_hir::collect_binding_writes` (the exhaustive `HirExprKind::write`), so a new place kind cannot slip through one scan and not the other.
- **Rewrites:** fault_lower and accessor_coalesce do not add local writes. The stamp stays valid after them, and a debug assertion in `RewritePass` can hold that.
- **Guard:** an agreement test over the corpus checking that every consumer's set equals the stamp; floor: at least one local the relational engine proves and the seed scan does not.

### C4. Negative-count guard decided in sema for every array form (F4, F3) — S2/S1

- **Becomes:** `ArrayRepeat` carries a `runtime_check: ArrayCountCheck` field. `alloc_routing` stamps it and `array_count_check_downgrade` downgrades it with the same reader. `repeat.rs:176` reads the field. `count_is_nonneg` is deleted. `proven_count_ceiling` stays a reader but becomes a stamped `count_ceiling` on the node, so codegen tests no interval.
- **Removes:** one codegen decision, and the `nonneg_values` reads in `read/program.rs:90,109`.
- **Cost:** a `CURRENT_SCHEMA_VERSION` bump (new serialised HIR field).
- **Guard:** the IR test `[v; n]` with `n` proven `>= 0` has no sign compare, and its twin with an unproven `n` keeps one. The stdlib build keeps the guard, exactly as `NewArray` does.

### C5. `set_check` with a proof tag (F5) — S1 latent

- **Becomes:** `HirIndexExpr::set_check(Elided, by: ElisionProof)`, where `ElisionProof` is a total enum naming the seven systems plus lowering, in the shape of `Stamped<DivGuard>` (F17). The `fact-write-outside-setter` lint then pins every writer.
- **Removes:** seven bare assignments.
- **Guard:** the `adversarial_tests` in `bounds/mod.rs` assert the *proof* as well as the policy, so a probe elided by an unexpected system goes red.

### C6. Vector-builtin length stamped by `len_source` (F6, F7) — S3

- **Becomes:** `len_source` stamps the `HirLenSource` of a vector-builtin buffer argument (a field on the `VectorBuiltin` call target). `IndexAccess::unchecked` reads it.
- **Removes:** `gep.rs:68-72`, the last codegen read of `static_buf_count` for a length.
- **Guard:** the existing vector-load IR tests keep `[N x T]` GEPs; floor: one sample with a const-count local.

### C7. Write-effect question in one place (F10) — S1/S3

- **Becomes:** one kernel-backed `CalleeWrites` summary per function (`writes_nothing`, `no_free`, `stored_slots`), computed after the call graph. Three consumers read it: the relational field barrier, the hoist admission (`callee_stores.rs`) and `preserves_caller_locals`. The post-fault `call_effects` reads it as well.
- **Removes:** the comment at `call_effects.rs:423-425` and the walk in `callee_stores.rs`.
- **Guard:** a corpus agreement test: no callee the hoist admits is refused by the barrier for the same field slot, and the reverse; floor: one admitted callee storing a scalar field.

### C8. Freeze facts across the analyses-phase rewrites (F8, F9, F12, F19, F20) — S1 latent

- **Becomes:** each `RewritePass` declares which facts it *preserves* rather than `destroys = NONE`. The runner asserts in debug builds that `uses_arena` and the `HirNodeId`-keyed tables are unchanged when they are recomputed after the rewrite. That proves the "NONE" claim instead of trusting it.
- **Guard:** the debug assertion over the whole corpus; seen red by adding an `ArenaAlloc` in a test rewrite.

### C9. One counted-loop recogniser (F11) — S3 (S1 low)

- **Becomes:** `termination/counted_for.rs` asks `axle_hir_facts::loops::counted::CountedShape` and adds its strictness requirement on top.
- **Guard:** an agreement test checking that every loop termination proves is a `CountedShape`.

---

## 4. Top 5 risks

1. **F1:** `crates/2-sema/axle_sema/src/hir_analyses/effects/may_throw.rs:70` uses `build_by_trait`, which has no box rows (`axle_hir_facts/src/call/trait_rows.rs:51` vs `:94`). It reads a partial expansion as complete (`from_hir.rs:298`).
2. **F2a:** `crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/dataflow/nonneg.rs:190` checks neither width nor step size before treating a self-induction as non-negative (`:158`, `:167` likewise). The non-negative claim drops the `index < 0` half of the guard in fault_lower and accessor_coalesce.
3. **F5:** seven bare `*check = Elided` writers with no setter and no recorded proof: `range/place.rs:86`, `bounds_dom/sig.rs:150`, `bounds_redundancy/spine.rs:111`, `relational/graph/cfg/expr.rs:208`, `fault_lower/write.rs:388`, `loop_bounds_hoist/groups.rs:328,352`.
4. **F4:** `crates/3-codegen/axle_codegen/src/hir_codegen/aggregates/array/repeat.rs:176` decides the `ArrayRepeat` count guard in codegen, through `read/program.rs:109`, with a predicate different from sema's `array_count_check_downgrade.rs:73`.
5. **F12/F8:** `uses_arena` (`effects/arena_usage.rs:39`) and the pre-fault `may_throw`/`tail_call_sites` are computed before four RewritePasses that only *declare* `destroys = FactSet::NONE` (`schedule_bounds.rs:67-92`, `schedule.rs:144-150,349-354`).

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
  module (red when `concluded` replaces unconditionally: the literal probe then
  names `Range`). `fact-write-outside-setter` now follows the pattern bindings
  (`HirExprKind::Index(i)`, `HirLValue::Index { check, .. }`), so a bare
  `*check = …` is refused.
