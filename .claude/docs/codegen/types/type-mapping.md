# Type mapping — `HirType` → `Repr`

**What.** The table that turns each Axle type (`HirType`) into the LLVM representation the kernel emits (`Repr`).

**Why.** Every lowerer needs the same answer for a type. Sizes, layouts and ABI shapes are decided in one mapper, so two lowerers cannot disagree about a width.

**How.** `HirTypeMapper::map` matches each variant once. The sections below cover the representations that need more than one line: strings, enums, tags, field order and inline children.

`types/table.rs::HirTypeMapper` — the only place that turns `HirType` into the kernel's `types::Repr<'ctx>`. The mapper is built over `ctx.types()`, the type family of the context the program is emitted into, so a width it names is the width every lowerer names.

## Mapping

| HirType | `Repr` |
|---|---|
| `I8` / `U8`, `I16` / `U16`, `I32` / `U32`, `I64` / `U64` | `IntRepr` (8/16/32/64) |
| `F32` / `F64` | `FloatRepr` |
| `Bool` | `IntRepr(i1)` |
| `Char` | `IntRepr(i32)` (codepoint) |
| `String` | opaque `PointerRepr` (ptr to a length-prefixed UTF-8 payload — see [String representation](#string-representation)) |
| `Unit` | `i8` in a value position (local / field / element); LLVM `void` only in the **return** slot (`callable_fn_type` special-case) |
| `HeapOwned<T>` / `HeapShared<T>` / `HeapWeak<T>` / `Borrow<T>` / `ArenaRef<T>` | opaque `PointerRepr` — **but** `i64` when `T` is a stdlib **handle** class (the `i64`-handle exception, `HirTypeMapper::wraps_handle_class`) |
| `Nullable<T>` | a **tagged `{ i1 present, T value }` struct** when `axle_hir::nullable::is_tagged` holds for `T` — every value primitive, every inline aggregate the type alone names (a tuple, a static `T[N]`, a function value, a SIMD vector), and every value type (`struct` / `enum`) other than a stdlib handle class; otherwise an opaque `PointerRepr` in which `null` is the sentinel. The rule is answered against the id set `HirProgram::tagged_nullable_user_ids` builds — the mapper carries the set because `map` runs with no program in reach, and sema's `param_abi_attrs` asks the same rule so an ABI attribute can never describe a slot the emitter did not emit. A resource-owning value type is refused by sema (`hir_checks::nullable_repr`) — the tagged form has no teardown |
| `Ptr(_)` (raw `ptr` / `ptr<T>` — libc/libm) | opaque `PointerRepr` |
| `Array { elem, size: Static(N) }` | `[N x T]` |
| `Array { elem, size: Dynamic }` | opaque `PointerRepr` (ptr to header + data) |
| `Tuple([T1, T2, ...])` | anonymous `StructRepr` |
| `User(TypeId)` | registered `StructRepr` (Pass 1) — class / struct / enum (see [Enum representation](#enum-representation)); a bare stdlib **handle** class maps to `i64`; a trait maps to an opaque pointer everywhere, and a class or exception to one in parameter position |
| `Range<T>` | anonymous `{ T start, T end, i1 inclusive }` `StructRepr` |
| `Future<T>` | `IntRepr(i64)` — the shared handle ID; `axle_await` consumes it whichever backing the entry holds |
| `Function(sig)` | a bare `ptr` when the signature's ABI is thin (`sig.abi.is_thin()`); otherwise a **fat pointer** `{ ptr code, ptr env }` (`axle_codegen_kernel::types::fat_pointer_type` via `closure_fat_type`) — a closure carrier |
| `Error` | raises `CodegenError::Internal` — sema must replace `Error` placeholders before codegen runs |
| `Vec { elem, lanes }` | `<lanes x elem>` (SIMD) |
| `TypeParam(_)` | placeholder `i8` (template body) |

The `i64`-handle exception: a stdlib class registered as a *handle* type
(a class whose runtime value is an opaque `i64` handle, not a struct
pointer) maps to `i64` both as a bare `User(id)` and when wrapped in
`HeapOwned` / `HeapShared` / `Borrow` / `Nullable` / `ArenaRef`
(`HirTypeMapper::wraps_handle_class`, `table.rs`). `Thread` is one: its value
is the `i64` the launch entry returned.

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
O(1) header load rather than a `strlen` scan. The trailing NUL keeps the
payload a valid C string for the libc calls (`fputs` / `puts` in `Console`)
and C interop; the printf `%s` slot reads the length header instead, so an
interior NUL does not cut the output.

The header's **high bit** (`STRING_STATIC_LEN_TAG` = `1 << 63`) is an
owned-vs-static discriminator. A **literal** global carries it set; a
**heap** buffer from `alloc_string` leaves it clear. `axle_string_free`
reads it and no-ops on a static buffer (`libc::free` on read-only data is
UB); every length reader masks it off. This is what lets ownership
analysis emit a free on **any** `string` value uniformly — a value read
back from a field / array / parameter has lost its static-vs-owned
origin, which no compile-time analysis recovers, so the distinction lives
in the representation. Real byte lengths are `< 2^63`, so the bit is
always free.

Two readers implement the load-bearing `load i64 + and !STRING_STATIC_LEN_TAG`
sequence: the runtime leaf `AxleString::len` / `axle_string_byte_len`
(`axle_runtime::marshal::string_len`, folded `available_externally`
so it inlines at `-O ≥ 2`, see `hir_codegen::optimization::attrs`) for
general FFI-facing code, and the codegen builtin
`hir_codegen::builtins::strings::lower_string_byte_len` (behind `byteLength`;
`__string_byte_len`
in Axle source) for the handful of `std/text` pure-byte hot paths —
`hashStringSeeded` (`std/text/hashing`) and the `HashMap<string, V>`
compare side `__stringEquals` / `__stringEqualsIgnoreCase` /
`__stringCompare` / `__stringHashCode` (`std/text/text`) — that would
otherwise cross the FFI boundary on every `HashMap` probe. The builtin
skips `axle_string_byte_len`'s null guard, which is sound only because
every one of those call sites is typed as a non-nullable `string`
operand (`cmp_strings` in `hir_codegen::ops::cmp::strings` proves it for
`==`); both readers must mask with the exact same constant, since routing
a key's length through the builtin on the hash path and the runtime leaf
on the equality path (or vice-versa) reintroduces the redundant read this
uniformity exists to remove — see `.claude/docs/stdlib/text.md`.

The value is a single pointer — never a `{ ptr, len }` struct — so the
Windows x64 by-value-aggregate ABI is never triggered (that ABI is why a
fat-pointer string is not viable). Two production sites:

- **Literals** — codegen emits an 8-byte-aligned `{ i64 len, [N+1 x i8] }`
  global, with the static tag set in the length word, and hands out a constant
  pointer to the byte field (`hir_codegen::expr::leaves::string_literal`). The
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
  backing integer width (`enum E : i8`, default `i32`).
- **Payload-bearing** → `{ iN tag, [K x iA] storage }`, an inline **tagged
  union**: `storage` is sized to the largest variant's payload and aligned
  to its alignment. The element is the widest integer the alignment admits
  (`i8` / `i16` / `i32` / `i64`), and past 8 bytes a bundle of `i64` lanes —
  LLVM aligns a vector to its size, so a 16-byte payload keeps the alignment
  its variant struct is addressed at. No payload the language admits today is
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

Both shapes are the kernel's **tag-first aggregate**: field 0 is the
discriminant, and whatever follows is the payload the discriminant chooses
between. `axle_codegen_kernel::builder::tagged::tag_first_constant` owns that layout for the
constant case. It refuses a struct with no field 0, a field 0 that is not an
integer, and a tag whose width differs from field 0's, so a producer cannot
assemble a shape the readers do not expect.

### An enum value has one shape, at every point it exists

Every expression that produces an enum produces it in the enum's own layout.
A variant reference (`aggregates::scoped_path`) returns a **constant** of the
named struct — the discriminant in field 0, any payload zeroed — and a
constructor (`aggregates::enum_ctor`) writes the whole aggregate. A nullary
variant of a payload-bearing enum is lowered as an `EnumCtor` rather than a
`ScopedPath`, so that its union is zeroed before the tag is written. There is no
second, "bare tag" representation for a consumer to reconcile.

That is a property of the **producers**, and it is what makes the readers
simple: `unwrap_enum_tag` (`aggregates::enum_tag`) extracts field 0 for the
three sites that want the discriminant rather than the value — `ops::cmp`,
`expr::match_enum`, and the `EnumToInt` cast — and nothing else has to know the
layout at all.

The alternative was tried and is the reason this is written down. When
`scoped_path` handed back the bare `iN`, its value disagreed with its own
stamped type, and every position an enum can cross into owed it a repair: a
call argument, a return slot, an annotated `let`, an assignment, a struct
literal's field. A debt owed by *each* boundary is not payable once — it is
owed again by the next boundary written, and the site that forgets hands a
`{ iN }` slot a bare `iN`. Paying it at the producer is what stops the question
from being asked.

## Pass 1 declare types

User struct/class types are declared in **topological order** at Pass 1 (`decl_types::declare_all`). `struct A { b: B }` resolves `B` before `A`'s body emits.

`declare_all` then refuses a program in which two tagged classes derive to one
runtime tag (see the next section). It returns an internal error naming both
classes, so the build stops instead of an `is` answering true for the wrong class.

## The `__type_id` tag of a normal class is keyed by name, not by `TypeId`

A polymorphic class carries a hidden `__type_id` header at slot 0; a throwable
one carries it trailing, and a class sema proved monomorphic
(`ClassFacts::rtti` is `Tagless`) carries none. `types/rtti_tag.rs` owns the slot's
placement, its **width** and its value, so the allocation that stamps it and
every reader (`x is T`, trait dispatch) cannot drift. Its write sites are
`alloc::heap::stamp_type_id` and `concurrency::thunk`; its read sites are
`expr::rtti::type_check` and trait dispatch. Structs, enums and coroutine
frames carry no tag at all.

Three doors carry that ownership, and between them no lowering site names a
width or an offset of its own:

| door | answers |
|---|---|
| `tag_slot_ptr` | the slot of a receiver whose concrete class is known — index 0, or the trailing slot for a throwable class |
| `header_tag_ptr` | the slot of a receiver known only through a trait or a base — the object's own address, since every such receiver is a header class (E0609) |
| `rtti_tag_const` | the number, as a constant of the declared width |

The width is `abi::rtti::TAG_KIND`, named beside `tag_for_name` and asserted to
be that function's own. A throwable class's trailing slot answers to a different
contract and takes `abi::EXCEPTION_CLASS_ID_KIND`: it holds the id the runtime's
registry hands back, not a name-derived tag. The two happen to share a width,
which is exactly why each placement reads its own constant — one spelling for
both would be the reader's word for it rather than either contract's.

The value is `axle_common::abi::rtti::tag_for_name` — FNV-1a over the class's
qualified name (`"std/io.FileInputStream"`), with `0` reserved so zeroed memory
is an instance of nothing. It is **not** the class's `TypeId`, because an object
can be built by one compilation and dispatched by another: the standard library
compiles each module to its own bitcode blob, and a `TypeId` is a dense index
minted in registration order *within* one compilation, so the two units would
mean different numbers by the same header. The qualified name is the identity
that already survives leaving a compilation — the same key the TBAA type nodes
are built from, for the same reason, and the reason
`check_no_local_id_in_metadata_label.sh` exists.

The algorithm is written out in `axle_common` rather than taken from a library
because it is **ABI**: a blob built by one compiler must dispatch against a program
built by another, so changing it invalidates every `stdlib.bc` already built.

A derivation is not an injection, so `decl_types::declare_all` checks the
program's tagged classes for two names landing on one tag and refuses to build.
A **throwable** class keeps its `TypeId` in the trailing slot, the number
`types/rtti_tag.rs::rtti_tag_value` returns for it. The contract:

- the tag is `TypeId.0` in the compilation that emits the class, which is also
  the id the runtime's exception-class registry binds to the class name;
- `main`'s prologue registers the `(name, id)` rows in one
  `axle_register_exception_classes` call
  (`read::class::exception_registrations`);
- `throw` hands that id to the runtime, except for a stdlib exception, which is
  thrown by name (`read::class::stdlib_exception_name`) because its id differs
  between the stdlib build and a user build;
- `catch` resolves through the registry by name, so it crosses units;
- an `is` against a throwable compares the slot to the comparing unit's own
  `TypeId`, which agrees only where both units numbered the class alike.

The seam is guarded end to end by
`tests/samples/compile_pass/stdlib/io/stdlib_object_dispatches_in_user_code.axle`,
which hands a stream the stdlib's blob allocated to a user function typed by the
trait and asserts its exit code.

The width is guarded separately, by
`crates/3-codegen/axle_codegen/tests/rtti_tag_width.rs`: it reads the raw module
and refuses any stamp, load, `switch` or compare that reaches the slot at a
width `TAG_KIND` does not declare. LLVM's own verifier already rejects a
*one-sided* change — `switch i64` over `i32` labels does not verify. What it
accepts is a reader re-spelled consistently, which reads eight bytes where four
were stamped and makes every case miss; that is the gate's subject.

## Field order is a stamped decision, not the declaration

A type's fields are emitted in the order **sema assigned**, not the order they
were written. `hir_analyses::layout::field_layout` packs each type by descending
alignment and records the permutation in `HirProgram::field_slots`; codegen
reads it and emits the body in slot order.

```text
struct M { a : i8; b : i64; c : i8; }
  as declared   { i8, i64, i8 }   24 bytes, 14 of them padding
  as emitted    { i64, i8, i8 }   16 bytes
```

Three properties hold this together:

- **One translation point.** `HirFieldExpr.index` still counts in declaration
  order everywhere — sema, the synthesised destructor, the stdlib metadata.
  `ProgramCodegen::phys_field_index` is the single place it becomes a slot, and
  it composes two independent displacements: sema's permutation among the user
  fields, then the `__type_id` header in front of all of them. Reading a header
  count off `phys_field_index(ty, 0)` was correct only while the map was a
  shift; `class_header_slots` answers it as a fact instead.
- **Absent means identity.** A type sema declined to permute has no entry, and
  no entry *is* declaration order — so an un-run analysis, or an excluded type,
  lays out exactly as before. A layout optimisation degrades to no optimisation,
  never to a wrong offset.
- **What is excluded, and why.** Stdlib types (layout frozen in the embedded
  `stdlib.bc` — the same exclusion `rtti_layout` makes, for the same reason),
  throwable classes (the runtime's `ExceptionPayload { message@0, type_id@8 }`
  ABI), `async fn` frames (an ABI shared with the coroutine runtime, which
  resumes a frame it did not lay out), classes in an inheritance chain (a base's
  fields are flattened into the child, so one permutation would have to hold for
  both), and anything declared `extern "C" struct` /
  `extern "C" class` — the one exclusion the compiler cannot infer, because a type
  whose offsets C computes looks exactly like any other. See
  [`../../sema/analyses/object-layout.md`](../../sema/analyses/object-layout.md).

## An owned child can live inside its parent

A class-typed field is a pointer to a separate allocation — unless
`hir_analyses::layout::field_inline` proved the child is created by the parent and
never observed apart from it, in which case the parent holds it **by value**:

```text
class Pair { a : Wrap; b : Wrap; }
  as declared   { ptr, ptr }              three allocations, two indirections
  as emitted    { %T.Wrap, %T.Wrap }      one allocation, one cache line
```

`read::class::inlined_child` is the single reader of that decision, and four
sites consult it: `map_field_types` emits the child's struct type instead of a
pointer, `mem::field` returns the GEP instead of loading through it (a class
value *is* its address, so a sub-object's value is its address in the parent),
the assignment path constructs into that GEP instead of allocating, and the
`Free` arm of the statement dispatcher emits nothing for such a field.

Two consequences for this file specifically:

- **Bodies are emitted in topological order.** A Phase-1 opaque struct is a
  perfectly good *pointee*, which is what makes mutual recursion work; it is not
  a member LLVM can size. `decl_types::body_order` walks the inline edges —
  which `field_inline` already proved acyclic — and the payload types of enum
  variants, whose storage is measured from them, so a child's body exists before
  its parent references it.
- **The set is per-program and user-only.** Stdlib types, throwables, async
  frames, `extern "C"` types and anything in a class hierarchy are excluded; an
  absent entry is the pointer field every class had before.

## Caching

Only the declared user types are cached — `user_types`, keyed by the `TypeId`,
holding the `StructRepr` Pass 1 registered. Every other `HirType` is mapped
structurally on each request. Two answers bypass the cache by design: a stdlib
handle class is `i64` and a trait is a pointer, whatever is registered for them.

## See also

- [`naming.md`](naming.md) — qualify / ctor_of / dtor_of
- [`labels.md`](labels.md) — LLVM labels

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A `T \| null` over a resource-owning value type is refused by E0001, because the drop path has no release gated on the present flag | Refused, not represented | A present-flag-gated release form in `memory/drop_insertion`, then the refusal in `types/nullable_repr.rs` lifted |
| The `rtti_tag_width` gate does not read the width of the slot in the emitted class body, only the stamps, loads, switches and compares | Out of scope by the gate's own design | A struct-body check in `crates/3-codegen/axle_codegen/tests/rtti_tag_width.rs` once LLVM's named class bodies are read back |
| The collision refusal in `decl_types::declare_all` is exercised on a synthetic pair; no real program reaches it | Covered by a unit test on `first_tag_collision` only | A corpus sample whose two class names derive one FNV-1a tag, if a pair is found |
| The `STRING_HEADER_SIZE` doc in `axle_common/src/limits.rs` still describes the header's block as a libc allocation | Stale comment outside this page | The doc of `STRING_HEADER_SIZE` in `crates/0-base/axle_common/src/limits.rs` |
