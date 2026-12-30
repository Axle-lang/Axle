# Struct-path TBAA for user fields

**What.** The per-field `!tbaa` tags of a user struct: one struct node per declaring type, and one tag per field offset.

**Why.** Two fields at distinct offsets never alias, which the flat per-primitive tree cannot express.

**How.** `tbaa/tree.rs` builds and memoises the nodes, and the field-load and field-store paths replace the flat tag with the field tag.

Per user type, a struct node lists every physical field:

```
!{ !"axle_struct.<module>.<name>", leaf0, i64 off0, leaf1, i64 off1, … }
```

The RTTI `__type_id` header is included as its real `i32`. A field access tag
is `!{ struct_node, field_leaf, i64 offset }`. The field reads of `mem/field.rs`
call `tbaa::field_tbaa_plan(cg, origin, logical_index)` directly. The writes of
`assignment/assign.rs` and `assignment/inc_dec.rs` reach it through
`after_store.rs` (`attach_field_tbaa_store`), which replaces the flat tag with
the field tag.

This proves two things:

- **field disjointness.** `A.x @0` and `A.y @8` are distinct offsets of the same
  struct node, so a loop reading one field and writing another may reorder, CSE
  or vectorise.
- **containment.** The access type is the *scalar leaf*, so the field still
  may-alias a plain scalar access of the same type, and a whole-struct access
  aliases every field under it.

**Soundness.** A wrong tree miscompiles silently, and `verify()` does not catch
it. A struct node is built only when every physical field is a single known
scalar or pointer slot (`tbaa::class::leaf_label`), and the LLVM slot count
matches the layout reconstructed from the class's facts:

- a leading `__type_id` header for a `Tagged` class,
- a trailing tag for a throwable,
- no tag slot at all for a `Tagless` one, so "no header" is never read as
  "trailing tag".

Offsets come from the same `TargetData` oracle the field GEPs use.

Every descriptor is written at the slot the layout **placed** its field in, through `ProgramCodegen::phys_field_index`, the one logical-to-physical door the field GEPs also go through. The layout packs a type's fields by descending alignment, so placement is a permutation of the declaration order.

The two lists differ the moment a field moves. Pairing a physical offset with the declaration-order field would tag a slot with a type that is not there, and LLVM would then prove a read disjoint from the very write it aliases.

Any inline-aggregate field (SIMD `Vec`, static array, tuple, `Range`, tagged `Nullable<scalar>`, inline user struct) makes the whole struct opt back to the flat scheme. A whole-aggregate access is therefore never falsely disjoined from a field access.

Value structs are held in SSA (`insertvalue` / `extractvalue`), so path tags fire on heap, arena and borrowed receivers. The field node label `TBAA_STRUCT_PREFIX` lives in `axle_common::abi::llvm_md`, and the name factory is `labels::ll_tbaa_struct_node`.

**The node's identity is the declaring module plus the declared name.** This is load-bearing. A `TypeId` is minted in registration order *within one compilation*, and this metadata outlives one.

The stdlib compiles each `.axle` module to its own bitcode blob and the blobs are merged, at which point LLVM unifies TBAA type nodes **by name**. Keyed on the id, `axle_struct.7` named one class in one module and a different class in another.

The merged module then
declared two unrelated accesses to be the same type, and every optimisation
above `-O1` believed it. The result was a field read answering with another
object's bytes: nothing `module.verify()` can see, and a corrupted heap several
allocations later.

`labels::ll_tbaa_struct_node` therefore takes a `&str`, which makes the id
mistake unwritable. The check
[`check_no_local_id_in_metadata_label.sh`](/tools/watchdogs/check_no_local_id_in_metadata_label.sh)
holds both halves: no metadata-node factory takes an integer, and the prefix has
one producer.

A bare name is unique only by coincidence. Within one compilation the coincidence is refereed: `TbaaTree::struct_node` refuses a name already bound to a different field list, and the second type falls back to the flat scheme, losing an optimisation rather than asserting a falsehood.

Across the merge there is no referee, so the label carries the module that **declares** the type: `axle_struct.std/net/httpbody.HttpBody`.

The module is the declaring one, never the compiling one. A class declared in `std/net` and named from `std/io` is synthesised into the HIR of the module that *uses* it. Keying on the compiling module would give one type two labels, a false disjointness and the worse of the two errors.

Sema stamps the fact (`HirProgram::type_modules`, written from the metadata's own module for a synthesised class and from the compiled source's module for a declared one). Codegen reads it through `read::class::qualified_name` and derives nothing.

A type sema left unstamped keeps its bare name, which is what a user program's own classes do: one compilation, one referee.

Two guards hold this. `tbaa_type_identity_ir.rs` reads the raw `-O0` module of
the chunked loopback sample and refuses any struct node spelled with a stdlib
class's bare name. The discriminator itself is the bare-name spelling, since the
collision alone would redden nothing while the stdlib class names stay distinct.

The end-to-end half is `tests/samples/compile_pass/net/http_loopback_*.axle`,
rebuilt at `-O3` by `tbaa_o3.rs`. The HTTP client's message parser lives in one
stdlib module and the classes it answers with live in another, so a real exchange
proves that a class built in one compiled module reads correctly in the next.

The gain concentrates on array-heavy code, and is largest where the accesses are
SIMD-able.

## See also

- [`tbaa.md`](tbaa.md) — when an access may carry a tag at all, which decides whether this refinement is reached
- [`metadata.md`](metadata.md) — the fact table of the `!node` metadata
