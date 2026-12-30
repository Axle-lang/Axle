# Effects — what a call writes in its caller's memory

**What.** One graded summary per function of what a call to it may write in its
caller's memory, stamped as `HirFunction::writes_when_called`.

**Why.** Several readers ask "may this callee change what I hold": codegen's load
caches (`preserves_caller_locals`), the relational field barrier and the
loop-bounds hoist. Three separate derivations would drift: one admitting a scalar
field store beside one refusing every store disagree on the same callee.

**How to read it.** The lattice first, then how a summary is built, then which
reader reads which level.

| Step | File | Entry point |
|---|---|---|
| The derivation | `crates/2-sema/axle_sema_facts/src/call/writes.rs` | `summarise` |
| The stamp (two rows) | `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/callee_writes.rs` | `before_dispatch`, `after_dispatch` |
| The order | `crates/2-sema/axle_sema_passes/src/hir_analyses/schedule.rs` | `callee_writes`, `callee_writes_final` |

Index: [`../effects.md`](../effects.md). Sibling pages: [purity](purity.md), [stable callees](stable-callees.md), [may-throw](may-throw.md).

## The lattice

`axle_hir_core::verdict::CalleeWrites`, three heights joined by `CalleeWrites::join`:

| Level | Means | Reader that survives it |
|---|---|---|
| `Nothing` | stores nothing outside its own frame, releases nothing | every reader |
| `ScalarStores { slots }` | stores only scalars, into these field slots of class objects and into elements of array-typed places; frees, reallocates and re-points nothing | the hoist, with the slots filed as the region's writes |
| `Anything` | anything, and the default of a function nobody summarised | none |

`Nothing` is the join's identity, slot sets union, `Anything` absorbs. The slots are a `BTreeSet<FieldSlot>`, so a summary renders in a stable order.

## How a summary is built

`axle_sema_facts::call::writes::summarise(program, traits)` returns one summary per function, indexed by position in `program.functions`:

1. A function `purity` proves to write nothing and free nothing (`PurityInfo::writes_nothing_and_frees_nothing`) is **pinned** to `Nothing`: seeded so, and it receives nothing from its callees. The summary never answers below what purity already proved.
2. Every other function is seeded explicitly, because the engine's bottom is `Nothing` and an unseeded node would read as writing nothing:

   | The function | Seed |
   |---|---|
   | not a source body (native, a machine, template, unreached) | `Anything` |
   | `uses_arena` (the reset at exit is a free) | `Anything` |
   | a call site the graph could not resolve | `Anything` |
   | otherwise | what its own body reaches (below) |

3. The seeds flow from each callee to its callers along `axle_sema_facts::call::from_hir::build`'s graph (`EverySite`), joined at every node: `axle_sema_kernel::dataflow::propagate_joined`, the engine `may_throw` rides. Node positions throughout, never `FunctionId`.

What one body reaches by itself:

| Construct | Level |
|---|---|
| a release statement, `super(...)`, `synchronized` (`HirStmtKind::side_effect`) | `Anything` |
| a constructor call, a task-runtime node, a release node (`NodeEffect`, read off each expression) | `Anything` |
| a builtin that writes caller memory, a side-effecting vector builtin, a `Constructor` target | `Anything` |
| a trait call whose rows do not all carry the slot (or no rows are held) | `Anything` |
| any other call | nothing here: the graph edge carries the callee's summary |
| a store, by `HirExprKind::store_shape` | own local: nothing; a parameter: nothing unless it is passed by address; scalar into a class field: that slot; scalar into an array element: no slot; anything else: `Anything` |
| a bulk fill, copy or move of scalar elements into an array | no slot |
| a `malloc` that supersedes a buffer (a `realloc`) | `Anything` |
| reads, `&x`, arithmetic, an allocation that runs no constructor | nothing |

A store through a pointer — a `Deref`, or a field or element on a raw pointer — is `Anything`: it can address any byte, an array header included. A whole-value store into a parameter passed by address (`ParamPassing::ByAddress`) writes the caller's struct, so it is `Anything` too.

## Where it is stored, and when

The summary is about one function, so the function holds it:

- field: `HirFunction::writes_when_called`;
- single writer: `hir_analyses::effects::callee_writes`, through
  `HirFunction::set_writes_when_called`;
- not serialised: a summary is proved against one compilation's bodies, as
  `escapes` is.

Two rows of the analyses table, one writer module, the shape `may_throw` and
`may_throw_post_fault` take. Each overwrites every function:

| Row | After | Trait calls | Why there |
|---|---|---|---|
| `callee_writes` | `purity`, `arena_usage`, `nofree`, `template_body` (its `requires`); the row sits after `realloc_idiom` | unknown (`TraitPolicy::Opaque`) | the pin needs `purity` and `nofree`; the dispatch rows are not whole until `trait_box_synth` |
| `callee_writes_final` | `trait_box_synth`, `field_inline` | every body the rows can run (`TraitPolicy::Expand`) | immediately before `loop_bounds_hoist`, on the bodies it reads |

Both rows are `PassTier::Optimise` and flip no `analyses_run` bit. An unstamped
function reads `Anything`, which is every reader's conservative answer.

The rows sit after `call_effects`, not before it. The pin needs `purity`, which
runs after `call_effects`, so the first `call_effects` run sees every function at
`Anything`.

A call graph that cannot be built leaves every function at `Anything`. It files the
refusal in the decision journal (`CalleeWrites`, declined `CallGraphNotBuilt`), so
the fallback is not read as an unrun row.

Guard beside the unit tests: `crates/2-sema/axle_sema/tests/callee_writes_agreement.rs`
holds the purity floor over the corpus — a function purity proves to write and
free nothing is summarised `Nothing` — with two floors (one `Nothing` purity does
not prove, one `ScalarStores`).

## Who reads which level

| Reader | `Nothing` | `ScalarStores { slots }` | `Anything` |
|---|---|---|---|
| relational field barrier (`WriteFacts::proves_no_write`) | the barrier lifts | kept: a scalar store may be the field the relation reads | kept |
| relational size effect of an unhanded call (`TrackedBinding::unhanded`) | the size is kept | kept unless a stored slot can reach the size field | not kept |
| loop-bounds hoist (`StableCallees::of`), on a callee that returns and lets nothing out | admitted, no slot | admitted, the slots filed with the region's writes | refused |
| `preserves_caller_locals` (`CallEffectPass`), on a callee whose mask lets nothing out | a `Function` or resolved `Method` keeps the caches, pointer arguments included | a `Function` keeps them only when every argument is a by-value scalar | same as `ScalarStores`; a `Method` is refused |
| `caller_buffers` (`CallEffectPass`), on a callee whose mask lets nothing out | `Stay` | `Stay`: no buffer moves, so codegen keeps the cached buffer pointers | `MayMove` |

Each reader lifts a snapshot of the field before it walks bodies mutably:

| Reader | Snapshot |
|---|---|
| relational pass | a `HashSet<FunctionId>` of the functions summarised `Nothing` (`RelationalInputs::writes_nothing`) |
| `call_effects` | the same set (`CallEffectPass::writes_nothing`), and `CallEffectPass::moves_no_buffer` for the ones at most `ScalarStores` |
| loop-bounds hoist (`loop_bounds_hoist`, which requires `callee_writes_final`) | a `StableCallees` table of the slots |

## What it does not answer

Whether the call **returns**. A recursion that stores nothing is `Nothing`; `termination`'s `will_return` and `may_throw` are the control half, and a reader that needs the call to come back asks them of the callee it calls.

## Which way it errs

Toward `Anything`. A store the walk cannot bound, a call it cannot follow and a statement that frees or runs hidden code raise the summary to the top, which costs a reader an optimisation. A summary one step too low lets a reader keep a cached load, a bounds relation or a hoisted precheck across a call that changed what it rests on. A call graph that fails to build is the same refusal: no summary is returned, and the caller reads every function as `Anything`.

Guards: the unit tests of `axle_sema_facts::call::writes` (`writes_tests.rs`) — one refusal per unbounded store, one per seed shape, the pin, the trait policies, and a front-end loop that writes only locals beside its storing twin.

## See also

- [`purity.md`](purity.md): the stricter, branch-free proof the summary is floored by.
- [`stable-callees.md`](stable-callees.md): the hoist's call gate.
- [`may-throw.md`](may-throw.md): the other `propagate_joined` summary over the same call graph.
- [`../../../overview/kernels/dataflow.md`](../../../overview/kernels/dataflow.md): the engine.
