# `unsafe` gate — E0707/E0708/E0787 confinement

**What.** Every raw-pointer operation, the bounds-guard-skipping array intrinsics
and unwritten allocations are confined to `unsafe { … }`.

**Why.** Axle has no borrow checker, so the last line of defence is the
*traceability* of dangerous code: all of it is marked and grep-exhaustive.

**How to read it.** One section per gate, then what is not gated.

| Outside `unsafe` | Code |
|---|---|
| raw-pointer operation | **E0707** |
| `getUnchecked` / `setUnchecked` | **E0708** |
| `new unzeroed T[n]` (slots left unwritten) | **E0787** |

Unlike the other pages in `checks/`, this is **not** a post-lowering `hir_checks`
pass riding `HirVisit`. It is an **inline lowering-time gate**: `hir_builder`
raises the diagnostic during the AST → HIR conversion, reading
`LowerCtx::in_unsafe()` at each raw site.

There is no dedicated unsafe-gate pass under `hir_checks`. Codegen never sees
the distinction — `unsafe { … }` lowers to a plain `HirStmtKind::Block`
(CONV-001: sema decides, codegen reads).

## What is gated (every raw-pointer operation)

| Operation | Example | Gate site |
|---|---|---|
| Address of a value | `&x`, `&obj.f`, `&arr[i]` | `hir_builder::expr::access_grp::pointer_ops::address_of` |
| Deref **read** or **write** through a `ptr<T>` or an address `&` gave | `(*p) as i32`, `*p = v` | `hir_builder::expr::access_grp::pointee`, `Pointee::behind` |
| Field access through a `ptr<T>` | `p.field` | `hir_builder::expr::access_grp::lvalue::field_access_lvalue` |
| Index **read** of a `ptr<T>` | `buf[i]` | `hir_builder::expr::mem::collections::index_access` |
| Index **write** through a `ptr<T>` | `buf[i] = v` | `hir_builder::expr::access_grp::lvalue::index_access_lvalue` |
| `i64 → ptr<T>` / `ptr<T> → i64` cast | `addr as ptr<i8>`, `p as i64` | `hir_builder::expr::coerce::type_ops::cast` |
| `ptr<A> → ptr<B>` reinterpret, `array → ptr` decay | `p as ptr<i32>`, `buf as ptr<i8>` | same `cast` gate (`to` is `HirType::Ptr`) |

Each site checks `matches!(ty, HirType::Ptr(_)) && !ctx.in_unsafe()` and,
on failure, pushes `SemanticError::raw_ptr_op_outside_unsafe(op, span)`
(`error::msg::memory`). The cast gate fires when **either** side is a raw
`HirType::Ptr`.

**Read and write gate separately, and both must.** They are distinct lowering
paths — an rvalue goes through `index_access` / `dereference`, an lvalue through
`access_grp::lvalue` — so a gate on one says nothing about the other.

Gating only the write would leave the read as the one unmarked door into
unchecked memory, so each path carries its own check. The reason the check
cannot be deferred to a single downstream point is
[above](#what-is-gated-every-raw-pointer-operation): `unsafe` lowers to a plain
`HirStmtKind::Block`, so nothing after `hir_builder` knows the marker existed.

## What an address does to a `let`

E0004 refuses `a = 6` on a `let`, and nothing refuses `*(&a) = 6`. So "a `let` never
changes" holds only for a `let` whose address nobody takes.

```text
  let a = 5;                      HirBlock::binding_writes()
  unsafe { *(&a) = 6; }   ─────▶  { a }   written, or address taken
  return a;                          │
                                     ▼
                    a pass that replaces a name by its value skips `a`
```

| Reader | What it asks before trusting a name |
|---|---|
| `numeric::const_fold` | the name is not in `binding_writes()`, `let` or `var` |
| `memory::unzeroed_alloc`, the index alias of a two-level fill | `block_mutates_binding` is false over the loop body |

A pass that reads `Mutability::Immutable` as "never changes" gives one answer at `-O 0`
and another at `-O 2`.

## The sibling gate: `getUnchecked` / `setUnchecked` (E0708)

`hir_builder::expr::dispatch::calls::intrinsics::unchecked_index` recognises two
reserved call names — `getUnchecked(arr, i)` / `setUnchecked(arr, i, v)`.
Reserved at both ends: the
call is intercepted by name ahead of every user function, and pass 1
(`preregister_ids`, through `pre_passes::register_refusals`) refuses a user `fn`
under either name with E0003 (`reserved_intrinsic_name`), the way a prelude name
is refused, since such a declaration could never be reached. The refusal is made
on top-level declarations; a nested `fn` is not visited by that pass.

One owner for the list — `unchecked_index::is_reserved_intrinsic_name` — so the
two gates cannot name different sets. The caller asserts `0 ≤ i < arr.length`
and the access is stamped `BoundsCheckPolicy::Waived` (the author's signed
bound, not a sema proof, so `Elided` stays reserved for the compiler's own
proofs), and codegen emits a bare `inbounds` GEP with no `axle_panic_oob` trap.
A wrong index is an out-of-bounds read/write with no diagnostic at runtime — the
same hazard class as a raw `ptr<T>` deref — so the same `ctx.in_unsafe()` check
gates it, pushing `SemanticError::unchecked_index_outside_unsafe(name, span)` on
failure.

What `unsafe` waives is the runtime guard only: the access still runs through
`bounds::check_index_access` for its **diagnostics**, so a literal index proven
past a static array's end (E0293) or entirely negative (E0294) is reported
exactly as it is for `arr[i]`. The checker's guard *verdict* is discarded: the
stamp is `Waived` whatever it decided.

The unchecked word-access intrinsics (`getU32BEUnchecked` and its siblings,
named in `axle_common::word_access`) take the same gate and the same E0708,
since they skip the same guard over a byte buffer.

Both intrinsics lower to an *ordinary* HIR node — a read to
`HirExprKind::Index`, a write to `HirExprKind::Assign` through a
`HirLValue::Index` — differing from a checked `arr[i]` only in the
stamped `check` field; codegen needs no new path (CONV-001), it reads
the field it already reads. Skipping the bounds guard does **not** skip
the element-ownership bookkeeping, because every rewrite that does it
keys on node shape and is blind to `BoundsCheckPolicy`: `setUnchecked`'s
`Assign` → `HirLValue::Index` drives `refcount_balance` /
`drop_insertion` like a checked store, and a *bound* `getUnchecked` read
(`let x = getUnchecked(arr, i)`) is the same `Index` projection as `let x
= arr[i]`, so `refcount_balance` co-owns it and `drop_insertion` releases
it. There is therefore **no element-type gate** on the two intrinsics:
whatever the checked spelling is worth on a given element type, the
unchecked one is worth exactly the same.

That is a statement about the *difference* between the two spellings, not a
soundness claim about either. A cross-buffer move of an owned-class element
aliases one object into two owning slots and frees it twice — and does so in
plain `dst[j] = src[i]`, with no `unsafe` involved.

Refusing the unchecked spelling of that would send its author to the spelling
that crashes. This is recorded under Limits below.

```axle
fn poke(addr : i64, v : i8) : void {
    var p : ptr<i8> = addr as ptr<i8>;   // E0707 — i64 → ptr<T> cast
    *p = v;                              // E0707 — deref write
}

fn poke(addr : i64, v : i8) : void {
    unsafe {
        var p : ptr<i8> = addr as ptr<i8>;   // OK inside unsafe
        *p = v;                              // OK inside unsafe
    }
}
```

## The allocation gate: `new unzeroed T[n]` (E0787)

`new T[n]` hands back zeroed slots, so a program that fills the whole buffer
itself pays for a clearing pass it never reads. `new unzeroed T[n]` leaves the
slots as the allocator returned them and is the program's promise that each one
is written before it is read — the same shape of promise as an unchecked index,
so the same gate: `hir_builder::expr::mem::allocation::new_array` pushes
`SemanticError::unzeroed_allocation_outside_unsafe` (E0787) when
`DataInit::Unzeroed` is lowered with `ctx.in_unsafe()` false.

The form reaches the HIR as `DataInit::Unzeroed` on the `HirNewArray`, and the
HIR dump prints `new unzeroed T[n]`. The request is honoured only where it is
sound: `alloc_routing` settles it through `HirNewArray::settle_unzeroed_request`,
which zeroes a buffer whose element owns something (its scope-exit walk visits
every slot, and a stale pointer there would be released). A generic body keeps
the request until an instance knows its element.

## The `unsafe` scope

`unsafe { … }` is preserved through the front-end as a distinct marker so
sema can gate on it:

- **Parser** keeps it as `StatementKind::Unsafe(Box<Block>)`
  (`axle_parser::statements`) — it is *not* collapsed to a plain block.
- **Lowering** raises a per-function counter while converting the body:
  `LowerCtx::with_unsafe(|ctx| block::convert(ctx, b))` increments
  `FunctionCtx::unsafe_depth` on entry and restores it on exit
  (`hir_builder::stmt`). `in_unsafe()` is `unsafe_depth > 0`.
- The marker then **lowers to an ordinary `HirStmtKind::Block`** — its
  only effect is the sema-side depth bump. A block that declares nothing and
  yields no tail value is not even kept: `hir_builder::stmt::lower_unsafe_block`
  splices its statements into the enclosing list, because a nested block is
  read conservatively by every analysis that follows a definite path (a buffer
  reassigned inside it looks conditional, and the bounds proofs that hang on
  that buffer's length are lost).
```
  fn caller() {                    unsafe_depth: 0
      unsafe {                     unsafe_depth: 1   (with_unsafe enter)
          raw op                   in_unsafe() = true ──▶ OK
          unsafe {                 unsafe_depth: 2   (nested)
              raw op               OK
          }                        unsafe_depth: 1   (restored on inner exit)
          raw op                   OK (still depth 1)
      }                            unsafe_depth: 0   (restored on outer exit)
      raw op                       in_unsafe() = false ──▶ E0707 (lexical, not latched)
      callee();                    callee's OWN unsafe_depth starts at 0
  }                                (FunctionCtx-scoped — not propagated across calls)

  fn callee() {                    unsafe_depth: 0, independent of every caller
      raw op                       in_unsafe() = false ──▶ E0707, even when
  }                                every caller invokes callee() from inside unsafe
```

Two consequences the regression samples lock down:

- **Lexical, not latched.** The depth is restored on block exit, so a
  raw op *after* the block closes is rejected again
  (`compile_fail/unsafe/deref_outside_after_unsafe_block.axle`). Nested
  blocks restore correctly — a raw op in the outer block after an inner
  block closed is still inside `unsafe`
  (`compile_pass/unsafe/nested_unsafe_blocks.axle`).
- **Per-function, not propagated across calls.** `unsafe_depth` lives on
  `FunctionCtx`, so a callee that derefs a raw `ptr<T>` needs its **own**
  `unsafe` block even when every caller invokes it from inside one
  (`compile_fail/unsafe/unsafe_does_not_cross_call.axle`). A nested `fn`
  declared inside an `unsafe` block likewise does not inherit the marker.

## What is *not* gated (and why)

- **Managed pointers** — `obj.field`, `*obj`, `*shared` and class
  up/downcasts (`dog as Animal*`) are never gated: an object is reached
  through its name or its handle, and both are checked elsewhere.
- **The star on a struct built by `new`** — `*new Point()` copies the struct.
  The address of a struct has the same type (`Point*`), so its star is not
  gated either. Nothing is lost: the `&` that made the address was.
- **Numeric casts** — `i32 as i64`, `f64 as i32` (the latter still routed
  through the named conversion methods `x.round()` / `x.truncToInt()` / …,
  E0001 via `as`) never touch the pointer gate.
- **A `HeapOwned<T> → i64` cast is *not* E0707** — the gate keys on raw
  `HirType::Ptr` only, and a managed pointer (`new Cls()`, an `i8[N](v)`
  buffer) is not one. The `&x` in `(&x) as i64` is refused on its own. The
  surrounding bounds/provenance story for that managed pointer is covered by
  the array-decay rules below, not by this gate.

## Adjacent array memory-safety rules (E0001, not E0707)

These live in `CastKind::between` (`crates/0-base/axle_hir_core/src/cast_between.rs`) +
`assignability::rules` (see [`../typing/assignability.md`](../typing/assignability.md))
and close the same hole — an out-of-bounds write in "safe" code — from
the array side. They are *invalid casts* (**E0001**), a strictly stronger
rejection than the unsafe gate, so they fire even inside `unsafe`:

- **`array → array`** (`i8[] as i32[]`) — an element-stride reinterpret
  over a header'd buffer; `b[i]` would index a 4-byte stride over a
  1-byte buffer. Rejected: `is_reinterpretable_ptr` excludes arrays.
  (`compile_fail/types/array_reinterpret_to_array.axle`)
- **`array → i64`** — fabricates a bare address from a bounds-checked
  array. Rejected, same reason.
  (`compile_fail/types/array_cast_to_int_rejected.axle`)
- **Static array decay** — `i8[N]` (inline, no heap buffer) has nothing
  to decay to, so `i8[4] as ptr<i8>` is `None` → E0001, never reaching
  the gate. (`compile_fail/types/static_array_does_not_decay.axle`)
- **The one legal array→raw form** is the dynamic `array → ptr` decay
  (the FFI seam), which *is* a `Reinterpret` and *is* E0707-gated to
  `unsafe`. (`compile_fail/unsafe/array_decay_to_ptr_outside_unsafe.axle`)
- **No inverse bridge is needed**: a `new T[n]` buffer *is* a `T[]`,
  so it reaches a byte-array slot — or any `T[]` slot — by identity, with
  no raw cast and no exception rule. A single `new Cls()` still cannot
  reach a `Cls[]` argument and be indexed past the one instance
  (`compile_fail/types/heap_object_as_array_arg.axle`,
  `compile_pass/memory/byte_buffer_into_array_param.axle`).

## What `unsafe` does *not* buy

`unsafe` marks responsibility; it does not make the operation safe.
Inside a block, provenance, bounds, and the lifetime of a raw `ptr<T>`
are entirely the author's to uphold. The surface does not track mutable
aliasing, temporal use-after-free outside `Shared<T>`, or reference-cycle
leaks — see [`../../memory/philosophy.md`](../../memory/philosophy.md)
its sections on raw-pointer confinement and on the guarantees the surface does not make.

## Tripwires

- **Samples** — `compile_fail/unsafe/*` (deref read / write, index read,
  field write, both cast directions, ptr reinterpret, array decay, scope
  restore, per-function isolation, `unchecked_index_outside_unsafe.axle`
  for E0708) prove the gate rejects; `compile_pass/unsafe/raw_ptr_roundtrip.axle`
  + `ptr_arith_roundtrip.axle` + `ptr_index_read.axle` +
  `ptr_index_write_through_param.axle` + `nested_unsafe_blocks.axle` +
  `unchecked_index.axle` prove the gated operations compile and run when
  properly marked.
- **The run samples cross access paths on purpose.** `ptr_index_read.axle`
  writes through `buf[k]` and reads back through the offset-cast deref.
  Reading back with `buf[k]` would prove nothing: a `ptr<T>` binding
  keeps the buffer address in its own slot, so an access that GEPs the
  slot instead of the loaded pointer writes *and* reads the same wrong
  place and still returns the expected value.

## See also

- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0707/E0708 (and
  the reserved E0702 / E0703 codes nearby, and E0706, a number that is not a slot)
- [`../typing/assignability.md`](../typing/assignability.md) — the
  `HeapOwned<i8> → i8[]` bridge and dynamic-array decay rules
- [`../lowering/lower-ctx.md`](../lowering/lower-ctx.md) — `unsafe_depth`,
  `with_unsafe`, `in_unsafe`
- [`../../memory/ownership/transitions.md`](../../memory/ownership/transitions.md)
  — the `own ↔ Shared<T>` transitions, the temporal-safety tool the gate
  steers users toward
- [`../../memory/philosophy.md`](../../memory/philosophy.md) — the
  confinement principle and the surface's explicit non-guarantees

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Cross-buffer move of an owned-class element (`dst[j] = src[i]`) aliases one object into two owning slots | not gated by any `unsafe` rule and not refused by the element-type gate; the unchecked spelling is equally unrefused | the store lowering in `hir_builder/expr/access_grp/lvalue.rs`, with the refcount balance in `hir_passes/memory` |
| `HeapOwned<T> → i64` (managed-pointer address) | not gated; the gate keys on raw `HirType::Ptr` only | a managed-pointer rule in `hir_builder/expr/coerce/type_ops.rs` if the surface decides to confine it |
