# Address-of and the `Shared<T>` view — what `&place` and a handle's payload address

**What.** Two ways codegen computes an address that is not a plain field or index read: `&place` (address-of), and the payload address of a `Shared<T>` handle, which sema reaches through a cast it inserts.

**Why.** An address-of that names a temporary instead of the storage is silent: the write through the pointer lands in dead memory, and nothing diagnoses it. A `Shared<T>` handle that points at the wrong word breaks every refcount primitive that reads its header. Both addresses must name the storage the program means.

**How.** `assignment/addr_of.rs::addr_of` answers `&place` by the storage of the operand. `expr/casts.rs` answers the two `CastKind`s that sema inserts for a `Shared<T>` handle.

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| `&x` | `assignment/addr_of.rs` | `addr_of` |

## Address-of by operand

Which case applies depends on **storage**, not on how the operand is spelled.

| Operand | Result | Resolver |
|---|---|---|
| `Local` / `Param` | the binding's alloca | `state/slot.rs`, `as_alloca`, which fails loudly on a `Direct` slot |
| `Index` | the element's GEP | `assignment/lvalue.rs`, `index_place_ptr` |
| `Field` | the field's GEP | `assignment/lvalue.rs`, `field_place_ptr` |
| `Deref(p)` | `p` itself | the operand already is the address |
| anything else (`&42`, `&(a + b)`, a call result) | a fresh entry-block alloca initialised with the value | `entry_slot` |

The projections call the **write path's** resolvers on purpose. `&p` and a store
to `p` therefore name one location by construction, not by two implementations
that happen to agree.

```text
&operand
  │
  ├─ Local / Param ─────────► alloca
  ├─ Index / Field ─────────► index_place_ptr / field_place_ptr (same as the write path)
  ├─ Deref(p) ──────────────► p
  └─ other ─────────────────► entry alloca ← value (a temporary, by design)
```

## Why projections have their own rows

A projection such as `&arr[i]` or `&obj.f` must reach the backing storage, never a temporary. A lowerer that handled only `Local` and `Param`, and sent every projection to the generic last row, would hand back the address of a temporary holding a copy of the element.

Nothing diagnoses that, because the only use for such a pointer is to give it to something that writes through it. The write lands in dead memory and the array keeps its old contents.

The standard library's `putStr` in `core/bytes.axle` addresses a scratch buffer this way, so the defect shows up as silently empty output rather than a crash.

The guards are
`tests/samples/compile_pass/unsafe/addr_of_index_is_the_element.axle` and
`tests/samples/compile_pass/unsafe/addr_of_field_is_the_field.axle`, which cover
both receiver kinds and both projection forms.

## Global address-of

`&GLOBAL` falls in the last row, and belongs there. A global is a compile-time
constant (`HirGlobal { init: HirConstValue }`). `expr/leaves/globals.rs::load_global`
materialises it inline at each use, so there is no module-level storage and no
address to hand out. The temporary is the only thing `&GLOBAL` can mean, exactly
as for `&42`.

## The `Shared<T>` handle's view

A `Shared<T>` handle is the payload's address. The refcount header sits in front
of it. Sema reaches the payload through a cast it inserts and never binds, and
codegen transcribes the kind.

| `CastKind` | Inserted at | Emitted |
|---|---|---|
| `SharedPayload` | a method receiver on a handle and `*p`, lowered by `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/mem/shared_object.rs` | nothing: the handle already is the object's address |
| `SharedArrayPayload` | `s[i]`, `s[i] = v` and `s.length` on a `Shared<T[]>`, lowered by `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/mem/shared_array.rs` | the element address: the handle advanced past the `[capacity \| length]` header |

The array handle is the address of the `[capacity | length]` header, not of the
elements. The refcount words sit in front of the handle at negative offsets, so
every refcount primitive reads them where it always does. `expr/casts.rs` answers
the array form in `shared_array_payload`. In the shared tier, `mem/new_array.rs`
hands back the header's own address from the allocation, not the elements'.

```text
          refcount words (negative offsets)
handle ─► [ capacity | length ] [ T … ]
                                 ▲
          SharedArrayPayload: element address = handle + header size
```

## Reading the code

| Question | Where |
|---|---|
| Which case does `&x` take? | `assignment/addr_of.rs`, `addr_of` |
| The write path's resolvers | `assignment/lvalue.rs` |
| The shared array view | `expr/casts.rs`, `shared_array_payload` |
| Global loads | `expr/leaves/globals.rs`, `load_global` |

## See also

- [`addressing.md`](addressing.md) — the GEP shapes these addresses are built from
- [`transitions.md`](transitions.md) — the `own ↔ Shared<T>` transitions and the weak references
- [`../../../memory/tiers/shared-refcount.md`](../../../memory/tiers/shared-refcount.md) — the header the handle addresses

## Limits / Uncabled

None recorded on this page. The global address-of is a deliberate temporary: a
mutable global with its own storage would be a language change, not a lowering
change.
