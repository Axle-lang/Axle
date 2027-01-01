# The foundation crates — module inventory

Every file of the twelve crates the two phases stand on — the six vocabulary
crates, the two front-end stages, and the four language-agnostic L0 crates — with
its production lines, so the size of each layer is read rather than guessed.

[`crate-layout.md`](crate-layout.md) explains the layering and why each crate
sits where it does; this page states the trees it describes, counted.
[`kernels.md`](kernels.md) argues the L0 crates in detail;
[`pipeline.md`](pipeline.md) traces the flow through all twelve. What this page
adds is what none of those holds: why these twelve are inventoried together, what
each edge guarantees, and the few rules here that a script holds rather than a
mechanism.

## The twelve, at a glance

| Crate | Layer | Depends on | What it owns |
|---|---|---|---|
| `axle_common` | L1 | nothing in-workspace | ABI symbol names, `limits`, `IntKind` / `IntBits`, `NodeId`, `Platform`, the record-layout solver |
| `axle_diagnostics` | L1 | nothing in-workspace | `Span`, `SourceId` / `SourceMap` |
| `axle_ast` | L1 | `axle_common`, `axle_diagnostics` | the AST nodes and the `AstVisitor` walk |
| `axle_hir_core` | L0 | `axle_common`, `axle_interval` | the ids, `HirType`, the operators, the `verdict` / `stamp` vocabulary, the builtin tables, the names |
| `axle_hir` | L1 | `axle_common`, `axle_diagnostics`, `axle_hir_core`, `axle_interval`, `axle_sema_kernel` | the resolved typed HIR: nodes, program tables, the visitor machinery |
| `axle_hir_exports` | L1 | `axle_common`, `axle_hir_core`, `axle_hir` | what a precompiled library exports: the schema of the blob, its codec, its lookups |
| `axle_lexer` | L2 | `axle_diagnostics` | source bytes → spanned tokens (logos), doc-comment scanning |
| `axle_parser` | L2 | `axle_lexer`, `axle_ast`, `axle_common` | recursive descent + Pratt → `Program` |
| `axle_interval` | L0 | `axle_common` (mechanism half) | the integer interval domain and the window obligation |
| `axle_sema_kernel` | L0 | `axle_interval`, `axle_common` (mechanism half) | the pass driver, the fixpoint engines, the relational domain and the bounds obligation, the CFG / dominance oracle, the release ledger |
| `axle_codegen_kernel` | L0 | nothing | the scoped caches, the dense id map, the release walk above a floor, the builtin router |
| `axle_codegen_llvm_kernel` | L0 | `axle_common` (mechanism half), `inkwell` | the guarded `FnBuilder`, the control-flow regions, the `InBounds` proof, the module / link / lld / machine doors |

## Why these twelve, and what a criterion would be

No single gate separates these twelve from the rest of the workspace, and none is meant
to: the boundary is a decision of the inventory registry, which declares which
page counts which directories. What the twelve share is a property a reader can
check by name — **none names a decision about one program's meaning and none
ships an artefact**. They are the vocabulary every phase speaks (`axle_common`,
`axle_diagnostics`, `axle_ast`, `axle_hir_core`, `axle_hir`, `axle_hir_exports`), the two stages that turn source into
that vocabulary (`axle_lexer`, `axle_parser`), and the reusable mechanism each
phase is built out of (`axle_interval`, `axle_sema_kernel`, `axle_codegen_kernel`,
`axle_codegen_llvm_kernel`). Every crate outside the twelve either *decides* something about one program — `axle_sema`
(the pass tables and walkers), `axle_codegen` (the lowerers),
`axle_sema_facts` (the derivations several pass families read) — *ships* a runtime
artefact (the four archives and the stdlib), *serves* the drivers
(`axle_project`, `axle_fmt`), or *is* a driver (the CLI, the LSP, the bench, the
doc and lint tools).

The one crate whose side of that line is arguable is
[`axle_sema_facts`](/crates/2-sema/axle_sema_facts/README.md), and saying
so is more useful than pretending the line is clean. It is L2, it holds no pass,
and the sema kernel's own README states the pairing it belongs to: the kernel
holds *mechanism that names no program*, `axle_sema_facts` holds *facts derived
from a program* (the call graph, the HIR→CFG descent, the place classifiers, the
ownership tables). By that rule it belongs with policy, which is why its tree is
counted on [`../sema/tree.md`](../sema/tree.md) and not here. A reader looking
for the call graph or the ownership tables will not find them in the blocks
below.

## What each edge guarantees

The edges point one way, and what a layer promises the one above differs by
layer:

- **L0 → `axle_common`'s mechanism half only.** A kernel names no Axle type and
  reads only the parts of `axle_common` that name no language — `int_kind`,
  `strength_reduce`, `word`, `span_width`, `edit_distance`. What it guarantees
  upward is *termination and algebra*: a fixpoint that converges under a proved
  budget, an ordered table validated in every build profile, an `InBounds` proof
  that cannot be spent on another index. Soundness — monotone transfers, the
  widening thresholds, the mapping of HIR onto a domain — stays with the
  consumer.
- **The L1 crates → each other and the kernels.** Pure data: types, ids, spans,
  and the HIR. No side effects, no I/O; `axle_common` and `axle_diagnostics`
  depend on nothing in-workspace at all. What they guarantee upward is a
  vocabulary with no behaviour — a phase reads it, never runs it.
- **L2 `axle_lexer` / `axle_parser` → L1.** Pure functions over L1 structures
  (R-02): source in, tokens or a `Program` out, diagnostics returned rather than
  raised.

The edges are downward *by rule*, but only acyclicity is a property of the
build. Cargo refuses a cycle, not an upward or same-layer edge that happens not
to close one — `axle_ast` depending on `axle_lexer` would compile, because
`axle_lexer` does not depend on `axle_ast`, and it is
`tools/watchdogs/check_layers.sh` that refuses it. The same script pins
`axle_project`'s edges, and `tools/watchdogs/check_layer_declaration.sh` keeps
each crate's `Layer:` / `Depends on:` header truthful against its manifest, which
is what makes the one sideways-looking edge legible: `axle_hir` is filed under
`crates/0-base/` and depends on `axle_sema_kernel` under `crates/2-sema/` —
downward by layer, sideways by directory — and the header is the statement that
settles which it is.

## The kernels

The L0 crates are not a layer of the same kind as the layers above them: they
hold no Axle type, and the boundary between them and the pipeline is a *purity*
frontier held by `tools/watchdogs/check_l0_purity.sh` and by the layer pin in
`check_layers.sh` (R-09). What each carries that no policy crate could carry:

- **`axle_interval` carries the one abstract value the program model stores.**
  The `[lo, hi]` lattice, its saturating transfers and the window obligation
  are algebra with two kinds of reader: the engines that solve over it and the
  HIR that stores a proven range on a node. It sits below both so that a stored
  value brings no pass scheduler with it.
- **`axle_sema_kernel` carries the mechanism a semantic phase repeats, and the
  reconciliation of several facts.** The mechanism is the pass driver with its
  tier and edge validation, the fixpoint engines and the lattice interface they
  compose with, the CFG and dominance oracle, and the shadowing scope stack — the
  loop, the timing, the convergence, each testable over toy lattices and toy
  graphs so a bug in the engine cannot hide behind a bug in the policy riding it.
  The reconciliation is the part no single domain expresses: the `bounds`
  obligation `0 ≤ index < bound` is discharged from the `interval` and
  `relational` stores *together*, over one shared key space, each half
  contributing the minimum of what the two say about `hi − lo`, so a term bounded
  above by one and below by the other is bounded here and by neither alone;
  `provenance` reports *why* an engine answered, separating three refusals a bare
  `false` collapses into one; the `ownership` ledger refuses a second release
  against one backing structurally, so a double free is a state the structure
  cannot hold; and a solve hands its state back only for a converged run, so a
  truncated ascent cannot be read as a proof.
- **`axle_codegen_llvm_kernel` carries the raw LLVM plumbing behind guarded,
  intention-named operations, and the shapes that keep a fact and its operand
  from being stated apart.** A `FnBuilder` rejects the invalid-IR shapes
  `module.verify()` would catch downstream — in every build profile, as a named
  `IrError::Shape`; the control-flow regions are `#[must_use]`, so an unsealed arm
  is a compile error rather than a block LLVM rejects far from the site; an
  `InBounds` is minted by the one guard that established it and spent by the one
  GEP that claims it, so an `inbounds` cannot rest on a compare about another
  index; the `downcast` module's `expect_int` / `expect_float` / `expect_ptr`
  family is the fallible alternative to inkwell's panicking narrowing; and
  `CallArgs`, `Callee` and `Abi64Encoding` each make one fact out of two halves
  that would otherwise drift — a call's operands and the signature they imply, a
  callee and its environment, a widening and its matching narrowing.

The kernels do not depend on each other, with one edge by design:
`axle_sema_kernel` reads `axle_interval`, the domain its range engines solve
over. `axle_codegen_kernel` depends on nothing at all. The `axle_common` half they may
read is the mechanism half; `limits` (where a field of an Axle object lives),
`abi` (Axle's runtime symbol names) and `word_access` (the word intrinsics a
program calls) stay above them, because a kernel reading any of those is one
another language's back end cannot reuse.

## What no mechanism holds

Three things the blocks below do not show, and no gate decides:

- **The layer model is a script, not the type system.** `check_layers.sh` and
  `check_layer_declaration.sh` read manifests and headers; Cargo reads only the
  cycle it would reject. A downward edge that does not close one, or a same-layer
  edge out of order, is a finding one of those scripts makes and the build does
  not.
- **Kernel purity is a text scan.** `check_l0_purity.sh` greps the kernels'
  sources and manifests for an Axle type name and for an import of the policy
  half of `axle_common`. A kernel that imported `axle_common::limits` would
  compile; only the gate refuses it.
- **One crate makes "a single door" a fact of the build.** `axle_codegen_llvm_kernel`
  keeps every implementation module private and publishes only its `pub mod`
  namespaces, with `deny(unreachable_pub)` turning an item no namespace publishes
  into a compile error — so "what does this crate offer" has one answer.
  `axle_sema_kernel` publishes its modules directly, so its surface is only as
  narrow as its own `pub` items, and no gate measures that.

## Naming shapes in the tree

Both Rust module layouts are in use across these twelve, so a search for a
`mod.rs` does not always find an entry point. `foo/mod.rs` is the majority. The
`foo.rs` + `foo/` sibling appears in `axle_sema_kernel` (`bounds.rs` + `bounds/`,
`pass.rs` + `pass/`) and in `axle_parser` (`types.rs` + `types/`).

`axle_codegen_llvm_kernel` is the outlier on a third count: its `pub mod` names —
`ir`, `regions`, `bounds`, `calls`, `downcast`, `types`, `compare`, `widths`,
`atomics`, `fp`, `word`, `prefetch`, `heap`, `annotate`, `module`, `machine`
— group by **job**. Six of them are folders under its `src/` whose `mod.rs` is
the namespace (`ir/`, `regions/`, `heap/`, `annotate/`, `module/`, `machine/`);
the ten others are assembled in `lib.rs` over the files of `builder/`, which
stay together because they reach the carrier's private state. That crate is
also the only one of the twelve whose implementation modules are all private, so
those namespaces are the sole way in — which is why the same behaviour across
the others is a convention and here it is the type system.

## Full tree

Generated by `axle_doccheck --write`, and gated by the same run: a file added
or a body grown cannot leave a block behind. A number is a file's production
lines — its total minus every `#[cfg(test)]` module. `[test]` marks a file, or a
whole directory, that the module owning its parent declares under
`#[cfg(test)] mod …`; it is listed with its raw lines, so its size stays visible
without being counted. `#[path = "…"]` moves the file and defeats that reading,
so a module declared that way is listed untagged. Files come first in name
order, then subdirectories. One block per crate, in the order the registry
declares them.

`axle_common`:

```
src/
  contract_tests.rs                          809  [test]
  edit_distance.rs                            71
  hashing.rs                                  42
  id_alloc.rs                                 61
  int_kind.rs                                228
  journal.rs                                 139
  lang.rs                                    256
  layout.rs                                  205
  lib.rs                                      64
  limits.rs                                  756
  node_id.rs                                  47
  profiling.rs                               149
  redact.rs                                   60
  span_width.rs                               34
  strength_reduce.rs                          94
  vectorize.rs                                51
  word.rs                                     54
  word_access.rs                             210
  abi/                                      3983  (30 files)
    alloc_report.rs                           61
    atomic_symbol.rs                          65
    crate_symbol.rs                           30
    fn_name.rs                               273
    host_symbol.rs                            25
    io_symbol.rs                              21
    libm_symbol.rs                            71
    libraries.rs                              65
    llvm_md.rs                                93
    loop_hints.rs                             53
    mod.rs                                   296
    mod_path.rs                               29
    narrow_trap.rs                            76
    printf_spec.rs                           118
    profile_format.rs                        122
    program_symbol.rs                         45
    reactor_symbol.rs                         54
    rtti.rs                                   91
    runtime_env.rs                            44
    runtime_ffi_symbol.rs                    125
    runtime_symbol.rs                         32
    stdlib_math.rs                           228
    stdlib_naming.rs                          54
    stdlib_symbol.rs                         132
    stdlib_text.rs                           109
    suspend_form.rs                          159
    symbol.rs                                680
    symbol_dispatch.rs                        40
    runtime_fn/                              792  (2 files)
      catalogue.rs                           656
      mod.rs                                 136
  target/                                   1001  (8 files)
    axis.rs                                   20
    feature_entry.rs                          86
    features.rs                              314
    identity.rs                              388
    mod.rs                                    35
    option_value.rs                           11
    predicate.rs                             123
    relocation.rs                             24
```

`axle_diagnostics`:

```
src/
  lib.rs                                      26
  source.rs                                  244
  span.rs                                    310
```

`axle_ast`:

```
src/
  lib.rs                                      23
  pattern.rs                                  52
  program.rs                                  43
  statement.rs                               189
  types.rs                                   335
  declaration/                              1334  (15 files)
    annotation.rs                            106
    class.rs                                 101
    enum_decl.rs                              65
    exception.rs                              46
    extern_abi.rs                             96
    extern_block.rs                           29
    function.rs                              281
    mod.rs                                   207
    struct_decl.rs                            69
    tests.rs                                 203  [test]
    trait_decl.rs                             62
    trait_impl.rs                            127
    type_alias.rs                              9
    use_decl.rs                               84
    variable.rs                               52
  expression/                                800  (8 files)
    const_int.rs                              80
    lambda.rs                                 17
    mod.rs                                   430
    number.rs                                 25
    operators.rs                             176
    parts.rs                                  24
    primitive.rs                              48
    tests.rs                                 209  [test]
  visitor/                                   731  (4 files)
    mod.rs                                    41
    walk_declarations.rs                     225
    walk_expressions.rs                      285
    walk_statements.rs                       180
```

`axle_lexer`:

```
src/
  brackets.rs                                142
  doc_scan.rs                                122
  error.rs                                   121
  keywords.rs                                 17
  lexer.rs                                   168
  lib.rs                                      35
  refusal.rs                                 103
  token.rs                                   358
  token_display.rs                            26
  trivia.rs                                   89
  literals/                                  556  (5 files)
    escape.rs                                129
    mod.rs                                    27
    number.rs                                120
    quoted.rs                                 58
    text.rs                                  222
```

`axle_parser`:

```
src/
  error.rs                                   142
  lib.rs                                      60
  messages.rs                                387
  operator.rs                                 98
  patterns.rs                                285
  types.rs                                   362
  declarations/                             3431  (23 files)
    annotations.rs                            79
    extern_marker.rs                         203
    functions.rs                             327
    mod.rs                                   240
    retired_spelling.rs                       76
    use_decl.rs                              160
    derive/                                  984  (8 files)
      build.rs                               271
      clone.rs                                54
      eq.rs                                   58
      hashable.rs                             67
      mod.rs                                 157
      ord.rs                                  64
      tostring.rs                             56
      value.rs                               257
    structs/                                1362  (9 files)
      class.rs                               391
      enum_decl.rs                           185
      enum_from.rs                           155
      exception.rs                            60
      mod.rs                                 183
      struct_decl.rs                         106
      trait_decl.rs                          133
      trait_impl.rs                          129
      type_alias.rs                           20
  expressions/                              1879  (19 files)
    alloc.rs                                 165
    array_literal.rs                          45
    infix.rs                                 181
    lambda.rs                                142
    match_expr.rs                             69
    mod.rs                                   286
    name.rs                                  102
    ownership_verb.rs                         95
    ownership_verbs_tests.rs                 364  [test]
    postfix.rs                               219
    prefix.rs                                 96
    primitive_type.rs                        148
    primitive_type_tests.rs                   85  [test]
    strings.rs                               116
    struct_literal.rs                         88
    suspension.rs                             70
    tests.rs                                 654  [test]
    unary.rs                                  57
    unzeroed_array_tests.rs                   68  [test]
  messages/                                  163  (3 files)
    constructors.rs                           51
    foreign_spellings.rs                      87
    receivers.rs                              25
  parser/                                   1085  (6 files)
    cursor.rs                                326
    mod.rs                                   273
    nesting_tests.rs                         381  [test]
    recovery.rs                              316
    skip.rs                                  170
    tests.rs                                 709  [test]
  statements/                               1325  (10 files)
    foreign.rs                               233
    foreign_tests.rs                         241  [test]
    if_stmt.rs                                49
    jumps.rs                                  94
    loops.rs                                 298
    match_stmt.rs                             47
    mod.rs                                   283
    tests.rs                                 867  [test]
    throw_try.rs                             125
    variables.rs                             196
  types/                                     203  (2 files)
    bounded.rs                               100
    paren.rs                                 103
```

`axle_hir_core`:

```
src/
  cast_between.rs                            129
  ids.rs                                     288
  lib.rs                                      39
  naming.rs                                   68
  positions.rs                                85
  naming/                                    920  (7 files)
    handles.rs                               137
    intrinsics.rs                             12
    iteration.rs                              74
    lang_names.rs                            136
    member_keys.rs                           250
    temporaries.rs                           282
    visibility.rs                             29
  ops/                                       410  (3 files)
    mod.rs                                     8
    operators.rs                             374
    update.rs                                 28
  stamp/                                     537  (3 files)
    mod.rs                                   131
    pass.rs                                   87
    reason.rs                                319
  tables/                                   1598  (11 files)
    atomics.rs                               144
    builtin_properties.rs                    120
    integer_intents.rs                       127
    intrinsics.rs                             79
    mod.rs                                    16
    primitive_methods.rs                     443
    vector_math.rs                           125
    builtins/                                544  (4 files)
      mod.rs                                  18
      query.rs                               139
      table.rs                               387
      tests.rs                               189  [test]
  ty/                                       4842  (39 files)
    mod.rs                                   311
    render.rs                                 83
    tuple.rs                                 191
    classify/                               1405  (8 files)
      contents.rs                             98
      mod.rs                                  20
      ownership.rs                           332
      pointer.rs                             188
      scalar.rs                              381
      storage.rs                             308
      storage_tests.rs                        78
      tests.rs                               328  [test]
    hierarchy/                               318  (3 files)
      chain.rs                               146
      mod.rs                                  12
      ordered.rs                             160
    memory/                                  702  (8 files)
      addressed.rs                            82
      alias.rs                               199
      element_class.rs                        60
      mod.rs                                  11
      ownership.rs                            96
      parts.rs                                62
      reach.rs                                86
      tier.rs                                106
    numeric/                                 430  (6 files)
      bounded.rs                             132
      conversion.rs                          102
      join.rs                                121
      mod.rs                                   9
      range.rs                                25
      signedness.rs                           41
    repr/                                    469  (5 files)
      align.rs                                62
      dimension.rs                           293
      layout_repr.rs                          64
      mod.rs                                   8
      nullable.rs                             42
    wrappers/                                933  (6 files)
      element_peel.rs                        127
      indexable.rs                           100
      leaves.rs                              167
      mod.rs                                   9
      peel.rs                                398
      user_id.rs                             132
  vector/                                    870  (5 files)
    mod.rs                                    13
    op.rs                                    410
    result.rs                                 64
    shape.rs                                 306
    spelling.rs                               77
  verdict/                                  5884  (86 files)
    mod.rs                                   109
    abi/                                     419  (8 files)
      mod.rs                                  17
      nullability.rs                          82
      param_passing.rs                        47
      param_rc_convention.rs                  43
      param_slot.rs                          113
      readonly_arg_source.rs                  26
      receiver.rs                             63
      return_claim.rs                         28
    access/                                  414  (9 files)
      access_bytes.rs                         52
      bounds_check.rs                        120
      bulk.rs                                 56
      copy_bounds.rs                          17
      field_load.rs                           40
      index_signedness.rs                     17
      len_source.rs                           78
      mod.rs                                  20
      precheck_window.rs                      14
    arithmetic/                              594  (6 files)
      arith.rs                               223
      div.rs                                 165
      int_extremum.rs                         42
      mod.rs                                  14
      range.rs                               100
      signedness.rs                           50
    class/                                   372  (4 files)
      ctor.rs                                 46
      definition.rs                          228
      mod.rs                                  10
      upsert.rs                               88
    control/                                 540  (12 files)
      branch_predictability.rs                20
      cold_arm.rs                             29
      frame_form.rs                           98
      launch.rs                              142
      launch_joins.rs                         18
      loop_unroll.rs                          48
      machine_form.rs                         42
      mod.rs                                  25
      monitor.rs                              33
      rethrow.rs                              28
      suspension.rs                           18
      trip_count.rs                           39
    effects/                                 534  (5 files)
      call_site.rs                            94
      error_mask.rs                          205
      mod.rs                                  11
      summary.rs                             118
      writes.rs                              106
    function/                                469  (6 files)
      hints.rs                               212
      hints_tests.rs                          90
      kind.rs                                 90
      local_role.rs                           42
      mod.rs                                  15
      reach.rs                                20
    memory/                                 2433  (35 files)
      mod.rs                                  52
      allocation/                            485  (7 files)
        abandoned.rs                          55
        alloc_strategy.rs                    195
        allocation_shape.rs                   18
        confinement.rs                        44
        escape.rs                            123
        fill_elision.rs                       40
        mod.rs                                10
      handover/                              126  (5 files)
        body_keep.rs                          33
        caller_elements.rs                    25
        container_move.rs                     34
        mod.rs                                 8
        store_shape.rs                        26
      input_flow/                            121  (3 files)
        mod.rs                                 5
        result_alias.rs                       48
        retention.rs                          68
      refcount/                              154  (3 files)
        mod.rs                                 5
        refcount_atomicity.rs                 48
        sharing.rs                           101
      release/                              1495  (16 files)
        departure_kind.rs                     39
        element_cleanup.rs                   415
        element_ownership.rs                 100
        enum_payload.rs                       97
        enum_payload_tests.rs                105
        frame_drop.rs                        228
        handed_release.rs                     46
        inline_slots.rs                       47
        inline_slots_tests.rs                 51
        last_drop.rs                          31
        mod.rs                                20
        release_shape.rs                      49
        returned_storage.rs                   83
        trait_release.rs                      34
        unwind_owner.rs                       82
        value_release.rs                      68
```

`axle_hir`:

```
src/
  lib.rs                                      69
  pattern.rs                                 220
  suspension.rs                              200
  build/                                    2323  (12 files)
    id_refresh.rs                            124
    implicit_cast.rs                          90
    mod.rs                                    25
    node_builder.rs                           90
    param_rename.rs                          104
    read_back.rs                             221
    read_back_tests.rs                       416
    release.rs                               257
    release_tests.rs                         445
    splice.rs                                198
    type_id_rewrite.rs                       353
    type_id_rewrite/                           0  (1 files)
      tests.rs                              1177  [test]
  expr/                                    10524  (74 files)
    kind.rs                                  463
    mod.rs                                    79
    node.rs                                   64
    predicates.rs                            444
    predicates_tests.rs                      105
    project.rs                               410
    calls/                                  1805  (10 files)
      arg_mem.rs                             173
      argument_reach.rs                       47
      call_effect.rs                         355
      call_target.rs                         390
      call_target_shape_tests.rs             113
      closure.rs                             203
      function_value.rs                       93
      hand_off.rs                            116
      mod.rs                                  13
      unwind_edge.rs                         302
    memory/                                 1869  (15 files)
      aggregate_flow.rs                      255
      aggregate_flow_tests.rs                133
      allocation.rs                           70
      allocation_site.rs                     256
      arena_placement.rs                      27
      buffer_fill.rs                          69
      count_proof.rs                          76
      literal_block.rs                       215
      literal_block_tests.rs                  91
      mod.rs                                  15
      new_array.rs                           181
      owned_value.rs                         101
      realloc.rs                              70
      storage_origin.rs                      199
      storage_origin_tests.rs                111
    payloads/                               1716  (13 files)
      access.rs                              119
      alloc.rs                               322
      arena_finalizer.rs                      15
      call.rs                                 44
      concurrency.rs                         336
      control.rs                             186
      handover.rs                            102
      mod.rs                                  29
      operators.rs                           302
      operators_tests.rs                      84
      tests.rs                               220  [test]
      type_ops.rs                            138
      window_check.rs                         39
    places/                                 1265  (12 files)
      access_bytes.rs                         26
      buffer_scalar.rs                        67
      enclosing.rs                            45
      field_leaves.rs                        165
      field_leaves_tests.rs                  121
      field_write.rs                          81
      handle_read_through.rs                  47
      mod.rs                                  16
      place_root.rs                          263
      projection_root.rs                     109
      store_shape.rs                          83
      writes.rs                              242
    values/                                 2304  (18 files)
      branching.rs                            95
      carried.rs                              19
      effect.rs                              146
      evaluation.rs                          309
      float_width.rs                         137
      float_width_tests.rs                    74
      literal.rs                              61
      literal_tests.rs                        72
      mod.rs                                  19
      null_tests.rs                           91
      operand_nullability.rs                 237
      operand_run.rs                         141
      pure_leaf.rs                           127
      roundtrip.rs                            71
      shifted_width.rs                       145
      trivial_leaf.rs                        197
      value_children.rs                      238
      value_children_tests.rs                125
  integrity/                                 843  (5 files)
    decision_fields.rs                       334
    fingerprint.rs                           196
    invariants.rs                            220
    mod.rs                                    26
    node_id_uniqueness.rs                     67
  pretty/                                   1912  (9 files)
    mod.rs                                   250
    hir_dump/                               1662  (8 files)
      decisions.rs                           102
      expr.rs                                345
      forms.rs                               251
      locals.rs                              104
      loops.rs                                90
      mod.rs                                 291
      ops.rs                                  45
      stmt.rs                                434
  program/                                  8065  (67 files)
    analyses_run.rs                          150
    doors.rs                                 197
    fact_doors.rs                            295
    hir_program.rs                           444
    mod.rs                                    56
    table_fingerprint.rs                     255
    facts/                                   427  (7 files)
      class_facts.rs                         132
      class_invariant.rs                      56
      enum_teardown.rs                        89
      loop_guard.rs                           56
      mod.rs                                  13
      ownership_proofs.rs                     59
      return_bound.rs                         22
    mint/                                    121  (2 files)
      mod.rs                                   7
      node_id_alloc.rs                       114
    model/                                  3744  (25 files)
      declared_types.rs                       87
      mod.rs                                  17
      bindings/                              420  (4 files)
        binding.rs                           189
        binding_doors.rs                     144
        mod.rs                                 6
        param_rights.rs                       81
      functions/                            1715  (8 files)
        analysis_doors.rs                    424
        annotation_value.rs                   92
        function.rs                          466
        function_doors.rs                    181
        function_inline_gate.rs               69
        function_methods.rs                  426
        function_windows.rs                   45
        mod.rs                                12
      type_defs/                             772  (6 files)
        dispatch_tables.rs                   105
        mod.rs                                 9
        owned_children.rs                     43
        type_def.rs                          303
        type_def_accessors.rs                274
        type_def_param_abi.rs                 38
      value_types/                           733  (5 files)
        equality_shape.rs                    104
        mod.rs                                 7
        object_address.rs                    117
        owned_resource.rs                    156
        value_type.rs                        349
    query/                                  2376  (27 files)
      function_scan.rs                        81
      mod.rs                                  19
      queries.rs                             347
      spelled_names.rs                        32
      bindings/                              246  (4 files)
        binding_queries.rs                   128
        binding_queries_tests.rs              73
        mod.rs                                 5
        written_value.rs                      40
      calls/                                 383  (5 files)
        accessor.rs                           67
        call_resolve.rs                      200
        launch_storage.rs                     30
        mod.rs                                 9
        native_result.rs                      77
      classes/                               455  (5 files)
        class_members.rs                      44
        class_queries.rs                     179
        class_shape.rs                        69
        hierarchy.rs                         155
        mod.rs                                 8
      traits/                                636  (7 files)
        mod.rs                                10
        trait_call_arms.rs                   116
        trait_conformance.rs                 113
        trait_edges.rs                       126
        trait_queries.rs                     117
        trait_slot.rs                        112
        value_type_traits.rs                  42
      zeroed_value/                          177  (2 files)
        mod.rs                               177
        tests.rs                             188  [test]
  query/                                    5237  (54 files)
    mod.rs                                    40
    classes/                                 291  (3 files)
      exception_coverage.rs                  121
      mod.rs                                   5
      type_relations.rs                      165
    flow/                                   1327  (13 files)
      call_result.rs                          74
      control_flow.rs                        312
      loop_presence.rs                        13
      mod.rs                                  12
      probes.rs                               68
      return_sites.rs                        178
      return_sites_tests.rs                   94
      search.rs                              163
      statement_count.rs                      31
      trip_count.rs                           55
      control_flow/                          327  (3 files)
        jumps.rs                             257
        jumps_tests.rs                        70
        tests.rs                             809  [test]
    inventory/                               382  (4 files)
      emitted_bodies.rs                       76
      guard_sites.rs                         116
      indexed_accesses.rs                    183
      mod.rs                                   7
    locals/                                 1154  (6 files)
      binders.rs                             234
      binders_tests.rs                       258
      local_collect.rs                       421
      local_mentions.rs                      109
      mod.rs                                   7
      param_copies.rs                        125
    lookup/                                  520  (6 files)
      destructors.rs                          99
      function_extent.rs                      87
      indices.rs                             147
      mod.rs                                   9
      span_index.rs                          138
      written_declarations.rs                 40
    memory/                                  530  (7 files)
      array_fill.rs                           89
      borrowed_return.rs                      68
      memory_effects.rs                      129
      mod.rs                                  11
      owned_releases.rs                       52
      recomputable.rs                        121
      window_checks.rs                        60
    places/                                  409  (6 files)
      field_chain.rs                          49
      field_slot_writes.rs                    55
      mod.rs                                   9
      named_type.rs                           42
      place.rs                                90
      place_peel.rs                          164
    vectors/                                 584  (8 files)
      carried_float_mode.rs                  126
      float_values.rs                         34
      gather_lanes.rs                        121
      literal_list.rs                         30
      mod.rs                                  11
      raw_gather.rs                           60
      raw_reader.rs                          167
      vector_lanes.rs                         35
  stmt/                                     2258  (22 files)
    block.rs                                 105
    bulk_array.rs                             85
    kind.rs                                  316
    mod.rs                                   159
    select_diamond.rs                        182
    whole_value_tests.rs                     108  [test]
    effects/                                 447  (7 files)
      mod.rs                                   9
      once_evaluated.rs                       67
      released_object.rs                     106
      released_object_tests.rs                56
      scope_state.rs                          53
      side_effect.rs                         126
      super_unwind.rs                         30
    iteration/                               329  (4 files)
      bounds_precheck.rs                     118
      inclusive_step.rs                       49
      loops.rs                               155
      mod.rs                                   7
    payloads/                                635  (5 files)
      arrays.rs                              110
      control.rs                             266
      loops.rs                               212
      mod.rs                                  16
      release.rs                              31
  visitor/                                  1373  (6 files)
    mod.rs                                    23
    rewrite.rs                               368
    visit.rs                                 283
    visit_mut.rs                             273
    walk_expr.rs                             213
    walk_expr_mut.rs                         213
```

`axle_hir_exports`:

```
src/
  codec.rs                                   104
  defaults.rs                                 92
  lib.rs                                      50
  tests.rs                                   551  [test]
  lookup/                                    434  (3 files)
    mod.rs                                     7
    module_paths.rs                           74
    queries.rs                               353
  schema/                                    866  (6 files)
    class_export.rs                          225
    container.rs                             165
    exports.rs                               124
    function_export.rs                       228
    mod.rs                                    49
    type_ref.rs                               75
```

`axle_interval`:

```
src/
  lib.rs                                      56
  lattice/                                   444  (4 files)
    cell.rs                                   68
    endpoint.rs                              111
    interval.rs                              252
    mod.rs                                    13
  obligation/                                222  (3 files)
    arith_fit.rs                             147
    mod.rs                                    10
    trip.rs                                   65
  tests/                                    2175  (3 files)  [test]
    examples.rs                             1111
    mod.rs                                     4
    soundness.rs                            1060
  transfer/                                  706  (5 files)
    arithmetic.rs                            244
    bitwise.rs                               230
    convert.rs                               116
    mod.rs                                    12
    refinement.rs                            104
```

`axle_sema_kernel`:

```
src/
  bounds.rs                                  329
  claim.rs                                    91
  components.rs                               71
  error.rs                                   343
  lib.rs                                      97
  pass.rs                                     63
  provenance.rs                              148
  scope.rs                                   166
  annotation/                                583  (7 files)
    mod.rs                                    26
    refusal.rs                                80
    registry.rs                              104
    resolve.rs                               282
    spec.rs                                   54
    written.rs                                37
    resolve/                                   0  (1 files)
      tests.rs                               491  [test]
  bounds/                                    487  (5 files)
    facts.rs                                 350
    intervals.rs                              61
    tests.rs                                1390  [test]
    window.rs                                 76
    facts/                                     0  (1 files)
      tests.rs                               707  [test]
  dataflow/                                 3631  (24 files)
    conjunctive.rs                           136
    gfp.rs                                    93
    handler_entry.rs                         122
    last_inputs.rs                            53
    lattice.rs                               393
    loop_cycle.rs                             90
    loop_invariant.rs                        155
    loop_jumps.rs                            148
    mod.rs                                   371
    must_assigned.rs                          84
    tests.rs                                 730  [test]
    transitive.rs                            123
    forward/                                 473  (3 files)
      arrival.rs                             115
      mod.rs                                  15
      widened.rs                             343
    pending/                                 505  (3 files)
      mod.rs                                 407
      obligations.rs                          98
      tests.rs                               469  [test]
    worklist/                                885  (6 files)
      climb.rs                               146
      forward.rs                             248
      mod.rs                                  74
      sets.rs                                291
      spec.rs                                126
      tests.rs                               817  [test]
  graph/                                    2226  (14 files)
    cfg.rs                                   228
    dominators.rs                            322
    mod.rs                                    19
    structured.rs                            324
    build/                                   790  (6 files)
      builder.rs                             292
      built.rs                               174
      frontier.rs                            139
      mod.rs                                  63
      shape.rs                               122
      tests.rs                               791  [test]
    dominance/                               543  (4 files)
      frontier.rs                            116
      loops.rs                               292
      mod.rs                                  33
      post.rs                                102
  induction/                                 570  (4 files)
    mod.rs                                    28
    poly.rs                                  198
    recurrence.rs                            133
    span.rs                                  211
  pass/                                      764  (3 files)
    contract.rs                              242
    order.rs                                 290
    pipeline.rs                              232
  relational/                               2139  (19 files)
    access_fact.rs                            48
    coincident.rs                             38
    feasibility.rs                            36
    gated.rs                                 191
    graph.rs                                 188
    guarantee.rs                              30
    keys.rs                                  140
    mod.rs                                   335
    rows.rs                                   45
    soundness_tests.rs                      1082  [test]
    step.rs                                   91
    summary.rs                               189
    tests.rs                                 828  [test]
    windows.rs                               116
    zone.rs                                  389
    graph/                                   303  (4 files)
      layout.rs                              143
      row.rs                                  53
      tests.rs                               320  [test]
      walk.rs                                107
  vectorize/                                2327  (19 files)
    mask_tests.rs                            917  [test]
    mod.rs                                    76
    tests.rs                                1669  [test]
    legality/                                911  (6 files)
      check.rs                               295
      interleave.rs                           78
      loads.rs                               114
      mask.rs                                132
      mod.rs                                  14
      statements.rs                          278
    verdict/                                 621  (5 files)
      exact.rs                                71
      floor.rs                                33
      mod.rs                                  11
      plan.rs                                413
      refusal.rs                              93
    vocabulary/                              719  (5 files)
      access.rs                              122
      description.rs                         376
      lane.rs                                108
      mod.rs                                  11
      operators.rs                           102
```

`axle_codegen_kernel`:

```
src/
  builtins.rs                                167
  dense_map.rs                               114
  lib.rs                                      55
  scoped_cache.rs                            262
  unwind.rs                                  108
  tests/                                     607  (4 files)  [test]
    dense_and_scoped_edges.rs                 88
    mod.rs                                     6
    scoped_cache.rs                          309
    unwind.rs                                204
```

`axle_codegen_llvm_kernel`:

```
src/
  lib.rs                                     158
  annotate/                                 2139  (25 files)
    attr_plan.rs                             316
    attr_plan_validation.rs                  154
    mod.rs                                    29
    attributes/                             1009  (15 files)
      align.rs                               119
      alloc_kind.rs                           53
      call_site.rs                            88
      declare.rs                             227
      effects.rs                              72
      kind.rs                                124
      labels.rs                               23
      mod.rs                                  51
      tests.rs                                46  [test]
      value_range.rs                         117
      vector_variant.rs                      135
      tests/                                 688  (4 files)  [test]
        call_site.rs                         100
        function.rs                          354
        parameter.rs                         143
        vector_variant.rs                     91
    metadata/                                631  (7 files)
      distinct.rs                             88
      labels.rs                               10
      mod.rs                                  38
      node.rs                                148
      rewrite.rs                             100
      tests.rs                               129  [test]
      writer.rs                              247
  builder/                                  9055  (57 files)
    error.rs                                 100
    fn_builder.rs                            187
    mod.rs                                   127
    operand_guard.rs                          99
    position.rs                              143
    refusal.rs                                85
    sealed.rs                                 35
    blocks/                                  659  (6 files)
      block.rs                               101
      block_ops.rs                           170
      cond.rs                                 89
      mod.rs                                   7
      ops.rs                                 160
      phi_seal.rs                            132
    calls/                                   699  (5 files)
      call_args.rs                           343
      callable.rs                            136
      calls_emit.rs                           59
      mod.rs                                   6
      signature.rs                           155
    guards/                                  734  (4 files)
      assume_range.rs                        140
      bounds.rs                              390
      mod.rs                                   5
      window.rs                              199
    mem/                                    1699  (8 files)
      addr.rs                                120
      aligned.rs                              69
      atomics.rs                             249
      gep.rs                                 413
      memory.rs                              421
      mod.rs                                   9
      prefetch.rs                            210
      word.rs                                208
    operators/                              1870  (13 files)
      abi64.rs                               279
      aggregate.rs                            56
      arith.rs                               320
      bitwise.rs                              84
      casts.rs                               248
      compare.rs                             148
      deinterleave.rs                         66
      flags.rs                               229
      fp_flags.rs                            108
      horizontal.rs                          153
      mod.rs                                  15
      overflow.rs                             77
      vector.rs                               87
    types/                                  1217  (8 files)
      fat_ptr.rs                              59
      mod.rs                                   9
      repr.rs                                337
      repr_kinds.rs                          370
      sizes.rs                                79
      tagged.rs                               71
      type_family.rs                         219
      typed.rs                                73
    values/                                 1401  (6 files)
      consts.rs                              283
      downcast.rs                            260
      instruction.rs                         260
      mod.rs                                   8
      symbol.rs                              209
      value.rs                               381
  heap/                                       99  (2 files)
    checked_alloc.rs                          94
    mod.rs                                     5
  ir/                                        223  (3 files)
    context.rs                               115
    identity.rs                               77
    mod.rs                                    31
  machine/                                  1835  (13 files)
    cache.rs                                  63
    emit.rs                                  105
    features.rs                              228
    host.rs                                   93
    layout.rs                                 70
    lld.rs                                   197
    mod.rs                                    38
    module_target.rs                         117
    passes.rs                                155
    processors.rs                            310
    target.rs                                280
    target_cpu.rs                             79
    units.rs                                 100
  module/                                   1721  (9 files)
    globals.rs                               180
    intrinsics.rs                            179
    ir_module.rs                             449
    mod.rs                                    28
    redirect.rs                              190
    fold/                                    695  (4 files)
      link.rs                                288
      link_needed.rs                         234
      mod.rs                                   9
      native_ir.rs                           164
  regions/                                  1325  (12 files)
    counted_loop.rs                          160
    diamond.rs                               129
    fast_path.rs                             124
    loop_skeleton.rs                          64
    mod.rs                                    25
    synth_fn.rs                              105
    tag_routes.rs                             50
    tag_switch.rs                            155
    cond_branch/                             513  (4 files)
      guard.rs                               247
      guard_chain.rs                         104
      mod.rs                                  19
      two_way.rs                             143
  tests/                                   21073  (103 files)  [test]
    mod.rs                                    98
    annotate/                               3145  (15 files)
      attr_and_metadata_edges.rs             160
      attr_plan.rs                           386
      attr_plan_builders.rs                  120
      attr_plan_range.rs                     152
      distinct_md.rs                         150
      md_builder.rs                          289
      mod.rs                                   9
      annotation_doors/                     1879  (8 files)
        attribute_kinds.rs                    95
        cond_branch.rs                       202
        function_position.rs                 166
        md_builder.rs                        303
        mod.rs                               326
        one_armed_guards.rs                  326
        parameter_position.rs                129
        vector_variants.rs                   332
    builder/                               11979  (59 files)
      mod.rs                                  11
      blocks/                               1121  (5 files)
        block_shapes.rs                      151
        cond.rs                              213
        mod.rs                                 6
        phi.rs                               338
        terminators.rs                       413
      bounds_and_memory/                    1947  (11 files)
        blocks_and_terminators.rs            204
        bulk_memory.rs                       172
        guard_abort.rs                       289
        guard_skeleton.rs                    144
        in_bounds_evidence.rs                 81
        instructions.rs                      216
        mod.rs                               166
        signatures.rs                        233
        strings_and_null.rs                   74
        typed_addresses.rs                   249
        unaligned_access.rs                  119
      calls/                                 142  (2 files)
        call_args.rs                         139
        mod.rs                                 3
      carrier/                              1799  (8 files)
        builder_core.rs                      301
        emission_text.rs                     104
        instruction_of.rs                     80
        mod.rs                                 9
        operand_refusals.rs                  418
        ops_coverage.rs                      285
        ops_gaps.rs                          387
        position.rs                          215
      guards/                                601  (4 files)
        assume_range.rs                      256
        guard_split.rs                       179
        mod.rs                                 5
        window.rs                            161
      mem/                                  1491  (6 files)
        addr.rs                              182
        addr_guards.rs                       386
        atomics_coverage.rs                  210
        gep.rs                               353
        mod.rs                                 7
        proven_alignment.rs                  353
      operators/                            2312  (11 files)
        abi64.rs                             399
        arith_ops.rs                         300
        arith_widths.rs                      215
        casts.rs                             184
        folded_arithmetic.rs                 374
        fp_flags.rs                           91
        int_flags.rs                         148
        mod.rs                                12
        mulhi.rs                             130
        overflow.rs                          235
        vector.rs                            224
      repr_and_values/                      1767  (6 files)
        minted_constants.rs                  250
        mod.rs                               236
        representations.rs                   442
        type_family.rs                       185
        values.rs                            231
        word_access.rs                       423
      values/                                788  (5 files)
        consts_and_types.rs                  379
        downcasts.rs                         152
        fat_ptr.rs                           134
        mod.rs                                 6
        sizes.rs                             117
    heap/                                    244  (2 files)
      checked_alloc.rs                       241
      mod.rs                                   3
    ir/                                       86  (2 files)
      identity.rs                             83
      mod.rs                                   3
    machine/                                1134  (4 files)
      layout.rs                              418
      mod.rs                                   5
      passes.rs                              194
      target.rs                              517
    module/                                 1449  (6 files)
      global_name_collisions.rs              230
      globals.rs                             343
      ir_module.rs                           351
      link.rs                                300
      link_needed.rs                         218
      mod.rs                                   7
    regions/                                2938  (14 files)
      cond_branch.rs                         264
      cond_guard.rs                          209
      counted_loop.rs                        184
      diamond.rs                             309
      fast_path.rs                           364
      guard_chain.rs                          86
      loop_skeleton.rs                        88
      mod.rs                                  15
      null_guard.rs                          263
      refusal_changes_nothing.rs             186
      region_edges.rs                        387
      synth_fn.rs                            262
      tag_routes.rs                           59
      tag_switch.rs                          262
```
