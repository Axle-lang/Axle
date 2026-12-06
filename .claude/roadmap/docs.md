# Documentation 📚

> One of the seven thematic files of the ledger. The `§N.M` numbers are
> **stable identifiers**: they do not follow the order of the document and do not change
> when an entry moves to another file. The table that says which file each id lives in is in
> [`README.md`](README.md).

*Remaining internal documentation debt.*

---

### 17. Documentation debt

The links, anchors, cited paths and `file.rs:120` references are guarded by
`cargo run -p axle_doccheck` over `docs/internal/`, `docs/`, the crate READMEs,
`CONVENTIONS.md`, the four root pages and the Rust comments. What remains
is content, not integrity. `.claude/roadmap/` is **outside** the roots of the
gate: nothing verifies the citations of this ledger.

**Closed since the last audit** (do not reopen without a new fact):

- **Ternary operator**: taught in `docs/public/language/tour.md:441`.
- **Two `ErrorCode`**: there is now only one `pub enum ErrorCode`
  (`crates/2-sema/axle_sema/src/error/code.rs`); `W0101` appears neither in
  `crates/`, nor in `docs/`, nor in `docs/internal/`.

**Shipped with no page of its own.** Each one exists and is tested; no page of
`docs/` teaches it.

- **`p[i]` through a `ptr<T>`** has its own lowering, guarded `unsafe` by E0707,
  and appears in the CHANGELOG. The FFI page only teaches the form `index × sizeof(T)`
  bytes (`docs/public/interop/ffi.md:436`).
  - **Where** `crates/2-sema/axle_sema/src/hir_builder/expr/mem/array_repeat.rs`
    (`index_access`, read); the write is given to `access_grp/lvalue.rs`,
    **a path absent from the tree** (`> **To reconfirm:** ` its new location).
  - **What blocks**: a page section on the `p[i]` sugar at `ptr<T>`.
  - **Guard**: none; a `compile_pass` that uses it would hold the form.
- **Static class vs free function**: `docs/public/language/conventions.md` answers
  the `Shared<T>` case (state behind the fields, operations as free functions).
  - **Where** `docs/public/language/conventions.md`.
  - **What blocks**: the general rule is written nowhere; the answer
    cannot be derived from either page.
  - **Guard**: none.
- **Hybrid error model and `expr!`**: the `! E` / `?` / `catch` model is in
  `docs/public/language/`. The `expr!` capture into a `Result` is a reserved surface.
  - **Where** `docs/internal/north-star.md:79` («Reserved surface»).
  - **What blocks**: `expr!` is not implemented; the subsection would wait for its implementation.
    > **To reconfirm:** the reference «§15.1» resolves in no page of `docs/internal/` nor of `docs/`.
  - **Guard**: none.
- **Documented forms that do not parse, and a contradiction on the `Shared` tier**:
  `docs/internal/memory/ownership/transitions.md:17-26` writes `let buf : own Buffer`
  and `Nullable<own T>`; no branch of `parse_type` consumes `Token::Own`
  (it is accepted only as a parameter prefix and as a field qualifier, §476).
  The real surface of an owned local is `Buffer` (a local is owned), and an absence is `T | null`, never `Nullable<T>`.
  `docs/internal/memory/memory.md:118` asserts that a `Shared<T>` slot is enough to choose
  the shared tier, whereas `docs/public/memory/shared.md:164-173` and **E0034** say that
  it is `share new T(…)` that counts (`let p : Shared<Cell> = new Cell()` is
  refused).
  - **Where**: `docs/internal/memory/ownership/transitions.md`, `docs/internal/memory/memory.md`.
  - **What blocks**: rewriting the two pages; `axle_doccheck` checks links and
    paths, not the semantics of the examples.
  - **Guard**: none; a `compile_pass` on the correct form and a `compile_fail`
    on `let x : own T` would fix the surface.

### §514 — Language rules that the docs do not write

Four rules that the code applies and that no page states, noted by the November reviews:

- **`mut` is not exclusive**: two `mut` parameters can designate the same object
  (`f(c, c)` compiles and runs). The compiler does not rely on their absence (`noalias` is
  emitted only for a lone `own`), so there is no miscompilation; but a reader coming from Rust believes in an
  exclusive `&mut`. The page must say «`mut` = write access, not exclusivity», and the internal docs
  must speak of `MutBorrow` rather than «mutable borrow».
- **The scope-exit order** is described by scattered paragraphs
  (`docs/public/errors/error-handling.md`, `docs/public/memory/memory.md`): `defer` first, then `finally`, the
  destructor after the `defer` written under the declaration, the arena destructor at the rewind. A single
  order table (LIFO over all the records) is missing.
- **The atomicity analysis does not read globals**: today unreachable (no mutable global
  exists, a `static` is a constant, `E0720`), so a latent assumption and not a trap. To be written in `reference.md` with its trigger: the day a mutable global exists,
  the analysis must read it (see `§38`).
- **`E0504` on `own self` called through a `Shared<T>`**: the message must state the
  executable sequence (`let u = unshare c; if (u != null) { u.consume(); }`).

**Guard**: `axle_doccheck` for the links; a `compile_fail` that fixes the text of `E0504`.

**Where**: `docs/public/language/tour.md`, `docs/public/memory/`, `docs/internal/memory/philosophy.md`,
`.claude/roadmap/reference.md`.
**Size**: S.

---

### §657 — Comments flagged as doubtful by the unification pass, not verified 🟡

The pass over the comments of the branch changed nothing on a mere suspicion:
each line below is a comment that a reviewer flagged and that nobody has yet
compared with the code. A short path may be a valid re-export; a name that cannot be found may be
that of a vanished mechanism, and the sentence around it is then wrong beyond the name.

**Function or module names that do not exist**

| Name cited | Where | What exists |
|---|---|---|
| `invoke_ctor`, `lower_alloc` | nine comments: `hir_builder/expr/mem/ctor_check.rs`, `stdlib_class/ctor_shape.rs`, `handle_verdict.rs`, `register.rs`, `trait_box/synth.rs`, and `axle_codegen/.../alloc/tests.rs` | `resolve_ctor` and `call_ctor` in `alloc/heap.rs`; to verify: does codegen still walk the chain of bases? |
| `synthesize_destructors` | `synth_dtor/field_cleanup.rs`, `pipeline/exports.rs` | `synth_dtor::run` |
| `renumber_in_place`, `rewrite_params_in_place` | `hir_passes/dispatch/inline_trivial/mod.rs`, `axle_hir/src/expr/predicates.rs` | nothing of that name |
| `callee_ownership` | doc of `collect_moved_out`, `drop_insertion/bindings/moved_out.rs` | nothing of that name |
| `entries_to_emit` | doc of `mark_release_order`, `drop_insertion/ledger/release_order.rs` | nothing of that name |
| `super::consume` | module doc of `hir_checks/ownership/flow/mod.rs` (E0501) | nothing of that name |
| `close_fields` | a test comment of `axle_sema_kernel/src/relational/summary.rs`, `axle_sema/tests/relational_invariant.rs` | nothing of that name |
| `Machine::write_to_file` | module doc of `axle_codegen/src/binary/object/machine.rs` | nothing of that name |
| `link_in_module` | two docs of `axle_codegen/src/compiler/mod.rs` | perhaps `internalize_post_link` |
| `emit_null_guard(cg, ptr)` | `mem/array_alloc_guards.rs` | nothing of that name; perhaps an assumption |
| `init` (in a link) | `axle_runtime/src/simd_dispatch/mod.rs` | `__axle_simd_init` |
| `runtime_meta` | doc of `transitive_extends`, `axle_stdlib/build_modules/metadata.rs` | `runtime_metadata()`, `RUNTIME_METADATA` |
| `mem::block_cache` | doc of `frame_pool`, `axle_runtime/src/lib.rs` | `block_cache` at the crate root |
| a `Const` mutability | four comments of `hir_builder/scope.rs` | `Mutability::{Mutable, Immutable}` |

**Short paths to confirm** (perhaps re-exports)

| Path cited | Where | Location of the file |
|---|---|---|
| `hir_passes::string_acquire` | `synth_dtor/owned_string_fields.rs`, `axle_codegen/.../builtins/string_clone.rs` | `hir_passes/memory/string_acquire` |
| `hir_passes::payload_binder_move` | `hir_checks/ownership/flow/transfers.rs` | `hir_passes/memory/payload_binder_move.rs` |
| `crate::hir_codegen::functions::bind_params` | `axle_codegen/.../read/function.rs` | the function is `bind_parameters`, in a private module |
| `crate::hir_codegen::mem::array_size` as the reader of the ceiling | doc of `proven_count_ceiling`, `read/program.rs` | the reader would be `mem::new_array` |

**Sentences whose meaning is in doubt**

| Sentence | Where | The doubt |
|---|---|---|
| the guard of `?.` is placed « by a later pass » | module doc of `hir_builder/expr/access_grp/access.rs` | the doc of `safe_field_access`, same file, says codegen or `safe_nav::guard_null` in place |
| filling with « zero / `false` / `null` » | `parse_typed_array_constructor`, `axle_parser/src/expressions/prefix.rs` | empty string for `string` and `'\0'` for `char`, according to a reviewer |
| the doc describes a function that « silently answers `false` » | on `enum Adoption`, `hir_builder/expr/thin_fn.rs` | it seems to belong to `adopt_thin_fn_type`, which has no doc |
| « emits no control flow » | module doc of `axle_codegen/.../expr/match_pattern.rs` | `match_or` builds its blocks |
| the link step is « a subprocess » | doc of `emit_and_link`, `binary/object/compose.rs` | it runs in the process under Windows |
| the guard is « the region that the increment opens » | doc of `emit_dec_is_last`, `alloc/refcount/dec.rs` | the function decrements |
| `Withheld`: « three facts, not one » | `drop_insertion/ledger/release/vocab.rs` | the enumeration has six variants |
| `r == 0` | doc of `int_signed_div`, `axle_codegen_kernel/src/builder/arith.rs` | the parameter is `rhs` |

**Against the comment conventions**

| Finding | Where |
|---|---|
| a figure that looks measured: a `Debug` dump « ten times longer » | `pretty/hir_dump/mod.rs` |
| a history narration: « how one call site got it and the other did not » | doc of `global_string_ptr`, `axle_codegen_kernel/src/builder/memory.rs` |

**Links that rustdoc never checks**: the build scripts
(`axle_runtime/build/*.rs`, `axle_stdlib/build.rs`) link `collect_trait_throws`,
`generate_native_ir_registry`, `run_pipeline` and a module `build_modules` (with
`::metadata`, `::native_scan`, `::native_raise`) that does not exist under that name.

**Guard**: `cargo doc --document-private-items` without warning for the links;
nothing mechanical for names in plain backticks nor for meaning.

**Size**: S per line, once the code has been read.

---

## Open items consolidated from the audits

Open findings that the `.claude/audit/` and `.claude/ideas/` documents carried, verified against the
code when they were moved here. Each entry names the guard that keeps it fixed.

### §908 — Record the `===` decision in the decisions register (review D8 is superseded by §582) 🟢

REPRO: the review's D8 asks for one strict `==` and the removal of `===` with E0772. The ledger decision §582 (`.claude/roadmap/features.md:3295-3323`) keeps `==` as content equality and `===` / `!==` as identity, and lists them as delivered. E0772 is still emitted for `===` on a value (`docs/internal/errors/codes/types-and-members.md`). The register `.claude/audit/decisions/README.md` has no row for D8.

The `@derive(Eq, Hashable)` half of D8 is delivered (`crates/1-frontend/axle_parser/src/declarations/derive/value.rs`, struct and enum): nothing open there.

**Guard**: a row in `.claude/audit/decisions/README.md` that cites §582 as the decision and marks D8 rejected; `cargo run -p axle_doccheck` green.

**Where**: `.claude/audit/decisions/README.md`; the operator table in `docs/internal/language/expressions-and-control-flow.md` already names `===`.

**Size**: S

**Source**: `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md`, D8 (section 3.6). The ledger has no D8 entry: the decision lives only in §582.

### §923 — The perf/debug guide does not describe the introspection surface 🟡

REPRO: `grep axle_why .claude/audit/AXLE_PERF_DEBUG_GUIDE.md` returns nothing, while `--emit=decisions`, `--emit=checks`, `axle_why`, `axle_matrix`, `axle_trace` and `axle_own` exist (`docs/internal/overview/introspection.md`, `crates/6-tools/axle_cli/src/cli_args.rs:23-51`).

**Guard**: review (`axle_doccheck` cannot decide completeness); the guide must name these tools in §1, §5 and §16.
**Where**: `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md` (§1 flags, §5 HIR, §16 verification).
**Size**: S.
**Source**: `docs/internal/overview/introspection.md`; lot 1e check.

### §1044 — Doc and comment drift on stdlib handles and natives 🟢

- A stdlib handle is a raw `Box` address widened to `i64` (`native/handles.rs`: no registry, no index), yet "registry index" or "registry handle" survives in the HIR doc comments (`axle_hir` `expr/payloads/handover.rs`, `stmt/kind.rs`, `ty/element_class.rs`, `verdict/abi.rs`, `program/hir_program.rs`, `naming/handles.rs`), the sema stdlib-class synthesis, codegen `read/class/naming.rs`, the E0031 / E0711 / E0712 rows of `docs/internal/errors/` and, if the factory text carries it, the diagnostic itself.
- `docs/internal/stdlib/text.md` says a `Pattern` is compiled once and reused; `matches` recompiles (§1032).
- `crates/5-stdlib/axle_stdlib/src/lib.rs` header lists collections among the native implementations; they are pure Axle.
- `crates/5-stdlib/axle_tls/src/lib.rs` header says the linker leaves TLS out of an http-only program; `docs/internal/stdlib/net.md` says every `HttpClient` user links it whole.
- The `numeric/math` row of the stdlib migration plan (§15.6) lists the module as native; only the four-line constructor factory remains.
- `ffi/ffi.rs` says the arena entry points are re-exported "for documentation coherence".
- `axle/text/text.axle`: the `__charCountPrefix` doc calls the count an O(1) header read (it is one pass over the slice) and narrates how `length` used to behave; the `_reserve` doc spends a dozen lines on optimiser fold rules and sample names that belong in a page under `docs/internal/sema/`; the `appendChar` doc cites a native `char::from_u32` that does not exist; `json.axle` imports the `__`-reserved `__boolToString` across modules.
- `axle/text/regex.axle` says `Pattern.close` "hands the registry slot back"; the handle is a box address, not a registry slot.
- `STDLIB_SOURCE_DIR` embeds the absolute development path of the stdlib tree in the library; to reconfirm whether it reaches a binary a user ships (a reproducibility leak if so).

**Guard**: `cargo run -p axle_doccheck`; review for what it cannot decide.
**Where**: the files above.
**Size**: S
**Source**: scout hunt of stdlib and runtime natives.
