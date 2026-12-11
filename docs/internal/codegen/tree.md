# `axle_codegen` — module inventory and the lowering pipeline as executed

**What.** The module map of the back end: where each lowering lives, how large each family is, and which pass runs when.

**How to read it.** The figures below are copies of the generated tree in [Full tree](#full-tree). The generated block is authoritative.

A factual inventory of the back end: every module, its production lines, and
the pass and folder it belongs to. It exists so a question about *where* a
lowering lives, or *how large* a family is, is answered by lookup rather than
by a tree walk. [`README.md`](README.md) and
[`pipeline/overview.md`](pipeline/overview.md) say what the crate does and how
the lowering is organised; this page states the tree it describes, counted.

Two properties this page is written to expose, because neither is visible from
any single file:

- **The folder taxonomy and the execution order are different partitions.**
  `hir_codegen/`'s folders follow the taxonomy of the compiled language
  (`mem/`, `loops/`, `exceptions/`, `concurrency/` …), while the order the
  compiler runs them in is three passes inside `ProgramCodegen::compile`,
  wrapped by an outer prepare-optimise-emit chain. No folder maps onto one
  pass, and no pass maps onto one folder.
- **The bulk is one directory.** `hir_codegen/` counts far more production
  lines than every other module of the crate together; the mechanism it stands
  on (`axle_codegen_llvm_kernel`) is a separate crate, not a folder here.

## What this crate does not hold

Five things a back end looks like it should own live elsewhere, and the
boundary is what keeps the crate readable.

- **The IR-assembly mechanism** is
  [`axle_codegen_llvm_kernel`](../../../crates/3-codegen/axle_codegen_llvm_kernel/README.md)
  (L0). `axle_codegen` does not depend on `inkwell` at all — it is absent from
  the manifest, so a file here that names LLVM's own type does not compile.
  Every IR op goes through the kernel's guarded `FnBuilder` (`cg.ir()`), its
  type family (`cg.types()`) and its metadata builder (`cg.md()`). The boundary
  is a crate rather than a module because the kernel must name no Axle type
  (R-09, held by `tools/watchdogs/check_l0_purity.sh`), and Rust enforces no
  such rule between modules of one crate.
- **The decisions** live in [`axle_sema`](../sema/): every shape fact codegen
  consumes — is this index non-negative, which allocation tier, may this callee
  throw — was stamped on the HIR by a sema pass. Codegen borrows the
  `HirProgram` and writes none of it (CONV-001).
- **The runtime bodies** are the four staticlibs, not implemented here. Codegen declares the symbols and models their signatures;
  `axle_common::abi` is the single source for the names (CONV-005).
- **The link** is [`axle_link`](../../../crates/3-codegen/axle_link/README.md):
  the archive search, the system libraries and the link line. It reads no
  module and names no back end; this crate writes the objects and lends it the
  in-process linker.
- **The front end** is absent (R-06): zero `axle_ast`, `axle_parser`,
  `axle_lexer`. The crate consumes `HirProgram` and nothing else — no AST
  fallback.

## Volumetrics

`src/` of `axle_codegen`. Every number is copied from the
[generated tree](#full-tree) below, which `axle_doccheck` regenerates and gates:
**production lines**, except `tests.rs`, a `[test]` file listed with its raw
lines. The tables are that block's summary, written by hand, so nothing gates
them — a change that moves the block's figures moves these with it.

> **Unverified:** the figures in the two tables below were copied, not recounted, in this audit. Regenerate the full tree with `axle_doccheck --write` before quoting them.

| Entry | Lines | Files | Role |
|---|---:|---:|---|
| `hir_codegen/` | 35 754 | 263 | the lowerers — one folder per language construct |
| `error/` | 1 789 | 15 | `CodegenError`, and the `msg::*` factories (CONV-008) |
| `compiler/` | 1 447 | 7 | the `Compiler` builder, the fold of foreign code, the pass-pipeline drive |
| `binary/` | 1 373 | 10 | object emit, and the in-process linker lent to `axle_link` |
| `labels/` | 1 534 | 20 | every LLVM label, intrinsic name and ELF section, split by family (CONV-006) |
| `tests.rs` | 775 | 1 | the crate-level compile-and-verify tests |
| `units.rs` | 269 | 1 | splitting one program across several modules |
| `config.rs` | 207 | 1 | `OptLevel` and the per-level pass-pipeline spec |
| `post_link.rs` | 203 | 1 | internalize, prune dead externals, stamp stack probes and unwind tables, partition sections |
| `attribution.rs` | 148 | 1 | which lowered node produced which SSA value |
| `bitcode_link.rs` | 115 | 1 | the single-blob link / merge helpers |
| `abi_resolver.rs` | 83 | 1 | internal role → FFI symbol |
| `timings.rs` | 78 | 1 | the profiler's stage-row names |

The bulk is under `hir_codegen/`, whose folders are the crate's second axis:

| Folder | Lines | Files | Role |
|---|---:|---:|---|
| `optimization/` | 3 508 | 34 | function/parameter attributes, instruction metadata, `@llvm.*` intrinsics |
| `expr/` | 3 347 | 25 | the expression dispatcher and its lowerers |
| `alloc/` | 3 184 | 18 | allocation tiers, the inlined arena fast path, refcount |
| `ctx/` | 2 963 | 20 | the carriers, the addressing, the block-scoped caches |
| `mem/` | 2 759 | 18 | field and index addressing, the object header, realloc |
| `concurrency/` | 2 268 | 15 | spawn and `Thread` launches, await, join, the coroutine frame |
| `builtins/` | 2 182 | 9 | the primitive builtins (print, hash, sort key, strings) |
| `loops/` | 2 060 | 13 | loop shapes, range lowering, the latch metadata |
| `ops/` | 2 045 | 13 | arithmetic, comparison, the division guards |
| `aggregates/` | 1 842 | 16 | array, enum, tuple, struct |
| `vector_builtins/` | 1 571 | 12 | the SIMD lane operations |
| `types/` | 1 362 | 7 | the HIR → LLVM type mapping |
| `stmt/` | 1 228 | 9 | the statement dispatcher and its lowerers |
| `read/` | 1 145 | 14 | the only surface onto the HIR |
| `exceptions/` | 1 069 | 9 | try, throw, and the unwind chain |
| `functions/` | 961 | 8 | the function half of all three passes |
| `assignment/` | 925 | 7 | stores, lvalues, read-modify-write, narrowing |
| `runtime/` | 391 | 3 | `RuntimeCall` and `synchronized` |
| `closures/` | 319 | 5 | the closure environment |
| `exit/` | 260 | 3 | the function-exit chain |
| `state/` | 178 | 4 | slots, spills, shared state |

One file is past CONV-017's line cap by its nature rather than by neglect:
`optimization/attrs/runtime_attrs/catalogue.rs` is a data table — a symbol
beside its attribute bundle — with no cohesion seam to split along, and it
carries the allowlist row that says so. `labels/` was split by family.

## The pipeline as executed

`ProgramCodegen::compile(hir)` (`hir_codegen/ctx/program_codegen.rs`) runs
**three passes** over the immutable HIR, and `Compiler` wraps them in an outer
chain. The three passes are separated not by a table but by a Rust body, and
the invariant that makes the third safe is a `freeze`.

| Pass | What it does | What it writes |
|---|---|---|
| 1 — `decl_types::declare_all` | registers every user struct / class in the LLVM context in topological order | the type declarations |
| 2 — `functions::declare` | gives each `HirFunction` a signature, a linkage and its LLVM attributes | the function table |
| — `freeze` | `TypeIndices::compute` then `mcg.freeze()` | the class tables (`constructors`, `class_bases`, `class_by_name`), then locks `mcg.functions` |
| 3 — `functions::emit_body` | emits each body through the exhaustive dispatchers | the IR |

**Errors accumulate.** Passes 1 and 2 both run to completion before either
error set is inspected — a bad type declaration does not hide a later bad
function signature — and pass 3 is reached only when both are clean, because it
indexes the frozen `FunctionId` table pass 2 built. A pass-3 write to that
table would shift an index a lowered caller already observed, and the `freeze`
between passes 2 and 3 is exactly the guarantee it cannot happen (CONV-027).

The outer chain, in `compiler/`:

- `prepare_user_module` — pin the triple and data layout *before any IR
  exists* (LLVM bakes the ABI alignment into each instruction as it is
  created), fold in the stdlib / runtime bitcode by need, then internalize,
  run a standalone `globaldce`, stamp the stack probe on every definition for a
  target that needs it, and, on Linux, partition functions into sections.
- `run_passes` — LLVM's New Pass Manager, at the level's pipeline
  ([`optimization/overview.md`](optimization/overview.md)).
- the emit path (`binary/`) — through the kernel's one verifying door,
  `machine::verify_and_write`.

## The founding contract, held mechanically

**Sema decides, codegen transcribes.** The mechanism that holds it is a single
reading surface: `hir_codegen/read/` is the only place in the crate that opens
`cg.hir`, and each function there answers one stamped fact. `axle_internal_lint`
refuses the rest:

- `hir-read-outside-reading-surface` — a field read off a `&HirLocal` /
  `&HirParameter` / `&HirFunction` anywhere outside `read/` (`id` excepted).
- `hir-walker-in-codegen`, `hir-visit-in-codegen`, `hir-fact-call-in-codegen` —
  a fact-deriving helper, or a call to one, in the back end (CONV-001).
- `kind-match-outside-dispatcher` — `match &x.kind` outside the two declared
  dispatchers and the seven variant-unpackers (CONV-002).
- `emit-state-mirror` — an `EmitState` map that re-stores a stamped `HirLocal`
  field (CONV-004).

The addressing layer the surface is built on — `ctx/resolve.rs` and
`ctx/local_index.rs` — is the one exemption, because a bounds-checked table
lookup decides nothing.

Three doors reach the state through `ProgramCodegen`, each with its own
precondition: `cg.ir()` (a positioned builder — it *emits*), `cg.md()` (a
metadata stamp, which needs no open block), `cg.types()` (a width or a struct
shape). The raw builder behind `cg.ir()` is unreachable without the kernel's
guard, and `raw-builder-in-codegen` rejects a direct use of it.

## The carriers

Four carriers nest, each owning a different scope of state, so a site reaches
for the one whose preconditions it meets.
[`pipeline/state-carriers.md`](pipeline/state-carriers.md) is their full map;
the tree puts them here:

- **`ProgramCodegen`** (`ctx/program_codegen.rs`) — program-wide, lives for the
  whole compile: the borrowed HIR, the pre-computed indices, the type mapper,
  the stdlib metadata, and the per-function state it swaps between bodies.
- **`ModuleCg`** — the LLVM resources mutated during emission. Its `functions`
  vector is private to its module and write-once — pushed only through
  `declare_function`, read through `function(id)`, locked by `freeze()`; the
  private `frozen` flag mirrors `IdTable::frozen` on the sema side and is
  asserted in every build profile.
- **`EmitState`** — per-function ephemeral state (locals, scopes, the
  block-scoped caches), reset at the start of every body. It mirrors no stamped
  fact (CONV-004).
- **`EmitFnCtx`** — the guard that brackets one body's lowering, resetting the
  per-function state on entry and on `Drop` so a leak in one function cannot
  observably reach the next.

## Naming shapes in the tree

- **`labels/` is a table, not code.** Every value / block label, every
  `llvm.*` intrinsic name and every ELF section the back end hands LLVM lives
  here, grouped by the language construct that emits it; a literal in argument
  position that should come from here is `inline-symbol-literal`. Runtime ABI
  symbols are *not* here — they are `axle_common::abi`'s, because the runtime
  and the compiler must agree on them (CONV-005).
- **`hir_codegen`'s submodules are crate-internal.** Their public surface is the
  `compile_hir_to_module*` free functions; downstream crates drive codegen
  through `Compiler` at the crate root. The root re-exports a curated set — each
  name kept because it has a reader — and `EmitState` is deliberately *not*
  re-exported, so a change to its visibility fails at the boundary rather than
  two re-exports deep.
- **Both Rust module layouts appear.** `foo/mod.rs` is the rule; the sibling
  pattern `foo.rs` + `foo/` is used once, at `crates/3-codegen/axle_link/src/linker.rs` +
  `crates/3-codegen/axle_link/src/linker/`. A search for `mod.rs` there does not find the entry point.
- **Folders follow the language, not the Rust type.** `mem/`, `loops/`,
  `exceptions/`, `concurrency/` group by the construct being lowered, not by the
  struct being implemented (CONV-018).

## What is not held

Three things a reader might expect a gate to enforce, and the honest boundary:

- **`module.verify()` is structural, not semantic.** It rejects invalid IR — a
  mismatched φ, a second terminator — not a program that is wrong. A lowering
  that emits well-formed IR for the wrong decision passes it.
- **The reading confinement is a lint over the narrowest visibility Rust can
  express.** `cg.hir` is `pub(in crate::hir_codegen)` — the narrowest bound
  expressible, since `read/` is a *child* of `hir_codegen` and `pub(in path)`
  needs `path` to be an ancestor of the module defining the field. Inside that
  bound, `hir-read-outside-reading-surface` is what keeps a lowerer from
  opening it: the type system cannot say "this sub-tree only".
- **`freeze` protects index stability, not the absence of declarations.** The
  runtime externs and spawn thunks added during pass 3 bypass `mcg.functions`
  on purpose — they are addressed by symbol name, never by `FunctionId` — so
  the table stays frozen while the module still grows. What the table *does*
  hold is a mechanism, not a convention: `ModuleCg::functions` is
  private to its module, `declare_function` is its only writer and `function(id)`
  its only reader, so no module can `push` past the door's `assert!(!frozen)`.

And one asymmetry of the error model: variants sema already rejects reach
`expr/stubs.rs` or a dispatcher arm as an `internal_err` (unreachable in a
sema-clean compile), while a genuinely unsupported shape that slips through
returns `CodegenError::Unsupported`, capped by the `unsupported-ratchet`
watchdog. Every path is explicit; none is silent.

## Full tree

Generated by `axle_doccheck --write`, and gated by the same run: a file added
or a body grown cannot leave the block behind. A number is a file's production
lines — its total minus every `#[cfg(test)]` module. `[test]` marks a file its
parent declares under `#[cfg(test)] mod …`, listed with its raw lines so its
size is visible without being counted. Files come first in name order, then
subdirectories.

```
src/
  abi_resolver.rs                             84
  attribution.rs                             149
  bitcode_link.rs                            120
  config.rs                                  275
  lib.rs                                      90
  post_link.rs                               202
  tests.rs                                    46  [test]
  timings.rs                                  73
  units.rs                                   286
  binary/                                   1476  (10 files)
    in_process_lld.rs                         22
    mod.rs                                    17
    object/                                 1437  (8 files)
      compose.rs                             176
      compose_tests.rs                       389
      machine.rs                             109
      machine_tests.rs                       392
      mod.rs                                  19
      plan.rs                                102
      plan_tests.rs                          138
      scratch.rs                             112
  compiler/                                 1808  (9 files)
    alloc_stats.rs                            63
    codegen_options.rs                        54
    emit.rs                                  391
    fold.rs                                  125
    intent.rs                                116
    mod.rs                                   381
    parallel.rs                              152
    pipeline.rs                              380
    vector_kernels.rs                        146
  error/                                    2221  (16 files)
    mod.rs                                   145
    msg/                                    2076  (15 files)
      builtin.rs                             280
      cast.rs                                 43
      exception.rs                            94
      gate_violations.rs                      84
      layout.rs                               98
      linker.rs                              116
      mod.rs                                  47
      runtime.rs                             147
      invariants/                           1167  (7 files)
        concurrency.rs                       141
        control_flow.rs                      210
        hir_contract.rs                      200
        lowering_sites.rs                    218
        memory.rs                            254
        mod.rs                                41
        types.rs                             103
  hir_codegen/                             49550  (331 files)
    mod.rs                                   214
    aggregates/                             1593  (16 files)
      enum_ctor.rs                           100
      enum_layout.rs                          64
      enum_tag.rs                             23
      mod.rs                                  31
      scoped_path.rs                          49
      self_expr.rs                            32
      tests.rs                              1193  [test]
      tuple.rs                                53
      array/                                1241  (8 files)
        alloc.rs                             262
        concat.rs                            346
        fill.rs                              145
        heap_init.rs                         119
        init.rs                               76
        layout.rs                             65
        mod.rs                                27
        repeat.rs                            201
    alloc/                                  5765  (26 files)
      abandoned.rs                            78
      arena_alloc.rs                         371
      arena_alloc_tests.rs                   461
      arena_finalizer.rs                      90
      arena_inline.rs                        431
      arena_ops.rs                           304
      array_free.rs                          394
      dtor.rs                                 98
      free.rs                                161
      free_tests.rs                          571
      heap.rs                                349
      mod.rs                                  24
      shape_tests.rs                         523  [test]
      site.rs                                 77
      stack.rs                               105
      tests.rs                               290  [test]
      tier_resolver.rs                       108
      trait_drop.rs                          149
      trait_drop_tests.rs                    433
      transitions.rs                         200
      transitions_tests.rs                   478
      refcount/                              883  (5 files)
        count.rs                             145
        count_tests.rs                       270
        dec.rs                               318
        inc.rs                               101
        mod.rs                                49
    assignment/                             1015  (7 files)
      after_store.rs                         203
      assign.rs                              281
      inc_dec.rs                             103
      lvalue.rs                              155
      mod.rs                                 221
      store_shape.rs                          52
      tests.rs                              1926  [test]
    builtins/                               2618  (15 files)
      bits.rs                                244
      cmp3.rs                                256
      hash.rs                                348
      mod.rs                                 210
      sortkey.rs                             237
      sortkey_tests.rs                       322
      string_clone.rs                        273
      strings.rs                             145
      tests.rs                               869  [test]
      widen.rs                                56
      word.rs                                133
      print/                                 394  (4 files)
        coerce.rs                            196
        lower.rs                             112
        mod.rs                                20
        stream.rs                             66
    closures/                                288  (6 files)
      capture.rs                              59
      create.rs                               85
      drop_env.rs                             85
      env_layout.rs                           29
      mod.rs                                  30
      tests.rs                               245  [test]
    concurrency/                            3865  (25 files)
      abi64_map.rs                           111
      args_block.rs                          118
      args_plan.rs                           155
      array_drop.rs                          112
      await_op.rs                            241
      contract_tests.rs                      907  [test]
      coro_create.rs                         158
      discard.rs                             232
      discard_tests.rs                       364
      drop_table.rs                          218
      handed_release.rs                      182
      handover.rs                            149
      handover_tests.rs                      579  [test]
      join_create.rs                         163
      join_narrow.rs                         109
      join_resume.rs                         322
      mod.rs                                  69
      raw_alloc.rs                            24
      refused_launch.rs                      150
      spawn.rs                               334
      spawn_args_layout.rs                    45
      spawn_door.rs                           88
      tests.rs                               558  [test]
      thunk.rs                               435
      thunk_cache.rs                          86
    ctx/                                    3232  (23 files)
      cleanup_chain.rs                       178
      emit_fn_ctx.rs                          63
      emit_state.rs                          146
      llvm_helpers.rs                        320
      local_index.rs                          92
      mod.rs                                  53
      module_cg.rs                           158
      module_target.rs                        28
      program_codegen.rs                     223
      program_codegen_tests.rs               344
      resolve.rs                             254
      runtime_decl.rs                        113
      scope_stacks.rs                        358
      synth_state.rs                          31
      cache/                                 665  (6 files)
        block_cache_state.rs                 155
        block_caches.rs                       53
        cache_api.rs                         177
        cache_api_addresses.rs               145
        cache_keys.rs                        110
        mod.rs                                25
      cleanup/                               206  (3 files)
        dispatch.rs                           36
        mod.rs                                49
        steps.rs                             121
    exceptions/                             1664  (13 files)
      caught_object.rs                       125
      dispatch.rs                            273
      exit_release.rs                        134
      finally.rs                             136
      mod.rs                                  44
      post_call_check.rs                     222
      tests.rs                              1279  [test]
      throw.rs                               196
      try_catch.rs                            52
      try_layout.rs                          102
      unwind.rs                              139
      unwind_arm.rs                           96
      unwind_route.rs                        145
    exit/                                    447  (5 files)
      clean.rs                               212
      failure.rs                             181
      mod.rs                                  16
      termination.rs                          38
      tests.rs                               145  [test]
    expr/                                   4471  (29 files)
      args.rs                                227
      args_tests.rs                          349
      calls.rs                               336
      casts.rs                               322
      control.rs                             202
      dispatcher.rs                          220
      fn_value.rs                            142
      int_width.rs                            48
      layout_query.rs                         67
      logic.rs                                45
      match_enum.rs                          173
      match_expr.rs                          204
      match_pattern.rs                       424
      mod.rs                                  53
      narrow_convert.rs                      352
      narrow_guard.rs                        167
      numeric.rs                             142
      payload_lowerers.rs                     55
      range_value.rs                         132
      rtti.rs                                133
      strings.rs                             108
      stubs.rs                                28
      super_call.rs                           38
      trait_dispatch.rs                      157
      leaves/                                347  (5 files)
        globals.rs                            40
        literals.rs                           72
        locals.rs                             76
        mod.rs                                12
        string_literal.rs                    147
    functions/                               959  (9 files)
      arena_scope.rs                          72
      bind_params.rs                          73
      declare.rs                             364
      emit_body.rs                           157
      main_prologue.rs                        93
      mod.rs                                  20
      prof_hooks.rs                          110
      return_policy.rs                        70
      tests.rs                               959  [test]
    loops/                                  2951  (16 files)
      bulk_bounds.rs                         141
      bulk_bounds_tests.rs                   310
      emit.rs                                236
      idiom.rs                               388
      metadata.rs                            110
      mod.rs                                 355
      precheck.rs                            271
      precheck_tests.rs                      445
      tests.rs                               474  [test]
      range/                                 695  (7 files)
        blocks.rs                             62
        body.rs                               29
        compare.rs                            93
        latch.rs                             270
        lower.rs                             171
        mod.rs                                19
        plan.rs                               51
    mem/                                    4549  (25 files)
      array_alloc_guards.rs                  179
      array_alloc_guards_tests.rs            367
      array_size.rs                          238
      field.rs                               220
      field_tests.rs                         502
      frame_buffer.rs                         80
      mod.rs                                  47
      new_array.rs                           364
      object_header.rs                       182
      prefetch.rs                            186
      realloc_guard.rs                        92
      reclaim_slot.rs                        123
      struct_init.rs                          36
      tests.rs                              2013  [test]
      index/                                1750  (9 files)
        field_gep.rs                          58
        gep.rs                               365
        length.rs                            177
        length_tests.rs                      358
        mod.rs                                27
        plan.rs                               64
        read.rs                               40
        receiver.rs                          225
        receiver_tests.rs                    436
      new_array/                             183  (2 files)
        arena.rs                              71
        grow.rs                              112
    ops/                                    3250  (18 files)
      arith.rs                               355
      atomic.rs                              296
      bit_vector.rs                           85
      cmp.rs                                 292
      cmp_tests.rs                            77
      const_div.rs                           274
      const_div_tests.rs                      97
      div_guard.rs                           265
      float_intrinsic.rs                      88
      guard_msg.rs                            51
      magic_div.rs                           214
      mod.rs                                 277
      overflow.rs                            351
      tests.rs                              3090  [test]
      vector_div_guard.rs                    110
      vector_math.rs                         105
      cmp/                                   313  (2 files)
        nullable.rs                          128
        strings.rs                           185
    optimization/                           3599  (37 files)
      mod.rs                                  31
      attrs/                                1911  (17 files)
        call_conv.rs                          78
        inline_hint.rs                        61
        memory_effect.rs                      66
        mod.rs                                44
        names.rs                              37
        pointee.rs                            91
        return_attrs.rs                       78
        value_window.rs                       85
        param_attrs/                         316  (5 files)
          annotated.rs                        32
          dereferenceable.rs                  42
          mod.rs                             145
          nullness.rs                         49
          ref_attrs.rs                        48
        runtime_attrs/                      1055  (4 files)
          catalogue.rs                      1026
          hoist_tests.rs                     189  [test]
          mod.rs                              29
          plan.rs                           2281  [test]
      intrinsics/                            410  (6 files)
        assume.rs                             48
        fast_math.rs                          49
        lifetime.rs                          106
        memcpy_inline.rs                      96
        memset_inline.rs                      91
        mod.rs                                20
      metadata/                             1247  (13 files)
        align_md.rs                           51
        branch_weights.rs                    139
        dereferenceable_md.rs                 53
        invariant_md.rs                      110
        mod.rs                                21
        nonnull_md.rs                         43
        noundef_md.rs                         29
        range_md.rs                          184
        unpredictable_md.rs                   29
        tbaa/                                588  (4 files)
          class.rs                            42
          mod.rs                              39
          plan.rs                            121
          tree.rs                            386
    read/                                   2467  (18 files)
      function.rs                            328
      layout.rs                               40
      local.rs                                47
      memory.rs                               29
      mod.rs                                  36
      parameter.rs                            29
      place.rs                               188
      program.rs                              98
      program_tests.rs                       217
      tests.rs                               318  [test]
      class/                                1455  (8 files)
        hierarchy.rs                         142
        hierarchy_tests.rs                   587
        layout.rs                            128
        layout_tests.rs                      382
        mod.rs                                28
        naming.rs                             93
        policy.rs                             39
        registry.rs                           56
    runtime/                                 437  (4 files)
      call_builder.rs                        280
      mod.rs                                  12
      returned.rs                             67
      synchronized.rs                         78
    state/                                   156  (4 files)
      mod.rs                                   8
      shared_state.rs                         43
      slot.rs                                 81
      spill.rs                                24
    stmt/                                   1493  (9 files)
      break_continue.rs                       89
      cleanup.rs                             122
      dispatcher.rs                          151
      drop_enum.rs                           286
      if_stmt.rs                             167
      mod.rs                                  39
      return_stmt.rs                          30
      tests.rs                               449
      var_decl.rs                            160
    types/                                  2883  (11 files)
      array_storage.rs                        91
      callable.rs                            153
      callable_tests.rs                      291
      decl_types.rs                          325
      mod.rs                                  18
      nullable.rs                            287
      nullable_tests.rs                      599
      rtti_tag.rs                            194
      rtti_tag_tests.rs                      500
      table.rs                               357
      union_storage.rs                        68
    vector_builtins/                        1634  (14 files)
      blend.rs                               129
      cmp.rs                                 105
      convert.rs                             132
      extract.rs                              33
      fma.rs                                 145
      insert.rs                               30
      lanewise.rs                            255
      mask.rs                                117
      memory.rs                              171
      memory_tests.rs                        300  [test]
      mod.rs                                 153
      reduce.rs                              241
      runtime_kernel.rs                       50
      splat.rs                                73
  labels/                                   1672  (21 files)
    access.rs                                 43
    aggregates.rs                            163
    allocation.rs                            183
    builtins.rs                               80
    concurrency.rs                           142
    control_flow.rs                          125
    conversions.rs                            42
    exceptions.rs                             88
    factories.rs                             125
    functions.rs                              39
    guards.rs                                 56
    intrinsics.rs                            194
    matching.rs                               60
    mod.rs                                    68
    object_format.rs                          24
    operators.rs                              91
    ownership.rs                              50
    simd.rs                                   64
    strings.rs                                35
    testing.rs                                 9  [test]
    tests.rs                                 388  [test]
  tests/                                     808  (4 files)  [test]
    emission.rs                              292
    linkage.rs                               137
    linking.rs                                77
    target.rs                                302
```

### `axle_link` — the link

The crate the object files are handed to: the Axle archives, the Windows system
libraries, the link line and the target an image is built for. It names no back
end, and its door is on its
[README](../../../crates/3-codegen/axle_link/README.md).

```
src/
  lib.rs                                      35
  lib_lookup.rs                              226
  lib_lookup_tests.rs                        739
  linker.rs                                  301
  linker_tests.rs                            273
  error/                                     144  (2 files)
    mod.rs                                    56
    msg.rs                                    88
  linker/                                    474  (3 files)
    argv.rs                                  170
    flags.rs                                 142
    flags_tests.rs                           162
  system_libs/                               371  (4 files)
    locate.rs                                180
    mod.rs                                    26
    required.rs                               76
    sysroot.rs                                89
```
