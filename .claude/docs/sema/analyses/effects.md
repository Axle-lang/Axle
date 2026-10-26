# Effects — may_throw + purity + termination

Three analyses computing function effects. Results are stamped on
`HirProgram` (most as maps keyed by `FunctionId`) and consumed by
codegen to attach LLVM attributes.

**What.** Each function gets an effect summary: which exception classes can leave it
(`may_throw`), what memory it touches (`purity`), and whether its loops and calls
provably return (`termination`). A small cold-path summary (`cold_fn`) sits beside them.

**Why.** Codegen emits a post-call failure poll only where a call may raise, and LLVM
attributes (`memory(...)`, `willreturn`, `mustprogress`) are only sound when sema has
proven them. A wrong "no effect" deletes a poll or a loop; a wrong "effect" only costs speed.
The conservative direction is therefore fixed per analysis, and each one says which way it errs.

**How.** One body walk per function collects a seed and the static callees; a kernel
fixpoint then propagates the summary over the call graph.

```text
HIR bodies ──walk──▶ seed + callees ──fixpoint (inverse call graph)──▶ stamp
                                                              │
                 may_throw ─▶ escapes mask ─▶ codegen poll     │
                 purity    ─▶ MemoryEffect ─▶ memory(...)      │
                 termination ─▶ will_return / must_progress ───┘
```

## `hir_analyses/effects/may_throw.rs`

Computes, for each `HirFunction`, **which** exception classes can leave it —
a set, not a flag: `HirFunction::escapes`, an [`axle_hir::ErrorMask`] over the
program's dense ranks (`HirProgram::errors`, numbered by `error_numbering`
before this pass). The engine is `axle_sema_kernel::dataflow::propagate_joined`
over the sites that let an exception **out** of a body (`CallSites::tainting`,
one body walk per function): a resolved site the `catch` clauses around it do
not cover, plus the covered sites of a callee that raises beyond its
declaration. A `try` that handles the whole `!` set of the call it wraps leaves
its caller clean, which is what keeps a `try`-wrapping helper from forcing a
poll through its entire caller chain. A class the program cannot name — a
`Thread.join` re-stash, an `await`, a site the resolver could not reach — is
the mask's `unnamed` bit rather than a rank. The pass runs again after
`fault_lower` (`may_throw_post_fault`, followed by `call_effects_post_fault`),
so a function that lost its last throw site stops being polled; the second run
only shrinks the set.

Two older carriers survive beside the mask and are written in the same loop, so
they cannot disagree: `HirProgram::may_throw: HashSet<FunctionId>` (read
through `HirProgram::may_throw_for`) and the per-node `HirFunction.may_throw:
bool` (written by `HirFunction::set_may_throw`; the program set by
`HirProgram::set_may_throw_table`). Both are the mask's shadow — `!escapes.is_empty()` — and a test pins the
equality on a real program, which is what lets either be retired.

Which body a call site enters is not resolved here. It comes from
`axle_hir_facts::call` — the one resolution six passes read — which
classifies each site as a `CallEdge` and, crucially, **reports** a miss instead
of judging one. This pass then applies its own policy to that classification,
and the policy is stated at the arm rather than implied by the resolution: an
unknown callee taints, because the taint only ever adds a poll while assuming
non-throwing drops one and lets an exception cross the call unhandled. Two
facts the edge carries invert that reading, each with its reason at the arm: a
stdlib handle class' synthesised `_new` declaring no `throws`, and a call
through a value of the **C ABI** — a bare code address has no thread-local to
leave a pending exception in, and no coercion crosses the two ABIs (the one
cast pair is `ptr ↔ thin fn`), so an FFI table accessor does not mark its whole
caller chain throwing.

A `new Foo(args)` lowers to an allocation expression (`HeapAlloc` /
`StackAlloc` / `SharedAlloc` / `ArenaAlloc`), never a
`HirCallTarget::Constructor`, so the shared resolution recovers a call edge to
`Foo`'s constructor from the allocation node (by `ctor_of`).
Without that edge a function whose only throwing site is a constructor
invocation would stay out of the set, the caller would skip its
post-call poll, and the constructor's exception would be swallowed. A
stdlib handle class' missing `ctor_of` (its synthesised `_new`) is not a
taint while that `_new` declares no `throws`; a genuine unresolved ctor stays
conservative.

A `super(args)` is the third constructor call shape, and the only one that is
a **statement** (`HirStmtKind::SuperCall`): the default descent visits its
arguments and nothing else, so an expression-only scan never sees the base
constructor it runs. The shared graph reads the edge off the `base_ctor` the
statement carries, resolved once at lowering. Without it a derived constructor
whose only throwing site is `super(...)` into a `! E` base ctor stays out of
the set, and every `new Derived()` skips its poll while the base ctor's
exception crosses it unseen. The edge is the same one `nofree` and the
`alwaysinline` cycle search read, so the omission costs more than a poll.

A `HirCallTarget::Import` or `Indirect` target taints the calling
function **conservatively** (`may_throw = true`): an import is an unresolved
cross-module callee, and Axle has no points-to analysis over function values —
a lambda or function value called through `Indirect` included — so the
concrete throws-behaviour is unknown here. Assuming it non-throwing would let the caller
skip its post-call unwind poll and swallow an exception, so the unknown cases
err toward tainting.

A `HirCallTarget::TraitMethod` is **not** among them. The set of bodies such a
call can reach is closed: codegen emits a `switch` over exactly the
`trait_dispatch_rows` entries for that trait, keyed on the receiver's
`__type_id`, whose default arm aborts — a receiver outside the set runs no body
at all. The scanner therefore inserts every row's `FunctionId` as an ordinary
call edge, and the fixpoint joins them. Tainting instead would mark every
function containing a virtual call as throwing, and its callers with it. The
rows are not filled at this pass's position in the schedule, so it derives its
own copy from the same pure `trait_dispatch_rows::build_table`, through `build_by_trait` — one
copy of the resolution, so the two cannot disagree about which bodies are reachable.

> **Unverified:** the codegen side of this claim (a `switch` on `__type_id` whose
> default arm aborts) was not traced; only the sema side, `may_throw.rs` and
> `trait_dispatch_rows.rs`, was read.

The sharpest illustration of why the classification reports rather than
decides is the stdlib handle ctor. `HashMap` / `File` register their
constructor as the synthesised FFI `_new()` under the mangled symbol, so the
class misses the `ctor_of` index by construction and the edge comes back
`CallEdge::UnresolvedCtor { stdlib_handle: true, handle_ctor_throws }`.
`may_throw` trusts it exactly as far as the declared error set goes: the edge
carries the emptiness of the synthesised ctor's `throws` (read off the class's
`handle_ctor` fact), so a `throws`-free `_new` is exempt — tainting it would
force a dead exception poll on every `new HashMap()` caller — and a `_new`
declaring `throws` taints like any other throwing constructor. That second
case is unreachable from the shipped library, and by a gate rather than by
reading: `axle_stdlib/build.rs` refuses a handle class (any `extern "C" fn
m(self, …)`, non-exception) whose `constructor` carries a `!` clause, naming
this poll as the reason. `hir_analyses/effects/nofree.rs` distrusts the
**same edge**: trusting a handle `_new` to be free-free would stamp its caller
`nofree` on an unverified property of foreign code, and LLVM could then hoist a
load across a free. One edge, two opposite answers, each named at its arm —
which is exactly what a shared resolution that decided for both would have made
impossible.

**Shape.** One body walk per function collects both the seed predicate (`throws T`
/ a direct throw / an `await` or `timeout` — the consumed handle re-raises its
body's exception — / a launch, which raises when the platform refuses it / an
unresolved method or ctor) and its statically known
callees; the fixpoint then propagates over the *inverse* call graph through
`axle_sema_kernel::dataflow::propagate`, so each function id enters the worklist
at most once and no body is re-walked — `O(N + E)` in the function and call-edge
counts, not quadratic in call-graph depth. Builtins, runtime calls, lambdas and
imports are added conservatively: they go through call paths that never reach
`lower_llvm_call`, so they gate no poll.

Both halves of the seed read the body's own `catch` frames. The **call** half
answers it through `HirProgram::caught_here` — a site written inside a `try` whose clauses
catch everything its callee can leave seeds nothing — and the **`throw`** half
through the same frames, from the same walk: a `throw` no enclosing clause
answers is the only one that seeds. So the mask is what can *leave* the body,
never what it mentions, and a `try` the body writes around its own raise costs
it nothing at the signatures that carry the failure
(`read::function::fail_shape`).

A verb whose call **re-raises an exception its producer captured** seeds
without an edge, from the callee's own registration. `Thread.join` waits for the
thread body, then re-stashes onto the joining thread whatever that body threw.
The declared `!` set cannot carry it — it names only `IllegalStateException`,
`join`'s own refusal, while the class the body chose is unknown to the joining
site, exactly as it is to an `await` — so that set says nothing about the
body's raise, and reading it as the whole answer is what would drop the poll
after `t.join()` the day the declaration changed. The fact is
`HirProgram::reraises_captured_exception`, a set of
`FunctionId`s populated where the verb is synthesised
(`hir_builder::stdlib_class::native_fn`, the one place holding both the class and
the method name) and keyed on `naming::{THREAD_TYPE_NAME, THREAD_JOIN_METHOD}`.
Seeding the **callee** is what carries the taint to an intermediary
`fn helper() { t.join(); }`; a per-call-site fact would leave the helper's own
callers believing it cannot throw.

**Who reads it, and what each turns it into.** The set is not only codegen's
poll: `hir_analyses::memory::ctor_init` reads it as `ctor_inits_all` — a
constructor that can unwind keeps its pre-construction zero-fill, one that
cannot drops it — and `hir_passes::branch_outline` (`&& !f.may_throw`) and
`licm`'s hoist gate both refuse a call that may raise. A rule that adds or
removes a member therefore moves a `memset` and two optimisation opportunities
in the same step as the poll, which is why the seeding rule above is stated
here rather than only at the reader a change is aimed at. `licm` and
`branch_outline` run before phase 3 and need the verdict then, so each takes its
own snapshot through this same `compute`; the phase-3 table recomputes it on the final HIR, superseding
that snapshot for every reader below.

Codegen reads it twice: it skips the post-call failure check when
`may_throw == false` (zero hot-path cost), and it gives a function that can leave
a failure the signature that carries it
([`../../errors/failure-transport.md`](../../errors/failure-transport.md)). It does
**not** decide `nounwind`:
"may throw" is a language fact and "may unwind" an ABI one, and no Axle function
unwinds — a throw stashes a thread-local and returns — so every function carries
`nounwind` ([`../../codegen/optimization/attrs-fn.md`](../../codegen/optimization/attrs-fn.md)).

### What reaches each `try` — `HirTryCatchStmt::rethrow`

`call_effects` (`hir_analyses/effects/call_effects.rs`) walks every body with
the `catch` frames the cursor sits inside, to classify each call site. The same
descent answers a second question for each `try`: *can a class reach its
dispatch chain that none of its clauses covers?* Every construct that can raise
belongs to the innermost open `try` — a `throw` (its rank, or the unnamed escape
when it names no numbered class), a call (the callee's mask), the constructor an
allocation or a `super(...)` runs, and `await` / `spawn` (unnamed). When the
`try` closes, whatever its clauses do not cover is passed to the next one out, and
`rethrow` is `Never` exactly when nothing is left. A handler body and a `finally`
are walked after the frame is popped, so what they raise goes to the `try`
outside, as it does at run time.

The classification names every `HirStmtKind` and `HirExprKind` variant (no
wildcard), so a new construct has to state what it can raise.

The mistake is asymmetric. A `try` wrongly stamped `Never` sends a class no
clause names into the last handler, which then reads an object of another class
as its own; one wrongly stamped `Possible` keeps a tail that never runs. So the
default is `Possible`, an unnamed escape is never covered (a clause cannot be
shown to name a class nobody named), and the verdict is recomputed by
`call_effects_post_fault` against the final masks. Codegen reads it in
`exceptions::dispatch::emit_dispatch_chain`; see
[`../../codegen/lowering/exceptions.md`](../../codegen/lowering/exceptions.md).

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
allocates, throws, or branches via `if`/loop/`switch`/`try`/`defer` falls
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

## Stable callees of a hoisted loop

`loop_bounds_hoist` (`crates/2-sema/axle_sema/src/hir_analyses/loops/loop_bounds_hoist/stable_callees.rs`)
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
| Stored on | `HirProgram::purity` | nowhere: derived inside the pass, read by the pass |

Nothing here reads a purity stamp it does not already trust, and nothing
writes one, so every LLVM attribute derived from `purity` is exactly as sound
as before. The verdict is a pure function of the final `HirProgram`, derived at
the top of `loop_bounds_hoist::run`; it adds no HIR field, so the metadata
schema is untouched, and it is not a pass row, so it owes no `PassTier`.

### What a stable callee is

A function that is a source body (not native, not `async`, not a generic
template) and:

1. **always returns or traps** — `termination.will_return`. A callee that may
   never return would turn a program that hangs inside it into one that traps
   at the loop entry. `will_return` denies every loop and every call cycle, so
   a callee with a loop is refused and recursion is refused twice over.
2. **lets no exception out** — `may_throw` is false. An exception leaves the
   loop early; the accesses after the call in later iterations would not run,
   and a precheck that demanded them would trap on a program that recovers.
3. **does not use the arena** — its reset at exit is a free.
4. **passes the region scan** as a body: no `Free` / `Drop*` / `ReclaimSlot`,
   no release (`RefcountDec`, `ShareOwned`, …), no constructor, no `super(…)`,
   no `await` / `spawn`, no `synchronized`, no store through a pointer
   (`Deref` lvalue), no call to a target that names no single body
   (`TraitMethod`, `Indirect`, `Import`, `Constructor`), no builtin that writes
   caller memory, and no side-effecting vector builtin.
5. **stores only what `callee_stores` admits**:
   - to its own `Local` / `Param` — arguments pass by value, so rebinding one
     never reaches the caller's binding;
   - a **scalar** (`is_value_primitive`: integer, float, `bool`, `char`) into a
     field whose receiver is typed as a class object (the object, or an owning,
     shared or borrowed pointer to it) — a scalar is not an array pointer, so
     it cannot re-point an array or replace a struct that holds one;
   - a scalar into an element of an array-typed place — the element lies above
     the `[capacity | length]` header, and a pointer-typed or raw receiver is
     not an array-typed place;
   - and no `malloc` that **supersedes** a buffer: that is a `realloc` of a
     block the caller may still name, with no `Free` statement left to say so.
6. **calls only stable callees** — a *least* fixpoint (`grow_fixpoint`): a
   function joins once every callee it names has. A cycle never joins.

A callee whose purity stamp is already write-free and `no_free` is stable with
nothing to report (the stamp is stricter than clauses 2–6, and the classifier
admits no loop, branch into unclassified code or recursion, which is clause 1).

### Why the length cannot move

An array's length lives in the header below its first element, and its address
in the slot (local, parameter or field) that holds it. A stable callee cannot
reach either:

- **free / realloc** — clauses 3 and 4 refuse every teardown statement, release
  expression, `realloc` supersession and arena reset; clause 6 carries the
  refusal up the call graph.
- **re-pointing** — a store to an array-valued slot is a non-scalar store
  (clause 5); a store to a binding is the callee's own.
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
| `termination` or `may_throw` not run: nothing is stable | the same | `may_throw` is a mandatory row; an empty `termination` table costs only the hoist |
| a callee stores a non-scalar | a swapped buffer | a lost hoist for stores of structs and strings |

### What it does not do

An abort in the callee and the precheck's trap are both fatal; which fires
first can change, as it already can for the loop's own prior element stores.
The hoist never turns a program that returns into one that traps, nor the
reverse. Callees that loop (`will_return` is false for any loop) stay refused;
a counted-loop proof for callees is a separate piece of work.

Guards: the unit tests of `stable_callees` and `callee_stores` (one refusal per
unsound shape above, each red without its guard),
`crates/2-sema/axle_sema/src/tests/loop_hoist_purity.rs` (front-end programs,
each refusal beside a twin that hoists), the sample pair
`tests/samples/compile_pass/optimize/loop_hoist_callee_stores.axle` /
`tests/samples/compile_pass/optimize/loop_hoist_method_call_writes_keeps_guard.axle`
and `crates/6-tools/axle_cli/tests/integration/loop_hoist_method_call_ir.rs`.

## `hir_analyses/effects/termination/`

A **whole-program** analysis — a caller returns only if its callees do —
split into the driver + call-graph fixpoint (`compute.rs`) and the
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

A target is classified by whether a **body** is reachable for it, not merely
by whether it resolves. A user function is proven only when the fixpoint proves
it. A body-less leaf — an `extern "C"` declaration, a `Builtin` /
`VectorBuiltin` intrinsic — is assumed to return: both are leaves the compiler
ships and controls, and denying them would forfeit `willreturn` on essentially
every function in a real program while closing no reachable hazard. An unknown
target — a vtable slot, a function pointer, a cross-module import, or a class
with no registered constructor — could reach any body at all and denies both
proofs.

Two families of call edge are inserted by sema/codegen rather than written as a
`Call` node, and both are gated:

- a **constructor edge** — `new Foo()` lowers to an allocation expression and
  `super(...)` to a statement, both running a real ctor body. The allocation's
  `Foo::__ctor` is resolved through the shared `axle_hir_facts::call`
  resolution and the base ctor is read off the `base_ctor` the statement
  carries; both are fed to the fixpoint like any callee, so a program that only
  *allocates* keeps its proof instead of forfeiting it to a phantom opaque
  edge;
- a **destructor edge** — `StackDtor` / `DropOwnedObject` / a `FreeArray` (or
  `ReclaimSlot`) `DtorThenFree` element walk / a `DropEnumPayload` owning-object
  field each emit a direct `<class>::__dtor(ptr)` call to a user-authored body.
  They resolve against `termination/call_edges.rs`'s class → dtor index — this
  pass' alone, since no other analysis gates on a dtor edge — and are fed to the
  fixpoint the same way.

The dtor router is **not** compiler-exhaustive, and says so at its own site: a
new teardown `HirStmtKind` emitting a `__dtor` will not break the build and its
edge would escape the gate. The dual guard is the conservative default
everywhere else — an unresolved edge denies the proof — so the failure mode of
a missed edge is a lost `willreturn`, except for that one spinning-dtor corner.

Stored on `HirProgram::termination: HashMap<FunctionId, TerminationInfo>`.
Codegen attaches `mustprogress` (from `must_progress`) to a function that may
write memory; a bounded looping function that never returns still earns it. A
function that writes nothing never does — LLVM would read the pair as
`willreturn`. `will_return` is its callee gate
and never becomes `willreturn`: a proven path may end in a trap, which LLVM's
`willreturn` makes undefined (see
[`../../codegen/optimization/attrs-fn.md`](../../codegen/optimization/attrs-fn.md)).

LLVM uses `mustprogress` to delete a provably side-effect-free bounded
loop's redundant back-edge and to hoist loop-invariant work; a false
`mustprogress` on a genuinely infinite side-effect-free loop would let it
delete the loop entirely, which is why the counted proof is strict.

## `hir_analyses/effects/cold_fn.rs`

Computes two advisory layout facts.

**Function coldness** — whether a user function was declared `@heat(cold)`
(`HirFunction::heat`, set by the builder from the annotation), or its body
leaves via `throw` on **every** path (an error-reporting helper that never
returns normally).
Stored on `HirProgram::cold_functions: HashSet<FunctionId>`. The classifier
scans statements for the first guaranteed exit: a `throw` (cold), a
`return` / any non-throw divergence (not cold), or fall-through (not cold);
an `if`/`else` is cold only when both arms are. Computed with an **empty**
cold set (purely syntactic `throw`), so this half needs no fixpoint.
Codegen files the LLVM `cold` attribute into the declaration's attribute
plan (`functions/declare.rs`, `DeclaredAttrs::with_cold`).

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

`hir_codegen/functions/declare.rs`'s `DeclaredAttrs::with_purity` hands the sema-stamped
`MemoryEffect` to `memory_effect_spec` (`hir_codegen/optimization/attrs/memory_effect.rs`), which maps it onto the
L0 kernel's position-independent `MemoryEffectSpec` (or `None` for the
variants equal to LLVM's implicit default) and files it as a field of the
declaration's `FnAttrPlan`. `MemoryEffectSpec::pack` (`axle_codegen_kernel/src/attributes/effects.rs`) then encodes the
per-location access bits exactly like LLVM's `MemoryEffects::toIntValue`: each of
the four locations takes a two-bit access kind at bit `2 * loc`, as
`argmem | (inaccessible << 2) | (errno << 4) | (other << 6)`. Read in all four
slots is `memory(read)`. `apply_fn_plan` then
attaches a single typed `memory(...)` attribute (`axle_codegen_kernel/src/attr_plan.rs`):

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

## `hir_analyses/memory/returns_owned_string.rs`

Classifies which user functions transfer ownership of a freshly-built
`String` buffer to their caller, stamped as
`HirFunction::returns_owned_string`. Runs early in `SemaPipeline::run_recovering`
(before `materialize_temps` hoists such calls) as a
`axle_sema_kernel::dataflow::grow_fixpoint` over the candidate set: a
function joins once every return path hands back an owned buffer — a
native `String` shim, an already-classified function, or a `__string_clone` —
resolved through the shared `axle_hir_facts::ownership::strings` /
`ownership::retention::OwnershipFacts` (so a free function and a static
method are treated identically) — or a never-written `own : string`
parameter, whose buffer the caller transferred in and gets back.
`ffi_string_ownership` reads the same shared predicate, keeping "who
owns this string" in lock-step between the two passes.

The pass runs a **second time just after `string_acquire`**. That transform wraps
a returning view of a message in `__string_clone`, a fresh buffer no other name
owns; the clone is an owning producer, so the re-run marks the function
`returns_owned_string` and the caller's release decision sees a buffer it owns.
The first run is still what `string_acquire` itself consults.

## `hir_analyses/memory/ffi_string_ownership/`

Marks every `AxleString` value returned by a `#[axle_native]` shim (or by a
`returns_owned_string` user function) as owned-by-caller, stamped per binding
as `HirLocal::owns_ffi_string`. Codegen reads the flag off the local at the
binding's scope exit and emits `axle_string_free(ptr)` (ABI `symbol::STRING_FREE`)
so the Rust-side `Vec<u8>` buffer is released without the user typing the call.

Strings borrowed at the FFI surface (constant pointer, no `_owned` suffix on the
shim) are flagged `false` and skip the free.

The flag is withheld from any candidate whose buffer may outlive the release —
reassigned, returned, parked in a longer-lived location, or handed to a callee
that retains it. One exception, scoped to an `async fn`: a local handed to a
`throw`'s exception keeps the flag, because the coroutine frame owns the release
through its teardown descriptor (and clears the slot as the throw hands the
buffer on). In a synchronous body the exit sweep would free a buffer the caught
exception still reads, so the disqualifier stands there.

The analysis is the symmetric counterpart of the [`../../memory/runtime/destructors.md`](../../memory/runtime/destructors.md) pass: ownership decisions for the FFI surface are computed once here and consumed verbatim by codegen — no re-derivation at the call site.

### Which callee is trusted with a borrowed buffer

The flag survives a call only when the callee is known not to keep the pointer.
`facts.rs` answers that per kind of callee: a builtin by the `BUILTINS` effect
table, a callee with **no body** by its declared signature, and a callee **with**
a body by walking it (`axle_hir_facts::ownership::param::capture::captured_params_with`). A carried stdlib
body is walked like any other — the distinction that keeps this sound is between
*walking* a body and *inferring from a stamp*: inferring "non-retaining" from the
absence of `ContainerMove::Consumes` would be a false proof, because only element
parameters are ever stamped, while a walk sees a `self.s = param` wherever it is
written. Skipping carried bodies instead left an empty row, which reads as
"retaining" for every parameter and leaked one buffer per call at every stdlib
accessor.

Which way it errs: a wrong "non-retaining" frees a pointer the callee still holds,
so every unproven case — a native shim declared `own`, an async callee, an
unresolvable target — stays retaining and leaks instead.

### What counts as escaping

`disqualify.rs` holds the withdrawal half: `mod.rs` proposes a candidate per
owning initialiser, and every rule that takes one back lives there.

A candidate is also dropped when its pointer reaches a longer-lived location: a
non-local lvalue, an aggregate initialiser, **or an allocation's constructor
arguments**. That last one is not an aggregate in the HIR — `StackAlloc` /
`HeapAlloc` / `SharedAlloc` / `ArenaAlloc` carry the ctor's `args`, and a
constructor exists to store them, so the object outlives the statement. Missing
it made `throw IllegalArgumentException("check: " + message)` free the
concatenation on the way out, and the handler read a released buffer.

### The signature-only case, and its one exception

For a callee with no body the *result* is classified by signature: an `is_native`
function returning `String` hands back a fresh malloc'd buffer. That is right for
a shim and wrong for a stdlib method whose Axle body was compiled into
`stdlib.bc` / `runtime.bc` and whose body returns a field of its receiver
uncopied: freeing the result frees the receiver's own field. The build that *did* see the body
stamps `HirFunctionExport::returns_borrowed_field`
(`axle_hir::query::borrowed_return`), `stdlib_class::native_fn` records it in
`HirProgram::stdlib_opaque_returns`, and `ownership::strings::native_string_fns`
excludes those ids. A member of that set is treated as no producer at all, so an
Axle-bodied method that really allocates its result leaks it rather than crashing.

That exclusion is only worth the number of places the predicate is written.
The producer question is two id sets read together, and a consumer that rebuilds
them inline gets one of them subtly wrong: `m.put(e.getMessage(), v)` then hands
the container the exception's own `message` field, which both free (exit 127,
silent on Windows). So the pair is `ownership::strings::OwnedStringProducers`,
built once, and there is no loose `filter` left to copy: `ffi_string_ownership`
and `hir_passes::string_acquire` both go through it.
Locked by `ownership::strings`' own unit pair and by
`compile_pass/ownership/map_takes_its_own_copy_of_a_borrowed_getter_result.axle`,
which aborts without the exclusion.

### `hir_passes/memory/materialize_temps` — the binding this pass needs

An owned buffer with no binding has nothing to flag. `materialize_temps` hoists
each nested `string` producer into `let __strtmpN = …`, descending every
**eagerly evaluated** operand — enumerated by `walk_hir_expr_mut`, with a
hand-written exhaustive `defers_evaluation` naming only the forms whose operands
may not run (short-circuit, `??`, ternary, match arms, lambda / async bodies). The
polarity matters: a whitelist of eager shapes that omits arithmetic leaves
`acc + j.toString().length` unbound, and so never freed. Two positions are
deliberately left in place — a statement's root value and an **assignment's
right-hand side**, both of which land in a place of their own; binding the latter
also erased the shape `ffi_string_ownership::array_elems` matches on. The pass
skips `carried_body` functions for the same reason `drop_insertion` does: a temp
minted there would be freed on top of the cleanup the carried body already
carries.

## See also

- [`tail-call-inline.md`](tail-call-inline.md) — inline_decision consumes purity
- [`shape.md`](shape.md) — other analyses
- [`../../codegen/optimization/attrs-fn.md`](../../codegen/optimization/attrs-fn.md) — attr emission

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `WriteOnly`, `ArgMemWrite`, `InaccessibleMem` in `MemoryEffect` | Reserved: the classifier never produces them | The write-through / escape walker in `purity.rs` |
| `InaccessibleMemRead`, `ArgAndInaccessibleMem` | Stamped codegen-side on runtime FFI declarations only | `optimization/attrs/runtime_attrs/catalogue.rs` |
| `HirProgram::may_throw` and `HirFunction::may_throw` | Kept beside `HirFunction::escapes` as shadows; a test pins equality | Retire both once every reader reads the mask |
| Stable-callee verdict for a callee with a counted loop | Refused: `will_return` denies every loop | A counted-loop termination proof feeding the `will_return` gate |
| Teardown `__dtor` edges in `termination` | The router is not compiler-exhaustive: a new teardown statement emitting a `__dtor` breaks no build and its edge escapes the gate | An exhaustive match in `termination/call_edges.rs` |
