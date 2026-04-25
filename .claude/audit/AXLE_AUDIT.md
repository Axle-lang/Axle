# Axle compiler — consolidated audit

> Single ledger covering every closed initiative + every still-open
> item across the compiler crates. Each section is what's left of a
> previously separate audit doc after the closed-work narrative was
> stripped. Per-bug rationale lives in the git log (search by
> `BUG-SEMA-*`, `BUG-CG-*`, `BUG-LSP-*` codes).
>
> The performance / debug guide is **not** part of this consolidation
> — it's a reference manual, not an action list. See
> `AXLE_PERF_DEBUG_GUIDE.md`.

## Table of contents

1. [Sema + codegen + ABI](#1-sema--codegen--abi)
2. [Sema architectural coherence](#2-sema-architectural-coherence)
3. [LSP](#3-lsp)
4. [Async / spawn](#4-async--spawn)
5. [Imports — `use path::X` reference](#5-imports--use-pathx-reference)

---

## 1. Sema + codegen + ABI

> **Status: COMPLETED.** Of the 28 issues originally listed (sema +
> codegen + ABI conventions), 26 are closed and one is design-kept.

### Landing map (26 closed)

| # | Item | Landed as |
|---|---|---|
| 1 | BUG-SEMA-24 literal truncation | `expr::literals::int_literal_with_target` threads target context from `var_decl` / `calls` |
| 2 | BUG-CG-24 for-of range | `loops::for_of_range` + `HirStmtKind::ForOf` intercept in `stmt.rs` |
| 3 | BUG-CG-25 alloca in loop | `cg.build_entry_alloca` — every alloca routes through it |
| 4 | BUG-CG-26 `arr[i] = v` asymmetry | `compute_index_gep` shared between read and write paths |
| 5 | Cross-lib-suffix | `find_axle_lib(target, …)` uses `target.is_windows()` |
| 6 | BUG-CG-28 downcast no-op | `msg::DOWNCAST_NEEDS_RTTI` refuses the cast at codegen time |
| 7 | BUG-CG-27 pattern Binding | `match_expr` allocas + stores + inserts the LocalId |
| 8 | `cmp` coercion | `ops::cmp` routes operands through `numeric::coerce_numeric` |
| 9 | SafeField `Unsupported` | `mem::safe_field` emits a real null-guard diamond |
| 10 | `HirType::Error` residual | `resolve_type` returns `Error` for unknown types in user code |
| 11 | Factories `{:?}` | `SemanticError::*` factories receive `&str` from `ctx.pretty_type` |
| 12 | Range standalone | `range_check::check` emits `range_outside_for_of` at sema time |
| 13 | `Target::initialize_native.expect` | `.map_err(internal_err)` in `HirCodegen::new` |
| 14 | `eprintln!` in stdlib_class | No `eprintln!` remains in `stdlib_class.rs` |
| 15 | `HirPattern::Binding(String)` | `Binding(LocalId)` — string form retired |
| 16 | LSP UTF-8 vs UTF-16 | `column_bytes_to_utf16` in `axle_common::source` |
| 17 | `method_fn_id` alloc-in-loop | Slice comparison against `naming::LLVM_SEP` — zero allocations |
| 18 | `intern_string` O(n) | `HirProgram::string_index: HashMap<String, StringId>` |
| 20 | Legacy modules dead | `call_graph.rs`, `field_resolution.rs`, `ownership_map.rs` all deleted from `axle_hir` |
| 21 | `NodeId` vs `HirIds` convention | `NodeId` has `pub u32` + `const fn new` + `.raw()` sugar |
| 22 | `compiler.rs` StdlibMetadata injection | `Compiler::with_stdlib(meta)` threads through `compile_module` |
| 23 | `span_index` complexity | `smallest_enclosing` uses reverse `BTreeMap::range` — output-sensitive |
| 24 | `target.rs` `eprintln!` | Silent fallback to `Arch::X86_64`, no stderr warning |
| 25 | `HirCodegen` mirror tables | `TypeIndices::compute` — populated once, read-only afterwards |
| 26 | Double API factories | Factories take pre-formatted `&str` from `ctx.pretty_type` |
| 27 | `method_tables` asymmetric | Documented in `passes.rs`; codegen resolves via `hir.types[class]` |
| 28 | `escape::clone()` per fn | `HirProgram` split-borrow in `promote_stack_allocations` |

### Remaining

- **#19 `StdlibMetadata::lookup_*` O(M × F).** Still a linear scan
  over modules. The `use path::X` migration short-circuits the
  module lookup to one comparison per call (path is now resolved at
  parse time, not searched), so per-call cost is O(F) not O(M × F).
  Aggregate impact on user compile time is negligible (≤ 6 stdlib
  modules today). Re-open if the stdlib grows past ~50 modules or
  if `find_class_any_module`'s O(M × C) walk shows up in profiles.

### Design constraints (still apply going forward)

These are the architectural invariants the audit's §4 / §5 / §7
landed as actual code; keep them in mind for future contributions.

- **ABI conventions are centralised in `axle_common::abi`**. Before
  adding a hardcoded symbol or label string anywhere, check whether
  the canonical constant already exists:
  - Stdlib FFI mangling → `stdlib_symbol::{mangle, mangle_method}`
  - Stdlib factory naming → `stdlib_naming::{FACTORY_SUFFIX, CTOR_METHOD_SUFFIX, factory_name_for}`
  - Runtime symbol names → `symbol::{ARENA_ALLOCATE, MUTEX_LOCK, SPAWN_I64, …}`
  - Printf format/symbol pairs → `printf_spec::{PRINTF_D_SPEC, …}`
  - Spawn thunk names → `symbol::spawn_thunk_name(idx)`
- **Codegen reads HIR-program tables, not mirrors.** `TypeIndices`
  (in `axle_hir::indices`) is the only computed lookup index; it's
  populated once at compile-start and read-only afterwards.
  Don't reintroduce inline `HashMap`s on `HirCodegen` for ctor /
  class-base / class-by-name lookups — the corresponding
  `cg.indices.*` fields already cover them.
- **Error messages live in their canonical home**:
  - Codegen: `axle_codegen::error::msg::*` factories. No inline
    multi-line `format!(` at the diagnostic site.
  - Sema: named factories on `SemanticError` (`pre_pass_missing`,
    `range_outside_for_of`, `throw_not_throwable`, …).
- **Every alloca routes through `cg.build_entry_alloca`**. Don't
  call `self.builder.build_alloca` directly — the entry-block
  positioning is what keeps `mem2reg` happy and prevents
  alloca-in-loop stack overflows.
- **Read and write paths for the same lvalue share the same
  dispatcher.** The model is `mem::compute_index_gep`: one entry
  point, two callers (`mem::index` for reads, `assignment`
  for writes). Never reintroduce a write-side helper that reads
  `receiver.ty` differently from the read-side.
- **`HirType::Error` short-circuits.** Once sema emits a diagnostic
  carrying `HirType::Error`, every downstream check must absorb it
  silently (no cascade). The `assert_well_formed` debug check
  enforces "no `HirType::Error` reaches codegen".

### Coverage reference

The audit examined `axle_sema`, `axle_codegen`, `axle_hir`,
`axle_common` exhaustively. Not in scope: `axle_ast`,
`axle_lexer`, `axle_parser`, `axle_cli`, `axle_lsp`,
`axle_stdlib`, `axle_runtime`. The LSP audit (§3) and async
audit (§4) cover the runtime-adjacent crates.

---

## 2. Sema architectural coherence

> **Status: COMPLETED.** All five proposed steps (P-01 … P-05) landed.

### Layout invariants (preserved going forward)

- `src/types.rs` does **not** exist at the crate root — there is
  exactly one `types.rs`, in `hir_builder/`.
- Control-flow validity walkers live in `hir_builder/flow.rs`
  (`BoolConditionChecker`, `BreakContinueChecker`, `BareReturnChecker`,
  reachability helpers). The return-type rule lives in
  `hir_builder/return_type.rs`. Don't recombine them under a name
  like `type_check.rs`.
- `RegisterVisitor` / `SignatureVisitor` / `LowerVisitor` live in
  `hir_builder/passes.rs`. `mod.rs` is reserved for entry points
  (`build_hir_*`), `AnalyzeOptions`, and helpers.
- `NamingCache` (in `ctx.rs`) keeps its two-section layout:
  - "Name → Id resolution" (pre-pass, read throughout)
  - "Semantic shape tables" (populated during lowering)

  When you add a field, place it in the right block.
- `spawn` lowering lives in `expr/access.rs` next to `await_expr` —
  not in `pointer_ops.rs`. The two are halves of the concurrency
  expression surface.
- `Cargo.toml` of `axle_sema` depends on `axle_ast`, `axle_common`,
  `axle_hir` only. No upstream (codegen, runtime, CLI) imports.

### Non-goals (still apply)

- **Don't split `expr/calls.rs`.** Function-call and method-call
  resolution share `check_call_signature`, `resolve_return_type`,
  and the builtin lookup. Splitting would force duplication.
- **Don't split `stdlib_class.rs`.** It's a single-purpose synthesis
  pass for stdlib FFI stubs. The fragments would be meaningless
  without each other.
- **Don't split `SemaCtx` into two structs.** `save_function_state` /
  `restore_function_state` need both clusters on the same value to
  mutate atomically. Two `&mut` references would impose churn for
  marginal gain.
- **Don't reorganise `expr/` further.** The 22 files are
  one-concern-per-file at reasonable sizes (50–361 lines).
  `allocation.rs` and `access.rs` are the two largest; both are
  cohesive.
- **Don't change public API signatures.** `analyze`,
  `analyze_with_stdlib`, `analyze_stdlib_module`,
  `analyze_with_opts`, `SemanticError`, `ErrorCode`, `HirProgram`,
  `NodeId`, `SpanIndex`, `AnalyzeOptions` are stable surface.

---

## 3. LSP

> **Status — 2026-04-25**: the three critical bugs (BUG-LSP-01,
> BUG-LSP-02, BUG-LSP-03) are closed. The §3.2 majeurs and §3.3
> mineurs below are still open but non-blocking for production use.
> Salsa incremental layer (Phase 5 of the spec) lives under
> `.claude/roadmap/remaining.md#priority-2`.

### 3.1 Crate shape

| Capability | File | Notes |
|---|---|---|
| Pipeline | `analysis.rs` | lex + parse + sema → `AnalysisReport` |
| Document state | `document.rs` | rope + cached report + `last_good_analysis` |
| Server | `server.rs` | tower-lsp dispatcher, `catch_unwind` per handler |
| hover | `hover.rs` | type + kind under cursor |
| goto-def | `goto.rs` | locals, params, fns, fields, types |
| docSymbols | `document_symbols.rs` | nested classes ⊃ methods |
| completion | `completion.rs` | keywords + stdlib + user; no `.`/`::` context |
| signatureHelp | `signature_help.rs` | enclosing call's signature |
| references | `references.rs` | HIR walk for `RefTarget` usages |
| rename / prepareRename | `rename.rs` | identifier validation + workspace edit |
| inlayHints | `inlay_hints.rs` | `: T` on `let` in visible range |
| semanticTokens | `semantic_tokens.rs` | classification of HIR exprs |
| codeActions | `code_actions.rs` | quick-fixes for E0002 via Levenshtein |
| workspaceSymbols | `workspace_symbols.rs` | substring search across open docs |

Architecture is sound — no refonte required. Issues below are local
fixes.

### Critical (3/3 closed)

| # | Item | Landed as |
|---|---|---|
| BUG-LSP-01 | `prepareRename` always `None` | `rename::prepare` walks `span_index`, runs `classify_cursor`, returns a `RangeWithPlaceholder` |
| BUG-LSP-02 | `signatureHelp` on method picks `methods.first()` | `signature_help::resolve_callee` indexes by `method.0` into the class's method list |
| BUG-LSP-03 | LSP positions in UTF-8 bytes | `axle_common::source::column_bytes_to_utf16` converts each `character` on `span_to_lsp_range` |

### 3.2 Majeurs (open)

| # | Where | Issue |
|---|---|---|
| BUG-LSP-04 | `signature_help::active_param_index` | Returns `args.len() - 1` regardless of cursor — VSCode highlights the last parameter always. Fix: count args whose `span.end <= cursor`. |
| BUG-LSP-05 | `server::reanalyze` | No debounce — full pipeline per keystroke. OK at < 1 kLOC, painful past 5 kLOC. Salsa layer is the proper fix; a 50 ms debounce in the meantime is ~10 lines. |
| BUG-LSP-06 | `inlay_hints::build_hint::find('=')` | Matches the `=` inside `=>` in match arms — hint anchors at the wrong column. Fix: scan for `=` that isn't followed by `>`. |
| BUG-LSP-07 | `code_actions` for E0002 | Coupled to the exact wording of the error message — any reword of `undefined_variable` silently breaks the quick-fix. Fix: compare against `ErrorCode::E0002` instead of substring-matching the message. |
| BUG-LSP-08 | `workspace_symbols::MAX_RESULTS` | Applied per-document instead of globally — opening 10 files lets through 10 × MAX results. Fix: track total in the outer loop. |
| BUG-LSP-09 | `workspace_symbols::matches` | Plain substring (case-insensitive). VSCode users expect fuzzy matching (`fbn` matches `fooBarNew`). Add a Levenshtein or subsequence check. |

### 3.3 Mineurs (open)

| # | Where | Issue |
|---|---|---|
| BUG-LSP-10 | `inlay_hints.rs:104` | `pos` computed and discarded via `let _ = pos;` — one of the two lines is dead. |
| BUG-LSP-11 | `goto::type_span` / `document_symbols::class_span` / `workspace_symbols::first_span` | Types have no primary span; goto-def on a class jumps to its first method. Add `span: Span` on `HirTypeDef::*` and populate at sema time. |
| BUG-LSP-12 | `references.rs:91-98` | Methods, fields, types not navigable via `findAllReferences`. Add `RefTarget::Method` / `Field` / `Type` variants. |
| BUG-LSP-13 | `completion.rs` | No in-scope locals; no `.` / `::` context awareness. Documented as L.3 baseline; ranks below the Salsa work. |
| BUG-LSP-14 | `document.rs` | Comment for `replace_all` says "ropey takes a Range" but the implementation passes a usize index — comment misleads. |
| BUG-LSP-15 | `server::reanalyze` | Theoretical DashMap race — two `didChange` for the same URI could interleave. The window is microseconds and the worst case is recomputing once; fix only if it shows up in practice. |
| BUG-LSP-16 | `semantic_tokens.rs` | Classification dispatch doesn't cover every `HirExprKind` variant — falls through to default for newer additions. Add the missing arms. |

### LSP reference

- Spec: `.claude/docs/specs/12-TOOLING-LSP.md`
- LSP roadmap: `.claude/roadmap/lsp-roadmap.md`
- Phase 5 (salsa incremental): `.claude/roadmap/remaining.md` Priority 2

---

## 4. Async / spawn

> Thread-based MVP is live. State-machine + event-loop async is the
> long-horizon goal; gaps listed below.

### 4.1 Status summary

| Surface                                   | State               | Evidence                                                   |
|-------------------------------------------|---------------------|------------------------------------------------------------|
| `spawn fn(args)` with primitive/ptr args  | ✅ live             | `axle_codegen::hir_codegen::concurrency::spawn_expr`       |
| `spawn new Class(args)`                   | ✅ live             | `SpawnKind::Constructor` in `concurrency.rs`               |
| `await handle` → narrow to HIR type       | ✅ live             | `axle_codegen::hir_codegen::concurrency::await_expr`       |
| OS thread pool (one thread per spawn)     | ✅ live             | `axle_runtime::thread`                                     |
| Reentrant mutex for `synchronized`        | ✅ live             | `axle_runtime::mutex`                                      |
| Stdlib handle classes (atomic, channel)   | ✅ live             | `axle_sema::hir_builder::stdlib_class`                     |
| Concurrency samples                       | ✅ 9 green          | `tests/samples/compile_pass/concurrency/`                  |
| `spawn` on method / lambda / builtin / import | ❌ `Unsupported` | `resolve_target` rejects non-`Function`/`Constructor` `HirCallTarget` |
| Composite (struct / tuple) return types   | ❌ `Unsupported`    | `widen_value_to_i64` primitive-only                        |
| Panic propagation into Axle exception     | ❌ `eprintln!` stub | `thread::axle_await_i64`, blocked on TryCatch              |
| State-machine `async fn` lowering         | ❌ `Unsupported`    | `pending::async_block`, no state struct / poll fn emitted  |
| Event loop (`mio` / `epoll`)              | ❌ absent           | no `EventLoop`, no non-blocking I/O runtime                |
| Semantic rules E0240-E0245                | ❌ 0%               | grep confirms no matches anywhere in `crates/`             |

CPU-bound concurrency is production-ready. I/O-bound non-blocking
async is still on paper only — the state-machine + event-loop model
described in `.claude/docs/specs/10-ASYNC-AWAIT.md` is long-horizon
work.

### 4.2 How the thread-based MVP works

```
       user code                    codegen                          runtime
   ────────────────           ─────────────────              ─────────────────────
   let f = spawn work(x);  →  evaluate x at spawn site    →  axle_spawn_i64(thunk, args_ptr)
                              pack args into heap struct      spawns an OS thread
                              build an internal LLVM thunk    returns i64 handle
                              thunk unpacks, calls work,
                              frees the struct, widens to i64
   let r = await f;        →  axle_await_i64(f)           →  .join()s the thread
                              narrow return i64 → HIR type    panic → eprintln!, returns 0
```

Everything that `spawn` supports compiles end-to-end. The
limitations are variants of "shape the thunk can't emit": method
dispatch, returning a struct larger than i64.

### 4.3 The state-machine / event-loop goal

Preserved here as the north-star for I/O-bound async:

1. An `async fn` is compiled to a **state struct** (captures
   live-across-await locals) + a **`poll(state*, loop*) -> i8`**
   function.
2. The first `poll` call initiates non-blocking I/O (`recv()` on an
   `O_NONBLOCK` socket, …) and returns `PENDING`.
3. `poll` registers the fd with the event loop (`mio` wrapper over
   epoll/kqueue/IOCP) along with `(state*, poll_fn)`.
4. A single dedicated thread sits in `epoll_wait`. When the kernel
   reports a ready fd, it looks up `(state*, poll_fn)` and calls
   `poll` again. The state switches to the next step, reads the
   result, schedules the next I/O, and either returns `READY` or
   `PENDING` again.

This model is what lets 100 000 concurrent connections fit into
a handful of OS threads. It's also what E0240-E0245 presume —
without it, the semantic contract "await is only valid in async
fn" and "async fn returns `AsyncFuture<T>`" can't be enforced
without breaking the thread-based model where `await` is the
`.get()` on a thread handle.

**Implication for semantic rules**: E0240-E0245 ship alongside the
state-machine work. Enforcing them today would break all working
concurrency samples (they use `await` inside `fn main() : i32`, not
inside an `async fn`).

### 4.4 Open-work inventory

Priority order. Full list mirrors
`.claude/roadmap/remaining.md#priority-4--async-refactor`.

1. **`spawn` on method target** — adds `self` as implicit arg 0.
   Same thunk shape as constructor (`SpawnKind::Constructor`),
   ~80 lines once `SpawnKind::Method` lands.
2. **`spawn` on builtin / lambda / import** — each is a small
   specialisation on top of the method work.
3. **Composite return types** — spawn of functions returning
   structs / tuples. Needs boxing into a heap result struct;
   `await` reads and clones.
4. **Panic propagation** — blocked on TryCatch landing pads
   (Priority 1 in `remaining.md`).
5. **State-machine `async fn` lowering** — multi-day; needs
   `collect_await_points`, `compute_live_across_awaits`,
   `build_state_struct`, `build_poll_function`. ~1200 lines estimate.
6. **Event loop runtime** (`mio`, `axle_runtime::event_loop`) —
   multi-day; ~500 lines.
7. **E0240-E0245 semantic rules** — lands with (5)+(6).
8. **Data-race detection** as a `HirVisit` walker — scope a
   design first; needs live-across-task analysis.

### 4.5 Async — current code paths

- Spawn site lowering: `axle_codegen::hir_codegen::concurrency::{spawn_expr, resolve_target, build_thunk, pack_args, emit_ctor_alloc_call}`
- Await narrowing: `axle_codegen::hir_codegen::concurrency::{await_expr, narrow_i64_to_hir_type}`
- Runtime: `axle_runtime::thread::{axle_spawn_i64, axle_await_i64, axle_raw_alloc, axle_raw_free}`
- Mutex: `axle_runtime::mutex::{axle_mutex_lock, axle_mutex_unlock}`
- Stdlib handle classes: `axle_sema::hir_builder::stdlib_class`, `axle_codegen::hir_codegen::allocation::stdlib_handle_new`
- ABI symbols: `axle_common::abi::symbol::{SPAWN_I64, AWAIT_I64, RAW_ALLOC, RAW_FREE, MUTEX_LOCK, MUTEX_UNLOCK}`
- Thunk naming: `axle_common::abi::symbol::spawn_thunk_name`
- Samples: `tests/samples/compile_pass/concurrency/`

---

## 5. Imports — `use path::X` reference

> **Status: COMPLETED.** The migration from `import { X } from "…";`
> to Rust-style `use a::b::X;` is fully landed. The legacy `import`
> token stays reserved and surfaces a rewrite hint via
> `ERR_IMPORT_RETIRED`.

### 5.1 Grammar (current)

```
use_decl      ::= "use" use_path ";"

use_path      ::= path_segment ("::" path_segment)* use_tail?

path_segment  ::= IDENT                              // "std", "io", "Vec"

use_tail      ::= "::" use_tree
                | "as" IDENT                         // alias au niveau feuille
                | (nothing)                          // import du module entier

use_tree      ::= "{" use_item ("," use_item)* ","? "}"   // groupe
                | IDENT ("as" IDENT)?                     // simple item

use_item      ::= IDENT ("as" IDENT)?
                | IDENT "::" use_tree                    // nested group
```

### 5.2 Examples

Valid:

```axle
use std::io;                                              // module seul
use std::io::println;                                     // leaf
use std::io::println as log;                              // leaf + alias
use std::io::{println, eprintln};                         // groupe
use std::io::{println, eprintln as err};                  // groupe + alias sur un item
use std::{io, system};                                    // modules multiples
use std::{io::println, system::sleep};                    // leafs multiples nested
use std::{io::{println, eprintln}, system::{sleep, now}}; // imbrication profonde
```

Invalid (diagnostic expected):

```axle
use std.io::println;           // syntax: `.` instead of `::`
use "std/io"::println;         // syntax: string literal forbidden
use std::io::{};               // syntax: empty group
use std::io::println::foo;     // sema: println is not a module
use std::garbage::something;   // sema E0021: unknown module
```

### 5.3 Design constraints (still apply)

- **No `super::`, `self::`, `crate::`** — Axle has no user-side module
  hierarchy yet. Introduce alongside local imports if/when they land.
- **No glob `*`** — Rust itself discourages globs outside `tests` and
  `prelude`. Add only on demand.
- **No `pub use`** — all `use` directives are file-private. Visibility
  redesign (`export` / `pub`) is a separate initiative.

### 5.4 Imports — current code paths

- Lexer token: `Use` in `axle_lexer::token`
- AST: `axle_ast::declaration::use_decl::{UseDecl, UseTree, UseItem, PathSegment}`
- Parser: `axle_parser::declarations::use_decl::parse_use`
- Sema handler: `axle_sema::hir_builder::passes::on_use`
- Retired-token diagnostic: `axle_parser::messages::ERR_IMPORT_RETIRED`
