# The `__type_id` RTTI slot — where it lives, its width, its value

**What.** The hidden `__type_id` word a polymorphic class carries, and the three
doors through which every stamp and every read reaches it.

**Why.** `x is T` and trait dispatch both answer "what is this object's concrete
class" from that one word. If a writer and a reader spelled its offset or its
width differently, every case would miss, or a wider load would fold two classes
onto one number. The word is therefore owned by one module, `types/rtti_tag.rs`.

**How.** A class that needs a tag reserves one slot in its struct
(`decl_types::declare_all` places it). An allocation stamps the most-derived
class's tag before its constructor runs. A reader loads the tag through a door
and compares it against constants minted by the same door.

```
normal class   [ __type_id : TAG_KIND | user field 0 | user field 1 | … ]   leading slot
throwable      [ user field 0 | user field 1 | … | __type_id ]              trailing slot
monomorphic    [ user field 0 | user field 1 | … ]                          no slot
struct / enum / coroutine frame                                             no slot
```

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| Slot reservation | `types/decl_types.rs` | `declare_all`, `refuse_colliding_rtti_tags` |
| Slot, constant, stamp | `types/rtti_tag.rs` | `tag_slot_ptr`, `header_tag_ptr`, `rtti_tag_const`, `stamp_tag` |
| Stamp at `new` / launch | `alloc/heap.rs`, `concurrency/launch/constructor_launch.rs` | `construct_into`, the spawn thunk |
| `is` test | `expr/rtti.rs` | `type_check` |
| Trait dispatch and release | `expr/trait_dispatch.rs`, `alloc/trait_drop.rs` | the tag `switch` |

## The doors

| door | answers |
|---|---|
| `tag_slot_ptr` | the slot of a receiver whose concrete class is known — index 0, or the trailing slot for a throwable class |
| `header_tag_ptr` | the slot of a receiver known only through a trait or a base — the object's own address, since every such receiver is a header class (E0609) |
| `rtti_tag_const` | the number, as a constant of the declared width |

`stamp_tag` (the write, `types/rtti_tag.rs`) and `tag_pointer` (the read, `expr/rtti.rs`) both go through them. The write sites are `alloc::heap::construct_into` (a direct `new`, through `construct_into`) and the spawn thunk in `concurrency/launch/constructor_launch.rs`.

The read sites are `expr::rtti::type_check` and trait dispatch (`expr/trait_dispatch.rs`). Trait-typed owned values are released by the same tag dispatch (`alloc/trait_drop.rs`).

## Width

The width is `abi::rtti::TAG_KIND`, a `u32`, named beside `tag_for_name` in `axle_common` and asserted to be that function's own width. A throwable class's trailing slot answers to a different contract and takes `abi::EXCEPTION_CLASS_ID_KIND`: it holds the id the runtime's registry hands back, not a name-derived tag.

The two kinds happen to share a width, which is why each placement reads its own constant. One spelling for both would be the reader's word for it rather than either contract's.

## Value

The value is `axle_common::abi::rtti::tag_for_name`: FNV-1a over the class's qualified name (`"std/io.FileInputStream"`), with `0` reserved so zeroed memory is an instance of nothing (`NO_TAG`). It is **not** the class's `TypeId`.

An object can be built by one compilation and dispatched by another: the standard library compiles each module to its own bitcode blob, and a `TypeId` is a dense index minted in registration order *within* one compilation, so two units would mean different numbers by the same header.

The qualified name is the identity that survives leaving a compilation. It is the same key the TBAA type nodes are built from, for the same reason (`tools/watchdogs/check_no_local_id_in_metadata_label.sh`).

The algorithm is written out in `axle_common` rather than taken from a library
because it is part of the ABI. A blob built by one compiler must dispatch against
a program built by another, so changing it invalidates every `stdlib.bc` already
built.

A throwable class keeps its `TypeId` in the trailing slot instead. The contract:

- the tag is the number of the `TypeId` in the compilation that emits the class, which is also the
  id the runtime's exception-class registry binds to the class name;
- `main`'s prologue registers the `(name, id)` rows in one
  `axle_register_exception_classes` call (`read::class::exception_registrations`);
- `throw` hands that id to the runtime, except for a stdlib exception, which is
  thrown by name (`read::class::stdlib_exception_name`) because its id differs
  between the stdlib build and a user build;
- `catch` resolves through the registry by name, so it crosses units;
- an `is` against a throwable compares the slot to the comparing unit's own
  `TypeId`, which agrees only where both units numbered the class alike.

## Ordering at allocation

The tag is stamped before the constructor runs (`construct_into`). The constructor body can observe the tag through an `is` check, or by passing `self` to a trait-typed parameter whose dispatch switches on it. A later write would be read as uninitialised, or as zero after the memset.

The stamp names the most-derived class, and a `super(...)` chain writes no tag, so one store before the chain is final and a base constructor sees the object's real class.

## Collisions

A hash is not an injection. `decl_types::refuse_colliding_rtti_tags` checks the program's tagged classes for two names landing on one tag, and refuses to build with an internal error naming both classes. Classes stamped `Tagless` have no slot and cannot collide.

Throwable and normal classes are pooled into one comparison, which errs towards refusing a program that would have run, because separating the pools would turn a reader that spans them into a silent wrong dispatch.

## Guards

- `crates/3-codegen/axle_codegen/tests/rtti_tag_width.rs` reads the raw module and
  refuses any stamp, load, `switch` or compare that reaches the slot at a width
  `TAG_KIND` does not declare. LLVM already rejects a *one-sided* width change; the
  gate catches a reader re-spelled consistently.
- `tests/samples/compile_pass/stdlib/io/stdlib_object_dispatches_in_user_code.axle`
  hands a stream the stdlib's blob allocated to a user function typed by the trait,
  and asserts its exit code. That is the cross-unit seam.
- `first_tag_collision` has unit tests in `types/decl_types.rs`.

## See also

- [`type-mapping.md`](type-mapping.md) — the `Repr` each type maps to, and the enum and string representations
- [`field-layout.md`](field-layout.md) — the tag slot is the first physical field a header class has
- [`labels.md`](labels.md) — the `LL_RTTI_TAG_*` and `LL_TRAIT_TAG_LOAD` labels the switches carry
- [`../pipeline/dispatch/routing.md`](../pipeline/dispatch/routing.md) — the `TraitMethod` dispatch that reads the slot

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| The `rtti_tag_width` gate does not read the width of the slot in the emitted class body, only the stamps, loads, switches and compares | Out of scope by the gate's own design: LLVM prints a class body as a bare tuple | a struct-body check in `crates/3-codegen/axle_codegen/tests/rtti_tag_width.rs` once LLVM's named class bodies are read back |
| The collision refusal is exercised on a synthetic pair; no sample in the corpus reaches it | Covered by unit tests on `first_tag_collision` only | a corpus sample whose two class names derive one FNV-1a tag, if a pair is found |
