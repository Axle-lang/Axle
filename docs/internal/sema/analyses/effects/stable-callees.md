# Effects — stable callees of a hoisted loop

**What.** The call gate of `loop_bounds_hoist`, which replaces a counted loop's
per-iteration guards with one precheck before the loop. It is not an LLVM
attribute and has no stamp.

A call in the body keeps the precheck sound only when:

- the callee leaves the measured array and the values the precheck read alone;
- the call returns.

**Why a separate question.** [`purity`](purity.md) answers what LLVM may assume. The stable-callee verdict answers what the hoist may assume, and the two admit different bodies: a stable callee may store a scalar field and may trap, which `purity` must refuse.

**How to read it.** The verdict is read inside the pass off each function's write summary and the two control facts, and stored nowhere. The table below sets the two questions side by side.

Index: [`../effects.md`](../effects.md). Sibling pages: [purity](purity.md), [termination](termination.md), [may-throw](may-throw.md).

## Stable callees of a hoisted loop

The gate lives in `crates/2-sema/axle_sema_passes/src/hir_analyses/loops/loop_bounds_hoist/stable_callees.rs`.
The call must come back because the precheck traps before iterations the loop
might not have reached. That is a different question from the one `purity`
answers, and the two are kept apart:

| | `purity` (`memory_effect`, `no_free`) | stable callee |
|---|---|---|
| Backs | LLVM `memory(...)` / `nofree` attributes | the hoist's call gate only |
| A body that writes a field | `Unknown` | admitted when the store is a scalar |
| A body that may abort (a bounds trap, a checked cast) | must not be called read-only | admitted: the abort is the fatal trap the precheck already stands in for |
| A body with a loop, a recursion, a `throw` | `Unknown` | refused (see below) |
| Stored on | `HirProgram::purity` | nowhere: read inside the pass off `HirFunction::writes_when_called`, `termination` and `may_throw()` |

- Nothing here reads a purity stamp it does not already trust, and nothing writes
  one, so no LLVM attribute derived from `purity` depends on this gate.
- The verdict is a pure function of the final `HirProgram`, read at the top of
  `loop_bounds_hoist::run`. It adds no HIR field and is not a pass row.
- The write summary it reads *is* a row, and `loop_bounds_hoist` requires
  `callee_writes_final`.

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

The summary is `Anything` for a body with any of:

- a free, a release, a destructor, a constructor or `super(…)`;
- `await` / `spawn` or `synchronized`;
- a store through a pointer, or a whole-value store into a `mut` struct parameter
  (it writes the caller's struct);
- a `malloc` that supersedes a buffer, or an arena reset;
- a builtin that writes caller memory, or a side-effecting vector builtin;
- a call whose bodies are not all known (`Indirect`, `Import`, `Constructor`, a
  `TraitMethod` slot with no whole set of rows).

A scalar stored into a class field is `ScalarStores` with that slot; into an array
element, `ScalarStores` with none. The slots join up the call graph.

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

The precheck also reads the loop bound, the indices' places and the receiver chain
at the preheader.

| Value read | Why a stable callee cannot break it |
|---|---|
| a field | the slots the callee stores, transitively, are filed with the loop's own writes (`Mutated::record_slot`, normalised to the root class of the receiver's hierarchy); a bound or index reading such a slot fails the invariance test (`loop_bounds_hoist/bound_invariance.rs`) |
| an element or a pointee | refused outright, whoever stores |
| a local scalar | the callee has no name for it, and a pointer to one is written only through a `Deref`, which is refused |

### Which way each default runs

| Default | Protects against | Opens |
|---|---|---|
| a callee with no verdict (absent from the table) keeps the guard | a trap on a correct program, or an elided guard over a moved array | a lost hoist |
| a call cycle never joins | an unproven return | a lost hoist for recursion |
| `termination` or the write summary not run: nothing is stable | the same | `may_throw` is a mandatory row; an empty `termination` table or an unstamped summary (`Anything`) costs only the hoist |
| a callee stores a non-scalar | a swapped buffer | a lost hoist for stores of structs and strings |

### What it does not do

- An abort in the callee and the precheck's trap are both fatal. Which fires first
  can change, as it can for the loop's own prior element stores.
- The hoist never turns a program that returns into one that traps, nor the
  reverse.
- Callees that loop stay refused (`will_return` is false for any loop).

Guards:

| What | Guard |
|---|---|
| the gate over a stamped summary | unit tests of `stable_callees` |
| one refusal per unsound shape | unit tests of `axle_sema_facts::call::writes` |
| each refusal beside a twin that hoists | `crates/2-sema/axle_sema/tests/pipeline/loop_hoist_purity.rs` |
| samples | `tests/samples/compile_pass/optimize/loop_hoist_callee_stores.axle`, `tests/samples/compile_pass/optimize/loop_hoist_method_call_writes_keeps_guard.axle`, `loop_hoist_trait_method_call.axle`, `loop_hoist_trait_method_call_writes_keeps_guard.axle` |
| IR | `crates/6-tools/axle_cli/tests/integration/loop_hoist_method_call_ir.rs` |

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Stable-callee verdict for a callee with a counted loop | Refused: `will_return` denies every loop | A counted-loop termination proof feeding the `will_return` gate (see [`termination.md`](termination.md)) |

## See also

- [`purity.md`](purity.md): the LLVM attribute question this gate is kept apart from.
- [`callee-writes.md`](callee-writes.md): the write summary the gate reads.
- [`termination.md`](termination.md): supplies the `will_return` verdict clause 1 reads.
- [`may-throw.md`](may-throw.md): supplies the `may_throw` verdict clause 2 reads.
- [`../effects.md`](../effects.md): the index of the effects pages.
