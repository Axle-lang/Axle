# `!tbaa` (Type-Based Alias Analysis)

**What.** The `!tbaa` access tags codegen attaches to typed loads and stores, from the flat per-primitive tree and its struct-path refinement.

**Why.** A tag claims that two accesses never alias, so LLVM may reorder them, and a wrong tag is a miscompile that no verifier catches.

**How.** Sema's `AccessBytes` verdict decides whether an access may carry a tag (`AliasTag`), and codegen takes the leaf or the field tag from it.

`optimization/metadata/tbaa/` — on every typed `load` / `store`. It lets LLVM
prove two accesses cannot alias. The folder splits into `class.rs` (alias
classification), `tree.rs` (memoised metadata node cache and attachers) and
`plan.rs` (layout glue).

## Two schemes

**Flat per-primitive** — the fallback `attach_load` / `attach_store` reach for
any typed access:

```
root
├── axle_i8 / axle_i16 / axle_i32 / axle_i64
├── axle_f32 / axle_f64
├── axle_bool / axle_char
└── axle_ptr (all pointer variants collapse here)
```

An access tag is `!{ leaf, leaf, i64 0 }`. A SIMD `Vec` takes its lane's leaf,
and an inline aggregate (static array, struct value) resolves to `Unknown` and
opts out entirely.

**Path-aware struct fields** (clang's struct-path TBAA) refine a genuine
`obj.field` access whose parent type and byte offset are exactly known. See
[`tbaa-struct-path.md`](tbaa-struct-path.md).

## When an access may carry a tag

The tree is flat, so two leaves are always disjoint. The tag is therefore only true where the program cannot reach the same bytes under a second type. `axle_i8` is *not* C's `char`: it hangs beside `axle_i32` rather than above it, so a byte access does not alias a word access.

That is exactly the promise a raw pointer breaks, since `ptr<T>` is the language's reinterpretation tool ([memory/philosophy](../../memory/philosophy.md)).

A `u32` written through a `ptr<u32>` into an `i8[]` and read back byte by byte, tagged as `axle_i32` on the store and `axle_i8` on the read, let GVN forward the buffer's earlier contents over a write LLVM had been told could not be there.

`AliasTag` (in `tbaa/tree.rs`) answers which accesses may carry a tag. It
answers in refusals only:

| Access | `AliasTag` | `!tbaa` | Alignment claim |
|---|---|---|---|
| named slot (`x`, `obj.f`, `a[i]` of a declared array) | `FromType` | flat or struct-path tag | the pointee type's natural alignment, capped at what allocated storage guarantees |
| access through a raw pointer (`*p`, `p[i]`, `(*p).f` and elements of them), read or write | `None` | none | `align 1` (`load_unaligned` / `store_unaligned`) |
| raw access whose address sema proved aligned | `Aligned` | none | the proven alignment only (`load_aligned_to`) |
| word access into a byte buffer (`getU32BE`, `setU16LE`, …) | byte door | the buffer's one-byte element tag | `align 1` |
| lane load or store (`T.load(buf, i)`) | element tag | the element's tag | the element's alignment (see below) |

The verdict is **the chain's, not the access's**. `(*p).f` addresses the bytes
`p` names whatever the field was declared as.

This is the spelling the FFI
surface is written in: `extern "C" fn f(v : ptr<Vec3>)` reaches its argument as
`(*v).x`.

The classification is sema's: `hir_analyses::layout::access_bytes` stamps an
`AccessBytes` on every field and index access, read and write, walking the
addressing chain once post-order. Codegen reads the stamp:

- `AliasTag::of(bytes)` on a read,
- `AliasTag::of_place` (through `HirLValue::access_bytes`) on a write.

Both halves of one place read the rule from one pass, so they cannot answer it
differently. A node the pass never reached keeps the `Reinterpreted` default,
which states nothing.

## What a reinterpreting access does not carry

`ProgramCodegen::{load_with, store_with}` transcribe the verdict. A reinterpreting load carries **no metadata at all**: not `!tbaa`, not `!range`, not `!noundef`, not `!align`. The type says how wide the value is and stops there.

Each of those is a claim about storage the program reached through a raw pointer, which is the one address that may point at anything. A `bool` read out of a `malloc` buffer is a byte, not a `[0, 2)` the optimiser may fold against. They are stated together or not at all.

The one claim a raw access may still carry is the alignment sema *proved* for
its address: `AccessBytes::ReinterpretedAligned`, which `AliasTag::Aligned`
carries to the load/store door. It states the alignment and nothing about the
bytes.

The bytes may still be read under another type, so there is no alias
tag, no range and no definedness claim. The figure is narrowed a last time at
the boundary through `ProvenAlignment::claim`, so a stamp cannot reach LLVM as
an alignment no allocator on these targets returns.

The stamps a site attaches after the load (the path-aware refinement,
`!nonnull`, `!dereferenceable`) rest on the same premise: the address holds what
its declared type says. They answer the same verdict. `after_store.rs` and
`mem/field.rs` ask `AliasTag::states_the_bytes` before attaching any of them, so
an access never keeps one claim while losing another.

## The door refuses the contradiction

The sites are many and the rule is one, so the contradiction is refused at the door rather than asked of each site. `MdBuilder::stamp_bytes_type` is the LLVM kernel door a node stating what the bytes hold goes through.

It rejects any load or store that states byte alignment while moving a scalar wider than a byte (`Instruction::reinterprets_bytes`). That is the shape the unaligned emitters produce and nothing else does.

A back end that narrows the alignment and then states a type has contradicted itself, and the contradiction is a store the optimiser may delete. Which LLVM kind carries the claim stays the back end's to name; what the claim *is* is what the LLVM kernel door knows (R-09).

## Word access into a byte buffer

One unaligned access is not a reinterpretation: a **word access into a byte buffer** (`getU32BE`, `setU16LE`, …) reads or writes several bytes at once, and the bytes are still bytes. Every other access to them states the byte's tag.

It goes through its own door, `MdBuilder::stamp_byte_type_on_word`, which takes only a claim naming a one-byte element and refuses a wider one. The word type claimed of bytes is exactly the refused contradiction.

The tag it carries (the buffer element's `axle_i8`) keeps a word store from reaching an `i32` or `i64` field in the optimiser's eyes. A bit writer's accumulator therefore stays in a register across the store instead of being written back before each one (`builtins::word`).

The door is held by the LLVM kernel test `test_byte_type_on_word_admits_a_byte_element_and_refuses_a_wider_one`.

## Lane loads and stores

A lane load or store (`T.load(buf, i)`, `v.store(buf, i)`) reads or writes
several elements of `buf` at once. It states the element's tag, the one a
scalar `buf[i]` states, so a lane store aliases the buffer's elements and
nothing of another type. An object field read beside it (a buffer pointer held
in a field included) is not reloaded after it.

`TbaaTree::attach_lane_access` routes a one-byte lane through the word door above, since a `<32 x i8>` access is `align 1` and wider than a byte, and every wider lane through the plain door, the access being element-aligned. Whether the bytes may state a type at all is the buffer's verdict.

`access_bytes` stamps it on the call as `CallEffect::buffer_bytes`, the same stamp an index into that buffer would carry.

The lane's length reads `CallEffect::buffer_len`, stamped by
`hir_analyses::len_source`, not the declaring local's `static_buf_count`.
`storeCompressed` is an intrinsic call and carries no tag
(`vector_builtins::buffers::memory`, `lane_access_alias_tag_ir`).

**A lane access states the element's alignment, not the vector's.** `i` is a free element index, so the address is `base + i·sizeof(elem)` and its guaranteed alignment is `gcd(align(base), sizeof(elem))`.

Every backing tier aligns the base to at least the element: `ARRAY_HEADER_SIZE` is a multiple of 16, the array builders hand `aggregates::array::layout::elem_alignment` to the allocation call, and a static `T[N]` is naturally `alignof(T)`. The gcd is therefore the element alignment.

- Claiming the *vector* alignment for an arbitrary `i` is unsound:
  `f32x8::load(buf, 1)` is 4-aligned, not 32.
- Claiming `1` is sound but false. It asserts the address may be odd, which a
  strict-align target must legalise against.

The number comes from `elem_alignment`, the same one the allocation promised, so the access never claims more than the buffer was aligned to. It is written through the LLVM kernel's *narrowing* door `Instruction::set_alignment`, not the claiming one (`attributes::align::claimable_align` caps a claim at `MAX_CLAIMABLE_ALIGN`).

A lane type asking for more than the address has is the opposite direction.

## Struct-path fields

A field access of a user struct carries a tag per field offset: [`tbaa-struct-path.md`](tbaa-struct-path.md).

## Guards for raw-pointer accesses

`raw_pointer_access_ir` (in `axle_cli/tests/integration/`) holds both halves off the two punning samples, `ptr_store_read_back_as_bytes.axle` and the field variant. The `i8[]` element reads beside them keep their tag, so a fix that disables the metadata everywhere reddens the contrast rather than passing.

The field-store sample is alone in its file on purpose. Beside another raw write into the same buffer, the optimiser has an aliasing store in the way and forwards nothing, so the defect hides and the guard stops being one.

The LLVM kernel's own refusal is held by `tests::annotate::md_builder::test_stamp_refuses_an_alias_tag_on_an_access_that_states_byte_alignment`, paired with the admission that keeps it from being "no tags at all".

## See also

- [`metadata.md`](metadata.md) — the fact table and the other `!node` metadata
- [`tbaa-struct-path.md`](tbaa-struct-path.md) — the per-field refinement of the flat tags described here
