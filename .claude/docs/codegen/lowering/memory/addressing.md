# Addressing — field and index GEP emission

**What.** How a field access, an index access and an address-of expression become a `getelementptr`, and the bounds guard that wraps an index.

**Why.** An address that claims more than the object holds is undefined behaviour, and LLVM may act on that claim. Each GEP must carry exactly the proof that justifies its `inbounds`, or none.

**How.** Sema stamps each access with its bounds policy, length source and signedness. Codegen reads those stamps and emits the matching GEP and guard.

`hir_codegen/mem/{field,index}/` — safe access to objects and arrays.

## Field GEP — `mem/field.rs`

For `obj.field`:
```llvm
%gep = getelementptr inbounds %ClassType, ptr %obj, i32 0, i32 <field_idx>
%val = load <type>, ptr %gep, align <N>
```

`field_idx` comes from the offset in `HirTypeDef::Class.fields`. `align`
computed via LLVM datalayout. The GEP itself is built by
`mem/index/field_gep.rs::cached_struct_field_gep`, which reuses the
per-block GEP for a repeated access (a read and a write of the same field
share one `getelementptr`).

### Safe field access — `obj?.field`

Uses an **entry-block alloca slot** (pre-set to the answer for null), not a
phi — the guarded branch writes the slot and the join reloads it as the
`Nullable` result. The blocks and the branch are
[`NullGuard`](../../../../../crates/3-codegen/axle_codegen_kernel/src/cond_branch/guard.rs),
so the null path is the branch itself: it reaches the join with the slot
untouched, and no block is emitted to hold it.

```llvm
%slot = alloca <Nullable T>          ; in the entry block
store <null>, ptr %slot              ; the answer for a null receiver
%is_null = icmp eq ptr %obj, null
br i1 %is_null, label %safe.merge, label %safe.load

safe.load:
  %val = load <inner> ...            ; GEP the field, store it into the slot
  store <inner> %val, ptr %slot
  br label %safe.merge

safe.merge:
  %result = load <Nullable T>, ptr %slot
```

The `is_null` branch carries a flipped `NullCheck` weight (null = cold).
`NullGuard::branch` hands it back for that: which side of a null test is hot is
a judgement about the program, and the kernel has no view on it.

The load sits *after* the branch, which is the property
`safe_field_reads_the_field_only_under_the_null_guard` holds — the labels alone
would survive a collapsed guard that dereferenced a null receiver.

## Index GEP — `mem/index/`

For `arr[i]`:
```llvm
%gep = getelementptr inbounds %ElemType, ptr %arr, i64 %i
%val = load <type>, ptr %gep, align <N>
```

The i32→i64 widening picks `zext` when `HirIndexExpr.idx_signedness` is
`KnownNonNeg`, `sext` otherwise. Sema stamps the field once via
`hir_analyses::index_signedness` (literals ≥ 0, for-of induction over
non-negative range, …). Codegen emits the matching cast with no shape
inspection (CONV-001).

`gep.rs` splits into four named steps, in the order their outputs are needed:
`widen_index`, `discharge_bounds`, `gep_shape`, `emit_or_reuse_gep`. The order
is load-bearing at one point — the guard is emitted *before* the GEP-CSE
lookup, never after, because an `Elided` access could otherwise populate the
cache and a later `Checked` access to the same GEP would return early and skip
its trap.

### `inbounds` is carried, not spelled

`discharge_bounds` answers an `IndexProof`, and `element_addr` takes it. There
is no spelling that reaches `inbounds` without one:

| `(check, len_source)` | Proof |
|---|---|
| `Checked`, `Const(n)` | the trap's own `InBounds`, compared against the constant — which is what lets SCEV prove `i < N` and drop the guard in a `for i { buf[i] }` loop |
| `Checked`, `Header` | the trap's `InBounds`, compared against the loaded length |
| `Checked`, `Unknown` | `Unbounded { because }` — a scalar `HeapOwned<T>` or a raw `ptr<T>` has no length; the address goes out through `element_gep_unchecked`, labelled for what it is |
| `Elided`, any | `InBounds::assume_static`, naming the sema proof that removed the guard |
| `Waived`, any | `InBounds::assume_static`, naming the author's `unsafe` signature |

The shape and the guard read the **same** `len_source`, not two lookups that
happen to agree: a `Header` guard paired with an `[N x elem]` `inbounds` GEP is
undefined behaviour rather than a trap (CONV-001).

`element_addr` answers an `Addr` — the address *and* the element type it was
computed through — so the load or store at it cannot ask for a width the
addressing did not use.

### Object headers — `mem/object_header.rs`

Every header field a lowering reads sits at a negative offset from the user
pointer, and the `ObjectHeaders` trait is the only way codegen names one:
`array_len_field`, `array_cap_field`, `string_len_field`,
`shared_strong_field`. Each rides the kernel's bounds-checked
`FnBuilder::header_slot`, which refuses a slot wider than the header it walks
back through. The same file owns the one reading that is not a slot:
`dynamic_array_alloc_base`, the libc allocation base behind a dynamic array's
user pointer — the capacity slot's address, handed to `free` and `realloc`
without the width a slot would carry.

The accessors sit on the codegen side rather than in the kernel because every
offset names a field of an *Axle* object (R-09); the kernel keeps the half that
holds for any language, the refusal of a slot outside its header.

## GEP base — receiver storage classification

`mem/index/receiver.rs` resolves the pointer the GEP is built on. The whole
question is whether the binding's storage slot **is** the buffer or merely
**holds its address**. `HirType::slot_holds_buffer_pointer` is the single
answer both this site and `stmt/var_decl.rs`'s load-cache seeding read:

| Receiver type | Slot contains | GEP base |
|---|---|---|
| inline `T[N]` (local) | the buffer itself | the alloca |
| `T[]`, `HeapOwned<T>`, `HeapShared<T>`, `Borrow<T>`, `ArenaRef<T>` | the buffer address | `load ptr` out of the alloca |
| `ptr<T>` (typed raw pointer) | the buffer address | `load ptr` out of the alloca |
| `T[N]` **parameter** | the caller's buffer address (ABI) | `load ptr` out of the alloca |

### Storage vs ownership

Note `slot_holds_buffer_pointer` is deliberately wider than `is_pointer_like`,
which answers an *ownership* question (a raw `ptr<T>` owns nothing and is not
pointer-like). Storage layout and ownership are separate facts and one
predicate cannot carry both.

### Provenance preservation

A `ptr<T>` receiver reaches the flat-GEP shape without a branch of its own:
`len_source_of` stamps it `HirLenSource::Unknown`, which is the "no guard"
case, and `peel_indexable` supplies `T` as the stride — so `buf[i]` is one
`getelementptr` rather than the `ptrtoint` / `add` / `inttoptr` round trip the
offset spelling needs (and which destroys provenance for alias analysis).

### Corruption hazard avoided by design

Getting this wrong does not fail loudly. An access that GEPs the slot of a
pointer-holding binding reads *and* writes the stack-resident pointer, so a
program that writes cells and reads them straight back still agrees with itself
and returns the expected answer — it has simply corrupted the pointer.

The guard for it therefore has to cross access paths (write by index, read by
deref), which is what `compile_pass/unsafe/ptr_index_read.axle` does; the
IR-side form is "no `alloca` survives `mem2reg`", pinned by
`crates/6-tools/axle_cli/tests/integration/ptr_index_ir.rs`.

## Bounds guard

The trap block itself is emitted once by `mem::index::length::emit_bounds_trap`, so
every guarded access branches to the same shape.

For an index into a statically-sized inline array `T[N]`, codegen reads the
sema-stamped `HirIndexExpr.check: BoundsCheckPolicy` and, when it is `Checked`,
emits a runtime guard before the GEP:

```llvm
%bad = icmp uge i64 %i, N
br i1 %bad, label %idx.bounds.panic, label %idx.bounds.ok  ; RuntimeErrorGuard weights
idx.bounds.panic:
  call void @axle_panic_oob(i64 %i, i64 N)
  unreachable
idx.bounds.ok:
  ; assume(!bad); GEP + load
```

The single unsigned `uge` covers both bounds — a negative index sext'd to i64
becomes a huge unsigned value ≥ N, and a too-large positive index is caught
directly.

### Guard elision

`bounds::check_index_access` stamps `Elided` when it proves `0 ≤ idx < N`
against the live range scope; codegen then emits the bare GEP with no guard
(CONV-001).

### Length source classification

**Where the guard reads its length is stamped, not derived.** `HirLenSource`
rides the access beside `check`:

| Source | Meaning | LLVM annotation |
|---|---|---|
| `Const(n)` | compile-time count | static constant |
| `Header` | runtime `length` at `ptr - 8` | `!invariant.load` so LLVM may hoist — only while no `realloc` grow exists (see below) |
| `Unknown` | receiver whose length codegen cannot obtain | emitted unguarded |

Lowering writes it from the receiver type through the one classifier
`hir_builder::bounds::len_source_of`, and `hir_analyses::len_source` completes
it with the declaring local's `HirLocal::static_buf_count`, which **wins** over
`Header`: the two describe the same buffer and a compile-time length is what
lets SCEV drop the guard where a loaded one cannot.

The three readers differ on `Unknown` by design. An indexed access emits no
guard for it. `arr.length` (`mem::index::length::array_len`) loads the header,
because nodes sema synthesises after lowering (idiom rewrites, async frame
release) carry the default stamp on a buffer that has one. A hoisted precheck
(`stamped_array_len`) refuses it with an internal error: the hoist only takes
accesses whose length it could read, so an unstamped source there means the
stamp and the hoist gate drifted.

Codegen matches the enum rather than deriving the bound from `receiver.ty`; the
receiver type remains the input to the *addressing-shape* decision below, which
is a separate question from how long the buffer is.

**The `Header` load's `!invariant.load` is conditional.** The metadata claims the
word at `ptr - 8` never changes, and `realloc_idiom` withdrew that: a stamped
`HirReallocSource` makes codegen grow the block through
`__axle_runtime_buffer_realloc` (`mem/malloc_array.rs`), which extends it **in
place** whenever the allocator can and then rewrites the same header word — and
moves it when it cannot, or when the buffer is one of the huge tier's mappings.
With the metadata attached, LLVM could answer a post-grow bounds guard from a
pre-grow load — at an address the grow is entitled to have moved. So `mem/index/length.rs` attaches it only
while `read::program::array_header_is_write_once` holds, which reads
`HirProgram::has_buffer_realloc` — the flag `realloc_idiom` raises when a stamp
lands, not when the pass runs.

The question is asked of the whole program rather than of the buffer, because a
length load names an address codegen cannot trace back to the allocation that
produced it. Which way that runs: one grow anywhere costs every length load its
metadata, and never the reverse — the cost of the false negative is one reload
per guard, the cost of a false positive is a read through a freed block.

**A folded copy that was guarded keeps its guard.** When the copy the grow
replaces carried checked accesses, sema stamps `CopyBounds::Checked` on the
`HirReallocSource`, and `mem/realloc_guard.rs` emits one comparison in front of
the grow: the count the loop ran to against the smaller of the old length
(0 for a null buffer, read through an always-loadable slot rather than the word
before null) and the new count, aborting at that index as the loop would have.
Codegen reads the stamp and the count sema proved stable; it decides neither.

### Dynamic-array bounds

For dynamic arrays (`T[]`), a header carries size + len. The static element count
for `T[N]`, a `T[N]` filled with a value `v`, and `malloc<T>(N)` locals is read from
`HirLocal::static_buf_count` (sema stamps it at lowering) so codegen can emit
the typed `[N x T] [0, i]` GEP rather than the flat `T [i]` shape — keeps SCEV /
IndVarSimplify on the i64 induction path. The layout helpers live under
`hir_codegen/aggregates/array/`. (`hir_codegen/types/array_storage.rs` is a different
thing — the Bool i8/i1 element-width widening table.)

### Precheck hoisting

The same field rides `HirArrayLen` (`arr.length`) and `HirBoundsPrecheck` (the
hoisted once-per-loop check), so a program cannot guard an access against one
length while reading another for the same buffer. On the precheck an unstamped
source is a typed internal error rather than a fallback — `loop_bounds_hoist`
hoists only accesses whose length it could read, and the tempting fallback of
loading a header anyway would let a precheck read a header off a buffer that
carries none.

### Static vs dynamic length separation

The completion writes the two index surfaces only: `static_buf_count` is
**not** folded into `arr.length`. A guard wants the largest index the allocation
admits; a `.length` read wants the value the program observes. Keeping them
apart means a `.length` that is not already `Const` loads the header — the live
value — so no divergence between the two can silently truncate a loop over the
array.

### Re-binding invalidates static count

A count is a length only while the binding is single-assignment. `sema`'s
`buf_count` pass drops `static_buf_count` on any local its function re-binds,
and `len_source` downgrades such an access to `Header` rather than `Unknown`,
because a re-binding may *shrink* the buffer and the stale count is then
**larger** than the real length — the one direction that un-guards an overrun.
See [`../../../sema/analyses/lowering-stamps.md`](../../../sema/analyses/lowering-stamps.md).

## Views through a `Shared<T>` handle — `expr/casts.rs`

A `Shared<T>` handle is the payload's address, the refcount header sitting in
front of it; sema reaches the payload through a cast it inserts and never binds,
and codegen transcribes the kind:

| `CastKind` | Inserted at | Emitted |
|---|---|---|
| `SharedPayload` | a method receiver on a handle (sema's method-call lowering) | nothing — the handle already is the object's address |
| `SharedArrayPayload` | `s[i]`, `s[i] = v`, `s.length` on a `Shared<T[]>` (`crates/2-sema/axle_sema/src/hir_builder/expr/mem/shared_array.rs`) | the handle advanced past the `[capacity \| length]` header: a `Shared<T[]>` handle addresses the header, so the refcount header stays where every refcount primitive reads it |

Codegen answers both kinds in `expr/casts.rs` (`shared_array_payload` for the
array form). The array handle is laid out by `mem/malloc_array.rs`: in the
shared tier the allocation hands back the header's own address, not the
elements'.

## Address-of a place — `assignment::addr_of`

`&x` has two cases, and which one applies is a question about **storage**,
not about the operand's spelling:

| Operand | Result |
|---|---|
| `Local` / `Param` | the binding's alloca (`as_alloca`, which fails loudly on a `Direct` slot) |
| `Index` / `Field` | the projection's own GEP, through `lvalue::index_place_ptr` / `field_place_ptr` — the same resolvers the write path uses |
| `Deref(p)` | `p` itself: the operand already *is* the address |
| anything else (`&42`, `&(a + b)`, a call result) | a fresh entry-block alloca initialised with the value |

The projections route through the write path's resolvers on purpose, so `&p`
and a store to `p` name one location by construction rather than by two
implementations agreeing.

Every fact the index GEP needs — widening signedness, bounds policy, length
source — is read off the node sema stamped (CONV-001); the `match
&operand.kind` sits in `assignment/mod.rs`, which
`axle_internal_lint`'s `kind-match-outside-dispatcher` declares an addressing unpacker
(CONV-002).

### Why projections have their own rows

A projection (`&arr[i]`, `&obj.f`) must reach the *backing storage*, never a
temporary. Handling only `Local` and `Param` and letting every projection fall
into the generic last row hands back the address of a temporary holding a
**copy** of the element — and nothing diagnoses it, because the only use for
such a pointer is to give it to something that writes through it: the write
lands in dead memory and the array keeps its old contents. `putStr` in
`core/bytes.axle` addresses a scratch buffer exactly this way, so the failure
shows up as silently empty buffers rather than a crash.

The guards are `compile_pass/unsafe/addr_of_index_is_the_element.axle` and
`compile_pass/unsafe/addr_of_field_is_the_field.axle`, which cover both receiver kinds and both
remaining place forms.

### Global address-of

`&GLOBAL` is in the last row and belongs there. A global is a **compile-time
constant** (`HirGlobal { init: HirConstValue }`) that `expr/leaves/globals.rs::load_global`
materialises inline at each use — there is no module-level storage, so there is
no address of a global to hand out. The temporary is the only thing `&GLOBAL`
can mean, exactly as for `&42`.

## See also

- [`../memory.md`](../memory.md) — memory lowering overview
- [`allocation.md`](allocation.md) — allocation dispatch
- [`lifecycle.md`](lifecycle.md) — free paths
- [`../../../memory/runtime/allocator-routing.md`](../../../memory/runtime/allocator-routing.md) — runtime dispatcher
- [`../../../sema/analyses/lowering-stamps.md`](../../../sema/analyses/lowering-stamps.md) — what sema stamps for codegen to read
- [`../../../sema/analyses/lowering-stamps/bounds-and-length.md`](../../../sema/analyses/lowering-stamps/bounds-and-length.md) — `HirLenSource`, the classification the length-source section above reads
- [`../../../sema/analyses/lowering-stamps/signedness.md`](../../../sema/analyses/lowering-stamps/signedness.md) — `HirIndexExpr.idx_signedness`, read by `mem::index`

## Limits / Uncabled

Nothing this page describes is unwired: each stamped field it names is read by
the lowerer named beside it. The `ptr<T>` index carries no length, so its GEP
is the unchecked `Unbounded` form by design rather than a gap.
