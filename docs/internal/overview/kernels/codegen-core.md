# The back end's neutral core — `axle_codegen_kernel`

**What.** The mechanisms a code generator needs that name neither the language
being compiled nor the library that emits the code: the scoped caches, the
dense id map, the release walk above a floor, the builtin router.

**Why.** A mechanism written here cannot reach for an LLVM value: the crate has
**no dependency**, so one that needs it does not compile.

**How.** `axle_codegen_lowering` wires both this crate and the LLVM kernel.
Neither kernel depends on the other. The crate's layer is L3.

```text
           axle_codegen_lowering  (reads the HIR, decides nothing)
                 │                         │
                 ▼                         ▼
      axle_codegen_kernel       axle_codegen_llvm_kernel
      no dependency             inkwell, and the mechanism half of axle_common
      ├── caches                ├── ir, regions, bounds, types …
      ├── unwinding             └── module, machine
      └── dispatch
```

Guard: `tools/watchdogs/check_layers.sh` refuses an edge from this crate to the
LLVM kernel, to `inkwell`, to `axle_common` and to the HIR;
`tools/watchdogs/check_l0_purity.sh` holds its sources to no Axle name.

## In the code

| Namespace | File under `crates/3-codegen/axle_codegen_kernel/src/` | Consumer in `crates/3-codegen/axle_codegen_lowering/src/` |
|---|---|---|
| `caches` | `dense_map.rs`, `scoped_cache.rs` | `ctx/emit_state.rs`, `ctx/cache/block_cache_state.rs` |
| `unwinding` | `unwind.rs` | `ctx/scope_stacks.rs`, `ctx/cleanup_chain.rs`, `exceptions/caught_object.rs` |
| `dispatch` | `builtins.rs` | `builtins/table.rs`, `builtins/call.rs` |

## What belongs here

A mechanism moves here when it is **total without a code generator**: every
input gets an answer or a typed refusal, and no input is an LLVM value, a HIR
node or an ABI constant. A region that opens blocks and joins them with a φ is
not: its shape is the instruction set's, and it stays in the LLVM kernel.

| Namespace | Holds |
|---|---|
| `caches` | `DenseMap`, `BlockScoped` / `FnScoped`, `ScopedCacheSet` |
| `unwinding` | `Floor`, `Pending` |
| `dispatch` | `BuiltinDispatcher`, `Arity`, `LowerFn` |

The keys a cache is looked up by (`SsaId`, `LlvmTypeId`) are LLVM identities
and stay in the LLVM kernel, under `ir`.

## `dense_map` — `DenseMap`

Id → slot store, keyed by any id minted in order. The back-end's per-function binding
state rides it instead of a `HashMap`, for the direct indexing.

A key past `DENSE_KEY_CEILING` goes to a side `HashMap`, so a sparse id costs one
entry instead of a vector grown to its value.

## `unwind` — releasing an abrupt exit's debts down to a floor

A back end keeps stacks of what an abrupt exit owes — a lock, a buffer, a caught object — and each exit leaves only the entries registered after its target scope. `Floor` is the depth snapshot. `Pending` holds the entries above it and releases them newest first.

The walk is split from the stack because releasing needs the caller's whole context mutably, and that context owns the stack. Entries are lifted out first: `Pending::above` copies them and `Pending::detach_above` removes them. They are then released against the context.

A detached set is the re-entrancy bound. While it runs, an exit emitted from inside an entry sees only what lies below the floor, so an entry cannot release itself again. `reattach` puts the set back, on the error arm too.

A floor at or past the length is an empty `Pending`. The first error ends the walk and is returned.

Guard: `crates/3-codegen/axle_codegen_kernel/src/tests/unwind.rs`.

## `scoped_cache` — scope-tagged memoisation

Scope-tagged value caches, invalidated without a hand-kept list. A back-end memoises SSA values it has materialised, and each cache is valid only within a scope.

An entry made in one block is a wrong answer in a block that one does not dominate. An entry describing memory is a wrong answer after a call that may have written through an alias.

Hand-written, that is one `.clear()` per cache at every invalidation point, enumerated from memory. A cache left out of one enumeration is neither a compile error nor a failing test. It is a stale value reused across a block boundary.

A cache wrapped in `BlockScoped` / `FnScoped` states its scope where the field is declared, and `ScopedCacheSet` is asked instead of a list being recited.

Guard: `crates/3-codegen/axle_codegen_kernel/src/tests/scoped_cache.rs`, and the rotation test in `crates/3-codegen/axle_codegen_lowering/src/ctx/cache/block_caches.rs`.

One list survives: the `add` calls that build the set. It is the one that can be *counted*. `live_entries` and `registered` turn "is every cache wired in" into a number, so the test asserts an equality rather than walking a third enumeration of field names.

`BlockCaches`, in `axle_codegen_lowering`, is the consumer. A cache that is not a map, such as an `Option`, is counted like the others, so no enumeration of maps can leave it out.

## `builtins` — routing a builtin id to its lowering

`BuiltinDispatcher<C, A, V, E>` is the generic id → (arity, lowering) router. A
back end registers each builtin with an `Arity` contract, then dispatches; the
dispatcher validates the count and routes, or hands back a shaped error.

It is generic over carrier, argument, value and error, so the table of builtins
and what each lowers to stay with the back end that registers them.

## See also

- [`../kernels.md`](../kernels.md) — the kernels overview
- [`ir-builder.md`](ir-builder.md) — the LLVM kernel
- [`../../codegen/pipeline/dispatch/routing.md`](../../codegen/pipeline/dispatch/routing.md) — the builtin routing table that uses `BuiltinDispatcher`
