# Effects — `purity` and memory effects

**What.** `purity` gives each function a `MemoryEffect` and two side-effect flags,
`no_free` and `no_sync`, stored on `HirProgram::purity`. Codegen turns the memory
effect into one LLVM `memory(...)` attribute (`functions/declare.rs`).

**Why.** LLVM may merge, reorder or hoist a call only when the attribute says it cannot observe or change the state involved. The classifier therefore claims a weaker effect whenever an access is not provably confined to the function's parameters, and never a stronger one.

**How to read it.** The first section classifies bodies, the native part answers
per libm symbol, and the codegen projection closes the page. **If unproven**, the
effect stays `Unknown` and no attribute is emitted.

```text
 body walk ──► memory effect ──► purity table ──► functions/declare.rs ──► memory(...)
 nofree    ──► no_free  ───────┘                       └─► nofree
```

| Step | File |
|---|---|
| classifier | `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/purity.rs` |
| `match` arms and patterns | `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/purity/patterns.rs` |
| composing callees | `crates/2-sema/axle_sema_passes/src/hir_analyses/shared/purity_compose.rs` |
| types | `crates/0-base/axle_hir_core/src/verdict/effects/summary.rs` |

Index: [`../effects.md`](../effects.md). Sibling pages: [may-throw](may-throw.md), [stable callees](stable-callees.md), [termination](termination.md).

## `hir_analyses/effects/purity.rs`

Computes a per-function **memory effect** summary plus side-effect
flags. Stored on `HirProgram::purity: HashMap<FunctionId, PurityInfo>`.

`purity/patterns.rs` is a subordinate module of the same classifier: it holds
the arms and patterns of a `match`. The `if`, ternary and early-return walk is
in `purity.rs` itself.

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

The classifier walks a body (variable declarations, expression statements,
`Return`, `if` chains, scalar `match`) over the effect-free expression whitelist
and maps it to one of three refined effects. Anything that assigns, calls,
allocates, throws, loops, or reaches `try` / `defer` / a block falls back to
`Unknown`, with three exceptions.

### Exception 1: a branching body is walked path by path

- An `if` / `else if` chain folds its condition, `then` block and `else` arm into
  the same flags, so the verdict is the coarsest effect any path has.
- `if (i < 0) { return buf[0]; } return buf[i] * 0.5 + buf[i + 1] * 0.5;` over a
  parameter `buf` reaches `ArgMemRead`. One store, unsummarised call or loop on any path taints
  the function.
- A `match` folds its scrutinee, each guard and each arm. A pattern is admitted
  only when testing it reads no memory (`_`, a binding, an integer / bool / char /
  `null` literal, an integer range, an or-pattern of those). A string,
  constant-equality, struct or variant pattern taints.

What keeps this sound with no fixed point over control flow:

- no loop is admitted and a call composes only through a callee that
  already has a summary, so a recursive body is never classified and
  every classified path ends;
- a local is bound once and never reassigned (an assignment is a write),
  so no path-sensitive value has to be tracked;
- a block in statement or expression position stays `Unknown`: an
  `unsafe` region lowers to one, and the walk cannot tell it from a
  plain block;
- the bounds trap of an element read is the one a flat body already
  accepts, and a read-only function carries no `mustprogress`, so the
  optimiser cannot delete the trap behind an unused result
  (`purity_early_return_keeps_trap` runs it with the result used).

Guard: `tests/samples/compile_pass/optimize/purity_early_return_merges_calls.axle`
and `purity_early_return_keeps_trap.axle`.

### Exception 2: a direct call to a reading callee is composed

A **direct call** (`HirCallTarget::Function`) to a callee whose summary reads at
most is composed (`purity_compose`):

1. the call is taken out of the expression;
2. the callee's effect is folded in (a callee that reads is charged as a read
   outside the caller's parameters, since its arguments are not necessarily the
   caller's);
3. its arguments are classified on their own.

The table is iterated to its fixed point from "nothing is known", so `top` calling
only a `memory(none)` `mid` reaches `memory(none)`, and a call cycle is never
classified.

### Exception 3: a value-position `if`

It lowers to `HirExprKind::Ternary`, which is on neither `is_pure_arith_leaf`'s
nor `is_read_only_expr`'s whitelist. So the walker intercepts the node, visits
`cond` / `then_expr` / `else_expr`, and folds the coarsest effect across them.

- `return x < 0 ? -x : x;` reaches `None`.
- A branch reading a field through a pointer parameter reaches `ArgMemRead`.
- A ternary or a `match` nested as an operand of `ArithBinary` / `Unary` / other
  combinators still falls to `Unknown`: those predicates' recursion does not know
  it.

### Native libm declarations

A **native** (`@link(symbol = …)`) declaration has no body to walk, so
`native_purity` answers **per symbol**, and only for libm. Two families reach
`None` (stamped together with `no_free` and `no_sync`):

| Family | Symbols | Why it is pure |
|---|---|---|
| Faithful ops the compiler lowers to an `@llvm` intrinsic | `sqrt`, `fabs`, `floor`, `ceil`, `trunc`, `floorf`, `ceilf` | one-to-one IEEE operations with no side effect |
| `axle_common::abi::libm_symbol::ERRNO_ONLY` | `sin`, `cos`, `tan`, `exp`, `log`, `pow`, `cbrt`, … | the only side effect is the `errno` write of a domain or range error |

**Why the second family may claim `None`.** The claim rests on a fact about the
language, not about libm:

- Axle exposes no `errno`, and nothing it compiles reads one.
- The runtime reads `errno` only inside the function that made the failing
  system call, never across a math call.

**What the stamp buys.** Without it, LLVM infers `memory(errnomem: write)` for
these names from its library-function table. That blocks two optimisations:

- merging two calls on the same operands;
- hoisting a call out of a loop.

**Consequences.**

- A caller whose body only calls such a symbol composes to `None` through
  `purity_compose`, so `x.sin()` is `memory(none)` as well.
- The emitted call is unchanged. The intrinsic redirect stays limited to the
  first family.
- A program that binds `__errno_location` itself and reads it after a math call
  sees an unspecified value.

### The three refined effects

- `None` — purely arithmetic over locals + params + literals + `self`,
  and scalar global uses (`HirExpr::is_pure_arith_leaf`); touches no
  memory. A global carries its value as the `HirConstValue` sema stamped
  on the `HirGlobal`, and codegen materialises that constant inline rather
  than loading storage, so reading one is the literal it stands for —
  which is how a fixed-point kernel spells its scale factors. A string
  global is the one exception: it stands where a string literal would, and
  stays outside the leaf set with it (`ReadOnly` below).
  A struct parameter passed by address — a `mut` one or a read-only one
  (`ParamPassing::is_through_pointer`), and every `T[N]` parameter, is the
  other exception (`HirParameter::arrives_as_an_address`): a bare use
  of it is a load through the caller's storage, so a body the walk calls
  pure is raised from `None` to `ArgMemRead` when it holds one. Comparing two
  texts is a leaf too, and reads the characters: it is never `None`
  (`HirExpr::is_arith_reading_no_text`).
- `ArgMemRead` — reads memory, but **every** access lands in the storage one of
  the function's own pointer parameters (`self` included) points at
  (`HirExpr::is_arg_mem_read_expr`); see
  [below](#argument-memory-ends-at-the-first-pointer). A body that takes a parameter through a
  pointer is `ArgMemRead` even when the walk observed no read, because a bare
  use of that parameter is a leaf the walk cannot tell from a register read; the
  journal words the claim "reads only through its pointer parameters, and takes
  at least one parameter through a pointer". A read rooted at a `Local` (which
  could alias a global / capture), a `Global`, or a string literal is
  *not* argmem, so the classifier keeps it out of this class rather
  than claim it falsely — a false `argmem` lets LLVM reorder past a
  global read it cannot see (a miscompile).
- `ReadOnly` — reads memory (`HirExpr::is_read_only_expr`) but at least
  one access is rooted outside the parameter set, or behind a pointer the
  arguments hold; never writes / calls
  / allocates / throws. A cast is a value conversion and reads through,
  except the one that can abort (`CastKind::is_trapping` —
  `CheckedIntNarrowing` calls `axle_panic_narrow`): read-only over it
  would let LLVM delete the trap whose result is unused.

`WriteOnly` / `ArgMemWrite` remain reserved for the deeper write-through /
escape walker. `InaccessibleMem`, `InaccessibleMemRead` and
`ArgAndInaccessibleMem` are not produced by this classifier: they are the
runtime-registrar shapes stamped codegen-side on runtime FFI declarations
(`optimization/attrs/runtime_attrs/catalogue.rs`), carried on the same `MemoryEffect`
enum.

### Argument memory ends at the first pointer

LLVM's `argmem` is the memory reached through a pointer *computed from* an argument. A
pointer *loaded* from that memory leads out of it:

```text
  fn f(m : Mid)            m ──► ┌ Mid ───────┐        ┌ Leaf ─┐
                                 │ t : (1, 2) │        │ v = 3 │
                                 │ leaf ──────┼──────► └───────┘
                                 └────────────┘
                                  argument memory       other memory
```

| Read | Lands in | Claim |
|---|---|---|
| `m.v`, `xs[i]`, `*p` | the argument | `argmem: read` |
| `m.t.0`, `m.grid[i]`, `grid[i][j]` with a `T[N]` row | a value laid out in the argument | `argmem: read` |
| `m.leaf.v`, `xs[i].v`, `(*p).v`, `rows[i][j]` with a `T[]` row | behind a pointer the argument holds | `read` |
| `a == b` on two text parameters | the characters each points at | `argmem: read` |
| `a.s == b.s` | behind a pointer the argument holds | `read` |

Claiming `argmem` for the third row deletes the store that fills `Leaf.v` ahead of the call:
nothing else reads it before the object is released, and the callee said it does not.

A step is followed only through a value whose type alone says it is laid out in its holder
(`HirType::is_inline_aggregate`). A nested `struct` is laid out there too, but its type is
not told from a class without the program: it takes the weaker claim.

## Codegen projection

`axle_codegen_lowering/src/functions/declare.rs`'s `DeclaredAttrs::with_purity` hands the sema-stamped
`MemoryEffect` to `memory_effect_spec` (`axle_codegen_lowering/src/optimization/attrs/memory_effect.rs`), which maps it onto the
kernel's position-independent `MemoryEffectSpec` (or `None` for the
variants equal to LLVM's implicit default) and files it as a field of the
declaration's `FnAttrPlan`. `MemoryEffectSpec::pack` (`axle_codegen_llvm_kernel/src/annotate/attributes/effects.rs`) then encodes the
per-location access bits exactly like LLVM's `MemoryEffects::toIntValue`: each of
the four locations takes a two-bit access kind at bit `2 * loc`, as
`argmem | (inaccessible << 2) | (errno << 4) | (other << 6)`. Read in all four
slots is `memory(read)`. `apply_fn_plan` then
attaches a single typed `memory(...)` attribute (`axle_codegen_llvm_kernel/src/annotate/attr_plan.rs`):

| Variant | LLVM attribute |
|---|---|
| `None` | `memory(none)` |
| `ReadOnly` | `memory(read)` |
| `WriteOnly` | `memory(write)` |
| `ArgMemRead` | `memory(argmem: read)` |
| `ArgMemWrite` | `memory(argmem: write)` |
| `InaccessibleMemRead` | `memory(inaccessiblemem: read)` |
| `ArgAndInaccessibleMem` | `memory(argmem: readwrite, inaccessiblemem: readwrite)` |
| `InaccessibleMem` | `memory(inaccessiblemem: readwrite)` |
| `Unknown` | none (LLVM treats absent attr as full r/w) |

The `argmem`-scoped forms are the sharper claim — LLVM may assume the
function touches no global / captured / heap-rooted state — so sema
only emits them when every access is provably parameter-rooted.

## The journal: what a function was proven, or lacked

`purity` and `nofree` file to [the decision journal](../decision-journal.md), so a
function left at `Unknown` or without `nofree` says which premise it lacked. The
verdict is one value that the stamp and the line both read, so they cannot
disagree.

**`purity`** (`crates/2-sema/axle_sema_passes/src/hir_analyses/effects/purity/finding.rs`
and `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/purity/journal.rs`) files one
`MemoryEffect` line per user body, at the end of the fixed point, and one per native
declaration.

| Verdict | Filed as |
|---|---|
| `memory(none)`, `memory(argmem: read)`, `memory(read)` | applied: `BodyTouchesNoMemory`, `BodyReadsOnlyThroughParameters`, `BodyReadsOtherMemory`; the detail also says whether `nofree` and `nosync` were claimed or withheld |
| a whitelisted libm native | applied: `NativeLibmHasNoMemoryEffect` |
| a loop, `break` or `continue` | declined: `BodyHoldsLoop` |
| a `throw`, `try` or `defer` | declined: `BodyMayUnwind` |
| a free, a destructor or a teardown statement | declined: `BodyReleasesStorage` |
| a `synchronized` region | declined: `BodySynchronizes` |
| a nested block, nested item or `super(...)` call | declined: `BodyHoldsOpaqueStatement` |
| an assignment, an increment or an array fill, copy or move | declined: `BodyWritesMemory` |
| a call with no summary to compose | declined: `CalleeHasNoSummary`; the detail names `fn#N` for a direct call |
| any other expression outside the whitelist | declined: `ExpressionNotEffectFree`, filed under the expression's node |
| a string, constant, struct or variant pattern | declined: `PatternReadsMemory` |
| a native outside the libm whitelist | declined: `NativeNotWhitelisted` |

The first premise a body lacks is the one filed, in walk order. A function no run
can reach holds no body and files nothing.

**`nofree`** (`crates/2-sema/axle_sema_passes/src/hir_analyses/effects/nofree/verdict.rs`
and `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/nofree/journal.rs`) files one
`NoFree` line per user function that holds a body, from the seeds of the taint and the
nodes it reached.

| Verdict | Filed as |
|---|---|
| nothing the function runs frees | applied: `NoPathFrees` |
| an arena reset at every exit | declined: `BodyResetsArena` |
| a teardown statement or a refcount release | declined: `BodyReleasesStorage` |
| a `spawn`, `await` or coroutine creation | declined: `BodyRunsOpaqueCode` |
| a call site that resolves to no callee | declined: `CalleeTargetUnresolved` |
| a callee the taint came through | declined: `CalleeMayFree`, naming the direct callee `fn#N` |
| the call graph refused an edge | one program-wide line, declined: `CallGraphNotBuilt` |

A native declaration is never a `NoFree` candidate: its `purity` line carries its
verdict, and a caller of one that is not proven free-free is filed as reaching it.

Guards: the `test_journal_*` tests in
`crates/2-sema/axle_sema_passes/src/hir_analyses/effects/purity/journal_tests.rs` and
`crates/2-sema/axle_sema_passes/src/hir_analyses/effects/nofree/journal_tests.rs`, among them
`test_journal_stamps_are_unchanged_by_recording` in each.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `WriteOnly`, `ArgMemWrite` in `MemoryEffect` | Reserved: the classifier never produces them | The write-through / escape walker in `purity.rs` |
| `InaccessibleMem`, `InaccessibleMemRead`, `ArgAndInaccessibleMem` | Not produced by the sema classifier; already stamped codegen-side on runtime declarations | `crates/3-codegen/axle_codegen_lowering/src/optimization/attrs/runtime_attrs/catalogue.rs` (no sema stamp exists) |

## See also

- [`may-throw.md`](may-throw.md): the exception side of the same walk.
- [`termination.md`](termination.md): the `mustprogress` side of the same attribute set.
- [`../tail-call-inline.md`](../tail-call-inline.md): the call hints, which read `may_throw` rather than purity.
- [`../../../codegen/optimization/attrs-fn.md`](../../../codegen/optimization/attrs-fn.md): attribute emission.
