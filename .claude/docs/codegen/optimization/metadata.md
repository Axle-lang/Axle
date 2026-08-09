# LLVM metadata — `!tbaa` + `!range` + `!invariant.load` + `!nonnull` + `!dereferenceable` + `!noundef` + `!align` + `!prof` + `distinct !{}` + fast-math

`hir_codegen/optimization/metadata/{tbaa,range_md,invariant_md,nonnull_md,dereferenceable_md,noundef_md,branch_weights,align_md,distinct_md}.rs` — `!node` metadata attached to LLVM instructions. Fast-math is an *intrinsic flag* (lives in `optimization/intrinsics/fast_math.rs`) but listed here because it ships with the same kind of "stamp on the instruction" feel.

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
  formatted per-`TypeId` by `labels::ll_tbaa_struct_node`).

Every module under `optimization/metadata/` reads the kind id off this
table (`context.get_kind_id(llvm_md::KIND_TBAA)`, …) before
`inst.set_metadata(node, kind)`. The shared
`metadata/mod.rs::underlying_load(value) -> Option<InstructionValue>`
helper unwraps a loaded `BasicValueEnum` to its backing `load`
instruction (matching every value variant, returning `None` for a
non-load), so the `!tbaa` / `!range` / `!nonnull` / `!noundef` / `!align`
attachers share one load-probe instead of re-pattern-matching the value
shape each.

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

**Path-aware struct fields** (clang's struct-path TBAA) — refines a
genuine `obj.field` access whose parent type and byte offset are exactly
known. Per user `TypeId` a struct node
`!{ !"axle_struct.<id>", leaf0, i64 off0, leaf1, i64 off1, … }` lists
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
single known scalar/pointer slot (`class::field_leaf`) **and** the LLVM
slot count matches the expected `header + fields (+ trailing tag)`
layout; offsets come from the same `TargetData` oracle the field GEPs
use. Any inline-aggregate field (SIMD `Vec`, static array, tuple,
`Range`, tagged `Nullable<scalar>`, inline user struct) makes the whole
struct opt back to the flat scheme, so a whole-aggregate access is never
falsely disjoined from a field access. Value structs are held in SSA
(insert/extractvalue), so path tags fire on heap / arena / borrowed
receivers — the field node label `TBAA_STRUCT_PREFIX` lives in
`axle_common::abi::llvm_md`, the per-id name factory in
`labels::ll_tbaa_struct_node`.

Gain: 5-10% on array-heavy code, up to 30% on SIMD-able code.

## `!range` (known bounds)

`optimization/metadata/range_md.rs` — on loads with statically proven bounds:
- Bool loads: `!{i8 0, i8 2}`
- Char loads: `!{i32 0, i32 0x110000}` (Unicode scalar, tightest single-range superset)
- RTTI class_id loads: `!{i32 0, i32 N+1}` where N is the class count
- Enum tag loads: `!{iN 0, iN n_variants}` (jump-table friendly)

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
their own (`attach_tag_range` included).

LLVM eliminates redundant checks (`if (b > 2)` when `b` is bool, e.g.).

### Why the sema-proved intervals do not ride here

`axle_sema`'s range analysis proves intervals reachable from codegen at a
call argument (`CallEffect::arg_range`) and a `Div`/`Mod` operand
(`HirArithBinary::div_facts`). They are **not** stamped as `!range`.

Every range in this module is a *representation* invariant: it holds on
every execution of the load, which is what `!range` asserts — LLVM is
free to move a speculatable load and the metadata travels with it. A
`ProvenRange` is the converged state of a forward, **flow-sensitive**
abstract interpretation: it describes the value at one program point, on
the paths that reach it. Hoisting a load above the branch that
established such a bound turns a true interval into a false one, and a
false `!range` is poison that folds every dependent path to
`unreachable`. Those proofs are announced where they are established
instead — `@llvm.assume` in `expr::args`, which is control-dependent by
construction.

The vehicle that *would* carry a flow-sensitive bound soundly is LLVM
19+'s `range(iN lo, iN hi)` **call-site parameter attribute**, which is
scoped to the one call rather than to the value's definition. It is not
reachable today: it is a ConstantRange attribute
(`LLVMCreateConstantRangeAttribute`), and neither inkwell nor
`axle_codegen_kernel::AttrKind` exposes one.

## `!invariant.load`

`optimization/metadata/invariant_md.rs` — on loads of immutable objects:
- RTTI class_id (never mutated post-allocation)
- Dynamic-array length header (never resized after allocation)
- Vtable entries (future, gated on virtual dispatch wired)
- Immutable user fields (future, gated on a field non-reassignment +
  no-aliased-write analysis stamping the load site — a field slot is
  writable through a `Deref` lvalue or an aliased pointer, so proving a
  field never observes a post-construction store needs an escape/alias
  proof, not a syntactic "no `x.field =`" scan)

String constants carry no `!invariant.load`: their backing globals are
already emitted `constant` (`expr/leaves/string_literal.rs`), a stronger
immutability guarantee that LLVM already exploits without per-load
metadata.

LLVM can hoist these loads out of loops.

## `!nonnull`

`optimization/metadata/nonnull_md.rs` — on loads whose result value is guaranteed non-null. The fact is **read off a sema stamp**, not recomputed from the HIR type at the load site (CONV-001): field loads read `HirFieldExpr.load_attrs.nonnull`, local loads read `HirLocal::load_nonnull`, both set by `hir_analyses::load_abi_attrs` via the shared `HirType::is_nonnull_pointer` predicate (same rule as the parameter-side `nonnull` in [`attrs-param.md`](attrs-param.md)). See [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md).

## `!dereferenceable`

`optimization/metadata/dereferenceable_md.rs` — on field-pointer loads whose result addresses a live, statically-sized user class (`!{ i64 N }`). Sema (`hir_analyses::load_abi_attrs`) stamps `HirFieldExpr.load_attrs.dereferenceable` with the *pointee class id* when the field is an `own` / `shared` / `borrow` / `arenaref` of a class (`weak` excluded — its payload may already be freed). The *size* `N` is **not** carried from sema: codegen projects `abi_size` off its authoritative `TargetData` layout at the load site (the same oracle the parameter-side `dereferenceable` applier in [`attrs-param.md`](attrs-param.md) uses), so an over-stated `N` — which would be a UB speculative read — cannot arise from a sema↔codegen drift. LLVM may then hoist / speculate the load (LICM). The load-`!dereferenceable` sits alongside the parameter attribute of the same name; the load form applies it to a *loaded* field pointer rather than a function argument.

## `!noundef`

`optimization/metadata/noundef_md.rs` — stamped on **scalar** loads (int / float / pointer) produced by `ctx::llvm_helpers::typed_load`, gated by `is_scalar_load`. Sound for scalars because Axle's type system enforces init-at-decl (every `let` carries an initialiser ; struct literals zero-fill unset fields ; locals can't be observed before their first store), so the whole scalar was stored before the read. It is **not** attached to an aggregate loaded by value (`StructValue` / `ArrayValue` / `VectorValue` — reached when indexing e.g. `Tuple[]` or `T[N][]`): such a value carries genuinely-`undef` inter-field padding bytes, so a blanket `!noundef` would be UB. On the scalar shapes it holds, it lets LLVM fold `select` / phi simplifications and comparisons against the loaded value without the "could be poison" escape hatch.

## `!align`

`optimization/metadata/align_md.rs` — stamped on every pointer-valued `typed_load` (Axle's heap / arena / borrow / nullable / string types — all 8-byte aligned `ptr` on 64-bit targets). Describes the **loaded pointer**'s alignment ; the LLVM verifier rejects `!align` on non-pointer loads.

## `!prof` — branch weights

`optimization/metadata/branch_weights.rs` — on `br` / `switch` instructions for the known cold/hot patterns. The `BranchProfile` enum catalogs the supported sites :

- `ExceptionUnwind` — the throw path after a `axle_has_exception` poll
- `RuntimeErrorGuard` — divide-by-zero / OOM / bounds-check / arena trim guards, and the refcount last-strong-drop diamond (`hir_codegen::alloc::refcount::emit_refcount_dec_with_drop`: the `is_last` branch into the destructor + `axle_shared_free` arm is tagged cold, since a decrement on an aliased `shared<T>` is usually not the last reference)
- `LoopContinuation(HirTripCount)` — back-edge branches of `while` / `do-while` / `for` / `for-of-range`. The only profile whose weight is *computed* rather than tabulated: it is a function of the sema stamp `HirLoopMeta::trip_count` (`hir_analyses::trip_count`), threaded to the two attach sites through `HirLoopBuilder::with_trip_count` and `RangeLoopPlan::trip_count`. A loop that runs `n` times visits its header `n + 1` times and leaves on the last, so a proven bound of `n` weights the back-edge `(n, 1)` — for a literal-bounded `for i of lo..hi` that is not an approximation of the profile, it *is* the profile. `HirTripCount::Unknown` falls back to `UNKNOWN_LOOP_BACKEDGE_WEIGHT` (1024), and a bound at or above it saturates there, so proving a loop *long* can never weight it hotter than leaving it unproven. That one-directional rule is what makes the stamp a pure refinement: every loop is weighted either exactly as it was before the stamp existed, or strictly less hot because a bound was proven. The 1024 default is a **heuristic, not a claim** — nothing establishes that the continue path dominates the exit on an unclassified loop, so a loop sitting there is unclassified rather than measured. Sema proves two shapes (`hir_analyses::trip_count`): a `for-of` over a literal range, whose bound is exact, and a capacity-doubling `while (cap < need) { cap = cap * 2 }` behind a positivity floor (`hir_analyses::mul_induction`), whose bound is loose — 58 doublings against a truth of one or two. Loose is adequate precisely because of the saturation rule above: the alternative for that loop was 1024, so the refinement moves it an order of magnitude towards the truth and cannot move it the wrong way. `do-while`, C-style `for`, and any `while` whose growth or positivity is unproven stay `Unknown`
- `NullCheck` — `??` / `?.` branches built on `is_null` (true=null=cold). Stamped via `attach_flipped`, which swaps the `(true, false)` weight pair so the physical branch order encodes the cold-when-null intent
- `UserColdArm` — a user `if` / `else` arm sema proved always-cold, on either of two grounds. **By exit**: every path out of the arm leaves via `throw`, or unconditionally calls a `cold` function. **By position**: the arm is the enclosing function's *fault guard* — its body opens `if (P) { fault }`, which `hir_analyses::relational::leading_fault_guard` recognises for the conditional-fault elision. The second ground is what keeps the weight off the *spelling* of the exit: a fault path is cold whether it throws or returns `null`, and without it `ArrayList.set` was weighted while `ArrayList.get` — the same guard over the same relation — was not, leaving its failure block free to land inside a hot loop's layout. Only the **leading** clause counts; a mid-body `if (x == null) { return null }` is ordinary propagation and stays unweighted. The fact is a **sema stamp** (`hir_analyses::cold_fn` fills `HirProgram::cold_if_arms`, keyed by the condition node); the `stmt::if_stmt` lowering reads it and attaches the weight — `attach` when the `then` arm is cold, `attach_flipped` when the `else` arm is. Absent key → `ColdArm::Neither` → no metadata. Advisory only, so a wrong or missing value pessimises but never miscompiles
- `ArenaChunkExhausted` — the inlined arena bump pointer overran the active chunk and must call the runtime's chunk-swap slow path (`alloc::arena_alloc::emit_bump_check`). Exhaustion costs one call per chunk's worth of allocations, and a scope-marked arena rewinds the cursor on exit instead of consuming a fresh chunk, so on a bump-heavy loop this is the function's coldest edge. Like `NullCheck` it is stamped via `attach_flipped`: the physical branch is built on the inverse `fits` predicate (true = the hot in-chunk path)

`ExceptionUnwind`, `RuntimeErrorGuard`, `NullCheck` and `ArenaChunkExhausted` are codegen-owned patterns (no sema input) — codegen itself emits the guard, so it knows the edge. The two that describe *user* code are sema-stamped: `UserColdArm` (selected by `HirProgram::cold_if_arms`) and `LoopContinuation` (parameterised by `HirLoopMeta::trip_count`). LLVM uses these for cold-path placement (off the hot icache line), inlining, and register-allocation priority.

## `distinct !{}` — identity-pinned MDNodes

`optimization/metadata/distinct_md.rs::patch_self_reference` — `!llvm.loop` / `!tbaa` / `!llvm.access.group` consumers identify nodes by *identity*, not by structural equality. inkwell 0.9 has no `metadata_node_distinct` builder, so we patch the self-reference operand in via `LLVMReplaceMDNodeOperandWith` (the only `unsafe` block in `optimization/`). Used by `loops/metadata.rs::attach_loop_metadata`; the same helper backs any other identity-pinned MDNode site (TBAA-struct-hierarchy, access-group) that needs a `distinct` node.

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

`FpMode::Contract` is the default carried by every `HirFunction`, so the
`contract` flag ships on float ops out of the box — this is what lets the
AXPY `a*x + y` shape contract to a single `fma`. The `@fast` / `@strict`
source annotations that would drive `Fast` / `Strict` are not yet wired
into the parser, so every function carries `Contract`. `apply_to_float`
/ `apply_to_instruction` / `apply_to_value` no-op when the bundle is empty
(`Strict`) or the value isn't a genuine instruction (a constant).

## See also

- [`overview.md`](overview.md)
- [`attrs-param.md`](attrs-param.md) — `nonnull` attribute (complement to !nonnull metadata)
- [`../../sema/typing/bounds-analysis.md`](../../sema/typing/bounds-analysis.md) — bounds inference (the interval `!range` would consume once it is published as a persistent load-site field)
