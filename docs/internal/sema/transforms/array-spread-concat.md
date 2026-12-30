# Array spread & concatenation — `ArrayConcat`

**What.** A spread inside an array literal (`[a, ...arr, b]`), `+` on two arrays
and `.concat()` all lower to one HIR node, `ArrayConcat`, which builds a fresh
runtime-sized heap `T[]` by copying each segment in order.

**Why.** A spread's length is known only at run time, so the result is
`Array { size: Dynamic }` with the `[ capacity | length ]` header, never a fixed
`T[N]`.

**How to read it.** This page for the whole picture, then `array-spread-concat/`
for semantics, ownership and lowering.

```text
[a, ...arr, b] ──┐
a + b ───────────┼──► build_array_concat ──► ArrayConcat ──► alloc_routing ──► codegen
a.concat(b) ─────┘      E0736 E0001 E0737     segments         strategy        allocate, copy
                        stamps copy_inc
```

```axle
let head : i32[] = [0];
let tail : i32[] = new i32[2];  tail[0] = 5; tail[1] = 6;
let all  : i32[] = [ ...head, 99, ...tail ];   // {0, 99, 5, 6}, length 4
let cat  : i32[] = head + tail;                // {0, 5, 6}
let cat2 : i32[] = head.concat(tail);          // identical lowering
```

`a + b` and `a.concat(b)` are exactly `[ ...a, ...b ]` — one lowering, one set
of ownership rules.

## The three surfaces

| Surface | Lowered at |
|---|---|
| `[a, ...arr, b]` | `hir_builder/expr/mem/collections.rs` — `array_init_with_target` |
| `a + b` | `hir_builder/expr/binary/dispatch.rs` — `route_add`'s array branch |
| `a.concat(b)` | the array-method dispatch, beside `arr.length` → `ArrayLen` |

All three call `build_array_concat` (`hir_builder/expr/mem/array_concat.rs`),
which runs the checks and builds the node. Two other callers reuse it with a
single spread segment:

| Caller | Purpose |
|---|---|
| `expr/dispatch/calls/intrinsics/future_all.rs` | normalises a `Future::all` operand to a fresh heap `Future<T>[]` |
| `expr/mem/value_gestures/duplicate.rs` | `fresh_buffer`, the array duplicate of the `copy` / `own` gestures |

An `ExpressionKind::Spread` that reaches `convert_expression` unconsumed is
**E0735** (`hir_builder/expr/mod.rs`).

A literal with **no** spread does not build this node. It stays `ArrayInit` or
`HeapArrayInit`, or becomes a named buffer when the target is dynamic and either
the element needs per-slot cleanup or an element's subtree can unwind
([`array-spread-concat/lowering.md`](array-spread-concat/lowering.md)).

## Evaluation order

Elements and spread sources are evaluated left to right, exactly once; for a
spread source the backing pointer and its length are each read once. The
result length is `Σ(1 per plain element) + Σ(length of each spread source)`,
computed at run time. A spread **copies** its source's slots — the source is
borrowed, untouched, still owned by whoever owned it.

## Element copy-ownership

What "copy a slot" means is decided by sema and stamped as `copy_inc`:

| Element type `T` | Copy | `copy_inc` | Result teardown |
|---|---|---|---|
| scalar (`i8..i64`, `f32`/`f64`, `bool`, `char`) | byte copy | `None` | bare `drop buf` |
| `Future<T>` handle | byte copy (a plain handle value) | `None` | bare `drop buf` |
| `string` (plain / borrowed) | pointer copy, borrowed | `None` | bare `drop buf`, payloads untouched |
| `Shared<U>` | pointer copy **+ `RefcountInc` per slot** | `Some(class of U)` | `FreeArray { RefcountDec(class) }` |
| trait object (`Trait`) | pointer copy; box conservatively leaked | `None` | bare `drop buf` |
| owned non-shared class | — | — | **rejected: E0737** |

**The `Shared<U>` row is the load-bearing one.** Copying N handles bumps each
referent once, and the result's per-element `RefcountDec` at scope exit
decrements each once, so the count returns to zero exactly once.

The model is the one of `arr[i] = shared`
([`../../memory/tiers/dynamic-arrays.md`](../../memory/tiers/dynamic-arrays.md)),
reusing `ArrayElementCleanup::classify` and the per-slot refcount emitter.

**The owned non-shared row is refused** because a copy would make two owners of
one object: double `__dtor` and double `free`. The fix at the use site is
`Shared<U>`.

A fresh operand with no binding (a call result or nested concat spread, or a
fresh `Shared` element) is first lifted into a `let` temp whose own release
balances the copy ([ownership.md](array-spread-concat/ownership.md)).

Guard: `array_concat_copy_inc_iff_shared_element`
(`crates/2-sema/axle_sema/tests/invariants.rs`),
`tests/samples/compile_pass/arrays/spread_shared.axle`.

## The node

```rust
// axle_hir::expr — a `ArrayConcat` segment.
pub enum HirArraySegment {
    One(HirExpr),      // one element, typed as the array element type
    Spread(HirExpr),   // a `T[]` source (Static or Dynamic), copied elementwise
}

// HirExprKind:
ArrayConcat {
    segments: Vec<HirArraySegment>,
    /// Alloc tier, finalised by `hir_analyses::alloc_routing::decide_array_concat`.
    strategy: HirAllocStrategy,
    /// `Some(class)` when the element type is `Shared<U>`: codegen emits one
    /// `RefcountInc(class)` per copied slot, balanced by the result array's
    /// per-element `RefcountDec` at teardown. `None` for scalar / borrowed
    /// `string` / trait-object elements.
    copy_inc: Option<TypeId>,
    /// Atomic vs. plain shape of the per-slot increment, stamped by
    /// `hir_analyses::thread_locality`, so the co-owning inc and the
    /// balancing dec always agree.
    atomicity: RefcountAtomicity,
},
```

`HirExpr.ty` is `Array { elem, size: Dynamic }`, so the element type is
recovered through `ty.array_element()` exactly as for `HeapArrayInit`.

## Stamps

| Field | Writer | Reader |
|---|---|---|
| `copy_inc` | `hir_builder` (at construction) | `aggregates::array_concat` |
| `strategy` | `alloc_routing::strategy::decide_array_concat` | `mem::new_array_core` call site |
| `atomicity` | `hir_analyses::thread_locality` (same fact as `RefcountInc`'s) | the per-slot inc |

The tier `decide_array_concat` stamps is the header-bearing heap path; the
libc-vs-huge choice is a runtime decision inside `new_array_core`, on the
same runtime-count path `new T[n]` takes — a total size that depends on a
spread is not a compile-time constant.

## Teardown

`drop_insertion` treats `ArrayConcat` as an owned-dynamic-array producer, like
`HeapArrayInit` and `NewArray`.

`classify_array_buffer_init`
(`alloc_routing/release_plan.rs`) answers a header-bearing libc buffer, and the
local's release runs once at scope exit as `FreeArray { element_cleanup }` or
`DropArray`, with `ArrayElementCleanup::classify` run on the element type. The alias and
reassignment guards (`OriginMap`, `defuse_realiased_assigns`) apply
unchanged — a concat result is a fresh buffer, so it is always a new origin.

## Codegen

`aggregates::array_concat(cg, segments, strategy, copy_inc, atomicity, array_ty)`
(`aggregates/array/concat.rs`), routed from `expr/dispatcher.rs`. Every read is of
a stamped field:

1. Pre-evaluate operands once, left to right — each `One` to an SSA value,
   each `Spread` to its user pointer plus its length (a header load, or the
   const `N` for a static source).
2. `total = Σ1 + Σlen`, then one `mem::new_array_core` call.
3. Walk the segments in order, copying each slot and emitting
   `RefcountInc(class)` when `copy_inc` is `Some`.
4. Return the user pointer past the header.

The per-slot inc reuses `refcount::emit_refcount_inc_ptr`, keyed on `copy_inc`
and never on the element type. It is null-guarded, because a source buffer can
hold zeroed slots. No new `__axle_*` symbol: allocation, `ARRAY_HEADER_SIZE`
and the tier-agnostic free are the ones `new T[n]` already uses.

## Interactions

- **Ownership keywords**: the result is an owned heap `T[]`; sources are read
  as borrowed, and the copy severs any aliasing, so no `E0513` escape is
  introduced.
- **Waits**: `ArrayConcat` is neither a wait nor an arena allocation, so it never
  keeps a body from becoming a machine. Its buffer is a frame
  local like any other.
- **Empty result**: `[]` with no declared element type stays the empty
  `ArrayInit`; into a declared `T[]` slot it is a zero-length `HeapArrayInit`.
  `[...empty]` yields a zero-length heap `T[]`.

Guard: the unit tests of `aggregates/array/concat.rs`,
`array_spread_lowers_to_dynamic_array_concat` (`invariants.rs`).

## Diagnostics

| Code | Rejected |
|---|---|
| E0735 | `...` outside an array literal / `+` / `.concat` |
| E0736 | a spread, `+` or `.concat` operand that is not `T[]` |
| E0737 | a copy of an element type that owns a resource |
| E0001 | element heterogeneity, reused from the literal path |

`Vec<...>` (SIMD), `Range<T>` and tuples are not array element types, so a
spread of one is an E0736. In-place mutation helpers (`push`, `append`) are
deliberately absent — `+` is the building operation.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Copy of an owned non-shared element | Refused with E0737 | `classify_copy_inc` in `expr/mem/array_concat.rs` |
| Trait-object element | Pointer copy; the box is not freed per slot | `ArrayElementCleanup::classify` |
| In-place `push` / `append` | Not built | the array-method arm beside `concat` in `calls/method.rs` |

## See also

- [`array-spread-concat/lowering.md`](array-spread-concat/lowering.md) — the
  fixed-arity and named-buffer paths, and how a spread is detected
- [`array-spread-concat/ownership.md`](array-spread-concat/ownership.md) —
  the copy-ownership contract in full
- [`array-spread-concat/semantics.md`](array-spread-concat/semantics.md) —
  grammar, evaluation, and the rest of the language's interactions
- [`../../concurrency/join-all.md`](../../concurrency/join-all.md) — the
  `Future<T>[]` buffer `Future::all` materialises through `ArrayConcat`
- [`../../memory/tiers/dynamic-arrays.md`](../../memory/tiers/dynamic-arrays.md)
  — the dynamic-array header, free path and element-cleanup matrix reused here
- [`../analyses/lowering-stamps.md`](../analyses/lowering-stamps.md) — the
  stamped-field discipline `copy_inc` / `strategy` follow
