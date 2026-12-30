# Ownership transitions — `own ↔ Shared<T>` and weak references

**What.** The expressions that move a value across the ownership boundary: `share` (own to `Shared<T>`), `unshare` (try to recover sole ownership), and the three `Weak<T>` operations.

**Why.** Each transition must release exactly one reference and must not free memory another holder still reads. `share` consumes the owned pointer, `unshare` either takes the object back or drops this handle's reference, and a weak reference is counted separately so that it never keeps the object alive.

**How.** `alloc/transitions.rs` lowers `ShareOwned`, `TryUnwrapShared` and the weak expressions. The refcount primitives come from the runtime (`axle_refcount_decrement`, `axle_weak_upgrade`, and the rest).

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| `own` to `Shared` and back, `Weak` | `alloc/transitions.rs` | `emit_share_owned`, `emit_try_unwrap`, `emit_downgrade`, `emit_upgrade`, `emit_weak_dec` |

## The transitions at a glance

| Expression | Lowering | Runtime call | Result |
|---|---|---|---|
| `HirExprKind::ShareOwned(inner)` | `emit_share_owned` | `axle_shared_alloc`, then `free` of the source | `Shared<T>` |
| `HirExprKind::TryUnwrapShared(inner)` | `emit_try_unwrap` | the speculative decrement, then either a move or nothing | `Nullable<own T>` |
| `HirExprKind::Downgrade(inner)` | a direct call | `axle_shared_downgrade` | `Weak<T>`, weak count + 1 |
| `HirExprKind::UpgradeWeak(inner)` | a direct call | `axle_weak_upgrade` | `Nullable<Shared<T>>`, strong count + 1 when non-zero |
| `HirExprKind::WeakDec(inner)` | a direct call | `axle_weak_decrement` | weak count − 1, block freed when both counts reach zero |

`WeakDec` is also emitted as a scope-exit release by `drop_insertion` for every
`Weak<T>` binding.

## `share` — own to `Shared<T>`

```text
src (owned) ──► axle_shared_alloc(sizeof T)  ── aborts on out-of-memory
        │
        ├─ memcpy the whole struct, RTTI slot included
        │  (the copy dispatches as the same class; both sides use T's ABI alignment)
        └─ free(src)
              │
              ▼
          Shared<T> handle
```

1. `axle_shared_alloc` takes the size of `T`'s static struct. It aborts on
   out-of-memory, so no post-allocation exception poll follows.
2. The whole struct is copied, including the `__type_id` slot. That slot is
   leading for a normal class and trailing for a throwable one, so the copy keeps
   the class's dispatch and no separate stamp is written.
3. The source is released with `free`. The operand is `Consumed` at sema and is
   excluded from drop insertion, so this `free` is the sole release.

The copy size is `sizeof(T_static)`. Sema guarantees that at a `wrap` site the
operand's static type equals its dynamic type, so no derived payload is truncated.

## `unshare` — `Shared<T>` to `Nullable<own T>`

```text
handle ──► speculative decrement  (this handle's reference is dropped here)
                 │
           count reached zero?
           ┌─────┴──────┐
          yes           no
           │             │
  acquire fence         (no restore: holders that remain
  (Atomic class only)    own the object and free it at
  allocate with the      their own scope exit)
  class allocator
  memcpy handle → own
  axle_shared_free(handle)
           │             │
        Some(own)      None (null)
           └──────┬──────┘
                  ▼
         phi own, null   (Nullable<own T> is an opaque pointer)
```

1. The decrement is the drop of this handle's reference. The atomicity comes from
   the payload class (`refcount_atomicity`), since no HIR node carries it here.
   The nullability comes from sema's stamp, so the null check elides the same way
   a `RefcountDec` does.
2. **Unique branch.** A class whose refcount is atomic takes an acquire fence. It
   mirrors the runtime's last-drop fence: the decrement used release ordering, so
   the copy sees the latest bytes. A thread-local class (`Plain`) has no
   cross-thread writer and skips the fence. The object is allocated through the
   class's own allocator (`emit_struct_malloc`), filled by a memcpy, and the
   shared block is freed with `axle_shared_free`.
3. **Contended branch.** The decrement already released this handle's reference.
   The surviving holders own the object, so nothing is restored and the result is
   `null`.

## Weak references

| Operation | Effect | Strong count | Weak count |
|---|---|---|---|
| `Downgrade` | `axle_shared_downgrade`: returns the same pointer, typed `Weak<T>` | unchanged | +1 |
| `UpgradeWeak` | `axle_weak_upgrade`: a compare-and-swap that bumps the strong count only while it is non-zero | +1 on success | unchanged |
| `WeakDec` | `axle_weak_decrement`: drops the weak reference | unchanged | −1, frees when both counts reach zero |

A weak reference never keeps the object alive. The payload is destroyed when the
strong count reaches zero, and the block is freed when the weak count also does.

An enum or an array slot that holds a weak reference releases it through
`emit_weak_dec_slot`, which is a null-safe `axle_weak_decrement` on each slot and
never a strong release, so the `U` a live strong owner holds is untouched.

Guard: `crates/3-codegen/axle_codegen_lowering/src/alloc/transitions_tests.rs`.

## Reading the code

| Question | Where |
|---|---|
| The share lowering | `alloc/transitions.rs`, `emit_share_owned` |
| The unshare lowering | `alloc/transitions.rs`, `emit_try_unwrap` |
| The weak slot release | `alloc/transitions.rs`, `emit_weak_dec_slot` |
| The runtime primitives | `crates/4-runtime/axle_runtime/src/mem/shared/refcount.rs` and `shared_obj.rs` |

## See also

- [`lifecycle.md`](lifecycle.md) — the free paths the transitions feed
- [`address-of.md`](address-of.md) — the `Shared<T>` payload view
- [`../../../memory/tiers/shared-refcount.md`](../../../memory/tiers/shared-refcount.md) — refcount mechanics
- [`../../../memory/ownership/transitions.md`](../../../memory/ownership/transitions.md) — the `share` and `unshare` transitions as a language rule

## Limits / Uncabled

None recorded on this page.
