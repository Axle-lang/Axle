# Effects — `purity` and memory effects

`purity` gives each function a `MemoryEffect` and two side-effect flags, `no_free` and `no_sync`. Codegen turns the memory effect into one LLVM `memory(...)` attribute.

**Why.** LLVM may merge, reorder or hoist a call only when the attribute says it cannot observe or change the state involved. The classifier therefore claims a weaker effect whenever an access is not provably confined to the function's parameters, and never a stronger one.

**How to read it.** The verdict is stored on `HirProgram::purity`. The first section classifies bodies; the native section answers per libm symbol; the codegen projection closes the page.

Index: [`../effects.md`](../effects.md). Sibling pages: [may-throw](may-throw.md), [stable callees](stable-callees.md), [termination](termination.md).

## `hir_analyses/effects/purity.rs`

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
allocates, throws, or branches via `if`/loop/`match`/`try`/`defer` falls
back to `Unknown` — with two exceptions.

A **direct call** (`HirCallTarget::Function`) to a callee whose summary reads
at most is composed rather than refused (`purity_compose`): the call is taken
out of the expression, the callee's effect is folded in — a callee that reads
is charged as a read outside the caller's parameters, since its arguments are
not necessarily the caller's — and its arguments are classified on their own.
The table is iterated to its fixed point from "nothing is known", so `top`
calling only a `memory(none)` `mid` reaches `memory(none)` itself, and a call
cycle is never classified.

A **value-position `if`** is the second. It lowers to `HirExprKind::Ternary` (a condition plus two equal-typed branches), which
is on neither `is_pure_arith_leaf`'s nor `is_read_only_expr`'s whitelist;
rather than let that default every ternary body to `Unknown`, the walker
intercepts the node itself and visits `cond` / `then_expr` / `else_expr`
each through itself, folding the coarsest effect across the three exactly
as it folds one across a sequence of statements. `return x < 0 ? -x : x;`
— arithmetic in every branch — reaches `None`; a branch reading a field
through a pointer parameter reaches `ArgMemRead`
instead of the two of them defaulting to `Unknown` together for the sole
reason that the value was chosen by a condition rather than bound by a
statement. The interception does not reach a ternary nested as an operand
of `ArithBinary` / `Unary` / other combinators — that shape still falls to
`Unknown`, since those predicates' own recursion does not know this shape
either — and a `match` expression is a wider shape (an arbitrary arm
count, patterns that may bind) left classified `Unknown` for the same
reason those combinators are.

**Native libm declarations.**

A **native** (`@link(symbol = …)`) declaration has no body to walk, so
`native_purity` answers **per symbol**, and only for libm. Two families reach
`None` (stamped together with `no_free` and `no_sync`):

| Family | Symbols | Why it is pure |
|---|---|---|
| Faithful ops the compiler lowers to an `@llvm` intrinsic | `sqrt`, `fabs`, `floor`, `ceil`, `trunc` | one-to-one IEEE operations with no side effect |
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
  sees an unspecified value, as C does under `-fno-math-errno`.

- `None` — purely arithmetic over locals + params + literals + `self`,
  and scalar global uses (`HirExpr::is_pure_arith_leaf`); touches no
  memory. A global carries its value as the `HirConstValue` sema stamped
  on the `HirGlobal`, and codegen materialises that constant inline rather
  than loading storage, so reading one is the literal it stands for —
  which is how a fixed-point kernel spells its scale factors. A string
  global is the one exception: it stands where a string literal would, and
  stays outside the leaf set with it (`ReadOnly` below).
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
  / allocates / throws. A cast is a value conversion and reads through,
  except the one that can abort (`CastKind::is_trapping` —
  `CheckedIntNarrowing` calls `axle_panic_narrow`): read-only over it
  would let LLVM delete the trap whose result is unused.

`WriteOnly` / `ArgMemWrite` / `InaccessibleMem` remain reserved for the
deeper write-through / escape walker. `InaccessibleMemRead` and
`ArgAndInaccessibleMem` are not produced by this classifier: they are the
runtime-registrar shapes stamped codegen-side on runtime FFI declarations
(`optimization/attrs/runtime_attrs/catalogue.rs`), carried on the same `MemoryEffect`
enum.

## Codegen projection

`axle_codegen_lowering/src/functions/declare.rs`'s `DeclaredAttrs::with_purity` hands the sema-stamped
`MemoryEffect` to `memory_effect_spec` (`axle_codegen_lowering/src/optimization/attrs/memory_effect.rs`), which maps it onto the
L0 kernel's position-independent `MemoryEffectSpec` (or `None` for the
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
| `InaccessibleMem` / `Unknown` | none (LLVM treats absent attr as full r/w) |

The `argmem`-scoped forms are the sharper claim — LLVM may assume the
function touches no global / captured / heap-rooted state — so sema
only emits them when every access is provably parameter-rooted.

## See also

- [`may-throw.md`](may-throw.md): the exception side of the same walk.
- [`termination.md`](termination.md): the `mustprogress` side of the same attribute set.
- [`../tail-call-inline.md`](../tail-call-inline.md): `inline_decision` consumes purity.
- [`../../../codegen/optimization/attrs-fn.md`](../../../codegen/optimization/attrs-fn.md): attribute emission.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `WriteOnly`, `ArgMemWrite`, `InaccessibleMem` in `MemoryEffect` | Reserved: the classifier never produces them | The write-through / escape walker in `purity.rs` |
| `InaccessibleMemRead`, `ArgAndInaccessibleMem` | Not produced by the sema classifier; already stamped codegen-side on runtime declarations | `crates/3-codegen/axle_codegen_lowering/src/optimization/attrs/runtime_attrs/catalogue.rs` (no sema stamp exists) |
