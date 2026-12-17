# Function attributes — `alwaysinline` / `noinline` / `cold` / `nounwind` / `mustprogress` / `memory(...)`

**What.** The LLVM attributes a function declaration carries: inlining hints, cold placement, the never-returns and unwinding facts, and the memory effect.

**Why.** Each attribute licenses one optimisation (inlining, hoisting a call out of a loop, dead-call elimination). Each one must be true of the body, or LLVM miscompiles.

**How.** Sema decides each fact and stamps it on the `HirFunction`. `declare.rs` files the facts into one plan and attaches them together. Two attributes are stamped on the finished module instead, because they depend on the target and on code that never passes through the declaration.

`axle_codegen_lowering/src/optimization/attrs/inline_hint.rs` (`alwaysinline` /
`inlinehint`) + `functions/declare.rs` — attach LLVM attributes on fn
`declare` / `define`.

Every attribute a declaration earns is **filed into one `FnAttrPlan` and
attached in one go**: `declare.rs` builds it through the `DeclaredAttrs`
extension trait (`.with_target` / `.with_inline_hint` / `.with_unwind` /
`.with_purity` / `.with_cold` / `.with_call_conv` / `.with_return` /
`.with_params`) and hands it to `annotate::apply_fn_plan`. Two things follow:
the plan is screened whole before its first attribute lands, so a declaration
is never half-attributed by a derivation that failed after the second one; and
what each *position* carries is a value a test can compare, which an IR
substring search cannot answer.

```text
sema stamps on HirFunction / HirProgram      codegen                              finished module
───────────────────────────────────────      ───────────────────────────────      ─────────────────────────────────
inline_hint, purity, termination,       ──►  DeclaredAttrs ─► FnAttrPlan     ──►  apply_fn_plan (declare / define)
cold_functions, abi::never_returns                                                 
                                             post_link::stamp_stack_probes   ──►  probe-stack   (every definition)
                                             post_link::stamp_unwind_tables  ──►  uwtable      (every definition)
                                             post_link::normalize_module_attrs ─► cold off main, personality off pad-less bodies (not at -O0)
                                                                                  (runs after default<O...>)
```

## Fact table

Each row names the fact that licenses the attribute, the sema or codegen pass
that concluded it, and the codegen reader that transcribes it. The table below
the diagram and the attribute table give the conditions in full.

| Attribute | Emitted on | Licensing fact | Stamped by | Read by |
|---|---|---|---|---|
| `alwaysinline` / `inlinehint` / `noinline` | a function declaration or definition | `HirFunction::inline_hint` and `inline_request`, against the opt level | `hir_analyses::dispatch::inline_decision` | `attrs/inline_hint.rs::earned`, via `with_inline_hint` |
| `cold` | a non-entry function | `HirProgram::cold_functions` (`@heat(cold)`, or every path throws) | `hir_analyses::effects::cold_fn` | `with_cold` in `functions/declare.rs` |
| `nounwind` | every function | the polling exception model: no unwinding edge exists | codegen policy, no sema input | `with_unwind` |
| `mustprogress` | a function that writes memory | `termination.must_progress` and `purity.memory_effect` | `hir_analyses::effects::termination` | the termination step of `functions/declare.rs` |
| `memory(...)` | a function declaration | `purity.memory_effect` | `hir_analyses::effects::purity` | `optimization/attrs/memory_effect.rs`, via `with_purity` |
| `nofree` / `nosync` | a function declaration | `purity.no_free` / `purity.no_sync` | `hir_analyses::effects::purity` | `with_purity` |
| `"probe-stack"` / `uwtable` | every defined body of the finished module | the effective target and the back-end's walkable-stack policy | none: target and back-end facts | `post_link::stamp_stack_probes`, `post_link::stamp_unwind_tables` |
| `range(iN lo, hi)` on the **return** | a private definition returning a bounded integer that cannot raise | `HirFunction::result_window`: every `return` and the body's tail passed the window check | `hir_analyses::abi::window_claims` | `attrs/value_window.rs::result_range`, via `with_return` |

The `range` row is the one function-position fact that rides on the return slot
and is not a pointer claim; its conditions, and the parameter half, are in
[`attrs-param.md`](attrs-param.md#range-on-a-bounded-integer-sema-owned-stamp-one-linkage-gate-here).

## Attached attributes

| Attribute | When | Source |
|---|---|---|
| `alwaysinline` | `inline_hint == Always` **and** (`-O0`, the body is declared `@inline(always)`, or a replicated body above the hint tier — see below) | `hir_analyses::dispatch::inline_decision` — a body within `INLINE_ALWAYS_STMT_THRESHOLD`, or any body declared `@inline(always)`; refused on a call cycle or an arena body. Also `HirFunction::demand_inlining`, asked by `simd_multiversion` of a CPU-level copy that a loop of another copy calls, under the same refusals |
| `inlinehint` | `inline_hint == Hint`, or a size-derived `Always` at `-O1` and up | `hir_analyses::dispatch::inline_decision` — expanded size within `INLINE_HINT_STMT_THRESHOLD`, or a small body the `Always` gates refused |
| `noinline` | `inline_hint == Never` | `hir_analyses::dispatch::inline_decision` — a body `branch_outline` split out of its caller, or one declared `@heat(cold)` or `@inline(never)` (`HirFunction::is_kept_out_of_line`) |
| `cold` | a function declared `@heat(cold)`, or one whose every path leaves by `throw` (a syntactic test with no transitive closure); never the entry point | `hir_analyses::effects::cold_fn` (`HirProgram::cold_functions`), gated by `is_program_entry` in `with_cold` |
| `noreturn` | a runtime helper on `abi::never_returns`, or LLVM's inference on a body whose every path leaves without returning (value-returning included) | `axle_common::abi::runtime_fn::never_returns`; never stripped — a fact about the body |
| `nounwind` | every function | the polling exception model: a throw returns, and a native `extern "C"` aborts on panic — no function unwinds |
| `willreturn` | not stamped on a user declaration — LLVM infers it. Runtime-catalogue rows (`__axle_llc_bytes` among them) and allocator declarations carry it | a trap ends a path without returning, which `willreturn` makes undefined (see below) |
| `mustprogress` | `termination.must_progress` **and** the function may write memory | `hir_analyses::effects::termination`; withheld from a read-only function, where LLVM reads it as `willreturn` (see below) |
| `memory(...)` | `purity.memory_effect` (any variant that maps to a spec) | `hir_analyses::effects::purity` |
| `nofree` | `purity.no_free` | `hir_analyses::effects::purity` (+ the call-graph `hir_analyses::effects::nofree`) |
| `nosync` | `purity.no_sync` | `hir_analyses::effects::purity` |
| `"probe-stack"="inline-asm"` | every **defined** function, on a target whose task stacks grow on a fault — stamped on the finished module, not by the plan | `Target::probes_its_own_stack` — a target fact, not a sema one |
| `uwtable` | every **defined** function, on every target — stamped on the finished module, not by the plan | a policy fact of the back end (a walkable stack); no sema input |
| `fastcc` | `read::function::call_convention(f)` is `CallConvention::Fast` (sema's `hir_analyses::abi::call_convention`) **and** the body has internal linkage (`with_call_conv`) | `optimization/attrs/call_conv.rs` (`decl_conv`, `is_fastcc_eligible`); every direct call site reads the same predicate |
| `"target-cpu"`, `"target-features"` | the build options name them; absent at `-O0` (`with_target`) | `functions/declare.rs`, from `cg.opts` |

### What a size-derived `Always` earns

A size-derived `Always` is an estimate, so the attribute depends on where the
body is built (`optimization/attrs/inline_hint.rs::earned`):

| Build | Body | Attribute | Why |
|---|---|---|---|
| `-O0` | any `Always` | `alwaysinline` | no pass runs, so the forced attribute is inert |
| `-O1` and up | an authored `@inline(always)` | `alwaysinline` | a demand, not an estimate |
| `-O1` and up | size-derived, in one module | `inlinehint` | the cost model runs and keeps its say |
| `-O1` and up | size-derived, replicated, expanded size within `INLINE_HINT_STMT_THRESHOLD` | `inlinehint` | the model already folds it; forcing would multiply it at every site |
| `-O1` and up | size-derived, replicated, expanded size past that tier | `alwaysinline` | a unit's cost model would otherwise decide what a whole-program build folds |

The replicated case is why a split build keeps the shape sema stamped
([`codegen-units.md`](../binary/codegen-units.md)).

`mustprogress` is withheld in the termination step of `functions/declare.rs`:
it is set only when `termination.must_progress` holds **and** the function
writes memory (`!info.memory_effect.writes_nothing()`).

The IR-text guard
`axle_cli/tests/integration/trap_survives_readonly_ir.rs` pins the outcome.

## `probe-stack` and `uwtable` on the finished module

Both attributes are stamped on the finished module, never at declaration.
The declaration plan does not carry them.

### `probe-stack`

A task's stack is a reservation whose next page down is a guard. On unix the
runtime's fault handler grows it one fault at a time. A frame larger than a
page that moves the stack pointer past the guard in one step writes into
whatever is mapped below, another task's stack, with no fault at all.

The probe walks the frame down a page at a time, so the first touch below the
committed top is the guard's. Windows needs nothing: its targets call
`__chkstk` for every frame larger than a page, the same walk.

Why not at declaration: a task's first frame is a synthesised thunk, and the
folded stdlib bodies were compiled for the host. Neither goes through the plan.

- `post_link::stamp_stack_probes` is the one stamping point.
- It stamps every definition for the effective target, with the value
  `inline-asm` (`LL_PROBE_STACK_INLINE_ASM`).
- In `prepare_user_module` it runs after the fold, the prune and `globaldce`,
  before the pass pipeline.
- In `compile_hir_to_bitcode` it runs for the `--emit bitcode` artefact and
  the stdlib blob, which never reach `prepare_user_module`.
- A declaration stays bare, and a function that already carries the attribute
  is left as it is.

### `uwtable`

`post_link::stamp_unwind_tables` stamps every definition of every target, as
clang and Rust do. The table lets a stack walk step through an Axle frame: a
crash dump naming the calls that led there, and a C++ exception unwinding
across an `extern "C"` boundary into Axle code.

It is idempotent, for the same reason as the probe: synthesised thunks and
folded blob bodies never met the declaration plan.

### The `memory(...)` attribute

`.with_purity` projects the sema `MemoryEffect` onto LLVM's **typed**
`memory(...)` attribute via `memory_effect::memory_effect_spec`, which maps the
sema effect onto the LLVM kernel's `MemoryEffectSpec` and files it as a field of the
plan — so it lands through `apply_fn_plan` like everything else rather than
through a stamping call of its own. The single-bit `readnone` /
`readonly` / `writeonly` fn-level enums are rejected by the LLVM
verifier from version 16 onwards, so they are never emitted.

The packed value mirrors LLVM's `MemoryEffects::toIntValue`: four locations,
each a 2-bit access kind at bit `2 * loc`.

| Location | Bits | Meaning |
|---|---|---|
| `argmem` | 0–1 | memory reached through pointer arguments |
| `inaccessiblemem` | 2–3 | runtime-internal state, thread-locals |
| `errnomem` | 4–5 | `errno` |
| `other` | 6–7 | globals, module state, captured pointers |

Access kind: `0` NoAccess, `1` Read, `2` Write, `3` ReadWrite.

A native libm declaration whose only effect is the `errno` write (`sin`, `pow`,
`exp`, …) is stamped `memory(none)` by sema's native purity whitelist, so the
plan files the spec and LLVM's own `memory(errnomem: write)` inference does not
apply: two calls on the same operands merge. The call emitted is unchanged.

`Unknown` maps to no spec and attaches nothing, since LLVM's implicit default
is full read-write everywhere. `InaccessibleMem` is not the default: it attaches
`inaccessiblemem: readwrite` and claims no access to the other three locations.

## Invariants re-asserted on the finished module

Two facts hold whatever a derivation produced, and LLVM's own `default<O…>`
pipeline is the last stage that can contradict either — the function-attribute
inference derives attributes from a body's control flow, and on a Windows target
`WinEHPrepare` can attach a personality function to a body no Axle stage gave an
EH edge. `post_link::normalize_module_attrs` therefore runs at the end of `run_pipeline`, on the pipeline's
output, after the fold, and re-asserts them for every defined function.

`run_pipeline`
returns early when the level runs no IR pipeline (`-O0`), so the pass never runs there:

- **The program entry point is not `cold`.** `cold` sinks a function out of the
  hot text, and the entry point is where the program spends its time; a body
  the analysis classifies cold (it always throws) is still the entry point, so
  the declaration plan's `with_cold` refuses the attribute for `main` and this
  pass holds the same line against a re-derivation.
- **A body with no exception-handling pad carries no personality.** Axle's
  exception model is **polling** (a throw stashes a thread-local and the caller
  polls `axle_has_exception`), so no stage emits an `invoke` or a `landingpad`
  and the personality LLVM may attach is **vestigial** — nothing consumes it,
  and it only forces unwind tables and can inhibit transformations. The pass
  clears it on a pad-less body and keeps it on a body that does hold a pad
  (`invoke` / `landingpad` / `catchswitch` / `catchpad` / `cleanuppad` /
  `catchret` / `cleanupret` / `resume`), so a future strict-LLVM-EH edge would
  survive. Declarations are skipped: a body-less attribute describes another
  module's definition.

**`noreturn` is never stripped — not from a value-returning body, not from
`main`.** The attribute says "this call does not come back", a fact about the
**body**: a `fn f() : i32` whose every path throws or exits through a
never-returning call carries a true `noreturn` however non-void its declared
type, and LLVM's inference is right to add it. Stripping it would cost every
caller the knowledge that the call ends control flow — a pessimisation, not a
correction. The declared return type says nothing about whether a call returns;
only the body does. `main` is the same fact: Axle lowers every valued `main`
return to `call __axle_exit(v); unreachable`, so no `ret i32` survives and the
inferred `noreturn` describes the IR emitted — the only wrong attribute there
is `cold`.

The declaration plan and this pass hold the same three facts from the two ends
they are reachable from — the plan before the pipeline, where a derivation
would set them, and the pass after it, where LLVM's inference would.

## Why attach

LLVM reads these to:
- **Inline** more aggressively (`alwaysinline` / `inlinehint`), or never
  (`noinline`)
- **Hoist** calls out of loops (`memory(none)` + `nounwind`, with the
  `willreturn` LLVM infers)
- **DCE** calls whose result isn't used (`memory(none)` / `memory(read)` + no side-effects)
- **Optimise scheduling** (`cold` block placement — always-throwing paths sunk off the hot path)

`willreturn` is the one LLVM infers rather than reads. `termination.will_return`
proves every path *ends*, and a path may end in a trap — a bounds, refcount or
allocation check calling a `noreturn` abort. Under `willreturn` reaching that
abort is undefined, so LLVM deletes the check and the access runs out of bounds
(`arrays/index_i64_min_on_a_dynamic_array_traps.axle` at `-O2`).

The abort
entry points carry no `willreturn`, so LLVM's own inference grants it exactly
to the functions that reach none.

Two sources do stamp `willreturn`: the runtime catalogue
(`optimization/attrs/runtime_attrs/catalogue.rs`) on rows whose callee provably
returns, and `allocator_plan` on an allocator declaration.

`allocator_plan` (`axle_codegen_llvm_kernel/src/annotate/attr_plan.rs`) files `allocsize(0)`,
`noalias` on the return, `nounwind`, `nofree` and `willreturn`.
`apply_allocator_attrs` refuses a callee that does not return a pointer or whose
parameter 0 is not an integer, and `builtins/string_clone.rs` applies it to the
string-clone pool allocator. `allockind` and `alloc-family` are left to a caller
that knows its release path.

`mustprogress` reaches the same place by another road: on a function declared
`memory(read)` or `memory(none)`, LLVM takes `mustprogress` for `willreturn`
without looking at what the body calls.

The `memory` attribute is sema's claim
that nothing is written, and the abort on a guard's error path is not counted in
it, so the pair let LLVM delete a call whose result was dead and the trap with
it (the same sample at `-O2`, when its callee is left unfolded into the
caller). A function that writes no memory therefore carries no `mustprogress`;
the cost is the attribute on pure and read-only bodies, nothing on a body that
writes.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `willreturn` as a stamped attribute on a user declaration | Deliberately never stamped there; LLVM infers it from the absence of reachable traps. Stamping it needs every abort entry point proven trap-free | `TerminationInfo::will_return` is the callee gate only; no codegen path reads it as `willreturn` |
| `probe-stack` on synthesised `spawn` / `join` thunks | Covered by a hand-built module test (`post_link` tests) only. No source-level sample checks the attribute on the bodies the compiler synthesises | A `compile_pass` sample emitted with `--emit=llvm` for a Linux target, each `define` line checked for `"probe-stack"` |

## See also

- [`overview.md`](overview.md)
- [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) — may_throw / purity / termination
- [`../../sema/analyses/tail-call-inline.md`](../../sema/analyses/tail-call-inline.md) — inline_decision
- [`runtime-attrs.md`](runtime-attrs.md) — attrs for runtime fns specifically
