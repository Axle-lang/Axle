# Effects — index

Effects are the facts sema proves about a function body before codegen emits an LLVM attribute or a post-call check. Each question has its own page under [`effects/`](effects/).

**What.** Five questions, each stamped on its own field: whether an exception can leave a function ([`may-throw`](effects/may-throw.md)), what memory it touches ([`purity`](effects/purity.md)), whether its loops and calls provably return ([`termination`](effects/termination.md)), which branches are cold ([`cold-fn`](effects/cold-fn.md)), and which strings the FFI surface hands over as owned ([`ffi-string-ownership`](effects/ffi-string-ownership.md)). Two further pages cover a call gate that is read rather than stamped ([`stable-callees`](effects/stable-callees.md)) and the owned-string producer fact that feeds the last one ([`returns-owned-string`](effects/returns-owned-string.md)).

**Why.** Codegen emits a post-call failure poll only where a call may raise, and LLVM attributes (`memory(...)`, `mustprogress`) are only sound when sema has proven them. A wrong "no effect" deletes a poll or a loop; a wrong "effect" only costs speed. The conservative direction is fixed per analysis, and each page says which way it errs.

**How to read it.** Start from the question you have, then from the table to the page. Each analysis makes one body walk per function to collect a seed and the static callees, then a kernel fixpoint propagates the summary over the call graph.

| Page | Fact it stamps | Who reads it |
|---|---|---|
| [`effects/may-throw.md`](effects/may-throw.md) | `HirFunction::escapes` (an `ErrorMask`), asked through `HirFunction::may_throw()` and `HirProgram::may_throw_for`; `HirTryCatchStmt::rethrow` | codegen post-call poll and dispatch chain; `ctor_init`, `branch_outline`, `licm`; `stable-callees` |
| [`effects/purity.md`](effects/purity.md) | `HirProgram::purity` (`PurityInfo`: `MemoryEffect`, `no_free`, `no_sync`) | codegen `memory(...)` attribute; `inline_decision` |
| [`effects/callee-writes.md`](effects/callee-writes.md) | `HirFunction::writes_when_called` (a `CalleeWrites`), from `axle_sema_facts::call::writes::summarise` | the readers of what a call writes in its caller's memory |
| [`effects/stable-callees.md`](effects/stable-callees.md) | none: read inside `loop_bounds_hoist` off `HirFunction::writes_when_called` | the `loop_bounds_hoist` call gate only |
| [`effects/termination.md`](effects/termination.md) | `HirProgram::termination` (`TerminationInfo`: `will_return`, `must_progress`) | codegen `mustprogress`; the `stable-callees` gate |
| [`effects/cold-fn.md`](effects/cold-fn.md) | `HirProgram::cold_functions`, `HirProgram::cold_if_arms` | codegen `cold` attribute and `if` branch weights |
| [`effects/returns-owned-string.md`](effects/returns-owned-string.md) | `HirFunction::returns_owned_string` | `string_acquire`, `ffi_string_ownership` |
| [`effects/ffi-string-ownership.md`](effects/ffi-string-ownership.md) | `HirLocal::owns_ffi_string` | codegen scope-exit `axle_string_free` |

The diagram shows which analysis feeds which. Arrows point from a producer to its reader.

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

## See also

- [`effects/may-throw.md`](effects/may-throw.md), [`effects/purity.md`](effects/purity.md), [`effects/callee-writes.md`](effects/callee-writes.md), [`effects/stable-callees.md`](effects/stable-callees.md), [`effects/termination.md`](effects/termination.md), [`effects/cold-fn.md`](effects/cold-fn.md), [`effects/returns-owned-string.md`](effects/returns-owned-string.md), [`effects/ffi-string-ownership.md`](effects/ffi-string-ownership.md).
- [`tail-call-inline.md`](tail-call-inline.md): `inline_decision` consumes purity.
- [`../../codegen/optimization/attrs-fn.md`](../../codegen/optimization/attrs-fn.md): attribute emission.
