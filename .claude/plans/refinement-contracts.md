# Refinement contracts — flow-sensitive proof-driven typing for Axle

> Status: **design / forward-looking**. Nothing here is implemented yet.
> Prerequisite shipped: sound `T | null` (tagged representation, direct
> comparison, `??`). This plan builds the engine that lets a *proof* at a
> call site refine a declared `T | null` return into `T` (and much more),
> driven by declarative **contracts** on functions.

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
@non_null_when(index >= 0 && index < this.size())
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
  range, the guard is elided"), `idx_signedness`, `nonneg_locals`,
  `NullScope` narrowing. These are already small refinement domains.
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
  for the caller (`result >= 0`, `result < this.size()`, `result != null`).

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
- `@effect(this.size' == this.size + 1)` — `add` / `put` of a new key
  (monotone growth).
- `@effect(this.size' <= this.size)` — `remove(k)` / `removeAt(i)`
  (conservative shrink; a sharper `this.size' == this.size - (contains(k) ? 1 : 0)`
  is allowed when the engine can carry the conditional).
- `@effect(this.size' == 0)` — `clear`.
- `@effect(this.keys' superset this.keys)` — `put` adds a key.
- `@pure` — no effect; results are referentially transparent and may seed
  facts (`this.size()` as an uninterpreted-but-stable term).

This is exactly the "intelligent counting" the user asked for: a proof
`i < l.size()` **survives** an `add` (size only grew) but is **invalidated**
by `remove`/`removeAt`/`clear` (size may have shrunk) — unless the engine
can recompute the new relation from the effect.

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
  accessor or a direct readonly field (`this.size()`, `l.len`);
- a constant or a linear combination of the above.

A **fact** is a predicate over tracked terms drawn from a decidable
fragment (see §4). A value's abstract state is the conjunction of facts
currently proven about it in the active scope frames.

Symbolic size example: `l.size()` is an uninterpreted term `S_l`. A guard
`i < l.size()` introduces the fact `i < S_l`. `l.add(x)` rewrites
`S_l ← S_l + 1`, so `i < S_l` still holds (since `i < S_l ≤ S_l + 1`).
`l.removeAt(0)` rewrites `S_l ← S_l'` with only `S_l' ≤ S_l` known, so
`i < S_l` is dropped (can't prove `i < S_l'`).

---

## 4. The predicate solver (decidable, fast, conservative)

Not an SMT solver. A small, total, conservative implication checker over:
- **linear integer arithmetic** (difference/interval + congruence — a
  relational domain like DBM/octagon-lite is enough for `a < b`, `a <= b+k`);
- **uninterpreted pure terms** (`this.size()`, `s.length()`) treated as
  opaque but *stable while untouched*;
- **boolean structure** (`&&`, `||`, `!`, ranges `a..b`).

Discharge obligation at a call site: `facts ⊢ pred`. Soundness > power:
- If the checker can't prove `pred`, it returns "unknown" → no refinement.
- It must **never** return "proven" unsoundly. Property-tested + fuzzed
  against a brute-force oracle on small domains.

Start with the slice that covers the motivating cases (interval +
difference constraints + uninterpreted-stable terms); grow the fragment
behind the same interface as needs appear (hence "hundreds of
possibilities" without re-architecting).

---

## 5. The flow engine (generalised `NullScope`)

Today `NullScope` is a stack of frames of "proven non-null" keys. Generalise
to a **RefinementEnv**: a stack of frames each holding a fact set.

- **Introduce facts** on: `if` / `while` / `match`-arm condition (then- and
  else- via the existing `null_propagate` machinery, extended to arbitrary
  comparisons), `assert(pred)`, a call's `@ensures`, a `let`'s initializer
  shape, loop induction (`for i of 0..n` ⇒ `0 <= i < n`).
- **Invalidate facts** on: reassignment of any mentioned term (already done
  for null), a call whose effect/frame `@writes` a mentioned term (rewrite
  via the effect, else drop), aliasing through a `mut`/`own` borrow.
- **Scope** = push on block entry, pop on exit (lexical), exactly like the
  current frames — so a fact proven in a `then` never leaks to siblings.

Effect application is the new core: when a mutator with a declared
`@effect` is called, the env *transforms* the affected facts (size+1, etc.)
instead of dropping them — that is what keeps `add` cheap and `remove`
honest.

---

## 6. Pipeline placement & data model

- **Surface**: parse `@name(args)` attributes on `fn` / `constructor`
  (lexer already has the doc/attr scaffolding; add an attribute parser).
- **AST → HIR**: lower each contract to a normalized `Contract` IR
  (predicates over a small term language). Store on `HirFunction` in a new
  `contracts: ContractSet` field — **must** be `#[serde(default)]` and
  absorbed via `..Default::default()` (CONV-026 + the stdlib metadata
  round-trip; see the cross-cutting tripwires in `remaining.md` §14).
- **Analysis**: a new `axle_sema::hir_analyses::refinement` pass running the
  RefinementEnv over each function body, stamping on each refined
  `HirExpr`:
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

- `tools/check_contract_effects.sh` — every `.axle` stdlib method that
  mutates a value carrying refinement contracts declares an `@effect` /
  `@writes`; a bare mutator on tracked state fails the gate (mirror of the
  existing FFI lock-step gates).
- `crates/axle_sema/tests/invariants.rs` — add cross-pass invariants:
  "a proven-in-bounds `get` stamps `proven_non_null`", "a `removeAt`
  between proof and use drops the fact", "an `add` preserves it".
- Property/fuzz target for the solver (brute-force oracle on small int
  domains) under `axle_fuzz`.
- Samples in `tests/samples/compile_pass` proving the refinements compile
  *and run* (the value is correct), plus `compile_fail` ones where a
  `@requires` is unmet → E0xxx.

---

## 9. A non-exhaustive catalogue of what this unlocks

Far beyond `.size()`:
- `ArrayList.get` / `set` / `removeAt` non-null + bounds-elided when proven
  in range.
- `HashMap.get(k)` non-null when `containsKey(k)` proven **and** the map is
  untouched since (effect-tracked).
- Division: `@requires(divisor != 0)` ⇒ elide the runtime zero-trap
  (ties to E0019), and `@ensures(result ...)` for range propagation.
- Resource typestate: `@requires_state(Open)` on `read()` ⇒ E0xxx on a
  closed file; `@transitions(Open -> Closed)` on `close()`.
- Concurrency: `@requires_state(Locked)` on a guarded read; `lock()`
  `@transitions(Unlocked -> Locked)`.
- Arena: `@requires_state(arena_alive)` enforced at the type level rather
  than only by escape analysis.
- Non-negativity: `@ensures(result >= 0)` on `abs` / `len` ⇒ unsigned fast
  paths, no sign handling.
- SIMD: lane-index bounds proven ⇒ no masking.
- String: `substring(a, b)` `@requires(0 <= a <= b <= this.length())` ⇒ no
  bounds branch.
- Iterator/`peek` non-empty after a `hasNext()` guard.

Each is a *contract on an existing function* — zero new language constructs
per case once the engine exists.

---

## 10. Staged implementation

- **Palier 1 — `?.method` chaining** (separate, in progress): not part of
  this engine, but the nullable DX it completes is the baseline.
- **Palier 2 — intra-procedural non-null refinement (MVP of this plan):**
  RefinementEnv extending `NullScope`; the interval/difference solver slice;
  `@non_null_when` + the size-effect model for `add`/`put`/`remove`/
  `removeAt`/`clear`; codegen `proven_non_null` stamp dropping the tagged
  struct. Target: the `if (i < l.size()) { l.get(i) : T }` story end-to-end,
  with `removeAt` correctly invalidating.
- **Palier 3 — general contracts + typestate + effects:** the full
  attribute surface (`@requires`, `@ensures`, `@effect`, `@transitions`),
  the contract IR on `HirFunction`, the watchdog, division/resource/lock
  cases, contract verification.
- **Palier 4 — inter-procedural propagation:** carry `@ensures` across call
  boundaries and summaries, so facts flow through helper functions.

Each palier is independently shippable and green; each only ever narrows,
so a half-built engine is safe (it just refines less).

---

## 11. Risks & open questions

- Solver scope creep — fix the decidable fragment up front; grow behind the
  interface only with oracle tests.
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
