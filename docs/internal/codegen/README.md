# Codegen — HIR → LLVM IR → binary

**What.** Codegen consumes the `HirProgram` sema produced and emits LLVM IR, an object file through the LLVM kernel's `Machine`, and an executable through `lld`.

**Why.** Every shape decision is already stamped on the HIR, so codegen only **transcribes**: it reads a fact and emits the matching sequence.

**How to read it.** Start from the question below. To find the file that lowers a construct, use [*Which file lowers what*](#which-file-lowers-what).

## Start from the question

| You want to know | Page |
|---|---|
| Which lowerer handles this HIR variant | [`pipeline/dispatch/routing.md`](pipeline/dispatch/routing.md) |
| What to do when adding a variant | [`pipeline/dispatch/contract.md`](pipeline/dispatch/contract.md) |
| In which order a module is built | [`pipeline/overview.md`](pipeline/overview.md) |
| How to emit IR without tripping the builder | [`pipeline/ir-kernel.md`](pipeline/ir-kernel.md) |
| Where per-function state lives | [`pipeline/state-carriers.md`](pipeline/state-carriers.md) |
| Why an attribute or metadata is (not) there | [`optimization/overview.md`](optimization/overview.md) |
| How a runtime symbol gets declared and called | [`runtime-interface/runtime-calls.md`](runtime-interface/runtime-calls.md) |
| Why a link fails, or where objects come from | [`binary/linker.md`](binary/linker.md) |
| Which node produced which SSA value | [`introspection.md`](introspection.md) |

## Phases

```text
 HirProgram (stamped by sema)
      │
      ▼
 ┌──────────────────────┐  compiler/pipeline.rs
 │ declare, then emit   │  axle_codegen_lowering
 └──────────┬───────────┘
            ▼
 ┌──────────────────────┐  compiler/fold.rs
 │ fold foreign bitcode │  stdlib, runtime, native leaves
 └──────────┬───────────┘
            ▼
 ┌──────────────────────┐  compiler/pipeline.rs
 │ verify the module    │  broken IR stops here, before a pass reads it
 └──────────┬───────────┘
            ▼
 ┌──────────────────────┐  compiler/pipeline.rs
 │ LLVM pass pipeline   │
 └──────────┬───────────┘
            ▼
 ┌──────────────────────┐  binary/object/  (verify what the passes left, then write)
 │ object file(s)       │
 └──────────┬───────────┘
            ▼
      axle_link  ──► executable
```

## Which file lowers what

Paths below are under `/crates/3-codegen/axle_codegen_lowering/src/`. The two routers are `expr/dispatcher.rs` and `stmt/dispatcher.rs`.

### Expressions (`HirExprKind`)

| HIR variant | Lowerer | Page |
|---|---|---|
| Literals, `Local`, `Param`, `Global` | `expr/leaves/` | [routing](pipeline/dispatch/routing.md) |
| `ArithBinary`, `CmpBinary`, `BitBinary`, `Unary` | `ops/` | [const-div](optimization/const-div.md) |
| `LogicBinary` | `expr/logic.rs` | [control-flow](lowering/control-flow.md) |
| `Call` | `expr/calls.rs` | [calls](lowering/calls.md) |
| `Assign`, `Compound`, `IncDec`, `AddrOf`, `Deref` | `assignment/` | [address-of](lowering/memory/address-of.md) |
| `Ternary`, `Block`, `NullCoalesce` | `expr/control.rs` | [control-flow](lowering/control-flow.md) |
| `Match` | `expr/match_expr.rs` | [control-flow](lowering/control-flow.md) |
| `Cast` (also `T::from`, `T::clamp`, `char::from`) | `expr/casts.rs` | [narrow-checked](lowering/narrow-checked.md), [narrow-convert](lowering/narrow-convert.md) |
| `TupleInit`, `TupleAccess`, `ArrayInit`, `HeapArrayInit`, `ArrayConcat`, `ArrayRepeat` | `aggregates/` | [array-layout](lowering/memory/array-layout.md) |
| `EnumCtor`, `ScopedPath`, `SelfExpr` | `aggregates/` | [type-mapping](types/type-mapping.md) |
| `Field`, `SafeField`, `ArrayLen`, `Index` | `mem/` | [addressing](lowering/memory/addressing.md), [length-source](lowering/memory/length-source.md) |
| `Prefetch` | `mem/prefetch.rs` | [prefetch-hint](lowering/memory/prefetch-hint.md) |
| `HeapAlloc`, `StackAlloc`, `ArenaAlloc`, `SharedAlloc`, `NewArray`, `StructInit` | `alloc/`, `mem/` | [allocation](lowering/memory/allocation.md) |
| `RefcountInc`, `RefcountDec` | `alloc/refcount/` | [lifecycle](lowering/memory/lifecycle.md) |
| `ShareOwned`, `TryUnwrapShared`, `Downgrade`, `UpgradeWeak`, `WeakDec` | `alloc/transitions.rs` | [transitions](lowering/memory/transitions.md) |
| `RangeBinary` | `expr/range_value.rs` | [loops](lowering/loops.md) |
| `StringConcat` | `expr/strings.rs` | [routing](pipeline/dispatch/routing.md) |
| `Spawn` | `concurrency/launch/` | [concurrency](lowering/concurrency.md), [spawn-doors](lowering/spawn-doors.md) |
| `Await`, `AwaitTimeout`, `HandleIsDone`, `HandleIsAlive`, `CoroCreate` | `concurrency/` | [coroutine-await](lowering/coroutine-await.md) |
| `JoinCreate` | `concurrency/join/` | [coroutine-await](lowering/coroutine-await.md) |
| `TypeCheck` | `expr/rtti.rs` | [rtti-tag](types/rtti-tag.md) |
| `FnValue`, `Closure`, `EnvCapture` | `expr/fn_value.rs`, `closures/` | [calls](lowering/calls.md) |
| `LayoutQuery` | `expr/layout_query.rs` | [field-layout](types/field-layout.md) |
| `Call` whose target is a vector builtin | `vector_builtins/` | [SIMD builtins](../simd/builtins.md) |

`MatchType` and `Error` are refused with an internal error: sema removes them.

### Statements (`HirStmtKind`)

| HIR variant | Lowerer | Page |
|---|---|---|
| `If` | `stmt/if_stmt.rs` | [control-flow](lowering/control-flow.md) |
| `While`, `DoWhile`, `ForLoop`, `ForOf` (and `!llvm.loop`) | `loops/` | [loops](lowering/loops.md), [loop-metadata](lowering/loop-metadata.md) |
| `ArrayFill`, `ArrayCopy`, `ArrayMove` | `loops/bulk.rs` | [bulk-idioms](lowering/bulk-idioms.md) |
| `Break`, `Continue`, `Return` | `stmt/` | [scope-exit](lowering/scope-exit.md) |
| `Throw`, `TryCatch`, `LeaveTry` | `exceptions/` | [exceptions](lowering/exceptions.md), [catch-and-finally](lowering/catch-and-finally.md), [unwind-edges](lowering/unwind-edges.md) |
| `Free`, `DropOwnedObject`, `DropTraitObject`, `DropArray`, `FreeArray` | `alloc/free.rs`, `alloc/array_free.rs` | [lifecycle](lowering/memory/lifecycle.md) |
| `ReclaimSlot` | `mem/reclaim_slot.rs` | [lifecycle](lowering/memory/lifecycle.md) |
| `DropEnumPayload`, `DropClosureEnv` | `stmt/drop_enum.rs`, `closures/drop_env.rs` | [lifecycle](lowering/memory/lifecycle.md) |
| `StringFree`, `MutexDestroy`, `CloseStdlibHandle`, `CancelFutureHandle`, `StackDtor` | `stmt/cleanup.rs` | [scope-exit](lowering/scope-exit.md) |
| `Synchronized` | `stmt/synchronized.rs` | [synchronized](runtime-interface/synchronized.md) |
| `SuperCall` | `expr/super_call.rs` | [calls](lowering/calls.md) |
| `VariableDecl` | `stmt/var_decl.rs` | [routing](pipeline/dispatch/routing.md) |

A `Defer` reaching codegen is an internal error: sema's drop insertion replays the deferred body at every exit.

## Every page

**`pipeline/`**

- [overview](pipeline/overview.md): the 3 passes
- [dispatch](pipeline/dispatch.md)
- [routing](pipeline/dispatch/routing.md): stmt and expr tables
- [contract](pipeline/dispatch/contract.md): exhaustiveness, CONV-001 and CONV-002
- [bitcode-fold](pipeline/bitcode-fold.md): folding the stdlib and runtime bitcode
- [state-carriers](pipeline/state-carriers.md): `ProgramCodegen`, `ModuleCg`, `EmitState`
- [ir-kernel](pipeline/ir-kernel.md): what sits behind `cg.ir()`

**`types/`**

- [type-mapping](types/type-mapping.md)
- [naming](types/naming.md)
- [labels](types/labels.md)
- [rtti-tag](types/rtti-tag.md): the `__type_id` slot
- [field-layout](types/field-layout.md): where a field sits

**`lowering/`**

- [calls](lowering/calls.md)
- [control-flow](lowering/control-flow.md): `if`, `match`, value forms
- [scope-exit](lowering/scope-exit.md): `break`, `continue`, `return` and cleanup order
- [narrow-checked](lowering/narrow-checked.md)
- [narrow-convert](lowering/narrow-convert.md)
- [loops](lowering/loops.md)
- [loop-metadata](lowering/loop-metadata.md)
- [bulk-idioms](lowering/bulk-idioms.md): a loop replaced by memset or memcpy
- [exceptions](lowering/exceptions.md): how a throw travels
- [catch-and-finally](lowering/catch-and-finally.md)
- [unwind-edges](lowering/unwind-edges.md): what a failing poll runs
- [concurrency](lowering/concurrency.md): the spawn thunk
- [spawn-doors](lowering/spawn-doors.md): which runtime entry a launch takes
- [coroutine-await](lowering/coroutine-await.md): the coroutine frame and await

**`lowering/memory/`**

- [index](lowering/memory.md)
- [allocation](lowering/memory/allocation.md)
- [addressing](lowering/memory/addressing.md)
- [length-source](lowering/memory/length-source.md)
- [address-of](lowering/memory/address-of.md)
- [array-layout](lowering/memory/array-layout.md)
- [lifecycle](lowering/memory/lifecycle.md)
- [transitions](lowering/memory/transitions.md)
- [prefetch-hint](lowering/memory/prefetch-hint.md)

**`optimization/`**

- [overview](optimization/overview.md)
- [attrs-fn](optimization/attrs-fn.md)
- [attrs-param](optimization/attrs-param.md)
- [runtime-attrs](optimization/runtime-attrs.md)
- [metadata](optimization/metadata.md)
- [tbaa](optimization/tbaa.md)
- [tbaa-struct-path](optimization/tbaa-struct-path.md)
- [branch-weights](optimization/branch-weights.md)
- [lifetime-fn](optimization/lifetime-fn.md)
- [const-div](optimization/const-div.md)

**`runtime-interface/`**

- [runtime-calls](runtime-interface/runtime-calls.md)
- [ffi-resolver](runtime-interface/ffi-resolver.md)
- [synchronized](runtime-interface/synchronized.md)

**`binary/`**

- [target](binary/target.md)
- [object-emit](binary/object-emit.md)
- [codegen-units](binary/codegen-units.md)
- [linker](binary/linker.md)
- [lib-lookup](binary/lib-lookup.md)
- [system-libs](binary/system-libs.md)

The reading surface onto the HIR is `axle_codegen_lowering/src/read/` ([below](#the-reading-surface)).

## Public surface

`Compiler` is the only entry point. It is split across `compiler/`:

| File | Holds |
|---|---|
| `builder.rs` | the builder struct and the `with_*` configuration surface |
| `pipeline.rs` | module preparation and the LLVM pass pipeline |
| `fold.rs` | folding the foreign bitcode and the native leaves into the user module |
| `unit_planning.rs` | how many codegen units there are, and which bodies each owns |
| `emit.rs` | the terminal `compile_hir_to_*` emitters |

Build with `Compiler::new(module_name)`, chain the builders, and finish with
one of the terminal methods.

```rust
// Builders (compiler/builder.rs)
Compiler::new(module_name: impl Into<String>) -> Self
    .with_target(target: Target)           -> Self
    .with_stdlib(meta: StdlibMetadata)     -> Self   // replace the role bindings (default: StdlibMetadata::with_defaults)
    .with_opt_level(level: OptLevel)       -> Self
    .with_internal_linkage_default(linkage: DefaultLinkage) -> Self   // stamp `Linkage::Internal` on user fns
    .with_extra_bitcode(bc: &'static [u8]) -> Self   // fold Axle-defined stdlib/runtime bitcode verbatim
    .with_native_leaves(leaves: NativeLeaves) -> Self        // fold the native leaves into an optimised host build, or keep calls
    .with_native_ir_leaves(leaves: &[(&str, &[u8])]) -> Self  // fold native hot leaves as `available_externally` (inlinable)
    .with_linkonce_ir_leaves(leaves)       -> Self   // fold native leaves as `linkonce_odr` (call kept, body never inlined into a loop)
    .with_vector_kernel_leaves(leaves)     -> Self   // register the runtime vector math kernels, folded late by `fold_vector_kernels`
    .with_link_lib(lib)                    -> Self   // external lib (`-l` / `/DEFAULTLIB:`)
    .with_lib_path(dir)                    -> Self   // search dir (`-L` / `/LIBPATH:`)
    .with_reloc_mode(reloc: Reloc)      -> Self   // pin the reloc model, wins over with_final_exe
    .with_final_exe(artifact: FinalArtifact) -> Self   // final linked ELF/Linux exe → Reloc::Static (`-no-pie`)
    .with_target_cpu_attrs(cpu, features)  -> Self   // explicit `--target-cpu`/`--target-features` override
    .with_native_tuning(tuning: NativeTuning) -> Self   // `--target-cpu native`: tune for the host CPU (host target only)
    .with_codegen_units(units: Option<usize>) -> Self // pin how many object files the binary path emits
    .with_alloc_stats(stats: AllocStats)  -> Self   // diagnostic: count allocations, report at exit
    .with_profile(profile: Profiling)    -> Self   // diagnostic: entry/exit hooks and per-path allocation charge
    .opt_level(&self)                      -> OptLevel  // accessor

// Terminal emitters (compiler/emit.rs)
.compile_hir_to_ir_str(&hir)               -> Result<String,   Vec<CodegenError>>  // LLVM IR text
.compile_hir_to_ir_str_raw(&hir)           -> Result<String,   Vec<CodegenError>>  // LLVM IR text before the pass pipeline (unoptimised)
.verify_lowering(&hir)                     -> Result<(),       Vec<CodegenError>>  // lower at -O0 and verify, write nothing
.compile_hir_to_bitcode(&hir)              -> Result<Vec<u8>,  Vec<CodegenError>>  // LLVM bitcode bytes
.compile_hir_to_bitcode_file(&hir, &path)  -> Result<(),       Vec<CodegenError>>  // bitcode → file
.compile_hir_to_asm(&hir, &path)           -> Result<(),       Vec<CodegenError>>  // .s file
.compile_hir_to_object(&hir, &path)        -> Result<(),       Vec<CodegenError>>  // .o file
.compile_hir_to_binary(&hir, &path, prof)  -> Result<(),       Vec<CodegenError>>  // native executable; `prof: Option<&Profiler>`
```

## Compiler intents

Each configuration that was once a bare `bool` is a two-variant enum from
`compiler/intent.rs`, so a call site reads `with_profile(Profiling::On)`. A
command-line flag crosses into the enum once, through `AllocStats::requested` or
`Profiling::requested`.

| Type | Variants (default first) | Setter it types |
|---|---|---|
| `FinalArtifact` | `Object`, `Executable` | `with_final_exe` |
| `DefaultLinkage` | `External`, `Internal` | `with_internal_linkage_default` |
| `NativeTuning` | `Portable`, `Host` | `with_native_tuning` |
| `AllocStats` | `Off`, `On` | `with_alloc_stats` |
| `Profiling` | `Off`, `On` | `with_profile` |

## Errors

`CodegenError` has five variants:

| Variant | Carries |
|---|---|
| `LlvmError` | LLVM's own refusal |
| `EmitError { message }` | an emission failure, with its message |
| `Unsupported { feature }` | a feature without lowering |
| `Internal` | a fault in the compiler, including a shape the LLVM kernel refused to assemble |
| `Link` | `axle_link`'s `LinkError` whole: a refused link, a missing Axle archive, the missing Windows system libraries |

The LLVM kernel's `IrError` converts into them through one `From` impl. LLVM's
own refusal keeps the `LlvmError` mapping, and a shape the kernel refused to
assemble becomes an `Internal`. Call sites use `?` without naming either.

## Foreign code folded into the user module

Production bitcode merging goes through `with_extra_bitcode`:

- the CLI passes `STDLIB_BITCODE` and `RUNTIME_BITCODE`;
- `compiler/pipeline.rs::prepare_user_module` folds into the user module what
  it reaches of each blob, by need and in blob order
  ([`pipeline/bitcode-fold.md`](pipeline/bitcode-fold.md));
- dead externals are then pruned, before the pass pipeline runs.

`bitcode_link.rs` holds `link_with_stdlib` (a test-only single-blob path) and
`merge_bitcodes` (the stdlib build's merge of its per-module blobs).

Native hot leaves take a second route, through three setters:

- `with_native_ir_leaves` (fed `axle_runtime::RUNTIME_NATIVE_IR`) registers Rust leaves that are also defined in the linked staticlib, and folds them as `available_externally`.
- `with_linkonce_ir_leaves` folds its batch as `linkonce_odr`.
- `with_vector_kernel_leaves` (fed `axle_runtime::RUNTIME_VECTOR_KERNEL_IR`) registers the vector math kernels. `compiler/vector_kernels.rs` folds them under the same gate once a call names one.

The fold is `compiler/fold.rs::import_native_ir`, reached from `fold_foreign_code`. It runs only when all three hold:

1. the optimiser runs (`OptLevel::runs_optimiser()`, `-O ≥ 2`);
2. the target is the host;
3. allocation counting is off, because an allocation inside an inlined leaf is invisible to the allocator redirect.

The optimizer then inlines the leaves instead of calling across the
`libaxle_runtime.a` boundary. See
[`optimization/overview.md`](optimization/overview.md), section "Inlining
native runtime hot leaves".

## Layer

Codegen is layer **L3**.

| Dependency | Role |
|---|---|
| `axle_common`, `axle_diagnostics`, `axle_hir_core`, `axle_hir` | the only domain crates (R-06) |
| `axle_interval` | the stored range codegen reads |
| `axle_codegen_kernel` | back-end kernel with no dependency |
| `axle_codegen_llvm_kernel` | IR-assembly mechanism, HIR-agnostic (R-09) |
| `axle_link` | linking; names no back end |

Codegen depends on **no** `axle_ast`, `axle_sema`, `axle_parser` or `axle_lexer`. See [`pipeline/overview.md`](pipeline/overview.md) §"The IR kernel" and `crates/3-codegen/axle_codegen_llvm_kernel/README.md`.

## Status

HIR-only. The crate consumes `HirProgram` and nothing else from upstream — no AST fallback.

## The reading surface

Every fact codegen consumes was decided by an `axle_sema` pass and stamped on
the HIR (CONV-001). `axle_codegen_lowering/src/read/` is where those stamps are read, and
the only place in `axle_codegen` that may open `cg.hir`.

| File | Facts it answers |
|---|---|
| `read/class/` | provenance (stdlib / handle / exception), zero-init and RTTI policy, ctor and teardown nomination, subclass / trait / catch closures, the exception registrations `main` emits |
| `read/function.rs` | `self` ABI shape, the parameters the signature carries, the declared and effective return types, the machine resume frame, may-throw, coldness, address-taken, intrinsic lowering, purity, termination |
| `read/layout.rs` | enum variants and tag shape, the program's type count |
| `read/local.rs` | a binding's storage class, FFI-string ownership, non-null loads, and the constant element count of the buffer its initialiser fixed |
| `read/memory.rs` | refcount atomicity, the program-wide weak-free discipline |
| `read/parameter.rs` | the LLVM attribute set sema stamped on a parameter slot, and the type it lowers from |
| `read/place.rs` | the `(class, field)` pair a stamped layout decision is keyed on, recovered from the single `HirExpr` a statement lowerer is handed |
| `read/program.rs` | the conditional prologues the entry point emits (SIMD init, class registry, hash seed), the interning tables, the two stamps parked on side tables because their node has no field for them (call-site unwind cleanups, cold `if` arms), and the whole-program premises a piece of LLVM metadata rests on (the array header's write-once claim) |

Each function is a pure read: it borrows `cg`, touches no builder, emits no IR,
and returns either a stamped value or the field's own conservative default. A
fact the HIR does not carry has **no** function here — a reader that would have
to *compute* one is a decision, and belongs in sema.

`axle_codegen_lowering/src/ctx/resolve.rs` and `axle_codegen_lowering/src/ctx/local_index.rs` are the
addressing layer this folder is built on.

- `current_fn`, `type_def`, `current_local` and `current_param` answer *which node*.
- The `read/` functions answer *what it says*.

They are the exemptions to the confinement gate, because a bounds-checked table lookup decides nothing.

## Invariants

1. **All dispatchers exhaustive.** No wildcard on `HirExprKind` / `HirStmtKind` / `HirCallTarget`.
2. **HIR only.** No AST fallback.
3. **No silent fallback.** Variants without lowering → `CodegenError::Unsupported`. Two reads answer where they could refuse: `field_count` (`axle_codegen_lowering/src/read/class/layout.rs`) counts zero fields for an id naming no type, and a trait `is` test over an empty declarer set folds to `false`.
4. **All LLVM labels from `labels/`.**
5. **All runtime symbols from `axle_common::abi`.**
6. **All runtime declarations through `declare_runtime` / `declare_shaped_fn`**, which refuse each other's symbols, usually by way of `RuntimeCall`. `llvm.*` intrinsics go through the LLVM kernel's `module::get_or_declare_fn`.
7. **All allocations dispatch on a sema stamp** — array buffers on the sema-stamped `HirAllocStrategy`, object construction on the HIR variant (`HeapAlloc` / `StackAlloc` / `ArenaAlloc` / `SharedAlloc`). Codegen emits the matching sequence and never re-derives the tier from size or threshold.
8. **Per-loop metadata attached at the latch branch**, never elsewhere.
9. **All IR plumbing through `cg.ir()`** — the guarded `axle_codegen_llvm_kernel::ir::FnBuilder`. The raw `cg.mcg.builder` is reached only through that accessor (`ctx/llvm_helpers.rs`); a lowerer that names it directly is a finding of `axle_internal_lint`'s `raw-builder-in-codegen`.
10. **All value & type downcasts through `downcast::expect_*` / `expect_*_type`** — LLVM's panicking `into_*_value()` / `into_*_type()` are banned in production (`axle_internal_lint`'s `panicking-downcast`).
11. **The HIR is read only through `axle_codegen_lowering/src/read/`** — a lowerer that cannot reach `cg.hir` cannot re-derive a fact from it. The rule holds the node's own fields to the same rule: a field read off a `&HirLocal` / `&HirParameter` / `&HirFunction` is a finding wherever it sits, `id` excepted (`axle_internal_lint`'s `hir-read-outside-reading-surface`).
12. **All allocas in the entry block** — via `ProgramCodegen::entry_slot` over the LLVM kernel's `slot_in_entry` (`axle_internal_lint`, rule `alloca-outside-entry`).
13. **LLVM's backend is invoked through one door, which verifies first** — `axle_codegen_llvm_kernel::machine::verify_and_write`, reached from `binary/object/machine.rs::write_module` (`axle_internal_lint`'s `object-emit-outside-door`). A module written without verification produces an object the linker accepts.

## IR-shape policies

- **Zero-offset GEPs are elided.** A struct-field access at field 0 reuses the receiver's pointer and emits no `getelementptr` (`axle_codegen_lowering/src/mem/index/field_gep.rs`, `cached_struct_field_gep`; pinned by `field_access_zero_index_skips_gep` in `mem/tests.rs`).
- **Zero-field structs skip their zero-initialising store.** `ProgramCodegen::emit_memset_zero` (`alloc/stack.rs`) returns before emitting anything when the struct has no fields.
- **Diamond with identical arms skips the phi.** `Diamond::seal` (`axle_codegen_llvm_kernel/src/regions/diamond.rs`) returns the shared SSA value when both live arms yield the same one and emits no φ (`diamond_both_live_identical_value_skips_the_phi`).
- **Function-signature lowering.** `read::function::effective_return_type` (in `read/function.rs`) returns a borrowed `&HirType` read off the stamped field, so no clone is paid for the lookup.
- **Callable types.** `HirTypeMapper::callable_fn_type` (`axle_codegen_lowering/src/types/callable.rs`) takes the parameters as a slice, `&[&HirType]`.
- **`BlockCaches`** maps are created with 64 buckets each (`CACHE_PRESIZE_BUCKETS`, `Default for BlockCaches`, `ctx/cache/block_cache_state.rs`), so the codegen hot path does not rehash while it fills.
- **`RuntimeCall::build_basic`** delegates to `build` and turns a `None` (a void callee) into a typed `Internal` error that names the symbol (`axle_codegen_lowering/src/runtime/call_builder.rs`).

## See also

- [`../overview/pipeline.md`](../overview/pipeline.md) — codegen's place
- [`../sema/`](../sema/) — the HIR producer
- [`../memory/runtime/allocator-routing.md`](../memory/runtime/allocator-routing.md) — how codegen routes allocs
- `crates/3-codegen/axle_codegen_llvm_kernel/README.md` — the L0 IR-assembly kernel (`FnBuilder`, `regions`, `downcast::expect_*`)

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Zero-length constant array fill | `emit_memset_fill` has no early return for a zero count, so a constant zero fill still emits `@llvm.memset.inline` with length 0. No IR test was located that pins it. | `axle_codegen_lowering/src/aggregates/array/fill.rs` (`emit_memset_fill`) and an IR test in `aggregates/array/` |
| `compile_hir_to_binary` linking on Unix in-process | Unix links through a `cc` driver (`cc`, then `gcc`, then `clang`) that runs `ld.lld`; only the Windows link runs in this process | `crates/3-codegen/axle_link/src/linker.rs` and `axle_codegen_llvm_kernel::machine::lld_link` |
