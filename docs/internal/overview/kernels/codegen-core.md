# The back end's neutral core — `axle_codegen_kernel`

**What.** The mechanisms a code generator needs that name neither the language
being compiled nor the library that emits the code: the scoped caches, the
dense id map, the release walk above a floor, the builtin router.

**Why.** They were inside the LLVM kernel, where nothing stopped one from
reaching for an LLVM value. The crate has no dependency, so a mechanism that
needs one does not compile here.

**How.** `axle_codegen` wires both crates. The LLVM kernel does not read this
one, and this one cannot read the LLVM kernel.

```
              axle_codegen  (reads the HIR, decides nothing)
                 │                         │
                 ▼                         ▼
      axle_codegen_kernel            axle_codegen_llvm_kernel
      no dependency                inkwell, and nothing else of LLVM's
      ├── caches                   ├── ir, regions, bounds, types …
      ├── unwinding                └── module, machine
      └── dispatch
```

The guard: `check_layers.sh` refuses an edge from this crate to the LLVM
kernel, to `inkwell`, to `axle_common` and to the HIR; `check_l0_purity.sh`
holds its sources to no Axle name.

## What belongs here

A mechanism moves here when it is **total without a code generator**: every
input gets an answer or a typed refusal, and no input is an LLVM value, a HIR
node or an ABI constant. A region that opens blocks and joins them with a φ is
not: its shape is the instruction set's, and it stays in the LLVM kernel.

| Namespace | Holds |
|---|---|
| `caches` | `DenseMap`, `BlockScoped` / `FnScoped`, `ScopedCacheSet` |
| `unwinding` | `Floor`, `Pending`, `Termination` |
| `dispatch` | `BuiltinDispatcher`, `Arity`, `LowerFn` |

The keys a cache is looked up by (`SsaId`, `LlvmTypeId`) are LLVM identities
and stay in the LLVM kernel, under `ir`.

## `dense_map` — `DenseMap`

Monotone-`u32`-keyed id → slot store the back-end's per-function binding state
rides instead of a `HashMap` (direct indexing for ids minted in order).

A key past `DENSE_KEY_CEILING` goes to a side `HashMap`, so a sparse id costs one
entry instead of a vector grown to its value.

## `unwind` — releasing an abrupt exit's debts down to a floor

A back end keeps stacks of what an abrupt exit owes — a lock, a buffer, a `finally` body — and each exit leaves only the entries registered after its target scope. `Floor` is the depth snapshot. `Pending` holds the entries above it and releases them newest first.

The walk is split from the stack because releasing needs the caller's whole context mutably, and that context owns the stack. Entries are lifted out first: `Pending::above` copies them and `Pending::detach_above` removes them. They are then released against the context.

A detached set is the re-entrancy bound. While it runs, an exit emitted from inside an entry sees only what lies below the floor, so a `finally` that itself returns cannot release itself again. `reattach` puts the set back, on the error arm too.

`Termination` is the policy as data:

| Variant | Behaviour |
|---|---|
| `Ignore` | releases every entry |
| `StopWhen` | ends the walk once the context reports the block ended, checked before each entry, because an entry that ended the block supersedes the rest |

A floor at or past the length is an empty `Pending`. The first error ends the walk and is returned.

## `scoped_cache` — scope-tagged memoisation

Scope-tagged value caches, invalidated without a hand-kept list. A back-end memoises SSA values it has materialised, and each cache is valid only within a scope.

An entry made in one block is a wrong answer in a block that one does not dominate. An entry describing memory is a wrong answer after a call that may have written through an alias.

Hand-written, that is one `.clear()` per cache at every invalidation point, enumerated from memory. A cache left out of one enumeration is neither a compile error nor a failing test. It is a stale value reused across a block boundary.

A cache wrapped in `BlockScoped` / `FnScoped` states its scope where the field is declared, and `ScopedCacheSet` is asked instead of a list being recited.

One list survives: the `add` calls that build the set. It is the one that can be *counted*. `live_entries` and `registered` turn "is every cache wired in" into a number, so the test asserts an equality rather than walking a third enumeration of field names.

`axle_codegen`'s `BlockCaches` is the consumer. A cache that is not a map, such as an `Option`, is counted like the others, so no enumeration of maps can leave it out.

## `builtins` — routing a builtin id to its lowering

`BuiltinDispatcher<C, A, V, E>` is the generic id → (arity, lowering) router. A
back end registers each builtin with an `Arity` contract, then dispatches; the
dispatcher validates the count and routes, or hands back a shaped error.

It is generic over carrier, argument, value and error, so the table of builtins
and what each lowers to stay with the back end that registers them.

## See also

- [`../kernels.md`](../kernels.md) — the kernels overview
- [`ir-builder.md`](ir-builder.md) — the LLVM kernel
- `crates/3-codegen/axle_codegen_kernel/src/` — implementation
