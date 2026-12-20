# Effects — stable callees of a hoisted loop

`loop_bounds_hoist` replaces a counted loop's per-iteration guards with one precheck taken before the loop. A call in the body keeps that sound only when the callee leaves the measured array and the values the precheck read alone, and only when the call returns. This page is that call gate. It is not an LLVM attribute and has no stamp.

**Why a separate question.** [`purity`](purity.md) answers what LLVM may assume. The stable-callee verdict answers what the hoist may assume, and the two admit different bodies: a stable callee may store a scalar field and may trap, which `purity` must refuse.

**How to read it.** The verdict is read inside the pass off each function's write summary and the two control facts, and stored nowhere. The table below sets the two questions side by side.

Index: [`../effects.md`](../effects.md). Sibling pages: [purity](purity.md), [termination](termination.md), [may-throw](may-throw.md).

## Stable callees of a hoisted loop

`loop_bounds_hoist` (`crates/2-sema/axle_sema_passes/src/hir_analyses/loops/loop_bounds_hoist/stable_callees.rs`)
replaces a counted loop's per-iteration guards with one precheck taken before
the loop. A call in the body keeps that sound only if its callee changes
neither the array the precheck measured nor any value the precheck read, and
only if the call comes back: the precheck traps before iterations the loop might
not have reached. That is a different question from the one `purity` answers,
and the two are kept apart on purpose.

| | `purity` (`memory_effect`, `no_free`) | stable callee |
|---|---|---|
| Backs | LLVM `memory(...)` / `nofree` attributes | the hoist's call gate only |
| A body that writes a field | `Unknown` | admitted when the store is a scalar |
| A body that may abort (a bounds trap, a checked cast) | must not be called read-only | admitted: the abort is the fatal trap the precheck already stands in for |
| A body with a loop, a recursion, a `throw` | `Unknown` | refused (see below) |
| Stored on | `HirProgram::purity` | nowhere: read inside the pass off `HirFunction::writes_when_called`, `termination` and `may_throw()` |

Nothing here reads a purity stamp it does not already trust, and nothing
writes one, so every LLVM attribute derived from `purity` is exactly as sound
as before. The verdict is a pure function of the final `HirProgram`, read at
the top of `loop_bounds_hoist::run`; it adds no HIR field and is not a pass
row. The write summary it reads is, and `loop_bounds_hoist` requires its
`callee_writes_final` row.

### What a stable callee is

A function whose write summary (`HirFunction::writes_when_called`, stamped by
the `callee_writes_final` row; see [`callee-writes.md`](callee-writes.md)) is
not `Anything`, and which satisfies the control half:

1. **always returns or traps** — `termination.will_return`. A callee that may
   never return would turn a program that hangs inside it into one that traps
   at the loop entry. `will_return` denies every loop and every call cycle, and
   is closed over the callee's own callees, so recursion is refused.
2. **lets no exception out** — `may_throw()` is false. An exception leaves the
   loop early; the accesses after the call in later iterations would not run,
   and a precheck that demanded them would trap on a program that recovers. The
   mask is the callee's own: one that catches what its callee raises lets
   nothing out and joins.

A callee that `purity` proves to write nothing and free nothing is the
exception to the control half: a pinned native has no termination entry, and
the stamp is stricter than the summary it is floored by.

The summary carries everything the old per-body walk judged. It is `Anything`
for a body with a free, a release, a destructor, a constructor, `super(…)`,
`await` / `spawn`, `synchronized`, a store through a pointer, a whole-value
store into a `mut` struct parameter (it writes the caller's struct), a `malloc`
that supersedes a buffer, an arena reset, a builtin that writes caller memory,
a side-effecting vector builtin, or a call whose bodies are not all known
(`Indirect`, `Import`, `Constructor`, a `TraitMethod` slot with no whole set of
rows). A scalar stored into a class field is `ScalarStores` with that slot; a
scalar stored into an array element is `ScalarStores` with none; the slots join
up the call graph.

A call through a trait-typed receiver (`TraitMethod`) names **every** body its
slot can run: one per class that declares the trait plus the unbox shim of each coercion
box (`TraitRows::bodies`, the same rows codegen's dispatch `switch` is keyed
on). The hoist judges each body as any other, and the slots it stores are the
union of theirs.

| Case | Verdict |
|---|---|
| every row's body is stable | the call is stable; its slots are the union |
| one body is not stable (or is not a source body) | the call keeps the guard |
| a row lacks the slot, or the trait has no row | the set is not whole: the call keeps the guard |
| a box shim | judged as a body: it only forwards to the concrete body, whose own verdict (and `may_throw`) decides |

The synthesised `__trait_call$Trait$method` trampoline a loop body calls is a
named callee whose body is the trait call, so its verdict is the call's.

### Why the length cannot move

An array's length lives in the header below its first element, and its address
in the slot (local, parameter or field) that holds it. A stable callee cannot
reach either:

- **free / realloc** — the summary is `Anything` for every teardown statement,
  release expression, `realloc` supersession and arena reset, and the graph
  carries that up to every caller.
- **re-pointing** — a store to an array-valued slot is a non-scalar store
  (`Anything`); a store to a binding is the callee's own.
- **writing the header in place** — only a raw write can (`Deref`, an index or
  field through a raw pointer, a writing builtin, a native): all refused.
  A typed store addresses the declared field or an in-bounds element.

### Why the other values hold

The precheck also reads the loop bound, the indices' places and the receiver
chain at the preheader. A stable callee may change a field the loop reads, so
the field slots it stores — transitively over its callees — are filed with the
loop's own writes (`Mutated::record_slot`, normalised to the root class of the
receiver's hierarchy exactly like a store in the body). A bound or index that
reads such a slot fails the invariance test and keeps the guard
(`loop_bounds_hoist/bound_invariance.rs`). A bound that reads an element or a
pointee is refused outright, whoever stores. Local scalars cannot be reached by
a callee: it has no name for them, and a pointer to one is only ever written
through a `Deref`, which is refused.

### Which way each default runs

| Default | Protects against | Opens |
|---|---|---|
| a callee with no verdict (absent from the table) keeps the guard | a trap on a correct program, or an elided guard over a moved array | a lost hoist |
| a call cycle never joins | an unproven return | a lost hoist for recursion |
| `termination` or the write summary not run: nothing is stable | the same | `may_throw` is a mandatory row; an empty `termination` table or an unstamped summary (`Anything`) costs only the hoist |
| a callee stores a non-scalar | a swapped buffer | a lost hoist for stores of structs and strings |

### What it does not do

An abort in the callee and the precheck's trap are both fatal; which fires
first can change, as it already can for the loop's own prior element stores.
The hoist never turns a program that returns into one that traps, nor the
reverse. Callees that loop (`will_return` is false for any loop) stay refused;
a counted-loop proof for callees is a separate piece of work.

Guards: the unit tests of `stable_callees` (the gate over a stamped summary)
and of `axle_sema_facts::call::writes` (one refusal per unsound shape above),
`crates/2-sema/axle_sema/tests/pipeline/loop_hoist_purity.rs` (front-end programs,
each refusal beside a twin that hoists), the sample pair
`tests/samples/compile_pass/optimize/loop_hoist_callee_stores.axle` /
`tests/samples/compile_pass/optimize/loop_hoist_method_call_writes_keeps_guard.axle`,
the trait pair `loop_hoist_trait_method_call.axle` /
`loop_hoist_trait_method_call_writes_keeps_guard.axle` in the same folder, and `crates/6-tools/axle_cli/tests/integration/loop_hoist_method_call_ir.rs`.

## See also

- [`purity.md`](purity.md): the LLVM attribute question this gate is kept apart from.
- [`callee-writes.md`](callee-writes.md): the write summary the gate reads.
- [`termination.md`](termination.md): supplies the `will_return` verdict clause 1 reads.
- [`may-throw.md`](may-throw.md): supplies the `may_throw` verdict clause 2 reads.
- [`../effects.md`](../effects.md): the index of the effects pages.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Stable-callee verdict for a callee with a counted loop | Refused: `will_return` denies every loop | A counted-loop termination proof feeding the `will_return` gate (see [`termination.md`](termination.md)) |
