# Frame teardown — who releases what a coroutine frame holds

**What.** The release of a coroutine's heap frame: the owned fields it still holds, then the block itself, on completion and on a raise.

**Why.** A wait that raises leaves the machine before the drops written further down in its body, so something else must know what the frame owns.

**How.** Sema names each field the frame is the last owner of. Codegen emits them as a descriptor. The runtime walks that descriptor on every exit path, and a slot already released is null.

```text
 sema                          codegen                       runtime
 frame_drops   ──────►   {offset, kind, dtor}[]  ────► teardown_coro_frame
 (field, release)              axle.frame.drops.<resume>       │
                                                               ├─ slot null     ─► skip
 each release in the body                                      ├─ slot in place ─► release
 nulls its slot      ────────────────────────────────────────► └─ then the block ─► frame_pool
```

## In the code

| Step | File | Entry point |
|---|---|---|
| Name the fields a frame owns | `crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/machine_lowering/frame/release_nulling.rs` | `handed_on_fields`, `FrameSlots::copies_in` |
| Emit the descriptor | `crates/3-codegen/axle_codegen_lowering/src/concurrency/frame/drop_table.rs` | `axle.frame.drops.<resume>` |
| Walk it at teardown | `crates/4-runtime/axle_runtime/src/concurrency/` | `teardown_coro_frame` |

## The one door

On completion or exception the scheduler calls `CoroFrame::teardown`, which goes
through `spawn_args::teardown_coro_frame`, in three steps:

1. Release every owned field the codegen-emitted descriptor names, each slot by
   the `SlotDrop` its `kind` names.
2. Return the frame block to `frame_pool`.
3. Release a launched machine's handed arguments.

This is the SSOT for frame cleanup: it runs on every exit path, so an owned value
built inside a machine is never leaked.

## A heap-owned local live across a suspension

It is freed on both the nominal completion path and the throw/unwind path, by
two mechanisms:

- **The completion path.** `drop_insertion::walk::decl::file_object_release`
  registers a scope-exit cleanup for a bare `new T()` that stayed `HeapAlloc`
  inside a machine's body. Escape's stack-promotion, whose absence that shape
  would normally signal as "already escaped", never runs there at all — see
  [`../sema/transforms/machine-lowering.md`](../sema/transforms/machine-lowering.md).
- **The unwind path.** `machine_lowering::frame::rewrite` redirects the reads a raising
  node's own unwind edge holds onto the frame, and `segments::suspension`
  carries that edge onto the freshly-minted re-entry `Await` — so the node's
  stamped unwind snapshot, which the throw path re-runs, frees it too.

Guards: `tests/samples/compile_pass/memory/owned_local_freed_across_a_wait.axle`
and `owned_local_freed_when_a_wait_throws.axle`.

## A frame's owned fields are released on every teardown path

`HirFunction::frame_drops` names each field the coroutine is the last owner of,
and the release it needs.

- Codegen turns it into the `{offset, kind, dtor}` descriptor that
  `axle_coro_create` hands the runtime.
- `teardown_coro_frame` walks it on completion and on an exception.
- A timed-out task is abandoned and runs to its end, so its frame is never torn
  down mid-suspend. The one frame that is belongs to a [join](join-all.md).

A wait that raises leaves the state-machine arms before their drop statements, so
that walk frees what the frame still holds there.

### Which fields are entries

Three disjoint facts make a field an entry:

| Source | How it is found |
|---|---|
| a release in the body — `drop_insertion`'s verdict that this scope is the last owner: a string, an owned object, a `Shared<T>` or an owned `T[]` (`FreeArray` / `DropArray`) | `machine_lowering::frame::release_nulling`, which **nulls the slot at each release**, in the body and in the unwind edge a raising node carries alike |
| an `owns_ffi_string` local — no scope exit releases it, the frame being its last releaser | the layout records it directly |
| an owned object received as an argument | `FrameLayout::moved_in_param_drops`; a borrowed one counts only where the creation gives it up ([who releases a moved-in argument](../sema/transforms/machine-frame-arguments.md#who-releases-a-moved-in-argument)) |

### A string bound again on each turn

The teardown runs once, and a loop binds an `owns_ffi_string` local once per turn.
`machine_lowering::frame::rebound_strings` therefore frees the slot ahead of each
binding a loop repeats, so a turn gives back the buffer of the one before it. The slot is
null on the first turn, and the last turn's buffer is the teardown's.

### Why one descriptor serves every path

**The null is what lets one descriptor serve every path.** A completed
coroutine reaches the teardown with its released slots null, one that raised
with its payloads in place, and every release primitive is null-safe. The
unwind cleanups need it as much as the body: without it, a throw past a live
owned local frees it and leaves the pointer for the teardown to free again.

### A field handed on, and a copy

**A field handed on is kept off the descriptor.** A release is evidence only for
the paths that run it.

A field the body also reads as a whole value (`return p` on one path, `drop` on
the other) leaves the frame on a path with no release and no null. An entry would
have the teardown release what the caller then holds.

`release_nulling::handed_on_fields` names every field read that way outside its
releases, and those stay off the descriptor: the body's own releases are the only
ones, never a double free.

| Field | Counts as a projection (stays an entry) | Reads it whole |
|---|---|---|
| object | `p.a` | `return p`, passing `p` on |
| `T[]` | `buf[i]`, `buf.length` | `for … of buf`, passing `buf` on |

**A copy between two frame fields widens the payload's component.** `q = p`
puts one payload in two slots; a store of one frame field into another is not a
hand-on, it links the two (`FrameSlots::copies_in`, closed over chains,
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
fixed. `drop_insertion` therefore prefers parting to the split in a machine: a
member stored into after `let b = a;` parts from the value, which hands the
value's release to a hidden name at the declaration, before any suspension
([`drop-flags.md`](../sema/transforms/drop-insertion/drop-flags.md)). The snapshot a
split takes at the store is a second slot the value moves to mid-life, so a member
parting refuses (one that is dropped, for instance) keeps the split, and its value
stays off the descriptor.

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

Every refusal leaves the value to the body's own releases, never to two of them.

### An array field

**An owned `T[]` field is released by a function codegen emits for it.** The
runtime has no primitive for an array: the element walk and the buffer's header
and allocator tier are the compiler's.

- The entry is a `FrameArrayDrop` (the function's `frame_array_drops`), carrying
  the body's own `FreeArray` / `DropArray`.
- The descriptor's destructor word points at the emitted function
  (`SLOT_DROP_ARRAY`).
- A result or a join element of array type goes through the same function, its
  release being a `ValueRelease::Array`
  ([`task-and-thread-results.md`](../memory/runtime/task-and-thread-results.md#an-array-nobody-awaits)).

**Two different releases on one field.** A hand `drop` on one path and the
scope's slot walk on another are filed once, as the slot walk, when the hand
`drop` is one the walk repeats (a buffer with a header and a tier that tracks no
size). The walk frees the same buffer from the same pointer and also releases
what the slots own (`frame_release::FieldRelease::preferred`).

- A headerless or size-tracked buffer is not covered by the walk, so neither
  release is filed: a leak, never a buffer freed from the wrong pointer.
- Two different kinds of value release on one field are not reconciled either:
  neither is filed, and a third entry does not revive the field.
- Entries are gathered layout first, body second, then the own-parameter drops.

Guards: `tests/samples/compile_pass/concurrency/timeout_releases_an_array_frame_field.axle`,
`tests/samples/compile_pass/concurrency/task_array_released_by_hand_on_one_path.axle`.

### A field handed to a `throw`

**A field handed to a `throw` is the exception's: its slot is cleared, not
omitted.**

- `throw E(field)` is the one hand-off the frame survives. The teardown still
  runs, so dropping the entry would leak the buffer on the path that returns.
- `release_nulling::ThrownFields::null_in` hoists the read into a temp and nulls
  the field after the exception is built. The throw reads the temp, so the
  exception stays whole.
- The descriptor keeps its entry for the paths that do not throw.

The FFI-string analysis keeps a machine's candidate flagged for the same reason:
the frame owns the release, not a function-exit free.
Guard: `tests/samples/compile_pass/concurrency/task_string_thrown_other_path_released.axle`.

Guards:
`tests/samples/compile_pass/memory/owned_local_freed_across_a_wait.axle`,
`owned_local_freed_when_a_wait_throws.axle`,
`concurrency/timeout_releases_an_owned_frame_field.axle`,
`concurrency/task_local_returned_on_one_path_is_released_once.axle`,
`axle_cli`'s `coro_frame_drop_hir`, and the `teardown_coro_frame` unit tests.

## What has no entry

A field gets an entry only when its release has a runtime counterpart. Three
shapes have none, and are released by the body's own statements alone:

- a `Trait` field, whose `DropTraitObject` release has no `SlotDropKind`
  variant: the runtime has no primitive that dispatches on `__type_id`;
- a buffer whose two releases disagree (see above);
- a field handed on by a return on one path and dropped on another: the compiler
  never frees a value the caller now holds.

## See also

- [`coroutine-lifecycle.md`](coroutine-lifecycle.md) — when each teardown runs, and the table of who frees what
- [`event-loop.md`](event-loop.md) — the coroutine backing as a whole
- [`../sema/transforms/machine-lowering.md`](../sema/transforms/machine-lowering.md) — the passes that build the frame, and who releases a moved-in argument
- [`../sema/transforms/drop-insertion/drop-flags.md`](../sema/transforms/drop-insertion/drop-flags.md) — the flags a departure reads
- [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md) — the emission of the descriptor
