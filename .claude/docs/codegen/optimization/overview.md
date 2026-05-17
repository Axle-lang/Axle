# Optimization — catalog of LLVM annotations

`hir_codegen/optimization/` — LLVM annotations (metadata + attributes) attached to the IR to give the backend context.

## Catalog

| Module | Attaches what | On what |
|---|---|---|
| `param_attrs/` | `noalias` / `nonnull` / `nocapture` / `dereferenceable` | fn params |
| `fn_attrs.rs` / `inline_hint.rs` | `alwaysinline` / `cold` / `hot` / `nounwind` / `willreturn` / `memory(none/read/write)` | fn declarations |
| `runtime_attrs.rs` | Pre-computed attribute catalog for runtime fns | runtime fn declarations |
| `tbaa.rs` | `!tbaa` (type-based alias analysis) | typed loads / stores |
| `range_md.rs` | `!range` (known bounds) | bool loads, RTTI tag, bounded inductions |
| `invariant_md.rs` | `!invariant.load` | immutable object loads |
| `nonnull_md.rs` | `!nonnull` | proven non-null pointer loads |
| `fast_math.rs` | fast-math flags (`nnan`, `ninf`, `nsz`, `arcp`, `contract`, `afn`, `reassoc`) | float ops |
| `branch_weights.rs` | `!prof !{!"branch_weights", i32 N1, i32 N2}` | `br` / `switch` |
| `align.rs` | `align N` | loads / stores |
| `lifetime.rs` | `@llvm.lifetime.start/end` | StackAlloc bindings |

## Centralisation

All attribute helpers eventually go through `optimization/llvm_attrs/add_attr.rs` (some scattered today, see [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md) §10).

## Sema → codegen contract

The contract: **sema decides, codegen transcribes**. Annotations requiring a semantic decision (purity, may_throw, alias class) are stamped on the HIR by sema; codegen reads them and emits the corresponding LLVM attribute.

Pure lowering annotations (e.g. `align N` from datalayout) are OK on the codegen side — no decision.

## Standing policies

The following emission decisions are unconditional:

| Decision | Effect |
|---|---|
| User functions emit `Linkage::Internal` by default | Linker drops dead user functions; smaller binary |
| Global string constants are `private unnamed_addr` | Linker folds identical literals across translation units |
| `!range !{i8 0, i8 -1}` on `Char` loads from arrays | The value stays in an `i8` register without a needless `zext` |
| `!nonnull` on loads of heap-pointer locals | Eliminates the null-branch in downstream uses |
| `!prof !{!"branch_weights", cold, hot}` on runtime guards | Overflow / OOM / divide-by-zero / bounds-check guards stay off the hot path |

## Why attach so much

LLVM can only do what we prove. Without `!tbaa`, every pointer is assumed to alias every other → no vectorisation, no load hoisting, no inter-load CSE.

Axle has a structural advantage: the static ownership system (`HeapOwned<T>`, `HeapShared<T>`, etc.) carries **more info** than the C++ type system. Exploiting it via annotations = beating clang on some workloads.

## See also

- [`attrs-fn.md`](attrs-fn.md)
- [`attrs-param.md`](attrs-param.md)
- [`metadata.md`](metadata.md)
- [`lifetime-fn.md`](lifetime-fn.md)
