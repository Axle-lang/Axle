# Axle compiler audit

> **Status: COMPLETED.** Of the 28 issues originally listed (sema +
> codegen + ABI conventions), 26 are closed and one is design-kept.
> Document trimmed to (a) the per-bug landing map, (b) the one
> remaining partial, (c) the design constraints that still apply.
> Per-bug rationale lives in the git log (search by `BUG-SEMA-*` or
> `BUG-CG-*` codes).

## Landing map (26 closed)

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

## Remaining

- **#19 `StdlibMetadata::lookup_*` O(M × F).** Still a linear scan
  over modules. The `use path::X` migration short-circuits the
  module lookup to one comparison per call (path is now resolved at
  parse time, not searched), so per-call cost is O(F) not O(M × F).
  Aggregate impact on user compile time is negligible (≤ 6 stdlib
  modules today). Re-open if the stdlib grows past ~50 modules or
  if `find_class_any_module`'s O(M × C) walk shows up in profiles.

## Design constraints (still apply going forward)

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

## Coverage reference

The audit examined `axle_sema`, `axle_codegen`, `axle_hir`,
`axle_common` exhaustively. Not in scope: `axle_ast`,
`axle_lexer`, `axle_parser`, `axle_cli`, `axle_lsp`,
`axle_stdlib`, `axle_runtime`. The LSP audit
(`AXLE_LSP_AUDIT.md`) and async audit (`AXLE_ASYNC_AUDIT.md`)
cover the runtime-adjacent crates.
