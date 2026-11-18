# Ownership decision centre — architecture sketch

Status: accepted; migration in progress (steps 1, 1b, 2, 3, 4, 6, 7, 8, 9, 10 landed; 5 dropped). Author: `arch`. Date: 2026-11-17, updated 2026-11-18.
Resume from §0 below; the migration is closed, with its guards in `axle_sema/tests/ownership_agreement.rs`.

The rule this sketch enforces: **every ownership question has one decider,
stamped once, read everywhere**. A reader that recomputes a verdict is a second
decider, and two deciders diverge.

---

## 0. Where the work stands

### 0.0 Update 2026-11-18

| Commit | Content |
|---|---|
| `aec9270f8` | step 1b: `Departures { None, One, Exclusive, Stacked }`, `Refusal::MixedArms` |
| `e05312a5d` | step 2: `object_sharing` reads `CalleeReturns::hands_over` |
| `cdb6d6c3d` / `b4cdd5e5f` | §702 filed then fixed: `synth_dtor`'s shared-slot test was a third reader of "is this store a transfer"; `ProgramCallees` |
| `4d1950f58` | steps 3 + 4: `HirFunction::receiver_retention`, pass `retention` before the inliners, `ctor_self_containment` deleted, corpus guard `axle_sema/tests/receiver_retention.rs` |
| `70351efd6` | step 5 dropped (see §4) |
| `ed5456303` | step 7: `UnwindOwner`, `decide_unwind`, `HirFunction::unwind_owner`; codegen transcribes |

Deviations from §3, decided on reading the code:

- No schema bump: the stamps are `#[serde(skip)]`, recomputed per compilation like `AllocEscape`.
- `param_retention` is not built: no reader needs it once step 5 fell.
- The unwind owner rides on the constructor (`HirFunction`), not on each allocation payload: it depends on the constructor alone, and the payloads have no `Default` (96 literals).
- Step 8 alone would only rename `AllocEscape` (each tier already has its one releaser: stack dtor, heap scope release, arena rewind, refcount). It is worth doing only with step 9's departures, so 8 and 9 land together. The drop flag is a local `drop_insertion` mints itself, so a verdict stamped before it cannot name the flag: the flag key is the owning binding.

| `802b8cb50` | §700 fixed: `bindings/departing`, the frame owns a fresh binding until it leaves its block |
| `a347591a1` | §696, move off a statement's spine: `bindings/flag_in_place` marks the flag at the argument. Its corpus run found a double release: a move in a `let` initialiser, a `return` value or under a strict operator (`take(c) + 1`) at the declaring depth counted as off the spine, so an `own` hand-over that always happens was flagged and the caller kept a release; fixed by counting those spines in `flag_candidates` and walking operator operands in the one spine walk `CallMoves` shares. Form removed from §696, CHANGELOG line added |
| `fresh_storage` | `bindings/fresh_storage`: one definition of "fresh storage" (`FreshStorage::of`) for `flag_candidates`, `departing` and `hand_release`, which kept three partial matches that disagreed on arrays |

| `fileReleaseDecisions` | steps 8 + 9: heap sites decided from `SiteFacts` and filed per site (0.C); the scope release reads the filed decision |

| `releaseOwnerVerifier` | step 10: the table closed against every owned allocation site (0.C) |

Next: 11 (one field plan).

### 0.B What remains, in order

Every probe below is built with `axle build <file> -O 0 --alloc-stats` and run;
`allocs > frees` is the leak. Common header for the §696 probes:

```axle
class Node {
    pub n : i32;
    constructor(n : i32) { self.n = n; }
    drop() { self.n = 0; }
}
fn eat(own n : Node) : i32 { return n.n; }
```

**1. Done.** `a347591a1` verified and its regression fixed (see 0.0).

**2. Done.** §696 `b = a` then a move on one path: `bindings/flag_candidates` joins two
owners at a statement `target = source;` of their declaring block (`OwnerSet::joined`), and
`bindings/flagged_stores` releases the displaced value behind the target's own flag, withholds the
target, and enrols it on the source's flag. `reclaim_reassigned_local` stands aside for a planned
join. Still withheld: a store in a nested block, a target stored twice or moved before the store,
a stored source, and a target the declaration withheld (an arena object).

**3. Done.** §696 binding of a `for` header: the candidate clause is lifted, and the walk's
`ForLoop` arm emits the flag declaration ahead of the loop statement.

**4. The other §696 forms.** A call result that may alias (`hands_over` false)
stays withheld by design. `drop` in a branch is §482 (its own entry). A binding
of an `async fn` needs the flag as a coroutine-frame field. `httpline.axle` ~92
to re-measure.

**5. Done.** §695: `escape/handover/joined_tasks` stamps `HirLocal::launch_joins` on a reassigned
local whose every launch is awaited at every normal exit (`dataflow::pending`); the reclaim scan
counts that local's launch reads as holds instead of escapes
(`reclaim/local_reclaim::eligible_after_tasks`), and `reclaim/joined_displaced` binds the displaced
value to a temp at the store and files `CleanupEntry::ReleaseAfterTasks` for it in the declaring
block. Served: a store that is a statement of the declaring block, of a value a fresh allocation or
a handing-over call produces. The launch survey now answers per named local (a raised reference
beside a lent buffer no longer makes the buffer the task's). Still a leak: a store in a nested block
or a loop, a store from another name, a body with a `try`, a raise between the launch and the
await.

**6. Steps 8 + 9. Done** for the heap tier, the branch of confined objects, the stack object
and the counted object (see 0.C). Step 10 gave the arena tier and the array buffers their
owner; the displaced value of a reassignment (`reclaim/joined_displaced`) is not an allocation
site.

**7. Step 10, the verifier. Done** (0.C): the table is closed inside `drop_insertion` against
every owned allocation site, and `axle_sema/tests/release_owner_verifier.rs` holds the corpus.

**8. Step 11, one field plan.** `fields_with_shared_slots` is now one answer
read by both `synth_dtor` and `drop_insertion::fields::field_plan` (b4cdd5e5f),
but `FieldPlan::build` still solves twice (`enum_field_owners.rs` before the
transforms, `program_facts.rs` inside `drop_insertion`). Keep `synth_dtor`'s
solve, widen `released_enum_fields` to `released_fields`, and have
`drop_insertion` check both directions with the kernel's `FieldClaims::verify`
instead of solving again. The second solve also feeds overwrite reclaim for
non-enum fields, so the claim must be widened before the solve is removed.

**The second solve cannot go as written.** Solving the plan before and after
the transforms and comparing the eligible sets over the compile-pass corpus
(a temporary dump, since removed) gave the same answer for most programs and a
different one for the programs whose constructors `ctor_inline` splices into
a caller (`owned_object_field_freed`, `owned_graph_*`,
`arena_spliced_container_*`, `generic_class_names_generic_class_*`,
`getter_object_argument_is_borrowed`, `dereferenceable_field_load`, and the
`inlined_raising_constructor_*` pair). There the first solve admits a
`DropObject` field the second refutes, always in that direction: the
eligible set only shrinks, the refuted set only grows. Keeping the first
solve would release a displaced value at a store the second solve leaves
alone, so the corpus releases would change, and the field a copy now names is
the one the destructor frees under. The second solve is the transform-aware
one; the first exists because destructors are built before the transforms.
The way forward is the other order: one solve after the last transform that
reshapes field stores, which needs the enum admission (`EnumFieldOwners`, read
by `TeardownSet`) to stop depending on a plan solved before the destructors
exist. **Superseded by §0.D**, which corrects the last-but-one sentence: the
destructor does not free those fields because of the first solve.

Open doubt, no repro (from step 5's reading): `elem_disqualifier` and
`reclaim_lends` read "lent for the call" with the sync `retains_arg` while an
`async` callee reads until its `await`. An element passed to an `async fn` and
overwritten before the `await` ran correct and balanced; what protects it is
not identified.

### 0.C Steps 8 + 9 as built

| Question | Answer |
|---|---|
| Site key | the allocation node (`HirNodeId`), not the owning `LocalId`: a branch arm has no binding, and the verifier closes against allocation nodes |
| Flag key (`L`) | the owning `LocalId`: the flag is a local `drop_insertion` mints after the declaration, so a verdict stated at the declaration names the binding and `bindings::drop_flags` still files and declares the flag |
| Join key (`T`) | the allocation whose launches the frame awaits (`AllocEscape::EscapesToJoinedTasks`) |
| Where the table lives | `Walker::decisions`, one `DecisionTable` per function walk (`drop_insertion/decision/`); `AXLE_OWNERSHIP_AUDIT` lists its `Unproven` and `Leaked` sites per body. Closed inside the pass (below) |
| Who reads it | `register_owned_object_cleanup` and `branch_owner::arm_storage` ask the decision (`exits_owed_by`), not `HeapAlloc` plus `is_confined` |

Kernel additions the producers needed: `DepartureKind::HandedOn` (an escape proved without
naming the holder: a return, a throw, a place the frame does not reclaim) with
`ReleaseOwner::HandedOn`, `DepartureReach::FromStatement` (the frame owns the value until a
statement of its block) and `LeakReason::EscapeUnproven`. `DecisionTable::iter` serves the
audit.

| Producer | Departures it states |
|---|---|
| escape verdict | `Confined` / `OutlivesItsSlot`: `None`; `EscapesToJoinedTasks`: `Join`; `Escapes`: the way below, or `HandedOn`; `Unproven`: `Leaks { EscapeUnproven }` |
| `bindings/moved_out` (`DepartureKinds`) | `OwnParam` for a call argument, `Launch` for a launched argument and for a `RootTransferred` root, `Field` for a constructor argument, an enum payload and a store through a field or pointer, `Container` for a store into a slot, `Leaks { HandleAbandoned }` for an abandoned handle; a local with two ways states `HandedOn` |
| `bindings/drop_flags` | the same kind with `Conditional { flag: binding }` |
| `bindings/departing` | the same kind with `FromStatement` |
| refcount | `Counted` on a `share new` initialiser |

`Departures::Exclusive` is not stated: the flag planner does not tell the branches of a
conditional move apart, and one flagged departure decides the same `FrameFlagged`. The
cross-check run held the old rule (`owed_for` plus `departing`) equal to the decided exits on
the whole corpus, a flagged binding being the one place the decision defers to the flag
settlement that files the release.

### 0.D Step 11 — one field plan

Status: 11a landed (destructor existence by type), 11b landed (prune and verify), 11c landed (one solve: the early filter, `EnumFieldOwners` and the synth_dtor claim writer are gone); 11d landed (`OwnershipProofs::released_enum_fields`, its door and its fingerprint line are gone). Step 11 is done.

Author: `arch`, 2026-11-18. Supersedes item 8 of 0.B, row 11 of §4 and the
"field claim" row of §3.5: the claim is not kept from `synth_dtor`'s solve, the
solve moves late and the destructor is corrected by it.

#### 0.D.1 Safety verdict: no use-after-free from the early plan

The early solve reaches compiled code through **one door only**: the enum
filter `DtorFacts::owned_fields` applies (`plan.rs:136-138`, `cleanup.is_enum_payload()
|| enum_owners.contains(..)`) and the enum seed of `TeardownSet`
(`teardown_set.rs:78`). Every other field release in a destructor is decided
without the plan.

| Field shape | What decides the destructor's release | Reads the early plan? |
|---|---|---|
| `DropObject` (`HeapOwned<T>`) | the type (`is_owned_heap_field`, `owned_field_cleanup`) | no |
| `FreeArray` | the type + `shared_slots` (its own early solve) | no |
| `FreeString` | `owned_strings` (early) | no |
| `RefcountDec` / `WeakDec` / `NestedValue` | the type | no |
| `EnumPayload` | `EnumFieldOwners` = early `FieldPlan::enum_payload_fields` | **yes** |

The eighteen divergences are `DropObject` fields (`owned_object_field_freed`
`14:0` = `Outer.inner`). Their destructor body is the same under either plan,
so the early plan frees nothing the late plan refutes. The divergence acts
only on overwrite reclaim, and that reader already uses the late plan
(`program_facts.rs:164`, read at `field_store.rs` through `FieldPlan::lookup`).

For the one shape the early plan does decide, the late solve already refuses
the program: `refuse_unproven_enum_releases` (`program_facts.rs:220`) turns a
claimed enum field the late solve refutes into a `SemanticError`. All 2107
corpus programs compile, so **no enum claim diverges in the corpus**. The gate
is the evidence, not a sample reading.

Why the late solve refutes `Outer.inner` is not settled by reading. After
`ctor_inline` the caller holds `o.inner = new Inner(i)` against an
`InlinedAtSite` container, then `escape_promote` moves the container and child
to the stack or arena. The candidates are the holder arity (`StructHolders`)
and a move-in producer `is_safe_move_in` no longer recognises. Either way the
refutation runs the safe direction: freeing a displaced stack or arena child at
an overwrite is exactly what must not happen.

| Claim | Confidence |
|---|---|
| the early plan makes no destructor free a field the late plan refutes | high: the code paths above, and the enum gate held over the corpus |
| no `DropObject` field in those 18 programs has a live alias at teardown | medium: type-owned teardown is the language model and the corpus runs alloc-balanced, but no HIR dump was read |
| the late plan is the right answer for overwrite reclaim | high: it sees the spliced stores and the promoted tiers |

The sentence in item 8, "the field a copy now names is the one the destructor
frees under", is wrong for these fields. It holds only for an enum field, where
the error above already catches it.

#### 0.D.2 Which plan each reader needs

| Reader | Question | Needs | Today |
|---|---|---|---|
| destructor existence (`TeardownSet`, registry, `DtorOrigin`) | could a value of this type own storage at teardown? | type-level, **early**: `ctor_inline`, the arena gate and `escape_promote` read it in pre-check | early plan (enum seed) |
| destructor enum teardown | is this enum field the sole holder of its payload? | store-level, **late**: a transform may add a copy | early plan, checked one way late |
| overwrite reclaim (`field_store`) | is the displaced value named by nothing else? | store-level, **late** | late plan ✓ |
| element reclaim, `is_viewed` | same family | late | late plan ✓ |

The split is "does this class need a destructor", a type fact taken early, and
"which fields does it release by payload", a store fact taken late. Only the
enum release straddles the two, so it is the only thing that moves.

#### 0.D.3 The design

The destructor is built early with **every candidate** enum teardown. The one
late solve then **prunes** the candidates it does not prove. Pruning beats
appending: where a release sits (after the user body, before the base chain
call, outside the fields an explicit body keeps) is decided once, by
`synth_dtor`, which already knows it. The late step only deletes statements it
identifies by a property.

```
 synth_dtor (BEFORE_PRE_CHECK)
   existence: owning-enum field by type ─► TeardownSet, registry, DtorOrigin  (frozen)
   body: every candidate enum teardown   ─► let c = self.f; DropEnumPayload(c)
          │                                  (c has LocalRole::FieldReleaseCopy)
          ▼
 pre-check: ctor_inline ─► escape_analyse ─► escape_promote
 AFTER_PRE_CHECK: … materialize_temps
          │
          ▼
 drop_insertion prologue
   ProgramFacts::of ─► FieldPlan::build          (the one solve)
   enum_teardown::prune(program, &plan)          (deletes unproven candidates)
   TeardownClaims::of(program).verify(plan)      (FieldClaims, both ways)
   walk bodies ─► field_store reads the same plan
```

| Decision | Choice | Why |
|---|---|---|
| existence of an enum-holding class's destructor | `TeardownSet` reason 2 adds "a field whose type `is_owning_enum`", with no proof | type-level, so it can be taken before the transforms that read the registry |
| a class whose only teardown is a candidate | `plan_for_class` keeps the plan when `owned` is empty but a candidate exists | `TeardownSet.all` and the registry must agree, or `DtorThenFree(C)` names a missing destructor |
| candidate identification at prune | a `VariableDecl` whose local has `LocalRole::FieldReleaseCopy` and initialiser `Field { origin, index }`, plus the `DropEnumPayload { local }` naming it | the role is the property; the spelling (`field_release_temp`) proves nothing |
| what pruning leaves | the two statements removed; the `HirLocal` stays (ids are append-only), unread | an unread local is harmless; renumbering locals is not |
| the solve and the candidates | the solve runs with the candidates present; `FieldDisqualifier::is_release_copy` stays | the copy is the release, not a second holder |
| carried bodies (`f.carried_body`) | not pruned, but read by the claims | their releases were proved by their own compilation, and the drop walk already skips them |
| who prunes | `hir_builder::synth_dtor::enum_teardown::prune`, called from `drop_insertion::driver::run` | the module that writes the statement shape is the one that recognises it; one module owns the shape |

**Verification, both ways**, with `FieldClaims<TypeId, u32>`:

| Side | Built from |
|---|---|
| claims (`self`) | `TeardownClaims::of(program)`, a reader in `synth_dtor`: each surviving `DropEnumPayload` over a release copy in a destructor body, plus each enum field an explicit body keeps (`FieldsKeptByBody`, so the user body owns that field's fate) |
| proven | `FieldPlan::enum_payload_fields()` restricted to holders that can be values (not a template, not an abstract instance) |

| Finding | Meaning | Severity |
|---|---|---|
| `claimed_not_sole` | a teardown left in place that the plan refutes: the pruner missed one | internal error, replaces `enum_payload_released_under_a_copy` |
| `sole_not_torn_down` | the plan proves a field no destructor tears down: a final-value leak at teardown, or an existence decision that missed the class | internal error |

Non-enum kinds get direction 2 only, as a trace under `AXLE_OWNERSHIP_AUDIT`
(plan-eligible `DropObject` / `FreeArray` / `FreeString` with no teardown).
Direction 1 is meaningless for them, since their teardown is decided by type,
and direction 2 can fire on the `owned_strings` divergence (0.D.6). Leaks are
memory-safe, so they are audited, not refused.

#### 0.D.4 Fact table

| Fact | Carrier | Single writer | Window | Freeze | Readers |
|---|---|---|---|---|---|
| the class has a destructor | destructor registry (`TypeIndices`) + `ClassFacts::dtor: DtorOrigin` (exist) | `synth_dtor::run` (`TeardownSet::of`, `stamp_dtor_origins`) | `BEFORE_PRE_CHECK` | no later pass adds or removes a destructor; pruning edits a body, never the registry | `ctor_inline::compute_eligible`, escape and arena promotion, `drop_insertion` (`destructors`), codegen |
| candidate enum teardown | statements in the destructor body, local `LocalRole::FieldReleaseCopy` | `synth_dtor` (`field_cleanup::enum_payload_release`, via `plan.rs` and `explicit_tail.rs`) | `BEFORE_PRE_CHECK` | closed to additions after `synth_dtor` | `FieldDisqualifier::is_release_copy`, `enum_teardown::prune` |
| field solely held, with its release | `FieldPlan`, owned by `ProgramFacts` (drop_insertion-local, keyed `(TypeId, u32)`) | `FieldPlan::build`, called **only** from `ProgramFacts::of` | `drop_insertion` prologue, after the last store-reshaping transform (`materialize_temps`) | immutable once built; lent as `&FieldPlan` | `field_store` (overwrite reclaim), `is_viewed`, the element proofs, `prune`, the verify |
| enum payload torn down | the destructor body after pruning | `synth_dtor::enum_teardown::prune` (delete only) | right after `ProgramFacts::of`, before the body walk | no pass after `drop_insertion` touches destructor field releases | codegen, `TeardownClaims::of` |
| claim agreement | `FieldClaimCheck` (`#[must_use]`, consumed in the driver) | `drop_insertion::driver::run` | same | value, not stored | errors / audit |

No row has two writers. `EnumFieldOwners` and `HirProgram::ownership_proofs.released_enum_fields`
disappear: the body is the claim, and a claim stored beside the body is a
second carrier of one fact.

#### 0.D.5 Placement

| Fact | Placement | Why |
|---|---|---|
| existence | on the type (`ClassFacts`) + registry, as today | type-level; `ctor_inline` reads `DtorOrigin` off the node |
| teardown | in the body itself | a statement survives `inline_trivial` and instantiation copies by construction; a side set would not |
| sole-held | a drop_insertion-local value keyed `(TypeId, u32)` | type-keyed, not `HirNodeId`-keyed, so no renumbering reaches it; it lives one pass and is never stamped |

#### 0.D.6 Migration, each step corpus-green alone

| # | Step | Expected corpus effect | Seen red by |
|---|---|---|---|
| 11a | `TeardownSet` reason 2 seeds on `is_owning_enum` by type; `plan_for_class` keeps an otherwise-empty plan for such a class. Early filter still in place. | Classes whose enum field is refuted gain an **empty** destructor. `ctor_inline` may now admit their constructors, and their leaf children leave the arena gate. Releases do not change; measure `UNBALANCED_CEILING` and the arena perf samples. | `teardown_set_tests`: a class whose only owning field is a refuted enum is in `all()` |
| 11b | `synth_dtor::enum_teardown::{prune, TeardownClaims}`; the driver prunes, then verifies with `FieldClaims::verify`; `refuse_unproven_enum_releases` deleted; non-enum direction 2 under the audit. Early filter still in place, so prune removes nothing in the corpus. | none | `program_facts_tests`: a program whose copy appears only after the claim now has its candidate pruned (it errored before); a direct `sole_not_torn_down` fixture |
| 11c | The early filter goes: `DtorFacts::owned_fields` emits every enum candidate; `EnumFieldOwners`, `holds_an_owning_enum` and synth_dtor's `set_released_enum_fields` are deleted. **One solve.** | Release set equal to 11b: late ⊆ early, and the prune applies the late answer | `axle_sema/tests/ownership_agreement.rs::test_corpus_dtor_enum_teardown_equals_final_plan`, with a floor on the number of enum fields inspected |
| 11d | Delete `OwnershipProofs::released_enum_fields`, its fact door, its fingerprint line and `SemanticError::enum_payload_released_under_a_copy` once unread; update `memory/runtime/synthesised-destructors.md` (admission is by type, proof by prune) and `sema/analyses/lowering-stamps.md` if it lists the claim; close the migration entry. | none | compile break on every remaining reader (CONV-003) |

11a carries the corpus risk and lands alone. 11b–11d move no release in the
corpus.

#### 0.D.7 Left open

- `owned_strings` and `shared_slots` are store-level facts the destructor still
  takes early (`synth_dtor/mod.rs:94`, `:106`), while the plan recomputes them
  late. If an early "owned" ever becomes a late "shared", the destructor frees
  elements a copy holds. Same monotonicity as above, not measured. It wants the
  same dump the enum case had before it becomes a step.
- Whether `iter_user_functions` (the solve) includes carried bodies decides
  whether a carried copy counts as a holder. Not read.
- Owning-enum fields were held by two corpus samples. Twenty `owned_enum_field_*` samples
  now run both directions of the check over an object, string and array payload, in a plain
  class, several fields in one class, an explicit `drop()`, reassignment, a payload-free
  round trip, a generic `Box<T>`, a loop holder, a returned holder, an array of holders, a
  holder inside a holder, a straight-line constructor, and an exception after the store.
  Four shapes leak and are ledger entries (`§706`–`§709`): a payload bound through a named
  local, an `own` enum matched in its callee, a constructor that throws after the store, and
  a whole-enum copy out of the field. None crashed or tripped `enum_teardown_not_sole` /
  `enum_teardown_missing`. Still unread: a generic enum (the language has none) and
  carried generic bodies as holders.

### 0.E Step 10 as built

| Question | Answer |
|---|---|
| Carrier | closed inside `drop_insertion`, not carried on `HirProgram`. The verdict has no reader once the walk ends, and a `Verify` row (`&HirProgram`, no rewrite) would need the table copied onto the program to refuse what the pass refuses with the real span. The refusal is `E0001` (`allocation_without_release_verdict`, `allocation_release_refused`), at the allocation |
| The sites | `decision/sites.rs`: `HeapAlloc`, `StackAlloc`, `ArenaAlloc`, `SharedAlloc`, and `NewArray` / `HeapArrayInit` / `ArrayRepeat` tiered by the router's classifier (`array_buffer_strategy`, since the stamp is written after this pass). A headerless `ArrayInit`, a concatenation and the displaced snapshot of a reassignment are not sites |
| New kernel vocabulary | `ReleaseOwner::TierReclaims { tier: ReclaimingTier }` (`FrameSlot`, `ArenaRewind`), fed by `Escape::HeldByTier`. Not `Frame`: `Frame` means a release statement runs at the exit |
| Missing / double / `Unproven` | internal error; `Leaked` accepted and listed by `AXLE_OWNERSHIP_AUDIT` |

| Tier | Owner | Filed by |
|---|---|---|
| heap object a `let` binds | the escape verdict and the departures (0.C) | `file_bound_heap_site`, top of the declaration |
| heap array buffer a `let` binds | `Frame`, or the departure when the body moves the binding out | the same door; a buffer has no escape stamp, so the moved-out set stands in |
| heap object or buffer read in place | as an object: the escape verdict; a buffer: `HandedOn` | `AllocationSite::residual` at the end of the walk |
| stack object with a destructor | `Frame` | `file_frame_site` |
| stack object without one, stack-routed buffer | `TierReclaims { FrameSlot }` | `residual` |
| arena object, arena-routed buffer | `TierReclaims { ArenaRewind }` | `residual` |
| `share new`, shared buffer | `Counted` | `file_counted_site`, else `residual` |

What stays outside: a heap site a `let` binds is the declaration's to file and is reported
when it does not; a heap site read in place carries no departure kind (an argument is not told
from a return), so it reads `HandedOn` rather than `Callee` or `Container`.

### 0.F One answer to "is this storage fresh"

Six readers each answered a slice of the question with their own `match` over
`HirExprKind`. They are not one question: they differ in how far they look through
wrappers, whether they judge an element or a binding, and what they trust (a clean
temporary, an `own` parameter, a callee verdict). What they share is the kind
half, and that is now one exhaustive map.

| Copy | Exact question | Peeling | Level | Counts | Readers |
|---|---|---|---|---|---|
| `HirExpr::allocation_shape` | does the node allocate a header-bearing object, buffer or string here | bare | node | `new T()`, `new T[n]`, array literal, repeat, concat, string concat. Not stack, arena, shared | `reclaim`, `literal_block`, `release_owner_verifier`, the array idioms |
| `is_fresh_owned_alloc[_with]` | is this value storage its taker solely owns, so a binding or store may release it | casts | binding, store | the shapes above, a branch of fresh objects and `null`, a struct literal or enum constructor whose every owning field is fresh, a sole-use temp when the caller knows | the registry, `returns_fresh`, `local_cfg`, `fate`, `acquisition`, object sharing |
| `FreshStorage::of` | what a `let` initialiser delivers: object, heap array, frame-reclaimed array, a handed-over call, or a refusal naming its reason | bare | binding | allocation kinds, call verdicts, refusal reasons | `flag_candidates`, `departing`, `hand_release` |
| `acquires_a_fresh_buffer`, `allocates_fresh_buffer` | did this scope acquire the buffer whose slots it will release | blocks, casts, address | slot buffer | `new T[n]`, a literal whose every element is unique, an awaited join, a block that fills a temp, a call returning a fresh array | the element analysis, owned-array producers |
| `stores_fresh_object_shape`, `stores_fresh_object`, `moves_in_unique_object`, `is_fresh_buffer` | may this slot take the stored value over | blocks, casts, address | slot element | any allocation tier, `null`, a struct literal, a clean temp, an own parameter, a call that hands over; `ArrayRepeat` and `ArrayConcat` refused | the element analysis, the disqualifier, the reclaim proof |
| `is_fresh_array_alloc` | is a `let` initialiser a distinct array buffer for the alias builder | bare | node | `ArrayBuffer` shape only | the array idioms |

Layers, bottom up:

| Layer | Item | Home |
|---|---|---|
| base | `HirExpr::storage_origin() -> StorageOrigin`: one exhaustive match over every `HirExprKind`, no wildcard | `axle_hir` |
| node projection | `allocation_shape`, `is_array_allocation`, `allocates_in_arena` | `axle_hir` |
| slot projection | `HirExpr::slot_fill() -> SlotFill`: the origin read through casts, blocks and address wrappers, as `NewObject`, `Null`, `StructLiteral`, `Call`, `LocalRead`, `ParamRead`, `ZeroedBuffer`, `ArrayLiteral`, `Awaited`, `Other` | `axle_hir` |
| binding judge | `is_fresh_owned_alloc_with`, matching `StorageOrigin` | `axle_hir_facts` |
| classification with reasons | `FreshStorage::of`, mapping `StorageOrigin` and adding the frame's reclaim and the callee verdict | `drop_insertion` |

`FreshStorage` stays in `drop_insertion`: it reads `reclaimed_with_frame` (`alloc_routing`)
and `CalleeReturns`, both sema, so moving it below would invert layering. Its kind
half is the base. `escape` and `drop_insertion` reach the base through `axle_hir`.

Each reader keeps only its oracle (the clean-temp set, the own parameters, the callee
verdict) and matches `SlotFill` or `StorageOrigin`; none re-matches `HirExprKind` for
this question. A new expression kind breaks `storage_origin`; a new origin breaks every
projection and judge that names it.

One difference is kept on purpose: the array idioms read the bare shape, because a
corpus probe found two initialisers where the cast-peeled `is_array_allocation` answers
fresh and the bare read answers unknown.

Guard: `axle_sema/tests/ownership_agreement.rs::test_corpus_storage_projections_agree_with_the_origin`
holds the implications between the projections over every `compile_pass` sample
(a shape is a fresh owner, a fresh owner has storage of its own, a new-object fill is
an allocation) with a floor per kind, and was seen red by refusing `ArrayConcat` in
`is_fresh_owned_alloc_with`.

## 0.A Handoff, 2026-11-17

### 0.1 Branch and commits

Branch `fix/ledger-sweep`, **local only, not pushed** (the user pushes on request).
No `Co-Authored-By` trailer in any commit (user rule). Commit with
`rtk proxy git commit -F <file>`: the `rtk` proxy drops a commit body otherwise.

| Commit | Content |
|---|---|
| `cff27b334` | kernel `ownership::decide` — steps 1 and 6 of §4 |
| `ee0ccd5fd` | flow check: `break` / `continue` / `return` route out of a loop (`Reach`, `LoopJumps`) |
| `07eaae486` | runtime: `alloc_report.rs` split from `alloc_stats.rs` |
| `db4f6a16e` | `tools/hooks/before_done.sh`: every changed run sample held to allocation balance |
| `934a752a2` | memory fixes: parked receiver off stack **and** arena, joined-task release, own-move flags + alias sets, `share new` raise release, raising ctor inline gate, enum-field claim check |
| `b747b0090` | ledger §695 / §696 / §700 + this record |
| `61f71e0f9` | CHANGELOG |
| `301b97eb5` | ledger `§701` = the rest of this migration |

At `61f71e0f9` the whole definition of done was green: fmt, clippy `-D warnings`,
`cargo test --workspace --no-fail-fast` (169 binaries ok), every watchdog +
`test_watchdogs.sh`, integration corpus with `--include-ignored` (1099 passed,
0 failed, `UNBALANCED_CEILING` = 58). Each of the first three commits passes
`cargo check --workspace --all-targets` alone.

Untouched and not ours: `tests/programs/smalt` (submodule, modified) and the
`v0.*-discord.md` files at the root (untracked).

### 0.2 What exists now

Kernel (`crates/2-sema/axle_sema_kernel/src/ownership/decide/`, HIR-free, generic):

| Item | File | Note |
|---|---|---|
| `Retention { Contained, Kept { at: KeptAt }, Unread }`, `worst()` | `retention.rs` | order Contained < Unread < Kept |
| `CaptureWalk<F>` trait, `RetentionTable::solve(functions, &walk) -> Result<_, Unconverged>`, `get`, `iter` | `retention.rs` | greatest fixpoint, round cap `2n+2`; `get` answers `Unread` outside the solve |
| `Escape { Confined, OutlivesItsSlot, Escapes }`, `ConstructorRaising { CannotRaise, MayRaise { receiver } }`, `Departure { kind, reach }`, `DepartureReach { Always, Conditional { flag } }`, `DepartureKind { Launch, OwnParam, Container, Field, Counted, Join { join }, Leaks { reason } }`, `SiteFacts { escape, constructor, departures: Vec<Departure> }` | `facts.rs` | |
| `ReleaseOwner` (11 variants), `LeakReason`, `Refusal { NoRuleClaimed, TwoRulesClaimed }`, `Decision { normal, unwind: Option<_> }` | `release.rs` | |
| `decide(&SiteFacts) -> Decision` | `rules.rs` | pure, `#[must_use]`, no `_` arm |
| `DecisionTable::{new, file -> Filed { Accepted, Held }, get, close -> Closed<S>}` | `table.rs` | `close` reuses the ledger's `Closed` (`Closed::from_parts`, `ownership/close.rs`) |
| `FieldClaims::{claim, holds, verify -> FieldClaimCheck}` | `claims.rs` | both directions |

24 tests in `decide/tests.rs`, including the exhaustive
`test_decide_every_site_facts_combination_yields_one_owner`. **No sema caller yet.**

Other engines that landed in this batch and that the migration must absorb,
not duplicate:

| Engine / fact | Where | Absorbed by step |
|---|---|---|
| `dataflow::pending` (open obligations, `PendingVerdict`) | `axle_sema_kernel/src/dataflow/pending/` | 9 (feeds `DepartureKind::Join`) |
| `AllocEscape::EscapesToJoinedTasks` + `ExitPaths::{EveryExit, NormalExitsOnly}` + `CleanupEntry::ReleaseAfterTasks` | `axle_hir/src/verdict/escape.rs`, `drop_insertion/ledger/` | 8–9 (`ReleaseOwner::FrameAfterJoin`) |
| `SelfContainedConstructors` → `ReceiverFate { Contained, Parked, Unread }` | `axle_hir_facts/src/ownership/param/self_contained.rs` | 3–4 (becomes `Retention`) |
| `OwnershipFacts::allocation_may_park_receiver` read by the stack collector **and** the arena walker (`escape/arena/frame_escape/visit.rs`) | `axle_hir_facts/src/ownership/retention.rs` | 4 |
| `OwnerSet { owner, aliases }`, `Departures { all, rebindable }` | `drop_insertion/bindings/flag_candidates.rs`, `drop_flags.rs` | 9 |
| `CtorThrows { Declared, Never }` + `escaping_allocations()` | `ctor_inline/mod.rs`, `escape/escaping_allocations.rs` | 7 |
| `ArgHandover::RootTransferred { root, release }` | `axle_hir/src/expr/payloads/handover.rs` | 9 |

### 0.3 The next step: 1b, before anything else

`decide` treats any two departures as `Refusal::TwoRulesClaimed`. Two
departures on **mutually exclusive branches** (moved to an `own` parameter in the
`if`, stored in a field in the `else`) are one rule per path, not two. Today that
is harmless (no caller); once step 10's verifier is a `Verify` row it would
refuse a valid program.

Fix: give `SiteFacts` per-path structure — e.g. `departures: Vec<PathDepartures>`
where each path carries at most one departure, or a `DepartureReach::Exclusive
{ group }` — and make the exhaustive test cover "two exclusive departures → one
owner (`FrameFlagged`)" and "two departures on one path → `Unproven`". Kernel
only; no sema change.

Then step 2 (§4): `object_sharing/source.rs:~74` reads
`CalleeReturns::hands_over` (`drop_insertion/program/callee_returns.rs:~102`)
with the trait dispatch passed in. Write first a repro where the two disagree
(a trait call whose implementer hands over its result) and see it red.

### 0.4 How to run the work (lessons paid for in this session)

- **Agent type.** `memory`, `sema`, `codegen`, `dev` agents have **no Bash**:
  they cannot compile and stopped without writing code. A writer that must
  see a test red uses `debugger` (has Bash), told not to touch git.
- **Narrow lots, disjoint files**; agents running in parallel rebuild the same
  `target/debug/axle` — the hook and manual runs report spurious "does not
  compile" (`Text file busy`) while another build links.
- **Every `cargo test` / `cargo build` through `guard`**; the verdict is the
  whole definition of done with `--no-fail-fast` and `--include-ignored`.
- **The corpus at HEAD was red before this batch** and nobody saw it. Start a
  session by one guard run of `-- --ignored alloc_balanced` before trusting the
  tree.
- **An agent's claim is not a proof.** Three of this batch's designs were wrong
  on first reading (children-first splice: premise false, memset is kept for a
  raising ctor; E0505: half true positive; arena: unsound, found only by the
  red test). Each fix was kept only after a test was seen red.
- Hook: `bash tools/hooks/before_done.sh` builds each changed `compile_pass`
  sample under `target/hook-samples/` (the sandbox refuses `/tmp`).

### 0.5 Open ledger entries tied to this record

| Entry | File | Closed by |
|---|---|---|
| `§696` own-move forms still withheld: `b = a`, store into an alias-set member, `drop`, `for` header, `async fn`, move inside a condition / `&&` / ternary, call result that may alias, `httpline.axle` ~92 | `bugs.md` | 9 |
| `§700` a local moved later in its body is not released on an earlier raising call's unwind edge | `bugs.md` | 8–9 (owner up to the departure point, not for the whole body) |

---

## 1. The three failure patterns, as design constraints

| Pattern | Constraint it imposes |
|---|---|
| Fact derived from the spelling (`let x = new T`, bare spawn arg, `HeapAlloc` only) | The engine's input is a **property** (fresh storage, sole owner, retains), never a node kind |
| One question, several answerers | One writer per fact; a second computation is a compile-time impossibility, not a review item |
| Silent default ("nobody releases") | The verdict enum has **no default variant that means an answer**; `Unproven` is a refusal and the verifier rejects it |

---

## 2. Inventory

Five questions. `D` = decides, `R` = reads, `R!` = reads and re-derives
(a hidden second decider).

### q1 — does a callee / constructor keep `self` or an argument?

| Site | Role | Note |
|---|---|---|
| `axle_hir_facts/src/ownership/param/self_contained.rs:66` `SelfContainedConstructors::of` | **D** (receiver) | greatest fixpoint over the base chain |
| `axle_hir_facts/src/ownership/param/capture/mod.rs:241` `captured_params_policy` | **D** (engine under both q1 halves) | the one capture walk |
| `axle_hir_facts/src/ownership/retention.rs:170` `OwnershipFacts::build` | **D** (recomputes `SelfContainedConstructors` per build) | built at `escape/mod.rs:147`, `:167`, and per drop_insertion run |
| `axle_hir_facts/src/ownership/retention.rs:185` `allocation_may_park_receiver` | R | escape reads q1 here |
| `axle_sema/src/hir_analyses/memory/ctor_self_containment.rs:18` | **D (again)** | recomputes after the transforms; publishes `HirProgram::self_contained_ctors` |
| `axle_codegen/src/hir_codegen/read/function.rs:275` `keeps_no_receiver` | R | codegen reads the published set |
| `axle_codegen/src/hir_codegen/alloc/heap.rs:319` | R | gates the abandoned-block free |
| `axle_hir_facts/src/ownership/retention/kept.rs:166` `retains_arg` | **D** (argument) | `own` param or body parks it |
| `axle_hir_facts/src/ownership/retention/kept.rs:173` `retains_arg_async` | **D (variant)** | widens with the coroutine frame |
| `axle_hir_facts/src/ownership/retention/kept.rs:183,198` `moves_into_container`, `lends_arg` | D (projections of `holders_of`) | sound: one table |
| `drop_insertion/program/callee_returns.rs:108` `CalleeReturns::retains_arg` | R (forwarder) | a door that refuses nothing |
| `drop_insertion/bindings/call_moves.rs:113-116` | R, picks **both** variants | the async/sync choice is made at the reader |
| `escape/handover/fate.rs:136` | R `retains_arg` (sync) | |
| `escape/handover/last_use.rs:496` | R `retains_arg_async` | |
| `hir_checks/concurrency/async_check/lent_launch.rs:94-95,251` | R, **both** variants | |
| `drop_insertion/elements/element_reclaim.rs:152,235` | R async | |
| `drop_insertion/fields/disqualifier.rs:224`, `whole_values.rs:124`, `elem_disqualifier.rs:202,358,362`, `reclaim_lends.rs:47`, `returns_fresh.rs:241`, `exit_retention.rs:129`, `own_params.rs:141` | R sync | |
| `hir_builder/synth_dtor/explicit_tail.rs:217`, `string_acquire/container.rs:31`, `string_accumulator.rs:59,64`, `ffi_string_ownership/facts.rs:187,282`, `axle_hir_facts/src/ownership/reclaim.rs:308` | R mixed | |

**Duplicates.** (a) The receiver verdict is computed at least four times per
compile, at two points of the pipeline: before `ctor_inline` / `escape_*` and
after the transforms. `inline_trivial` and `ctor_inline` rewrite constructor
bodies between the two, so escape and the abandoned-block free can read two
different answers — the `Pinned` class of bug, closed today by reading the same
engine, but not by reading the same *result*. (b) The sync/async choice is
made by each of ~20 readers; `async-arg-move-drop-divergence` was one reader
choosing wrong.

### q2 — does the allocation escape, which tier?

| Site | Role | Note |
|---|---|---|
| `escape/mod.rs:146` `stamp_escapes` → `escape/stamp.rs` | **D** `AllocEscape` on the node | `verdict/escape.rs:33`, default `Unproven` |
| `escape/frame_confinement.rs` | **D** `FrameConfinement` on `new T[k]` | |
| `escape/promoter.rs:69,121` | R `is_stack_promotable` | rewrites tier |
| `escape/owned_stack.rs:44` | **D (tier)** for owned children | second tier decider, keyed on container shape |
| `escape/arena/mod.rs:63` | **D (tier)** arena | reads `HeapAlloc` survivors — the tier is decided by "what the previous pass left" |
| `hir_analyses/memory/alloc_routing/strategy.rs` | **D (tier)** for buffers | reads `FrameConfinement` |
| `drop_insertion/walk/decl.rs:337`, `walk/branch_owner.rs:102` | R `is_confined` **only on `HeapAlloc`** | spelling: tier read as the release question |

**Duplicates.** Tier is decided by three passes in sequence, each reading the
node kind the previous one left. Not a divergence today, but every reader of
"who releases" has to know all three rewrites.

### q3 — who releases this allocation, where, on which paths?

| Site | Role | Note |
|---|---|---|
| `drop_insertion` walk + kernel `ReleaseLedger` (`axle_sema_kernel/src/ownership/ledger/mod.rs:80`) | **D** normal + raise paths | at-most-once by construction |
| `drop_insertion/ledger/release_audit.rs` + kernel `Closed` | verifier, floor | refuses *acquired and undecided* only inside one body walk |
| `escape/handover/*` → `ArgHandover` (`axle_hir/src/expr/payloads/concurrency.rs:85`) | **D** task-side release | decided outside the ledger; ledger sees a `withhold` |
| `drop_insertion/bindings/flag_candidates.rs` | **D** drop flags | `let`-only (spelling, header :10) |
| `drop_insertion/bindings/hand_release` | **D** unconditional moves | |
| `hir_analyses/memory/join_release.rs`, `thread_result_release.rs`, `launch_result/*` | **D** join / thread-result release | |
| `axle_codegen/src/hir_codegen/alloc/heap.rs:309-326` + `alloc/abandoned.rs:28` `BlockOwner` | **D in codegen** | the raising-constructor release: tier + `keeps_no_receiver` + `callee_may_throw` combined at emit time |
| `refcount_balance`, `object_sharing` | **D** counted release | separate `SharingLedger` |
| `field_reclaim`, `local_reclaim` | **D** overwrite release | |

**Duplicates.** The unwind release of a raising constructor's block is
*assembled in codegen* from three stamps (CONV-001 violation in spirit: the
verdict "release on unwind with primitive P" exists nowhere in the HIR). The
handover, join, thread-result and drop-flag deciders each file outside the
one-body ledger, so the floor check sees their result only as a `withhold`.

### q4 — does this binding own its value / is it moved?

| Site | Role | Note |
|---|---|---|
| `drop_insertion/program/callee_returns.rs:102` `hands_over` | **D** (call result fresh) | resolves through trait dispatch |
| `object_sharing/source.rs:74` `hands_over` | **D (second)** | `resolve` only, **no trait dispatch** → answers `false` where the first answers `true` on a trait call |
| `launch_result/awaited.rs:103` `hands_over` | D (future) | distinct question, same name |
| `drop_insertion/bindings/call_moves.rs`, `MovedLocals` | **D** moves | |
| `hir_checks/ownership/receiver_move.rs`, `closeable_check.rs`, `borrow_escape.rs` | **D (checks)** | user-facing use-after-move, independent walks |
| `payload_binder_move.rs`, `own_arg_temps.rs`, `arg_owner.rs` | D (rewrites) | |
| `flag_candidates.rs:214`, `walker_ops.rs:348`, `acquisition.rs:82`, `reclaim_proof.rs:201`, `whole_values.rs:194`, `disqualifier.rs:84`, `elem_ownership.rs:291`, `returns_fresh.rs:307` | R `hands_over` | |

**Duplicates.** `object_sharing/source.rs:74` is a confirmed second decider of
"the caller solely owns this call's result", narrower than the first.

### q5 — does this class own this field's payload?

| Site | Role | Note |
|---|---|---|
| `drop_insertion/fields/field_plan.rs:503` `FieldPlan::build` | **D** engine | |
| `drop_insertion/fields/enum_field_owners.rs:63` | **D #1** (before transforms, from synth_dtor) | publishes `released_enum_fields` |
| `drop_insertion/program/program_facts.rs:164` | **D #2** (inside drop_insertion) | cross-checked against the claim; refuses on a second holder |
| `hir_builder/synth_dtor/mod.rs:93-125` | R #1, writes `released_enum_fields` | also `owned_string_fields`, `CleanMoveIns`, `shared_slots` |
| `drop_insertion/elements/element_reclaim.rs:192` `owns_field` | R | |
| `FieldElementOwners::of` (`program_facts.rs:172`) | D (elements) | parallel plan for element slots |

**Duplicates.** Two solves of one plan at two pipeline points, guarded by a
one-directional check (claim ⊆ second solve's sole holders). The reverse
direction (second solve releases what no destructor tears down) is unchecked.

### Count

| Question | Deciders that should be one | Confirmed duplicate pairs |
|---|---|---|
| q1 receiver | 4 computations, 2 pipeline points | 1 (pre- vs post-transform) |
| q1 argument | 2 variants chosen by ~20 readers | 1 (sync/async choice at the reader) |
| q2 tier | 3 sequential tier deciders | 0 divergent, 1 spelling reader |
| q3 release | 7 independent deciders, 1 in codegen | 1 (codegen-assembled unwind release) |
| q4 sole owner | 2 `hands_over` | 1 (`object_sharing` narrower) |
| q5 field | 2 `FieldPlan::build` | 1 (one-way cross-check) |

Six duplicate pairs; the three that matter first are the q1 receiver, the q4
`hands_over`, and the codegen-assembled unwind release.

---

## 3. Design

### 3.1 Shape

```
            HIR (sema)                         kernel (HIR-free)
 ┌────────────────────────────┐        ┌──────────────────────────────┐
 │ adapters: read HIR, emit   │ facts  │ ownership::decide            │
 │ property facts per site    ├───────►│  RetentionTable  (q1)        │
 │ (fresh? retains? confined?)│        │  ReleaseOwner    (q3, total) │
 └────────────┬───────────────┘        │  FieldClaims     (q5)        │
              │                        │  ledger / backing (exists)   │
              │◄───────────────────────┤  verdicts #[must_use]        │
              ▼        verdicts        └──────────────────────────────┘
 ┌────────────────────────────┐
 │ stamps on HIR nodes        │──► codegen read/ (transcribes)
 │ + verifier (exactly one)   │
 └────────────────────────────┘
```

The kernel builds on what exists: `ownership::ledger` (arity), `backing`
(identity), `exits` (where), `sharing` (multiplicity), `close::Closed` (the
floor). The new module is the **decision layer above them**: it turns property
facts into one verdict per site and refuses when no rule claims the site.

### 3.2 Kernel module `axle_sema_kernel::ownership::decide`

Language-agnostic (R-09): callers supply `S` (site key), `F` (function key),
`P` (release plan). No Axle type.

```rust
/// What a function does with one of its inputs (receiver or argument).
#[must_use]
pub enum Retention { Contained, Kept(KeptAt), Unread }

pub enum KeptAt { Field, Element, Global, Closure, Launch, Returned, Thrown,
                  Callee, CoroutineFrame, Container }

/// Who owes the release of one allocation. No variant means "nobody".
#[must_use]
pub enum ReleaseOwner<L, T> {
    Frame,                       // scope exit of the allocating frame
    FrameFlagged { flag: L },    // scope exit guarded by a runtime drop flag
    FrameAfterJoin { join: T },  // released when a join returns it
    Task,                        // the launched task releases it
    Callee,                      // an `own` parameter took it
    Container,                   // moved into a container slot
    Field,                       // stored into an owned field: the dtor releases
    Counted,                     // refcounted: last drop releases
    Unwind,                      // only on the raising path (abandoned block)
    Leaked { reason: LeakReason }, // declared, never silent
    Unproven { reason: Refusal },  // no rule claimed it — a refusal
}

pub enum LeakReason { ReceiverParked, OpenTraitSlot, NativeOwned, HandleAbandoned }
pub enum Refusal   { NoRuleClaimed, TwoRulesClaimed, UnreadCallee }

/// The property facts an adapter states about one allocation site.
pub struct SiteFacts<L, T> {
    pub escape: Escape,                 // Confined | OutlivesItsSlot | Escapes
    pub raising_ctor: Option<Retention>,// receiver fate if the ctor may throw
    pub departures: Departures<L, T>,   // each way the value leaves the frame
}

/// Total: every SiteFacts gets exactly one normal-path owner and, when the
/// constructor may raise, exactly one unwind owner.
pub struct Decision<L, T> { pub normal: ReleaseOwner<L, T>,
                            pub unwind: Option<ReleaseOwner<L, T>> }

pub fn decide<L, T>(facts: &SiteFacts<L, T>) -> Decision<L, T>;

/// One verdict per site, a second one refused.
pub struct DecisionTable<S, L, T> { /* BTreeMap<S, Decision> */ }
impl DecisionTable { pub fn file(&mut self, s: S, d: Decision) -> Filed; // Filed::Held on 2nd
                     pub fn close(self) -> Closed<S>; }                 // unproven + missing
```

`decide` is a pure function: the rule table lives here once. The
`RetentionTable<F>` is the fixpoint `SelfContainedConstructors` runs today
(greatest fixpoint over a base chain), lifted generic over `F` with the walk
injected as a closure — the kernel owns the fixpoint, sema owns the walk.

`FieldClaims<C>` holds `(class, field)` claims and answers
`verify(final: &FieldClaims) -> FieldClaimCheck` with both directions:
`ClaimedNotSole` and `SoleNotTornDown`.

### 3.3 What stays in sema

| Adapter | Feeds | Replaces |
|---|---|---|
| `axle_hir_facts::ownership::param::self_contained` (walk only) | `RetentionTable` | the fixpoint loop |
| `axle_hir_facts::ownership::retention::OwnershipFacts` | argument `Retention` per `(fn, param)` | `retains_arg` / `retains_arg_async` pair |
| `escape/stamp.rs` | `SiteFacts.escape` | unchanged writer of `AllocEscape` |
| new `hir_analyses/memory/release_owner.rs` | `SiteFacts` → `decide` → stamp | the codegen assembly in `heap.rs:319` |
| `drop_insertion` | files against `DecisionTable` and the ledger | its private flag / handover choices become departures |
| `FieldPlan::build` | `FieldClaims` | one solve, then verify |

### 3.4 Placement decision

| Fact | On node or side table | Why |
|---|---|---|
| `ReceiverRetention` | field on `HirFunction` | keyed by `FunctionId`, which is append-only and never renumbered; per-function, survives inlining of call sites |
| `ArgRetention` | `Vec<Retention>` field on `HirFunction` (one per param) | same |
| `ReleaseOwner` | `axle_hir::verdict::release` total enum on `HeapAlloc` / `StackAlloc` / `ArenaAlloc` / `NewArray` payloads | a `HirNodeId` key dies at `inline_trivial` and generic instantiation; `AllocEscape` already rides the node for that reason |
| `FieldClaim` | `HirProgram::released_fields` keyed `(TypeId, field index)` | type-level, ids stable; widens today's `released_enum_fields` (one carrier, not a second) |

`HirProgram::self_contained_ctors` is **deleted**; codegen reads
`HirFunction::receiver_retention` through `read::function`.

### 3.5 Fact table

| Fact | Carrier | Single writer | Window | Freeze | Readers |
|---|---|---|---|---|---|
| receiver retention | `HirFunction::receiver_retention: Retention` (new `verdict/retention.rs`) | `hir_analyses::memory::retention` via `set_receiver_retention` | after build + `synth_dtor`, **before** `ctor_inline` | no transform may rewrite a constructor body after it, or the transform re-runs the writer (see 3.6) | escape (`allocation_may_park_receiver`), `release_owner`, codegen `read::function` |
| argument retention | `HirFunction::param_retention: Vec<Retention>` | same pass, `set_param_retention` | same | same | every `retains_arg*` caller; `KeptAt::CoroutineFrame` replaces the async variant |
| escape | `AllocEscape` on the alloc node (exists) | `escape::stamp` (exists) | `escape_analyse` | before `escape_promote` | promoter, `release_owner`, drop_insertion |
| release owner | `ReleaseOwner` on the alloc node | `hir_analyses::memory::release_owner` via `set_release_owner` | after `escape_analyse` + handover, before `drop_insertion` | `drop_insertion` reads, never writes | drop_insertion (files the owner), codegen (unwind arm), verifier |
| caller-solely-owns result | `ReturnedStorage` table (exists in `CalleeReturns`) | `returns_fresh::compute` | drop_insertion prologue | per run | all `hands_over` readers incl. `object_sharing` |
| field claim | `HirProgram::released_fields` | `synth_dtor` (the only solve) via `set_released_fields` | build | before transforms | drop_insertion field reclaim, verifier |

No row has two writers. `ctor_self_containment` loses its writer role.

### 3.6 Mutation map

```
 build ─► synth_dtor ─► retention ─► ctor_inline ─► escape_analyse ─► handover
  (FieldClaims W, frozen)  (W)          (R)            (W AllocEscape)   (W ArgHandover)
                                                                │
   escape_promote ◄──── release_owner (W ReleaseOwner) ◄────────┘
        │
        ▼
   drop_insertion (R all, files ledger + DecisionTable, verifier) ─► inline_trivial ─► codegen (R)
```

`retention` must run before `ctor_inline`. `ctor_inline` splices a constructor
body into a *call site*; it does not rewrite the callee, so the per-function
verdict stays true. `inline_trivial` likewise rewrites callers. Any transform
that rewrites a constructor's own body must declare `requires`-after and
re-run `retention` — the schedule's `check_order` holds that.

Writers own `&mut HirProgram` for their window; readers borrow. The setters
are the only write (CONV-040); `axle_internal_lint`'s
`fact-write-outside-setter` picks them up from their names.

### 3.7 Verifier

`hir_checks::release_owner_total` (a `Verify` row after `drop_insertion`):

| Finding | Severity |
|---|---|
| an alloc node with `ReleaseOwner::Unproven` | internal error `SemanticError::release_owner_unproven` with the node's span |
| `DecisionTable::file` returned `Held` (two rules) | internal error at filing time, inside drop_insertion |
| `FieldClaimCheck::ClaimedNotSole` / `SoleNotTornDown` | internal error |
| `Leaked { reason }` | allowed; listed under `AXLE_OWNERSHIP_AUDIT` |

`AXLE_OWNERSHIP_AUDIT` keeps its meaning — a trace of what nobody vouched for —
and gains one line per `Leaked` verdict. The refusal half no longer needs the
env var: `Unproven` is always an error, as the "acquired and undecided" half
of `release_audit.rs` already is.

---

## 4. Migration

Each step lands alone with the corpus green and names the duplicate it removes.

| # | Step | Removes |
|---|---|---|
| 1 ✅ | Kernel: `ownership::decide` with `Retention`, `KeptAt`, `RetentionTable` (fixpoint generic over `F`), unit tests. No caller. | — |
| 2 | `object_sharing/source.rs:74` reads `CalleeReturns::hands_over` (needs `TraitDispatch` passed in). | q4 second `hands_over` |
| 3 | `verdict/retention.rs` + `HirFunction::{receiver_retention, param_retention}` + setters; pass `hir_analyses::memory::retention` before `ctor_inline`; `CURRENT_SCHEMA_VERSION` bump. Dual-run: assert the new field equals `SelfContainedConstructors::of` in debug. | — |
| 4 | `OwnershipFacts::allocation_may_park_receiver` and codegen `keeps_no_receiver` read the field; delete `ctor_self_containment` and `HirProgram::self_contained_ctors` (+ fingerprint, fact_doors). | q1 receiver: 4 computations → 1 |
| 5 ✗ | Dropped. The 37 readers ask two different questions, not one question in two variants: *does the callee take over the release* (`retains_arg`: an `own` parameter or a parking body) and *does the storage outlive the call expression* (`retains_arg_async`: a coroutine frame captures it). Each reader asks the one it needs; two combine both on purpose (`call_moves`, `lent_launch::async_frame_borrows`). Open doubt, no repro: `elem_disqualifier` and `reclaim_lends` read "lent for the call" with the sync answer although an async callee reads until the `await`; an element passed to an `async fn` and overwritten before the `await` ran correct and balanced. | — |
| 6 ✅ | Kernel `ReleaseOwner`, `SiteFacts`, `decide`, `DecisionTable`. Unit tests only. | — |
| 7 | `verdict/release.rs` on alloc payloads; `release_owner` pass stamps only the **unwind** owner; codegen `heap.rs:319` reads it; `BlockOwner` derives from it. | q3 codegen-assembled unwind release |
| 8 | `release_owner` stamps the **normal** owner; `drop_insertion/walk/decl.rs:337` and `branch_owner.rs:102` read `ReleaseOwner` instead of `HeapAlloc + is_confined`. | q2/q3 spelling reader (Heap-tier only) |
| 9 | Drop flags and handover become `Departures` fed to `decide`; `flag_candidates` keeps the *proof*, not the decision. | q3 flag decider keyed on `let` |
| 10 | Verifier `release_owner_total` as a `Verify` row. | q3 silent default |
| 11 | `FieldClaims`: synth_dtor's solve is the only one; drop_insertion verifies both directions instead of re-solving; `released_enum_fields` → `released_fields`. **Replaced by §0.D (11a–11d): the late solve is the only one.** | q5 second `FieldPlan::build` |

Steps 2, 4, 7, 11 each remove a confirmed divergent pair and can be ordered by
risk. Step 11 is last because the second solve also feeds overwrite reclaim
for non-enum fields; it needs the claim widened first.

---

## 5. Test plan

### 5.1 Kernel engines (`axle_sema_kernel/src/ownership/decide/tests.rs`)

| Test | Locks |
|---|---|
| `test_retention_table_no_base_chain_contained_stays_contained` | fixpoint base case |
| `test_retention_table_base_parks_derived_parked` | the chain propagates |
| `test_retention_table_cycle_in_chain_terminates_contained` | greatest fixpoint |
| `test_retention_table_unread_function_answers_unread` | refusal is a value |
| `test_decide_confined_no_departure_frame` | |
| `test_decide_conditional_departure_frame_flagged` | flag on a property, not on `let` |
| `test_decide_launch_departure_task` | |
| `test_decide_own_param_departure_callee` | |
| `test_decide_escapes_with_no_departure_unproven` | silent default refused |
| `test_decide_two_departures_on_one_path_unproven_two_rules` | |
| `test_decide_raising_ctor_contained_unwind_owner_set` | |
| `test_decide_raising_ctor_parked_unwind_leaked_receiver_parked` | the `Pinned` case |
| `test_decide_raising_ctor_unread_unwind_leaked` | |
| `test_decide_outlives_its_slot_frame_not_stack` | |
| `test_decision_table_second_filing_held` | exactly once |
| `test_decision_table_close_lists_unproven_and_missing` | floor |
| `test_field_claims_claimed_not_sole_refused` | q5, direction 1 |
| `test_field_claims_sole_not_torn_down_refused` | q5, direction 2 |
| `test_decide_every_site_facts_combination_yields_one_owner` | exhaustive product over `Escape × Option<Retention> × Departures` shapes |

### 5.2 Sema adapters

| Test | Where |
|---|---|
| `test_retention_ctor_stores_self_in_arg_field_parked` | `hir_analyses/memory/retention.rs` (source: `reg.last = self`) |
| `test_retention_ctor_super_into_contained_base_contained` | same |
| `test_retention_async_ctor_unread` | same |
| `test_retention_survives_ctor_inline_same_verdict` | same; runs with and without `ctor_inline` |
| `test_param_retention_async_callee_kept_at_coroutine_frame` | same |
| `test_hands_over_trait_call_object_sharing_agrees_with_callee_returns` | `object_sharing` |
| `test_release_owner_raising_ctor_parked_no_unwind_free` | `release_owner.rs` |
| `test_release_owner_stack_tier_conditional_move_frame_flagged` | spelling pattern 1, non-`let` binding |
| `test_release_owner_spawn_field_chain_arg_task` | spelling pattern 1, non-bare spawn arg |
| `test_release_owner_arena_tier_raising_ctor_unwind_decided` | spelling pattern 1, non-Heap tier |
| `test_release_owner_verifier_unproven_site_internal_error` | `hir_checks` |
| `test_field_claims_enum_field_second_holder_refused` | drop_insertion |

### 5.3 Cross-checks over the corpus (`axle_sema/tests/ownership_agreement.rs`)

| Test | Property |
|---|---|
| `test_corpus_escape_confined_implies_receiver_not_parked` | every `Confined` `new C(..)` has a ctor whose `receiver_retention != Kept` |
| `test_corpus_every_allocation_has_one_release_owner` | no `Unproven`; one filing per site |
| `test_corpus_dtor_released_fields_subset_of_final_plan` | q5 both ways |
| `test_corpus_codegen_unwind_free_matches_release_owner` | codegen IR: an abandoned-block free exists iff the stamp says `Unwind` (IR lock, `emit_ir_raw`) |
| `test_corpus_release_owner_same_at_o0_and_o3` | stamps independent of `Optimise` transforms |

Each corpus test carries a non-vacuity floor (at least N sites inspected).

### 5.4 Samples (`tests/samples/compile_pass/memory/`)

| Sample | `EXPECTED_EXIT` and alloc balance |
|---|---|
| `ctor_parks_self_raises.axle` | no free of a stack pointer; leak declared |
| `conditional_move_non_let_binding.axle` | balanced |
| `spawn_field_chain_argument.axle` | balanced |
| `arena_ctor_raises.axle` | balanced |
| `trait_call_result_shared.axle` | balanced, the `object_sharing` divergence |

Every test must be seen red with its step reverted (CLAUDE.md rule 10).
