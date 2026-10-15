# Conditional-fault elision — eliding `null` / `throw` / bounds cost via a relational proof

Design SSOT. Cross-linked from [`relational.md`](relational.md).

> **A general mechanism, not a container feature.** Container accessors
> (`ArrayList.get` / `set`) are the motivating *instance*, never the scope: the
> rule is about **relations**, not "the callee is a `HashMap` and the method is
> `get`".

---

## 1. The pattern

Many functions *fault* — return `null`, `throw`, or trap — **only under a
relational condition**, and otherwise run a fault-free happy path:

```text
fn f(… params …) : T | null / T ! E {
    if (P)  { return null / throw / trap }   // the fault guard, a relation P
    … happy path …                           // no null, no throw
}
```

`P` is a relation over the callee's parameters and receiver fields. The names
change; the shape does not:

| Callee | `P` |
|---|---|
| `ArrayList.get` | `index < 0 \|\| index >= self.len` |
| a `Matrix.at(r, c)` | `r >= self.rows \|\| c >= self.cols` |
| a user `RingBuffer.peek` | `self.count == 0` |

**The single fact.** If the relational engine proves the substituted `P`
**false** at a call site, the fault branch is dead — and everything on it dies
with it:

| The fault | What dies with the branch |
|---|---|
| `return null` | the nullable **box** the callee builds (`{ i1, i64 }`), and the caller's `?? default` unboxing |
| `throw` | the callee's `may_throw`, hence the caller's post-call **exception poll** (`axle_has_exception`) |
| a trap | the internal bounds **trap** |

So "elide null", "elide exception" and "elide bounds" are **not three
mechanisms** — they are one proof (`¬P`) consumed once.

## 2. The cost this removes

`-O0`, `dijkstra_heap.axle`, module-wide:

| Cost | Count | The fault it rides on |
|---|---|---|
| Nullable box `{ i1, i64 }` | 40 | `get`'s `index ∉ [0, len)` → `null` |
| Exception poll `axle_has_exception` | 13 | `set`'s `index ∉ [0, len)` → `throw` |

A raw `i64[]` access in the same file pays neither. The overhead is the fault
machinery, gated by a relation the caller can often discharge — but never does,
because the callee is an opaque call at the point the relational engine runs.

## 3. The mechanism — three parts

| Part | What it does | Owner |
|---|---|---|
| **a. Fault-summary extraction** | per function: read `P` off a leading guard clause | `relational/fault/fault_summary.rs` |
| **b. Call-site discharge** | substitute the actuals into `P`, prove it false in the caller's state | `fault_lower/guard.rs` |
| **c. Consumption** | retarget the call, or refine it | `fault_lower/lower.rs` |

### 3a. Fault-summary extraction

For every user function, extract its **fault guard** `P` — the relation under
which it returns `null` or throws, read off a leading guard clause. `P` is stored
as a predicate over `Param(i)` / self `Field(f)` terms, the same term model as
[`domain.md`](relational/domain.md).

| Channel | Shape in the callee | Who may consume it |
|---|---|---|
| **null** | `if (P) { return null }` | the read retarget |
| **throw** | `if (P) { throw … }` | the write retarget |
| **silent** | `if (P) { return <constant> }`, or a bare `return` | only a call whose **result is discarded**: proving `¬P` there drops the guard with nothing observable lost. A call whose result is read keeps it — the consumer's statement-context gate, not this extraction's. |

A function with no such clause has no summary. Nothing here is
container-specific: the summary is a property of *any* function's control flow.

### 3b. Call-site discharge — the relational proof

At a call `recv.f(a0, a1, …)`, substitute the actuals into `P`
(`Param(i) ↦ a_i`, self `Field(f) ↦ recv.<f>`) and ask the relational engine to
prove the result **false** in the caller's state. This reuses the whole existing
domain: guards, the transitive `i < n ≤ len`, class invariants (piece 4's
`len ≤ cap`), `nonneg`, `close_masks`. The receiver's own invariant is
instantiated on the receiver local
(`recv.len ≤ recv.cap == recv.data.length`), exactly as the class-invariant
engine composes it for `self` — see
[`relational/invariants.md`](relational/invariants.md).

### 3c. Consumption — retarget, or refine

| Path | When it applies | What it removes |
|---|---|---|
| **Retarget** | the happy path is a single substitutable expression — an elided container access (`getUnchecked(self.data, i)`), a field read | *everything*: the call, the box and the poll. `recv.f(args)` becomes that expression with the actuals substituted, stamped `Elided` / `KnownNonNeg`; the codegen reader is unchanged. |
| **Refine** | the happy path is not substitutable | the caller-side poll and `??`. The call-site is stamped non-null / non-throwing, so codegen skips them — a fallback for arbitrary fault-free calls. |

The retarget is **not** keyed on the accessor's identity, but on the property
"the happy path is one pure, substitutable, ownership-free expression".

## 4. Soundness contract

A wrong discharge turns a null-returning / throwing / trapping call into an
unchecked one. Every gate below defaults to **keeping the call**:

| # | Gate | Refuses when |
|---|---|---|
| 1 | `¬P` proven | the relational engine does not prove `P` false, or the fixpoint did not converge |
| 2 | The invariant is trusted | the receiver invariant the proof used is unverified (piece 4) or written from outside its class |
| 3 | The lower half | `0 ≤ i` is not on the existing `nonneg` / κ0 path (which already rejects overflow-prone `a + b` / `a * b`) |
| 4 | No barrier | anything between the establishing guard and the call may have invalidated it — see the channels below |
| 5 | No ownership in the happy path | the element is not an ownership-free scalar / copy |
| 6 | No wrap | the elided access cannot co-prove `idx < len < 2^48` |

**Gate 4 in full — what counts as a barrier.** Not only a *reassignment* of the
index or receiver binding: `kill::invalidates_all_guards` drops the guard for any
of these on the path from the guard to the access.

| Channel | Why it kills |
|---|---|
| a call to anything but a recognised pure accessor | `list.clear()`, `list.removeAt(j)`, a constructor, an unresolved / native / indirect target may shrink a container reached through an alias — so **every** length-guard is dropped, not only those naming the mutated binding |
| a `super` constructor call | it runs a base-class body of unknown effect |
| a store to a struct field or through a pointer | `self.len = 0`, `*p = 0` — it may write a length field, possibly through an alias |
| a hand-off to concurrent code | `Spawn` / `AsyncBlock`, `Await` / `AwaitTimeout`, `CoroCreate` / `JoinCreate` may run another task that shrinks a container while the guarded access is pending |
| `HandleIsDone` / `HandleIsAlive` | *not* a barrier: a non-driving peek runs and suspends nothing, so the guards survive |

An element store (`data[i] = v`) is likewise **not** invalidating — it changes
contents, never the logical length.

Two placements decide *where* the guard is applied, and both are conservative:

| Site | Rule |
|---|---|
| a loop body, a `catch` / `finally` | the guard reaches it only after the statement *as a whole* has been asked what it may invalidate (`retain_surviving`): both re-enter — a back edge, an arbitrary prefix of the protected block — so the guard the body can kill is dropped at the entry, and the header condition re-establishes the one it re-checks |
| an `if` / `synchronized` / `for-of` **header** | it is itself a kill site for the sub-block it selects: the condition / lock / iterable runs *before* that sub-block, so the base handed down is the guards the header leaves standing (`retain_surviving_expr`), never the raw set an earlier dominating statement left. A mutant in an `if` condition (`if (list.removeAt(j) < k)`) would otherwise leave the arm under a guard the mutation already invalidated. |

**Gate 4's one exception.** A recognised **pure accessor** may sit between the
guard and the access without dropping it: a length accessor (a bare
`return self.<F>`), or a bounded read whose **happy path is itself a read**.
Admission rests on that proof, not on the call's shape — a bounded read whose
non-fault tail is a mutating call is refused. It cannot rest on the per-function
purity stamp: every bounded read body opens on its fault-guard
`if (…) return null`, which the purity walker scores as an effect, so the stamp
would refuse the channel wholesale.

**Gate 5 in full.** An unchecked read *returned* as a co-owned `Shared<T>` /
owned `string` double-frees (`unchecked_index.rs`). The box-emitting set
(scalar / tagged nullable) and the retarget-safe set coincide, so this is not a
special case — it is the same scalar-ness. The allow-list is what makes it
conservative: a shape it does not name keeps its guard. The user-written
`getUnchecked` carries no such gate, because its ownership bookkeeping is the
checked spelling's ([`unsafe-gate.md`](../checks/unsafe-gate.md)).

**Which way conservative runs.** An unproven `P`, a non-converged solve, an
unverified or externally-written invariant, a non-scalar happy path, or a barrier
all leave the opaque faulting call intact. A wrong stamp surfaces as a SIGSEGV /
uncaught exception in the anti-OOB RUN corpus, not a silent green.

## 5. Pass order — why this is local after inline, not interprocedural

`orchestrate.rs`: `run_post_check` (`inline_trivial`) runs **before**
`run_analyses` (`relational`), so the relational pass already sees inlined bodies
— but `inline_trivial` substitutes only *trivial* literal-arg functions, so a
branchy `get` / `set` stays an opaque `Method` call. Two ways to close that,
both general:

| Option | Mechanism | Cost |
|---|---|---|
| **(a) Inline before `relational`** | the guard becomes a local branch the engine proves dead, and DCE folds it | needs a selective inliner for branchy bodies, plus a "guard-provably-false" stamp and DCE; the ownership checks ran earlier (`run_blocking_checks`), so an inlined body must not surface a `ContainerMove` they never saw (gate 5 covers the element side) |
| **(b) Summary + discharge, no inlining** | the engine reasons about the opaque call through its extracted summary and rewrites / stamps the call | none new — the summary *is* the callee's fault contract made legible to the caller |

**(b) is the recommendation**: it is the general form of the accessor retarget,
needs no new inliner, and the summary generalises to any fault-guarded function.

**`accessor_coalesce` follows `fault_lower` directly.** `fault_lower` retargets
every `recv.get(i) ?? d` whose fault guard a relational proof discharges, and
leaves the rest as the opaque call with its `T | null` box.
`accessor_coalesce` (`hir_analyses/bounds/accessor_coalesce/`) opens exactly
those remaining reads into the callee's own guard —
`if (!<fault guard>) { <happy path> } else { d }` — removing the box without a
proof. It runs directly after `fault_lower` (`requires = ["fault_lower",
"accessor_shape"]`), because a read `fault_lower` discharged is already the raw
access and only the rest still carry a `??` for it to open.

It lives under `hir_analyses/bounds/` rather than beside `fault_lower`: that
folder gathers the passes that *prove* an access in range, and
`accessor_coalesce` is the one that proves no range — it belongs there because it
opens the read into the callee's own bounds check, the same check surface the
rest of the folder stamps, without wrapping a surviving check in a nullable.

## 6. What the discharge reaches

Four channels, each with its own proof obligation. All are shipped; the limits
below are what the engine cannot reach, not gaps in wiring.

| Channel | The shape | What it removes |
|---|---|---|
| **Caller-local read** | the receiver is a `Local` / `Param`, the fault guard is discharged by a caller-local dominating relation (`while (i < list.size())`, `if (i < list.size())`), plus a proven `nonneg` and a scalar happy path | the `recv.get(i) ?? d` idiom becomes the spliced raw read — box, `??` and call gone |
| **The size entry-fact** | a container parameter `recv` and an integer parameter `n`, where *every* call site in a closed world establishes `n <= recv.size()` at entry | the poll and the box on a read the callee's entry precondition bounds |
| **The write channel** | a bounded write `recv.set(i, v)` — throws (or returns a constant) out of range, else stores into `self.<D>[i]` | in a **statement context**, the raw unchecked store, its `HirLValue::Index` check stamped `Elided` |
| **The loop-carried join** | `i < size <= h.size()`, where `size <= h.size()` is a precondition the caller maintains as a loop invariant | the same, through the whole-program greatest fixpoint |

**Caller-local** is the common idiom. **The size entry-fact** holds when every
site establishes it, and a site may do so three ways, any one sufficing:

| Witness | How |
|---|---|
| syntactic | the argument for `n` is exactly `recv.size()` |
| the caller's dataflow | it proves `arg[n] - ContainerSize(arg[recv]) <= 0` at the call node under a dominating guard |
| an integer literal | it pins the parameter exactly — a single `f(h, n, 0)` beside `f(h, n, start)` would otherwise contribute nothing about that parameter and sink the fact, since a precondition survives only when *every* site establishes it |

The dataflow witness is harvested by `relational::run`'s per-function solve — the
*same* forward dataflow the pass already runs for elision — and stashed on
`HirProgram::call_interface_facts`, which `interproc_fault::entry_facts` reads in
place. It fails closed: `main` must be present and there must be **no**
`HirCallTarget::Indirect` or `TraitMethod` anywhere, and the fact drops for any
parameter the body reassigns or address-takes (`mutated_or_addressed_params` —
else `n = 1000` before `while (i < n)` would retarget past the entry bound), or
any container the body can shrink.

**The write channel** is gated three ways: to statement context (an
expression-context `let x = recv.set(i, v)` uses the previous element and keeps
the call), to a scalar element (an unchecked owned store would leak the
overwritten element), and to a single direct store as the non-fault tail. Its
proof is posed on the guards the call's **arguments** leave standing, not the raw
incoming set: an argument evaluated before the store that mutates (`set(i, f())`
where `f()` shrinks the container) would otherwise leave the proof resting on an
`i < recv.len()` the mutation already invalidated.

**The loop-carried join** is the heap `h.get(i) ?? 0` in `heap_push` /
`heap_pop`, bounded by `i < size <= h.size()` — where `size <= h.size()` is a
precondition the caller maintains as a loop invariant, not the "caller threads
`size()`" shape. It is reached by the whole-program greatest fixpoint (see
[`relational/interprocedural.md`](relational/interprocedural.md)), which verifies
loop invariants and entry preconditions **together**, because each rests on the
other: after `heap_push`'s `if (size < h.size()) set else add` merge, the `add`
branch only proves `h.size()` grew by one, so `size < h.size()` holds exactly
when `size <= h.size()` did — the entry precondition itself.

**Where the accessor shape comes from.** The recognised shape is read off
`HirFunction::accessor`, stamped once by
`relational::interproc::accessor_stamp`, rather than re-walked from the body at
each consumer.

**Known limit.** A nested index cast is rejected outright: its inner conversion
could truncate before the width gate sees it.

## 7. Files

| File | Owns |
|---|---|
| `relational/fault/fault_summary.rs` | the extraction (§3a) |
| `fault_lower/mod.rs` | wiring only: the submodule declarations and the re-exports |
| `fault_lower/run.rs` | the pass entry — builds the whole-program indexes, then walks every rewritable function |
| `fault_lower/lower.rs` | the guard-threading `Lower` carrier and the read retarget (§3c) |
| `fault_lower/route.rs` | statement routing, one arm per `HirStmtKind` — the walk's shape decisions |
| `fault_lower/recognise.rs` | the pure shape predicates (bounded read, length accessor, the index/length width gate) and the **strict happy-path rule**: the non-fault return must be a *single unconditional* trailing `return <expr>` referencing only `self` / parameters. A branchy body (`if (i==0) return self.header; return self.data[i]`) is rejected — a walk that spliced the *first* return found would silently return the wrong element. |
| `fault_lower/kill.rs` | the guard-invalidation set (§4, gate 4) |
| `fault_lower/splice.rs` | the stateless graft and the binding-recognition helpers |
| `fault_lower/guard.rs` | the discharge proof (§3b): `len_guard` composing a callee-local `i < n` with the entry fact, plus the `discharged_faults` bridge |
| `fault_lower/write.rs` | the write channel: `bounded_writes` recognition and the statement-context `recv.set(i, v)` → raw unchecked store retarget |
| `fault_lower/test_support.rs` | the probes the tests read the recognisers through (the suites live in `axle_sema/src/tests/relational_write_shape.rs`) |
| `fault/interproc_fault/entry.rs` | the entry-fact driver: the sealed-callee gate, the per-function entry `Dbc` over canonical interface keys, the `mutated_or_addressed_params` and shrinking-container fail-closed drops |
| `fault/interproc_fault/call_site.rs` | what one call site proves about its actuals — the dataflow harvest, the syntactic `v.size()` shape, the integer-literal pin |
| `fault/interproc_fault/receiver.rs` | the length-read metadata — the shared `LengthAccessor`, kept off the entry-fact carrier so the tier can express more than one relation |
| `relational/interproc/accessor_stamp.rs` | stamps the shape both channels read |
| `relational/interproc/sealed_callees.rs` | the gate for **which** functions' entry facts may be concluded from the recorded call sites |
| `bounds/accessor_coalesce/` | `shape.rs` (the accessor table and the `??`-opening), `rewrite.rs` (the walk), `mod.rs` (the soundness statement) — opens a `recv.get(i) ?? d` the discharge could not prove into the callee's own guard, without the nullable box |

**Schedule**, both rows optional:

```text
fault_lower     requires = ["relational", "accessor_shape"]
accessor_coalesce  requires = ["fault_lower", "accessor_shape"]   # directly after it
```

**Width gate (soundness).** The index actual may be a single cast `i as TP` (an
`i64` counter into an `i32` index param); the retarget is allowed only when
`width(TP) ≥ width(TS)` for the length accessor's return type `TS`, so
`i < B ≤ max(TS) ≤ max(TP)` proves `i as TP` lossless. A *nested* index cast is
rejected outright.

**Unchanged codegen reader:** `hir_codegen/mem/index/gep.rs`
(`BoundsCheckPolicy::Elided`).

## Guards

The proof half and the recognition half fail invisibly **through each other**: a
recogniser that matches nothing is indistinguishable, end to end, from a proof
that discharges nothing — which is how the write channel stayed dead while a
sample written to its expected shape kept it green. So each channel is pinned by
a positive case *and* the tripwire that must keep the check.

| Channel | Elides | Must keep the check |
|---|---|---|
| Caller-local read | `fault_elide_get_guarded` (box `4 → 0`) | `fault_no_elide_after_mutation` (a store between guard and access), `fault_no_elide_after_shrinking_call` (a `clear()` shrinking the container — an OOB before the kill set covered it), `fault_no_elide_owned_element` (the ownership gate) |
| Interprocedural read | `relational_interproc_fault_covered`, `relational_interproc_dataflow_{,cast_}covered` | `_uncovered` (a literal actual drops the precondition), `relational_interproc_fault_reassigned_uncovered` (run-corpus, exit 60 — the un-guarded pass produced the OOB exit 77), `relational_interproc_fault_shrinking_loop` (exit 211), `relational_interproc_fault_trait_escape_uncovered` (vtable dispatch opens the world) |
| Write | `relational_interproc_set_covered` (throws `5 → 1`) | `relational_interproc_set_uncovered` |
| Dataflow bridge | `relational_getset_bridge_covered` (`4 → 0`) | `relational_getset_bridge_uncovered` |

The four `fault_*` samples live under `tests/samples/compile_pass/relational/`;
the rest under `tests/samples/compile_pass/optimize/`. The IR assertions are in
`axle_cli/tests/integration/interproc_fault_ir.rs`, and the recogniser's own
shape coverage — the three accessor shapes on one class, the real stdlib
`ArrayList.set`, and five tails that must be **refused** — in
`axle_sema/src/tests/relational_write_shape.rs`.
