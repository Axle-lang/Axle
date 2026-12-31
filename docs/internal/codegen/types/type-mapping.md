# Type mapping — `HirType` → `Repr`

**What.** The table that turns each Axle type (`HirType`) into the LLVM representation the LLVM kernel emits (`Repr`).

**Why.** Every lowerer needs the same answer for a type. Sizes, layouts and ABI shapes are decided in one mapper, so two lowerers cannot disagree about a width.

**How.** `HirTypeMapper::map` matches each variant once. The sections below cover the representations that need more than one line: strings and enums in full, and the RTTI slot and struct layout on their own pages.

`types/table.rs::HirTypeMapper` — the only place that turns `HirType` into the LLVM kernel's `types::Repr<'ctx>`. The mapper is built over `ctx.types()`, the type family of the context the program is emitted into, so a width it names is the width every lowerer names.

## Mapping

| HirType | `Repr` |
|---|---|
| `I8` / `U8`, `I16` / `U16`, `I32` / `U32`, `I64` / `U64` | `IntRepr` (8/16/32/64) |
| `F32` / `F64` | `FloatRepr` |
| `Bool` | `IntRepr(i1)` |
| `Char` | `IntRepr(i32)` (codepoint) |
| `String` | opaque `PointerRepr` (ptr to a length-prefixed UTF-8 payload — see [String representation](#string-representation)) |
| `Unit` | `i8` in a value position (local / field / element); LLVM `void` only in the **return** slot (`callable_fn_type` special-case) |
| `HeapOwned<T>` / `HeapShared<T>` / `Borrow<T>` / `ArenaRef<T>` | opaque `PointerRepr` — **but** `i64` when `T` is a stdlib **handle** class (the `i64`-handle exception, `HirTypeMapper::wraps_handle_class`) |
| `HeapWeak<T>` | opaque `PointerRepr` |
| `Bounded { base, .. }` | the `Repr` of `base`: a window narrows the values, not the width |
| `TraitObject { trait_id, .. }` | as the trait's `User` id: an opaque pointer |
| `Nullable<T>` | a **tagged `{ i1 present, T value }` struct** when `T` is tagged, otherwise an opaque `PointerRepr` in which `null` is the sentinel (see [Tagged nullable](#tagged-nullable)) |
| `Ptr(_)` (raw `ptr` / `ptr<T>` — libc/libm) | opaque `PointerRepr` |
| `Array { elem, size: Static(N) }` | `[N x T]` |
| `Array { elem, size: Dynamic }` | opaque `PointerRepr` (ptr to header + data) |
| `Tuple([T1, T2, ...])` | anonymous `StructRepr` |
| `User(TypeId)` | registered `StructRepr` (Pass 1) — class / struct / enum (see [Enum representation](#enum-representation)); a bare stdlib **handle** class maps to `i64`; a trait maps to an opaque pointer everywhere, and a class or exception to one in parameter position |
| `Range<T>` | anonymous `{ T start, T end, i1 inclusive }` `StructRepr` |
| `Future<T>` | `IntRepr(i64)` — the shared handle ID; `axle_await` consumes it whichever backing the entry holds |
| `Function(sig)` | a bare `ptr` when the signature's ABI is thin (`sig.abi.is_thin()`); otherwise a **fat pointer** `{ ptr code, ptr env }` (`axle_codegen_llvm_kernel::types::fat_pointer_type` via `closure_fat_type`) — a closure carrier |
| `Error` | raises `CodegenError::Internal` — sema must replace `Error` placeholders before codegen runs |
| `Vec { elem, lanes }` | `<lanes x elem>` (SIMD) |
| `TypeParam(_)` | placeholder `i8` (template body) |

The `i64`-handle exception: a stdlib class registered as a *handle* type
(a class whose runtime value is an opaque `i64` handle, not a struct
pointer) maps to `i64` both as a bare `User(id)` and when wrapped in
`HeapOwned` / `HeapShared` / `Borrow` / `Nullable` / `ArenaRef`
(`HirTypeMapper::wraps_handle_class`, `table.rs`). `Thread` is one: its value
is the `i64` the launch entry returned.

## Tagged nullable

A `Nullable<T>` is a tagged `{ i1 present, T value }` struct when `axle_hir_core::ty::nullable::is_tagged` holds for `T`: every value primitive, every inline aggregate the type alone names (a tuple, a static `T[N]`, a function value, a SIMD vector), every task handle (`Future<T>`), and every value type (`struct` / `enum`) other than a stdlib handle class.

A handle class's `T | null` is the `i64` of the handle, as above. Otherwise it is an opaque `PointerRepr` in which `null` is the sentinel.

A task handle could spend `0`, which numbers no task. It takes the flag all the same, so that `null` has two forms and no reader meets a third.

Where the pair comes from, for a value that enters a slot:

| The value | What sema writes | What codegen stores |
|---|---|---|
| a `T` | a `NullableWrap` cast to the slot's type | `{ true, value }` |
| `null`, into a tagged slot | the same cast over the literal | `{ false, undef }` |
| `null`, into an address slot | the bare literal | the null address |
| a `T \| null` | nothing | the value as it is |

The cast is written by `wrap_for_nullable_slot`, whatever the slot is: a variable, a field, an array slot, an argument. The `null` pattern reads the flag of a pair and the address of anything else.

The rule is answered against the id set `HirProgram::tagged_nullable_user_ids` builds. The mapper carries the set because `map` runs with no program in reach, and sema's `param_abi_attrs` asks the same rule, so an ABI attribute can never describe a slot the emitter did not emit.

A resource-owning value type is refused by sema (`hir_checks/types/nullable_repr.rs`), because the tagged form has no teardown.

## String representation

A `string` is a single pointer to the **bytes** of a length-prefixed,
NUL-terminated UTF-8 payload:

```text
        ptr - STRING_HEADER_SIZE        ptr (the string value)
        ↓                               ↓
        [ i64 byte-length ] [ b0 b1 … b(n-1) ] [ NUL ]
```

The `i64` byte length lives in the 8 bytes immediately before the data
(`axle_common::limits::STRING_HEADER_SIZE` = 8, so the header sits at
`ptr - STRING_HEADER_SIZE`), so `length` / `byteAt` / `as_str` are an
O(1) header load rather than a `strlen` scan.

The trailing NUL keeps the
payload a valid C string for the libc calls (`fputs` / `puts` in `Console`)
and C interop; the printf `%s` slot reads the length header instead, so an
interior NUL does not cut the output.

The header's **high bit** (`STRING_STATIC_LEN_TAG` = `1 << 63`) is an
owned-vs-static discriminator. A **literal** global carries it set; a
**heap** buffer from `alloc_string` leaves it clear.

`axle_string_free`
reads it and no-ops on a static buffer (`libc::free` on read-only data is
UB); every length reader masks it off.

This is what lets ownership
analysis emit a free on **any** `string` value uniformly — a value read
back from a field / array / parameter has lost its static-vs-owned
origin, which no compile-time analysis recovers, so the distinction lives
in the representation. Real byte lengths are `< 2^63`, so the bit is
always free.

Two readers implement the load-bearing `load i64 + and !STRING_STATIC_LEN_TAG`
sequence: the runtime leaf `AxleString::len` / `axle_string_byte_len`
(`axle_runtime::marshal::string_len`, folded `available_externally`
so it inlines at `-O ≥ 2`, see `axle_codegen_lowering::optimization::attrs`) for
general FFI-facing code.

The codegen builtin
`axle_codegen_lowering::builtins::strings::lower_string_byte_len` (behind `byteLength`;
`__string_byte_len`
in Axle source) for the handful of `std/text` pure-byte hot paths —
`hashStringSeeded` (`std/text/hashing`) and the `HashMap<string, V>`
compare side `__stringEquals` / `__stringEqualsIgnoreCase` /
`__stringCompare` / `__stringHashCode` (`std/text/text`) — that would
otherwise cross the FFI boundary on every `HashMap` probe.

The builtin
skips `axle_string_byte_len`'s null guard, which is sound only because
every one of those call sites is typed as a non-nullable `string`
operand (`cmp_strings` in `axle_codegen_lowering::ops::cmp::strings` proves it for
`==`); both readers must mask with the exact same constant, since routing
a key's length through the builtin on the hash path and the runtime leaf
on the equality path (or vice-versa) reintroduces the redundant read this
uniformity exists to remove — see `docs/internal/stdlib/text.md`.

The value is a single pointer — never a `{ ptr, len }` struct — so the
Windows x64 by-value-aggregate ABI is never triggered (that ABI is why a
fat-pointer string is not viable). Two production sites:

- **Literals** — codegen emits an 8-byte-aligned `{ i64 len, [N+1 x i8] }`
  global, with the static tag set in the length word, and hands out a constant
  pointer to the byte field (`axle_codegen_lowering::expr::leaves::string_literal`). The
  header-less `intern_cstring` path (printf format strings, panic messages) is a
  distinct Rust type, `CStringPtr`: it does not widen into a `Value`, so it can
  be handed only to a C call (through `CStringPtr::as_c_arg`) and never reaches a
  slot that expects a `string`, whose `value - 8` would then read garbage.
- **Runtime-produced** strings (concatenation, `int`/`float`/`bool`/`char`
  → string conversions, native returns, exception messages) are heap
  allocated by `alloc_string_uninit` in `ffi/marshal/mod.rs`,
  the one owner of the `[ i64 len | bytes | NUL ]` layout. The block comes from
  the thread-local string-buffer recycler (`string_cache::axle_string_pool_alloc`),
  and its size class is `STRING_ALLOC_OVERHEAD_BYTES` beyond the payload.
  `axle_string_free` returns the buffer to that recycler at
  `ptr - STRING_HEADER_SIZE`; it is not a `libc::free`. See
  [`../../memory/tiers/dynamic-arrays.md`](../../memory/tiers/dynamic-arrays.md)
  for how this interacts with `string[]` storage.

## Enum representation

An `enum` is a **value type** — never heap-allocated (`decl_types::enum_body`):

- **Payload-free** (every variant nullary) → `{ iN }`, where `iN` is the
  backing integer width (`enum E as i8`, default `i32`).
- **Payload-bearing** → `{ iN tag, [K x iA] storage }`, an inline **tagged
  union**: `storage` is sized to the largest variant's payload and aligned
  to its alignment. The element is the widest integer the alignment admits
  (`i8` / `i16` / `i32` / `i64`), and past 8 bytes a bundle of `i64` lanes —
  LLVM aligns a vector to its size, so a 16-byte payload keeps the alignment
  its variant struct is addressed at.

  No payload the language admits today is
  aligned past 8 bytes (a vector payload is refused), so the lane branch is
  held by the unit test of `union_storage::storage_lanes` alone. A variant's
  payload is addressed by
  GEPing the variant's field struct off the storage pointer (opaque pointers
  make the reinterpret free). Construction (`aggregates::enum_ctor`) stores
  the tag then each field; `match` destructuring (`expr::match_enum`) loads
  them back; an owning (`string`) field is freed by a tag-keyed
  `DropEnumPayload` at scope exit (`stmt::drop_enum`). See
  [`../lowering/memory.md`](../lowering/memory.md).
- The write and read sides share one `VariantPayload` from
  `aggregates::enum_layout::variant_payload_struct`: `layout` (the struct a GEP
  goes through) and `field_types` (the load type per field), both built from the
  declared field types so the two sides agree.

Both shapes are the LLVM kernel's **tag-first aggregate**: field 0 is the discriminant, and whatever follows is the payload the discriminant chooses between. `axle_codegen_llvm_kernel::types::tag_first_constant` owns that layout for the constant case.

It refuses a struct with no field 0, a field 0 that is not an integer, and a tag whose width differs from field 0's, so a producer cannot assemble a shape the readers do not expect.

### An enum value has one shape, at every point it exists

Every expression that produces an enum produces it in the enum's own layout. A variant reference (`aggregates::scoped_path`) returns a **constant** of the named struct — the discriminant in field 0, any payload zeroed — and a constructor (`aggregates::enum_ctor`) writes the whole aggregate.

A nullary variant of a payload-bearing enum is lowered as an `EnumCtor` rather than a `ScopedPath`, so that its union is zeroed before the tag is written. There is no second, "bare tag" representation for a consumer to reconcile.

That is a property of the **producers**, and it is what makes the readers
simple: `unwrap_enum_tag` (`aggregates::enum_tag`) extracts field 0 for the
three sites that want the discriminant rather than the value — `ops::cmp`,
`expr::match_enum`, and the `EnumToInt` cast — and nothing else has to know the
layout at all.

The alternative was tried and is the reason this is written down. When `scoped_path` handed back the bare `iN`, its value disagreed with its own stamped type, and every position an enum can cross into owed it a repair: a call argument, a return slot, an annotated `let`, an assignment, a struct literal's field.

A debt owed by *each* boundary is not payable once — it is owed again by the next boundary written, and the site that forgets hands a `{ iN }` slot a bare `iN`. Paying it at the producer is what stops the question from being asked.

## Pass 1 declare types

Every user type is declared opaque first, then `decl_types::declare_all` fills the bodies. `decl_types::body_order` puts a child's body first only where its **size is needed**: a child inlined in its parent, and a user type carried by an enum payload. A pointer field needs no order.

`declare_all` then refuses a program in which two tagged classes derive to one
runtime tag. It returns an internal error naming both classes, so the build stops
instead of an `is` answering true for the wrong class. See
[`rtti-tag.md`](rtti-tag.md).

## The `__type_id` tag of a normal class is keyed by name, not by `TypeId`

The slot, its width and its value are owned by `types/rtti_tag.rs`, and the page for them is [`rtti-tag.md`](rtti-tag.md).

In short: a polymorphic class holds a hidden `__type_id` word, its value is the FNV-1a hash of its qualified name, and every stamp and every read goes through three doors (`tag_slot_ptr`, `header_tag_ptr`, `rtti_tag_const`), so no lowering site spells a width or an offset of its own.

## Field order is a stamped decision, not the declaration

Sema permutes each type's fields by descending alignment, and codegen emits the
body in the stamped slot order. The page is [`field-layout.md`](field-layout.md),
which also carries the exclusions and the one translation point,
`ProgramCodegen::phys_field_index`.

## An owned child can live inside its parent

A class-typed field is a pointer to a separate allocation, unless sema proved the
child is created by the parent and never observed apart from it. Then the parent
holds the child **by value**. `read::class::inlined_child` is the single reader of
that decision. The page is [`field-layout.md`](field-layout.md).

## Caching

Only the declared user types are cached — `user_types`, keyed by the `TypeId`,
holding the `StructRepr` Pass 1 registered. Every other `HirType` is mapped
structurally on each request. Two answers bypass the cache by design: a stdlib
handle class is `i64` and a trait is a pointer, whatever is registered for them.

## See also

- [`naming.md`](naming.md) — qualify / ctor_of / dtor_of
- [`labels.md`](labels.md) — LLVM labels
- [`rtti-tag.md`](rtti-tag.md) — the `__type_id` slot in full
- [`field-layout.md`](field-layout.md) — the field permutation and inline children in full

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A `T \| null` over a resource-owning value type is refused by E0001, because the drop path has no release gated on the present flag | Refused, not represented | A present-flag-gated release form in `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion`, then the refusal in `crates/2-sema/axle_sema_passes/src/hir_checks/types/nullable_repr.rs` lifted |
| The `STRING_HEADER_SIZE` doc in `axle_common/src/limits.rs` still describes the header's block as a libc allocation | Stale comment outside this page | The doc of `STRING_HEADER_SIZE` in `crates/0-base/axle_common/src/limits.rs` |
