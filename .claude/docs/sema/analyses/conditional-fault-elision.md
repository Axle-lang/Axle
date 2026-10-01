# Conditional-fault elision — eliding `null` / `throw` / bounds cost via a relational proof

Design SSOT. Cross-linked from [`relational.md`](relational.md). **This is a
general mechanism, not a container feature.** Container accessors
(`ArrayList.get`/`set`) are the motivating *instance*, never the scope — the rule
is about **relations**, not "if the callee is a HashMap and the method is get".

## 1. The general pattern

A great many functions *fault* — return `null`, `throw`, or trap — **only when a
relational condition holds**, and otherwise run a fault-free happy path:

```
fn f(… params …) : T | null / T ! E {
    if (P)  { return null / throw / trap }   // the fault guard, a relation P
    … happy path …                            // no null, no throw
}
```

`P` is a **relation over the callee's parameters and receiver fields** — for
`ArrayList.get` it is `index < 0 || index >= self.len`; for a `Matrix.at(r,c)` it
would be `r >= self.rows || c >= self.cols`; for a user `RingBuffer.peek` it is
`self.count == 0`. The names and the container-ness are irrelevant: what matters
is that the fault lives on a branch guarded by a relation.

**The single fact.** If, at a call site, the relational engine proves `P` **false**
(substituting the actual arguments / receiver), the fault branch is dead — and
everything that lived on it dies with it:

- the `null` return ⟹ the nullable **box** the callee builds (`{ i1, i64 }`) and
  the caller's `?? default` unboxing;
- the `throw` ⟹ the callee's `may_throw`, hence the caller's post-call
  **exception poll** (`axle_has_exception`);
- the internal bounds **trap**.

So "elide null", "elide exception", "elide bounds" are **not three mechanisms** —
they are one proof (`¬P`) consumed once.

## 2. The cost this removes (-O0, `dijkstra_heap.axle`, module-wide)

| Cost | Count | Fault it rides on |
|---|---|---|
| Nullable box `{ i1, i64 }` | **40** | `get`'s `index ∉ [0, len)` → `null` |
| Exception poll `axle_has_exception` | **13** | `set`'s `index ∉ [0, len)` → `throw` |

A raw `i64[]` access in the same file pays neither. The overhead is the fault
machinery, gated by a relation the caller can often discharge — but never does,
because the callee is an opaque call at the point the relational engine runs.

## 3. Mechanism — three general parts

### 3a. Fault-summary extraction (per function, general)
For every user function, extract its **fault guard** `P` — the relation under
which it returns `null` / throws, read off a leading guard clause `if (P) {
return null / throw }`. `P` is stored as a predicate over `Param(i)` / self
`Field(f)` terms (the same term model as [`relational/domain/terms.rs`]). A function
with no such guard has no summary. Nothing container-specific: the summary is a
property of *any* function's control flow.

### 3b. Call-site discharge (the relational proof)
At a call `recv.f(a0, a1, …)`, substitute the actuals into `P`
(`Param(i) ↦ a_i`, self `Field(f) ↦ recv.<f>`) and ask the relational engine to
prove the substituted `P` **false** in the caller's state. This reuses the whole
existing domain — guards, transitive `i < n ≤ len`, class invariants (piece 4's
`len ≤ cap`), `nonneg`, `close_masks`. The receiver's own invariant is
instantiated on the receiver local (`recv.len ≤ recv.cap == recv.data.length`),
exactly as the class-invariant engine in [`relational/invariants.md`] composes it for `self`.

### 3c. Consumption — retarget when the happy path is substitutable, else refine
- **Retarget** (removes *everything*, box included): when the happy path is a
  single substitutable expression — an elided container access (`getUnchecked(
  self.data, i)`), a field read — rewrite `recv.f(args)` to that expression with
  the actuals substituted, stamped `Elided` / `KnownNonNeg`. The codegen reader
  is unchanged; the call, the box, and the poll are all gone. This is
  the accessor case. **Not** keyed on the accessor's identity — keyed on "the
  happy path is one pure, substitutable, ownership-free expression".
- **Refine** (removes the poll and the caller-side `??`, not the callee-built
  box): when the happy path is not substitutable, stamp the call-site
  non-null / non-throwing so codegen skips the poll and the `??`. A fallback for
  arbitrary fault-free calls.

## 4. Soundness contract (paramount — the most dangerous rewrite in the compiler)

A wrong discharge turns a null-returning / throwing / trapping call into an
unchecked one. Every gate defaults to **keeping the call**:

1. `P` proven **false** by the relational engine (`¬P`), fixpoint converged.
2. The receiver's invariant used in the proof is **verified** (piece 4) and — per
   the external-write rule — not written from outside its class.
3. `0 ≤ i` for the lower half rides the existing `nonneg` / κ0 path (which
   rejects overflow-prone `a+b`/`a*b`).
4. **No barrier** between the establishing guard and the call. A barrier is not
   only a *reassignment* of the index or receiver binding — it is **any mutating
   call or field / pointer store** on the path from the guard to the access
   (`kill::invalidates_all_guards`). A snapshot `recv.len()` bound is invalidated
   by `list.clear()` / `list.removeAt(j)` / a `self.len = 0` field store just as
   surely as by rebinding `list`, and — because the container may be reached
   through an alias — *every* length-guard is dropped, not only the ones naming
   the mutated binding. Only a recognised pure accessor (a length accessor / a
   bounded read) may sit between the guard and the access without dropping it.
5. **Retarget only when the happy-path expression carries no ownership** (a
   scalar element / a copy): an unchecked read *returned* as a co-owned
   `Shared<T>` / owned-`string` double-frees (`unchecked_index.rs`). The
   box-emitting set (scalar/tagged nullable) and the retarget-safe set coincide,
   so this gate is not a special case — it is the same scalar-ness. The
   allow-list is what makes it conservative: a shape it does not name keeps
   its guard. The user-written `getUnchecked` carries no such gate, because
   its ownership bookkeeping is the checked spelling's
   ([`../checks/unsafe-gate.md`](../checks/unsafe-gate.md)).
6. Machine-arithmetic wrap: an elided access still co-proves `idx < len < 2^48`,
   so the index cannot have wrapped (see [`relational/invariants.md#soundness-discipline`](relational/invariants.md#soundness-discipline)).

Direction of conservative: an unproven `P`, a non-converged solve, an unverified
or externally-written invariant, a non-scalar happy path, or a barrier all leave
the opaque faulting call intact. A wrong stamp surfaces as a SIGSEGV / uncaught
exception in the anti-OOB RUN corpus, not a silent green.

## 5. Pass order (verified) — why this is local after inline, not interprocedural

`orchestrate.rs`: `run_post_check` (`inline_trivial`) runs **before**
`run_analyses` (`relational`). So the relational pass already sees inlined
bodies — but `inline_trivial` only substitutes *trivial* literal-arg functions,
so a branchy `get`/`set` stays an opaque `Method` call. Two ways to close that,
both general:

- **(a) Inline the fault-guarded function before `relational`**, then the guard
  is a local branch the engine proves dead and DCE folds. Needs a selective
  inliner for branchy bodies and a "guard-provably-false" stamp + DCE; the
  ownership checks ran earlier (`run_blocking_checks`), so an inlined body must
  not surface a `ContainerMove` they never saw (gate 5 covers the element side).
- **(b) Fault-summary + call-site discharge without inlining** (§3): the engine
  reasons about the opaque call via its extracted summary and rewrites/stamps the
  call. No inliner, no DCE; the summary *is* the callee's fault contract made
  legible to the caller.

**(b) is the recommendation** — it is the general form of the accessor retarget,
needs no new inliner, and the summary generalises to any fault-guarded function.

## 6. What the discharge reaches

Four channels, each with its own proof obligation. All are shipped; the limits
below are what the engine cannot reach, not gaps in wiring.

- **Caller-local.** The receiver is a `Local`/`Param` and the fault guard is
  discharged by a caller-local dominating relation (`while (i < list.size())`,
  `if (i < list.size())`) plus a proven `nonneg`, scalar happy path. The
  `recv.get(i) ?? d` idiom is retargeted to the spliced raw read — box, `??`,
  and call gone. This is the common idiom.

- **The size entry-fact.** When a function takes a container parameter `recv`
  and an integer parameter `n`, and *every* call site in a closed world
  establishes `n <= recv.size()` at entry, the entry-fact holds. A site
  establishes it three ways, any one sufficing: **syntactically**, the argument
  for `n` is exactly `recv.size()`; via the **caller's dataflow**, which proves
  `arg[n] - ContainerSize(arg[recv]) <= 0` at the call node under a dominating
  guard; or because the actual is an **integer literal**, which pins the
  parameter exactly (a single `f(h, n, 0)` beside a `f(h, n, start)` would
  otherwise contribute nothing about that parameter and sink the fact, since a
  precondition survives only when every site establishes it).

  The dataflow witness is harvested by `relational::run`'s per-function solve —
  the *same* forward dataflow the pass already runs for elision — and stashed on
  `HirProgram::call_interface_facts`, which `interproc_fault::entry_facts` reads
  in place. Fail-closed: the discharge requires `main` present and **no**
  `HirCallTarget::Indirect` or `TraitMethod` anywhere (every caller enumerable),
  and drops any parameter reassigned or address-taken in the body
  (`mutated_or_addressed_params` — else `n = 1000` before `while (i < n)` would
  retarget past the entry bound), as well as any container the body can shrink.

- **The write channel.** A bounded write `recv.set(i, v)` — throws on an
  out-of-range index, else stores into `self.<D>[i]` — is recognised by the same
  shape keying as the read (`fault_lower::write::single_index_store`). In a
  **statement context**, a call the same proof discharges is replaced by the raw
  unchecked store with its `HirLValue::Index` check stamped `Elided`. Gated to
  statement context (an expression-context `let x = recv.set(i, v)` uses the
  previous element and keeps the call), to a scalar element (an unchecked owned
  store would leak the overwritten element), and to a single direct store as the
  non-fault tail.

- **The loop-carried join.** The heap `h.get(i) ?? 0` in `heap_push` /
  `heap_pop` is bounded by `i < size <= h.size()`, where `size <= h.size()` is a
  precondition the caller maintains as a loop invariant — not the "caller
  threads `size()`" shape. It is reached by the whole-program greatest fixpoint
  (see [relational.md](relational.md)), which verifies loop invariants and entry
  preconditions **together**, because each rests on the other: after
  `heap_push`'s `if (size < h.size()) set else add` merge the `add` branch only
  proves `h.size()` grew by one, so `size < h.size()` holds exactly when
  `size <= h.size()` did — the entry precondition itself.

**Where the accessor shape comes from.** The recognised shape is read off
`HirFunction::accessor`, stamped once by `relational::accessor_stamp`, rather
than re-walked from the body at each consumer.

**Known limits.** The `setUnchecked(self.<D>, slot, v)` indirection form —
`ArrayList.set`, whose store hides behind a local `slot = index as i64` and a
`getUnchecked` of the previous element — is not retargeted: its splice would
have to reconstruct the `setUnchecked` call. A nested index cast is rejected
outright, since its inner conversion could truncate before the width gate sees
it.

## 7. Files

- **Sema.** `relational/fault/fault_summary.rs` (extraction, §3a);
  `relational/fault/fault_lower/` — `mod.rs` (the guard-tracking `HirVisitMut` walk,
  discharge §3b + retarget §3c), `recognise.rs` (pure shape predicates: bounded
  read + length accessor + the index/length width gate — and the **strict
  happy-path rule**: the non-fault return must be a *single unconditional*
  trailing `return <expr>` referencing only `self` / parameters. A branchy body
  (`if (i==0) return self.header; return self.data[i]`) is rejected, because a
  walk that splices the *first* return found would silently return the wrong
  element), `kill.rs` (the guard-invalidation set: binding reassignment /
  address-of **and** any mutating call / field store — see gate 4), `splice.rs`
  (the stateless graft + binding-recognition helpers), `guard.rs` (the discharge
  proof, `len_guard` composing a callee-local `i < n` with the entry fact, plus
  the `discharged_faults` dataflow bridge), and `write.rs` (the write channel:
  `bounded_writes` recognition + the statement-context `recv.set(i, v)` → raw
  unchecked store retarget).
  `relational/fault/interproc_fault/` — `mod.rs` (`entry_facts`: the closed-world
  gate, the per-function entry `Dbc` over canonical interface keys, and the
  `mutated_or_addressed_params` / shrinking-container fail-closed drops) and
  `call_site.rs` (what one call site proves about its actuals — the dataflow
  harvest, the syntactic `v.size()` shape, and the integer-literal pin).
  `relational/interproc/accessor_stamp.rs` stamps the shape both channels read.
  **Wired into** the schedule (`fault_lower`,
  `requires = ["relational", "accessor_shape"]`).
- **Width gate (soundness).** The index actual may be a single cast `i as TP`
  (`i64` counter into an `i32` index param); the retarget is allowed only when
  `width(TP) ≥ width(TS)` for the length accessor's return type `TS`, so
  `i < B ≤ max(TS) ≤ max(TP)` proves `i as TP` lossless. A *nested* index cast is
  rejected outright (its inner conversion could truncate before the gate sees it).
- **Unchanged codegen reader:** `hir_codegen/mem/index/gep.rs`
  (`BoundsCheckPolicy::Elided`).

## Guards

The proof half and the recognition half fail invisibly **through each other**: a
recogniser that matches nothing is indistinguishable, end to end, from a proof
that discharges nothing — which is how the write channel stayed dead while a
sample written to its expected shape kept it green. So each channel is pinned by
a positive case *and* the tripwire that must keep the check.

| Channel | Elides | Must keep the check |
|---|---|---|
| Caller-local read | `fault_elide_get_guarded` (box `4 → 0`) | `fault_no_elide_after_mutation` (a store between guard and access), `fault_no_elide_after_shrinking_call` (a `clear()` shrinking the container — an OOB before the kill set covered it), `fault_no_elide_owned_element` (ownership gate) |
| Interprocedural read | `relational_interproc_fault_covered`, `relational_interproc_dataflow_{,cast_}covered` | `_uncovered` (a literal actual drops the precondition), `relational_interproc_fault_reassigned_uncovered` (run-corpus, exit 60 — the un-guarded pass produced the OOB exit 77), `relational_interproc_fault_shrinking_loop` (exit 211), `relational_interproc_fault_trait_escape_uncovered` (vtable dispatch opens the world) |
| Write | `relational_interproc_set_covered` (throws `5 → 1`) | `relational_interproc_set_uncovered` |
| Dataflow bridge | `relational_getset_bridge_covered` (`4 → 0`) | `relational_getset_bridge_uncovered` |

The four `fault_*` samples live under `tests/samples/compile_pass/relational/`;
the rest under `tests/samples/compile_pass/optimize/`. The IR assertions are in
`axle_cli/tests/integration/interproc_fault_ir.rs`, and the recogniser's own
shape coverage — the three accessor shapes on one class, the real stdlib
`ArrayList.set`, and five tails that must be **refused** — in
`axle_sema/src/tests/relational_write_shape.rs`.

**Still open:** the `setUnchecked`-indirection store form (stdlib
`ArrayList.set`), whose splice would have to reconstruct the `setUnchecked`
call rather than emit a direct store.
