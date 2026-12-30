# Addressing — field and index GEP, the bounds guard and the proof behind `inbounds`

**What.** How a field access and an index access become a `getelementptr`, and the bounds guard that wraps an index.

**Why.** An address that claims more than the object holds is undefined behaviour, and LLVM may act on that claim. Each GEP must carry exactly the proof that justifies its `inbounds`, or none. A guard that reads a different length from the one the `inbounds` address assumes is worse than no guard.

**How.** Sema stamps each access with its bounds policy, its length source and its signedness. `mem/field.rs` and `mem/index/` read those stamps, build the GEP and emit the matching guard. The length classes are on [`length-source.md`](length-source.md). The address-of and the `Shared<T>` view are on [`address-of.md`](address-of.md).

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| Read `a[i]` | `mem/index/read.rs` | `index` |
| Element address | `mem/index/gep.rs` | `compute_index_gep` |
| Field address, in a class or a struct | `mem/index/field_gep.rs` | `cached_struct_field_gep` |
| Field address, in a struct the compiler lays out | `mem/index/field_gep.rs` | `declared_field_addr` |
| Out-of-bounds trap | `mem/index/bounds_trap.rs` | `emit_bounds_trap` |
| `.field`, `?.field` | `mem/field.rs` | `field`, `safe_field` |

## Pipeline of one index access

```text
arr[i]   (HirIndexExpr: check, len_source, idx_signedness)
  │
  ├─ widen_index        zext (KnownNonNeg) or sext
  ├─ discharge_bounds   ──► IndexProof: Bounded(InBounds) | Unbounded { because }
  │       │                  (the guard is emitted here, before the GEP-CSE lookup)
  ├─ gep_shape          flat `T [i]` or typed `[N x T] [0, i]`
  └─ emit_or_reuse_gep  ──► getelementptr (inbounds only with a proof) + load/store
```

`gep.rs` splits into these four named steps, in the order their outputs are
needed. The order matters at one point: the guard is emitted **before** the
GEP-CSE lookup. An `Elided` access could otherwise populate the cache, and a later
`Checked` access to the same GEP would return early and skip its trap.

## Field GEP — `mem/field.rs`

For `obj.field`:

```llvm
%gep = getelementptr inbounds %ClassType, ptr %obj, i32 0, i32 <field_idx>
%val = load <type>, ptr %gep, align <N>
```

`field_idx` comes from the offset in `HirTypeDef::Class.fields`. `align` is
computed through the LLVM data layout. `mem/index/field_gep.rs::cached_struct_field_gep`
reuses the GEP of a repeated access within a block, so a read and a write of the
same field share one `getelementptr`.

### Declared position or physical slot

A field is known by its **declared position**, a `FieldIndex`. LLVM addresses a
**physical slot**, a plain `u32`. Which door turns one into the other depends on who
laid the struct out:

```text
 FieldIndex ──┬─ class, struct ───────────► phys_field_index ───► u32 ─► cached_struct_field_gep
 (declared)   │                             permutation, header
              └─ frame, environment, ─────► declared_field_addr ────────► struct_gep
                 tuple, variant payload     declared order is the slot
```

Passing a declared position of a class straight to a GEP would read another field:
the two types make that a build error.

### Safe field access — `obj?.field`

The result is an entry-block alloca slot, pre-set to the answer for a null
receiver. The guarded branch writes the slot, and the join reloads it as the
`Nullable` result.

```text
entry:   %slot = alloca <Nullable T>
         store <null>, ptr %slot           ; the answer for a null receiver
         %is_null = icmp eq ptr %obj, null
         br i1 %is_null, safe.merge, safe.load
safe.load:
         %val = load <inner> …             ; GEP the field, load it
         store <inner> %val, ptr %slot
         br safe.merge
safe.merge:
         %result = load <Nullable T>, ptr %slot
```

The null test is the kernel's `NullGuard`
(`crates/3-codegen/axle_codegen_llvm_kernel/src/regions/cond_branch/guard.rs`), so the null path
is the branch itself: it reaches the join with the slot untouched, and no block
holds it. The `is_null` branch carries a flipped `NullCheck` weight, since null is
the cold side.

The load sits **after** the branch. That order is what the
`safe_field_reads_the_field_only_under_the_null_guard` test holds. The labels
alone would survive a collapsed guard that dereferenced a null receiver.

## Index GEP — `mem/index/`

For `arr[i]`:

```llvm
%gep = getelementptr inbounds %ElemType, ptr %arr, i64 %i
%val = load <type>, ptr %gep, align <N>
```

The `i32` to `i64` widening is `zext` when `HirIndexExpr.idx_signedness` is
`KnownNonNeg`, and `sext` otherwise. Sema stamps the field once, through
`hir_analyses::arithmetic::index_signedness`: literals that are non-negative, a
for-of induction over a non-negative range, and similar. Codegen emits the cast
without inspecting the shape (CONV-001).

### `inbounds` is carried, not spelled

`discharge_bounds` answers an `IndexProof`, and `element_addr` takes it. There is
no way to reach `inbounds` without a proof:

| `(check, len_source)` | Proof |
|---|---|
| `Checked`, `Const(n)` | the trap's own bounds result, compared against the constant. That is what lets SCEV prove `i < N` and drop the guard in a `for i { buf[i] }` loop |
| `Checked`, `Header` | the trap's bounds result, compared against the loaded length |
| `Checked`, `Unknown` | `Unbounded { because }`. A scalar `HeapOwned<T>` or a raw `ptr<T>` has no length. The address goes out unchecked and unannotated |
| `Elided`, any | `InBounds::assume_static`, naming the sema proof that removed the guard |
| `Waived`, any | `InBounds::assume_static`, naming the author's `unsafe` signature |

The shape and the guard read the **same** `len_source`, not two lookups that
happen to agree. A `Header` guard paired with an `[N x elem]` `inbounds` GEP would
be undefined behaviour rather than a trap, so a mismatch is not expressible.

`element_addr` answers an `Addr`, which carries the address and the element type it
was computed through. The load or store at it cannot ask for a width the
addressing did not use.

### The order of the decisions in one index GEP

`compute_index_gep` takes its decisions in a fixed order, and each row is the
failure the order prevents.

| Decision | Why | Without it |
|---|---|---|
| The index is widened to `i64` before the base is resolved | sema hoists a side-effectful index to its own statement, so the two orders are interchangeable; `i64` is the pointer-arithmetic width | the GEP stays at `i32`, IndVarSimplify keeps the induction `sext`ed, and SCEV and the vectoriser lose the loop |
| The widening cast is cached per block, keyed on opcode and source id | `arr[i] + brr[i]` needs one extension | one redundant cast per access |
| The base follows `plan.addressing`, not the receiver | the same `self.slots` is a copy to read from and a place to write to; a hint names a line a write will reach | a write to a copy, or a hint on a buffer the program never reads |
| The guard is emitted before the GEP lookup | an `Elided` access would otherwise populate the cache | a later `Checked` access to the same GEP returns early and skips its trap |
| The shape reads the same `len_source` as the guard | one field, one decision | a `Header` guard on an `[N x elem]` GEP is undefined behaviour |
| A static array alone is addressed inline (`[0, i]`) | a dynamic `T[]` is an opaque pointer | `[0 x T] [0, i]` walks a zero-sized array into its neighbour |
| A heap buffer with a constant count gets `[N x elem]` | LLVM then sees the typed shape | LoopVectorize turns a strided-store loop into an N-way scatter |
| `types::array_type_of` refuses a count LLVM cannot carry | a truncated count marks later indexes `inbounds` | undefined behaviour instead of a trap |

A hint's GEP carries no `inbounds`, so its cache key is separate from an
`inbounds` GEP of the same base and index; sharing one would hand a hint the
stronger claim it does not make. An `Unbounded` proof is labelled
`LL_UNBOUNDED_INDEX_GEP`, so the one GEP without `inbounds` reads as a
decision rather than an omission.

## Receiver storage — `mem/index/receiver.rs`

`receiver_base_ptr` resolves the pointer the GEP is built on.

The place a receiver names (a binding, a field of an addressable parent, an index place, a dereference, or a computed value) is the `ReceiverForm` that `read::place::receiver_form` unpacks from the node, with one `match` naming every `HirExprKind` and no wildcard, so a new variant breaks the reading surface until it is classified.

`receiver.rs` matches only on the form and emits the address it calls for; it holds no `HirExprKind` arm.

The form serves every receiver, not only an index's: an `arr.length`, a vector
builtin's buffer, a word read, a loop idiom and a field write all reach the same
two doors.

A store (`place_base_ptr`) never falls back to a spilled copy for a receiver
that names storage: a binding addresses its slot, a field recurses into its
parent's storage, an index place takes the shared index GEP.

The question is whether the binding's storage slot **is** the buffer, or merely
**holds its address**. `HirType::slot_holds_buffer_pointer` is the one answer
both this site and the load-cache seeding in `stmt/var_decl.rs` read.

| Receiver type | Slot contains | GEP base |
|---|---|---|
| inline `T[N]` (local) | the buffer itself | the alloca |
| `T[]`, `HeapOwned<T>`, `HeapShared<T>`, `Borrow<T>`, `ArenaRef<T>` | the buffer address | `load ptr` out of the alloca |
| `ptr<T>` (typed raw pointer) | the buffer address | `load ptr` out of the alloca |
| `T[N]` parameter | the caller's buffer address (the ABI) | `load ptr` out of the alloca |

`slot_holds_buffer_pointer` is deliberately wider than `is_pointer_like`, which
answers an **ownership** question. A raw `ptr<T>` owns nothing and is not
pointer-like, yet its slot holds a buffer address. Storage layout and ownership
are separate facts, and one predicate cannot carry both.

A `ptr<T>` receiver reaches the flat GEP shape without a branch of its own. Its
length source is `Unknown`, which means no guard, and `peel_indexable` supplies
`T` as the stride. So `buf[i]` is one `getelementptr`, not the `ptrtoint`, `add`,
`inttoptr` round trip an offset spelling needs. That round trip destroys
provenance for alias analysis.

### The hazard this avoids

Getting the base wrong does not fail loudly. An access that GEPs the slot of a pointer-holding binding reads and writes the stack-resident pointer. A program that writes cells and reads them straight back still agrees with itself, and returns the expected answer, while the pointer is corrupted.

The guard against it has to cross access paths, which is what `tests/samples/compile_pass/unsafe/ptr_index_read.axle` does. The IR-side form is "no `alloca` survives `mem2reg`", pinned by `crates/6-tools/axle_cli/tests/integration/ptr_index_ir.rs`.

## Object headers — `mem/object_header.rs`

Every header field a lowering reads sits at a negative offset from the user
pointer. The `ObjectHeaders` trait is the only way codegen names one:
`array_len_field`, `array_cap_field`, `string_len_field`, `shared_strong_field`.
Each uses the kernel's bounds-checked `FnBuilder::header_slot`, which refuses a
slot wider than the header it walks back through.

`dynamic_array_alloc_base` is the one reading that is not a slot. It returns the
libc allocation base behind a dynamic array's user pointer, the address that
`free` and `realloc` take, without the width a slot would carry.

The accessors sit on the codegen side because every offset names a field of an
Axle object (R-09). The kernel keeps the part that holds for any language: the
refusal of a slot outside its header.

## Bounds guard

The trap block is emitted once, by `emit_bounds_trap`, so every guarded access
branches to the same shape.

For an index into a statically sized inline array `T[N]`, codegen reads the
sema-stamped `HirIndexExpr.check: BoundsCheckPolicy`. When it is `Checked`, codegen
emits a runtime guard before the GEP:

```text
%bad = icmp uge i64 %i, N            ; one unsigned compare covers both bounds
br i1 %bad, label %idx.bounds.panic, label %idx.bounds.ok   ; RuntimeErrorGuard weight
idx.bounds.panic:
  call void @axle_panic_oob(i64 %i, i64 N)
  unreachable
idx.bounds.ok:
  ; the GEP and the load, with the proof above
```

The guard is a single unsigned compare. A negative index sign-extended to `i64`
becomes a huge unsigned value that is at least `N`, and a too-large positive index
is caught directly.

### Elision

`bounds::check_index_access` stamps `Elided` when it proves `0 ≤ idx < N` against
the live range scope. Codegen then emits the bare GEP with no guard, and the proof
is the one in the table above.

Guard: `crates/3-codegen/axle_codegen_lowering/src/mem/tests.rs`, `crates/3-codegen/axle_codegen_llvm_kernel/src/tests/builder/mem/addr_guards.rs` and `crates/6-tools/axle_cli/tests/integration/ptr_index_ir.rs`.

## Reading the code

| Question | Where |
|---|---|
| Field GEP and its cache | `mem/field.rs`, `mem/index/field_gep.rs` |
| Index GEP steps | `mem/index/gep.rs`: `widen_index`, `discharge_bounds`, `gep_shape`, `emit_or_reuse_gep` |
| The proof type | `crates/3-codegen/axle_codegen_llvm_kernel/src/builder/guards/bounds.rs`, `IndexProof` |
| Receiver base | `mem/index/receiver.rs`, `receiver_base_ptr` / `place_base_ptr`; the form in `read/place.rs`, `receiver_form` |
| Header accessors | `mem/object_header.rs` |
| Guard and trap | `mem/index/bounds_trap.rs`, `emit_bounds_trap` |

## See also

- [`length-source.md`](length-source.md) — where the guard reads its length, and the three classes
- [`address-of.md`](address-of.md) — `&place` and the `Shared<T>` payload view
- [`array-layout.md`](array-layout.md) — the header the length and capacity live in
- [`allocation.md`](allocation.md) — the allocations these GEPs index into
- [`../../../sema/analyses/lowering-stamps/signedness.md`](../../../sema/analyses/lowering-stamps/signedness.md) — `idx_signedness`, read by `mem/index`
- [`../../../sema/analyses/lowering-stamps/bounds-and-length.md`](../../../sema/analyses/lowering-stamps/bounds-and-length.md) — the bounds policy stamp

## Limits / Uncabled

Nothing this page describes is unwired: each stamped field it names is read by
the lowerer beside it. The `ptr<T>` index carries no length, so its GEP is the
unchecked `Unbounded` form by design rather than a gap.
