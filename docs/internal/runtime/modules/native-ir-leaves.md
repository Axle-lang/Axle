# Native-IR-leaf fold — inlining hot Rust leaves into user code

**What.** A small set of `axle_runtime` functions is compiled to standalone LLVM
IR and merged into every user module, so LLVM can inline them at the call site.

**Why.** `libaxle_runtime.a` is an opaque boundary: a call into it is a real call
that the optimiser cannot inline. Refcount updates, string length reads and byte
reads are one line of work, so the call costs more than the work.

**How.** `build.rs` (its steps live in `build/`: `native_ir`, `registry`, `pipeline`, `metadata`) turns each leaf into an IR blob and generates a registry.

Codegen imports the blobs at `-O2` and above. Each leaf is either inlined or imported as a discardable symbol.

The staticlib keeps the real definition for any call that is not inlined.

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

`libaxle_runtime.a` is an opaque staticlib boundary: a call from generated user code into it is a real `call`, and the ordinary pass pipeline does not inline across it.

A handful of one-line-of-work leaves pay that call overhead on every `Shared<T>` retain/release and every string length read. So `axle_runtime::RUNTIME_NATIVE_IR` (`crates/4-runtime/axle_runtime/src/embedded.rs`, `include!`d from `$OUT_DIR/native_ir_registry.rs`) carries each one's name paired with a standalone textual-LLVM-IR blob.

`build.rs` generates the blobs from its `NATIVE_IR_LEAVES` list via `rustc --emit=llvm-ir -O -C panic=abort -C debug-assertions=no` for the host target:

- `axle_shared_alloc`, `axle_shared_free`, `axle_shared_dealloc`, `axle_shared_downgrade`, `axle_weak_upgrade` (`mem/shared/shared_obj.rs`, folded as one file)
  — the block-cache calls they make (`axle_shared_cache_alloc` / `axle_shared_cache_free`) stay external declarations that resolve against the staticlib. `compiler/fold.rs` (`restamp_folded`) re-applies their `runtime_attrs` rows, since the fold replaces codegen's own declaration with rustc's.
- `axle_string_free` (`ffi/marshal/string_free.rs`)
- `axle_string_byte_len` (`ffi/marshal/string_len.rs`)
- `axle_string_byte_at` (`ffi/marshal/byte_at.rs`) — bounds-checked byte read, backing `String.byteAt`
- the strength-reduction helper in `src/strength_reduce.rs` (`LeafFolding::OutOfLine`) — carried in `RUNTIME_LINKONCE_IR` and folded as `linkonce_odr`, not `available_externally`
- the vector math kernels in `src/simd_dispatch/vmath.rs` (`LeafFolding::LateInline`) — carried in `RUNTIME_VECTOR_KERNEL_IR`. Neither of the two modes above fits a kernel: it has no caller until the loop vectoriser makes one, so an `available_externally` body is discarded before it could be inlined, and the inliner has run by the time the call exists. `Compiler::fold_vector_kernels` folds the leaf only into a module that names a kernel, as private bodies (`NativeIrRegistry::fold_into_internal`), holds the named ones external through the pipeline, inlines them in the pipeline's tail and sweeps what is left. The whole path is [`../../simd/cpu-dispatch.md`](../../simd/cpu-dispatch.md#how-a-loop-reaches-a-kernel).

Not folded, deliberately: `axle_string_char_count_prefix`
(`ffi/marshal/char_count.rs`, backing `String.length`) is a scan over the bytes
rather than a one-line leaf, so the call it pays is not the cost folding it
would save — the same reason `axle_weak_decrement` stays out. It crosses the
staticlib boundary as a real call.

`axle_codegen::Compiler::with_native_ir_leaves` folds each entry into the user module.

- An entry marked `LeafFolding::Inline` is imported as `available_externally` (target-features stripped).
- An entry marked `LeafFolding::OutOfLine` is imported as `linkonce_odr`, which is how the strength-reduction helper in `src/strength_reduce.rs` is folded.

The fold is gated to `-O ≥ 2` on a host target, because the leaf's IR carries the host data layout.

A caller can also keep every leaf out of line with `Compiler::with_native_leaves(NativeLeaves::OutOfLine)` (`PipelineOptions::native_leaves`). The module then holds only what Axle emitted, the same text for one target whatever machine built the compiler. This is how the benchmark IR floor (`bench_ir_floor`) measures.

The fold is gated on `OptLevel::runs_optimiser()`, the full `default<OX>` pipeline (`-O ≥ 2`). Folding a body in is only worth anything where that pass manager runs to inline it.

LLVM then **inlines** each leaf at its call site instead of crossing the `libaxle_runtime.a` boundary. The staticlib still carries the real definition, so a call the pass manager does not inline resolves against it normally. The `available_externally` import emits no competing symbol.

Because both the folded IR and the linked staticlib body compile from the same Rust source, the inlined fast path and the linked fallback can never drift apart.

`axle_weak_decrement` (`mem/shared/refcount.rs`) is deliberately **excluded**
from this fold: with debug assertions off, its body reduces to the exact
same "null check, tail-call `release_weak`" shape as `axle_shared_free`.
Folding both in as `available_externally` would make them
byte-identical post-optimisation, and at `-O ≥ 2` LLVM's `mergefunc`
pass would then try to replace one with a `GlobalAlias` pointing at the
other — which the verifier rejects (`available_externally` is not a
definition an alias may target). `axle_weak_decrement` keeps calling the
linked staticlib body instead — correct, just not inlined.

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
