# Structure of `hir_builder` and `hir_codegen`: folders, files, duplicates

> Snapshot of 11 November 2026. Measurements taken on the tree of that day; they drift, the mechanisms
> do not. Work to take: ledger `§555`, `§556`, `§558`, `§881`.

> Last review: 2026-11-29

## The two regions in figures

| | `hir_builder` | `hir_codegen` |
|---|---|---|
| `.rs` files | 280 | 292 |
| Lines (tests included) | 64 186 | 60 189 |
| Files with an inline test module | 198 across both regions | |
| `mod.rs` over 120 production lines | 16 | 6 |
| `_ =>` arms in production | 201 | 33 |
| `else if` chains | 19 | 15 |

## 1. `mod.rs` files that carry logic (CONV-019)

Twenty-two files. The heaviest, in production lines:

| File | Lines | What it carries besides the wiring |
|---|---|---|
| `hir_builder/expr/mod.rs` | 380 | the dispatch of every AST expression |
| `hir_codegen/loops/mod.rs` | 347 | the common emission of loops |
| `hir_builder/synth_dtor/mod.rs` | 322 | the synthesis of destructors |
| `hir_builder/function/mod.rs` | 304 | the lowering of a function |
| `hir_builder/expr/dispatch/calls/traits/trait_box/mod.rs` | 292 | the trait boxing |
| `hir_builder/synthesis/mod.rs` | 273 | |
| `hir_builder/expr/ctrl/match_expr/mod.rs` | 265 | |
| `hir_codegen/ops/mod.rs` | 259 | |
| `hir_builder/stdlib_class/instantiate/fuse_entries/mod.rs` | 255 | |
| `hir_builder/types/mod.rs` | 243 | |
| `hir_builder/passes/mod.rs` | 229 | |
| `hir_codegen/assignment/mod.rs`, `hir_builder/expr/assignment/mod.rs` | 220 each | |

The other ten range from 207 to 140 lines (`builtins`, `bounds`, `hir_codegen/mod.rs`,
`stmt`, `visibility`, the two `vector_builtins`, `int_eval`, `type_def`).

Mechanical remedy: the content goes down into a file named for what it does (`expr/dispatch.rs`,
`loops/shared.rs`, `synth_dtor/synthesize.rs`), and the `mod.rs` keeps `mod` and `pub use`. No behaviour
moves; `assignment/mod.rs` is on the allowlist of `kind-match-outside-dispatcher`
(`crates/7-dev/axle_internal_lint/src/passes/kind_match_outside_dispatcher.rs`), so
moving a dispatcher updates that list in the same commit.

## 2. Inline tests drown the production code

The 450-line ceiling counts only production code, so these files pass the lint while being unreadable
on opening:

| File | Production | Total |
|---|---|---|
| `hir_codegen/optimization/attrs/runtime_attrs/plan.rs` | 216 | 2 280 |
| `hir_codegen/builtins/mod.rs` | 207 | 1 079 |
| `hir_builder/expr/mem/collections.rs` | 345 | 917 |
| `hir_builder/stdlib_class/synthesize.rs` | 403 | 868 |
| `hir_builder/expr/ctrl/match_expr/mod.rs` | 265 | 865 |
| `hir_builder/passes/global_const_eval.rs` | 314 | 857 |
| `hir_builder/synth_dtor/mod.rs` | 322 | 852 |
| `hir_codegen/expr/casts.rs` | 302 | 797 |
| `hir_builder/expr/coerce/type_ops.rs` | 273 | 731 |
| `hir_codegen/concurrency/discard.rs` | 229 | 594 |
| `hir_builder/expr/coerce/string_concat.rs` | 226 | 588 |
| `hir_codegen/builtins/sortkey.rs` | 231 | 555 |

Proposed rule: beyond 300 lines of tests, the test module becomes a sibling file `<name>/tests.rs` (the
pattern already exists: `mem/tests.rs`, `assignment/tests.rs`, `ops/tests.rs`). The tests are not
touched, only moved.

Related symptom: the fixture factories are rewritten in every test module. `fn sp` exists 64 times
(50 + 14), `fn int` / `int_lit` 32 times, `fn lit` 5, `fn main` 19. A `test_support` module per crate, with
`sp()`, `int(v)`, `local(id)`, `function(name, body)`, removes these copies and the `HirNodeId::new(0)` /
`Span::dummy()` that go with them.

## 3. Folders too broad or badly named

| Folder | Direct files | Finding | Proposed cut |
|---|---|---|---|
| `hir_builder/passes` | 23 | "passes" says nothing: pre-registration (`preregister_*`, `register_refusals`, `declared_bindings`), global constants (seven `global_const*` / `folded_const` files), three checks (`annotation_check`, `inheritance_check`, `native_symbol_collision`), the `@target` filter, the `use`s (`use_tree`, `xcrate`) coexist | `preregister/`, `globals/`, `checks/`, and the `use`s in an `imports/` folder; `annotation_check` joins `annotation/` |
| `hir_codegen/concurrency` | 23 | launch (`spawn*`, `thunk*`, `args_block`, `refused_launch`), join (`join_*`), hand-over of the result (`handover`, `handed_release`, `discard`, `drop_table`, `array_drop`), coroutines (`await_op`, `coro_create`) | `spawn/`, `join/`, `handover/`, `coroutine/` |
| `hir_codegen/expr` | 22 direct | three `match_*` files, the calls (`calls`, `args`, `super_call`, `trait_dispatch`, `fn_value`), the conversions | `match_/`, `calls/`; `leaves/` already exists |
| `hir_builder/type_def` | 19 | seven `trait_*` files, four `class*`, two `layout*` | `trait_/`, `class/`, `layout/` |
| `hir_builder/stdlib_class` | 17 + 18 in `instantiate/` | two subjects under a name that says only one: the synthesis of the stdlib classes from their metadata (`synthesize*`, `native_fn`, `handle_verdict`, `register*`) and the monomorphisation of **every** generic class, user classes included (`generic_template`, `abstract_instances`, `instantiate/`) | `stdlib_class/` keeps the synthesis; `generics/` receives the template, the instantiation and the making of symbols |
| `hir_builder/expr` | 110 files, 24 308 lines, 53 of them under `dispatch/` | `dispatch/` holds the calls, the concurrency and the intrinsics: that is not dispatch | `expr/calls/` at the first level; `access_grp` → `access` |
| `hir_builder` root | `api.rs` (473), `scope.rs` (327), `rebound.rs` (286), `module_key.rs`, `declaration_visitor.rs` | five files without a folder | `api.rs` → `pipeline/`; `scope.rs`, `rebound.rs` → `ctx/` or `narrowing/` |
| `hir_codegen/optimization` | 36 | `attrs/runtime_attrs/plan.rs` is a data table | the table stays, its tests move (section 2) |

Two `vector_builtins` exist (one per crate), which is correct: the same taxonomy on both sides. This is
the model for the rest — a language construct has the same folder name in `hir_builder` and in
`hir_codegen`. Today:

| Construct | `hir_builder` | `hir_codegen` |
|---|---|---|
| allocation | `expr/mem/` | `alloc/` + `aggregates/` |
| access | `expr/access_grp/` | `mem/` |
| control | `expr/ctrl/` + `stmt/` | `stmt/` + `loops/` + `exit/` |
| calls | `expr/dispatch/calls/` | `expr/` |

## 4. Names written in the lowering code (`§556`)

| Site | Literals | Should be |
|---|---|---|
| `expr/leaves/scoped_path.rs`, `passes/target_filter.rs` | `"os"`, `"arch"`, `"feature"`, each twice | shared axis constants (the values already are: `OS`, `ARCH`) |
| `expr/dispatch/calls/method.rs` | `method == "concat"` | a surface constant beside `array_concat` |
| `stdlib_class/instantiate/method_clone.rs` | `rebrand_user_class_symbol` and `parse_stdlib_method_symbol` cut symbols with `strip_prefix` / `find("_Class_")` | the symbol is **built** from its parts (`stem`, class, method) kept on the function; it is not re-parsed; a class whose name contains another's makes `find` lie |
| `safe_nav.rs`, `free_fn.rs`, `fuse_entries` | `"safe$recv$…"`, `"…$mono…"`, `"…::Entry"` | named factories in a `synth_names` module, as `labels/` on the codegen side |

### Type peelers rewritten (`§556`)

`axle_hir::ty::peel` carries the canonical family (the two `peel_user_id` copies are gone: one `HirType`
method, commit `b4862c8b4`). One local copy still lives in `hir_builder`: `types/resolve_ctx.rs::peel_class_owner`.
It becomes a method of `HirType`, named for what it peels.

## 5. `_ =>` arms in the lowering

201 in production. Most of them concern `HirType` or an AST subset where the default is legitimate ("any
other expression is not a literal"). Those to re-read first, because they filter HIR variants in a
hand-written walk:

- `stdlib_class/instantiate/fuse_entries/{mod.rs,rewrite.rs}` (10 arms): the key/value → entries rewrite
  recognises `Local`, `Field`, `Index`, `Assign(Index)` and lets everything else pass. A new form of access
  (a `SafeField`, an `ArrayLen`) to one of the two merged arrays is not rewritten and breaks nothing at
  compile time. The rewrite parks a `LocalId::new(0)` placeholder for `mem::replace` (`fuse_entries/rewrite.rs:305`).
  The zero `HirNodeId` placeholders that stood here are gone (commit `35de0a5f3`).
- `expr/dispatch/calls/traits/trait_dispatch.rs` (7), `type_def/enum_.rs` (6), `expr/access_grp/lvalue.rs` (5).

## 6. Algorithmics

| Site | Cost | Remedy |
|---|---|---|
| `has_subclass` (`crates/3-codegen/axle_codegen/src/hir_codegen/read/class/hierarchy.rs`) | sweeps all type definitions on each call | the set of bases, computed once in `TypeIndices` |
| `InstantiationKey::of` | `format!("{args:?}")` at each cache lookup | already in the ledger (`§398`) |
| `method_clone` | clones the whole template `HirFunction` before substitution | a walk that builds the substituted clone in one pass |

## Suggested order

1. Move the giant test modules out (section 2): no risk, an immediate gain in readability.
2. Empty the `mod.rs` files (section 1).
3. The name tables (section 4), starting with `VectorOp`.
4. The folder renames (section 3), one folder per commit, `axle_doccheck` and the lint allowlist in the same commit.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Twenty-two `mod.rs` files carry logic; twelve inline test modules exceed the production cap | Not started | sibling `mod.rs` / `tests.rs` files in `hir_builder` and `hir_codegen` | §555 |
| Synthetic and surface names written as literals: `method == "concat"` (`crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/method.rs:129`), `safe$recv$`, `$mono`, `::Entry`, the `"os"`/`"arch"`/`"feature"` axes | Not started | a `synth_names` module; shared axis constants | §556 |
| `method_clone` re-parses symbols with `strip_prefix` / `find("_Class_")` | Not started | `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/method_clone.rs` | §556 |
| `peel_class_owner` is still a local copy beside `HirType::peel` | Not started | `crates/2-sema/axle_sema/src/hir_builder/types/resolve_ctx.rs` | §556 |
| `fuse_entries` rewrites with a `_ =>` walk and a zero `LocalId` placeholder (`rewrite.rs:305`) | Not started | `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/fuse_entries/rewrite.rs` | §558 |
| `InstantiationKey` is a `Debug` string | Not started | `crates/2-sema/axle_sema/src/hir_builder/ctx/generics.rs` | §398 |
| Folder names that do not say their subject (`passes/`, `concurrency/`, `expr/dispatch/`, `type_def/`, `stdlib_class/`, root files) | Not started | the folder tree of `hir_builder` and `hir_codegen` | §881 |
