# Effects — index

Effects are the facts sema proves about a function body before codegen emits an LLVM attribute or a post-call check. Each question has its own page under [`effects/`](effects/).

**What.** The facts sema proves about a function body before codegen emits an
LLVM attribute or a post-call check, each on its own field.

**Why.** Codegen emits a post-call failure poll only where a call may raise, and
attributes (`memory(...)`, `mustprogress`) are only sound when sema proved them. A
wrong "no effect" deletes a poll or a loop; a wrong "effect" only costs speed.

**How to read it.** Start from your question, then go to the page. Each analysis
makes one body walk per function to collect a seed and the static callees, then a
kernel fixpoint propagates the summary over the call graph.

## Start from the question

| Question | Page | If the proof fails |
|---|---|---|
| Why is there a poll after this call? | [may-throw](effects/may-throw.md) | the poll stays |
| Why no `memory(...)` or `nofree`? | [purity](effects/purity.md) | `Unknown`, no attribute |
| What may a callee write in my memory? | [callee-writes](effects/callee-writes.md) | `Anything` |
| Why did the hoist refuse a call in the loop? | [stable-callees](effects/stable-callees.md) | the loop keeps its guard |
| Why no `mustprogress`? | [termination](effects/termination.md) | no attribute |
| Why is this branch not laid out cold? | [cold-fn](effects/cold-fn.md) | no hint |
| Who frees a `String` from a native? | [returns-owned-string](effects/returns-owned-string.md), [ffi-string-ownership](effects/ffi-string-ownership.md) | the buffer leaks, never a double free |

## The stamps

| Page | Fact it stamps | Who reads it |
|---|---|---|
| [`effects/may-throw.md`](effects/may-throw.md) | `HirFunction::escapes` (an `ErrorMask`), asked through `HirFunction::may_throw()` and `HirProgram::may_throw_for`; `HirTryCatchStmt::rethrow` | codegen post-call poll and catch dispatch; `ctor_init`, `branch_outline`, `licm`; `stable-callees` |
| [`effects/purity.md`](effects/purity.md) | `HirProgram::purity` (`PurityInfo`: `MemoryEffect`, `no_free`, `no_sync`) | codegen `memory(...)` attribute; `licm`, `nofree`, `field_inline`, the callee-write summary |
| [`effects/callee-writes.md`](effects/callee-writes.md) | `HirFunction::writes_when_called` (a `CalleeWrites`), from `axle_sema_facts::call::writes::summarise` | the readers of what a call writes in its caller's memory |
| [`effects/stable-callees.md`](effects/stable-callees.md) | none: read inside `loop_bounds_hoist` off `HirFunction::writes_when_called` | the `loop_bounds_hoist` call gate only |
| [`effects/termination.md`](effects/termination.md) | `HirProgram::termination` (`TerminationInfo`: `will_return`, `must_progress`) | codegen `mustprogress`; the `stable-callees` gate |
| [`effects/cold-fn.md`](effects/cold-fn.md) | `HirProgram::cold_functions`, `HirProgram::cold_if_arms` | codegen `cold` attribute and `if` branch weights |
| [`effects/returns-owned-string.md`](effects/returns-owned-string.md) | `HirFunction::returns_owned_string` | `string_acquire`, `ffi_string_ownership` |
| [`effects/ffi-string-ownership.md`](effects/ffi-string-ownership.md) | `HirLocal::owns_ffi_string` | codegen scope-exit `axle_string_free` |

## Which analysis feeds which

Arrows point from a producer to its reader.

```text
HIR bodies ──walk──▶ seed + callees ──fixpoint──▶ stamp

  may_throw   ──▶ escapes ───────────────────▶ codegen post-call poll, ctor_init, licm
  termination ──▶ will_return ──┐
  may_throw   ──────────────────┤
  callee_writes_final ──────────┴──▶ stable_callees ──▶ loop_bounds_hoist
  termination ──▶ must_progress ──▶ codegen mustprogress
  purity      ──▶ MemoryEffect  ──▶ codegen memory(...), nofree
  cold_fn     ──▶ cold_functions, cold_if_arms ──▶ codegen cold attr, branch weights
  returns_owned_string ──▶ ffi_string_ownership ──▶ owns_ffi_string ──▶ codegen scope-exit free
```

`purity` and `stable_callees` are kept apart: the first answers what LLVM may assume, the second what the loop hoist may assume; the hoist reads purity only through the write summary's pin, which holds every function purity proves write-free. See [`effects/stable-callees.md`](effects/stable-callees.md) for why the two are kept apart.

## Two questions asked of one node

A pass asks the node itself, in `axle_hir`, and keeps no list of kinds of its own: two lists of the same kinds end up disagreeing.

**Does the expression run its operands?** `HirExprKind::operand_run`.

```text
 f(a, b)      InPlace       both, once, whenever the expression runs
 a && b       OnSomePaths   `a` always, `b` on one path
 { s; v }     InItsBlock    the statements of a block of its own
 () => v      Apart         when it is called, or on another task
```

A pass that moves an operand ahead of its expression needs `InPlace`: anything else runs a call the program skips. One that reads "this ran" off an operand may also take `operand_ahead_of_the_choice`, the condition or the scrutinee.

**What does the statement give back?** `StmtSideEffect::Releases`.

| `Released` | Statements | Who must care |
|---|---|---|
| `HeldValue` | the release of an object, an array, a text, a payload | anyone with another name of it: that name dangles |
| `RuntimeHandle` | the close of a library handle, the cancel of a task | only who asks whether storage is freed at all |

## See also

- [`effects/may-throw.md`](effects/may-throw.md), [`effects/purity.md`](effects/purity.md), [`effects/callee-writes.md`](effects/callee-writes.md), [`effects/stable-callees.md`](effects/stable-callees.md), [`effects/termination.md`](effects/termination.md), [`effects/cold-fn.md`](effects/cold-fn.md), [`effects/returns-owned-string.md`](effects/returns-owned-string.md), [`effects/ffi-string-ownership.md`](effects/ffi-string-ownership.md).
- [`tail-call-inline.md`](tail-call-inline.md): `tail_call` reads `may_throw`.
- [`../../codegen/optimization/attrs-fn.md`](../../codegen/optimization/attrs-fn.md): attribute emission.
