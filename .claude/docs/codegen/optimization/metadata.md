# LLVM metadata — `!tbaa` + `!range` + `!invariant.load` + `!nonnull` + `!dereferenceable` + `!noundef` + `!align` + `!prof` + `distinct !{}` + fast-math

`hir_codegen/optimization/metadata/{tbaa,range_md,invariant_md,nonnull_md,dereferenceable_md,noundef_md,branch_weights,align_md}.rs` — `!node` metadata attached to LLVM instructions. Fast-math is an *intrinsic flag* (lives in `optimization/intrinsics/fast_math.rs`) but listed here because it ships with the same kind of "stamp on the instruction" feel.

## SSOT — metadata-kind names + the load probe

The metadata-kind names handed to `context.get_kind_id(…)` and the TBAA
node spellings live **once** in `axle_common::abi::llvm_md` — never as
inline literals at the attach site. The constants:

- kind ids — `KIND_TBAA` (`"tbaa"`), `KIND_RANGE` (`"range"`),
  `KIND_NONNULL` (`"nonnull"`), `KIND_NOUNDEF` (`"noundef"`),
  `KIND_INVARIANT_LOAD` (`"invariant.load"`),
  `KIND_DEREFERENCEABLE` (`"dereferenceable"`), `KIND_ALIGN` (`"align"`),
  `KIND_PROF` (`"prof"`), and the branch-weights tag `BRANCH_WEIGHTS`
  (`"branch_weights"`);
- TBAA node names — `TBAA_ROOT` (`"axle_root"`), the per-scalar leaves
  `TBAA_LEAF_{I8,I16,I32,I64,F32,F64,BOOL,CHAR,PTR,UNKNOWN}`, and the
  struct-path descriptor prefix `TBAA_STRUCT_PREFIX` (`"axle_struct"`,
  formatted per **type name** by `labels::ll_tbaa_struct_node`).

Every module under `optimization/metadata/` names a kind from this table and
hands it to the kernel's `MdBuilder`, which builds the node and attaches it in
one call. That carrier is the LLVM context, taken as a receiver instead of a
`&Context` parameter threaded through every stamper, which is how a module
whose whole subject is `!range` ends up naming no LLVM plumbing. It also removes the
order the stamp used to spell out: build the operands, build the node, resolve
the kind, attach, with the kind and the node chosen apart and paired only at the
end.

An operand's width is stated where the operand is built, and the door says which
kind of width it is. `int_operand` takes the width the *metadata* is read at
(`i64` for `!align`, `!dereferenceable` and a TBAA offset, `i32` for a loop
hint's count), `flag` the `i1` a loop hint's boolean property carries, and
`int_operand_of_width` the width the *annotated value* has — `!range`'s
endpoints, which are read at the loaded type's width and state a different
interval if minted one width off. LLVM reports none of these: it attaches the
node, the module verifies, and a consumer reads another number or skips the
property. `crates/3-codegen/axle_codegen_kernel/src/tests/md_builder.rs` asserts
each width in the printed IR, which is the only place it becomes visible.

The attachers that take a `Value` rather than an instruction reach the load
through the kernel's `Value::defining_load() -> Option<Instruction>`, which
answers `None` for anything a `load` did not define — a constant, a GEP, an
already-narrowed value. A `!tbaa` / `!range` / `!invariant.load` node is valid
only on the load it describes, so that `None` is a skipped stamp, never a
misplaced one.

## `!tbaa` (Type-Based Alias Analysis)

`optimization/metadata/tbaa/` — on every typed `load`/`store`. Lets LLVM
prove two accesses can't alias. Two layered schemes; the folder splits
into `class.rs` (alias classification), `tree.rs` (memoised metadata node
cache + attachers), `plan.rs` (layout glue).

**Flat per-primitive** — the fallback `attach_load` / `attach_store`
reach for any typed access:
```
root
├── axle_i8 / axle_i16 / axle_i32 / axle_i64
├── axle_f32 / axle_f64
├── axle_bool / axle_char
└── axle_ptr (all pointer variants collapse here)
```
An access tag is `!{ leaf, leaf, i64 0 }`; a SIMD `Vec` takes its lane's
leaf; an inline aggregate (static array, struct value) resolves to
`Unknown` and opts out entirely.

**The tree is flat, so two leaves are always disjoint — and the tag is only
true where the program cannot reach the same bytes under a second type.**
`axle_i8` is *not* C's `char`: it hangs beside `axle_i32` rather than above
it, so a byte access does not alias a word access. That is exactly the
promise a raw pointer breaks, `ptr<T>` being the language's reinterpretation
tool ([memory/philosophy](../../memory/philosophy.md)): a `u32` written
through a `ptr<u32>` into an `i8[]` and read back byte by byte tagged the
store `axle_i32` and the read `axle_i8`, and GVN forwarded the buffer's
earlier contents over a write LLVM had been told could not be there.

`AliasTag` (in `tbaa/tree.rs`) answers which accesses may carry a tag, and it
answers in refusals only: `None` for an access reached through a raw pointer —
`*p`, `p[i]`, `(*p).f` and an element of any of them, on the write side, on
the read side and for the read half of a read-modify-write; `FromType` for
every named slot. The verdict is **the chain's, not the access's**: `(*p).f`
addresses the bytes `p` names whatever the field was declared as, which is the
spelling the FFI surface is written in (`extern "C" fn f(v : ptr<Vec3>)`
reaches its argument as `(*v).x`).

The classification is sema's: `hir_analyses::access_bytes` stamps an
`AccessBytes` on every field and index access, read and write, walking the
addressing chain once post-order, and codegen reads the stamp —
`AliasTag::of(bytes)` on a read, `AliasTag::of_place` (through
`HirLValue::access_bytes`) on a write. Both halves of one place read the rule
from one pass, so they cannot answer it differently; a node the pass never
reached keeps the `Reinterpreted` default, which states nothing.
`ProgramCodegen::{load_with, store_with}` transcribe the
verdict, and a reinterpreting load carries **no metadata at all** — not
`!tbaa`, not `!range`, not `!noundef`, not `!align`. The type says how wide
the value is and stops there: every one of those is a claim about storage the
program reached through a raw pointer, which is the one address it may point
at anything, and a `bool` read out of a `malloc` buffer is a byte rather than
a `[0, 2)` the optimiser may fold against. They are stated together or not at
all. The plain `*p` load never carried a tag, so the flat scheme's
one-sidedness was the whole defect.

The one claim a raw access may still carry is the alignment sema *proved* for
its address: `AccessBytes::ReinterpretedAligned`, which `AliasTag::Aligned`
carries to the load/store door. It states the alignment and nothing about the
bytes — the bytes may still be read under another type, so no alias tag, no
range, no definedness — and the figure is narrowed a last time at the boundary
through `ProvenAlignment::claim`, so a stamp cannot reach LLVM as an alignment
no allocator on these targets returns.

The **stamps a site attaches after the load** — the path-aware refinement
below, `!nonnull`, `!dereferenceable` — rest on the same premise, that the
address holds what its declared type says, so they answer the same verdict:
`after_store.rs` and `mem/field.rs` ask `AliasTag::states_the_bytes` before
attaching any of them, which is what keeps an access from losing one claim and
keeping another.

The sites are many and the rule is one, so the contradiction is refused at the
door rather than asked of each of them. `MdBuilder::stamp_bytes_type` — the
kernel door a node stating what the bytes hold goes through — rejects any load
or store that states byte alignment while moving a scalar wider than a byte
(`Instruction::reinterprets_bytes`), which is the shape the unaligned emitters
produce and nothing else does. A back end that narrows the alignment and then
states a type has contradicted itself, and the contradiction is a store the
optimiser may delete. Which LLVM kind carries the claim stays the back end's to
name; what the claim *is* is what the kernel door knows (R-09).

One unaligned access is not a reinterpretation: a **word access into a byte
buffer** (`getU32BE`, `setU16LE`, …). It reads or writes several bytes at once,
and the bytes are still bytes — every other access to them states the byte's
tag. It goes through its own door, `MdBuilder::stamp_byte_type_on_word`, which
takes only a claim naming a one-byte element and refuses a wider one (the word
type claimed of bytes is exactly the refused contradiction). The tag it carries,
the buffer element's (`axle_i8`), is what keeps a word store from reaching an
`i32` or `i64` field in the optimiser's eyes: a bit writer's accumulator stays
in a register across the store instead of being written back before each one
(`builtins::word`, `word_access_tbaa_ir`).

A **lane load or store** (`T.load(buf, i)`, `v.store(buf, i)`) reads or writes
several elements of `buf` at once and states the element's tag, the one a
scalar `buf[i]` states — so a lane store aliases the buffer's elements and
nothing of another type, and an object field read beside it (a buffer pointer
held in a field included) is not reloaded after it. `TbaaTree::attach_lane_access`
routes a one-byte lane through the word door above, since a `<32 x i8>` access
is `align 1` and wider than a byte, and every wider lane through the plain one,
the access being element-aligned. Whether the bytes may state a type at all is
the buffer's verdict: `access_bytes` stamps it on the call as
`CallEffect::buffer_bytes`, the stamp an index into the same buffer would
carry. `storeCompressed` is an intrinsic call and carries no tag
(`vector_builtins::memory`, `lane_access_alias_tag_ir`).

**A lane access states the element's alignment, not the vector's.** `i` is a
free element index, so the address is `base + i·sizeof(elem)` and its
guaranteed alignment is `gcd(align(base), sizeof(elem))`; every backing tier
aligns the base to at least the element (`ARRAY_HEADER_SIZE` is a multiple of
16, the array builders hand `layout::elem_align_bytes` to the allocation call,
and a static `T[N]` is naturally `alignof(T)`), so the gcd is the element
alignment. Claiming the *vector* alignment for an arbitrary `i` is unsound
(`f32x8.load(buf, 1)` is 4-aligned, not 32), and claiming `1` is sound but
false — it asserts the address may be odd, which a strict-align target must
legalise against. The number comes from `elem_align_bytes`, the same one the
allocation promised, so the access can never claim more than the buffer was
aligned to. It is written through the kernel's *narrowing* door
`Instruction::set_alignment`, not the claiming one
(`attributes::align::claimable_align` caps a claim at `MAX_CLAIMABLE_ALIGN`): a
lane type asking for more than the address has is the opposite direction.

**The same verdict decides the alignment**, because it is the same kind of
promise about the same address. A named slot's access claims the pointee
type's natural alignment, capped at what allocated storage guarantees; an
access through a raw pointer claims `align 1`, since the address is a byte
offset the program computed and nothing bounds its low bits. `AliasTag::None`
therefore routes to the kernel's `load_unaligned` / `store_unaligned` rather
than to `load_at` / `store_at` — the two doors that exist for exactly this,
and which `builtins::strings` already used for a word read at a free byte
offset. On x86-64 the instruction is the same; what changes is that the
optimiser may no longer assume the low bits are clear, and a strict-align
target legalises the access instead of faulting on it.

`raw_pointer_access_ir` holds both halves off the two punning samples, with
the `i8[]` element reads beside them keeping their tag — so a fix applied by
disabling the metadata everywhere reddens the contrast rather than passing.
`ptr_field_store_read_back_as_bytes.axle` is alone in its file on purpose:
beside another raw write into the same buffer the optimiser has an aliasing
store in the way and forwards nothing, so the defect hides and the guard stops
being one. The kernel's own refusal is held by
`tests::md_builder::test_stamp_refuses_an_alias_tag_on_an_access_that_states_byte_alignment`,
paired with the admission that keeps it from being "no tags at all".

**Path-aware struct fields** (clang's struct-path TBAA) — refines a
genuine `obj.field` access whose parent type and byte offset are exactly
known. Per user type a struct node
`!{ !"axle_struct.<module>.<name>", leaf0, i64 off0, leaf1, i64 off1, … }` lists
every physical field (RTTI `__type_id` header included as its real
`i32`); a field access tag is `!{ struct_node, field_leaf, i64 offset }`.
`mem/field.rs::field` (reads) and `assignment/{assign,inc_dec}` (writes)
call `tbaa::field_tbaa_plan(cg, origin, logical_index)` and replace the
flat tag with the field tag. This proves:
- **field disjointness** — `A.x @0` and `A.y @8` are distinct offsets of
  the same struct node, so a loop reading one field and writing another
  may reorder / CSE / vectorise;
- **containment** — the access type is the *scalar leaf*, so the field
  still may-alias a plain scalar access of the same type, and a
  whole-struct access aliases every field under it.

**Soundness (a wrong tree miscompiles silently, `verify()` won't catch
it):** a struct node is built only when *every* physical field is a
single known scalar/pointer slot (`tbaa::class::leaf_label`) **and** the LLVM
slot count matches the layout reconstructed from the class's facts — a
leading `__type_id` header for a `Tagged` class, a trailing tag for a
throwable, and no tag slot at all for a `Tagless` one (so "no header" is
never read as "trailing tag", which would make every tagless class expect
one slot too many and fall back to the flat scheme);
offsets come from the same `TargetData` oracle the field GEPs use, and every
descriptor is written at the slot the layout **placed** its field in — leaf and
offset alike, through `ProgramCodegen::phys_field_index`, the one
logical→physical door the field GEPs also go through. The layout packs a type's
fields by descending alignment, so placement is a permutation of the declaration
order and the two lists differ the moment a field moves: pairing a physical
offset with the declaration-order field would tag a slot with a type that is not
there, and LLVM would then prove a read disjoint from the very write it aliases.
Any inline-aggregate field (SIMD `Vec`, static array, tuple,
`Range`, tagged `Nullable<scalar>`, inline user struct) makes the whole
struct opt back to the flat scheme, so a whole-aggregate access is never
falsely disjoined from a field access. Value structs are held in SSA
(insert/extractvalue), so path tags fire on heap / arena / borrowed
receivers — the field node label `TBAA_STRUCT_PREFIX` lives in
`axle_common::abi::llvm_md`, the name factory in
`labels::ll_tbaa_struct_node`.

**The node's identity is the declaring module plus the declared name, and
that is load-bearing.** A `TypeId` is minted in registration order *within one
compilation*, and this metadata outlives one: the stdlib compiles each
`.axle` module to its own bitcode blob and the blobs are merged, at which
point LLVM unifies TBAA type nodes **by name**. Keyed on the id,
`axle_struct.7` named one class in one module and a different class in
another; the merged module then declared two unrelated accesses to be the
same type, and every optimisation above `-O1` believed it. What that
produced was a field read answering with another object's bytes — nothing
`module.verify()` can see, and a corrupted heap several allocations later.
`labels::ll_tbaa_struct_node` therefore takes a `&str`, which is what
makes the id mistake unwritable, and
[`check_no_local_id_in_metadata_label.sh`](../../../../tools/watchdogs/check_no_local_id_in_metadata_label.sh)
holds both halves: no metadata-node factory takes an integer, and the
prefix has one producer.

A bare name, however, is unique only by coincidence. Within one compilation
the coincidence is refereed — `TbaaTree::struct_node` refuses a name already
bound to a different field list, and the second type falls back to the flat
scheme, losing an optimisation rather than asserting a falsehood. Across the
merge there is no referee, so the label carries the module that **declares**
the type: `axle_struct.std/net/httpbody.HttpBody`. Declaring, never compiling —
a class declared in `std/net` and named from `std/io` is synthesised into the
HIR of the module that *uses* it, and keying on the compiling module would give
one type two labels, which is a false disjointness and the worse of the two
errors. Sema stamps the fact (`HirProgram::type_modules`, written from the
metadata's own module for a synthesised class and from the compiled source's
module for a declared one); codegen reads it through
`read::class::qualified_name` and derives nothing. A type sema left unstamped
keeps its bare name, which is what a user program's own classes do — one
compilation, one referee.

Two guards. `tbaa_type_identity_ir.rs` reads the raw `-O0` module of the
chunked loopback sample and refuses any struct node spelled with a stdlib
class's bare name — the discriminator itself, since no two stdlib classes
share a name today and the collision alone would redden nothing. And
`tests/samples/compile_pass/net/http_loopback_*.axle`, rebuilt at `-O3` by
`tbaa_o3.rs`, is the end-to-end half: the HTTP client's message parser lives
in one stdlib module and the classes it answers with in another, so a real
exchange is what proves a class built in one compiled module reads correctly
in the next.

Scoped `!noalias` is a further extension of the same tree, layered on once an
aliasing analysis stamps the facts it rests on.

The gain concentrates on array-heavy code, and is largest where the accesses
are SIMD-able.

## `!range` (known bounds)

`optimization/metadata/range_md.rs` — on loads with statically proven bounds:
- Bool loads: `!{i8 0, i8 2}`
- Char loads: `!{i32 0, i32 0x110000}` (Unicode scalar, tightest single-range superset)
- The `[capacity | length]` header's length load (`mem::index::length`): `!{i64 0, i64 i64::MAX}` — a count is never negative, whatever buffer the header belongs to, so the loop header's signed compare and the guard's unsigned one read as the same test
- Enum tag loads: `!{iN 0, iN n_variants}` (jump-table friendly)

The RTTI `__type_id` load carries **no** `!range`. Its value is derived from the
class's qualified name (`abi::rtti::tag_for_name`), so it is spread over the
whole `i32` rather than bounded by the program's type count — and a `!range`
claiming a bound the tag does not hold is poison that lets LLVM fold away the
comparisons which *are* the `is` check and the dispatch `switch`.

The Bool / Char pair is attached by `attach_for_hir_load`, which
`ProgramCodegen::typed_load` calls for **every** typed load — a field, an
array element, a compound-assignment read and a read through a trait
object all state the same bound, because the bound is a property of how
the language stores the type and not of the site that read it.

`attach_int_range` is the single owner of `!range` well-formedness. It
drops, rather than transcribes, any pair it cannot express as a non-empty
forward interval in the load's width:

- an endpoint at or above `2^bit_width` (a sub-64-bit width) — the
  full-range case, which constrains nothing and whose exclusive endpoint
  truncates to `0`; at `lo == 0` that degenerates to `!{iN 0, iN 0}`, the
  one form LangRef forbids outright.
- `lo >= hi_exclusive` at any width — the empty set (LLVM reads the
  loaded value as poison and folds every dependent path to `unreachable`)
  and LLVM's wrapping form, which no caller here means to state.

Callers therefore hand over the bound they proved and carry no guard of
their own.

LLVM eliminates redundant checks (`if (b > 2)` when `b` is bool, e.g.).

### Why the sema-proved intervals do not ride here

`axle_sema`'s range analysis proves intervals reachable from codegen at a
call argument (`CallEffect::arg_range`) and a `Div`/`Mod` operand
(`HirArithBinary::div_facts`). They are **not** stamped as `!range`.

- **Every range in this module is a representation invariant.** It holds on
  every execution of the load, which is what `!range` asserts: LLVM is free to
  move a speculatable load and the metadata travels with it.
- **A `ProvenRange` is not.** It is the converged state of a forward,
  **flow-sensitive** abstract interpretation, describing the value at one
  program point, on the paths that reach it.
- **Why that excludes `!range`.** Hoisting a load above the branch that
  established such a bound turns a true interval into a false one, and a false
  `!range` is poison that folds every dependent path to `unreachable`.
- **Where those proofs are announced.** Where they are established, through
  `@llvm.assume` in `expr::args`, which is control-dependent by construction.

**The vehicle that would carry a flow-sensitive bound soundly** is LLVM 19+'s
`range(iN lo, iN hi)` **call-site parameter attribute**, scoped to the one call
rather than to the value's definition. It is not reachable: it is a
ConstantRange attribute (`LLVMCreateConstantRangeAttribute`), and
`axle_codegen_kernel::annotate::AttrKind` exposes no such kind.

## `!invariant.load`

`optimization/metadata/invariant_md.rs` — on loads of immutable objects:
- RTTI class_id (never mutated post-allocation)
- Dynamic-array length header — but only in a program where no allocation
  supersedes another (`HirProgram::has_buffer_realloc`). A grow
  (`mem/malloc_array.rs`) extends the block in place when the allocator can and
  rewrites the same header word, so `mem/index/length.rs` gates the attach on
  `read::program::array_header_is_write_once`. See
  [`../lowering/memory/addressing.md`](../lowering/memory/addressing.md).
- Vtable entries (not emitted; gated on virtual dispatch being wired)
- Immutable user fields (not emitted; gated on a field non-reassignment +
  no-aliased-write analysis stamping the load site — a field slot is
  writable through a `Deref` lvalue or an aliased pointer, so proving a
  field never observes a post-construction store needs an escape/alias
  proof, not a syntactic "no `x.field =`" scan)

String constants carry no `!invariant.load`: their backing globals are
already emitted `constant` (`expr/leaves/string_literal.rs`), a stronger
immutability guarantee that LLVM already exploits without per-load
metadata.

LLVM can hoist these loads out of loops.

## Load metadata catalogue

| Metadata | Module | Emitted on | Soundness |
|---|---|---|---|
| `!nonnull` | `nonnull_md.rs` | loads of non-null pointers | sema-stamped field `HirFieldExpr.load_attrs.nonnull` (via `load_abi_attrs`); never recomputed (CONV-001) |
| `!dereferenceable(N)` | `dereferenceable_md.rs` | field-pointer loads to sized user classes | sema stamps the class id; codegen reads `TargetData::abi_size` so `N` drifts only toward larger and cannot create UB |
| `!noundef` | `noundef_md.rs` | scalar loads (int / float / ptr) via `typed_load` | Axle enforces init-at-decl; aggregate loads carry undef padding, so `!noundef` on them would be UB — gated by `is_scalar_load` |
| `!align` | `align_md.rs` | a pointer-valued `typed_load` whose kind proves an alignment | describes the loaded pointer's alignment; only a `Shared` handle earns it (its payload follows a 16-byte header in a 16-aligned block), every other pointer kind states none — the verdict is `HirType::loaded_pointer_alignment`, read and never re-derived (CONV-001); LLVM verifier rejects `!align` on non-pointer loads |

## `!prof` — branch weights

`optimization/metadata/branch_weights.rs` — on `br` / `switch` instructions for cold/hot patterns. The `BranchProfile` enum catalogs six sites:

| Profile | Emitted by | Sema input | Description |
|---|---|---|---|
| `ExceptionUnwind` | codegen | none | throw path after `axle_has_exception` poll |
| `RuntimeErrorGuard` | codegen | none | divide-by-zero / OOM / bounds-check / arena trim guards, and the refcount underflow abort |
| `LastStrongRelease` | codegen | none | the refcount release arm (dtor + free): `(1 / 1)`, no direction claimed — a uniquely owned object releases every time |
| `LoopContinuation(HirTripCount)` | codegen | `HirLoopMeta::trip_count` | back-edge weight *computed* from sema trip-count bound (not tabulated): `n` visits → `(n, 1)` weight ratio; unknown → 1024; saturates at 1024 |
| `NullCheck` | codegen | none | `??` / `?.` null-check branches (true=cold); weight swapped via `attach_flipped` |
| `UserColdArm` | codegen | `HirProgram::cold_if_arms` | user `if`/`else` sema proved always-cold (by exit via throw/cold-call, or by position as fault guard) |
| `ArenaChunkExhausted` | codegen | none | bump pointer overran chunk, calls slow path; weight swapped via `attach_flipped` |

**Sema-stamped profiles**: `UserColdArm` (read by `stmt::if_stmt`) and `LoopContinuation` (threaded via `HirLoopBuilder::with_trip_count` / `RangeLoopPlan::trip_count`). All others are codegen-owned.

**LoopContinuation details**: Sema proves two shapes (via `hir_analyses::trip_count`): literal-bounded `for-of` (exact) and capacity-doubling `while` behind a positivity floor (loose approximation). An unproven bound falls back to `UNKNOWN_LOOP_BACKEDGE_WEIGHT` (= 1024, a heuristic, not a claim); a proven bound saturates at the same 1024, so a proven loop is never weighted worse than an unproven one. The constant is codegen-local by design — sema stamps the *count*, never the weight — which is why it does not live in `axle_common::limits` with the thresholds the two crates must share. The `do-while`, C-style `for`, and any `while` with unproven growth stay `Unknown`.

**UserColdArm details**: Two grounds sema recognises — **exit**: every path via `throw` or unconditional cold-call; **position**: fault guard (`if (P) { fault }` at block open, via `leading_fault_guard`). Only leading clauses count (mid-body `if (x == null) { return }` is ordinary propagation). Advisory only — wrong/missing values pessimise but never miscompile.

## `distinct !{}` — identity-pinned MDNodes

`MdNode::distinct_self_referential` — `!llvm.loop` / `!tbaa` / `!llvm.access.group` consumers identify nodes by *identity*, not by structural equality. LLVM's C API has no `distinct` node builder, so the kernel mints a node whose slot 0 is a placeholder string and then patches that slot to the node itself; the `unsafe` that does it lives in `axle_codegen_kernel::metadata::distinct`, not in `axle_codegen`. Used by `loops/metadata.rs::attach_loop_metadata`; the same door backs any other identity-pinned MDNode site (TBAA-struct hierarchy, access group) that needs a `distinct` node.

## Fast-math flags

`optimization/intrinsics/fast_math.rs` — the bundle stamped on every
float-emitting instruction (`fadd` / `fsub` / `fmul` / `fdiv` / `frem`,
plus SIMD lane arith and float compares) is driven by
`HirFunction.fp_mode`. `flags_for(mode)` maps the three modes to LLVM
`FastMathFlags`:

| `FpMode` | LLVM flags | Effect |
|---|---|---|
| `Strict` | *(none)* | full IEEE 754, no relaxation |
| `Contract` | `contract` | FMA contraction allowed; reassociation forbidden |
| `Fast` | `nnan` `ninf` `nsz` `arcp` `contract` `afn` `reassoc` | every relaxation |

`FpMode::Contract` is the default a function carries when it declares no
`@float(…)`, so the `contract` flag ships on float ops out of the box — this is
what lets the AXPY `a*x + y` shape contract to a single `fma`. `@float(fast)`
and `@float(strict)` select the other two (`@float(contract)` states the
default), read at function conversion through the annotation engine (`hir_builder::annotation`);
two `@float` annotations naming different modes are an E0001 conflict, and the
first one stands.
`apply_to_float` / `apply_to_instruction` / `apply_to_value` no-op when the
bundle is empty (`Strict`) or the value isn't a genuine instruction (a
constant).

`@float(fast)` is a user-reachable relaxation, which is what makes `nnan` /
`ninf` a correctness concern for anything that classifies floats. Under those flags LLVM
may fold `x != x` and `(x - x) != 0.0` to `false`, so a NaN / infinity
predicate written in float arithmetic would answer "no" for every input with
nothing going red. The stdlib's `isNaN` / `isFinite` / `isInfinite` therefore
read the encoding instead — no float instruction, nothing for a flag to relax
([`../../stdlib/numeric.md`](../../stdlib/numeric.md#ieee-classification-reads-the-encoding)).

## See also

- [`overview.md`](overview.md)
- [`attrs-param.md`](attrs-param.md) — `nonnull` attribute (complement to !nonnull metadata)
- [`../../sema/typing/bounds-analysis.md`](../../sema/typing/bounds-analysis.md) — bounds inference (the interval `!range` would consume once it is published as a persistent load-site field)
- [`../../sema/analyses/lowering-stamps/signedness.md`](../../sema/analyses/lowering-stamps/signedness.md) — `HirIndexExpr.idx_signedness`, the stamp the `!range` / `!nonnull` story reads
