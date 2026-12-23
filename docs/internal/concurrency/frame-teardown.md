# Frame teardown — who releases what a coroutine frame holds

**What.** The release of a coroutine's heap frame: the owned fields it still holds, then the block itself, on completion, on a raise and on a cancel.

**Why.** A machine cancelled mid-wait simply stops. The drops written in its body never run, so something else must know what the frame owns.

**How.** Sema names each field the frame is the last owner of. Codegen emits them as a descriptor. The runtime walks that descriptor on every exit path, and a slot already released is null.

```text
 sema                          codegen                       runtime
 async_frame_drops   ──────►   {offset, kind, dtor}[]  ────► teardown_coro_frame
 (field, release)              axle.frame.drops.<resume>       │
                                                               ├─ slot null     ─► skip
 each release in the body                                      ├─ slot in place ─► release
 nulls its slot      ────────────────────────────────────────► └─ then the block ─► frame_pool
```

## The one door

On completion, exception or cancel, the scheduler calls `CoroFrame::teardown`,
which goes through `spawn_args::teardown_coro_frame`. It releases every owned
field the codegen-emitted descriptor names (each slot by the `SlotDrop` its
`kind` names), then returns the frame block to `frame_pool`. A launched
machine's handed arguments are released after that. This is the SSOT for
frame cleanup: it runs on every exit path, so an owned value built inside an
`async fn` is never leaked.

## A heap-owned local live across a suspension

It is freed on both the nominal completion path and the throw/unwind path, by
two mechanisms:

- **The completion path.** `drop_insertion::walk::decl::register_owned_object_cleanup`
  registers a scope-exit cleanup for a bare `new T()` that stayed `HeapAlloc`
  inside an `is_async` body. Escape's stack-promotion, whose absence that shape
  would normally signal as "already escaped", never runs there at all — see
  [`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md).
- **The unwind path.** `async_lowering::rewrite` redirects the reads a raising
  node's own unwind edge holds onto the frame, and `segments::emit_suspension`
  carries that edge onto the freshly-minted re-entry `Await` — so the node's
  stamped unwind snapshot, which the throw path re-runs, frees it too.

Guards: `tests/samples/compile_pass/memory/owned_local_freed_across_async_completion.axle`
and `owned_local_freed_on_async_internal_unwind.axle`.

## A frame's owned fields are released on every teardown path, cancel included

`HirFunction::async_frame_drops` names each field the coroutine is the last
owner of, and the release it needs. Codegen turns it into the
`{offset, kind, dtor}` descriptor `axle_coro_create` hands the runtime, and
`teardown_coro_frame` walks it on completion, on an exception, and on
`axle_coro_cancel` (a `.timeout(ms)` deadline, say).

A frame torn down mid-suspend never reaches the drop statements in its
state-machine arms — the machine simply stops — so that walk is the only thing
that can free what it still holds.

### Which fields are entries

Three disjoint facts make a field an entry:

| Source | How it is found |
|---|---|
| a release in the body — `drop_insertion`'s verdict that this scope is the last owner: a string, an owned object, a `Shared<T>` or an owned `T[]` (`FreeArray` / `DropArray`) | `async_lowering::release_nulling`, which **nulls the slot at each release**, in the body and in the unwind edge a raising node carries alike |
| an `owns_ffi_string` local — no release in the body at all, the frame being its sole releaser | the layout records it directly |
| an owned object received as an argument | `FrameLayout::moved_in_param_drops`; a borrowed one counts only where the creation gives it up ([who releases a moved-in argument](../sema/transforms/async-frame-arguments.md#who-releases-a-moved-in-argument)) |

### Why one descriptor serves every path

**The null is what lets one descriptor serve every path.** A completed
coroutine reaches the teardown with its released slots null, a cancelled one
with its payloads in place, and every release primitive is null-safe. The
unwind cleanups need it as much as the body: without it, a throw past a live
owned local frees it and leaves the pointer for the teardown to free again.

### A field handed on, and a copy

**A field handed on is kept off the descriptor.** A release is evidence for the
paths that run it. A field the body also reads as a whole value — `return p` on
one path, `drop` on the other — leaves the frame on a path with no release and
no null, and an entry would have the teardown release what the caller now
holds. `release_nulling::handed_on_fields` names every field read that way
outside its releases (a projection `p.a` does not count), and those stay off
the descriptor: a leak on cancel, never a double free. For a `T[]` field the
projections are `buf[i]` and `buf.length`; a `for … of buf` or passing `buf` on
reads it whole.

**A copy between two frame fields widens the payload's component.** `q = p`
puts one payload in two slots; a store of one frame field into another is not a
hand-on, it links the two (`flag_classes::CopyComponents`, closed over chains,
flow-insensitive). The descriptor then holds at most one entry per payload:

| The component | What is filed |
|---|---|
| a member is read whole outside a placed departure | nothing of the component |
| two released members share a guard (both unguarded, or one flag), one of them a member that can be an entry | nothing of the component |
| two released members share a guard, both kept off by their flag (below) | each other released member: neither of the two reaches the descriptor (`FlagClasses::share_a_guard_among_entries`) |
| one released member, or several under distinct flags | each released member; the others (a moved-in parameter the binding copied) stay off |

A flag belongs to one value at a time, so releases under two distinct flags free
two values. Two members under a `LocalRole::DropFlag` (a parted member's slot and
the snapshot a store into it takes) hold that flag's value, never the value
another member is released for under a flag of its own.

A value's release must sit in one slot for its whole life, since the descriptor is
fixed. `drop_insertion` therefore prefers parting to the split in an `async fn`: a
member stored into after `let b = a;` parts from the value, which hands the
value's release to a hidden name at the declaration, before any suspension
([`drop-flags.md`](../sema/transforms/drop-insertion/drop-flags.md)). The snapshot a
split takes at the store is a second slot the value moves to mid-life, so a member
parting refuses (one that is dropped, for instance) keeps the split, and its value
stays off the descriptor: a leak on cancel.

### A departure clears the slots

**A departure clears the slots where the value leaves.** A flagged release
(`if (!flag) { release frame.x }`) is filed only if each path that skips it also
empties the slot. A flag `drop_insertion` stamped `LocalRole::DepartureFlag` is
set right before the statement the value leaves at, so `departure_hoist` clears
there: each slot of the value's component the statement reads is lifted into a
temporary, every released slot the flag guards is nulled, and the statement
runs on the temporaries, so a raise inside it finds the slots clear.

| The flag | What is filed |
|---|---|
| a departure flag guarding one slot, its set followed by a statement reading the value whole | the release it guards |
| a departure flag guarding several slots (an unwind edge before a store names the old slot) | nothing it guards |
| a departure set followed by no read of the value (an `await` normalised in between) | nothing it guards |
| a `LocalRole::DropFlag` (a set leaves a value the name does not own, or is chosen at run time, as where a parted member leaves) | nothing it guards |

Every refusal is a leak on cancel, never a double free.

### An array field

**An owned `T[]` field is released by a function codegen emits for it.** The
runtime has no primitive for an array (the element walk and the buffer's
header and allocator tier are the compiler's), so the entry is
`AsyncFrameArrayDrop` (the function's `async_array_drops`), carrying the body's own `FreeArray` / `DropArray`, and
the descriptor's destructor word points at the emitted function
(`ASYNC_DROP_ARRAY`). A result or a join element of array type stays
unclassified: no statement in a frame says how its release was chosen.
A field two statements release differently (a hand `drop` on one path, the scope's
slot walk on another) is filed once, as the slot walk, when the hand `drop` is one
the walk repeats: a buffer with a header and a tier that tracks no size. The walk
then frees the same buffer from the same pointer and also releases what the slots
own (`frame_release::FieldRelease::preferred`).

- A headerless or size-tracked buffer is not covered by the walk, so neither
  release is filed: a leak on cancel, never a buffer freed from the wrong pointer.
- Two different kinds of value release on one field are not reconciled either:
  neither is filed, and a third entry does not revive the field.
- Entries are gathered layout first, body second, then the own-parameter drops.

Guards: `tests/samples/compile_pass/concurrency/async_cancel_releases_array_frame_field.axle`,
`tests/samples/compile_pass/concurrency/async_frame_array_released_by_hand_on_one_path.axle`.

### A field handed to a `throw`

**A field handed to a `throw` is the exception's, and its slot is cleared —
not omitted.** `throw E(field)` is the one hand-off the frame survives: the
teardown still runs, so dropping the entry would leak the buffer on the path
that returns instead. `release_nulling::ThrownFields::null_in` hoists the
read into a temp and nulls the field after the exception is built — the throw
reads the temp, so the exception stays whole — and the descriptor keeps its
entry for the paths that do not throw and for a cancel. The FFI-string
analysis keeps an `async` body's candidate flagged for the same reason: the
frame owns the release, not a function-exit free.
Guard: `tests/samples/compile_pass/concurrency/async_frame_string_thrown_other_path_released.axle`.

Guards:
`tests/samples/compile_pass/memory/owned_local_freed_across_async_completion.axle`,
`owned_local_freed_on_async_internal_unwind.axle`,
`concurrency/async_cancel_releases_owned_frame_field.axle`,
`concurrency/async_frame_field_returned_on_one_path_is_released_once.axle`,
`axle_cli`'s `coro_frame_drop_hir`, and the `teardown_coro_frame` unit tests.

## Limits / Uncabled

**What still leaks on cancel.** A field gets an entry only when its release has
a runtime counterpart. Two shapes do not: a `Trait` field, whose
`DropTraitObject` release has no `AsyncDropKind` variant, and a buffer whose two
releases disagree, which is neither filed (see above).

| Item | State | Where it would plug in |
|---|---|---|
| Release of a headerless or size-tracked `T[]` buffer in a coroutine frame when the coroutine is cancelled | Not released. Two statements release the field differently, so neither is filed, and the buffer leaks on cancel. The frame's array entry (`AsyncFrameArrayDrop`) covers the other buffers. | Reconcile the two release kinds for one field, selected in `release_nulling`. |
| Release of a `Trait` field in a coroutine frame when the coroutine is cancelled | Not released. `DropTraitObject` has no `AsyncDropKind` counterpart: the runtime has no primitive that dispatches on `__type_id`, so the field leaks on cancel (completion and exception release it through the body's own statement). | An `AsyncDropKind` variant carrying the trait, and a runtime dispatch — an ABI change in `SlotDrop::from_abi`. |
| Frame fields handed on by a return on one path and dropped on another | Kept off the teardown descriptor, so they leak on cancel. The compiler never frees a value the caller now holds. | A handover that moves the field out before the frame is torn down, in `release_nulling`. |

## See also

- [`coroutine-lifecycle.md`](coroutine-lifecycle.md) — when each teardown runs, and the table of who frees what
- [`async-world.md`](async-world.md) — the coroutine backing as a whole
- [`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md) — the passes that build the frame, and who releases a moved-in argument
- [`../sema/transforms/drop-insertion/drop-flags.md`](../sema/transforms/drop-insertion/drop-flags.md) — the flags a departure reads
- [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md) — the emission of the descriptor
