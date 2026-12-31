# The back end — module inventory and the lowering pipeline as executed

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
  `axle_codegen_lowering/src/`'s folders follow the taxonomy of the compiled language
  (`mem/`, `loops/`, `exceptions/`, `concurrency/` …), while the order the
  compiler runs them in is three passes inside `ProgramCodegen::compile`,
  wrapped by an outer prepare-optimise-emit chain. No folder maps onto one
  pass, and no pass maps onto one folder.
- **The bulk is one crate.** `axle_codegen_lowering` counts far more production
  lines than the driver that calls it; the mechanism both stand on
  (`axle_codegen_llvm_kernel`) is a third crate.

## What these two crates do not hold

Five things a back end looks like it should own live elsewhere, and the
boundary is what keeps the two readable.

- **The IR-assembly mechanism** is
  [`axle_codegen_llvm_kernel`](/crates/3-codegen/axle_codegen_llvm_kernel/README.md)
  (L3, below the lowerers). `axle_codegen` does not depend on `inkwell` at all — it is absent from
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
- **The link** is [`axle_link`](/crates/3-codegen/axle_link/README.md):
  the archive search, the system libraries and the link line. It reads no
  module and names no back end; this crate writes the objects and lends it the
  in-process linker.
- **The front end** is absent (R-06): zero `axle_ast`, `axle_parser`,
  `axle_lexer`. The crate consumes `HirProgram` and nothing else — no AST
  fallback.

## Volumetrics

`src/` of the two crates. Every number is copied from the
[generated tree](#full-tree) below, which `axle_doccheck` regenerates and gates:
**production lines**, except a `[test]` entry, listed with its raw lines. The
tables are that block's summary, written by hand, so nothing gates them — a
change that moves the block's figures moves these with it.

`axle_codegen_lowering`, the lowering — its folders are the back end's second axis:

| Folder | Lines | Files | Role |
|---|---:|---:|---|
| `alloc/` | 5 744 | 26 | allocation tiers, the inlined arena fast path, refcount |
| `mem/` | 4 543 | 25 | field and index addressing, the object header, realloc |
| `expr/` | 4 471 | 29 | the expression dispatcher and its lowerers |
| `concurrency/` | 3 865 | 25 | spawn and `Thread` launches, await, join, the coroutine frame |
| `optimization/` | 3 577 | 37 | function/parameter attributes, instruction metadata, `@llvm.*` intrinsics |
| `ops/` | 3 243 | 18 | arithmetic, comparison, the division guards |
| `ctx/` | 3 147 | 23 | the carriers, the addressing, the block-scoped caches |
| `loops/` | 2 951 | 16 | loop shapes, range lowering, the latch metadata |
| `types/` | 2 865 | 11 | the HIR → LLVM type mapping |
| `builtins/` | 2 612 | 15 | the primitive builtins (print, hash, sort key, strings) |
| `read/` | 2 407 | 18 | the only surface onto the HIR |
| `error/` | 2 098 | 15 | `CodegenError`, and the `msg::*` factories (CONV-008) |
| `labels/` | 1 672 | 21 | every LLVM label, intrinsic name and ELF section, split by family (CONV-006) |
| `exceptions/` | 1 660 | 13 | try, throw, and the unwind chain |
| `vector_builtins/` | 1 634 | 14 | the SIMD lane operations |
| `aggregates/` | 1 586 | 16 | array, enum, tuple, struct |
| `stmt/` | 1 493 | 9 | the statement dispatcher and its lowerers |
| `assignment/` | 1 015 | 7 | stores, lowered places, read-modify-write, narrowing |
| `functions/` | 953 | 9 | the function half of all three passes |
| `exit/` | 447 | 5 | the function-exit chain |
| `runtime/` | 426 | 4 | `RuntimeCall` and `synchronized` |
| `closures/` | 288 | 6 | the closure environment |
| `state/` | 154 | 4 | slots, spills, shared state |

Beside the folders, at the crate root:

| File | Lines | Role |
|---|---:|---|
| `units.rs` | 286 | splitting one program across several modules |
| `attribution.rs` | 149 | which lowered node produced which SSA value |
| `opt_level.rs` | 143 | `OptLevel` and what it answers about the HIR transforms and the IR pipeline |
| `options.rs` | 97 | `CodegenOptions`, what one lowering run is tuned by |
| `abi_resolver.rs` | 84 | internal role → FFI symbol |
| `program.rs` | 59 | the `compile_hir_to_module*` entry points |

`axle_codegen`, the driver:

| Entry | Lines | Files | Role |
|---|---:|---:|---|
| `compiler/` | 1 976 | 10 | the `Compiler` builder, the fold of foreign code, the pass-pipeline drive |
| `binary/` | 1 480 | 10 | object emit, and the in-process linker lent to `axle_link` |
| `post_link.rs` | 202 | 1 | internalize, prune dead externals, stamp stack probes and unwind tables, partition sections |
| `error/` | 127 | 3 | the wording of what fails after lowering |
| `bitcode_link.rs` | 121 | 1 | the single-blob link / merge helpers |
| `timings.rs` | 73 | 1 | the profiler's stage-row names |
| `tests/` | 808 | 4 | `[test]` — the crate-level compile-and-verify tests |

One file is past CONV-017's line cap by its nature rather than by neglect:
`optimization/attrs/runtime_attrs/catalogue.rs` is a data table — a symbol
beside its attribute bundle — with no cohesion seam to split along, and it
carries the allowlist row that says so. `labels/` was split by family.

## The pipeline as executed

`ProgramCodegen::compile(hir)` (`axle_codegen_lowering/src/ctx/program_codegen.rs`) runs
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
reading surface: `axle_codegen_lowering/src/read/` is the only place in the crate that opens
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
- **The lowerers' families are private to `axle_codegen_lowering`.** Its public
  surface is the `compile_hir_to_module*` free functions, the options they
  take, and the tables a reader of IR needs (`labels`, `attribution`).
  Downstream crates drive the back end through `Compiler` in `axle_codegen`,
  and `EmitState` is deliberately *not* re-exported, so a change to its
  visibility fails at the boundary rather than two re-exports deep.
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
  express.** `cg.hir` is `pub(crate)` in `axle_codegen_lowering` — the narrowest
  bound expressible, since `read/` and `ctx/` are siblings and `pub(in path)`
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
a dispatcher arm that answers `internal_err` (unreachable in a sema-clean
compile), while a genuinely unsupported shape that slips through
returns `CodegenError::Unsupported`, capped by the `unsupported-ratchet`
watchdog. Every path is explicit; none is silent.

## Full tree

Generated by `axle_doccheck --write`, and gated by the same run: a file added
or a body grown cannot leave the block behind. A number is a file's production
lines — its total minus every `#[cfg(test)]` module. `[test]` marks a file its
parent declares under `#[cfg(test)] mod …`, listed with its raw lines so its
size is visible without being counted. Files come first in name order, then
subdirectories.

### `axle_codegen_lowering` — the lowering

The crate that writes the modules: the lowerers, one folder per construct of
the language, and the tables and options they share.

```
src/
  abi_resolver.rs                             85
  attribution.rs                             150
  lib.rs                                      89
  opt_level.rs                               153
  options.rs                                  97
  program.rs                                  85
  test_support.rs                            102
  units.rs                                   341
  aggregates/                               1536  (16 files)
    enum_ctor.rs                             100
    enum_layout.rs                            65
    enum_tag.rs                               23
    mod.rs                                    28
    scoped_path.rs                            47
    self_expr.rs                              30
    tests.rs                                1201  [test]
    tuple.rs                                  56
    array/                                  1187  (8 files)
      alloc.rs                               227
      concat.rs                              348
      fill.rs                                145
      heap_init.rs                           122
      init.rs                                 78
      layout.rs                               62
      mod.rs                                  25
      repeat.rs                              180
  alloc/                                    5919  (28 files)
    abandoned.rs                              75
    arena_alloc.rs                           369
    arena_alloc_tests.rs                     463
    arena_finalizer.rs                        90
    arena_inline.rs                          425
    arena_ops.rs                             302
    array_free.rs                            406
    dtor.rs                                  103
    free.rs                                  177
    free_tests.rs                            575
    heap.rs                                  341
    malloc.rs                                 52
    mod.rs                                    25
    shape_tests.rs                           526  [test]
    site.rs                                   78
    stack.rs                                 105
    tests.rs                                 294  [test]
    tier_resolver.rs                         106
    trait_drop.rs                            144
    trait_drop_tests.rs                      433
    transitions.rs                           203
    transitions_tests.rs                     479
    refcount/                                968  (6 files)
      count.rs                               145
      count_tests.rs                         327
      dec.rs                                 318
      inc.rs                                  98
      mod.rs                                  50
      null_guard.rs                           30
  assignment/                               1105  (10 files)
    addr_of.rs                               146
    after_store.rs                           203
    assign.rs                                313
    deref.rs                                  34
    inc_dec.rs                               106
    inlined_field.rs                          50
    lvalue.rs                                165
    mod.rs                                    36
    store_shape.rs                            52
    tests.rs                                1943  [test]
  builtins/                                 2669  (18 files)
    bits.rs                                  245
    call.rs                                   52
    cmp3.rs                                  258
    hash.rs                                  342
    mod.rs                                    44
    sortkey.rs                               239
    sortkey_tests.rs                         323
    string_clone.rs                          274
    strings.rs                               146
    table.rs                                 111
    tests.rs                                 876  [test]
    widen.rs                                  56
    word.rs                                  134
    print/                                   445  (5 files)
      coerce.rs                              196
      entries.rs                              48
      lower.rs                               113
      mod.rs                                  22
      stream.rs                               66
  closures/                                  292  (6 files)
    capture.rs                                60
    create.rs                                 83
    drop_env.rs                               90
    env_layout.rs                             29
    mod.rs                                    30
    tests.rs                                 250  [test]
  concurrency/                              3968  (31 files)
    abi64_map.rs                             121
    await_op.rs                              248
    contract_tests.rs                        987  [test]
    mod.rs                                    51
    raw_alloc.rs                              24
    tests.rs                                 570  [test]
    frame/                                   589  (5 files)
      array_drop.rs                           85
      coro_create.rs                         199
      drop_table.rs                          249
      mod.rs                                  10
      result_release.rs                       46
    join/                                    586  (4 files)
      create.rs                              161
      mod.rs                                   8
      narrow.rs                              109
      resume.rs                              308
    launch/                                 2349  (16 files)
      args_block.rs                          118
      args_plan.rs                           181
      constructor_launch.rs                  103
      discard.rs                             239
      discard_tests.rs                       365
      handed_release.rs                       95
      handover.rs                            151
      handover_tests.rs                      631  [test]
      machine_launch.rs                       85
      mod.rs                                  23
      refused_launch.rs                      110
      spawn.rs                               355
      spawn_args_layout.rs                    48
      spawn_door.rs                           70
      thunk.rs                               350
      thunk_key.rs                            56
  ctx/                                      3272  (26 files)
    cleanup_chain.rs                         125
    compile_passes.rs                         94
    emit_fn_ctx.rs                            62
    emit_state.rs                            147
    layout_oracle.rs                          70
    llvm_helpers.rs                          317
    local_index.rs                            96
    mod.rs                                    56
    module_cg.rs                             167
    module_target.rs                          28
    program_codegen.rs                       152
    program_codegen_tests.rs                 321
    resolve.rs                               217
    runtime_decl.rs                          110
    scope_stacks.rs                          379
    shared_functions.rs                       70
    synth_state.rs                            31
    cache/                                   625  (6 files)
      block_cache_state.rs                   163
      block_caches.rs                         53
      cache_api.rs                           161
      cache_api_addresses.rs                 113
      cache_keys.rs                          110
      mod.rs                                  25
    cleanup/                                 205  (3 files)
      dispatch.rs                             36
      mod.rs                                  49
      steps.rs                               120
  error/                                    2197  (20 files)
    codegen_error.rs                          64
    constructors.rs                           51
    ir_error.rs                               30
    mod.rs                                    21
    tests.rs                                 138  [test]
    msg/                                    2031  (15 files)
      builtin.rs                             297
      cast.rs                                 41
      exception.rs                            78
      gate_violations.rs                      81
      layout.rs                               95
      mod.rs                                  43
      runtime.rs                             147
      invariants/                           1249  (8 files)
        concurrency.rs                       142
        control_flow.rs                      210
        hir_contract.rs                      194
        lowering_sites.rs                    283
        memory.rs                            274
        mod.rs                                43
        tests.rs                             154  [test]
        types.rs                             103
  exceptions/                               1569  (14 files)
    caught_object.rs                         112
    dispatch.rs                              210
    exit_release.rs                          136
    finally.rs                               107
    leave_try.rs                              42
    mod.rs                                    44
    post_call_check.rs                       223
    tests.rs                                1198  [test]
    throw.rs                                 187
    try_catch.rs                              45
    try_layout.rs                            104
    unwind.rs                                131
    unwind_arm.rs                             93
    unwind_route.rs                          135
  exit/                                      440  (5 files)
    clean.rs                                 205
    failure.rs                               181
    mod.rs                                    16
    termination.rs                            38
    tests.rs                                 148  [test]
  expr/                                     4661  (28 files)
    args.rs                                  353
    args_tests.rs                            379
    calls.rs                                 363
    casts.rs                                 340
    control.rs                               205
    dispatcher.rs                            215
    fn_value.rs                              143
    int_width.rs                              48
    layout_query.rs                           74
    logic.rs                                  47
    match_enum.rs                            181
    match_expr.rs                            207
    match_pattern.rs                         433
    mod.rs                                    40
    narrow_convert.rs                        355
    narrow_guard.rs                          167
    numeric.rs                               142
    payload_lowerers.rs                       57
    range_value.rs                           137
    rtti.rs                                  136
    strings.rs                               109
    super_call.rs                             45
    trait_dispatch.rs                        155
    leaves/                                  330  (5 files)
      globals.rs                              42
      literals.rs                             72
      locals.rs                               61
      mod.rs                                  12
      string_literal.rs                      143
  functions/                                 990  (9 files)
    arena_scope.rs                            72
    bind_params.rs                           102
    declare.rs                               372
    emit_body.rs                             158
    main_prologue.rs                          93
    mod.rs                                    20
    prof_hooks.rs                            107
    return_policy.rs                          66
    tests.rs                                 969  [test]
  labels/                                   1704  (21 files)
    access.rs                                 43
    aggregates.rs                            157
    allocation.rs                            183
    builtins.rs                               80
    concurrency.rs                           144
    control_flow.rs                          128
    conversions.rs                            42
    exceptions.rs                             74
    factories.rs                             133
    functions.rs                              41
    guards.rs                                 56
    intrinsics.rs                            213
    matching.rs                               60
    mod.rs                                    68
    object_format.rs                          24
    operators.rs                              91
    ownership.rs                              50
    simd.rs                                   82
    strings.rs                                35
    testing.rs                                 9  [test]
    tests.rs                                 369  [test]
  loops/                                    2981  (18 files)
    builder.rs                               151
    bulk.rs                                  389
    bulk_bounds.rs                           143
    bulk_bounds_tests.rs                     311
    emit.rs                                  264
    lowerers.rs                              156
    metadata.rs                              126
    mod.rs                                    23
    precheck.rs                              272
    precheck_tests.rs                        449
    shape.rs                                  45
    tests.rs                                 479  [test]
    range/                                   652  (6 files)
      blocks.rs                               46
      compare.rs                              93
      latch.rs                               274
      lower.rs                               170
      mod.rs                                  18
      plan.rs                                 51
  mem/                                      4641  (26 files)
    array_alloc_guards.rs                    179
    array_alloc_guards_tests.rs              369
    array_size.rs                            238
    field.rs                                 227
    field_tests.rs                           508
    frame_buffer.rs                           80
    mod.rs                                    45
    new_array.rs                             364
    object_header.rs                         182
    prefetch.rs                              187
    realloc_guard.rs                          93
    reclaim_slot.rs                          133
    struct_init.rs                            38
    tests.rs                                2051  [test]
    index/                                  1815  (10 files)
      bounds_trap.rs                          69
      field_gep.rs                            84
      gep.rs                                 349
      length.rs                              123
      length_tests.rs                        362
      mod.rs                                  27
      plan.rs                                 75
      read.rs                                 41
      receiver.rs                            241
      receiver_tests.rs                      444
    new_array/                               183  (2 files)
      arena.rs                                71
      grow.rs                                112
  ops/                                      3488  (20 files)
    arith.rs                                 394
    atomic.rs                                298
    bit.rs                                   173
    bit_vector.rs                             85
    cmp.rs                                   295
    cmp_tests.rs                              77
    const_div.rs                             304
    const_div_tests.rs                        97
    div_guard.rs                             279
    float_intrinsic.rs                        90
    guard_msg.rs                              51
    magic_div.rs                             240
    mod.rs                                    42
    overflow.rs                              353
    tests.rs                                3137  [test]
    unary.rs                                 135
    vector_div_guard.rs                      110
    vector_math.rs                           105
    cmp/                                     360  (2 files)
      nullable.rs                            174
      strings.rs                             186
  optimization/                             6008  (39 files)
    mod.rs                                    28
    attrs/                                  4290  (19 files)
      call_conv.rs                            72
      inline_hint.rs                          92
      memory_effect.rs                        66
      mod.rs                                  42
      names.rs                                37
      pointee.rs                              88
      return_attrs.rs                         80
      value_window.rs                         84
      param_attrs/                           326  (6 files)
        annotated.rs                          32
        dereferenceable.rs                    42
        mod.rs                                27
        nullness.rs                           49
        ref_attrs.rs                          48
        walk.rs                              128
      runtime_attrs/                        3403  (5 files)
        catalogue.rs                        1057
        hoist_tests.rs                       189  [test]
        mod.rs                                27
        plan.rs                              217
        plan_tests.rs                       2102
    intrinsics/                              410  (6 files)
      assume.rs                               48
      fast_math.rs                            49
      lifetime.rs                            106
      memcpy_inline.rs                        96
      memset_inline.rs                        91
      mod.rs                                  20
    metadata/                               1280  (13 files)
      align_md.rs                             51
      branch_weights.rs                      169
      dereferenceable_md.rs                   53
      invariant_md.rs                        106
      mod.rs                                  21
      nonnull_md.rs                           43
      noundef_md.rs                           29
      range_md.rs                            184
      unpredictable_md.rs                     29
      tbaa/                                  595  (4 files)
        class.rs                              42
        mod.rs                                39
        plan.rs                              125
        tree.rs                              389
  read/                                     2477  (18 files)
    function.rs                              333
    layout.rs                                 52
    local.rs                                  43
    memory.rs                                 30
    mod.rs                                    36
    parameter.rs                              52
    place.rs                                 205
    program.rs                               100
    program_tests.rs                         222
    tests.rs                                 321  [test]
    class/                                  1404  (8 files)
      hierarchy.rs                           132
      hierarchy_tests.rs                     576
      layout.rs                              110
      layout_tests.rs                        381
      mod.rs                                  27
      naming.rs                               79
      policy.rs                               40
      registry.rs                             59
  runtime/                                   345  (3 files)
    call_builder.rs                          271
    mod.rs                                     9
    returned.rs                               65
  state/                                     154  (4 files)
    mod.rs                                     8
    shared_state.rs                           41
    slot.rs                                   81
    spill.rs                                  24
  stmt/                                     1530  (10 files)
    break_continue.rs                         82
    cleanup.rs                               119
    dispatcher.rs                            164
    drop_enum.rs                             244
    if_stmt.rs                               168
    mod.rs                                    22
    return_stmt.rs                            30
    synchronized.rs                           78
    tests.rs                                 460
    var_decl.rs                              163
  types/                                    3060  (12 files)
    array_storage.rs                         132
    array_storage_tests.rs                   120
    callable.rs                              167
    callable_tests.rs                        291
    decl_types.rs                            327
    mod.rs                                    18
    nullable.rs                              278
    nullable_tests.rs                        593
    rtti_tag.rs                              208
    rtti_tag_tests.rs                        513
    table.rs                                 345
    union_storage.rs                          68
  vector_builtins/                          2252  (25 files)
    mod.rs                                   177
    arithmetic/                              805  (6 files)
      float_lanes.rs                         103
      fma.rs                                 209
      lanewise.rs                            261
      mod.rs                                  13
      reduce.rs                              166
      runtime_kernel.rs                       53
    buffers/                                 553  (9 files)
      gather.rs                              176
      gather_raw.rs                           84
      gather_raw_tests.rs                    145  [test]
      gather_tests.rs                        197  [test]
      interleaved.rs                          89
      memory.rs                              185
      memory_tests.rs                        312  [test]
      mod.rs                                  19
      interleaved/                             0  (1 files)
        tests.rs                             191  [test]
    comparison/                              233  (3 files)
      cmp.rs                                 107
      mask.rs                                118
      mod.rs                                   8
    lanes/                                   484  (6 files)
      blend.rs                               139
      convert.rs                             193
      extract.rs                              32
      insert.rs                               29
      mod.rs                                  13
      splat.rs                                78
```

### `axle_codegen` — the driver

The crate that takes those modules to an artefact: the `Compiler` builder, the
fold of foreign bitcode, the pass pipeline and object emission.

```
src/
  bitcode_link.rs                            126
  lib.rs                                      84
  post_link.rs                               205
  tests.rs                                    53  [test]
  timings.rs                                  73
  binary/                                   1499  (10 files)
    in_process_lld.rs                         22
    mod.rs                                    17
    object/                                 1460  (8 files)
      compose.rs                             177
      compose_tests.rs                       389
      machine.rs                             111
      machine_tests.rs                       409
      mod.rs                                  19
      plan.rs                                103
      plan_tests.rs                          138
      scratch.rs                             114
  compiler/                                 2149  (13 files)
    alloc_stats.rs                            63
    builder.rs                               364
    codegen_options.rs                        56
    cpu_attrs.rs                             128
    emit.rs                                  300
    fold.rs                                  123
    intent.rs                                114
    machine_level.rs                         160
    mod.rs                                    35
    parallel.rs                              148
    pipeline.rs                              401
    unit_planning.rs                         100
    vector_kernels.rs                        157
  error/                                     256  (6 files)
    mod.rs                                     5
    msg/                                     251  (5 files)
      linker.rs                              116
      mod.rs                                  14
      target.rs                               14
      target_cpu.rs                           46
      target_features.rs                      61
  tests/                                     828  (4 files)  [test]
    emission.rs                              304
    linkage.rs                               139
    linking.rs                                79
    target.rs                                306
```

### `axle_link` — the link

The crate the object files are handed to: the Axle archives, the Windows system
libraries, the link line and the target an image is built for. It names no back
end, and its door is on its
[README](/crates/3-codegen/axle_link/README.md).

```
src/
  lib.rs                                      34
  lib_lookup.rs                              226
  lib_lookup_tests.rs                        739
  linker.rs                                  207
  linker_tests.rs                            277
  error/                                     144  (2 files)
    mod.rs                                    56
    msg.rs                                    88
  linker/                                    583  (4 files)
    argv.rs                                  170
    driver.rs                                109
    flags.rs                                 142
    flags_tests.rs                           162
  system_libs/                               363  (4 files)
    locate.rs                                180
    mod.rs                                    26
    required.rs                               76
    sysroot.rs                                81
```
