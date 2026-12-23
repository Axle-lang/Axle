# Sema pipeline: the blocking-check schedule

**What.** The blocking sequence of checks and the mutating transforms interleaved with them: how the table is declared, which rows mutate the HIR, and which `requires` edge each row carries.

**Why.** The checks read the natural body, so a transform that rewrites the HIR must sit between the right checks. The order is part of the check's verdict, and a reorder changes what is refused, so the table is pinned by a test rather than left to the author.

**How.** `pipeline/checks_schedule.rs` declares the rows as data. The kernel's `Pipeline::try_new` validates each `requires` edge in every build profile and runs the rows in declared order, never sorted.

## The blocking-check schedule

The blocking sequence is declared as data in
`pipeline/checks_schedule.rs`: forty-two table rows, executed in
**declared row order** by `axle_sema_kernel::pass::Pipeline`.

| Kind | Count | Rows |
|---|---:|---|
| read-only checks | 30 | listed in [The sequence in full](sequence.md) |
| mutating transforms, marked `⟂` | 11 | `window_proof`, `payload_binder_move`, `own_arg_temps`, `rebound_shared_params`, `param_rc_convention`, `local_nullability`, `refcount_balance`, `shared_trait_call`, `drop_insertion`, `shared_trait_destroy`, `return_widening` |
| closing stamp | 1 | `ffi_string_ownership` |

- Each row's `requires` labels encode the ordering invariants.
- `Pipeline::try_new`, the sole constructor, verifies the declared order
  satisfies them in every build profile and never re-sorts, so the intermediate
  HIR downstream checks observe stays stable.
- The label *is* the pass id: there is no parallel enum to keep in sync, and a
  pinned-order unit test locks the exact chain.

### The interleaved transforms

The transforms sit inside the check block by design. They are listed here with
`exception_check`, which stands for the three checks placed after
`drop_insertion`: `async_check` and `closeable_check` require it too.

**`window_proof`** — `requires: []`, then `window_contract`
`requires: ["window_proof"]`: the first rows of the table.

- `window_proof` interprets every body that holds a store into a bounded slot
  the lowering could not prove (`RangeMode::Window`) and withdraws each one the
  intervals show to fit.
- It is a `Lower` row, not an optional one: it reads no optional pass's output,
  so a program is accepted or refused alike at `-O0`, at `-O1`, under
  `axle check` and in the editor.
- `window_contract` is the `Verify` row that follows it and refuses every store
  left (E0820).

Design: [`value-range.md`](../analyses/value-range.md#declared-windows--a-premise-and-its-proof).

**`payload_binder_move`** — `requires: []`, placed before `ownership`.

- Stamps which `match` payload binders take the scrutinee's union field.
- `ownership`'s refusal admits exactly the binders this stamp covers, so the
  stamp comes first.

**`rebound_shared_params`** — `requires: ["ownership"]`.

- Moves a `Shared<T>` parameter the body stores into onto an entry binding of
  its own (`var s = s;`, every naming of `s` retargeted), so its stores and its
  last value are balanced by the rules a local's already are.
- **After** `ownership`, which judges the body as written.
- **Before** `param_rc_convention`, which reads the binding's copy as a capture
  and keeps the parameter `Consumes`, and before `local_nullability`, which
  stamps the binding.

Design: [`shared-refcount.md`](../../memory/tiers/shared-refcount.md#a-parameter-the-callee-stores-into).

**`param_rc_convention`** — `requires: ["ownership", "rebound_shared_params"]`.

- Stamps each `Shared<T>` parameter's refcount calling convention (`Consumes`
  by default, `Borrows` when proven), so the balancer can skip the co-ownership
  inc of a `Borrows` slot.
- **After** `ownership::check` has settled the moves it reads (own vs borrow,
  escape shapes) and after the entry bindings exist.
- **Before** `refcount_balance`.

**`own_arg_temps`** — `requires: ["ownership"]`.

Binds an owned rvalue argument to a local. The release machinery recognises
every provenance of sole ownership in *initialiser* position, against a local,
so this is what lets it reach a value that would otherwise never become one:

- the `Shared<T>` handle under a method receiver's payload cast
  (`make().getVox(1)`), named so its count is given back;
- the call result a field is read from (`make().surface`), also inside the value
  stored into a place reached without acting, `+=` included;
- a struct value that owns storage;
- a `Shared<T> | null` call result (`list.get(i)` as a statement), whose count
  is owed whether or not the slot was empty.

It decides nothing about ownership itself. It runs after `ownership`, whose move
discipline the hoisted binding is then read under, and before `drop_insertion`,
whose vocabulary it widens.

**`local_nullability`** — `requires: ["ownership"]`.

- Stamps `HirLocal::nullability`, so a local bound from a zeroed `Shared<T>`
  slot stays `MaybeNull`.
- **Before** `refcount_balance` and `drop_insertion`, whose inc and dec of one
  binding must carry the same null guard.

**`refcount_balance`** —
`requires: ["param_rc_convention", "local_nullability"]`.

- **After** the convention and nullability stamps.
- **Before** `drop_insertion`, which then sees the balanced `RefcountInc` /
  `RefcountDec` pairs.

**`shared_trait_call`** — `requires: ["refcount_balance"]`.

- Synthesizes one `__axle_trait_call$<Trait>$<method>` per dispatched
  non-applied pair and rewrites the call sites to it, so codegen emits the tag
  `switch` once instead of once per site.
- Before `drop_insertion`, whose call graph it changes, and before the analyses,
  which run after this phase.

**`drop_insertion`** — `requires: ["refcount_balance"]`.

- Emits the per-scope cleanup at every exit edge.
- Releases the value an owned single-owner field store displaces, recorded in
  the same per-function table: refcounted slots are left to `refcount_balance`,
  and each displaced value and each final value is released once.
- It is the one transform that also pushes errors.

**`shared_trait_destroy`** — `requires: ["drop_insertion"]`.

- Synthesizes one `__axle_trait_destroy$<Trait>(object)` per released
  non-generic trait and rewrites its `DropTraitObject` sites to a call of it, so
  the teardown `switch` is emitted once per trait.
- A generic trait keeps the inline switch, its release being written over the
  instantiation.

**`exception_check`** — `requires: ["drop_insertion"]`.

- **After** `drop_insertion`, so the freshly-inserted decrement / free / dtor
  statements are counted in throw / exception propagation: a synthesised dtor
  can itself throw, and its cleanup edges must be present before propagation is
  verified.
- The edge is mechanical (`Pipeline::try_new` rejects any reorder that violates
  it), not merely a comment on the authored order.

**`return_widening`** — `requires: ["return_type"]`: widens return expressions
only once the return type has been validated.

### Gated rows

| Row | Runs only when | Why |
|---|---|---|
| `main_present` (`gate_main_present`) | `entry_point required && !is_stdlib_module` | stdlib modules and LSP / partial-edit analysis have no entry point to demand |
| `shared_trait_call`, `shared_trait_destroy` | `!flags.is_stdlib_module` | the stdlib's exported generic bodies are re-instantiated without the table |

A compilation that skips the two shared-dispatch rows (the stdlib build, and any
table-driven fixture) keeps the inline switch. That is why codegen's dispatchers
are a fallback, not the only lowering.

### `async_check`

One further `requires` edge orders the diagnostics without a hard data
dependency: `async_check requires: ["double_await", "drop_insertion"]`. It
groups the concurrency diagnostics and reads the cleanups `drop_insertion`
synthesised.

`async_check` settles E0767 off the shared call edges rather than off a body's
text:

- **Seeds and closure.** `axle_sema_facts::call::suspending` seeds the plain
  bodies whose own frame leaves it — an `await` anywhere in the body, a
  `spawn` argument's included — and closes the set over the caller edges, so
  the gate reads the same `from_hir` graph `may_throw` and `nofree` build.
- **Unnameable sites.** A second set rides the same edges for the sites the
  program cannot name — no frame holding one, or calling one, can be vouched
  for — while `frame_suspension` keeps answering not-suspending there, so an
  ordinary caller goes on calling through a function value.
- **Constructors.** A `new T(args)` runs a body on the caller's frame, so the
  allocation site is resolved through `HirExpr::allocation_ctor_type` and read
  through the same relation the graph is built with. A resolved callee whose
  body is `async` contributes no edge, and the per-site reader drops it for the
  same reason.

The full rule is
[`../../errors/codes/concurrency.md`](../../errors/codes/concurrency.md#e0767--the-async-reach).

## See also

- [`sequence.md`](sequence.md): the whole run, with the blocking stage placed between the pre-check transforms and the async lowering.
- [`overview.md`](overview.md): the gates that stop the run after this table.
- [`../transforms/overview.md`](../transforms/overview.md): the transforms that rewrite the HIR before and after this table.
