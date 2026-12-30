# LLVM metadata: the facts attached to loads, branches and loops

`axle_codegen_lowering/src/optimization/metadata/{range_md,invariant_md,nonnull_md,dereferenceable_md,noundef_md,branch_weights,unpredictable_md,align_md}.rs` and the `tbaa/` folder beside them — `!node` metadata attached to LLVM instructions.

Fast-math is an *intrinsic flag* (lives in `optimization/intrinsics/fast_math.rs`) but listed here because it ships with the same kind of "stamp on the instruction" feel.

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
| `!llvm.loop` (`distinct`) | the latch of a loop carrying a vectorize or unroll hint | the loop's `@vectorize` / `@unroll` annotation or its stamped `LoopUnrollDirective` | sema (`hir_analyses::loops::loop_unroll`) | `axle_codegen_lowering/src/loops/metadata.rs::attach_loop_metadata` |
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

Every module under `optimization/metadata/` names a kind from this table and hands it to the LLVM kernel's `MdBuilder`, which builds the node and attaches it in one call. The carrier is the LLVM context, taken as a receiver instead of a `&Context` parameter threaded through every stamper.

The stamp is written in one order: build the operands, build the node, resolve the kind, and attach, with the kind and the node chosen apart and paired only at the end.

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

The alias tags (`!tbaa`) are on [`tbaa.md`](tbaa.md), and their per-field refinement on [`tbaa-struct-path.md`](tbaa-struct-path.md).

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

**The vehicle that would carry a flow-sensitive bound soundly** is LLVM 19+'s `range(iN lo, iN hi)` **call-site parameter attribute**, scoped to the one call rather than to the value's definition. A call-site range is not wired.

The constant-range constructor itself is: `axle_codegen_llvm_kernel::annotate::ValueRange` builds the attribute through `LLVMCreateConstantRangeAttribute`, and the LLVM kernel states it on a *declaration* only, for a bounded integer parameter or result (see [`attrs-param.md`](attrs-param.md#range-on-a-bounded-integer-sema-owned-stamp-one-linkage-gate-here)).

That promise is about every caller of a function this program owns, which is why it is an attribute and not `!range` on a load.

### Why a bounded field's load carries no `!range`

A window declared on a field (`i32<0..28>`) is a fact about the stores that pass the store check, and a load of the field can see a value that never did: a write through a raw address or by foreign code, and the zero an object starts with before any constructor has stored into the field, which a window excluding `0` does not hold.

A false `!range` is poison on every use of the load, so the field read is left unannotated and only the interval analysis reads the window.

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

`optimization/metadata/invariant_md.rs` — the two hash-seed globals (`builtins/hash.rs`). The store in `main`'s prologue and every seed load carry the same group (`axle.hash_seed`), so LLVM may answer a load from that store and hoist it across calls that may write other memory.

The group is the right claim here and `!invariant.load` is not: the seed *is* written at run time, once; the group scopes the fact to the load/store pair instead of denying the write.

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

The branch weights and the unpredictable hint are on [`branch-weights.md`](branch-weights.md).

## `distinct !{}` — identity-pinned MDNodes

`MdNode::distinct_self_referential` — `!llvm.loop` consumers identify nodes by *identity*, not by structural equality. LLVM's C API has no `distinct` node builder, so the LLVM kernel mints a node whose slot 0 is a placeholder string, then patches that slot to the node itself.

The `unsafe` that does it lives in `axle_codegen_llvm_kernel::annotate::MdNode::distinct_self_referential`, not in `axle_codegen`.

It is used by `loops/metadata.rs::attach_loop_metadata`, The same door would serve any other identity-pinned node (a TBAA-struct hierarchy, an access group); none is emitted today, and the TBAA root and struct nodes are plain uniqued nodes.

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

One function is one mode, so a sema pass never opens a float-computing body in a
caller of another mode
([`structural.md`](../../sema/transforms/structural.md#an-opened-body-keeps-its-float-mode)).

`apply_to_float` stamps `flags_for(mode)` on the instruction backing a float
value, and does nothing when the value is not an instruction (a constant).
`Strict` yields an empty bundle, and `Instruction::stamp_fast_math` returns before
touching the instruction when the bundle is empty
(`axle_codegen_llvm_kernel/src/builder/operators/fp_flags.rs`).

`@float(fast)` is a user-reachable relaxation, which is what makes `nnan` and `ninf` a correctness concern for anything that classifies floats. Under those flags LLVM may fold `x != x` and `(x - x) != 0.0` to `false`.

A NaN or infinity predicate written in float arithmetic would then answer "no" for every input, with nothing going red.

The stdlib's `isNaN`, `isFinite` and `isInfinite` read the encoding instead, so there is no float instruction for a flag to relax ([`../../stdlib/numeric.md`](../../stdlib/numeric.md#ieee-classification-reads-the-encoding)).

## See also

- [`overview.md`](overview.md)
- [`tbaa.md`](tbaa.md) — the `!tbaa` access tags, flat and per field
- [`branch-weights.md`](branch-weights.md) — the `!prof` weights and the `!unpredictable` hint
- [`attrs-param.md`](attrs-param.md) — `nonnull` attribute (complement to `!nonnull` metadata)
- [`../../sema/typing/bounds-analysis.md`](../../sema/typing/bounds-analysis.md) — bounds inference (the interval `!range` would consume once it is published as a persistent load-site field)
- [`../../sema/analyses/lowering-stamps/signedness.md`](../../sema/analyses/lowering-stamps/signedness.md) — `HirIndexExpr.idx_signedness`, the stamp the `!range` / `!nonnull` story reads

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Vtable entries as `!invariant.load` | nothing to annotate: trait dispatch loads no vtable, it switches on the receiver's `__type_id` | `expr/trait_dispatch.rs`, if a table load is ever emitted |
| The array length header as `!invariant.load` | refused: the header is written after the allocation, which the contract forbids | a per-buffer fact from sema that the load is dominated by the header store |
| Immutable user fields as `!invariant.load` | not emitted; needs a field non-reassignment and no-aliased-write proof, because a field slot is writable through a `Deref` lvalue or an aliased pointer | a sema escape/alias analysis that stamps the load site, read by `optimization/metadata/invariant_md.rs` |
| Scoped `!noalias` | not built | a sema aliasing analysis that stamps the facts it rests on; the tree in `metadata/tbaa/` would carry the scope |
| `!range` on enum tag loads, `!{iN 0, iN n_variants}`, which would make a tag-dispatch jump table bounded | not emitted; `attach_for_hir_load` covers only `bool` and `char` | an arm in `optimization/metadata/range_md.rs::attach_for_hir_load` for the enum tag shape, with the variant count read from the layout the tag belongs to |
| `range(iN lo, iN hi)` call-site parameter attribute, the vehicle for a flow-sensitive bound | not reachable: a ConstantRange attribute the LLVM kernel's `AttrKind` does not expose | `axle_codegen_llvm_kernel::annotate::AttrKind`, then a call-argument stamp from `CallEffect::arg_range` |
