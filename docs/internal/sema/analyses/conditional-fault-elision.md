# Conditional-fault elision — eliding `null` / `throw` / bounds cost via a relational proof

**What.** The mechanism that removes a callee's fault machinery (nullable box,
exception poll, bounds trap) at a call site where the relational engine proves
the fault cannot happen.

**Why.** A call that may fault pays for the fault even when it cannot happen.

**How to read it.** Start from the question below. Section numbers are stable.

| Question | Section |
|---|---|
| What shape of callee is concerned? | [1. The pattern](#1-the-pattern) |
| How is the guard read, proven false, and spent? | [3. The mechanism](#3-the-mechanism--three-parts) |
| What refuses the rewrite? | [4. Soundness contract](#4-soundness-contract) |
| When does it run? | [5. Pass order](#5-pass-order--why-this-is-local-after-inline-not-interprocedural) |
| Which accesses does it reach? | [6. What the discharge reaches](#6-what-the-discharge-reaches) |
| Which file, which sample? | [7. Files](#7-files), [Guards](#guards) |

> **A general mechanism, not a container feature.** Container accessors
> (`ArrayList.get` / `set`) are the motivating *instance*, never the scope: the
> rule is about **relations**, not "the callee is a `HashMap` and the method is
> `get`".

## What, why, how

| Call | What the caller pays |
|---|---|
| `list.get(i)` | a nullable box, unpicked with `??` |
| `list.set(i, v)` | an exception poll after the call |

Both costs exist because the callee is an opaque call at the point the relational
engine runs. When the engine proves at the call site that the fault cannot happen,
the fault branch is dead and everything on it goes.

```text
      callee                     relational proof             caller after rewrite
 ┌────────────────────┐        ┌───────────────────┐        ┌────────────────────────┐
 │ if (P) { fault }   │ read P │ substitute args,  │ ¬P ok  │ retarget: raw access,  │
 │ happy path         ├───────►│ prove P false     ├───────►│ or refine: no poll, ?? │
 └────────────────────┘        └─────────┬─────────┘        └────────────────────────┘
                                         │ not proven
                                         ▼
                               the opaque call stays
```

## 1. The pattern

Many functions *fault* — return `null`, `throw`, or trap — **only under a
relational condition**. Otherwise they run a fault-free happy path:

```text
fn f(… params …) : T | null / T ! E {
    if (P)  { return null / throw / trap }   // the fault guard, a relation P
    … happy path …                           // no null, no throw
}
```

`P` is a relation over the callee's parameters and receiver fields. The names
change, but the shape does not:

| Callee | `P` |
|---|---|
| `ArrayList.get` | `index < 0 \|\| index >= self.len` |
| a `Matrix.at(r, c)` | `r >= self.rows \|\| c >= self.cols` |
| a user `RingBuffer.peek` | `self.count == 0` |

**The rule.** If the relational engine proves the substituted `P`
**false** at a call site, the fault branch is dead, and everything on it dies
with it:

| The fault | What dies with the branch |
|---|---|
| `return null` | the nullable **box** the callee builds (`{ i1, i64 }`), and the caller's `?? default` unboxing |
| `throw` | the callee's `may_throw`, hence the caller's post-call **exception poll** (`axle_has_exception`) |
| a trap | the internal bounds **trap** |

So "elide null", "elide exception" and "elide bounds" are **not three
mechanisms**. They are one proof, `¬P`, consumed once.

## 2. The cost this removes

Two kinds of fault machinery ride on a bounds fault in the accessor:

| Cost | The fault it rides on |
|---|---|
| nullable box `{ i1, i64 }` | `get`'s `index ∉ [0, len)` → `null` |
| exception poll `axle_has_exception` | `set`'s `index ∉ [0, len)` → `throw` |

A raw `i64[]` access in the same file pays neither. The overhead is the fault
machinery, gated by a relation the caller can often discharge.

## 3. The mechanism — three parts

| Part | What it does | Owner |
|---|---|---|
| **a. Fault-summary extraction** | per function: read `P` off a leading guard clause | `relational/fault/fault_summary.rs` |
| **b. Call-site discharge** | substitute the actuals into `P`, prove it false in the caller's state | `fault_lower/guard.rs` |
| **c. Consumption** | retarget the call, or refine it | `fault_lower/lower.rs` |

### 3a. Fault-summary extraction

For every user function, extract its **fault guard** `P`: the relation under
which it returns `null` or throws, read off a leading guard clause. `P` is stored
as a predicate over `Param(i)` and self `Field(f)` terms, the same term model as
[`domain.md`](relational/domain.md).

The extraction recognises the condition of a leading `if (P) { fault }` clause
whose then-block does **nothing but** fault. The condition is then the exact fault
relation, not an over-approximation. There are three channels:

| Channel | Shape in the callee | Who may consume it |
|---|---|---|
| **null** | `if (P) { return null }` | the read retarget |
| **throw** | `if (P) { throw … }` | the write retarget |
| **silent** | `if (P) { return <constant> }`, or a bare `return` | only a call whose **result is discarded**. Proving `¬P` there drops the guard with nothing observable lost. A call whose result is read keeps the guard; the consumer's statement-context gate decides this, not the extraction. |

Limits of the extraction:

- the null channel requires a `T | null` return type;
- **only the first statement** of the body is read: a deeper or unconditional fault
  is not summarised, so never elided;
- a function with no such clause has no summary.

Nothing here is container-specific: the summary is a property of *any* function's
control flow.

`leading_fault_guard` exposes the same recognition for the reported channels (null
and throw) to `cold_fn`, which weights the fault arm cold on that answer. A silent
guard is left out, because `if (x < 0) { return false; }` is as often an ordinary
predicate as a fault.

### 3b. Call-site discharge — the relational proof

At a call `recv.f(a0, a1, …)`, substitute the actuals into `P`
(`Param(i) ↦ a_i`, self `Field(f) ↦ recv.<f>`). Then ask the relational engine to
prove the result **false** in the caller's state.

This reuses the whole existing domain: guards, the transitive `i < n ≤ len`, class
invariants, `nonneg`, and `close_masks`. The receiver's own invariant is
instantiated on the receiver local (`recv.len ≤ recv.cap == recv.data.length`),
exactly as the class-invariant engine composes it for `self`. See
[`relational/invariants.md`](relational/invariants.md).

`guard.rs` also builds the **length guard** `len_guard` from a callee-local
condition such as `i < n`, composed with the entry fact. A dataflow-proven bound
reaches the same decision through the `discharged_faults` side table; see
[`relational/dataflow.md`](relational/dataflow.md).

### 3c. Consumption — retarget, or refine

| Path | When it applies | What it removes |
|---|---|---|
| **Retarget** | the happy path is a single substitutable expression: an elided container access (`getUnchecked(self.data, i)`), or a field read | everything: the call, the box and the poll. `recv.f(args)` becomes that expression with the actuals substituted, stamped as elided. The codegen reader is unchanged. |
| **Refine** | the happy path is not substitutable | the caller-side poll and `??`. The call site is stamped non-null or non-throwing, so codegen skips them. This is a fallback for arbitrary fault-free calls. |

The retarget is **not** keyed on the accessor's identity. It is keyed on the
property "the happy path is one pure, substitutable, ownership-free expression".

The rewritten access carries `BoundsCheckPolicy::Elided`, which codegen reads in
`mem/index/gep.rs`.

## 4. Soundness contract

A wrong discharge turns a null-returning, throwing or trapping call into an
unchecked one. Every gate below defaults to **keeping the call**:

| # | Gate | Refuses when |
|---|---|---|
| 1 | `¬P` proven | the relational engine does not prove `P` false, or the fixpoint did not converge |
| 2 | The invariant is trusted | the receiver invariant the proof used is unverified or written from outside its class |
| 3 | The lower half | `0 ≤ i` is not on the existing `nonneg` / κ0 path, which already rejects overflow-prone `a + b` and `a * b` |
| 4 | No barrier | anything between the establishing guard and the call may have invalidated it. See the channels below |
| 5 | No ownership in the happy path | the element is not an ownership-free scalar or copy |
| 6 | Index width | the accessor's index parameter is narrower than its length accessor's return type (`index_bits < len_bits`), or the index parameter has no integer width. See "Width gate" below |

### Gate 4 in full — what counts as a barrier

The kill is not limited to a *reassignment* of the index or receiver binding.
`kill::invalidates_all_guards` drops the guard for any of these on the path from
the guard to the access:

| Channel | Why it kills |
|---|---|
| a call to anything but a recognised pure accessor | `list.clear()`, `list.removeAt(j)`, a constructor, or an unresolved, native or indirect target may shrink a container reached through an alias. So **every** length guard is dropped, not only the guards that name the mutated binding. |
| a `super` constructor call | it runs a base-class body of unknown effect |
| a store to a struct field or through a pointer | `self.len = 0`, `*p = 0`: it may write a length field, possibly through an alias |
| a hand-off to concurrent code | `Spawn`, `Await` / `AwaitTimeout`, `CoroCreate` / `JoinCreate` may run another task that shrinks a container while the guarded access is pending. The list is `HirExprKind::hands_off_to_another_task` (`axle_hir`), shared with the field-barrier scan so the two cannot disagree |
| `HandleIsDone` / `HandleIsAlive` | *not* a barrier. A non-driving peek runs and suspends nothing, so the guards survive |

An element store (`data[i] = v`) is likewise **not** invalidating. It changes
contents, never the logical length.

Two placements decide *where* the guard is applied, and both are conservative:

| Site | Rule |
|---|---|
| a loop body, a `catch` or `finally` | the guard reaches it only after the statement *as a whole* has been asked what it may invalidate (`retain_surviving`). Both re-enter, through a back edge or an arbitrary prefix of the protected block. The guard the body can kill is dropped at entry, and the header condition re-establishes the one it re-checks. A `do-while` condition never extends the guards: the first iteration runs before it. |
| a `defer` body | no dominating guard holds inside it: it runs at scope exit, reordered past everything after it |
| an `if`, `synchronized` or `for-of` **header** | the header is itself a kill site for the sub-block it selects. The condition, lock or iterable runs before that sub-block, so the base handed down is the guards the header leaves standing (`retain_surviving_expr`). A mutation in an `if` condition (`if (list.removeAt(j) < k)`) would otherwise leave the arm under a guard the mutation already invalidated. |

### Gate 4's one exception

A recognised **pure accessor** may sit between the guard and the access without
dropping it. Two shapes qualify: a length accessor (a bare `return self.<F>`), or
a bounded read whose **happy path is itself a read**. Admission rests on that
proof, not on the call's shape. A bounded read whose non-fault tail is a mutating
call is refused.

Admission cannot rest on the callee's purity stamp. Every bounded read body opens
on its fault guard `if (…) return null`, which the purity walker scores as an
effect. The stamp would then refuse the channel wholesale.

### Gate 5 in full

An unchecked read that is *returned* as a co-owned `Shared<T>` or an owned
`string` double-frees. The gate is the scalar test `is_value_primitive`, applied by
`fault_lower` (`elem_scalar`) and by `accessor_coalesce` alike. The set of
nullables carried as a tagged `{ i1, T }` box is wider than that (a tagged value
struct is boxed too), so the gate is the narrower one: a shape it does not name
keeps its guard.

The unchecked intrinsic `getUnchecked` is recognised in
`hir_builder/expr/dispatch/calls/intrinsics/unchecked_index.rs`. A user-written
`getUnchecked` carries no such gate, because its ownership bookkeeping is the
checked spelling's ([`unsafe-gate.md`](../checks/unsafe-gate.md)).

### Which way conservative runs

An unproven `P`, a non-converged solve, an unverified or externally written
invariant, a non-scalar happy path, or a barrier all leave the opaque faulting
call intact. A wrong stamp surfaces as a crash or an uncaught exception in the run corpus of
the anti-OOB integration tests, not as a silent pass.

## 5. Pass order — why this is local after inline, not interprocedural

`pipeline/program_run.rs` runs `run_post_check` (`inline_trivial`) before `run_analyses`,
where the relational pass lives. The relational pass therefore already sees
inlined bodies. But `inline_trivial` substitutes only a body that is one
`return` of a pure expression or a struct of reads
([`structural.md`](../transforms/structural.md)), so a branchy `get` or `set`
stays an opaque `Method` call.

Two ways to close that gap are general:

| Option | Mechanism | Cost |
|---|---|---|
| **(a) Inline before `relational`** | the guard becomes a local branch the engine proves dead, and DCE folds it | needs a selective inliner for branchy bodies, a "guard-provably-false" stamp and DCE. The ownership checks ran earlier (`run_blocking_checks`), so an inlined body must not surface a `ContainerMove` they never saw. Gate 5 covers the element side. |
| **(b) Summary and discharge, no inlining** | the engine reasons about the opaque call through its extracted summary, and rewrites or stamps the call | nothing new. The summary *is* the callee's fault contract, made legible to the caller. |

**Option (b) is the one implemented.** It is the general form of the accessor
retarget, needs no new inliner, and the summary generalises to any
fault-guarded function.

### `accessor_coalesce` follows `fault_lower`

`fault_lower` retargets every `recv.get(i) ?? d` whose fault guard a relational
proof discharges. It leaves the rest as the opaque call with its `T | null` box.

`accessor_coalesce` (`hir_analyses/bounds/accessor_coalesce/`) opens exactly those
remaining reads into the callee's own guard:
`if (!<fault guard>) { <happy path> } else { d }`. That removes the box without a
proof. It runs directly after `fault_lower`, because a read `fault_lower`
discharged is already the raw access, and only the remaining reads still carry a
`??` for it to open.

It lives under `hir_analyses/bounds/` rather than beside `fault_lower`. That
folder gathers the passes that *prove* an access in range. `accessor_coalesce`
proves no range. It belongs there because it opens the read into the callee's own
bounds check, the same check surface the rest of the folder stamps, without
wrapping a surviving check in a nullable.

## 6. What the discharge reaches

Four channels, each with its own proof obligation. The limits are what the engine
cannot reach. They are not missing wiring.

| Channel | The shape | What it removes |
|---|---|---|
| **Caller-local read** | the receiver is a `Local` or `Param`. The fault guard is discharged by a caller-local dominating relation (`while (i < list.size())`, `if (i < list.size())`), plus a proven `nonneg` and a scalar happy path | the `recv.get(i) ?? d` idiom becomes the spliced raw read. The box, the `??` and the call are gone. |
| **The size entry fact** | a container parameter `recv` and an integer parameter `n`, where *every* call site in a closed world establishes `n <= recv.size()` at entry | the poll and the box on a read the callee's entry precondition bounds |
| **The write channel** | a bounded write `recv.set(i, v)` throws (or returns a constant) out of range, and otherwise stores into `self.<D>[i]` | in a **statement context**, the raw unchecked store, with its `HirLValue::Index` check stamped as elided |
| **The loop-carried join** | `i < size <= h.size()`, where `size <= h.size()` is a precondition the caller maintains as a loop invariant | the same, through the whole-program greatest fixpoint |

**Caller-local** is the common idiom.

**The size entry fact** holds when every site establishes it. Any one of three
witnesses suffices:

| Witness | How |
|---|---|
| syntactic | the argument for `n` is exactly `recv.size()` |
| the caller's dataflow | it proves `arg[n] - ContainerSize(arg[recv]) <= 0` at the call node, under a dominating guard |
| an integer literal | it pins the parameter exactly. A single `f(h, n, 0)` beside `f(h, n, start)` would otherwise contribute nothing about that parameter and sink the fact, since a precondition survives only when *every* site establishes it |

The dataflow witness is harvested by the per-function solve of `relational::run`,
the same forward dataflow the pass runs for elision. It is published on
`HirProgram::call_interface_facts`, which `interproc_fault::entry_facts` reads.
An open world publishes none, since the reader concludes nothing there.

**The fact fails closed.**

| Condition | Effect |
|---|---|
| no `main` | no fact |
| any `HirCallTarget::Indirect` or `TraitMethod` call anywhere | no fact |
| a parameter the body reassigns or address-takes (`mutated_or_addressed_params`) | dropped for that parameter: `n = 1000` before `while (i < n)` would retarget past the entry bound |
| a container the body can shrink | dropped for that container |

**The write channel** is gated three ways:

- to **statement context**: an expression-context `let x = recv.set(i, v)` uses
  the previous element, so the call is kept;
- to a **scalar element**: an unchecked owned store would leak the overwritten
  element;
- to a **single direct store** as the non-fault tail (`single_index_store`).

Its proof is posed on the guards the call's **arguments** leave standing, not on
the raw incoming set. An argument evaluated before the store may mutate the
container (`set(i, f())`, where `f()` shrinks it). The proof must not rest on an
`i < recv.len()` that the mutation has already invalidated.

**The loop-carried join** is the heap `h.get(i) ?? 0` in `heap_push` and
`heap_pop`, bounded by `i < size <= h.size()`.

- `size <= h.size()` is a precondition the caller maintains as a loop invariant. It
  is not the "caller threads `size()`" shape.
- The whole-program greatest fixpoint reaches it
  ([`relational/interprocedural.md`](relational/interprocedural.md)). It verifies
  loop invariants and entry preconditions **together**, because each rests on the
  other.
- After `heap_push`'s `if (size < h.size()) set else add` merge, the `add` branch
  only proves that `h.size()` grew by one. So `size < h.size()` holds exactly when
  `size <= h.size()` did, which is the entry precondition.

**Where the accessor shape comes from.** The recognised shape is read off
`HirFunction::accessor`. It is stamped once by
`relational::interproc::accessor_stamp`, rather than re-walked from the body at
each consumer.

**Known limit.** A nested index cast is rejected outright, because its inner
conversion could truncate before the width gate sees it. See
[Limits / Uncabled](#limits--uncabled).

## 7. Files

Paths are relative to `bounds/`.

| File | Owns |
|---|---|
| `relational/fault/fault_summary.rs` | the fault-guard extraction (`summarise`, `leading_fault_guard`), under "3. The mechanism" |
| `relational/fault/fault_lower/mod.rs` | wiring only: the submodule declarations and the re-exports |
| `relational/fault/fault_lower/run.rs` | the pass entry. Builds the whole-program indexes, then walks every rewritable function |
| `relational/fault/fault_lower/lower.rs` | the guard-threading `Lower` carrier and the read retarget |
| `relational/fault/fault_lower/route.rs` | statement routing, one arm per `HirStmtKind`, the walk's shape decisions |
| `relational/fault/fault_lower/recognise.rs` | the pure shape predicates (bounded read, length accessor, the index and length width gate), and the **strict happy-path rule**: the non-fault return must be a *single unconditional* trailing `return <expr>` referencing only `self` and parameters. A branchy body (`if (i==0) return self.header; return self.data[i]`) is rejected. A walk that spliced the first return it found would silently return the wrong element. |
| `relational/fault/fault_lower/kill.rs` | the guard-invalidation set (`invalidates_all_guards`, gate 4 above) |
| `relational/fault/fault_lower/splice.rs` | the stateless graft and the binding-recognition helpers |
| `relational/fault/fault_lower/guard.rs` | the call-site discharge proof: `len_guard` composes a callee-local `i < n` with the entry fact, and the `discharged_faults` bridge |
| `relational/fault/fault_lower/write.rs` | the write channel: `bounded_writes` recognition, and the statement-context `recv.set(i, v)` retarget to a raw unchecked store |
| `relational/fault/fault_lower/test_support.rs` | the probes the tests read the recognisers through. The suite is `relational/write_shape_tests.rs` |
| `relational/fault/interproc_fault/entry.rs` | the entry-fact driver (`entry_facts`): the sealed-callee gate, the per-function entry `Dbc` over canonical interface keys, and the fail-closed drops for `mutated_or_addressed_params` and shrinking containers |
| `relational/fault/interproc_fault/call_site.rs` | what one call site proves about its actuals: the dataflow harvest, the syntactic `v.size()` shape, and the integer-literal pin |
| `relational/fault/interproc_fault/receiver.rs` | the length-read metadata: the shared `LengthAccessor`, kept off the entry-fact carrier so the tier can express more than one relation |
| `relational/interproc/accessor_stamp.rs` | stamps the shape that both channels read |
| `relational/interproc/sealed_callees.rs` | the gate for **which** functions' entry facts may be concluded from the recorded call sites |
| `accessor_coalesce/` | `shape.rs` (the accessor table and the `??`-opening), `rewrite.rs` (the walk), and `mod.rs` (the soundness statement). It opens a `recv.get(i) ?? d` that the discharge could not prove into the callee's own guard, without the nullable box |

The `{ i1, T }` box layout is `tagged_nullable_type`
(`crates/3-codegen/axle_codegen_lowering/src/types/table.rs`): a non-pointer
payload has no spare null sentinel, so a presence flag precedes it.

**Schedule.** Both rows are optional. The rows that follow them recompute what may
raise once the calls are gone, and which calls are still in tail position.

```text
fault_lower         requires = ["relational", "accessor_shape", "index_signedness"]
accessor_coalesce   requires = ["fault_lower", "accessor_shape"]     # directly after it
narrowing_roundtrip requires = ["relational", "fault_lower", "accessor_coalesce"]
may_throw_post_fault  requires = ["fault_lower", "accessor_coalesce", "error_numbering"]
tail_call_post_fault  requires = ["fault_lower", "accessor_coalesce", "narrowing_roundtrip",
                                  "may_throw_post_fault"]
call_effects_post_fault  requires = ["may_throw_post_fault", "tail_call_post_fault", "callee_writes"]
```

### Width gate on the index cast

**The rule.** The index actual may be a single cast `i as TP`, such
as an `i64` counter into an `i32` index parameter. The retarget is allowed only
when `width(TP) ≥ width(TS)` for the length accessor's return type `TS`. Then
`i < B ≤ max(TS) ≤ max(TP)` proves `i as TP` lossless. A *nested* index cast is
rejected outright.


## Guards

The proof half and the recognition half fail invisibly **through each other**: a
recogniser that matches nothing looks, end to end, like a proof that discharges
nothing. A sample written to the expected shape stays green with a dead channel.
So each channel is pinned by a positive case **and** by a tripwire that must keep
the check.

| Channel | Elides (positive case) | Must keep the check (tripwire) |
|---|---|---|
| Caller-local read | `fault_elide_get_guarded` | `fault_no_elide_after_mutation` (a store between guard and access), `fault_no_elide_after_shrinking_call` (a `clear()` shrinking the container, which would be an out-of-bounds access if the kill set missed it), `fault_no_elide_owned_element` (the ownership gate) |
| Interprocedural read | `relational_interproc_fault_covered`, `relational_interproc_dataflow_covered`, `relational_interproc_dataflow_guard_covered` | `relational_interproc_fault_uncovered` (a literal actual drops the precondition), `relational_interproc_dataflow_uncovered`, `relational_interproc_dataflow_guard_uncovered`, `relational_interproc_fault_reassigned_uncovered` (run corpus: the unguarded pass would produce an out-of-bounds exit), `relational_interproc_fault_shrinking_loop` (run corpus), `relational_interproc_fault_trait_escape_uncovered` (vtable dispatch opens the world) |
| Write | `relational_interproc_set_covered` | `relational_interproc_set_uncovered` |
| Dataflow bridge | `relational_getset_bridge_covered` | `relational_getset_bridge_uncovered` |

The four `fault_*` samples live under `tests/samples/compile_pass/relational/`.
The rest live under `tests/samples/compile_pass/optimize/`. The IR assertions are
in `crates/6-tools/axle_cli/tests/integration/interproc_fault_ir.rs`. The
recogniser's own shape coverage is in
`crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/write_shape_tests.rs`. It covers three
accessor shapes on one class, the real stdlib `ArrayList.set`, and five tails that
must be **refused**.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Inline branchy bodies before `relational` (option (a) under "Pass order") | not built; the summary-and-discharge route (b) is the one wired | `hir_passes` inliner, plus a guard-provably-false stamp consumed by DCE |
| Nested index cast (a cast applied to an index that is already cast) in the width gate | rejected outright, because the inner conversion could truncate before the gate sees it | `fault_lower/recognise.rs`, the width gate |
| Silent channel for a call whose result is read | not discharged; only a discarded result drops the guard | the consumer's statement-context gate, `fault_lower/route.rs` |

## See also

- [relational.md](relational.md) — the routing index
- [relational/dataflow.md](relational/dataflow.md) — the discharged-fault bridge
- [relational/interprocedural.md](relational/interprocedural.md) — the entry facts and the whole-program fixpoint
- [relational/invariants.md](relational/invariants.md) — the receiver invariant the proof composes
