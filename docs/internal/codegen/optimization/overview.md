# Optimization — catalogue of LLVM annotations

**What.** The annotations codegen attaches to the IR, which are attributes on functions and parameters, `!` metadata on instructions, and calls to `@llvm.*` intrinsics. Each one tells LLVM a fact it could not otherwise prove.

**Why.** LLVM optimises only what it can prove. Sema knows far more about ownership and aliasing than the IR shows, and these annotations carry that knowledge across.

**How.** `axle_codegen_lowering/src/optimization/` is the catalogue, folder by kind (`attrs/`, `metadata/`, `intrinsics/`). Each annotation reads a fact sema stamped on the HIR (CONV-001) and never derives its own.

```text
sema (HIR stamps)  ──▶  codegen (transcribes)  ──▶  IR annotation  ──▶  LLVM pass
inline_hint, purity,    attrs/  (fn, param, ret)     attributes         inlines, hoists,
termination, nullness, metadata/ (per instruction)   !node metadata     vectorises, folds
signedness, ranges      intrinsics/ (@llvm.*)        @llvm.* calls      what it can prove
```

## Facts by family

| Family | Annotations | Licensing fact | Concluded by | Page |
|---|---|---|---|---|
| function attributes | `alwaysinline`, `inlinehint`, `noinline`, `cold`, `nounwind`, `mustprogress`, `memory(...)` | `inline_hint`, `cold_functions`, `termination`, `purity` | sema effects and dispatch passes | [`attrs-fn.md`](attrs-fn.md) |
| parameter and return attributes | `noalias`, `nonnull`, `noundef`, `readonly`, `writeonly`, `captures(none)`, `dereferenceable`, `align` | `ParamAbiAttrs`, `returns_fresh_alloc`, `return_nullability` | sema ABI passes; the pointee layout is codegen's | [`attrs-param.md`](attrs-param.md) |
| load, store and branch metadata | `!tbaa`, `!range`, `!invariant.*`, `!nonnull`, `!dereferenceable`, `!noundef`, `!align`, `!prof`, `!unpredictable`, `distinct` | `AccessBytes`, `load_attrs`, trip count, cold arms, `unpredictable_branches` | sema, or codegen where the fact is a representation invariant | [`metadata.md`](metadata.md) |
| intrinsics | `llvm.lifetime.*`, fast-math flags, `memcpy` and `memset` inline | the escape verdict; `fp_mode` | sema, or codegen for the flag bundle | [`lifetime-fn.md`](lifetime-fn.md) |
| divisor lowering | magic multiply, guard elision | `DivGuard`, operand intervals | sema arithmetic passes | [`const-div.md`](const-div.md) |
| runtime symbols | the catalogue's attribute set per symbol | the catalogue, which states the verdict | codegen, as a typed table | [`runtime-attrs.md`](runtime-attrs.md) |

## Layout

The folder is partitioned by *what kind of LLVM annotation* the
module emits — function/parameter **attribute**, instruction
**metadata** (`!node`), or **intrinsic** (`@llvm.*` call):

```
optimization/
├── attrs/
│   ├── inline_hint.rs       # alwaysinline / inlinehint, from the stamped InlineHint
│   ├── call_conv.rs         # fastcc where sema's call_convention is Fast, on internal bodies (decl + call site)
│   ├── return_attrs.rs      # return-slot nonnull / noundef / noalias
│   ├── pointee.rs           # the dereferenceable(n) / align(n) both positions read
│   ├── runtime_attrs/       # per-symbol attr bundles: catalogue.rs (the table) + plan.rs (projection + doors) + mod.rs (entry) + plan_tests.rs + hoist_tests.rs
│   ├── memory_effect.rs     # sema's MemoryEffect projected onto LLVM's typed memory(...) attribute
│   ├── names.rs             # the free-form string attribute key alloc-family (allockind is the LLVM kernel's AllocFnKind)
│   ├── value_window.rs      # the range(iN lo, hi) a bounded integer parameter or result earns
│   └── param_attrs/
│       ├── annotated.rs     # noalias
│       ├── nullness.rs      # nonnull / noundef
│       ├── dereferenceable.rs # dereferenceable(N) / align on field-pointer loads
│       ├── ref_attrs.rs     # readonly / writeonly / nocapture
│       ├── walk.rs          # the one walk that files every slot's answers into the plan
│       └── mod.rs           # wiring
│   # (nounwind / cold / willreturn / mustprogress / memory(...) / nofree /
│   #  nosync are attached in ../functions/declare.rs, not here)
├── metadata/
│   ├── mod.rs               # metadata stampers entry
│   ├── align_md.rs          # align N on loads / stores
│   ├── branch_weights.rs    # !prof !{!"branch_weights", N1, N2}
│   ├── dereferenceable_md.rs # !dereferenceable on field-pointer loads
│   ├── invariant_md.rs      # !invariant.load
│   ├── nonnull_md.rs        # !nonnull
│   ├── noundef_md.rs        # !noundef on every scalar typed_load
│   ├── range_md.rs          # !range
│   ├── unpredictable_md.rs  # !unpredictable on a data-dependent `if` branch
│   └── tbaa/               # !tbaa — path-aware struct fields (class / tree / plan / mod)
└── intrinsics/
    ├── assume.rs            # @llvm.assume(i1 cond)
    ├── fast_math.rs         # nnan/ninf/nsz/arcp/contract/afn/reassoc flags
    ├── lifetime.rs          # @llvm.lifetime.{start,end}
    ├── memcpy_inline.rs     # @llvm.memcpy.inline for small const-size copies (≤ 64 B)
    └── memset_inline.rs     # @llvm.memset.inline for small const-size fills
```

Rule of thumb:

| Kind | Where | Applied to |
|---|---|---|
| attribute | `attrs/` | function or parameter declaration |
| metadata  | `metadata/` | a specific instruction (load / store / br / switch / call) |
| intrinsic | `intrinsics/` | a call to an `@llvm.*` symbol |

The `intrinsics/` emitters (`assume`, `lifetime`, `memcpy_inline`, `memset_inline`) never spell the `@llvm.*` name inline — each forwards to a `labels::LL_INTR_*` constant (`LL_INTR_ASSUME`, `LL_INTR_LIFETIME_{START,END}`, `LL_INTR_MEMCPY_INLINE_I64`, `LL_INTR_MEMSET_INLINE_I64`), so `labels/` is the one module answering "what LLVM intrinsics does codegen declare".

`memcpy_inline` stamps the pointee alignment on its two pointer call-args through the LLVM kernel helper `axle_codegen_llvm_kernel::annotate::apply_call_param_align` rather than a local literal.

The integer-valued attributes (`allocsize`, `memory`, `dereferenceable`, `align`) are the LLVM kernel's to spell; `optimization::attrs::names` holds only the free-form *string* key/value attribute `alloc-family`.

## Sema → codegen contract

The contract: **sema decides, codegen transcribes**. Annotations requiring a semantic decision (purity, may_throw, alias class) are stamped on the HIR by sema; codegen reads them and emits the corresponding LLVM attribute.

Pure lowering annotations (e.g. `align N` from datalayout) are OK on the codegen side — no decision.

## Standing policies

The following emission decisions are unconditional:

| Decision | Effect |
|---|---|
| End-user compiles flip `with_internal_linkage_default(DefaultLinkage::Internal)` so user functions emit `Linkage::Internal` (CLI default ; the stdlib bitcode build leaves it off) | Linker drops dead user functions; smaller binary |
| `!noundef` on every scalar `typed_load` (int, float, pointer) | Axle's init-at-decl invariant makes every scalar load defined ; LLVM can fold comparisons / phi ins without a poison escape hatch. Aggregate loads never carry it, since their padding is undefined |
| Per-fn `"target-cpu"` string attr — the effective target's portable baseline (`x86-64-v2` / `generic`), overridden per axis by `--target-cpu` / `--target-features`, the host CPU only under `--target-cpu native`; the x86-64 baseline carries one feature correction, `-fast-shld-rotate`, so a rotation stays `rol` on hardware of that level | LLVM's IR-level pass pipeline sees the CPU choice before object emission at every level; no level stamps the build machine's CPU |
| Content-addressed globals (string literals, all-constant array literals) are `private unnamed_addr constant` | Linker folds identical literals across translation units |
| Constant-divisor `/` `%` lower to a multiply/shift instead of `idiv` (`ops/const_div.rs`) | Keeps div-heavy loops fast at `-O0`, where no IR strength-reduction pass runs — see [`const-div.md`](const-div.md) |
| `!range` on `Bool` (`i8 [0, 2)`) and `Char` (`i32 [0, 0x110000)`) loads | Lets LLVM drop redundant extensions and fold downstream comparisons |
| `!nonnull` on loads of statically non-null pointers (field loads and locals, from sema's stamps) | Eliminates the null-branch in downstream uses |
| `!prof !{!"branch_weights", cold, hot}` on runtime guards | Overflow / OOM / divide-by-zero / bounds-check guards stay off the hot path |

## The LLVM pass pipeline per opt level

Driven by `compiler/pipeline.rs` (LLVM 21 New Pass Manager via
`Module::run_passes`; the per-pass legacy `PassManager` accessors are
gone):

| Level | IR passes | Codegen scheduler (`to_machine`) |
|---|---|---|
| `-O0` | **none** — `run_pipeline` returns before any pass; the module reaches the backend exactly as codegen wrote it | `None` — every value spilled to a stack slot and reloaded per use, for debuggability |
| `-O1` | the canonicalisation spec plus the cost-model `inline`: `always-inline,inline,mem2reg,sroa,early-cse,simplifycfg`, on a generic machine | `Less` |
| `-O2` | `default<O2>` | `Default` |
| `-O3` | `default<O3>`, then the tail `function(loop-vectorize,instcombine,simplifycfg)` in the same pass-manager request | `Aggressive` |
| `-Os` / `-Oz` | `default<Os>` / `default<Oz>` (size signal lives in the IR pipeline string) | `Default` (clang's approach) |

From `-O2` up, the size levels included, the pipeline also runs `mergefunc` (`MachineLevel::merge_functions`): generics are monomorphised, so two instantiations often have identical bodies.

`OptLevel` asks its questions apart, so a call site says which it means:
`runs_ir_pipeline()` is "any IR pass runs" (`-O ≥ 1`), `runs_optimiser()` is "the
LLVM optimiser runs" (`-O ≥ 2`), `runs_cost_model_inliner()` is "LLVM's inliner
runs" (`-O ≥ 1`). `-O1` answers yes to the first and the third and no to the
second; `-O0` to none.

The canonicalisation spec plus the cost-model `inline` is
what `-O1` carries — so a size-derived `Always`
([`attrs-fn.md`](attrs-fn.md)) is an `inlinehint` there, not a forced
`alwaysinline`, and the model weighs each call site rather than folding every
small body into every caller.

`-O0` runs no pass at all: a floor that runs a
handful of passes is a floor nobody can reason about, and a truly pass-free `-O0`
is the anchor a debug-info pass attaches to.

The `-O3` tail (`MachineLevel::pass_pipeline_tail`, carried as `PassPipeline::tail`) re-runs the loop vectoriser once the spec has finished.

A loop whose unit stride only becomes provable after the spec's own vectoriser slot (a rectangle fill through a 64-bit index into a raw plane) leaves the spec scalar; the second run vectorises it. It is `-O3`'s alone: `-O1` / `-O2` / `-Os` / `-Oz` take their spec as the whole request.

A second full `default<O3>` is a different trade, not taken: it folds more (index guards, dead code) but grows some functions and multiplies the pipeline's own time. The guard is `rect_fill_revectorised_ir`.

The `default<O…>` string covers mem2reg / instcombine / inlining / LICM / DSE / simplifycfg / GVN / loop-unroll / vectorisation in one shot.

At `-O ≥ 2` the pass target machine carries the CPU/feature pair `Compiler::effective_cpu_attrs` answers and is shared between the pass run and object emission; the same pair is stamped as per-fn `"target-cpu"` / `"target-features"` attrs at **every** level, so `-O2` and `-O3` stamp the same CPU as the lower levels.

That pair is the effective target's portable baseline (`x86-64-v2` / `generic`) by default; the host CPU only under an explicit `--target-cpu native` (`Compiler::with_native_tuning`). An explicit `--target-cpu` / `--target-features` names its own axis and wins over the default.

Every machine is built through the one kernel constructor `axle_codegen_llvm_kernel::machine::build_machine` (reloc / code-model SSOT).

When stdlib bitcode was merged, `prepare_user_module` runs a **standalone `globaldce`** (`strip_dead_globals`, generic machine) after `internalize_post_link`, at every level: below `-O2` it is the only pass keeping the unreached stdlib out of object emit, and from `-O2` it keeps it out of the `default<O…>` pipeline, which would otherwise optimise it before its own `globaldce` dropped it.

The fold itself already reads only what the program reaches ([`../pipeline/bitcode-fold.md`](../pipeline/bitcode-fold.md)).

## Inlining native runtime hot leaves (`available_externally`)

**A native runtime function sits behind the opaque `libaxle_runtime.a` boundary, so LLVM inlines it only if its body is folded into the user module.** Measurement picks the targets.

| Leaf folded as `available_externally` | What it is | Source module |
|---|---|---|
| `axle_shared_alloc`, `axle_shared_free`, `axle_shared_downgrade`, `axle_weak_upgrade` | the `Shared<T>` / `Weak<T>` lifecycle; an allocation failure aborts rather than raising, so the body stays small | `src/mem/shared/shared_obj.rs` |
| `axle_string_free` | every owned-`string` drop | `src/ffi/marshal/string_free.rs` |
| `axle_string_byte_at` | the bounds-checked byte read behind `String.byteAt` | `src/ffi/marshal/byte_at.rs` |
| `axle_string_byte_len` | folded, but no call is left to inline (see Limits) | `src/ffi/marshal/string_len.rs` |

Primitives that are emitted as IR need no leaf:

| Primitive | Lowered by (`axle_codegen_lowering/src/`) |
|---|---|
| `RefcountInc` / `Dec`, `ArenaAlloc` | `alloc/refcount/`, `alloc/arena_inline.rs`, `alloc/arena_alloc.rs` |
| `__string_clone`, the container element acquisition | `builtins/string_clone.rs` |

### `__string_clone`

It cannot be a native IR leaf: its allocation is the string-buffer recycler (`axle_string_pool_alloc`), which depends on the runtime's size classes. It follows the shape of the arena allocation instead.

```text
  masked header read ─► pool allocation ─► llvm.memcpy ─► NUL          fast path, emitted as IR
        │ null source · payload past STRING_MAX_PAYLOAD_BYTES · allocation failed
        ▼
  axle_string_clone                        the cold edges; it alone owns the out-of-memory contract
```

The pool call is declared with the allocator attributes (`noalias`), so LLVM sees that the fresh buffer aliases nothing. The stdlib collections reach this code through the merged `STDLIB_BITCODE`.

### How a leaf travels

`axle_runtime`'s build compiles each leaf as a **self-contained** module to **textual** LLVM IR, since the LLVM kernel's `parse_ir` rejects rustc's bitcode encoding. One table declares them: `NATIVE_IR_LEAVES` in `crates/4-runtime/axle_runtime/build/native_ir.rs`. The build generates the registries that `src/embedded.rs` includes.

| Folding (`LeafFolding`) | Registry | Linkage and effect |
|---|---|---|
| `Inline` | `RUNTIME_NATIVE_IR` | `available_externally`, `target-cpu` / `target-features` stripped: the inliner takes the body, the `.a` keeps the real symbol |
| `OutOfLine` | `RUNTIME_LINKONCE_IR` | `linkonce_odr`: the call stays. Holds `axle_sdiv_magic` (see [`const-div.md`](const-div.md)) |
| `LateInline` | `RUNTIME_VECTOR_KERNEL_IR` | `linkonce_odr`, only in a module that names one, inlined after the loop passes: a `vmath` kernel has no caller until the loop vectoriser widens a math call |

The driver registers each array (`Compiler::with_native_ir_leaves`, `with_linkonce_ir_leaves`, `with_vector_kernel_leaves`) on an `axle_codegen_llvm_kernel::module::NativeIrRegistry`. Its `Inline` fold goes through the kernel's `import_ir_as_available_externally`.

`Compiler::import_native_ir` (`axle_codegen/src/compiler/fold.rs`) folds them, only when `Compiler::folds_native_leaves` answers yes. All four must hold:

| Condition | Otherwise |
|---|---|
| `-O ≥ 2` | nothing inlines a leaf |
| the target is the host | the native IR carries the host's datalayout and triple |
| allocations are not counted (`--alloc-stats`, profiling) | an allocation inside an inlined leaf is invisible to the allocator redirect |
| not `NativeLeaves::OutOfLine` | a module that must not depend on the build host |

A build that does not fold keeps the plain cross-boundary call: a performance difference, never a correctness one. `refcount.rs` and `marshal` import the moved bodies and constants from the self-contained modules, so the inlined path and the linked one are the same code; `const` assertions tie the constants to `axle_common::limits`.

### Calls that stay calls

| Function | Why |
|---|---|
| `axle_weak_decrement` | Defined in `refcount.rs`, outside `shared_obj`. With debug assertions stripped its body equals that of `axle_shared_free`, and `mergefunc` would alias two `available_externally` definitions, which is invalid IR |
| `__string_concat` | A stdlib native bound by `malloc`: inlining the wrapper only removes a call around the allocation that dominates |

Guard: `crates/6-tools/axle_cli/tests/integration/native_ir_inline.rs` pins these call counts.

## Why attach so much

LLVM can only do what we prove. Without `!tbaa`, every pointer is assumed to alias every other → no vectorisation, no load hoisting, no inter-load CSE.

Axle has a structural advantage: the static ownership system (`HeapOwned<T>`, `HeapShared<T>`, etc.) carries **more info** than the C++ type system. Exploiting it via annotations = beating clang on some workloads.

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| `axle_string_byte_len` as an inlinable leaf | Folded into the registry, but no call site remains: length reads lower to an inline header load (`__string_byte_len`), so the leaf inlines nothing | Drop its `NATIVE_IR_LEAVES` row in `axle_runtime/build.rs` once no caller can reach the symbol, or give the builtin a call-site fallback that uses it |
| Lexical-scope lifetime markers | Not built; every `@llvm.lifetime` marker spans the function | See the Limits / Uncabled section of [`lifetime-fn.md`](lifetime-fn.md) |
| Compound `x /= y` divisor guard facts | No node carries the divisor's facts, so the guard is always emitted | See the Limits / Uncabled section of [`const-div.md`](const-div.md) |

## See also

- [`attrs-fn.md`](attrs-fn.md) — function-level attributes (`attrs/inline_hint.rs`, `functions/declare.rs`)
- [`attrs-param.md`](attrs-param.md) — parameter attributes (`attrs/param_attrs/`)
- [`metadata.md`](metadata.md) — `!node` metadata catalogue (`metadata/*.rs`)
- [`tbaa.md`](tbaa.md) — which access may carry a `!tbaa` tag; [`tbaa-struct-path.md`](tbaa-struct-path.md) — the tag of a user field
- [`branch-weights.md`](branch-weights.md) — `!prof` weights and the `!unpredictable` hint
- [`lifetime-fn.md`](lifetime-fn.md) — `@llvm.lifetime.*` intrinsics (`intrinsics/lifetime.rs`)
- [`runtime-attrs.md`](runtime-attrs.md) — runtime-fn attribute bundles (`attrs/runtime_attrs/`)
- [`const-div.md`](const-div.md) — constant-divisor strength reduction + division-guard elision (`ops/const_div.rs`, `ops/arith.rs`)
- [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md) — the index of every stamp the rows above read, and the pass that wrote each
- [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) — `may_throw` / `purity` / `termination`, the sema verdicts behind the attribute sets here
