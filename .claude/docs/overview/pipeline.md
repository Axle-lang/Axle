# Compilation pipeline

```
.axle source
   │
   ▼
[L2] axle_lexer        : &str → Vec<SpannedToken>
   │
   ▼
[L2] axle_parser       : Vec<SpannedToken> → Program (AST)
   │
   ▼
[L2] axle_sema         : &Program → HirProgram
                         (typing + ownership + exceptions + escape
                          + transforms + checks + analyses)
   │
   ▼
[L3] axle_codegen      : &HirProgram → object file → executable
                         linked against libaxle_runtime.a + libaxle_stdlib.a
                         via lld (subprocess)
```

Orchestrated by [`axle_cli::pipeline`](../../crates/axle_cli/README.md).

## Key points

- **HIR is the only codegen path.** The old AST → codegen + `TypedProgram` path is retired. `axle_codegen` has zero `axle_ast` dependency.
- **Exceptions, strings, generics are not distinct phases.** They are `HirExprKind` / `HirStmtKind` consumed by `axle_codegen::hir_codegen::*`.
- **Sema is pure (L2).** No I/O, no globals, no `process::exit`. Diagnostics are returned (`Result<HirProgram, Vec<SemanticError>>`).
- **Codegen is exhaustive.** The expr/stmt dispatchers have no wildcard arms. Adding a HIR variant breaks codegen compilation until handled.

## Stages

1. **Lexer** — `logos`, longest-match, escape sequences, doc-comments preserved. See `crates/axle_lexer/README.md`.
2. **Parser** — recursive descent for decls/stmts/types, Pratt for expressions. Multi-level error recovery (accumulator + sync + speculation). See `crates/axle_parser/README.md`.
3. **Sema** — 6 stages: stdlib synthesis → pre-passes (preregister + lower) → pre-check transforms → blocking checks → post-check transforms → read-only analyses. See [`../sema/pipeline/overview.md`](../sema/pipeline/overview.md).
4. **Codegen** — 3 passes: declare types → declare functions → emit bodies. See [`../codegen/pipeline/overview.md`](../codegen/pipeline/overview.md).
5. **Binary emission** — `TargetMachine::write_to_file` then `lld` subprocess. See [`../codegen/binary/`](../codegen/binary/).

## Orchestration (axle_cli::pipeline)

The CLI runs a fixed 4-step sequence (`crates/axle_cli/src/pipeline/`):

```rust
let tokens   = axle_lexer::tokenize_with_source(source, source_id)?;
let program  = axle_parser::parse(tokens)?;                            // → axle_ast::Program
let mut opts = AnalyzeOptions::with_stdlib(stdlib_metadata());
opts.simd_capabilities = Some(axle_codegen::host_simd_capabilities());
let hir      = axle_sema::analyze_with_opts(&program, opts)?;          // → axle_hir::HirProgram
let bytes    = axle_codegen::Compiler::new(...).compile_hir_to_binary(&hir, &out)?;
```

Notes:
- `stdlib_metadata()` deserialises `STDLIB_METADATA` + `RUNTIME_METADATA` (bincode) once per process behind a `OnceLock`. Both metadata blobs are `include_bytes!`-baked into `axle_stdlib` / `axle_runtime` by their `build.rs`.
- `host_simd_capabilities()` is cached inside `axle_codegen` and fed back into sema so the `vectorize` checks reject hints unsupported on the host.
- The same shared `run_analysis_pipeline` powers `--emit={binary,llvm,bitcode,asm,object,hir,ast}`. Only the final step differs per emit kind.
- LSP runs the same lex → parse → sema sequence per keystroke (no incremental layer yet); `last_good_analysis` keeps the previous `HirProgram` so hover/completion stay live while the user types invalid code.

## Architectural invariants

The pipeline upholds the following invariants. They are enforced either by tooling (`tools/check_layers.sh`) or by compile-time exhaustiveness:

- **Layering (R-01 … R-08).** No `use` of `axle_codegen::*` in sema or vice versa; L1 crates never import from L2/L3/L4. `tools/check_layers.sh` rejects violations.
- **Centralised string surfaces.** Runtime ABI symbol names live in `axle_common::abi::*`. LLVM label strings (`"entry"`, `"then"`, etc.) live in `axle_codegen::labels::*`. Codegen diagnostic strings live in `axle_codegen::error::msg::*`; sema diagnostic strings live in `SemanticError::*` factories.
- **No legacy paths.** The AST-direct codegen path and the `TypedProgram` wrapper are removed. `axle_codegen` has zero `axle_ast` / `axle_sema` / `axle_parser` / `axle_lexer` dependency.
- **HIR-builder ownership of checks.** Ownership, exception, type and escape checking live in `axle_sema::hir_builder::passes::*` — invoked from the single-pass HIR builder, not from a separate analyser crate.
- **Exhaustive dispatchers.** `HirExprKind` and `HirStmtKind` are matched without a wildcard arm in `axle_codegen::hir_codegen::*`. Adding a HIR variant fails to compile until codegen handles it.

## Memory-model guarantees emitted by the pipeline

- **Refcount overflow.** Strong-count increment saturates-or-aborts; the runtime never silently wraps.
- **Refcount last-drop.** An `Acquire` fence is emitted before the destructor / free, so readers on other threads cannot observe a freed object.
- **Handle table.** `NEXT_HANDLE` is overflow-checked.
- **Shared allocator size math.** `axle_shared_alloc` uses `checked_add(HEADER_SIZE, user_size)` so the header offset can never wrap.
- **Unhandled throw.** `axle_unhandled_exception` calls `axle_arena_free_all` before `exit(1)`; no thread-local arena chunks are leaked at abnormal exit.
- **Zero-byte arena alloc.** `axle_arena_allocate(0)` returns `null`; no header is consumed.
- **`huge_calloc` fallback.** When the THP-backed path falls back to plain `malloc`, the implementation honours `zeroed: true` itself.

## Sema → codegen contract

The contract is **sema decides, codegen transcribes**.

- The blocking checks (ownership, exception, flow-reachability, type) run before any HIR rewrite that depends on them. The trivial inliner runs *after* the safety walkers, so inlined consume/borrow patterns cannot bypass them.
- Read-only analyses (`may_throw`, `tail_call`, `purity`, `termination`, `escape`) stamp facts on the HIR. Codegen reads those facts to choose function attributes (`readnone` / `readonly` / `nounwind`), branch-weight hints, and allocator routing — codegen never re-derives them.
- The exception hierarchy is walked structurally via `is_exception_class()`, not against a name allowlist; user classes that extend `Throwable` are accepted automatically.

## LLVM emission policies

Compiler-wide policies attached during emission:

- User functions get `Linkage::Internal` by default; only `main` and FFI exports are external. Dead user functions are dropped by the linker.
- Global string constants are emitted `private unnamed_addr`, allowing the linker to fold identical literals across translation units.
- `!range !{i8 0, i8 -1}` is attached to `Char` loads from arrays so the value can stay in an `i8` register without a needless `zext`.
- `!nonnull` is attached to loads of heap-pointer locals, eliminating the null branch in downstream uses.
- `!prof !{!"branch_weights", cold, hot}` is attached to runtime guards (overflow, OOM, divide-by-zero, bounds-check) so they stay off the hot path.

## HIR optimisation catalogue

The HIR-level passes that run by default:

| Pass | Role |
|---|---|
| `const_fold` | Compile-time arithmetic + boolean folding |
| `peephole` | Local rewrites in `transforms/peephole.rs` (≈12 pattern families: `x+0`, `x*1`, `x^x`, `!!b`, …) |
| `strength_reduce` | `Mul` by a power-of-two → `Shl` |
| `dce` | Dead-code elimination |
| `inline_trivial` | Trivial-body inlining (runs after the safety walkers) |
| `escape::promote_stack_allocations` | Promotes non-escaping heap allocs to `alloca` |
| `escape::promote_arena_allocations` | Routes scope-local allocs to `axle_arena_allocate` |
| `slot_class` | Computes per-local storage class |
| `uninit_alloc` | Skips zero-fill when the next statement fully overwrites the buffer |
| `monotonic_break` | Rewrites `for { if (!flag) … }` into an early-exit loop |
| `abs_idiom` | Recognises hand-written `abs` |
| `array_idioms` | Recognises common array initialisation / copy patterns |

## Runtime safety hygiene

Every `unsafe` block across `axle_runtime::{arena, refcount, memory, exception, mutex, ffi, thread, marshal}` carries an explicit `// SAFETY:` comment documenting the invariants relied on (alignment, header presence, single-writer, …).

## See also

- [`philosophy.md`](philosophy.md) — why this pipeline
- [`crate-layout.md`](crate-layout.md) — which crate does what
