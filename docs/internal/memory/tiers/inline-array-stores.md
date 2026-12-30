# Inline arrays stored into a slot

**What.** The buffer an inline array constructor or literal gets when it is written into a slot: a headered heap buffer when the slot is a dynamic `T[]`, the place's own elements when the slot is an inline `T[N]`.

**Why.** A dynamic slot's free and bounds check read a `[ capacity | length ]` header, which an inline buffer does not carry. Freeing a headerless buffer as if it had one corrupts the heap.

**How to read it.** The slot decides once, when the constructor is lowered: `repeat_slot` picks `ArrayRepeatSlot::Header` for a dynamic slot, `array_repeat_impl` stamps `headered`, and `alloc_routing` and codegen read it.

## In the code

| Step | File (under `crates/`) |
|---|---|
| Slot decision | `2-sema/axle_sema_lowering/src/hir_builder/expr/coerce/into_slot.rs` (`repeat_slot`) |
| Lowering | `2-sema/axle_sema_lowering/src/hir_builder/expr/mem/array_repeat.rs` (`array_repeat_impl`) |
| Re-bind question | `2-sema/axle_sema_lowering/src/hir_builder/rebound.rs` |
| Tier | `2-sema/axle_sema_passes/src/hir_analyses/memory/alloc_routing/` |

## Inline `T[N]` stored into a `T[]` slot — the header routing

A dynamic `T[]` slot (a class field, or any place a `FreeArray` / `DropArray`
releases) assumes the `[ capacity | length ]` header:

- its free base is `ptr - ARRAY_HEADER_SIZE`;
- a `Checked` index reads the length at `ptr - 8`.

A `new T[n]` buffer always carries that header — `decide_new_array`
routes the site to the libc or the huge tier, or to a frame slot, and all three
hold `payload + ARRAY_HEADER_SIZE` — so a `malloc` binding *is* a `T[]` and
keeps that type.

An inline `T[N]` constructor is the case that needs routing, because it carries
no header of its own — *until a `T[]` slot asks it to*. The slot is what
decides, and it decides once, in `array_repeat::array_repeat_impl`:

| The constructor reaches… | Result |
|---|---|
| a dynamic `T[]` (a local's declared type, a field, a parameter) | built `headered`, skips stack promotion, and **is** a `T[]`: `x.length` answers, a `T[]` parameter accepts it, and the scope-exit `FreeArray` releases at `ptr - ARRAY_HEADER_SIZE`, which is where the allocation starts |
| anything else | stays the headerless `HeapOwned<T>`, whose `DropArray` frees at `ptr`; `promote_array_size` carries that spelling onto the binding |

A `T[N]` that is already a **value** — a local, a field read — is not this
case: it was laid out where it was declared and no slot can give it a header
afterwards. Stored into a `T[]` place it is refused (E0001,
[`assignability.md`](../../sema/typing/assignability.md#arrays)); `[...value]`
copies its elements into a headered buffer the place then owns.

The two answers are one decision read twice — the type the node carries and the
header the allocation gets — and they are taken together for that reason. Split,
the local was demoted to `HeapOwned<T>` while its buffer was allocated with the
header: `.length` had nowhere to read from, a `T[]` parameter refused the value,
and the free base and the allocation base were sixteen bytes apart.

## Inline `T[N]` stored into a `T[N]` place — the one answer with no buffer

There is a third slot a constructor can reach, and it takes neither of the two
forms above: a **static `T[N]` place**. A class or struct field declared `T[N]`
holds its N elements inside the enclosing object, so its declaration *is* its
layout — there is no pointer slot to store into, nothing to allocate and nothing
to free.

Handing such a place a buffer pointer writes over its first elements while every
later `place[i]` still addresses the place. The constructor is instead lowered
to the place's own N elements — an `ArrayInit`, exactly the shape `[v, v, …]`
has always built for such a place, at any N.

Which slot a constructor reached is decided once, in
`array_repeat::array_repeat_impl`, from `coerce::into_slot::SlotKind`:

| Reached | `SlotKind` | Consequence |
|---|---|---|
| a field | `Place` | storage is the place's own layout |
| a struct literal's slot | `Place` | storage is the place's own layout |
| a call argument's parameter | `Place` | storage is the place's own layout |
| a local binding's annotation | `Binding` | fixes the value's type and leaves storage to the compiler: `let a : u8[128] = u8[128](0)` still demotes to a heap buffer through `promote_array_size` |

The difference is the whole reason the question is asked: a field cannot be
demoted, and a binding can.

Because the elements are N copies of one lowered value, only a fill that does
not read or call qualifies. Any other is refused with **E0773**, which names the
index loop that says what the author meant. Held end-to-end by:

- `tests/samples/compile_pass/arrays/inline_array_field_filled_in_place.axle` —
  which straddles the size at which a fill built out of place would spill to
  a heap buffer;
- `tests/samples/compile_fail/arrays/inline_array_field_needs_constant_fill.axle`.

### The fill is typed by the slot's element

`T[N](v)` names no element type of its own in the HIR: the buffer's stride is the fill's type.

When the declaration states an element, `array_repeat_impl` types the fill through `into_slot::lower_scalar_constant` — the function a bare `let x : i64 = -5` goes through — so `-5`, `-1.5` and `0 - 5` become an `i64`, an `f64` and an `i64` constant in an `i64[N]` / `f64[N]` slot, and a small constant fill still lowers to `ArrayInit`.

Left untyped, the prefix operator hides the literal from the slot: the fill stays an `i32`, the heap form does not match the declared `i64[N]`, and an inline slot receives a pointer.

A fill whose value is not a constant keeps its own type, and a heap buffer built
from a different numeric element is refused at the binding (E0001):
`array_compatible_for_init` holds a numeric element to identity, because the
buffer keeps the stride it was built with.

### Unless the local is re-bound

Every demotion `promote_array_size` performs states the slot's shape from the
*initialiser*, and that is only what the binding means for as long as the
binding is never rewritten. A later `x = <heap buffer>` has to fit the slot the
declaration produced:

- **Narrowing `T[]` to the initialiser's inline `T[N]`** gives it inline
  storage, where the store writes a pointer over the first elements and every
  later `x[i]` still addresses the inline array — nothing refused, nothing
  crashed, the buffer leaked and the reads answering from the wrong memory.
- **Adopting `HeapOwned<T>`** is a pointer slot and so stores correctly, but
  re-spells the type: `new T[n]` is a `T[]`, which assignability refuses
  into a `T*`.

So a binding the body re-binds keeps exactly the type its declaration wrote, and
its initialiser is lowered through `lower_rhs_for_slot` — the same function a
store into a field of that type goes through, for the same reason: the slot's
storage contract does not depend on whether the write is a declaration or an
assignment. The local then holds a headered buffer in a `T[]` slot, which is the
pairing the rest of this section describes.

The widening arm (a declared `T[N]` adopting a dynamic initialiser) is *not*
gated — refusing it would leave an inline slot holding a heap pointer, which is
the same fault with the two sides swapped.

The question is asked by [`hir_builder::rebound`](/crates/2-sema/axle_sema_lowering/src/hir_builder/rebound.rs) off the AST, before the body is lowered, because the reader decides a slot and a slot is emitted rather than revised. Its answer is by name, so two bindings sharing a name in sibling scopes share it — a false *yes* costs a promotion, a false *no* costs the fault above.

Held end-to-end by `compile_pass/optimize/rebound_array_writes_the_new_buffer.axle`, which asserts the *value* read back through the other name.

### The `headered` flag

An inline `T[N]` is otherwise headerless, and for a small / byte-replicable fill
it is *stack-promoted* (an `alloca` that also dangles once the constructor frame
pops). Freeing such a buffer as if headered (`ptr - 16`) corrupts the heap.

So `hir_builder` stamps `HirExprKind::ArrayRepeat.headered = true` when the
constructor flows into a dynamic `T[]` slot
(`hir_builder::expr::assignment::lower_rhs_for_slot` →
`array_repeat::array_repeat_impl` → codegen's `array_repeat_headered`). A
`headered` `ArrayRepeat`:

- skips stack promotion in `hir_builder` (always heap);
- routes to `HirAllocStrategy::LibcUnzeroed` in `alloc_routing`
  (`decide_array_repeat`) — never stack / calloc (a headered constructor-flow
  repeat is a bounded libc buffer). `FreeArray` is tier-agnostic regardless: it
  reads the `[capacity|length]` header and dispatches the matching free (see
  above);
- lays out the `[ capacity | length ]` header in codegen exactly like
  `new T[n]` (`aggregates::array::array_repeat` reuses `mem::new_array`),
  returning the user pointer past the header.

The allocation base and the field's `FreeArray` base then match. A bare inline
`[a, b, c]` literal (`ArrayInit`) is a distinct shape and is not routed here —
fill a `T[]` field with `new T[n]`.

## See also

- [`dynamic-arrays.md`](dynamic-arrays.md): the dynamic buffer that the header routing serves.
- [`element-cleanup-walk.md`](element-cleanup-walk.md): the release that a headered buffer's `FreeArray` performs.
- [`../../sema/typing/assignability.md`](../../sema/typing/assignability.md): which slot a literal may flow into.
