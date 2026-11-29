# Refinement contracts — flow-sensitive proof-driven typing for Axle

> Last review: 2026-11-29

> **VIABLE — unexecuted.** No declarative contract surface exists in the tree:
> `@requires` / `@ensures` / `@effect` / `@non_null_when` are absent from
> lexer, parser, AST and HIR, and there is no `ContractSet` or
> `RefinementEnv` type.
>
> What exists is the **inference** half of the same machinery, derived from
> bodies instead of declared: the difference-bound domain
> (`crates/2-sema/axle_sema_kernel/src/relational/`), the interval domain
> (`crates/2-sema/axle_sema_kernel/src/interval/`), the obligation store
> (`crates/2-sema/axle_sema_kernel/src/bounds/`), and the flow-sensitive
> consumer over them (`crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/`).
> That consumer already carries a symbolic container size
> (`bounds/relational/interproc/size_effect/mod.rs`: `SizeEffect::AtLeast(k)` / `Unknown`,
> composed through calls and meet-ed across branches), verified class
> invariants published on `HirProgram::class_invariants`
> (`bounds/relational/invariant/class_invariant.rs`), and interprocedural summaries
> (`bounds/relational/interproc/whole_program.rs`, kernel `relational/summary.rs`).
>
> The distinctive content that remains is therefore the **declarative**
> layer — a contract the compiler *checks* instead of a fact it must
> rediscover, which is the only way to reach a body it cannot see (a native
> shim, a body behind a call cycle the inference gives up on) — plus the
> typestate and framing channels (§2.2, §2.4), which have no counterpart in
> the tree.
>
> Prerequisite shipped: sound `T | null` (tagged representation, direct
> comparison, `??`) and `?.` safe navigation
> (`hir_builder/expr/dispatch/calls/method/safe_method.rs`).

---

## 0. The one-sentence idea

A function declares, in its signature, *under which proven precondition*
its result is sharper than its worst-case type and *what effect* it has
on the abstract state of its arguments. A flow-sensitive sema pass
accumulates **facts** (from guards, asserts, prior `@ensures`), and at
each call site discharges the contract's precondition against those
facts. When the proof holds **and** nothing has invalidated it since, the
call is **refined** — its result type narrows and its runtime guards are
elided. When in any doubt, the declared (worst-case) type stands.

This is **refinement typing + a typestate/effect layer**, kept decidable
and conservative, expressed entirely as data the existing
"**sema decides, codegen reads**" pipeline (CONV-001) already knows how to
carry.

```axle
@non_null_when(index >= 0 && index < self.size())
fn get(index : i32) : T | null { ... }

let n : i32 = l.size();
if (i >= 0 && i < n) {
    let v : T = l.get(i);   // refined: proven in-bounds → non-null → no { i1, T }, no ??
}
```

---

## 1. Why Axle is the right host for this

The whole compiler is built on *facts stamped by sema, read by codegen*
(CONV-001…004). Refinement is "just" one more analysis that stamps facts:

- Existing precedent: bounds-check elision ("when sema proves the index in
  range, the guard is elided"), `idx_signedness`, `HirFunction::nonneg_locals`
  (`crates/0-base/axle_hir/src/program/model/function.rs`), `NullScope` narrowing
  (`crates/2-sema/axle_sema/src/hir_builder/narrowing/null_scope.rs`). These are already
  small refinement domains, each stamped by a pass and read as a field.
- The payoff is **dual**: developer experience (no `??`, no narrowing
  boilerplate) **and** performance (codegen drops the present-flag struct,
  the bounds compare, the null branch — refinement *removes* cost rather
  than paying it).
- It composes with the stdlib being written in Axle: the same contracts
  annotate `ArrayList`, `HashMap`, IO resources, locks, arenas — one
  mechanism, applied everywhere.

Soundness rule that governs everything below: **refinement only ever
narrows, and is conservative**. A missing fact → keep the worst-case
type. A wrong refinement is a miscompile, so the engine must be monotone
and effect-complete (see §7).

---

## 2. The contract vocabulary (the "mega" surface)

Contracts are annotations on a function (`.axle` stdlib and user code).
Four orthogonal channels — keep them distinct:

### 2.1 Return refinement
- `@non_null_when(pred)` — sugar for the common case.
- `@refine(result : R when pred)` — general: the result has type `R`
  (a subtype/narrowing of the declared type) whenever `pred` holds at the
  call site. Multiple clauses allowed (first proven wins).
- `@ensures(pred_on_result)` — postcondition facts the call *establishes*
  for the caller (`result >= 0`, `result < self.size()`, `result != null`).

### 2.2 Preconditions / typestate requirements
- `@requires(pred)` — must be proven at the call site, else a diagnostic
  (E0xxx). Enables eliding the function's own internal check (e.g. a
  divisor-non-zero guard, an "is open" check).
- `@requires_state(S)` / `@ensures_state(S)` / `@transitions(A -> B)` —
  typestate on the receiver (open/closed, locked/unlocked, connected/…).

### 2.3 Effects on abstract state (the heart of "counting")
Every function that mutates a tracked value declares how it transforms
that value's **abstract state**. The state model for a collection tracks a
symbolic `size` term (and optionally a key-set, an element-range, an
emptiness flag). Examples:
- `@effect(self.size' == self.size + 1)` — `add` / `put` of a new key
  (monotone growth).
- `@effect(self.size' <= self.size)` — `remove(k)` / `removeAt(i)`
  (conservative shrink; a sharper `self.size' == self.size - (contains(k) ? 1 : 0)`
  is allowed when the engine can carry the conditional).
- `@effect(self.size' == 0)` — `clear`.
- `@effect(self.keys' superset self.keys)` — `put` adds a key.
- `@pure` — no effect; results are referentially transparent and may seed
  facts (`self.size()` as an uninterpreted-but-stable term).

The effect is what makes counting survive mutation: a proof `i < l.size()`
**survives** an `add` (size only grew) but is **invalidated** by
`remove`/`removeAt`/`clear` (size may have shrunk) — unless the engine can
recompute the new relation from the effect. `relational::size_effect`
derives the same three verdicts from bodies (`AtLeast(1)` for `add`,
`AtLeast(0)` for a read or an in-place write, `Unknown` for `clear` /
`pop`); the declaration states them where a body is unavailable.

### 2.4 Aliasing / framing
- `@reads(...)` / `@writes(...)` — the frame: which locations a call may
  read/write. The default for an un-annotated mutator is **writes
  everything reachable** (worst case → drop all facts about it). A watchdog
  (see §8) flags a stdlib mutator missing an effect/frame annotation so the
  worst case is never silently assumed for a hot path.

---

## 3. The abstract-state model

Each *tracked term* is one of:
- a local / parameter (`LocalId` / `ParamId`) — the only stable identities,
  as in `NullScope` today;
- a field path off a tracked base, **only** when reached through a `@pure`
  accessor or a direct readonly field (`self.size()`, `l.len`);
- a constant or a linear combination of the above.

A **fact** is a predicate over tracked terms drawn from a decidable
fragment (see §4). A value's abstract state is the conjunction of facts
currently proven about it in the active scope frames.

This term vocabulary already exists as
`hir_analyses::bounds::relational::domain::terms::Term` — `Local` / `Param` / `Field` /
`FieldLen` / `Len` / `ContainerSize` / `PlaceField` / `PlaceFieldLen` / `Zero`. A contract's
normalised predicate targets that enum; it does not introduce a second one.

Symbolic size example: `l.size()` is an uninterpreted term `S_l`. A guard
`i < l.size()` introduces the fact `i < S_l`. `l.add(x)` rewrites
`S_l ← S_l + 1`, so `i < S_l` still holds (since `i < S_l ≤ S_l + 1`).
`l.removeAt(0)` rewrites `S_l ← S_l'` with only `S_l' ≤ S_l` known, so
`i < S_l` is dropped (can't prove `i < S_l'`).

---

## 4. The predicate solver (decidable, fast, conservative)

Not an SMT solver, and **not a new solver**: the discharge rides the
kernel's existing domains rather than a second implementation of them.
- **linear integer arithmetic** — the difference-bound zone
  (`axle_sema_kernel::relational::zone`) for `a < b` / `a <= b + k`, the
  interval domain (`axle_sema_kernel::interval`) for constant ranges.
- **uninterpreted pure terms** (`self.size()`, `s.length()`) treated as
  opaque but *stable while untouched* — `Term::ContainerSize` already is
  exactly this, and `relational::size_effect` already decides when it stays
  stable.
- **boolean structure** (`&&`, `||`, `!`, ranges `a..b`).

The contract layer's own work is therefore the *normalisation* of a written
predicate into these terms and the *obligation* it raises
(`axle_sema_kernel::bounds`), not the arithmetic.

Discharge obligation at a call site: `facts ⊢ pred`. Soundness > power:
- If the checker can't prove `pred`, it returns "unknown" → no refinement.
- It must **never** return "proven" unsoundly. Property-tested + fuzzed
  against a brute-force oracle on small domains.

Start with the slice that covers the motivating cases (interval +
difference constraints + uninterpreted-stable terms); grow the fragment
behind the same interface as needs appear (hence "hundreds of
possibilities" without re-architecting).

---

## 5. The flow engine (a second consumer of the frame stack)

The frame-stack mechanism is already factored out: `NullScope`
(`hir_builder/narrowing/null_scope.rs`) is a thin domain wrapper over the kernel's
`axle_sema_kernel::scope::ScopeStack<K, V>`, which is generic in both key
and payload and carries the push / pop / shadowing-lookup /
clear-across-all-frames discipline. A **RefinementEnv** is a *second*
wrapper of that same type with a fact-set payload — not a generalisation of
`NullScope`, which keeps its own `()` payload.

- **Introduce facts** on: `if` / `while` / `match`-arm condition (then- and
  else- via the existing `null_propagate` machinery, extended to arbitrary
  comparisons), `assert(pred)`, a call's `@ensures`, a `let`'s initializer
  shape, loop induction (`for i of 0..n` ⇒ `0 <= i < n`).
- **Invalidate facts** on: reassignment of any mentioned term (already done
  for null), a call whose effect/frame `@writes` a mentioned term (rewrite
  via the effect, else drop), aliasing through a `mut`/`own` borrow.
- **Scope** = push on block entry, pop on exit (lexical), exactly like the
  current frames — so a fact proven in a `then` never leaks to siblings.

Effect application is the core, and it exists already for the *inferred*
case: `relational::size_effect` derives `SizeEffect::AtLeast(k)` per
`(function, parameter)` and composes it through calls, so `add` transforms
the size fact instead of dropping it and `clear` / `pop` fall to `Unknown`.
The invalidation half likewise exists in `relational::{dataflow::flow,
invariant::field_mutation, invariant::external_write}`.

What a declared `@effect` / `@writes` adds is an answer where the derivation
cannot reach: a body-less native shim, a call cycle whose fixpoint gives up,
a mutator reached through a trait-typed receiver. The rule is that a
declaration **narrows** the inferred answer and is checked against it
wherever a body is visible — never trusted over it.

---

## 6. Pipeline placement & data model

- **Surface**: parse `@name(args)` attributes on `fn` / `constructor`.
  `Token::At` exists (`axle_lexer/src/token.rs`) and `@derive(...)` already
  parses (`axle_parser/src/declarations/derive/`), so this extends an
  attribute parser rather than introducing one.
- **AST → HIR**: lower each contract to a normalized `Contract` IR
  (predicates over `hir_analyses::bounds::relational::domain::terms::Term`). Store on `HirFunction` in a
  new `contracts: ContractSet` field, absorbed via `..Default::default()`
  (CONV-026). `HirFunction` derives `serde::{Serialize, Deserialize}` and
  travels in `stdlib_meta.bin`, so the field needs `#[serde(default)]` to
  keep the derive total — but that default is *not* wire compatibility: the
  blob is positional bincode and `decode_checked`'s
  `CURRENT_SCHEMA_VERSION` gate rejects an older blob wholesale. Bump the
  schema version with the field (see the cross-cutting tripwires in
  `reference.md` §14).
- **Analysis**: a new `axle_sema::hir_analyses::refinement` pass — a table
  row with a declared `PassTier` (CONV-037), scheduled, not a statement in
  the `hir_builder/pipeline/` driver (`check_pass_is_scheduled.sh`) —
  running the RefinementEnv over each function body, stamping on each
  refined `HirExpr`:
  - `refined_ty: Option<HirType>` (the narrowed type), and/or
  - `proven_non_null: bool`, `bounds_proven: bool`, `divisor_nonzero: bool`,
    … (booleans codegen reads, mirroring existing stamps).
- **Codegen**: reads the stamps only (CONV-001). `proven_non_null` on a
  `get` call ⇒ emit the bare payload, skip the `{ i1, T }` wrap; further,
  prefer a specialized non-checking stdlib entry (or inline + DCE the null
  branch under the known precondition). `bounds_proven` ⇒ elide the OOB
  compare (already a thing). `divisor_nonzero` ⇒ elide the runtime
  zero-trap.

No new `match &kind` outside dispatchers; the stamp is a field read.

---

## 7. Soundness discipline (non-negotiable)

1. **Monotone narrowing only.** Refinement removes inhabitants; it never
   widens. `T | null → T` is allowed, never the reverse.
2. **Effect completeness.** Every mutator that touches a tracked value must
   declare its effect/frame. An undeclared effect = assume "writes
   everything" = drop all facts about the value. A watchdog flags stdlib
   mutators that touch tracked state without an effect annotation, so a
   hot-path refinement is never silently unsound.
3. **Conservative solver.** "Unknown" ⇒ no refinement. Never "proven"
   without a real derivation. Oracle-tested + fuzzed.
4. **Contract verification.** A `@non_null_when(pred)` on a stdlib function
   is itself an obligation: the body must actually return non-null when
   `pred` holds. Verify it (best-effort intra-procedural) or, until then,
   treat contracts as a trusted-but-tested boundary covered by run samples.
5. **Aliasing honesty.** Facts about a value are dropped when it escapes
   into a context that could mutate it without a known effect.

---

## 8. Enforcement / tooling

- `tools/watchdogs/check_contract_effects.sh` — every `.axle` stdlib method
  that mutates a value carrying refinement contracts declares an `@effect` /
  `@writes`; a bare mutator on tracked state fails the gate (mirror of the
  existing FFI lock-step gates). It ships with the two fixtures under
  `tools/watchdogs/fixtures/contract_effects/` (one it must reject, one it
  must accept) wired into `tools/watchdogs/test_watchdogs.sh` — a gate with
  no fixture is decoration.
- `crates/2-sema/axle_sema/tests/invariants.rs` — add cross-pass invariants:
  "a proven-in-bounds `get` stamps `proven_non_null`", "a `removeAt`
  between proof and use drops the fact", "an `add` preserves it".
- Property/fuzz target for the discharge (brute-force oracle on small int
  domains) under `crates/axle_fuzz/fuzz_targets/`, beside the existing
  `fuzz_sema.rs` / `invariants.rs`. The kernel domains already carry their
  own soundness tests (`interval/soundness_tests.rs`,
  `relational/tests.rs`); the new target covers contract *normalisation*.
- Samples in `tests/samples/compile_pass` proving the refinements compile
  *and run* (the value is correct), plus `compile_fail` ones where a
  `@requires` is unmet → E0xxx.

---

## 9. A non-exhaustive catalogue of what this unlocks

Far beyond `.size()`. The inference layer already reaches some of these
where the body is visible — a contract's value is stating them where it is
not, and turning a fact the compiler must rediscover into one it checks:
- `ArrayList.get` / `set` / `removeAt` non-null + bounds-elided when proven
  in range — the bounds half is largely reached today by
  `hir_analyses::relational` (class invariants + `size_effect`); the
  **non-null** half is not.
- `HashMap.get(k)` non-null when `containsKey(k)` proven **and** the map is
  untouched since (effect-tracked). Not reached: no key-set domain exists.
- Division: `@requires(divisor != 0)` ⇒ elide the runtime zero-trap
  (ties to E0019), and `@ensures(result ...)` for range propagation.
  `hir_analyses::arithmetic::div_guard` proves a **positive integer literal** divisor, and
  `positive_range` adds a variable divisor whose interval excludes `0` and
  `-1`; a divisor no interval bounds is still fully guarded, which is where a
  declared `@requires` would reach.
- Resource typestate: `@requires_state(Open)` on `read()` ⇒ E0xxx on a
  closed file; `@transitions(Open -> Closed)` on `close()`.
- Concurrency: `@requires_state(Locked)` on a guarded read; `lock()`
  `@transitions(Unlocked -> Locked)`.
- Arena: `@requires_state(arena_alive)` enforced at the type level rather
  than only by escape analysis.
- Non-negativity: `@ensures(result >= 0)` on `abs` / `len` ⇒ unsigned fast
  paths, no sign handling.
- SIMD: lane-index bounds proven ⇒ no masking.
- String: `substring(a, b)` `@requires(0 <= a <= b <= self.length())` ⇒ no
  bounds branch.
- Iterator/`peek` non-empty after a `hasNext()` guard.

Each is a *contract on an existing function* — zero new language constructs
per case once the engine exists.

---

## 10. Staged implementation

- **Palier 2 — intra-procedural non-null refinement (MVP of this plan):**
  a RefinementEnv over `axle_sema_kernel::scope::ScopeStack`; discharge
  through the existing kernel `relational` / `interval` domains;
  `@non_null_when` read against the size model `relational::size_effect`
  already derives for `add`/`put`/`remove`/`removeAt`/`clear`; codegen
  `proven_non_null` stamp dropping the tagged struct. Target: the
  `if (i < l.size()) { l.get(i) : T }` story end-to-end, with `removeAt`
  correctly invalidating.
- **Palier 3 — general contracts + typestate + effects:** the full
  attribute surface (`@requires`, `@ensures`, `@effect`, `@transitions`),
  the contract IR on `HirFunction`, the watchdog, division/resource/lock
  cases, contract verification against the inferred effect.
- **Palier 4 — inter-procedural propagation:** carry `@ensures` across call
  boundaries, alongside the summaries `relational::whole_program` and the
  kernel `relational::summary` already thread, so declared facts flow
  through helper functions the derivation cannot see through.

Each palier is independently shippable and green; each only ever narrows,
so a half-built engine is safe (it just refines less).

---

## 11. Risks & open questions

- Solver scope creep, and its sharper form: **a second solver**. The
  fragment is whatever `axle_sema_kernel::{relational, interval, bounds}`
  decides; grow it there, behind the same interface and with the oracle
  tests those modules already carry. A discharge path that reimplements the
  arithmetic beside them is two domains that disagree, and the disagreement
  shows up as a miscompile, not a diff.
- Effect annotation burden on the stdlib — mitigated by sane defaults
  (un-annotated mutator = invalidate-all) and the watchdog.
- Contract verification vs trust — start trusted+sample-covered, add
  intra-procedural verification in Palier 3.
- Field-path facts and aliasing — keep to locals/params + pure accessors
  first (the `NullScope` discipline), widen carefully.
- Interaction with the async state-machine rewrite and `Shared<T>` aliasing
  — treat suspension points and shared mutation as fact-invalidating until
  modeled.

---

## 12. North star

One mechanism — *contracts proven by a flow-sensitive, effect-aware,
conservative engine* — that simultaneously sharpens types (DX) and deletes
runtime guards (perf), uniformly across the language and its Axle-written
stdlib, with soundness guaranteed by monotone narrowing and effect
completeness. `@non_null_when` is the first contract; the same engine
should one day carry bounds, typestate, divisor-non-zero, resource
lifecycles, and more — each a one-line annotation, no new compiler phase.
