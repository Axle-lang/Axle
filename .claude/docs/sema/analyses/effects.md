# Effects — may_throw + purity + termination

Three analyses computing function effects. Results are stamped on
`HirProgram` (most as maps keyed by `FunctionId`) and consumed by
codegen to attach LLVM attributes.

## `hir_analyses/may_throw.rs`

Computes for each `HirFunction` whether it **can** throw (directly or
via a transitive callee) via a worklist fixpoint over the call graph —
the direct throwers seed `axle_sema_kernel::dataflow::propagate`, which
taints along the inverse (caller) edges built in one body walk per
function. The canonical store is `HirProgram::may_throw: HashSet<FunctionId>`
(queried through `HirProgram::may_throw_for(id)`); the same result is
mirrored onto each `HirFunction.may_throw: bool` flag, kept strictly in
lockstep so a consumer can read either representation.

A `new Foo(args)` lowers to an allocation expression (`HeapAlloc` /
`StackAlloc` / `SharedAlloc` / `ArenaAlloc`), never a
`HirCallTarget::Constructor`, so the body scanner treats the allocation
as a call edge to `Foo`'s constructor (resolved through `ctor_of`).
Without that edge a function whose only throwing site is a constructor
invocation would stay out of the set, the caller would skip its
post-call poll, and the constructor's exception would be swallowed. A
stdlib handle class' missing `ctor_of` (its synthesised `throws`-free
`_new`) is not a taint; a genuine unresolved ctor stays conservative.

A `HirCallTarget::Lambda` or `Import` target taints the calling function
**conservatively** (`may_throw = true`): a lambda body is opaque to this
positional scan and an import is an unresolved cross-module callee, so the
concrete throws-behaviour is unknown here. Assuming it non-throwing would let
the caller skip its post-call unwind poll and swallow an exception, so the
unknown cases err toward tainting.

Codegen uses it to:
- Skip the `axle_has_exception()` post-call poll when `may_throw == false` (zero hot-path cost)
- Attach `nounwind` on the LLVM declaration when `may_throw == false`

## `hir_analyses/purity.rs`

Computes a per-function **memory effect** summary plus side-effect
flags. Stored on `HirProgram::purity: HashMap<FunctionId, PurityInfo>`.

```rust
pub enum MemoryEffect {
    None,            // memory(none)         — pure, no reads / writes
    ReadOnly,        // memory(read)         — only reads memory
    WriteOnly,       // memory(write)        — only writes memory
    ArgMemRead,      // memory(argmem: read) — reads only via parameters
    ArgMemWrite,     // memory(argmem: write)
    InaccessibleMem, // memory(inaccessiblemem: rw) — runtime / syscalls
    InaccessibleMemRead,   // memory(inaccessiblemem: read) — observes only runtime-private state
    ArgAndInaccessibleMem, // memory(argmem: rw, inaccessiblemem: rw) — args + runtime-private, no `other`
    Unknown,         // default — conservative full r/w
}

pub struct PurityInfo {
    pub memory_effect: MemoryEffect,
    pub no_free: bool,
    pub no_sync: bool,
}
```

The classifier walks a flat body (variable declarations + expression
statements + `Return`) over the effect-free expression whitelist and
maps it to one of three refined effects; anything that assigns, calls,
allocates, throws, or branches falls back to `Unknown`:

- `None` — purely arithmetic over locals + params + literals + `self`
  (`HirExpr::is_pure_arith_leaf`); touches no memory.
- `ArgMemRead` — reads memory, but **every** access is reached through
  the function's own pointer parameters (`self` included) —
  `p.field`, `p[i]`, `*p`, and projections thereof
  (`HirExpr::is_arg_mem_read_expr`). A read rooted at a `Local` (which
  could alias a global / capture), a `Global`, or a string literal is
  *not* argmem, so the classifier keeps it out of this class rather
  than claim it falsely — a false `argmem` lets LLVM reorder past a
  global read it cannot see (a miscompile).
- `ReadOnly` — reads memory (`HirExpr::is_read_only_expr`) but at least
  one access is rooted outside the parameter set; never writes / calls
  / allocates / throws.

`WriteOnly` / `ArgMemWrite` / `InaccessibleMem` remain reserved for the
deeper write-through / escape walker. `InaccessibleMemRead` and
`ArgAndInaccessibleMem` are not produced by this classifier: they are the
runtime-registrar shapes stamped codegen-side on runtime FFI declarations
(`optimization/attrs/runtime_attrs.rs`), carried on the same `MemoryEffect`
enum.

## `hir_analyses/termination/`

A **whole-program** analysis — a caller returns only if its callees do —
split into the driver + call-graph fixpoint (`mod.rs`) and the
counted-`for` proof (`counted_for.rs`). Stamps two facts on each
`TerminationInfo`:

- `will_return` — the function is proven to **terminate**: no loop
  (`while` / `do-while` / `for` / `for-of`) **and** every call it issues
  reaches a callee already proven to return.
- `must_progress` — every loop makes **forward progress**, which is
  sound even when `will_return` is false. It is set when no call appears
  inside a loop, every call reaches a proven-returning callee, and every
  loop in the body is a *proven-bounded counted `for`*: a loop-owned
  induction (`for (let i = init; …)`) stepped by exactly ±1 (`i++` /
  `i += 1` / `i = i + 1`, and the `--` mirror) toward a **loop-invariant**
  bound under a **strict** `<` / `>`. Strictness matters: `i <= n` with
  `n` at the type maximum would wrap past it and spin forever, so it is
  rejected — the same wrapping-integer hazard the value-range analyses
  guard against. A moving bound (rebound in the body) or an address-taken
  induction/bound is refused.

The loop classifier is an **exhaustive** `match` over `HirStmtKind`
(CONV-003 / CONV-028): a new statement variant breaks the build rather
than defaulting to "not a loop", which would leave `must_progress` true
and let LLVM delete a genuinely infinite loop.

### The callee gate

`will_return` is a *least* fixpoint over the direct-call graph: a
function enters the proven set only once all its callees are in it. A
purely local proof ("no loop, no *self*-call") is unsound in two shapes,
both of which the fixpoint closes:

- **mutual recursion** — `a() → b() → a()` is loop-free and self-call-free
  in each body, so a local proof stamps both; LLVM then deletes the
  recursion outright.
- **an acyclic call to a non-returning callee** — `a()` calls a `spin()`
  that loops forever. `a` is loop-free, so a local proof stamps it; the
  always-inliner then pulls `spin`'s loop into `a`, where the surviving
  `willreturn` deletes it and falls through to `unreachable`.

A call whose target does not resolve to a **user** function is opaque — a
native/FFI declaration, a vtable or indirect target, a builtin, or a
`new Foo()` constructor edge — and denies both proofs. This mirrors the
rule LLVM applies when inferring `willreturn` itself. Compiler-inserted
destructor edges are not modelled, so an infinite loop in a `__dtor`
would escape the gate.

Stored on `HirProgram::termination: HashMap<FunctionId, TerminationInfo>`.
Codegen attaches `willreturn` (from `will_return`) and `mustprogress`
(from `must_progress`) independently — a bounded looping function that
never returns still earns `mustprogress`.

LLVM uses `mustprogress` to delete a provably side-effect-free bounded
loop's redundant back-edge and to hoist loop-invariant work; a false
`mustprogress` on a genuinely infinite side-effect-free loop would let it
delete the loop entirely, which is why the counted proof is strict.

## `hir_analyses/cold_fn.rs`

Computes two advisory layout facts.

**Function coldness** — whether a user function's body leaves via `throw`
on **every** path (an error-reporting helper that never returns normally).
Stored on `HirProgram::cold_functions: HashSet<FunctionId>`. The classifier
scans statements for the first guaranteed exit: a `throw` (cold), a
`return` / any non-throw divergence (not cold), or fall-through (not cold);
an `if`/`else` is cold only when both arms are. Computed with an **empty**
cold set (purely syntactic `throw`), so this half needs no fixpoint.
Codegen attaches the LLVM `cold` attribute
(`functions/declare.rs::apply_cold_attr`).

**Per-`if` cold-arm hints** — for every user `if`, which single arm is
provably always-cold: it leaves via `throw`, **or** unconditionally calls
a `cold_functions` member (transitive coldness, including a branch whose
tail expression is a bare `fail(...)`), on every path. Stored on
`HirProgram::cold_if_arms: HashMap<HirNodeId, ColdArm>`, keyed by the
condition node, and read by codegen's `stmt::if_stmt` lowering to attach a
`!prof` `branch_weights` node (`BranchProfile::UserColdArm`). Computed
*after* the cold set is finished, so the transitive rule sees it. `Neither`
(both or no arm cold) stamps nothing.

Both stamps are advisory — a miss only forgoes a layout hint, never
affects correctness.

## Codegen projection

`functions/declare.rs::apply_purity_attrs` hands the sema-stamped
`MemoryEffect` to `attr::api::memory_effect_spec`, which maps it onto the
L0 kernel's position-independent `MemoryEffectSpec` (or `None` for the
variants equal to LLVM's implicit default). `MemoryEffectSpec::pack` then
encodes the per-location access bits exactly like LLVM's
`MemoryEffects::toIntValue` (`argmem | (inaccessible << 2) | (other << 4)`)
and `axle_codegen_kernel::apply_fn_memory_effect` attaches a single typed
`memory(...)` attribute:

| Variant | LLVM attribute |
|---|---|
| `None` | `memory(none)` |
| `ReadOnly` | `memory(read)` |
| `WriteOnly` | `memory(write)` |
| `ArgMemRead` | `memory(argmem: read)` |
| `ArgMemWrite` | `memory(argmem: write)` |
| `InaccessibleMemRead` | `memory(inaccessiblemem: read)` |
| `ArgAndInaccessibleMem` | `memory(argmem: readwrite, inaccessiblemem: readwrite)` |
| `InaccessibleMem` / `Unknown` | none (LLVM treats absent attr as full r/w) |

The `argmem`-scoped forms are the sharper claim — LLVM may assume the
function touches no global / captured / heap-rooted state — so sema
only emits them when every access is provably parameter-rooted.

## `hir_analyses/returns_owned_string.rs`

Classifies which user functions transfer ownership of a freshly-built
`String` buffer to their caller, stamped as
`HirFunction::returns_owned_string`. Runs early in `orchestrate::run`
(before `materialize_temps` hoists such calls) as a
`axle_sema_kernel::dataflow::grow_fixpoint` over the candidate set: a
function joins once every return path hands back an owned buffer — a
native `String` shim or an already-classified function, resolved
through the shared `hir_shared::string_facts` /
`ownership_facts::OwnershipFacts` (so a free function and a static
method are treated identically). `ffi_string_ownership` reads the same
shared predicate, keeping "who owns this string" in lock-step between
the two passes.

## `hir_analyses/ffi_string_ownership/`

Marks every `AxleString` value returned by a `#[axle_native]` shim (or by a `returns_owned_string` user function) as owned-by-caller, stamped per binding as `HirLocal::owns_ffi_string`. Codegen reads the flag off the local at the binding's scope exit and emits `axle_string_free(ptr)` (ABI `symbol::STRING_FREE`) so the Rust-side `Vec<u8>` buffer is released without the user typing the call. Strings borrowed at the FFI surface (constant pointer, no `_owned` suffix on the shim) are flagged `false` and skip the free.

The analysis is the symmetric counterpart of the [`memory/runtime/destructors.md`](../../memory/runtime/destructors.md) pass: ownership decisions for the FFI surface are computed once here and consumed verbatim by codegen — no re-derivation at the call site.

## See also

- [`tail-call-inline.md`](tail-call-inline.md) — inline_decision consumes purity
- [`shape.md`](shape.md) — other analyses
- [`../../codegen/optimization/attrs-fn.md`](../../codegen/optimization/attrs-fn.md) — attr emission
