# Native-IR-leaf fold — inlining hot Rust leaves into user code

**What.** A small set of `axle_runtime` functions is compiled to standalone LLVM IR and merged into every user module, so LLVM can inline them at the call site.

**Why.** `libaxle_runtime.a` is an opaque boundary: a call into it is a real call that the optimiser cannot inline. A `Shared<T>` retain or a string length read is one line of work, so the call costs more than the work.

**How to read it.** The diagram is the pipeline, then the list of leaves, what stays out, and when the fold runs.

| Step | File (under `crates/`) | Entry point |
|---|---|---|
| Choose the leaves | `4-runtime/axle_runtime/build.rs` + `build/` (`native_ir`, `registry`, `pipeline`, `metadata`) | `NATIVE_IR_LEAVES` |
| Carry the blobs | `4-runtime/axle_runtime/src/embedded.rs` | `RUNTIME_NATIVE_IR` |
| Fold into a module | `3-codegen/axle_codegen/src/compiler/builder.rs`, `vector_kernels.rs` | `Compiler::with_native_ir_leaves`, `fold_vector_kernels` |

```text
build.rs  NATIVE_IR_LEAVES row
   │  rustc --emit=llvm-ir -O -C panic=abort -C debug-assertions=no (host target)
   ▼
RUNTIME_NATIVE_IR  (embedded.rs, include! of the generated registry)
   │
   ▼  Compiler::with_native_ir_leaves / with_linkonce_ir_leaves   (-O2 and above)
   ├─ LeafFolding::Inline     ──▶ available_externally  (target features stripped)
   ├─ LeafFolding::OutOfLine  ──▶ linkonce_odr          (kept as a call; LICM may hoist it)
   └─ LeafFolding::LateInline ──▶ internal, by need     (inlined after the loop passes)
   │
   ▼  compiler/fold.rs restamps the runtime_attrs rows the fold replaced
default<OX> pipeline inlines the leaf at its call site
   │  a call it does not inline resolves to the body in libaxle_runtime.a
   ▼
linker (lld)
```

## The leaves

`build.rs` compiles each listed file with `rustc --emit=llvm-ir -O -C panic=abort -C debug-assertions=no` for the host target:

| Leaf | File | Note |
|---|---|---|
| `axle_shared_alloc`, `axle_shared_free`, `axle_shared_dealloc`, `axle_shared_downgrade`, `axle_weak_upgrade` | `mem/shared/shared_obj.rs` | the block-cache calls they make stay external declarations; `restamp_folded` re-applies their `runtime_attrs` rows |
| `axle_string_free` | `ffi/marshal/string_free.rs` | |
| `axle_string_byte_len` | `ffi/marshal/string_len.rs` | |
| `axle_string_byte_at` | `ffi/marshal/byte_at.rs` | bounds-checked, backs `String.byteAt` |
| strength-reduction helper | `src/strength_reduce.rs` | `LeafFolding::OutOfLine`, carried in `RUNTIME_LINKONCE_IR` |
| vector math kernels | `src/simd_dispatch/vmath.rs` | `LeafFolding::LateInline`, carried in `RUNTIME_VECTOR_KERNEL_IR` |

### The three folding modes

| `LeafFolding` | Imported as | Effect |
|---|---|---|
| `Inline` | `available_externally`, target features stripped | inlined; emits no competing symbol |
| `OutOfLine` | `linkonce_odr` | kept as a call that LICM may hoist |
| `LateInline` | `internal`, only when the module names it | for kernels |

A kernel has no caller until the loop vectoriser makes one: an `available_externally` body would be discarded first, and the inliner has already run. So `Compiler::fold_vector_kernels` folds it only into a module that names one (`NativeIrRegistry::fold_into_internal`), holds it external through the pipeline, inlines in the pipeline's tail and sweeps the rest ([how a loop reaches a kernel](../../simd/cpu-dispatch.md#how-a-loop-reaches-a-kernel)).

## What is not folded

Not folded, deliberately: `axle_string_char_count_prefix`
(`ffi/marshal/char_count.rs`, backing `String.length`) is a scan over the bytes
rather than a one-line leaf, so the call it pays is not the cost folding it
would save — the same reason `axle_weak_decrement` stays out. It crosses the
staticlib boundary as a real call.

## When the fold runs

- Only at `-O >= 2` (`OptLevel::runs_optimiser()`, the full `default<OX>` pipeline) and on a host target, because the leaf's IR carries the host data layout.
- A caller can keep every leaf out of line with `Compiler::with_native_leaves(NativeLeaves::OutOfLine)` (`PipelineOptions::native_leaves`). The module then holds only what Axle emitted, the same text whatever machine built the compiler; the benchmark IR floor (`bench_ir_floor`) measures this way.
- The staticlib keeps the real definition, so a call the pass manager does not inline resolves against it. Both bodies compile from one Rust source, so they cannot drift.

## Why `axle_weak_decrement` stays out

`axle_weak_decrement` (`mem/shared/refcount.rs`) is deliberately **excluded**
from this fold: with debug assertions off, its body reduces to the exact
same "null check, tail-call `release_weak`" shape as `axle_shared_free`.
Folding both in as `available_externally` would make them
byte-identical post-optimisation, and at `-O ≥ 2` LLVM's `mergefunc`
pass would then try to replace one with a `GlobalAlias` pointing at the
other — which the verifier rejects (`available_externally` is not a
definition an alias may target). `axle_weak_decrement` keeps calling the
linked staticlib body instead — correct, just not inlined.

## Not link-time optimisation

This fold is **not** link-time optimisation: it merges standalone
per-function IR blobs one function at a time before the single
`default<OX>` New-Pass-Manager pipeline runs (`axle_codegen`'s
`Compiler::prepare_user_module` links `axle_stdlib::STDLIB_BITCODE` +
`axle_runtime::RUNTIME_BITCODE` verbatim, then imports the native-IR
leaves, before that optimisation pass ever runs). There is no LTO plugin
at the `lld` link step; `LINKER_LTO_O2` (`-Wl,-O2`) is lld's own
string/section-merging flag, not cross-module LTO.

## See also

- [`../README.md`](../README.md) — the runtime index and linkage shape
- [`memory.md`](memory.md) — the refcount and string leaves this folds
- [`../../codegen/optimization/overview.md`](../../codegen/optimization/overview.md) — where the fold sits among the other optimisations
- [`../migration-to-axle.md`](../migration-to-axle.md) — which Rust natives could be written in Axle instead of folded.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `axle_weak_decrement` | Not folded, by design. Folding it would make it byte-identical to `axle_shared_free` and invite an alias the verifier rejects. It stays a real call into the staticlib. | A fold that deduplicates the two bodies before the registry is generated. |
| `axle_string_char_count_prefix` (backing `String.length`) | Not folded, by design. It is a scan rather than a one-line leaf, so the call costs little relative to the work. | Only if the scan is reshaped into a leaf. |
