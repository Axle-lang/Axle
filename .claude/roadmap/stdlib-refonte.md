# Stdlib Refonte — Phases 1 through 3 done

**Status: foundation landed, 10 of 13 audit phases remaining.**
The stdlib is now structurally ready to become a precompiled
artefact: `.axle` sources are under `axle/`, Rust impls under
`native/`, the `axle_stdlib_macros` crate exists with a working
`#[axle_native]` attribute, and the six prelude FFI symbols are
actually exported in the staticlib. What the audit calls "no
user program compiles realistically" is still partially true —
class methods still need a handle table — but for free
functions the pipeline from Axle surface down to a real Rust
symbol is in place.

## Audit reference

`.claude/audit/AXLE_STDLIB_REFONTE.md`

- **§1** — diagnostic of the pre-refonte state. Read once then
  archive; everything below assumes you believe it.
- **§2** — six guiding principles. P1 ("stdlib is a compiled
  artefact embedded in `axle.exe`") and P5 ("zero catalog
  hardcoding") drive the design.
- **§4.2** — target directory layout. Done.
- **§5** — six-step build pipeline. **Not started** (§5.1/5.2 are
  cheap follow-ups).
- **§7** — FFI mangling convention. Mechanically applied in S.3;
  unit-tested in `axle_stdlib_macros`.
- **§8** — marshalling types. `AxleString` / `AxleException` done
  in S.2b.
- **§9** — three classes of builtins. Prelude free functions
  (Class 1) exported; Classes 2 and 3 still hardcoded in
  sema/codegen.
- **§16** — 13-phase migration plan. Phases 1, 2, 3 done. Phases
  4–13 listed below.

## Phase ledger

Each row = one `git log --oneline | grep "Notion S\."` commit.

| Phase | Commit | What landed |
|---|---|---|
| **S.1** | `f3fe278` | New crate `axle_stdlib_macros` with `#[axle_native]` → `#[no_mangle] pub extern "C"`. Two integration tests prove the ABI. (Audit §5.3 / §16 Phase 1.) |
| **S.2a** | `51ff8e2` | `crates/axle_stdlib/src/*.axle` moved to `crates/axle_stdlib/axle/*.axle`. Sema loader default path updated. (Audit §4.2 / §16 Phase 2, half 1.) |
| **S.2b** | `95fdf35` | `crates/axle_stdlib/src/*.rs` (io, collections, concurrent, net, errors) moved to `crates/axle_stdlib/native/*.rs`. New `native/marshal.rs` with `AxleString` + `AxleException` (§8.3 / §8.4). `src/lib.rs` re-export shim. (Audit §4.2 / §4.5 / §8.3-4 / §16 Phase 2, half 2.) |
| **S.2c** | `b74017b` | `axle/prelude.toml` (free fns + types + internal fns — §4.3) + `axle/system.axle` (new `std/system` module for exit/sleep/now — §4.2). Declarative only; runtime still on hardcoded path. |
| **S.3** | `ab1eba5` | Six real `__axle_stdlib_*` FFI symbols exported from the staticlib: `io_print`, `io_println`, `io___string_concat`, `system_exit`, `system_sleep`, `system_now`. Verified via `llvm-nm`. (Audit §16 Phase 3 for the prelude subset.) |

## Key source locations

```
crates/axle_stdlib_macros/        proc-macro crate (axle_native)
├── Cargo.toml                    proc-macro = true
├── src/lib.rs                    57 lines, one attribute macro
└── tests/expansion.rs            2 integration tests

crates/axle_stdlib/
├── Cargo.toml                    now deps on axle_stdlib_macros
├── axle/                         .axle signatures
│   ├── prelude.toml              declarative prelude (not yet consumed at runtime)
│   ├── io.axle
│   ├── collections.axle
│   ├── concurrent.axle
│   ├── net.axle
│   └── system.axle               new, declares exit/sleep/now
├── native/                       Rust FFI
│   ├── mod.rs                    submodules root
│   ├── marshal.rs                AxleString + AxleException (§8)
│   ├── system.rs                 3 #[axle_native] — exit/sleep/now
│   ├── io.rs                     3 #[axle_native] at top — print/println/__string_concat
│   ├── collections.rs            not yet FFI-exported (handle table pending)
│   ├── concurrent.rs             not yet FFI-exported
│   ├── net.rs                    not yet FFI-exported
│   └── errors.rs                 (still Rust-only helper types)
└── src/lib.rs                    re-export shim, `#[path = "../native/mod.rs"]`
```

## What's exported today

`llvm-nm --defined-only target/release/axle_stdlib.lib | grep " T __axle_stdlib_"`:

```
__axle_stdlib_io___string_concat
__axle_stdlib_io_print
__axle_stdlib_io_println
__axle_stdlib_system_exit
__axle_stdlib_system_now
__axle_stdlib_system_sleep
```

Six symbols. The audit's check-list "`nm` returns > 50 symbols"
is **not** met — that requires the class-method handle table work
(see below).

## What's next

### S.4 — Handle table + class-method FFI (audit §16 Phase 3, rest)

The existing Rust impls (`File`, `BufferedReader`, `BufferedWriter`,
`PrintWriter`, `ArrayList<T>`, `HashMap<K, V>`, `TcpStream`,
`HttpClient`, `Channel<T>`, etc.) use real Rust types with
`Arc<Mutex<…>>`. The Axle side refers to them through an `i32`
handle on the class. S.4 bridges the gap:

1. New `native/handles.rs`: a process-wide `OnceLock<RwLock<HashMap<i32, Arc<dyn Any>>>>`
   with `register`, `get<T>`, and `drop` helpers.
2. For each class in an `.axle` file:
   - Add one `__axle_stdlib_<module>_<Class>_new(…) -> i32`
     factory that builds the Rust struct, registers it, returns
     the handle.
   - For each `native fn method(…) : T` on the class, add
     `__axle_stdlib_<module>_<Class>_<method>(self_handle: i32, …args…) -> T`
     that looks up the handle and calls the existing Rust method.
   - For each `native fn method(…) : T throws IOException`, use
     the out-param pattern from §8.5.
3. Target: **> 50 FFI symbols** in the staticlib, matching every
   `native fn` in every `.axle`.

Estimated size: ~800 lines of wrapper code across io / collections
/ concurrent / net. Mechanical. One commit per module.

### S.5 — Build pipeline: enumerate + typecheck modules (audit §5.1 / §5.2)

Start writing `crates/axle_stdlib/build.rs`. First the trivial
bits:

- `enumerate_stdlib_modules` — walk `axle/*.axle`, pair with
  `native/*.rs` when present (§5.1).
- `parse_and_typecheck_module` — call `axle_lexer::tokenize` +
  `axle_parser::parse` + `axle_sema::analyze`, fail the cargo
  build on any error (§5.2).

This is the "shift-left validation" milestone: after S.5, breaking
an `.axle` syntactically breaks `cargo build -p axle_stdlib`
instead of a downstream user program.

### S.6 — Validate Axle ↔ Rust coherence (audit §5.3 / §5.4 / §5.5)

The real win of the refonte. The `build.rs` collects the
`#[axle_native]` Rust symbols (via `syn`) and compares them against
the `native fn` declarations in the `.axle` files. Misnames,
missing impls, or signature mismatches become actionable build
errors (audit §5.5 spec of the error messages).

Depends on S.4 (so there's something to validate) and a small
proc-macro extension in `axle_stdlib_macros` so the Rust crate
emits a build-time manifest (audit §5.3). Plan: emit a
`target/axle_stdlib_native_symbols.txt` during the proc-macro
expansion (via `cargo:rerun-if-changed` tricks — or simply parse
the `.rs` files with `syn` from `build.rs`, which is what the
audit §5.4 sketch does).

### S.7 — Compile non-native Axle functions to bitcode (audit §5.6)

Needs the HIR codegen (currently at C.HIR.9 — 60% scaffolding, see
`codegen-bascule.md`) to be able to emit LLVM bitcode instead of
an IR string. Plus a `Compiler::compile_stdlib_module(hir) ->
Module` entry point. The factories in `io.axle`
(`fileNew`, `bufferedReaderNew`, …) end up in `stdlib.bc`.

**Blocked on codegen bascule** until the runtime linking phases
(C.HIR.10+) are further along.

### S.8 — Metadata artefact + embed (audit §6)

Define `axle_hir::StdlibMetadata` (or a new crate
`axle_stdlib_meta`), serialise via `bincode`. `axle_cli/build.rs`
emits `cargo:rustc-env=AXLE_STDLIB_META_PATH=…` so `include_bytes!`
in `axle_cli/src/stdlib.rs` picks it up.

### S.9 — SemaCtx consumes metadata (audit §10.5)

`SemaCtx` gains `stdlib_meta: &StdlibMetadata`. `inject_prelude`
populates the global scope from `prelude.toml`. The hardcoded
builtins in `axle_sema::analyzer::builtins` go away.

### S.10 — Real FFI signatures in codegen (audit §14)

`declare_stdlib_imports` stops emitting `(ptr, ptr) -> ptr` for
every symbol and instead derives the LLVM function type from the
metadata (`build_llvm_function_type`, §14.2). Out-param +
exception pattern for `throws` functions (§8.5). The audit's
smoke test `file_read_all_signature_has_out_and_err` (§14.5)
passes.

### S.11 — Link bitcode + staticlib into user binaries (audit §11)

`axle_cli/src/pipeline.rs` gains `run_llvm_link(main.bc, stdlib.bc)`
and passes the materialized `libaxle_stdlib.a` to the system
linker. A minimal `fn main() : void { println("hello"); }`
compiles, links, runs, prints `hello`.

### S.12 — Visibility enforcement + keyword reservation (audit §12 / §13)

Sema enforces `Visibility::Private` on field accesses (§12.3),
refuses `__`-prefixed identifiers in user code (§12.5), refuses
user-level `fn <prelude_name>` (§13.4). These are three small
sema patches, non-blocking for anything else — can slot in as
filler work.

### S.13 — Classes 2 + 3 lowering (audit §9.2 / §9.3 / §16 Phase 12)

Replace the codegen's hardcoded `emit_spawn` / `emit_await` /
`emit_string_concat` with HIR-level lowerings that go through
`ctx.stdlib_meta.lookup_internal(InternalRole::…)`. The `__spawn_task`
/ `__string_concat` symbols become the sole entry point; the
compiler no longer knows their names.

### S.14 — Delete the hardcoded catalog (audit §10 / §16 Phase 8)

Only possible once S.9 is in place. Remove:

- `crates/axle_common/src/stdlib.rs`
- `crates/axle_sema/src/analyzer/builtins.rs`
- `crates/axle_sema/src/stdlib_loader.rs`
- `axle_parser` / `axle_lexer` deps from `axle_sema/Cargo.toml`
- All `BUILTIN_PRINT` / `FN_SPAWN` constants in `axle_codegen`

Audit §17 annex B is the final checklist.

## Resumption checklist

When picking this back up:

- [ ] `git log --oneline | grep "Notion S\." | head` → last commit
      should be `ab1eba5` (S.3) or later.
- [ ] `cargo build --release -p axle_stdlib && llvm-nm --defined-only
      target/release/axle_stdlib.lib | grep " T __axle_stdlib_"` →
      at least the six S.3 symbols present.
- [ ] `cargo test --workspace` → 54 suites green.
- [ ] Pick the smallest doable S.X from the list. S.4 (handle
      table + class methods) if you want to shrink the placeholder
      surface; S.5 (enumerate + typecheck build.rs) if you want the
      validation harness; S.12 (visibility/keyword rules) for a
      parallel quick win.

## Dependency graph between S.x phases

```
S.1 ─┐
S.2 ─┼→ S.3 ─→ S.4 ─→ S.5 ─→ S.6 ─→ S.8 ─┐
     │                                    │
     │             ┌──────────────────────┘
     │             ▼
     └─→ S.9 ─→ S.10 ─→ S.11 ─┐
                              ▼
S.7 (blocked on codegen) ─→ S.11 ─→ S.13 ─→ S.14
                                    ▲
              S.12 (standalone) ────┘
```

S.12 is genuinely parallel — it touches only sema field-access +
parser identifier rules. Everything else is roughly linear.
