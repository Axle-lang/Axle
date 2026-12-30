# Compilation pipeline

**What.** The fixed sequence of phases that turns one `.axle` program into a
native executable.

**Why.** Every other design page assumes a phase boundary described here: a fact
is decided in one phase and only read in the next.

**How to read it.** [*Phase by phase*](#phase-by-phase) says what enters and
leaves each phase, where it is coded and which page details it. The CLI runs all
phases; the LSP runs lex, parse and sema on every edit.

The CLI side is [`axle_cli::pipeline`](/crates/6-tools/axle_cli/README.md).

Two terms recur below. The **AST** is the tree the parser builds from the tokens,
close to the source text. The **HIR** (high-level IR) is the lowered tree that
sema annotates and codegen reads; it is the only input codegen sees.

## Phase by phase

```text
 .axle files
    │  module resolution          axle_project::unit
    ▼
 one UnitFile per module
    │  lex                        axle_lexer
    ▼
 Vec<SpannedToken>
    │  parse                      axle_parser
    ▼
 Program (AST)
    │  lower                      axle_sema_lowering
    ▼
 HirProgram (typed)
    │  rewrite, check, stamp      axle_sema_passes
    ▼
 HirProgram (stamped)
    │  lower to IR, 3 passes      axle_codegen_lowering
    ▼
 LLVM modules
    │  fold bitcode, optimise     axle_codegen
    ▼
 object files
    │  link                       axle_link
    ▼
 executable
```

| Phase | In → out | Entry point | Page |
|---|---|---|---|
| Module resolution | entry file → `UnitFile`s | `axle_project::unit` | [`../lsp/project-model.md`](../lsp/project-model.md) |
| Lex | `&str` → tokens | `axle_lexer::tokenize_with_source` | [`../frontend/README.md`](../frontend/README.md) |
| Parse | tokens → `Program` | `axle_parser::parse_recovering` | [`../frontend/parse-errors.md`](../frontend/parse-errors.md) |
| Sema, lowering | `Program` → typed HIR | `Lowering::run` | [`../sema/lowering/ast-to-hir-contract.md`](../sema/lowering/ast-to-hir-contract.md) |
| Sema, passes | typed HIR → stamped HIR | `ProgramRun::run` | [`../sema/pipeline/sequence.md`](../sema/pipeline/sequence.md) |
| Codegen, lowering | HIR → LLVM modules | `ProgramCodegen::compile` | [`../codegen/pipeline/overview.md`](../codegen/pipeline/overview.md) |
| Codegen, driver | modules → objects | `Compiler::compile_hir_to_binary` | [`../codegen/binary/object-emit.md`](../codegen/binary/object-emit.md) |
| Link | objects → executable | `axle_link::linker::link_to_executable` | [`../codegen/binary/linker.md`](../codegen/binary/linker.md) |

The crate of each phase and its layer are in [`crate-layout.md`](crate-layout.md).
The executable is linked against the four archives (`libaxle_stdlib.a`,
`libaxle_runtime.a`, `libaxle_tls.a`, `libaxle_reactor.a`) through lld, which is
linked into the compiler and called in-process (R-05).

## Key points

- **HIR is the only codegen path.** `axle_codegen` has zero `axle_ast` dependency — it consumes `HirProgram` and nothing else from the upstream phases.
- **Exceptions, strings, generics are not distinct phases.** They are `HirExprKind` / `HirStmtKind` consumed by `axle_codegen_lowering::*`.
- **Sema is pure (L2).** No I/O, no globals, no `process::exit`. Diagnostics are returned (`Result<HirProgram, Vec<SemanticError>>`).
- **Codegen is exhaustive.** The expr/stmt dispatchers have no wildcard arms. Adding a HIR variant breaks codegen compilation until handled.

## Stages

1. **Lexer** — `logos`, longest-match, escape sequences, doc-comments preserved. See `crates/1-frontend/axle_lexer/README.md`.
2. **Parser** — recursive descent for decls/stmts/types, Pratt for expressions. Multi-level error recovery (accumulator + sync + speculation). See `crates/1-frontend/axle_parser/README.md`.
3. **Sema** — driven by `driver::SemaPipeline`, which runs the lowering and then `ProgramRun`, the orchestrator of the passes (one method per phase).

   ```text
   synthesis ─► name registration ─► body lowering ─► freeze
        ─► pre-check transforms ─► blocking checks ─► machine lowering
        ─► post-check transforms ─► analyses
   ```

   The executed sequence, in the order `SemaPipeline::run_recovering` runs it, is [`../sema/pipeline/sequence.md`](../sema/pipeline/sequence.md).

   The blocking-check order is held as data by the pass table in `pipeline/checks_schedule.rs`, run by the kernel driver `axle_sema_kernel::pass::Pipeline`.

   Each row declares a `PassTier` — `Verify`, `Lower` or `Optimise` — and `check_order` refuses a table where an `Optimise` row precedes a `Verify` one, or where anything mandatory `requires` an optional pass. See [`../sema/pipeline/overview.md`](../sema/pipeline/overview.md).

4. **Codegen** — 3 passes: declare types → declare functions → emit bodies. See [`../codegen/pipeline/overview.md`](../codegen/pipeline/overview.md).

   Before the optimisation pass runs, `axle_stdlib::STDLIB_BITCODE` + `axle_runtime::RUNTIME_BITCODE` are folded into the user module by need: only the definitions the program reaches come in, and a whole fold is the fallback when the need cannot be computed.

   A handful of hot native (Rust) runtime leaves (`axle_runtime::RUNTIME_NATIVE_IR` — the `Shared<T>` free/downgrade/upgrade trio and the string free/length-read leaves) are imported as `available_externally` so LLVM inlines them at the call site instead of crossing the opaque `libaxle_runtime.a` boundary.

   See [`../runtime/modules/native-ir-leaves.md`](../runtime/modules/native-ir-leaves.md). This is an IR merge, not link-time optimisation: there is no LTO plugin at the `lld` step.

5. **Binary emission** — `axle_codegen_llvm_kernel::machine::verify_and_write` (the one door, and it verifies first), then lld.

   Windows links **in this process** through `axle_codegen_llvm_kernel`'s `machine::lld_link`, so a user needs no `lld-link.exe` on their `PATH`; Unix spawns a cc driver over `ld.lld`. See [`../codegen/binary/`](../codegen/binary/).

   After a successful link, the CLI's `deploy_link_dlls` (`crates/6-tools/axle_cli/src/pipeline/emit.rs`) copies each `--link-lib` / manifest `[link]` library's `<lib>.dll` found in the `--lib-path` directories next to the produced executable (Windows sidecar deployment).

   A missing DLL is fine (static / system libs); a failed copy warns without failing the build.

## Orchestration (axle_cli::pipeline)

The CLI runs a fixed 4-step sequence (`crates/6-tools/axle_cli/src/pipeline/`),
preceded by **module resolution**:

1. `axle_project::unit` (driven through `axle_cli::project`) resolves the entry
   file's local `use` closure (`crate::a::b` → `<root>/a/b.axle`, plus
   `axle.toml` path dependencies).
2. It renders that closure dependencies-first, one `UnitFile` per module.
3. Each file's imports and alias qualifiers are blanked to equal-length spaces,
   so byte offsets survive and the driver can lex and parse it under its own
   `SourceId`. That is what lets a diagnostic name the module it came from.
4. The declarations are appended into one `Program`.

The LSP builds its file set through `axle_project::model` instead, because an
editor analyses files nobody imported yet.

```rust
let tokens   = axle_lexer::tokenize_with_source(source, source_id)?;
let (program, errs) = axle_parser::parse_recovering(tokens);           // per file
var opts = AnalyzeOptions::with_stdlib(stdlib_metadata());
opts.simd_capabilities = compiler.simd_capabilities();
let hir      = axle_sema::analyze_with_opts(&program, opts)?;          // → axle_hir::program::HirProgram
let bytes    = axle_codegen::Compiler::new(...).compile_hir_to_binary(&hir, &out, Some(prof))?;
```

Notes:

- `stdlib_metadata()` deserialises `STDLIB_METADATA` + `RUNTIME_METADATA` once per process behind a `OnceLock` via `StdlibMetadata::decode_checked`.

  It verifies each blob's `schema_version` against `CURRENT_SCHEMA_VERSION` and returns a typed `MetaDecodeError` (not a raw bincode panic) on decode failure or stale schema.

  A mismatch in the embedded binary is the "binary is corrupt, reinstall" case.

  Both metadata blobs are `include_bytes!`-baked into `axle_stdlib` / `axle_runtime` by their `build.rs`.

- `Compiler::simd_capabilities()` answers for the target and CPU the build emits, from the same `--target`, `--target-cpu` and `--target-features` codegen is given, and is fed back into sema so the `vectorize` checks reject hints the emitted code cannot run.

  Sema records what it planned on the program (`HirProgram::planned_simd`), and `Compiler::compile_module` refuses a plan wider than its own target offers.

  `host_simd_capabilities()` is the host-only snapshot behind it for a native build.

- The same shared `run_analysis_pipeline` powers every `--emit` kind — `{binary,llvm,llvm-raw,bitcode,asm,object,hir,ast,header,decisions}`.

  Only the final step differs per emit kind; `decisions` additionally brackets the analysis with a `axle_sema_decisions` recorder, since the journal records only while one is live.

- **The parsed tree is released when the analysis returns.** The HIR owns everything emission reads, so the driver empties `Program::declarations` before codegen starts (`EmitKind::prints_the_parsed_tree` names the one artefact that still needs it, `--emit=ast`).

  Held through emission, the tree sits under codegen's memory peak for nothing; a new artefact that reads the AST must answer `true` there or it prints an empty program.

- LSP runs the same lex → parse → sema sequence per edit — debounced per URI and off the async reactor (`server/dispatch.rs` / `server/server.rs`).

  Open and save re-analyse immediately. There is no incremental (Salsa) memoisation.

  Sema runs in `for_lsp()` mode — every transform that rewrites the HIR shape is off so hover / signature-help / goto-def land on the user's source bytes.

  `last_good_analysis` retains the previous successful `HirProgram` so non-positional handlers (code actions, bare-identifier completion) stay live while the user types invalid code.

  See [`../lsp/README.md`](../lsp/README.md).

## Architectural invariants

The pipeline upholds the following invariants. They are enforced either by tooling or by compile-time exhaustiveness:

- **Layering (R-01 … R-09).** No `use` of `axle_codegen::*` in sema or vice versa; L1 crates never import from L2/L3/L4; the kernel crates reference no Axle domain type.

  `tools/watchdogs/check_layers.sh` rejects violations.

- **Centralised string surfaces.** Runtime ABI symbol names live in `axle_common::abi::*`. LLVM label strings (`"entry"`, `"then"`, etc.) live in `axle_codegen_lowering::labels::*`.

  Codegen diagnostic strings live in `axle_codegen_lowering::error::msg::*`; sema diagnostic strings live in `SemanticError::*` factories.

- **Single codegen path.** `axle_codegen` has no `axle_ast` dependency at all, and no front-end or sema dependency in its normal dependencies.

  `axle_lexer`, `axle_parser` and `axle_sema` appear only as dev-dependencies, for its tests.

- **Sema owns all checks.** Ownership / exception / type / escape walkers live as sibling top-level modules of `axle_sema_passes` (`hir_checks/`, `hir_passes/memory/escape/`, `hir_analyses/`).

  They are scheduled by `axle_sema_passes::pipeline`, which `axle_sema::analyze_with_opts` runs — there is no separate analyser crate.

- **Exhaustive dispatchers.** `HirExprKind` and `HirStmtKind` are matched without a wildcard arm in `axle_codegen_lowering::*`. Adding a HIR variant fails to compile until codegen handles it.

### CI watchdog scripts

The `tools/watchdogs/check_*.sh` family validates each invariant in CI:

| Script | Rule |
|---|---|
| `check_layers.sh` | Cross-crate dependency layering (R-01 … R-09) |
| `axle_internal_lint` `hir-visit-in-codegen` | Codegen never imports / impls `HirVisit` or `HirVisitMut` |
| `axle_internal_lint` `inline-symbol-literal` | LLVM labels come from `axle_codegen_lowering::labels::*` (or a file-local `const` in `axle_codegen_llvm_kernel`); FFI symbol literals (`"__axle_*"`) come from `axle_common::abi` |
| `axle_internal_lint` `diag-message-inline` | No `format!("{:?}", ty)` at diagnostic sites |
| `axle_internal_lint` `diag-message-inline` | No multi-line `format!()` at diagnostic sites |
| `axle_internal_lint` `no-dummy-span` | No `Span::dummy()` in production code |
| `axle_internal_lint` `unsupported-ratchet` | `CodegenError::Unsupported` count stays at baseline |
| `axle_internal_lint` `no-typeid-zero` | No `TypeId::new(0)` / `TypeId::default()` — the sentinel-id slot is reserved for `axle_hir`'s pre-seeded types |
| `axle_internal_lint` `file-too-long` | Every production file ≤ 450 non-test lines |
| `axle_internal_lint` `hir-walker-in-codegen` | Codegen has no `fn(&HirExpr/Block/Stmt) -> bool/Option/u64/u32/usize/String` — fact extraction belongs in sema. |
| `axle_internal_lint` `hir-read-outside-reading-surface` | Every read of `cg.hir` sits inside `axle_codegen_lowering/src/read/`, the reading surface carrying one function per stamped fact — a lowerer that cannot reach the HIR cannot re-derive a fact from it. |
| `axle_internal_lint` `kind-match-outside-dispatcher` | A `match` / `matches!` naming a `HirExprKind` / `HirStmtKind` variant, only inside the declared dispatchers and variant-unpackers |
| `check_no_hir_stmt_walk_wildcard.sh` | A hand-rolled HIR statement walk (covering ≥3 loop variants) outside an `impl HirVisit*` is exhaustive — every `HirStmtKind` is enumerated so a new variant breaks the build instead of being silently skipped. |
| `check_no_manual_full_hir_walk.sh` | Stricter than the wildcard gate: a statement-kind `match` covering ≥4 loop variants (the signature of a full statement walk) is rejected even when fully enumerated, unless it sits inside an `impl HirVisit* / HirStmtRewrite` or delegates descent to `walk_hir_stmt*` — re-rolling the descent skeleton by hand duplicates `axle_hir::visitor`. |
| `axle_internal_lint` `emit-state-mirror` | `EmitState` cannot re-introduce HashMap mirrors of fields already stamped on `HirLocal`. |
| `axle_internal_lint` `inline-threshold` | A `const` re-declaring a name `axle_common::limits` already holds; the subject list is read from that file |
| `axle_internal_lint` `no-unwrap` | No bare `.unwrap()` in production, anywhere in the workspace |
| `axle_internal_lint` `no-panic-family` | No `panic!` / `unreachable!` / `todo!` / `unimplemented!` (or empty `.expect("")`) in production code — a `const` initialiser excepted, where the compiler evaluates it |
| `axle_internal_lint` `temporal-marker` | No temporal / process markers in a production comment anywhere in the workspace but the two crates that carry the vocabulary to forbid it. |
| `axle_internal_lint` `process-document-pointer` | No production comment points at the process documents (a `.claude/…` path, a `§N`, a ledger or audit reference) — the reason is stated in the comment's own words |
| `axle_internal_lint` `hir-fact-call-in-codegen` | No codegen **call** to an `axle_hir` helper that derives a fact from a `&HirExpr`; the helper names are read off `axle_hir`'s own signatures |
| `axle_internal_lint` `fact-write-outside-setter` | A fact a `set_<fact>` declares is never assigned bare outside the declaring folder. |
| `check_program_tables_pushed_through_one_door.sh` | `HirProgram::{functions,types,globals}` grow only through `push_*` (the append-only half of CONV-027) |
| `axle_internal_lint` `handwritten-hir-function` | Test fixtures use `HirFunction::default()` + targeted overrides ; full struct literals would drift as fields are stamped by new analyses |
| `axle_internal_lint` `bare-id` | An id or a position of the HIR is never carried as a bare integer (CONV-016) |
| `axle_internal_lint` `static-fn-self-arg` | `static fn` dispatch goes through the documented resolution path, no dummy `self` |
| `check_facade_delegates.sh` | A stateless static façade class never re-declares a `extern "C" fn` its module already exposes as a free fn — it delegates |
| `axle_internal_lint` `single-libc-binding` | Every libc/libm symbol has exactly one `@link(symbol = …)` binding, under `ffi/`; consumers go through `use std::ffi::…` |
| `axle_internal_lint` `vestigial-handle` | A `handle : i64` field only lives on a real handle class (one with a constructor or methods that populate it) |
| `check_hash_seed_before_use.sh` | The seed store's predicate stays wired. |
| `check_platform_cross.sh` | The platform-bearing crates (`axle_runtime`, `axle_stdlib`) must `cargo check` for each of the targets listed below. |
| `check_l0_purity.sh` | The kernel crates (`axle_interval`, `axle_sema_kernel`, `axle_codegen_llvm_kernel`) reference no Axle domain type and depend only on `axle_common` / `axle_interval` / `inkwell` (R-09) |
| `axle_internal_lint` `raw-builder-in-codegen` | Every codegen IR op goes through `axle_codegen_llvm_kernel`'s guarded `FnBuilder` (`cg.ir()`); no raw `cg.mcg.builder` use except the `unsafe` GEP builders the kernel cannot wrap |
| `axle_internal_lint` `panicking-downcast` | No panicking LLVM `into_*_value()` / `into_*_type()` downcast in codegen. |
| `axle_internal_lint` `alloca-outside-entry` | Every stack allocation is emitted in the function entry block. |
| `axle_internal_lint` `std-in-runtime-leaf` | `axle_runtime`'s production code names none of `std::{env, fs, io, net, process, thread, time}`. |
| `axle_internal_lint` `lld-reached-outside-door` + `linker-spawned-as-subprocess` | LLD is reached through `axle_codegen_llvm_kernel::machine::lld_link` and nowhere else. |

Details of the longer rules above, by gate:

- `hir-walker-in-codegen`: exempt are `axle_codegen_lowering/src/read/`, the reading surface, where a fact-shaped signature is the reader being declared rather than a decision taken.
- `hir-read-outside-reading-surface`:
  - Gates the *access*, not a helper signature, so the three shapes rustfmt gives `cg.hir` are all matched.
  - The same invariant is asked a second way of a `&HirLocal` / `&HirParameter` / `&HirFunction`: a field read off one of those is the same finding, whether the node came from an accessor or arrived as a parameter — the anchor is the node's type, so the rule does not depend on how it was obtained.
  - The node's own `id` is read anywhere: it addresses the node rather than saying anything about it, and it is what the surface's own readers take.
  - Exempt: `axle_codegen_lowering/src/ctx/resolve.rs` and `axle_codegen_lowering/src/ctx/local_index.rs`, the addressing layer `read/` is built on, and `axle_codegen_lowering/src/units.rs`, the unit partitioner, which `read/` (a private module of the crate) does not serve.
- `check_no_hir_stmt_walk_wildcard.sh`: both spellings of the hole are caught: a `match` closed by a wildcard arm, and a run of `if let HirStmtKind::…` arms, which has no wildcard because falling off the end of the chain *is* the wildcard.
- `emit-state-mirror`: the mirrored fields are `nonneg_locals`, `heap_buf_sizes`, `local_slot_classes`, `owned_ffi_string_locals`.
- `temporal-marker`: the forbidden markers are audit IDs, `in this commit`, `TODO`/`FIXME`/`XXX`/`WIP`, `for now`.
- `fact-write-outside-setter`: on a node, on the payload a pattern binds, or on a fact group a node hands out (`DivFacts` through `div_mut`) (CONV-040).
- `panicking-downcast`: `axle_codegen_llvm_kernel`'s fallible `downcast::expect_*` / `expect_*_type` families surface a typed `IrError::Shape` instead.
- `alloca-outside-entry`: the door is `ProgramCodegen::entry_slot` → `FnBuilder::alloca_in_entry`; `FnBuilder::slot_in_entry` for a caller that wants the typed `Addr` straight. A body-positioned alloca re-allocates per loop iteration.
- `std-in-runtime-leaf`:
  - Each is an entry point whose body reaches `panic!`, and a staticlib fuses its codegen units into one object, so a single edge loads `std`'s unit (panic hook, backtrace reader, demangler) into every compiled program.
  - Every one of them has a seam in the runtime already (`ffi/os_time.rs`, `ffi/os_env.rs`, `ffi/fs_shims/`, `concurrency/thread/os_thread.rs`, `concurrency/sync/platform/*.rs`, `diag.rs`), so the gate carries no allowlist.
  - `Duration` is `core`'s and is spelled `core::time::Duration` for that reason.
- `lld-reached-outside-door` and `linker-spawned-as-subprocess`:
  - Two ways back: a second caller naming the shim's `axle_lld_link_*` symbol, which skips the poison flag that stops a link running on state LLD declared spent;
  - and a `Command::new` naming a linker again, which silently puts `lld-link` back on the user's `PATH` as a requirement.
  - The Unix `cc` driver is exempt — it is not a linker, it supplies `crt1.o` and the sysroot paths.
- `check_hash_seed_before_use.sh`:
  - `HirProgram::uses_hash_key` is written only by the whole-program `hir_analyses::hash_key_usage` (never by an AST-lowering site, which is blind to the container templates).
  - The analysis is scheduled.
  - `emit_hash_seed_init` stays in `main`'s prologue.
  - No pre-main static initialiser is emitted — so no `hash_key` ever hashes against the zero key (the HashDoS guard at the codegen boundary).
- `check_platform_cross.sh`:
  - The targets are `x86_64-pc-windows-gnu`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` and `aarch64-pc-windows-msvc`.
  - Every OS-specific lives behind a single seam, so an import outside it fails the gate instead of breaking the other platform.
  - The `stdlib.bc` / `runtime.bc` each cross build writes must carry that target's triple, not the host's.
  - `axle_tls` is out of scope: `ring` compiles C, so cross-checking it needs a cross `cc`.

The authoritative script → rule mapping is the `Enforcement:` line each rule
carries in `.claude/rules/CONVENTIONS.md`; this table mirrors it. The table is
not the whole lint: every rule `axle_internal_lint` holds is a variant of `Rule`
in `crates/7-dev/axle_internal_lint/src/report.rs`.
`report_large_files.sh` and `track_hardcoded_strings.sh` are
informational (no CI gate).

The line-scanning watchdogs share `tools/watchdogs/lib/test_boundary.sh`, which
computes the inline-test **regions** to exclude: a region opens at a
`#[cfg(test)]` whose next item is a `mod … {` and closes with that module, so a
mid-file `#[cfg(test)] use …;` hides nothing and production code after a test
module is still scanned.

### Debug-build post-conditions of sema

Under `#[cfg(debug_assertions)]`, sema also runs:

- `assert_well_formed()`
- `assert_bodies_hold_no_placeholder()`
- `assert_analyses_ran()`
- `validate_references()`

So a `HirProgram` reaching codegen without every sema analysis having executed
(one bit per pass on `HirProgram::analyses_run: AnalysesRun`) fails loudly in dev
and CI. The bit list and the assertion are generated from one declaration, the
macro over `crates/0-base/axle_hir/src/program/analyses_run.rs`, so a bit cannot
be added without being checked.

## Memory-model guarantees emitted by the pipeline

| Guarantee | Mechanism |
|---|---|
| **Refcount overflow.** A strong-count increment that would overflow aborts. | The runtime never silently wraps. |
| **Refcount last-drop.** Readers on other threads cannot observe a freed object. | An `Acquire` fence is emitted before the destructor / free. |
| **Handle sequence.** A handle whose sequence is at or past the counter is refused. | `NEXT_SEQUENCE` (`concurrency/task/handle_bind.rs`) is a monotonic atomic counter. |
| **Shared allocator size math.** The header offset can never wrap. | `axle_shared_alloc` computes `HEADER_SIZE.checked_add(user_size)`; an overflow is reported as `None`. |
| **Shared free is size-free at the call site.** No stale size reaches `dealloc`. | `axle_shared_free(ptr)` recovers the original allocation size from the header. |
| **Invalid string input.** An interior NUL byte does not panic. | `AxleString::from_rust` raises `IllegalArgumentException` and yields the null string. |
| **Allocator OOM.** An object allocation aborts on every tier. | `axle_shared_alloc` uses `handle_alloc_error`; `malloc` and the arena's `axle_arena_alloc_slow` sit behind codegen's checked-allocation door, which aborts on the null they answer with. |
| **Unhandled throw.** No thread-local arena chunks are leaked at abnormal exit. | `axle_unhandled_exception` calls `axle_arena_free_all` before `exit(1)`. |
| **Zero-byte arena alloc.** No header is consumed. | `axle_arena_allocate(0)` returns `null`. |
| **`huge_calloc` fallback.** The `zeroed` flag is honoured on the fallback path. | When the THP-backed path falls back to plain `malloc`, the implementation honours `zeroed: true` itself. |

`handle_alloc_error` is the `Box::new` / `Rc::new` policy, which lets it fold in as an inlinable native-IR leaf with no post-alloc poll.

## Sema → codegen contract

The contract is **sema decides, codegen transcribes**.

- The blocking checks (ownership, exception, flow-reachability, type) run before any HIR rewrite that depends on them.
  The trivial inliner runs *after* the safety walkers, so inlined consume/borrow patterns cannot bypass them.
- Read-only analyses (`may_throw`, `tail_call`, `purity`, `termination`, `escape`, `thread_locality`) stamp facts on the HIR.
- Codegen reads those facts to choose:

| Choice | Fact it reads |
|---|---|
| Function attributes: the typed `memory(...)` summary, `nounwind`, `mustprogress`, `nofree`, `nosync` | the analyses above |
| Branch-weight hints and allocator routing | the analyses above |
| Atomic or plain strong-count traffic for a `Shared<T>` class | `thread_locality`: an atomic `atomicrmw`, or a plain load/add/sub/store |

  The single-bit `readnone` / `readonly` / `writeonly` *function* enums are rejected by the LLVM verifier and never emitted.
  Codegen never re-derives these facts.
- Throwability is the stamped `HirTypeDef::Exception` variant (`class_is_throwable`), never a name: the `exception` keyword decides it, and `HirClassExport::is_exception` carries it across the stdlib / runtime crate boundary.

  A `base` edge may not cross between the class and exception circuits in either direction (`hir_checks::type_circuit`, E0001).

## LLVM emission policies

Compiler-wide policies attached during emission:

- User functions get `Linkage::Internal` by default; only `main` and FFI exports are external. Dead user functions are dropped by the linker.
- Content-addressed constant globals (array initialisers, drop tables) are emitted `constant`, `private` and `unnamed_addr` through `define_content_addressed`.

  The linker may then fold identical contents across translation units.

- `!range` is attached to the two loads whose value set the language fixes: `Bool` (`i8 [0, 2)`) and `Char` (`i32 [0, 0x110000)`, the tightest single-range superset of the Unicode scalar values).

  So LLVM folds downstream comparisons and drops redundant extensions.

- `!nonnull` is attached to loads of heap-pointer locals, eliminating the null branch in downstream uses.
- `!prof !{!"branch_weights", cold, hot}` is attached to runtime guards (overflow, OOM, divide-by-zero, bounds-check) so they stay off the hot path.

## HIR optimisation catalogue

The HIR-level passes that run by default:

| Pass | Role |
|---|---|
| `param_passing` | Stamps how each parameter crosses the call boundary (a `mut` struct is passed by address, a wide struct a body only reads behind a pointer to a copy made for the call or to the caller's own incoming copy) and lends the caller's place to a by-address parameter as `&argument` |
| `for_of_range_end` | Binds the end of a range `for-of` to a local read once, ahead of the loop, where a body write, a store through a pointer or a call could change it — the language's rule that a range is evaluated when its loop starts |
| `const_fold` | Compile-time arithmetic + bool folding |
| `peephole` | Local algebraic rewrites in `hir_passes/numeric/peephole.rs` (for example `x+0`, `x*1`, `x/1`, `x%1`, `x^x`, `c?x:x`, `!!b`) |
| `strength_reduce` | `Mul` by a power-of-two → shift (negative: shift + negate). `Div` / `Mod` by a power of two → logical shift / mask only on a dividend proven `≥ 0` on every run; otherwise they stay, for the signed rounding asymmetry |
| `self_tail_call` | Self-tail-recursion → `while(true)` loop (TRE) |
| `licm` | Hoists loop-invariant scalar `let`s into the pre-header |
| `cse` | Folds a repeated pure-arithmetic subexpression into one temp |
| `dce` | Dead-code elimination |
| `inline_trivial` | Trivial-body inlining (runs after the safety walkers) |
| `factory_inline` | Replaces `f(args)` with the allocation `f` returns |
| `ctor_inline` | Splices a constructor body into the caller at the `new C(...)` site |
| `escape_analyse` | Stamps the escape verdict (`AllocEscape`) on every allocation and closure — the fact `drop_insertion` reads to decide who owes a scope-exit release |
| `escape_promote` | Rewrites the allocations stamped *confined* off the heap — to `alloca`, or to the arena for a scope-local one |
| `slot_class` | Computes per-local storage class |
| `ptr_offset` | Folds `(p as i64 + k) as ptr<T>` into one in-bounds byte GEP, so codegen emits a `getelementptr` where it emitted a `ptrtoint`/`inttoptr` round trip that loses pointer provenance |
| `unzeroed_alloc` | Skips zero-fill when the next statement fully overwrites the buffer |
| `monotonic_break` | Rewrites `for { if (!flag) … }` into an early-exit loop |
| `safe_field_narrow` | Rewrites a `SafeField` access node into a plain `Field`, where the guard has been proven redundant |
| `gather_literal` | A literal vector list whose lanes all read one fixed-size buffer becomes one `Gather` call |
| `gather_addresses` | A literal vector list whose lanes each call a function that is one raw read becomes one `GatherAddresses` call over the lane addresses |
| `auto_vectorize` | Affine element-wise loops → SIMD main loop + scalar tail |
| `gather_prefetch` | Prepends a statement built out of copies of the table, the index array and the affine index, ending in a `Prefetch` leaf |
| `branch_outline` | Moves a small function's heavy branch into a synthesised `<name>$tail`, kept out of line |
| `abs_idiom` | Recognises hand-written `abs` |
| `array_idioms` | Recognises common array initialisation / copy patterns |
| `refcount_balance` | Inserts `RefcountInc` at every alias site of a `Shared<T>` binding (check-interleaved) |
| `shared_trait_call` | Synthesizes one dispatcher per non-applied `(trait, method)` and rewrites its call sites to it (check-interleaved) |
| `shared_trait_destroy` | Synthesizes one release function per released non-generic trait and rewrites its `DropTraitObject` sites to calls of it (check-interleaved) |
| `drop_insertion` | Emits the end-of-scope cleanups (listed below the table) and stamps the per-call-site unwind cleanups (check-interleaved) |
| `return_widening` | Implicit-widening `Cast` on numeric returns, and the `NullableWrap` of a return into a tagged `T | null`, once the return type is validated (check-interleaved) |

The longer catalogue rows, by pass:

- `drop_insertion`: the cleanups are `RefcountDec` / `Free` / `FreeArray` / `DropArray` / `StringFree` / `MutexDestroy` / `StackDtor` / `DropOwnedObject` / `DropTraitObject` / `DropEnumPayload` / `WeakDec`.

## Runtime safety hygiene

Every `unsafe` block across `axle_runtime` — its `mem/`, `concurrency/` and `ffi/` families, `exception` and `simd_dispatch` — carries an explicit `// SAFETY:` comment documenting the invariants relied on (alignment, header presence, single-writer, …).

## See also

- [`philosophy.md`](philosophy.md) — why this pipeline
- [`crate-layout.md`](crate-layout.md) — which crate does what
- [`kernels.md`](kernels.md) — the kernels the pass scheduler / fixpoint / IR builder come from

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Link-time optimisation of the runtime into user code | Not wired. The runtime is merged as IR for a fixed set of leaves; there is no LTO plugin at the `lld` step. | `axle_codegen` binary emission, after the IR merge. |
| Incremental (memoised) re-analysis in the LSP | Not built. Every edit re-runs lex, parse and sema for the file set. | LSP analysis driver (`axle_lsp`). |
| In-process `lld` on Unix | Not wired. Unix links through a `cc` driver that runs `ld.lld`; only Windows links in-process. | `axle_codegen_llvm_kernel::machine::lld_link`. |
