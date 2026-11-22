# Optimization — catalogue of LLVM annotations

**What.** The annotations codegen attaches to the IR, which are attributes on functions and parameters, `!` metadata on instructions, and calls to `@llvm.*` intrinsics. Each one tells LLVM a fact it could not otherwise prove.

**Why.** LLVM optimises only what it can prove. Sema knows far more about ownership and aliasing than the IR shows, and these annotations carry that knowledge across.

**How.** `hir_codegen/optimization/` is the catalogue, folder by kind (`attrs/`, `metadata/`, `intrinsics/`). Each annotation reads a fact sema stamped on the HIR (CONV-001) and never derives its own.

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
│   ├── runtime_attrs/       # per-symbol attr bundles: catalogue.rs (the table) + plan.rs (projection + doors) + mod.rs (entry) + hoist_tests.rs
│   ├── memory_effect.rs     # sema's MemoryEffect projected onto LLVM's typed memory(...) attribute
│   ├── names.rs             # the free-form string attribute key alloc-family (allockind is the kernel's AllocFnKind)
│   └── param_attrs/
│       ├── annotated.rs     # noalias
│       ├── nullness.rs      # nonnull / noundef
│       ├── dereferenceable.rs # dereferenceable(N) / align on field-pointer loads
│       ├── ref_attrs.rs     # readonly / writeonly / nocapture
│       └── mod.rs           # param-attr application entry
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

The `intrinsics/` emitters (`assume`, `lifetime`, `memcpy_inline`)
never spell the `@llvm.*` name inline — each forwards to a
`labels::LL_INTR_*` constant (`LL_INTR_ASSUME`,
`LL_INTR_LIFETIME_{START,END}`, `LL_INTR_MEMCPY_INLINE_I64`), so
`labels/` is the one module answering "what LLVM intrinsics does codegen
declare". `memcpy_inline` stamps the pointee alignment on its two
pointer call-args through the kernel helper
`axle_codegen_kernel::annotate::apply_call_param_align` rather than a local literal.
The integer-valued attributes (`allocsize`, `memory`, `dereferenceable`,
`align`) are the kernel's to spell; `optimization::attrs::names` holds only the
free-form *string* key/value attribute `alloc-family`.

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

`OptLevel` asks its questions apart, so a call site says which it means:
`runs_ir_pipeline()` is "any IR pass runs" (`-O ≥ 1`), `runs_optimiser()` is "the
LLVM optimiser runs" (`-O ≥ 2`), `runs_cost_model_inliner()` is "LLVM's inliner
runs" (`-O ≥ 1`). `-O1` answers yes to the first and the third and no to the
second; `-O0` to none. The canonicalisation spec plus the cost-model `inline` is
what `-O1` carries — so a size-derived `Always`
([`attrs-fn.md`](attrs-fn.md)) is an `inlinehint` there, not a forced
`alwaysinline`, and the model weighs each call site rather than folding every
small body into every caller. `-O0` runs no pass at all: a floor that runs a
handful of passes is a floor nobody can reason about, and a truly pass-free `-O0`
is the anchor a debug-info pass attaches to.

The `-O3` tail (`OptLevel::pass_pipeline_tail`, carried as `PassPipeline::tail`)
re-runs the loop vectoriser once the spec has finished. A loop whose unit stride
only becomes provable after the spec's own vectoriser slot (a rectangle fill
through a 64-bit index into a raw plane) leaves the spec scalar; the second run
vectorises it. It is `-O3`'s alone: `-O1` / `-O2` / `-Os` / `-Oz` take their spec
as the whole request. A second full `default<O3>` is a different trade, not
taken: it folds more (index guards, dead code) but grows some functions and
multiplies the pipeline's own time. The guard is `rect_fill_revectorised_ir`.

The `default<O…>` string covers mem2reg / instcombine / inlining /
LICM / DSE / simplifycfg / GVN / loop-unroll / vectorisation in one
shot. At `-O ≥ 2` the pass target machine carries the CPU/feature pair
`Compiler::effective_cpu_attrs` answers and is shared between the pass run and
object emission; the same pair is stamped as per-fn `"target-cpu"` /
`"target-features"` attrs at **every** level, so `-O2` and `-O3` stamp the same
CPU as the lower levels. That pair is the effective target's portable
baseline (`x86-64-v2` / `generic`) by default; the host CPU only under an
explicit `--target-cpu native` (`Compiler::with_native_tuning`). An explicit
`--target-cpu` / `--target-features` names its own axis and wins over the
default. Every machine is built through the one kernel constructor
`axle_codegen_kernel::target::build_machine` (reloc / code-model SSOT).

When stdlib bitcode was merged, `prepare_user_module` runs a
**standalone `globaldce`** (`strip_dead_globals`, generic machine) after
`internalize_post_link`, at every level: below `-O2` it is the only
pass keeping the unreached stdlib out of object emit, and from `-O2` it
keeps it out of the `default<O…>` pipeline, which would otherwise
optimise it before its own `globaldce` dropped it. The fold itself
already reads only what the program reaches
([`../pipeline/bitcode-fold.md`](../pipeline/bitcode-fold.md)).

## Inlining native runtime hot leaves (`available_externally`)

A few native (Rust) runtime functions are genuinely called out-of-line by
user code and live behind the opaque `libaxle_runtime.a` boundary, so LLVM
cannot inline them by default. The leaves folded this way are
`axle_shared_free`, `axle_shared_downgrade` and `axle_weak_upgrade` (the
`Shared<T>` / `Weak<T>` lifecycle, co-located in one leaf), `axle_shared_alloc`
(its OOM aborts rather than raising, so the body is `alloc` plus three stores),
and `axle_string_free` (every owned-`string` drop). `axle_string_byte_at` (the
bounds-checked byte read behind `String.byteAt`) is folded too.
`axle_string_byte_len` is folded as well, but length reads normally lower to an
inline header load, so no call to it is left for the fold to inline (see the
Limits / Uncabled section).

The hottest primitives don't need this: `RefcountInc`/`Dec` and `ArenaAlloc`
are already lowered inline as IR by `hir_codegen/alloc/refcount/` and
`alloc/arena_inline.rs` / `alloc/arena_alloc.rs`. The container element
acquisition `__string_clone` is lowered by `hir_codegen/builtins/string_clone.rs`
too, and the stdlib collections inline through the merged `STDLIB_BITCODE`.
Measurement picks the targets, not principle.

`__string_clone` is the one that could **not** be a native IR leaf: its
allocation is the string-buffer recycler (`axle_string_pool_alloc`), which
depends on the runtime's size classes, and its cold edges reach the
`axle_string_clone` shim. It follows `arena_alloc`'s shape instead: the fast
path (masked header read, pool allocation, `llvm.memcpy`, NUL) is emitted as
IR, and the three cold edges (null source, payload past
`STRING_MAX_PAYLOAD_BYTES`, allocation failing) converge on the shim, which
keeps sole ownership of the out-of-memory contract. The pool call is declared
with the allocator attributes (`noalias`), which is what lets LLVM see that the
fresh buffer aliases nothing. As an opaque call the same copy costs several
times as much, and on `hashmap_string_owned` — one acquisition per put — the
program comes in ahead of the equivalent Rust `.clone()`.

For each such leaf, `axle_runtime`'s `build.rs` compiles a **self-contained**
module (`src/mem/shared/shared_obj.rs`,
`src/ffi/marshal/{string_free,string_len,byte_at}.rs`)
to **textual** LLVM IR (textual because the kernel's `parse_ir` rejects rustc's
*bitcode* encoding even at a matching LLVM version), and generates the
`RUNTIME_NATIVE_IR: &[(&str, &[u8])]` array (`src/lib.rs` `include!`s it)
pairing each leaf's name with its blob — declaring a leaf is a one-line edit
to `build.rs`'s `NATIVE_IR_LEAVES` list; no second list, no hand-written
`include_bytes!`. At `-O ≥ 2` on a host target with allocation counting off
(`--alloc-stats` and profiling builds keep the leaves out of line, because an
allocation inside an inlined leaf is invisible to the allocator redirect, and
so does `NativeLeaves::OutOfLine`, for a module that must not depend on the
build host),
`Compiler::with_native_ir_leaves(axle_runtime::RUNTIME_NATIVE_IR)` registers
the whole batch on `axle_codegen_kernel::module::NativeIrRegistry`, and
`Compiler::import_native_ir` folds it into the user module in one
`NativeIrRegistry::fold_into` call through the kernel's
`import_ir_as_available_externally`, which re-links every definition as
**`available_externally`** with its `target-cpu` / `target-features`
attributes stripped — so the `default<O…>` inliner pulls the body into the
call site while emitting no competing symbol (the real definition stays in
the `.a`, resolving any non-inlined call). It is only inlining metadata: a
non-host or `-O < 2` build keeps the plain cross-boundary call — a perf
difference, never a correctness one. Single-sourcing (`refcount.rs` /
`marshal` import the moved bodies + constants from the self-contained module,
tied to `axle_common::limits` by `const` assertions) means the inlined fast
path and the linked fallback are the same code — no drift.

The out-of-line leaf `axle_sdiv_magic` (the strength-reduction helper) is folded
the same way but as `linkonce_odr`, so it keeps its call (see
[`const-div.md`](const-div.md)).

`axle_weak_decrement` is the one lifecycle call that stays out-of-line by
design. It is defined in `refcount.rs`, outside the `shared_obj` leaf. With
debug assertions stripped its body is byte-identical to `axle_shared_free`'s,
and folding both as `available_externally` would let `-O ≥ 2`'s `mergefunc`
pass try to alias one definition to the other, which is invalid IR (an
`available_externally` definition is not alias-able). It keeps calling the
linked staticlib body instead: correct, just not inlined. The IR-text guard
`native_ir_inline.rs` pins that call count.

`__string_concat` is the other lifecycle-adjacent call that stays a real call:
a stdlib native rather than a runtime leaf, `malloc`-bound, so inlining the
wrapper would only elide a call around the dominant allocation.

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
- [`lifetime-fn.md`](lifetime-fn.md) — `@llvm.lifetime.*` intrinsics (`intrinsics/lifetime.rs`)
- [`runtime-attrs.md`](runtime-attrs.md) — runtime-fn attribute bundles (`attrs/runtime_attrs/`)
- [`const-div.md`](const-div.md) — constant-divisor strength reduction + division-guard elision (`ops/const_div.rs`, `ops/arith.rs`)
- [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md) — the index of every stamp the rows above read, and the pass that wrote each
- [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) — `may_throw` / `purity` / `termination`, the sema verdicts behind the attribute sets here

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| No call site remains for `axle_string_byte_len`; length reads lower to an inline header load | The stdlib still binds the symbol with `@link(symbol = "axle_string_byte_len")`, and the runtime leaf's doc names codegen as a caller for `String.length` and `byteAt` | wrong | `crates/5-stdlib/axle_stdlib/axle/ffi/libc/cstr.axle` (the `axle_string_byte_len` link), `crates/4-runtime/axle_runtime/src/ffi/marshal/string_len.rs` (`axle_string_byte_len`) |
| The leaves folded are the shared, string and `axle_sdiv_magic` ones (`RUNTIME_NATIVE_IR`, `RUNTIME_LINKONCE_IR`) | A third folding, `LateInline`, carries the `vmath` vector kernels (`RUNTIME_VECTOR_KERNEL_IR`, `with_vector_kernel_leaves`), folded only into a module that names them and inlined after the loop passes; this page never mentions it | missing | `crates/4-runtime/axle_runtime/build/native_ir.rs` (`LeafFolding::LateInline`), `crates/3-codegen/axle_codegen/src/compiler/mod.rs` |
