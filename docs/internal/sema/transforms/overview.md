# Transforms — pre-check vs post-check

**What.** A **transform** is a sema pass that rewrites the HIR: it folds an
expression, inlines a call, hoists a statement, or narrows an access to a shape
later passes read more cheaply.

**Why.** Every transform is one row of a schedule table, and the table decides
where the row runs.

**How to read it.** This page is the router of the transforms: find your question
below, or follow the three tables in running order.

## Start from the question

| Question | Page |
|---|---|
| Where is a value released, and which statement? | [`drop-insertion.md`](drop-insertion.md) |
| Why is a temporary named `own$arg$N`? | [`own-arg-temps.md`](own-arg-temps.md), or [`launched_parts`](#launched_parts) in a `spawn` |
| Why does a tuple show up as a struct? | [`owning-tuples.md`](owning-tuples.md) |
| Why did an object land on the stack or arena? | [`escape-promote.md`](escape-promote.md) |
| Which storage class does a local get? | [`slot-class.md`](slot-class.md) |
| What does `inline_trivial` / `factory_inline` splice? | [`structural.md`](structural.md), [`factory-inline.md`](factory-inline.md) |
| Loops: hoisting, early exit, tail calls, prefetch | [`licm.md`](licm.md), [`monotonic-break.md`](monotonic-break.md), [`tail-call-tre.md`](tail-call-tre.md), [`gather-prefetch.md`](gather-prefetch.md) |
| Arithmetic folds, CSE, array loops, spreads | [`arithmetic-folds.md`](arithmetic-folds.md), [`cse.md`](cse.md), [`array-idioms.md`](array-idioms.md), [`array-spread-concat.md`](array-spread-concat.md) |
| State machines and launches | [`machine-lowering.md`](machine-lowering.md), [`machine-exceptions.md`](machine-exceptions.md), [`launch-checks.md`](launch-checks.md) |

## The two halves

The transforms are split into two halves around the blocking safety checks:

```text
  ProgramRun
  │
  ├─ pre-check transforms     narrow the value shapes the checks analyse
  ├─ blocking checks          ownership, flow, exceptions, ...  (diagnose what the user wrote)
  └─ post-check transforms    may surface shapes the checks never saw
```

**How it runs.** `hir_passes::transforms_schedule::{run_pre_check, run_post_check}`
are called on either side of the checks by `ProgramRun`. Each half is a
schedule table run by `axle_sema_kernel::pass::Pipeline`:

- the row order is the authored order, pinned by unit tests;
- the `requires` column holds the data dependencies between rows (`cse` after
  `licm`, `dce` after both, `slot_class` after `self_tail_call` and
  `auto_vectorize`, ...), validated by `Pipeline::try_new` in every build profile;
- each row's gate is a field of `TransformsToggle`, and presets are built by
  [`PipelineConfig`](../pipeline/config.md).

A test-only `run` (`hir_passes/config.rs`, `#[cfg(test)]`) runs both halves in
one call, for fixtures with no checks to interleave.

Module paths in the tables below are relative to
`crates/2-sema/axle_sema_passes/src/hir_passes/`, except a path that opens with
`hir_analyses/`, which is relative to `crates/2-sema/axle_sema_passes/src/`.

## Pre-check transforms (before safety walkers)

Every row here declares `PassTier::Lower`, and the declaration is a statement about position: `check_order` refuses an optional row ahead of a verifier, because a diagnostic that moved with the optimisation level could not be explained.

It is not always a statement about removability. The four canonicalisers (`const_fold`, `peephole`, `abs_idiom`, `array_idioms`) are gated by `Optimise` toggles, so the `-O0` floor skips them; what lets them sit upstream of a verifier is that skipping them moves no diagnostic, which `axle_sema/tests/transform_independence.rs` holds.

`param_passing`, `for_of_range_end`, `retention`, `result_alias`, `factory_inline`, `ctor_inline`, `escape_analyse` and `escape_promote` are `Lower` in both senses and stay on at the floor.

The LSP preset (`for_lsp` in `hir_passes/config.rs`), which keeps user expressions intact for the span index, also switches off `inline_trivial`, `ctor_inline`, `factory_inline`, `dce`, `peephole` and `strength_reduce`, among others (the list is in [`../pipeline/config.md`](../pipeline/config.md)).

| Order | Pass | Module | Role |
|---|---|---|---|
| 0 | `native_launch` | `concurrency/native_launch.rs` | `spawn` of a parking native becomes the call of its suspend form ([a spawned native](../../concurrency/machine-clone.md#a-spawned-native-is-its-suspend-form)). No toggle; **skipped by LSP** |
| 1 | `machine_clone` | `concurrency/machine_clone/` | Cuts a machine clone of each spawned function whose frame can be a machine. No toggle; **skipped by LSP** |
| 2 | `lent_arguments` | `concurrency/lent_arguments.rs` | **Stamps** who releases what each coroutine borrows ([who releases a moved-in argument](machine-frame-arguments.md#who-releases-a-moved-in-argument)). No toggle |
| 3 | `site_constructor` | `hir_analyses/dispatch/site_constructor.rs` | **Stamps** the constructor a compiler-built allocation site runs. No toggle |
| 4 | `returned_choice` | `memory/returned_choice.rs` | Gives each arm of a returned `?:` or `match` its own `return`. No toggle. See [`returned_choice`](#returned_choice) |
| 5 | `synth_destructors` | `hir_passes/memory/synth_destructors/` | Appends a field-freeing destructor for every class that owns fields and wrote none. No toggle |
| 6 | `bound_dispatch` | `dispatch/bound_dispatch.rs` | Retargets a trait call with one body to run to that body. No toggle |
| 7 | `param_keeps` | `memory/param_keeps.rs` | **Stamps** `HirParameter::body_keep`: what each function keeps of each argument, read off the bodies once for every later pass ([where the answer is stated](../../memory/ownership/call-retention.md#the-answer-is-read-once)). No toggle |
| 8 | `object_sharing` | `hir_analyses/memory/object_sharing/` | **Stamps** which classes may have an instance held by several owning places. No toggle |
| 9 | `crate_symbols` | `hir_analyses/abi/crate_symbols.rs` | **Stamps** the crate-qualified `link_symbol` of every dependency-crate function. Workspace builds only |
| 10 | `param_passing` | `dispatch/param_passing/` | **Stamps** `HirParameter::passing` and rewrites each argument bound to a `ByAddress` parameter into `&place`. Mandatory, on in the LSP preset. See [`param_passing`](#param_passing) |
| 11 | `for_of_range_end` | `loops/for_of_range_end.rs` | Binds the end of a range `for-of` to an immutable `$for_range_end` local when a second evaluation could answer differently. Mandatory, on in the LSP preset. See [`for_of_range_end`](#for_of_range_end) |
| 12 | `const_fold` | `numeric/const_fold.rs` | Fold pure literal arithmetic (`2 + 3` → `5`, `!true` → `false`). Declares the drop plan when a fold makes an allocation's count or fill constant |
| 13 | `peephole` | `numeric/peephole.rs` | Expression-level rewrites: `x + 0`, `x * 1`, `x == x`, and similar. **Skipped by LSP** |
| 14 | `abs_idiom` | `numeric/abs_idiom.rs` | Statement pair: `v = e % c; if v < 0 { v = -v; }` becomes one `abs(e % c)` call. Shares the `peephole` toggle. **Skipped by LSP** |
| 15 | `array_idioms` | `idioms/array_idioms/` | `for i { a[i] = c }` becomes `ArrayFill`; `for i { dst[i] = src[i] }` becomes `ArrayCopy`; `a[i + d] = a[i + s]` becomes `ArrayMove`. Shares the `peephole` toggle. **Skipped by LSP** |
| 16 | `retention` | `memory/retention.rs` | **Stamps** `HirFunction::receiver_retention`: whether each constructor keeps a copy of the object it builds. Before the two inliners, so escape analysis and the raising-constructor release read one verdict taken over the bodies as written. Rewrites nothing. See [`../analyses/lowering-stamps/allocation.md`](../analyses/lowering-stamps/allocation.md#retention) |
| 17 | `result_alias` | `memory/result_alias.rs` | **Stamps** `HirFunction::result_alias`: which argument each function's result names. Requires `retention`, whose constructor verdicts the returns-fresh proof reads; before the inliners for the same reason. Rewrites nothing. See [`../analyses/lowering-stamps/allocation.md`](../analyses/lowering-stamps/allocation.md#the-result-alias) |
| 18 | `factory_inline` | `dispatch/factory_inline/` | Splices a factory's returned allocation in at its `let x = f(args)` site, so `escape_promote` sees an allocation instead of a call it cannot look through. **Skipped by LSP** |
| 19 | `ctor_inline` | `dispatch/ctor_inline/` | Splices a synth-only-dtor owned container's constructor in at its `let p = new C(...)` site, so `escape_promote` can promote the owned children. **Skipped by LSP**. See [`ctor_inline`](#ctor_inline) |
| 20 | `returns_owned_string` | `hir_analyses/memory/returns_owned_string.rs` | **Stamps** `HirFunction::returns_owned_string`: which functions hand their caller a fresh `string` buffer. Rewrites nothing. No toggle. |
| 21 | `launched_parts` | `memory/launched_parts.rs` | Names the object an argument of a `spawn` is read out of. Runs with `escape_analyse`. See [`launched_parts`](#launched_parts) |
| 22 | `escape_analyse` | `memory/escape/` | **Stamps** `AllocEscape` on every allocation and closure, the verdict `drop_insertion` reads, and each launch's argument handover. Rewrites nothing; its row hook (`publish_escape_proof`) records through `HirProgram::record_escape_analysis_ran` that the stamp ran |
| 23 | `escape_promote` | `memory/escape/` | Marks non-escaping allocations as stack, and arena-promotes scope-only ones, including the inlined owned graph. See [`escape-promote.md`](escape-promote.md) |
| 24 | `upsert_idiom` | `idioms/upsert_idiom/` | A lookup and an insert on one key of one container become one probe and a hit / miss branch. No toggle. |
| 25 | `string_acquire` | `memory/string_acquire/` | Copies a `string` where its holder must own it and the source survives; hands a producer's buffer over bare. Requires the two rows above. No toggle. |
| 26 | `returns_owned_string_after_acquire` | `hir_analyses/memory/returns_owned_string.rs` | The `returns_owned_string` stamp, read again over the copies `string_acquire` added. No toggle. |
| 27 | `param_keeps_after_acquire` | `memory/param_keeps.rs` | The `param_keeps` stamp of each text, read again: a body that kept a text now keeps a copy of it. No toggle. |
| 28 | `materialize_temps` | `memory/materialize_temps.rs` | Binds each nested owned-`string` temporary to a `__strtmpN` local, so the cleanup rows have a name to free. No toggle. |

The `escape_analyse` / `escape_promote` split is deliberate. The stamp is the
fact `drop_insertion` needs, and it runs at every level. The promotion acts on
that fact and is a separate row. Written as one row, the fact existed only when
the optimisation ran.

See [`arithmetic-folds.md`](arithmetic-folds.md) for `const_fold`, `peephole`
and `abs_idiom` grouped, and [`array-idioms.md`](array-idioms.md) for the
memset / memcpy recognition.

### `returned_choice`

An exit releases every object it does not hand out. A `return` that picks between
two objects would be one exit with two answers, so the pass makes it two exits:

```text
 written                          read by every later row
 ┌───────────────────────┐        ┌─────────────────────────────┐
 │ return c ? a : b;     ├───────►│ if (c) { return a; }        │ ─► releases b
 └───────────────────────┘        │ else   { return b; }        │ ─► releases a
   one exit, and neither          └─────────────────────────────┘
   object can be released
```

| Returned value | What becomes of it |
|---|---|
| `c ? a : b`, a class, an array, a `string`, a `Shared<T>` | one `return` per arm |
| `c ? (d ? a : b) : e` | three `return`s: an arm that is a choice is split in turn |
| `match k { 0 => a, _ => b }` | one `return` per arm |
| an arm that never gives a value, `0 => exit(2)` | run as a statement: it leaves by itself |
| the last value of a function, with no `return` written | read as a returned one |
| `c ? 1 : 2`, or a `struct` of numbers | left whole: no exit owes anything for it (`HirProgram::names_no_storage`) |
| `match slot { Full(node) => node, … }` | left whole: the arm takes the payload out of its enum, and a `return` could not |
| `f(c ? a : b)`, `let p = c ? a : b;` | left whole: the choice is not what leaves |

It is the first row that shapes a return path, ahead of `synth_destructors`,
`result_alias` and the escape stamp, which read them.

### `launched_parts`

`spawn read((new Box(6)).cell)` lends the task a part of an object nobody names. The
escape stamp and `drop_insertion` decide from names, so the pass gives it one:

```text
 written                                 read by every later row
 ┌────────────────────────────────┐      ┌──────────────────────────────┐
 │ let t =                        ├─────►│ let box = new Box(6);        │
 │   spawn read((new Box(6)).cell)│      │ let t = spawn read(box.cell);│
 └────────────────────────────────┘      └──────────────────────────────┘
```

| Where the launch stands | Where the name goes |
|---|---|
| it is the first thing its statement runs: `let t = spawn …`, `return await spawn …`, `(await spawn …).n` | ahead of the statement |
| anywhere else: an arm, a side of `?:`, a loop condition, an operand | in a block that stands for the launch, so it is made only when the launch runs |
| anywhere else, and the awaited result may name an argument | nowhere: [`own_arg_temps`](own-arg-temps.md) names it around whoever reads the result |

| Argument | What is named |
|---|---|
| `made().cell`, `cells()[1]`, `handle().cell` | the result of the call |
| `(new Box(6)).inner()` | the `new`: the call only hands back a view of it |
| `new Cell(1)`, `make()` | nothing: the task takes the value whole |
| `b.cell` | nothing: `b` is its name |

An operand that acts ahead of the object is named first, so the operands keep their order.

The name carries `LocalRole::LaunchedOwner`. A named object whose task may outlive the
frame is refused (**E0769**), and the author is told to `await`. Here there is no name to
quote, so the program is accepted and the object is never released under its task:
`joined_tasks` stamps it `MayOutliveTheFrame`
([which exits release it](../../codegen/lowering/coroutine-await.md#which-exits-release-a-value-a-task-may-read)).

### `param_passing`

Three steps, in order (`stamp`, `lend`, `read_only`):

1. The stamp is read from the signature: a `mut` struct parameter is `ByAddress`.
2. Each argument of such a parameter is rewritten to `&argument`, the shape a
   struct `mut self` receiver has.
3. A wide struct parameter its body only reads becomes `ByReadOnlyAddress`. No
   call is rewritten: codegen passes the address of a copy made for the call, or
   the caller's own incoming storage where `read_only_forwarding` stamps it.

It is mandatory because the checks after it read the stamp and the lent address.
A call written by a later pass is not lent, so that pass refuses a by-address
parameter.

See [`../../memory/ownership/aggregates.md`](../../memory/ownership/aggregates.md).

### `for_of_range_end`

- The start is bound too, unless it is a literal.
- It is a pass and not a lowering rule, because the rule reads which bindings the
  whole function hands the address of.
- It runs after `param_passing`, whose lent `&place` arguments belong to that set.

See [`../checks/range-and-double-await.md`](../checks/range-and-double-await.md).

### `ctor_inline`

- `self` becomes the local receiver of the spliced body.
- A constructor that declares what it throws is spliced only into a container
  that does not escape: the call owns the release edge of one that does.

See [`escape-promote.md`](escape-promote.md).

## Interleaved with safety walkers

These are rows of the blocking-check schedule
(`pipeline/checks_schedule.rs`), not of the transform tables. They
are not `TransformsToggle` fields, so they run at every level and no caller
can disable one. Two are gated on the build: `shared_trait_call` and
`shared_trait_destroy` are skipped for the stdlib module.

| Pass | Module | Position | Role |
|---|---|---|---|
| `window_proof` | `hir_analyses/bounds/range/` | First row, before `window_contract` | Withdraws each store check of a bounded slot the interval interpreter shows to hold. |
| `payload_binder_move` | `memory/payload_binder_move.rs` | Before `ownership` | Stamps `HirLocal::binder_owns_payload` on a `match` payload binder handed to a new owner, and `payload_moved_out` on its enum scrutinee. See [`payload_binder_move`](#payload_binder_move) |
| `own_arg_temps` | `memory/own_arg_temps.rs` | After `ownership`, before `drop_insertion` | Binds an owned rvalue in **argument position** to a fresh local, so its release lands at the scope exit. Decides nothing about ownership. See [`own_arg_temps`](#own_arg_temps) |
| `rebound_shared_params` | `memory/rebound_shared_params.rs` | After `ownership`, before `param_rc_convention` | Moves a `Shared<T>` parameter the body stores into onto an entry binding (`var s = s;`). See [`rebound_shared_params`](#rebound_shared_params) |
| `param_rc_convention` | `memory/param_rc_convention.rs` | After `ownership`, before `refcount_balance` | Stamps the per-parameter `Shared<T>` calling convention (`Consumes` by default, `Borrows` where proven). `refcount_balance` reads it to skip the co-ownership `RefcountInc` of a `Borrows` slot. |
| `local_nullability` | `nullability/local_nullability.rs` | After `ownership`, before `refcount_balance` | Stamps `HirLocal::nullability`, so a local bound from a zeroed `Shared<T>` slot stays `MaybeNull`. It runs before `refcount_balance` and `drop_insertion`, whose inc and dec of one binding must carry the same null guard. See [`local-nullability.md`](local-nullability.md). |
| `refcount_balance` | `memory/refcount_balance.rs` | After `ownership::check`, before `drop_insertion` | Inserts `RefcountInc` at every alias site of a `HeapShared` binding. See [`refcount_balance`](#refcount_balance) |
| `shared_trait_call` | `dispatch/shared_trait_call.rs` | After `refcount_balance`, before `drop_insertion` | One dispatcher per `(trait, method)` replaces the per-site dispatch switch. Skipped for the stdlib module. |
| `drop_insertion` | `memory/drop_insertion/` | After `refcount_balance`, before `exception_check` | Per-scope cleanup statements at every exit edge, filed against the storage on a one-release ledger. See [`drop-insertion.md`](drop-insertion.md). |
| `shared_trait_destroy` | `dispatch/shared_trait_destroy.rs` | After `drop_insertion` | One release function per trait replaces the per-site teardown switch. Skipped for the stdlib module. |
| `return_widening` | `numeric/return_widening.rs` | After `return_type::check` | Widens narrow return expressions to the declared return type once it has been validated, and lifts a value returned into a tagged `T | null` (a payload or the `null` literal) into a `NullableWrap` cast — the boundary a generic body leaves open until it is instantiated. |

### `payload_binder_move`

The two stamps make the ownership check, `drop_insertion` and the match lowering
agree on one releaser.

See [`../analyses/lowering-stamps.md`](../analyses/lowering-stamps.md#a-match-payload-binder-that-owns-the-payload).

### `rebound_shared_params`

- Every read, store and closure capture is retargeted to the binding, so the
  alias increment, the displaced-count release and the scope-exit release a
  local gets reach it.
- The binding's copy is a capture, so `param_rc_convention` keeps the parameter
  `Consumes`.
- Native, machine, carried and unreached bodies are left alone.

See [`shared-refcount.md`](../../memory/tiers/shared-refcount.md#a-parameter-the-callee-stores-into).

### `refcount_balance`

| Site | Increment |
|---|---|
| `let q = p`, `q = p` | yes |
| A co-owning store into a field or element | yes |
| An `EnumCtor` payload, a struct literal field | yes |
| A `return` of a parameter or projection | yes |
| A returned local | no: it moves its own count |
| A plain call argument | no: it is a borrow |

Each increment pairs with the per-scope `RefcountDec` that `drop_insertion`
emits. Alias sites inside a value-position block are reached through
`visitor::rewrite_value_blocks`.

### `own_arg_temps`

The release machinery recognises sole ownership only in initialiser position, so
`sum(make(), 3)` released nothing where `let b = make(); sum(b, 3)` released once.

**Which arguments are named**

- A `new T(...)` argument, when its constructor only reads it
  (`OwnershipFacts::allocation_ctor_args`: the resolved constructor keeps nothing).
- A strong `Shared` handed to such a constructor, whatever the constructor does.
- What a named argument is itself built from: `new Outer(new Mid(new Tag()))`.
- The result of a call statement that discards an owning result (`make();`),
  named `own$discard$N`.

An argument a constructor parks or takes with `own` stays the object's.

**Where it lifts**

The owed arguments of every call in the evaluated-in-order part of a statement,
in evaluation order:

- an expression statement, a `let` initialiser, a `return` operand, an `if` condition;
- below those, the operands of arithmetic / comparison / bitwise operations,
  unary, cast, call arguments, and the always-run side of `&&`, `||`, `?:`.

An earlier acting scalar operand is moved into an `own$operand$N` local so the
lifted value runs after it.

**Where it names in place**

A value that must not move is replaced by a block that makes the names and yields
it: the sides and arms that may not run, a loop condition, an operand behind an
acting non-scalar, and the shapes whose operand order it does not model.

See [`own-arg-temps.md`](own-arg-temps.md).

## Post-check transforms (after safety walkers)

Post-check rows may surface new shapes, so they run only after the checks have
seen the user's program. Nothing verifies after this half, so each row's tier is
its own removability. Every row is `PassTier::Optimise` except
`self_tail_call`, which is `Lower`: without it a self-recursive tail call
exhausts the stack, so it runs at `-O0` too.

| Order | Pass | Module | Role |
|---|---|---|---|
| 0 | `inline_trivial` | `dispatch/inline_trivial/` | Replaces a call whose callee body is one `return <e>` with that expression, when `e` is a pure arithmetic leaf or a read-only struct build and every argument is pure. The later passes then see the substituted body. **Skipped by LSP** |
| 1 | `self_tail_call` | `loops/self_tail_call/` | Tail recursion becomes a `while(true)` loop. See [`tail-call-tre.md`](tail-call-tre.md). **Skipped by LSP** |
| 2 | `const_fold_cleanup` | `numeric/const_fold.rs` | The pre-check fold, run again: `inline_trivial` substitutes arguments verbatim, so it creates new `x + 0` and `2 + 3` shapes. |
| 3 | `peephole_cleanup` | `numeric/peephole.rs` | The pre-check peephole, run again, to fold the identities the inliner exposed. Runs before the `scalar_signedness` analysis. **Skipped by LSP** |
| 4 | `safe_field_narrow` | `nullability/safe_field_narrow.rs` | `obj?.field` becomes `obj.field` when the receiver's static type is a non-null pointer wrapper. The result type is kept. **Skipped by LSP** |
| 5 | `div_guard` | `crates/2-sema/axle_sema_passes/src/hir_analyses/arithmetic/div_guard.rs` | Stamps `DivGuard::ProvenPositiveDivisor` on a signed `Div` / `Mod` whose divisor the program states is positive. See [`div_guard`](#div_guard) |
| 6 | `gather_literal` | `idioms/gather_literal.rs` | A vector list whose lanes read one fixed-size buffer becomes `VectorOp::Gather`; each lane keeps its bounds guard. |
| 7 | `gather_addresses` | `idioms/gather_addresses.rs` | A vector list of raw-address reads becomes `VectorOp::GatherAddresses` |
| 8 | `licm` | `loops/licm/` | Hoists loop-invariant `let`s into the pre-header. See [`licm.md`](licm.md). **Skipped by LSP** |
| 9 | `cse` | `redundancy/cse/` | Folds a repeated pure-arithmetic subexpression into one temporary. See [`cse.md`](cse.md). **Skipped by LSP** |
| 10 | `dce` | `redundancy/dce.rs` | Drops unused `let` bindings and unreachable statements. **Skipped by LSP** |
| 11 | `branch_outline` | `branch_outline/` | Moves the heavy branch of a small function (a growth path's allocation and copy loop) into `<name>$tail`. `inline_decision` keeps that tail out of line, so each caller folds the test and not the loop. See [`branch-outline.md`](branch-outline.md). **Skipped by LSP** |
| 12 | `unzeroed_alloc` | `memory/unzeroed_alloc/` | Skips the zero-fill of `let arr = T[N]` and `let arr = new T[n]` when a following loop overwrites every element; codegen then uses `malloc` (or the uninitialised huge allocator). See [`structural.md`](structural.md). |
| 13 | `monotonic_break` | `loops/monotonic_break/` | Rewrites `for { if !flag { ... flag = true on cond ... } }` as `for { if flag break; ... }`, for a `for-of` and for a C-style `for` whose header owns its induction. See [`monotonic-break.md`](monotonic-break.md). |
| 14 | `auto_vectorize` | `loops/auto_vectorize/` | Affine element-wise loops become a SIMD main loop plus a scalar tail. See [`../../simd/auto-vectorize.md`](../../simd/auto-vectorize.md). **Skipped by LSP** |
| 15 | `gather_prefetch` | `loops/gather_prefetch/` | Prepends a clamped-lookahead `Prefetch` to a loop body that holds `table[index[i]]`. See [`gather-prefetch.md`](gather-prefetch.md). **Skipped by LSP** |
| 16 | `strength_reduce` | `numeric/strength_reduce.rs` | `x * 2^k` becomes `x << k`; `Div` and `Mod` by `2^k` become a shift and a mask on a dividend proven non-negative. **Skipped by LSP**. See [`strength_reduce`](#strength_reduce) |
| 17 | `ptr_offset` | `memory/ptr_offset.rs` | Folds `(p as i64 + k) as ptr<T>` into one in-bounds byte GEP, so codegen emits `getelementptr inbounds i8` instead of an `inttoptr` round trip that loses provenance. Carries no fact. **Skipped by LSP** |
| 18 | `slot_class` | `memory/slot_class/` | Final storage-class annotation per binding. Runs last. See [`slot-class.md`](slot-class.md). |

Per-row constraints beyond the table:

- Pre-check:
  - `object_sharing` and `param_passing` require `bound_dispatch`.
  - `param_keeps` requires `site_constructor`, `synth_destructors` and `bound_dispatch`: a hand-over is followed into the body that runs.
  - `crate_symbols` requires `synth_destructors`.
  - `result_alias` requires `retention`.
  - `string_acquire` requires `returns_owned_string` and `upsert_idiom`.
  - `returns_owned_string_after_acquire` requires `string_acquire`.
  - `param_keeps_after_acquire` requires `param_keeps` and `string_acquire`.
  - `materialize_temps` requires the second reading of `returns_owned_string`.
  - `for_of_range_end` requires `param_passing` (the address-taken set it reads holds the `&place` arguments that pass lends).
  - `machine_clone` requires `native_launch`, and `lent_arguments` requires `machine_clone`: a clone's calls create coroutines too.
  - `escape_analyse` requires `ctor_inline` (a verdict taken before the constructor's stores are spliced in is about another program), `returns_owned_string` (a launch takes an object over only when its `string` result cannot name it) and `launched_parts` (the verdict is given to names).
  - `launched_parts` requires `ctor_inline`, and `result_alias`, which says what a call only views.
  - `escape_promote` requires `escape_analyse`.

- Post-check:
  - `const_fold_cleanup` and `safe_field_narrow` require `inline_trivial`.
  - `peephole_cleanup` requires `const_fold_cleanup`.
  - `div_guard`, `gather_literal` and `gather_addresses` require `peephole_cleanup`.
  - `licm` requires `peephole_cleanup` and `div_guard`.
  - `cse` requires `licm` and `div_guard`.
  - `dce` requires `licm` and `cse`.
  - `branch_outline` and `unzeroed_alloc` require `dce`.
  - `monotonic_break` requires `inline_trivial` and `dce`.
  - `auto_vectorize` requires `dce`, `monotonic_break` and `div_guard`.
  - `gather_prefetch` and `strength_reduce` require `auto_vectorize`.
  - `slot_class` requires `self_tail_call` and `auto_vectorize`.

- Some positions are authored order with no `requires` edge, because a mandatory row may not require an optional one:
  - `self_tail_call` runs after `inline_trivial`.
  - `gather_prefetch` runs before `strength_reduce`.
  - `ptr_offset` runs before `slot_class`, the last row.

  A test pins the authored order.

- This half may carry only facts that hold at every position: a literal, or the
  declared window of a slot the body never writes (`BoundedSlots`). A flow fact is
  true at the position of its node and the rows `licm`, `cse` and `auto_vectorize`
  move positions, so every flow-fact writer (`range` and what reads it) runs in the
  analyses phase after them; `whole_order` holds that order.

- A rewrite that needs a proof from the analyses phase cannot be a row of this
  table: `range` has not run yet. `mersenne_modulo` (`x % (2^k - 1)` on a
  dividend proven inside `[0, 2^(2k) - 2]`) is a `rewrite!` row of the analyses
  table instead; see
  [`arithmetic-folds.md`](arithmetic-folds.md#mersenne_modulo).

### `div_guard`

- The divisor is a positive literal, or a read of a bounded slot the body never
  writes whose declared window has a floor `>= 1` (`BoundedSlots`).
- It stamps nothing the program does not state, because the three rows after it
  move code: a flow fact true at one position is false where `licm` puts the node.
- Those rows `require` it, so `HirArithBinary::division_cannot_trap` lets them
  lift, share and widen the division.

See [`../analyses/value-range/div-guard.md`](../analyses/value-range/div-guard.md).

### `strength_reduce`

- The division forms are rewritten **only** on a dividend proven non-negative:
  `relational::proven_nonneg_locals` under `NonnegPremise::ValuesOnly`.
- That premise is the literal seeds and the value proofs, never the counter
  self-induction, which a wrapped counter breaks.
- It runs after `auto_vectorize`, because a shifted body has no vector arm.

## Why the split

The trivial inliner can substitute a body that exposes consume and borrow
patterns the original `Call` hid. Inlining must therefore **follow** the safety
walkers.

Folding and escape promotion **precede** them, because they only narrow value
shapes the walkers analyse, so a walker sees a better HIR to decide on. For the
same reason promotion cannot be optional: an optional rewrite that the walkers
read would make a diagnostic depend on the optimisation level. The escape
*fact* is a separate row (`escape_analyse`) that stamps `AllocEscape` and
rewrites nothing.

`for_of_range_end` precedes them for another reason: it narrows nothing, it
fixes what a loop means. Every check, and every row after it, must judge the
loop the program runs, with its end read once.

```text
  pre-check transforms          blocking checks (safety walkers)         post-check transforms
  only NARROW value shapes  ──▶ decide on what the user actually  ──▶    may surface new shapes
  the walkers analyse against   wrote: ownership / exception /            the walkers never saw
                                flow / ... (checks_schedule.rs)
        │                               │                                       │
   for_of_range_end,              ownership::check (E0281...),           inline_trivial (substitutes
   const_fold, peephole,          own_arg_temps, param_rc_convention,    a callee body, may expose
   abs_idiom, array_idioms,       refcount_balance, drop_insertion,      consume/borrow the Call hid),
   factory_inline, ctor_inline,   exception_check, ...                   self_tail_call, licm, cse, dce,
   escape_analyse, escape_promote                                        gather_literal, gather_addresses,
                                                                         branch_outline,
                                                                         unzeroed_alloc, monotonic_break,
                                                                         auto_vectorize,
                                                                         gather_prefetch, strength_reduce,
                                                                         ptr_offset, slot_class
```

## `slot_class` last rationale

`slot_class` runs last because it must read the final shape. Its
`requires` edges are `self_tail_call` and `auto_vectorize`: both rewrite
induction and shadow locals, and the annotation keeps those reassigned locals
as `Alloca`. A binding that looked read-only before `inline_trivial` substitutes
a call body is a candidate for `Direct` only after the substitution, so the
annotation runs after the post-inline rows.

## Transforms that are not in either schedule

Some steps still run as statements of `ProgramRun`
(`pipeline/program_run.rs`), outside every table. The allowlist of
`tools/watchdogs/check_pass_is_scheduled.sh` is the list, one reason per line.

One of them, `string_array_release::run`, runs after the checks and
upgrades a local `string[]`'s release once `drop_insertion` has emitted it.
Their order and justification are in
[`../pipeline/overview.md`](../pipeline/overview.md).

## The `string` hand-over rows

Four rows close the pre-check table: `upsert_idiom`, `string_acquire`,
`returns_owned_string_after_acquire` and `materialize_temps`. No toggle gates
them. The last three each declare the row they follow in `requires`;
`upsert_idiom` depends on no row:

- `upsert_idiom` fuses a container's lookup and insert into one probe. It must
  precede `string_acquire`, which inserts the key copy at the `put` site.
  Running first means the `put` that `string_acquire` sees is already the one
  inside the miss arm, so the copy lands on the insert path without either pass
  moving anything.
- `string_acquire` precedes `materialize_temps`, which binds nested
  temporaries to names. Reversing the pair would mean finding a clone, moving it
  into a branch, and keeping its release in step.

## See also

- [`../pipeline/overview.md`](../pipeline/overview.md): the full pipeline, including the out-of-schedule transforms
- [`../pipeline/config.md`](../pipeline/config.md): how `TransformsToggle` presets and the LSP preset select rows
- [`escape-promote.md`](escape-promote.md): escape algorithm in detail
- [`../analyses/tail-call-inline.md`](../analyses/tail-call-inline.md): the inline decision that runs after these rows
- [`../analyses/decision-journal.md`](../analyses/decision-journal.md): what `pass::watch` reports, and for which passes

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `string_array_release::run` | Runs outside both schedules, where no observer sits, so the decision journal does not report it | `upgrade_string_array_releases` in `pipeline/program_run.rs` |
