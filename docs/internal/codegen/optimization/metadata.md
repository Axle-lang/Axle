# LLVM metadata — `!tbaa` + `!range` + `!invariant.load` + `!nonnull` + `!dereferenceable` + `!noundef` + `!align` + `!prof` + `!unpredictable` + `distinct !{}` + fast-math

`axle_codegen_lowering/src/optimization/metadata/{range_md,invariant_md,nonnull_md,dereferenceable_md,noundef_md,branch_weights,unpredictable_md,align_md}.rs` and the `tbaa/` folder beside them — `!node` metadata attached to LLVM instructions. Fast-math is an *intrinsic flag* (lives in `optimization/intrinsics/fast_math.rs`) but listed here because it ships with the same kind of "stamp on the instruction" feel.

**What.** The `!node` metadata codegen attaches to loads, stores and branches: alias classes (`!tbaa`), value bounds (`!range`), immutability (`!invariant.load`), null and definedness claims, alignment, branch weights and fast-math flags.

**Why.** Each node tells LLVM a fact the sema pass proved, so the optimiser can reorder, hoist or vectorise an access it would otherwise have to treat as unknown.

**How.** Each claim is read from a field sema stamped on the HIR and attached to the one instruction it describes. A node that would be wrong is dropped, not guessed.

```text
HIR typed access (field, index, lane, word)
   |  sema stamps AccessBytes (Declared | Reinterpreted | ReinterpretedAligned)
   v
ProgramCodegen::typed_load / store_with(addr, hir_ty, AliasTag)
   |-- AliasTag::FromType  -> !tbaa leaf or struct-path tag, !range, !noundef, !align
   |-- AliasTag::None      -> no metadata; align 1 (load_unaligned / store_unaligned)
   |-- AliasTag::Aligned   -> proven alignment only (load_aligned_to)
   v
post-load stampers: !nonnull, !dereferenceable, !invariant.load, struct-path field tag
```

## Fact table

"Stamped by" names the pass that concluded the fact. A codegen-owned row is a
property of the representation, not a flow fact, so no sema pass writes it.

| Metadata | Emitted on | Licensing fact | Stamped by | Read by |
|---|---|---|---|---|
| `!tbaa` (flat leaf or struct path) | typed `load` / `store` | the `AccessBytes` verdict on the access (`AliasTag`); the struct layout | `hir_analyses::layout::access_bytes` for the verdict; codegen builds the struct node from the layout | `metadata/tbaa/` via `ProgramCodegen::load_with` / `store_with` |
| `!range` (Bool, Char, length) | `typed_load` of a Bool or Char; the length load of a `T[]` header | the representation of the type; the non-negative header count | codegen, from the type representation | `metadata/range_md.rs::attach_for_hir_load`, `attach_int_range` |
| `!nonnull` | a load of a statically non-null pointer | `HirFieldExpr.load_attrs.nonnull`, `HirLocal.load_nonnull` | sema, the nullability proof | `metadata/nonnull_md.rs` |
| `!invariant.load` | a class-id load | the tag is written at allocation and read by no one before | codegen, from the representation | `metadata/invariant_md.rs`, `expr/rtti.rs` |
| `!invariant.group` | the hash-seed store and its loads | a single store in the prologue | codegen (`builtins/hash.rs`) | `metadata/invariant_md.rs` |
| `!dereferenceable(N)` | a field-pointer load of a sized class | the class id; the ABI size | sema stamps the class; codegen reads `TargetData` | `metadata/dereferenceable_md.rs` |
| `!align A` | a pointer-valued `typed_load` | `HirType::loaded_pointer_alignment` (`Shared` only) | sema, through the type classification | `metadata/align_md.rs` |
| `!noundef` | a scalar `typed_load` | the init-at-decl invariant | codegen policy | `metadata/noundef_md.rs` |
| `!prof` `branch_weights` | `br` / `switch` | `HirLoopMeta::trip_count`, `HirProgram::cold_if_arms`; codegen's runtime-guard sites | sema for `LoopContinuation` and `UserColdArm`; codegen for the rest | `metadata/branch_weights.rs` |
| `!unpredictable` | the conditional `br` of an `if` | `HirProgram::unpredictable_branches` | `hir_analyses::loops::unpredictable_branch` | `metadata/unpredictable_md.rs`, via `stmt/if_stmt.rs::attach_hints` |
| `!llvm.loop` (`distinct`) | the latch of a vectorised loop | the loop's `@vectorize` hint | sema, from the hint | `axle_codegen_lowering/src/loops/metadata.rs::attach_loop_metadata` |
| fast-math flags | float `fadd` / `fsub` / `fmul` / `fdiv` / `frem`, lane arithmetic, float compares | `HirFunction.fp_mode`, from `@float` | sema, through the annotation engine | `intrinsics/fast_math.rs::flags_for`, then `Instruction::stamp_fast_math` |

## SSOT — metadata-kind names + the load probe

The metadata-kind names handed to `context.get_kind_id(…)` and the TBAA
node spellings live **once** in `axle_common::abi::llvm_md` — never as
inline literals at the attach site. The constants:

- kind ids — `KIND_TBAA` (`"tbaa"`), `KIND_RANGE` (`"range"`),
  `KIND_NONNULL` (`"nonnull"`), `KIND_NOUNDEF` (`"noundef"`),
  `KIND_INVARIANT_GROUP` (`"invariant.group"`),
  `KIND_INVARIANT_LOAD` (`"invariant.load"`),
  `KIND_DEREFERENCEABLE` (`"dereferenceable"`), `KIND_ALIGN` (`"align"`),
  `KIND_PROF` (`"prof"`), `KIND_UNPREDICTABLE` (`"unpredictable"`), and the
  branch-weights tag `BRANCH_WEIGHTS` (`"branch_weights"`);
- TBAA node names — `TBAA_ROOT` (`"axle_root"`), the per-scalar leaves
  `TBAA_LEAF_{I8,I16,I32,I64,F32,F64,BOOL,CHAR,PTR,UNKNOWN}`, and the
  struct-path descriptor prefix `TBAA_STRUCT_PREFIX` (`"axle_struct"`,
  formatted per **type name** by `labels::ll_tbaa_struct_node`).

Every module under `optimization/metadata/` names a kind from this table and
hands it to the LLVM kernel's `MdBuilder`, which builds the node and attaches it in
one call. The carrier is the LLVM context, taken as a receiver instead of a
`&Context` parameter threaded through every stamper. The stamp is written in one
order: build the operands, build the node, resolve the kind, and attach, with
the kind and the node chosen apart and paired only at the end.

An operand's width is stated where the operand is built, and the door says which
kind of width it is:

| Door | Width it carries | Used for |
|---|---|---|
| `int_operand(kind, v)` | the width the *metadata* is read at | `!align`, `!dereferenceable` and a TBAA offset (`i64`); a loop hint's count (`i32`) |
| `flag(b)` | the `i1` a boolean property carries | a loop hint's flag |
| `int_operand_of_width(bits, v)` | the width the *annotated value* has | `!range` endpoints, read at the loaded type's width |

LLVM reports none of these mismatches: it attaches the node, the module
verifies, and a consumer reads another number or skips the property.
`crates/3-codegen/axle_codegen_llvm_kernel/src/tests/annotate/md_builder.rs` asserts each
width in the printed IR, which is the only place it becomes visible.

The attachers that take a `Value` rather than an instruction reach the load
through the LLVM kernel's `Value::defining_load() -> Option<Instruction>`, which
answers `None` for anything a `load` did not define — a constant, a GEP, an
already-narrowed value. A `!tbaa` / `!range` / `!invariant.load` node is valid
only on the load it describes, so that `None` is a skipped stamp, never a
misplaced one.

## `!tbaa` (Type-Based Alias Analysis)

`optimization/metadata/tbaa/` — on every typed `load` / `store`. It lets LLVM
prove two accesses cannot alias. The folder splits into `class.rs` (alias
classification), `tree.rs` (memoised metadata node cache and attachers) and
`plan.rs` (layout glue).

### Two schemes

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
the subsection below.

### When an access may carry a tag

The tree is flat, so two leaves are always disjoint. The tag is therefore only
true where the program cannot reach the same bytes under a second type.
`axle_i8` is *not* C's `char`: it hangs beside `axle_i32` rather than above it,
so a byte access does not alias a word access. That is exactly the promise a raw
pointer breaks, since `ptr<T>` is the language's reinterpretation tool
([memory/philosophy](../../memory/philosophy.md)). A `u32` written through a
`ptr<u32>` into an `i8[]` and read back byte by byte, tagged as `axle_i32` on the
store and `axle_i8` on the read, let GVN forward the buffer's earlier contents
over a write LLVM had been told could not be there.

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

### What a reinterpreting access does not carry

`ProgramCodegen::{load_with, store_with}` transcribe the verdict. A
reinterpreting load carries **no metadata at all**: not `!tbaa`, not `!range`,
not `!noundef`, not `!align`. The type says how wide the value is and stops
there. Each of those is a claim about storage the program reached through a raw
pointer, which is the one address that may point at anything. A `bool` read out
of a `malloc` buffer is a byte, not a `[0, 2)` the optimiser may fold against.
They are stated together or not at all.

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

### The door refuses the contradiction

The sites are many and the rule is one, so the contradiction is refused at the
door rather than asked of each site. `MdBuilder::stamp_bytes_type` is the LLVM kernel
door a node stating what the bytes hold goes through. It rejects any load or
store that states byte alignment while moving a scalar wider than a byte
(`Instruction::reinterprets_bytes`). That is the shape the unaligned emitters
produce and nothing else does. A back end that narrows the alignment and then
states a type has contradicted itself, and the contradiction is a store the
optimiser may delete. Which LLVM kind carries the claim stays the back end's to
name; what the claim *is* is what the LLVM kernel door knows (R-09).

### Word access into a byte buffer

One unaligned access is not a reinterpretation: a **word access into a byte
buffer** (`getU32BE`, `setU16LE`, …) reads or writes several bytes at once, and
the bytes are still bytes. Every other access to them states the byte's tag. It
goes through its own door, `MdBuilder::stamp_byte_type_on_word`, which takes
only a claim naming a one-byte element and refuses a wider one. The word type
claimed of bytes is exactly the refused contradiction. The tag it carries (the
buffer element's `axle_i8`) keeps a word store from reaching an `i32` or `i64`
field in the optimiser's eyes. A bit writer's accumulator therefore stays in a
register across the store instead of being written back before each one
(`builtins::word`). The door is held by the LLVM kernel test
`test_byte_type_on_word_admits_a_byte_element_and_refuses_a_wider_one`.

### Lane loads and stores

A lane load or store (`T.load(buf, i)`, `v.store(buf, i)`) reads or writes
several elements of `buf` at once. It states the element's tag, the one a
scalar `buf[i]` states, so a lane store aliases the buffer's elements and
nothing of another type. An object field read beside it (a buffer pointer held
in a field included) is not reloaded after it.

`TbaaTree::attach_lane_access` routes a one-byte lane through the word door
above, since a `<32 x i8>` access is `align 1` and wider than a byte, and every
wider lane through the plain door, the access being element-aligned. Whether the
bytes may state a type at all is the buffer's verdict. `access_bytes` stamps it
on the call as `CallEffect::buffer_bytes`, the same stamp an index into that
buffer would carry.

The lane's length reads `CallEffect::buffer_len`, stamped by
`hir_analyses::len_source`, not the declaring local's `static_buf_count`.
`storeCompressed` is an intrinsic call and carries no tag
(`vector_builtins::memory`, `lane_access_alias_tag_ir`).

**A lane access states the element's alignment, not the vector's.** `i` is a
free element index, so the address is `base + i·sizeof(elem)` and its
guaranteed alignment is `gcd(align(base), sizeof(elem))`. Every backing tier
aligns the base to at least the element: `ARRAY_HEADER_SIZE` is a multiple of
16, the array builders hand `aggregates::array::layout::elem_alignment` to the
allocation call, and a static `T[N]` is naturally `alignof(T)`. The gcd is
therefore the element alignment.

- Claiming the *vector* alignment for an arbitrary `i` is unsound:
  `f32x8::load(buf, 1)` is 4-aligned, not 32.
- Claiming `1` is sound but false. It asserts the address may be odd, which a
  strict-align target must legalise against.

The number comes from `elem_alignment`, the same one the allocation promised, so
the access never claims more than the buffer was aligned to. It is written
through the LLVM kernel's *narrowing* door `Instruction::set_alignment`, not the
claiming one (`attributes::align::claimable_align` caps a claim at
`MAX_CLAIMABLE_ALIGN`). A lane type asking for more than the address has is the
opposite direction.

### Struct-path fields

Per user type, a struct node lists every physical field:

```
!{ !"axle_struct.<module>.<name>", leaf0, i64 off0, leaf1, i64 off1, … }
```

The RTTI `__type_id` header is included as its real `i32`. A field access tag
is `!{ struct_node, field_leaf, i64 offset }`. `mem/field.rs::field` (reads) and
The field reads of `mem/field.rs` call `tbaa::field_tbaa_plan(cg, origin,
logical_index)` directly. The writes of `assignment/assign.rs` and
`assignment/inc_dec.rs` reach it through `after_store.rs`
(`attach_field_tbaa_store`), which replaces the flat tag with the field tag. This proves two
things:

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

Every
descriptor is written at the slot the layout **placed** its field in, through
`ProgramCodegen::phys_field_index`, the one logical-to-physical door the field
GEPs also go through. The layout packs a type's fields by descending alignment,
so placement is a permutation of the declaration order. The two lists differ the
moment a field moves. Pairing a physical offset with the declaration-order field
would tag a slot with a type that is not there, and LLVM would then prove a read
disjoint from the very write it aliases.

Any inline-aggregate field (SIMD `Vec`, static array, tuple, `Range`, tagged
`Nullable<scalar>`, inline user struct) makes the whole struct opt back to the
flat scheme. A whole-aggregate access is therefore never falsely disjoined from
a field access. Value structs are held in SSA (`insertvalue` / `extractvalue`),
so path tags fire on heap, arena and borrowed receivers. The field node label
`TBAA_STRUCT_PREFIX` lives in `axle_common::abi::llvm_md`, and the name factory
is `labels::ll_tbaa_struct_node`.

**The node's identity is the declaring module plus the declared name.** This is
load-bearing. A `TypeId` is minted in registration order *within one
compilation*, and this metadata outlives one. The stdlib compiles each `.axle`
module to its own bitcode blob and the blobs are merged, at which point LLVM
unifies TBAA type nodes **by name**. Keyed on the id, `axle_struct.7` named one
class in one module and a different class in another.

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

A bare name is unique only by coincidence. Within one compilation the
coincidence is refereed: `TbaaTree::struct_node` refuses a name already bound to
a different field list, and the second type falls back to the flat scheme,
losing an optimisation rather than asserting a falsehood. Across the merge there
is no referee, so the label carries the module that **declares** the type:
`axle_struct.std/net/httpbody.HttpBody`.

The module is the declaring one, never the compiling one. A class declared in
`std/net` and named from `std/io` is synthesised into the HIR of the module that
*uses* it. Keying on the compiling module would give one type two labels, a
false disjointness and the worse of the two errors. Sema stamps the fact
(`HirProgram::type_modules`, written from the metadata's own module for a
synthesised class and from the compiled source's module for a declared one).
Codegen reads it through `read::class::qualified_name` and derives nothing. A
type sema left unstamped keeps its bare name, which is what a user program's own
classes do: one compilation, one referee.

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

### Guards for raw-pointer accesses

`raw_pointer_access_ir` (in `axle_cli/tests/integration/`) holds both halves
off the two punning samples, `ptr_store_read_back_as_bytes.axle` and the field
variant. The `i8[]` element reads beside them keep their tag, so a fix that
disables the metadata everywhere reddens the contrast rather than passing. The
field-store sample is alone in its file on purpose. Beside another raw write
into the same buffer, the optimiser has an aliasing store in the way and forwards
nothing, so the defect hides and the guard stops being one. The LLVM kernel's own
refusal is held by
`tests::annotate::md_builder::test_stamp_refuses_an_alias_tag_on_an_access_that_states_byte_alignment`,
paired with the admission that keeps it from being "no tags at all".

## `!range` (known bounds)

`optimization/metadata/range_md.rs` — on loads with statically proven bounds:

- Bool loads: `!{i8 0, i8 2}`
- Char loads: `!{i32 0, i32 0x110000}` (Unicode scalar, tightest single-range superset)
- The `[capacity | length]` header's length load (`mem::index::length`):
  `!{i64 0, i64 i64::MAX}`. A count is never negative, whatever buffer the header
  belongs to. The loop header's signed compare and the guard's unsigned one then
  read as the same test.

The RTTI `__type_id` load carries **no** `!range`. Its value is derived from the
class's qualified name (`abi::rtti::tag_for_name`), so it is spread over the
whole `i32` rather than bounded by the program's type count. A `!range` claiming
a bound the tag does not hold is poison that lets LLVM fold away the comparisons
which *are* the `is` check and the dispatch `switch`.

The Bool / Char pair is attached by `attach_for_hir_load`, which
`ProgramCodegen::typed_load` calls for **every** typed load. A field, an array
element, a compound-assignment read and a read through a trait object all state
the same bound, because the bound is a property of how the language stores the
type and not of the site that read it.

`attach_int_range` is the single owner of `!range` well-formedness. It drops,
rather than transcribes, any pair it cannot express as a non-empty forward
interval in the load's width:

- an endpoint at or above `2^bit_width` (a sub-64-bit width) — the full-range
  case, which constrains nothing and whose exclusive endpoint truncates to `0`.
  At `lo == 0` that degenerates to `!{iN 0, iN 0}`, the one form LangRef forbids
  outright;
- `lo >= hi_exclusive` at any width — the empty set (LLVM reads the loaded value
  as poison and folds every dependent path to `unreachable`), and LLVM's wrapping
  form, which no caller here means to state.

Callers therefore hand over the bound they proved and carry no guard of their
own. LLVM then eliminates the redundant checks, such as `if (b > 2)` when `b` is
a bool.

### Why the sema-proved intervals do not ride here

`axle_sema`'s range analysis proves intervals reachable from codegen at a call
argument (`CallEffect::arg_range`) and at a `Div` / `Mod` operand
(`HirArithBinary::div_facts`). They are **not** stamped as `!range`.

- **Every range in this module is a representation invariant.** It holds on
  every execution of the load, which is what `!range` asserts. LLVM is free to
  move a speculatable load, and the metadata travels with it.
- **A `ProvenRange` is not.** It is the converged state of a forward,
  **flow-sensitive** abstract interpretation. It describes the value at one
  program point, on the paths that reach it.
- **Why that excludes `!range`.** Hoisting a load above the branch that
  established such a bound turns a true interval into a false one, and a false
  `!range` is poison that folds every dependent path to `unreachable`.
- **Where those proofs are announced.** Where they are established, through
  `@llvm.assume` (`announce_arg_range` in `expr/args.rs`), which is
  control-dependent by construction.

**The vehicle that would carry a flow-sensitive bound soundly** is LLVM 19+'s
`range(iN lo, iN hi)` **call-site parameter attribute**, scoped to the one call
rather than to the value's definition. A call-site range is not wired. The
constant-range constructor itself is: `axle_codegen_llvm_kernel::annotate::ValueRange`
builds the attribute through `LLVMCreateConstantRangeAttribute`, and the LLVM kernel
states it on a *declaration* only, for a bounded integer parameter or result (see
[`attrs-param.md`](attrs-param.md#range-on-a-bounded-integer-sema-owned-stamp-one-linkage-gate-here)).
That promise is about every caller of a function this program owns, which is why
it is an attribute and not `!range` on a load.

### Why a bounded field's load carries no `!range`

A window declared on a field (`i32<0..28>`) is a fact about the stores that pass
the store check, and a load of the field can see a value that never did: a write
through a raw address or by foreign code, and the zero an object starts with
before any constructor has stored into the field, which a window excluding `0`
does not hold. A false `!range` is poison on every use of the load, so the field
read is left unannotated and only the interval analysis reads the window.

## `!invariant.load`

`optimization/metadata/invariant_md.rs` — on the RTTI class id only, which is
written at allocation and read by no one before.

The contract is not "written once". LangRef lets the optimiser assume the
location holds the same value **at every point where it is dereferenceable**, and
a heap block is dereferenceable from the moment the allocator returns it, before
any initialising store. A word that is written *after* the allocation therefore
breaks the contract on its first store, however rarely it is written.

The dynamic-array length header is that word, so its load carries `!range` and no
`!invariant.load` (`mem/index/length.rs`). With the claim attached, a
zero-filling allocation (`calloc`) let LLVM answer the first length read from the
allocator's zero and delete the header stores behind it; a grown buffer was then
copied with a length of 0.

Two ways to keep the hoisting were weighed and refused:

| Option | Why not |
|---|---|
| `@llvm.invariant.start` on the header after its stores | LLVM reads it only for loads dominated by the call on the same pointer value, so a buffer behind a loop phi or a field gets nothing, and the range it declares must be ended before `free` and `realloc` hand the block on |
| Keep the claim where no grow exists in the program | a length load names an address codegen cannot trace to its allocation, so the restriction cannot be decided at emission, and the zero-forwarding needs no grow at all |

What the claim bought was a header load hoisted out of a loop. Without it the
load is reloaded after any store LLVM cannot prove disjoint, so a counted loop
over a buffer written in its own body keeps its guard; the way back is a fact
stamped by sema per buffer, not a metadata claim. `@llvm.invariant.start` and
`@llvm.invariant.end` stay unemitted.

## `!invariant.group`

`optimization/metadata/invariant_md.rs` — the two hash-seed globals
(`builtins/hash.rs`). The store in `main`'s prologue and every seed load carry
the same group (`axle.hash_seed`), so LLVM may answer a load from that store and
hoist it across calls that may write other memory. The group is the right claim
here and `!invariant.load` is not: the seed *is* written at run time, once; the
group scopes the fact to the load/store pair instead of denying the write.

The ordering half — every read follows the store — is frozen by
`tools/watchdogs/check_hash_seed_before_use.sh`.

String constants carry no `!invariant.load`. Their backing globals are already
emitted `constant` (`expr/leaves/string_literal.rs`), a stronger immutability
guarantee that LLVM already exploits without per-load metadata.

LLVM can hoist these loads out of loops.

## Load metadata catalogue

| Metadata | Module | Emitted on | Soundness |
|---|---|---|---|
| `!nonnull` | `nonnull_md.rs` | loads of statically non-null pointers | sema-stamped field `HirFieldExpr.load_attrs.nonnull` (via `load_abi_attrs`), or `HirLocal.load_nonnull` for locals; never recomputed (CONV-001) |
| `!dereferenceable(N)` | `dereferenceable_md.rs` | field-pointer loads to sized user classes | sema stamps the class id; codegen reads `TargetData::abi_size`, so `N` drifts only toward larger and cannot create UB |
| `!noundef` | `noundef_md.rs` | scalar loads (int / float / ptr) via `typed_load`, gated by `is_scalar_load` | Axle enforces init-at-decl. Aggregate loads carry undef padding, so `!noundef` on them would be UB |
| `!align` | `align_md.rs` | a pointer-valued `typed_load` whose kind proves an alignment | describes the loaded pointer's alignment. Only a `Shared` handle earns it (the shared allocator places the payload in a block it aligns to the allocation alignment, which is what `ProvenAlign::Sixteen` states). Every other pointer kind states none. The verdict is `HirType::loaded_pointer_alignment`, read and never re-derived (CONV-001). LLVM's verifier rejects `!align` on non-pointer loads |

## `!prof` — branch weights

`optimization/metadata/branch_weights.rs` — on `br` / `switch` instructions for
cold and hot patterns. The `BranchProfile` enum catalogues seven sites:

| Profile | Emitted by | Sema input | Description |
|---|---|---|---|
| `ExceptionUnwind` | codegen | none | throw path after `axle_has_exception` poll |
| `RuntimeErrorGuard` | codegen | none | divide-by-zero / OOM / bounds-check / arena trim guards, and the refcount underflow abort: `(1, 2^31)`, see below |
| `LastStrongRelease` | codegen | none | the refcount release arm (dtor + free): `(1 / 1)`, no direction claimed. A uniquely owned object releases every time |
| `LoopContinuation(HirTripCount)` | codegen | `HirLoopMeta::trip_count` | back-edge weight *computed* from the sema trip-count bound, not tabulated. `n` visits give `(n, 1)`; unknown gives 1024; saturates at 1024 |
| `NullCheck` | codegen | none | `??` / `?.` null-check branches (true = cold); weight swapped via `attach_flipped` |
| `UserColdArm` | codegen | `HirProgram::cold_if_arms` | user `if` / `else` arm sema proved always-cold (by exit via throw or cold call, or by position as a fault guard) |
| `ArenaChunkExhausted` | codegen | none | bump pointer overran the chunk, calls the slow path; weight swapped via `attach_flipped` |

**An abort edge is weighed apart from an edge that rejoins.** LLVM's block
frequencies conserve flow, so an edge that leaves the program takes its
probability away from every block after it, once per execution of the guard.

```
 loop body ──► guard ──► abort edge        never rejoins: the flow it takes is gone
                 │
                 └─────► next iteration ─► … ─► code after the loop
```

| Abort weight against a loop weighed `1024:1` | Effect |
|---|---|
| `1:1000` | the loop leaves through its abort more often than not; the code after it is weighed as cold |
| strictly larger than the back-edge weight compounded over three levels of nesting (`2^31` against `1024^3`) | the abort stays negligible however deep the guard sits |

A call after the loop in the first case is a cold call site: the inliner holds
it to the cold threshold, and a small `inlinehint` callee stays out of line.
Which calls fall under it then depends on how many guarded loops precede them,
which a split into codegen units changes.

The arms that rejoin (`UserColdArm`, `ArenaChunkExhausted`) lose nothing
downstream and keep `1:1000`. The guard is
`axle_cli/tests/guarded_loop_call_site_opt.rs`, which reads the optimised IR.

## `!unpredictable` — a branch no predictor can learn

`optimization/metadata/unpredictable_md.rs` — on the conditional `br` of an `if`
that sema stamped as a data-dependent choice
(`HirProgram::unpredictable_branches`, read through
`read::program::branch_predictability` as a `BranchPredictability`; the stamp is
[`hir_analyses::loops::unpredictable_branch`](../../sema/analyses/lowering-stamps/loops-and-calls.md#unpredictable_branch)).
The node is `!{}`: its presence is the claim. It is stamped through
`MdBuilder::stamp` with no operands, which is the whole of the LLVM kernel door.

LLVM reads it in two places, and both matter. `SimplifyCFG` folds a diamond of
cheap arms into a `select` and spends a larger speculation budget on a branch
carrying it, copying the node from the `br` onto the `select` it builds. The x86
conditional-move converter then keeps that `select` a `cmov` instead of turning
it back into a branch, which it prefers when the value sits on a loop-carried
chain. Neither step ever sees the claim unless the lowerer made it on the `br`,
because the `if` reaches LLVM as `br` plus a store into the local's slot and
only becomes a `select` after `mem2reg`.

A hint, never an obligation: on a branch that is in fact predictable it costs a
conditional move where a predicted branch was cheaper, and nothing else. It is
never attached to a branch that also carries a cold-arm weight, since an arm
that leaves the function is not a cheap assignment.

**Sema-stamped profiles**: `UserColdArm` (read by `stmt::if_stmt`) and
`LoopContinuation` (threaded via `HirLoopBuilder::with_trip_count` /
`RangeLoopPlan::trip_count`). All others are codegen-owned.

**LoopContinuation details.** Sema proves two shapes through
`hir_analyses::trip_count`: a literal-bounded `for-of` (exact), a `while` whose
counter steps by a literal against a literal limit (an upper bound, since a `break`
shortens it), and a capacity-doubling `while` behind a positivity floor (a loose
approximation). An unproven bound falls back to `UNKNOWN_LOOP_BACKEDGE_WEIGHT` (1024). That value is
a heuristic default, not a claim.

A proven bound saturates at the same 1024, so a
proven loop is never weighted worse than an unproven one. The constant is
codegen-local by design: sema stamps the *count*, never the weight. That is why
it does not live in `axle_common::limits` with the thresholds the two crates
share. The `do-while`, C-style `for`, and any `while` with unproven growth stay
`Unknown`.

**UserColdArm details.** Sema recognises two grounds. **Exit**: every path
through the arm is a `throw` or an unconditional cold call. **Position**: a
fault guard (`if (P) { fault }` at block open, via `leading_fault_guard`). Only
leading clauses count: a mid-body `if (x == null) { return }` is ordinary
propagation. The stamp is advisory. A wrong or missing value pessimises but
never miscompiles.

## `distinct !{}` — identity-pinned MDNodes

`MdNode::distinct_self_referential` — `!llvm.loop` consumers identify nodes by
*identity*, not by structural equality. LLVM's C API has no `distinct` node builder, so the LLVM kernel mints a
node whose slot 0 is a placeholder string, then patches that slot to the node
itself. The `unsafe` that does it lives in `axle_codegen_llvm_kernel::annotate::MdNode::distinct_self_referential`,
not in `axle_codegen`. It is used by `loops/metadata.rs::attach_loop_metadata`,
The same door would serve any other identity-pinned node (a TBAA-struct
hierarchy, an access group); none is emitted today, and the TBAA root and
struct nodes are plain uniqued nodes.

## Fast-math flags

`optimization/intrinsics/fast_math.rs` holds the bundle stamped on every
float-emitting instruction (`fadd` / `fsub` / `fmul` / `fdiv` / `frem`, plus SIMD
lane arithmetic and float compares). It is driven by `HirFunction.fp_mode`.
`flags_for(mode)` maps the three modes to LLVM `FastMathFlags`:

| `FpMode` | LLVM flags | Effect |
|---|---|---|
| `Strict` | *(none)* | full IEEE 754, no relaxation |
| `Contract` | `contract` | FMA contraction allowed; reassociation forbidden |
| `Fast` | `nnan` `ninf` `nsz` `arcp` `contract` `afn` `reassoc` | every relaxation |

`FpMode::Contract` is the default a function carries when it declares no
`@float(…)`. So the `contract` flag ships on float ops out of the box, which is
what lets the AXPY `a*x + y` shape contract to a single `fma`. `@float(fast)`
and `@float(strict)` select the other two. `@float(contract)` states the default.
The mode is read through the annotation engine.

Two `@float` annotations on one declaration that name different values are an
E0001 conflict (`SemanticError::conflicting_axis_annotation`,
`hir_builder/annotation/report.rs`). Sema refuses the program, so codegen never
sees two modes.

`apply_to_float` stamps `flags_for(mode)` on the instruction backing a float
value, and does nothing when the value is not an instruction (a constant).
`Strict` yields an empty bundle, and `Instruction::stamp_fast_math` returns before
touching the instruction when the bundle is empty
(`axle_codegen_llvm_kernel/src/builder/operators/fp_flags.rs`).

`@float(fast)` is a user-reachable relaxation, which is what makes `nnan` and
`ninf` a correctness concern for anything that classifies floats. Under those
flags LLVM may fold `x != x` and `(x - x) != 0.0` to `false`. A NaN or infinity
predicate written in float arithmetic would then answer "no" for every input,
with nothing going red. The stdlib's `isNaN`, `isFinite` and `isInfinite` read
the encoding instead, so there is no float instruction for a flag to relax
([`../../stdlib/numeric.md`](../../stdlib/numeric.md#ieee-classification-reads-the-encoding)).

## See also

- [`overview.md`](overview.md)
- [`attrs-param.md`](attrs-param.md) — `nonnull` attribute (complement to `!nonnull` metadata)
- [`../../sema/typing/bounds-analysis.md`](../../sema/typing/bounds-analysis.md) — bounds inference (the interval `!range` would consume once it is published as a persistent load-site field)
- [`../../sema/analyses/lowering-stamps/signedness.md`](../../sema/analyses/lowering-stamps/signedness.md) — `HirIndexExpr.idx_signedness`, the stamp the `!range` / `!nonnull` story reads

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Vtable entries as `!invariant.load` | not emitted; gated on virtual dispatch being wired | the trait-dispatch lowering in `expr/trait_dispatch.rs`, once a vtable load exists to annotate |
| The array length header as `!invariant.load` | refused: the header is written after the allocation, which the contract forbids | a per-buffer fact from sema that the load is dominated by the header store |
| Immutable user fields as `!invariant.load` | not emitted; needs a field non-reassignment and no-aliased-write proof, because a field slot is writable through a `Deref` lvalue or an aliased pointer | a sema escape/alias analysis that stamps the load site, read by `optimization/metadata/invariant_md.rs` |
| Scoped `!noalias` | not built | a sema aliasing analysis that stamps the facts it rests on; the tree in `metadata/tbaa/` would carry the scope |
| `!range` on enum tag loads, `!{iN 0, iN n_variants}`, which would make a tag-dispatch jump table bounded | not emitted; `attach_for_hir_load` covers only `bool` and `char` | an arm in `optimization/metadata/range_md.rs::attach_for_hir_load` for the enum tag shape, with the variant count read from the layout the tag belongs to |
| `range(iN lo, iN hi)` call-site parameter attribute, the vehicle for a flow-sensitive bound | not reachable: a ConstantRange attribute the LLVM kernel's `AttrKind` does not expose | `axle_codegen_llvm_kernel::annotate::AttrKind`, then a call-argument stamp from `CallEffect::arg_range` |
