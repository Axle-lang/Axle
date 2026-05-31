# Optimization — catalog of LLVM annotations

`hir_codegen/optimization/` — LLVM annotations (metadata + attributes) attached to the IR to give the backend context.

## Layout

The folder is partitioned by *what kind of LLVM annotation* the
module emits — function/parameter **attribute**, instruction
**metadata** (`!node`), or **intrinsic** (`@llvm.*` call):

```
optimization/
├── attrs/
│   ├── fn_attrs.rs          # nounwind / willreturn / memory(...) on fn decls
│   ├── inline_hint.rs       # alwaysinline / cold / hot
│   ├── runtime_attrs.rs     # pre-computed attr bundles for runtime fns
│   └── param_attrs/
│       ├── aliasing.rs      # noalias / nocapture
│       ├── annotated.rs     # ParamAbiAttrs → LLVM (nonnull / noundef)
│       ├── nullness.rs      # nonnull bookkeeping
│       └── mod.rs
├── metadata/
│   ├── align_md.rs          # align N on loads / stores
│   ├── branch_weights.rs    # !prof !{!"branch_weights", N1, N2}
│   ├── distinct_md.rs       # patch_self_reference — `distinct !{!N, …}` shape
│   ├── invariant_md.rs      # !invariant.load
│   ├── nonnull_md.rs        # !nonnull
│   ├── noundef_md.rs        # !noundef on every typed_load
│   ├── range_md.rs          # !range
│   └── tbaa.rs              # !tbaa (root/leaf/access-tag nodes)
└── intrinsics/
    ├── assume.rs            # @llvm.assume(i1 cond)
    ├── fast_math.rs         # nnan/ninf/nsz/arcp/contract/afn/reassoc flags
    ├── lifetime.rs          # @llvm.lifetime.{start,end}
    └── memcpy_inline.rs     # @llvm.memcpy.inline for small const-size copies (≤ 64 B)
```

Rule of thumb:

| Kind | Where | Applied to |
|---|---|---|
| attribute | `attrs/` | function or parameter declaration |
| metadata  | `metadata/` | a specific instruction (load / store / br / switch / call) |
| intrinsic | `intrinsics/` | a call to an `@llvm.*` symbol |

## Sema → codegen contract

The contract: **sema decides, codegen transcribes**. Annotations requiring a semantic decision (purity, may_throw, alias class) are stamped on the HIR by sema; codegen reads them and emits the corresponding LLVM attribute.

Pure lowering annotations (e.g. `align N` from datalayout) are OK on the codegen side — no decision.

## Standing policies

The following emission decisions are unconditional:

| Decision | Effect |
|---|---|
| End-user compiles flip `with_internal_linkage_default(true)` so user functions emit `Linkage::Internal` (CLI default ; the stdlib bitcode build leaves it off) | Linker drops dead user functions; smaller binary |
| `!noundef` on every `typed_load` value | Axle's init-at-decl invariant makes every load defined ; LLVM can fold comparisons / phi ins without a poison escape hatch |
| Per-fn `"target-cpu"` / `"target-features"` string attrs when opt passes are enabled | LLVM's IR-level pass pipeline sees the host CPU choice before object emission ; `-O0` stays empty for reproducible builds |
| Global string constants are `private unnamed_addr` | Linker folds identical literals across translation units |
| `!range` on `Bool` (`i8 [0, 2)`) and `Char` (`i32 [0, 0x110000)`) loads | Lets LLVM drop redundant extensions and fold downstream comparisons |
| `!nonnull` on loads of heap-pointer locals | Eliminates the null-branch in downstream uses |
| `!prof !{!"branch_weights", cold, hot}` on runtime guards | Overflow / OOM / divide-by-zero / bounds-check guards stay off the hot path |

## Why attach so much

LLVM can only do what we prove. Without `!tbaa`, every pointer is assumed to alias every other → no vectorisation, no load hoisting, no inter-load CSE.

Axle has a structural advantage: the static ownership system (`HeapOwned<T>`, `HeapShared<T>`, etc.) carries **more info** than the C++ type system. Exploiting it via annotations = beating clang on some workloads.

## See also

- [`attrs-fn.md`](attrs-fn.md) — function-level attributes (`attrs/fn_attrs.rs`, `attrs/inline_hint.rs`)
- [`attrs-param.md`](attrs-param.md) — parameter attributes (`attrs/param_attrs/`)
- [`metadata.md`](metadata.md) — `!node` metadata catalog (`metadata/*.rs`)
- [`lifetime-fn.md`](lifetime-fn.md) — `@llvm.lifetime.*` intrinsics (`intrinsics/lifetime.rs`)
- [`runtime-attrs.md`](runtime-attrs.md) — runtime-fn attribute bundles (`attrs/runtime_attrs.rs`)
