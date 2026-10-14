# Optimization — catalogue of LLVM annotations

`hir_codegen/optimization/` — LLVM annotations (metadata + attributes) attached to the IR to give the backend context.

## Layout

The folder is partitioned by *what kind of LLVM annotation* the
module emits — function/parameter **attribute**, instruction
**metadata** (`!node`), or **intrinsic** (`@llvm.*` call):

```
optimization/
├── attrs/
│   ├── inline_hint.rs       # alwaysinline / inlinehint, from the stamped InlineHint
│   ├── call_conv.rs         # fastcc on internal non-address-taken fns (decl + call site)
│   ├── return_attrs.rs      # return-slot nonnull / noundef / noalias
│   ├── pointee.rs           # the dereferenceable(n) / align(n) both positions read
│   ├── runtime_attrs/       # per-symbol attr bundles: catalogue.rs (the table) + plan.rs (projection + doors)
│   └── param_attrs/
│       ├── annotated.rs     # noalias
│       ├── nullness.rs      # nonnull / noundef
│       ├── dereferenceable.rs # dereferenceable(N) / align on field-pointer loads
│       ├── ref_attrs.rs     # readonly / writeonly / nocapture
│       └── mod.rs           # param-attr application entry
│   # (nounwind / cold / willreturn / mustprogress / memory(...) / nofree /
│   #  nosync are attached in ../functions/declare.rs, not here)
├── metadata/
│   ├── align_md.rs          # align N on loads / stores
│   ├── branch_weights.rs    # !prof !{!"branch_weights", N1, N2}
│   ├── dereferenceable_md.rs # !dereferenceable on field-pointer loads
│   ├── invariant_md.rs      # !invariant.load
│   ├── nonnull_md.rs        # !nonnull
│   ├── noundef_md.rs        # !noundef on every typed_load
│   ├── range_md.rs          # !range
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
`labels.rs` is the one file answering "what LLVM intrinsics does codegen
declare". `memcpy_inline` stamps the pointee alignment on its two
pointer call-args through the kernel helper
`axle_codegen_kernel::annotate::apply_call_param_align` rather than a local literal.
The integer-valued attributes (`allocsize`, `memory`, `dereferenceable`,
`align`) are the kernel's to spell; `optimization::attrs::names` holds only the
free-form *string* key/value attributes (`allockind`, `alloc-family`).

## Sema → codegen contract

The contract: **sema decides, codegen transcribes**. Annotations requiring a semantic decision (purity, may_throw, alias class) are stamped on the HIR by sema; codegen reads them and emits the corresponding LLVM attribute.

Pure lowering annotations (e.g. `align N` from datalayout) are OK on the codegen side — no decision.

## Standing policies

The following emission decisions are unconditional:

| Decision | Effect |
|---|---|
| End-user compiles flip `with_internal_linkage_default(true)` so user functions emit `Linkage::Internal` (CLI default ; the stdlib bitcode build leaves it off) | Linker drops dead user functions; smaller binary |
| `!noundef` on every `typed_load` value | Axle's init-at-decl invariant makes every load defined ; LLVM can fold comparisons / phi ins without a poison escape hatch |
| Per-fn `"target-cpu"` string attr — the effective target's portable baseline (`x86-64-v2` / `generic`), overridden per axis by `--target-cpu` / `--target-features`, the host CPU only under `--target-cpu native` | LLVM's IR-level pass pipeline sees the CPU choice before object emission at every level ; no level stamps the build machine's CPU |
| Global string constants are `private unnamed_addr` | Linker folds identical literals across translation units |
| Constant-divisor `/` `%` lower to a multiply/shift instead of `idiv` (`ops/const_div.rs`) | Keeps div-heavy loops fast at `-O0`, where no IR strength-reduction pass runs — see [`const-div.md`](const-div.md) |
| `!range` on `Bool` (`i8 [0, 2)`) and `Char` (`i32 [0, 0x110000)`) loads | Lets LLVM drop redundant extensions and fold downstream comparisons |
| `!nonnull` on loads of heap-pointer locals | Eliminates the null-branch in downstream uses |
| `!prof !{!"branch_weights", cold, hot}` on runtime guards | Overflow / OOM / divide-by-zero / bounds-check guards stay off the hot path |

## The LLVM pass pipeline per opt level

Driven by `compiler/pipeline.rs` (LLVM 21 New Pass Manager via
`Module::run_passes`; the per-pass legacy `PassManager` accessors are
gone):

| Level | IR passes | Codegen scheduler (`to_machine`) |
|---|---|---|
| `-O0` | **none** — the module reaches the backend exactly as codegen wrote it, on a generic machine (`pass_target_machine` returns `None`) | `None` — every value spilled to a stack slot and reloaded per use, for debuggability |
| `-O1` | the canonicalisation spec plus the cost-model `inline`: `always-inline,inline,mem2reg,sroa,early-cse,simplifycfg`, on a generic machine | `Less` |
| `-O2` | `default<O2>` | `Default` |
| `-O3` | `default<O3>` | `Aggressive` |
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

The `default<O…>` string covers mem2reg / instcombine / inlining /
LICM / DSE / simplifycfg / GVN / loop-unroll / vectorisation in one
shot. At `-O ≥ 2` the pass target machine carries the CPU/feature pair
`Compiler::effective_cpu_attrs` answers and is shared between the pass run and
object emission; the same pair is stamped as per-fn `"target-cpu"` /
`"target-features"` attrs at **every** level, so `-O2`/`-O3` no longer stamp
a CPU the lower levels omit. That pair is the effective target's portable
baseline (`x86-64-v2` / `generic`) by default; the host CPU only under an
explicit `--target-cpu native` (`Compiler::with_native_tuning`). An explicit
`--target-cpu` / `--target-features` names its own axis and wins over the
default. Every machine is built through the one kernel constructor
`axle_codegen_kernel::machine::build_machine` (reloc / code-model SSOT).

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
cannot inline them by default: `axle_shared_free`, `axle_shared_downgrade`,
`axle_weak_upgrade` (the `Shared<T>`/`Weak<T>` lifecycle, minus one
deliberate exception below), `axle_string_free` (every owned-`string` drop),
`axle_string_byte_len` (the O(1) length-header read every `HashMap<string>`
probe issues), and `axle_string_byte_at` (the bounds-checked byte read behind
`String.byteAt`). (The *hottest*
primitives don't need this — `RefcountInc`/`Dec` and `ArenaAlloc` are already
lowered inline as IR by `hir_codegen/alloc/refcount/` and
`alloc/arena_inline.rs`, and so is
the container element acquisition `__string_clone` by
`hir_codegen/builtins/string_clone.rs` — and the stdlib collections inline
through the merged `STDLIB_BITCODE`; measurement picks the targets, not
principle.)

`__string_clone` is the one that could **not** be a native IR leaf: it allocates,
so it depends on `malloc` and on the raise path and does not compile
self-contained. It follows `arena_alloc`'s shape instead — the fast path (masked
header read, `malloc`, `llvm.memcpy`, NUL) is emitted as IR and three cold edges
(null source, payload past `STRING_MAX_PAYLOAD_BYTES`, `malloc` returning null)
call the `axle_string_clone` shim, which keeps sole ownership of the
out-of-memory contract. Declaring the allocation as libc `malloc` is what the
inlining buys: LLVM recognises it as an allocation function, so the fresh buffer
is known not to alias. What that buys is a copy the optimiser can see through:
as an opaque call the same copy costs several times as much, and on
`hashmap_string_owned` — one acquisition per put — the program comes in ahead
of the equivalent Rust `.clone()`. The measurements are in the ledger's perf
entry.

For each such leaf, `axle_runtime`'s `build.rs` compiles a **self-contained**
module (`src/mem/shared/shared_obj.rs`,
`src/ffi/marshal/{string_free,string_len,byte_at}.rs`)
to **textual** LLVM IR (textual because the kernel's `parse_ir` rejects rustc's
*bitcode* encoding even at a matching LLVM version), and generates the
`RUNTIME_NATIVE_IR: &[(&str, &[u8])]` array (`src/lib.rs` `include!`s it)
pairing each leaf's name with its blob — declaring a leaf is a one-line edit
to `build.rs`'s `NATIVE_IR_LEAVES` list; no second list, no hand-written
`include_bytes!`. At `-O ≥ 2` on a host target,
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

`axle_weak_decrement` is the one lifecycle call that stays out-of-line by
design: co-located in the same leaf as `axle_shared_free`, its body (stripped
of debug assertions) becomes byte-identical, and `-O ≥ 2`'s `mergefunc` pass
would then try to alias one `available_externally` definition to the
other — invalid IR, since `available_externally` is not an alias-able
definition. It keeps calling the linked staticlib body instead, correct but
not inlined; see `axle_runtime::shared_obj`'s module doc.

`axle_shared_alloc` is folded, not deferred: it is a self-contained leaf
(`src/mem/shared/shared_obj.rs`, folded `Inline`) whose OOM **aborts** rather
than raising, so the body reduces to `alloc` + three stores and every
`new shared T()` inlines at its call site with no post-alloc exception poll.
`__string_concat` is the counterpart that stays a real call: a stdlib native
rather than a runtime leaf, `malloc`-bound, so inlining the wrapper would only
elide a call around the dominant allocation.

## Why attach so much

LLVM can only do what we prove. Without `!tbaa`, every pointer is assumed to alias every other → no vectorisation, no load hoisting, no inter-load CSE.

Axle has a structural advantage: the static ownership system (`HeapOwned<T>`, `HeapShared<T>`, etc.) carries **more info** than the C++ type system. Exploiting it via annotations = beating clang on some workloads.

## See also

- [`attrs-fn.md`](attrs-fn.md) — function-level attributes (`attrs/inline_hint.rs`, `functions/declare.rs`)
- [`attrs-param.md`](attrs-param.md) — parameter attributes (`attrs/param_attrs/`)
- [`metadata.md`](metadata.md) — `!node` metadata catalogue (`metadata/*.rs`)
- [`lifetime-fn.md`](lifetime-fn.md) — `@llvm.lifetime.*` intrinsics (`intrinsics/lifetime.rs`)
- [`runtime-attrs.md`](runtime-attrs.md) — runtime-fn attribute bundles (`attrs/runtime_attrs/`)
- [`const-div.md`](const-div.md) — constant-divisor strength reduction + division-guard elision (`ops/const_div.rs`, `ops/arith.rs`)
- [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md) — the index of every stamp the rows above read, and the pass that wrote each
- [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) — `may_throw` / `purity` / `termination`, the sema verdicts behind the attribute sets here
