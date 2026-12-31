# Sema pipeline: the sequence in full

**What.** Every step sema runs, in the order it runs them: stdlib synthesis, the pre-passes, the pre-check transforms, the blocking checks, the gates between them, machine lowering, the post-check transforms, the analyses, and the late trait checks.

**Why.** A reader who needs to know whether a fact is available at a given step, or which step may refuse a program, needs one list in execution order. The gates and the tables are read against it.

**How.** One diagram per stage, with the row labels as the pass ids that the pass tables declare. Each stage is in the order its table pins in a test; the gates between stages are drawn in [the gates](overview.md#the-gates).

## The sequence in full

```
┌────────────────────────────────────────────────────────────┐
│ 0. Stdlib synthesis (lower_all_crates)                     │
│    synthesize_prelude        (into shared `base` view;     │
│                               skips a name the program     │
│                               declares — see lowering/     │
│                               stdlib-class-synthesis.md)   │
│    synthesize_imports        (per crate, `use` graph)      │
│    synthesize_user_class_bases                             │
│    synth_declared_boxes, close_exception_hierarchy         │
├────────────────────────────────────────────────────────────┤
│ 1. Pre-passes (hir_builder/pre_passes/), per crate             │
│    preregister_ids          — reserve TypeId / FunctionId  │
│    preregister_signatures   — fn signatures, no bodies     │
│    preregister_field_layouts— flattened base-first field   │
│                               layout per user class        │
│    preregister_method_tables— name → overload table per    │
│                               class, so a call reaches a   │
│                               class declared further down  │
│    check_inheritance        — E0001 subclasses-Exception + │
│                               E0032, order-independent     │
│    preregister_inheritance  — every `extends Base : Trait` │
│                               clause onto its reserved slot│
│    define_enums             — variants, payloads and tags  │
│                               of every enum                │
│    (record_exports          — workspace only)              │
│    lower_declarations       — bodies → HIR                 │
│    freeze():                                               │
│      ctx.naming.ids.freeze()                               │
│      publish next_node_id high-water mark onto program     │
├────────────────────────────────────────────────────────────┤
│ 2. Pre-check transforms                                    │
│    (hir_passes::transforms_schedule::run_pre_check)        │
│    native_launch, machine_clone (what each spawn runs;     │
│      only when code is emitted)                            │
│    → lent_arguments (who releases what a coroutine         │
│      borrows; stamps only)                                 │
│    → site_constructor (the ctor each compiler-built        │
│      allocation site runs)                                 │
│    → returned_choice (one `return` per arm of a returned   │
│      `?:` or `match`, so each path is an exit)             │
│    → synth_destructors (field-freeing destructors:         │
│      fresh ids, after the freeze, before any check)        │
│    → bound_dispatch (a trait call with one body to run     │
│      is retargeted to that body)                           │
│    → param_keeps (what each function keeps of each         │
│      argument: HirParameter::body_keep; stamps only)       │
│    → object_sharing (which classes may have an instance    │
│      held by several owning places; stamps only)           │
│    → crate_symbols (workspace only: link_symbol, after     │
│      synth_destructors so a dependency's dtor is           │
│      crate-mangled too)                                    │
│    → param_passing (HirParameter::passing, lent `&place`)  │
│    → for_of_range_end (a range end read once, bound to a   │
│      `$for_range_end` local where it could change)         │
│    → const_fold                                            │
│    → peephole + abs_idiom + array_idioms                   │
│    → retention (stamps receiver_retention on each ctor)    │
│    → result_alias (stamps result_alias on every function)  │
│    → factory_inline                                        │
│    → ctor_inline                                           │
│    → returns_owned_string (string-return ownership)        │
│    → launched_parts (names what a launch reads a part of)  │
│    → escape_analyse (stamps AllocEscape on every alloc)    │
│    → escape_promote = escape::promote_stack_allocations    │
│      (which chains escape::promote_arena_allocations)      │
│    → upsert_idiom (fuse a container's lookup + insert on   │
│      one key into one probe — before the clone exists,     │
│      so it need not move)                                  │
│    → string_acquire (clone a container element's or an     │
│      exception message's string where its source           │
│      survives — before the hoist erases producer vs. name) │
│    → returns_owned_string_after_acquire (the same stamp,   │
│      read again over the copies string_acquire added)      │
│    → param_keeps_after_acquire (the param_keeps stamp of   │
│      each text, read again: a kept text is now a copy)     │
│    → materialize_temps (hoist owned-str temps)             │
├────────────────────────────────────────────────────────────┤
│ 2.5 reach, first verdict (reach::drop_unjudged)            │
│     drops, before the checks, the dependency bodies a      │
│     build does not judge (UnreachedBodies); a single-crate │
│     build judges its crate whole                           │
├────────────────────────────────────────────────────────────┤
│ 3. Blocking checks + interleaved transforms                │
│    (pipeline/checks_schedule.rs — 42 table     │
│     rows: 30 read-only checks, 11 mutating transforms and  │
│     one closing stamp, run in declared order by the kernel │
│     Pipeline)                                              │
│    ⟂ window_proof           — withdraw each bounded-slot   │
│                               store the intervals prove    │
│    window_contract::check   — E0820 (a store left)         │
│    ⟂ payload_binder_move::run — stamp a binder that owns   │
│                               the scrutinee payload slot   │
│    ownership::check         — E0281/E0501/E0502/E0504/     │
│                               E0505/E0506/E0513            │
│    flow::check              — E0001/E0008/E0009/E0010/     │
│                               E0013                        │
│    ⟂ own_arg_temps::run     — name an owned rvalue in      │
│                               argument position            │
│    ⟂ rebound_shared_params::run — bind a Shared<T> param   │
│                               the body stores into         │
│    ⟂ param_rc_convention::run — stamp Shared<T> param      │
│                                 refcount convention        │
│    ⟂ local_nullability::run — stamp whether a local can    │
│                               hold a null its type denies  │
│    ⟂ refcount_balance::run  — RefcountInc on alias         │
│    ⟂ shared_trait_call::run — one dispatcher per           │
│                               receiver trait and slot      │
│    ⟂ drop_insertion::run    — emit per-scope cleanup       │
│                               (RefcountDec / WeakDec /     │
│                               FreeArray / DropArray /      │
│                               StringFree / StackDtor /     │
│                               DropOwnedObject /            │
│                               DropTraitObject /            │
│                               DropEnumPayload)             │
│                               at every exit edge           │
│    ⟂ shared_trait_destroy::run — one release per trait     │
│    exception_check::check   — E0005 / E0014                │
│    ctor_field_init::check   — E0740 / E0777                │
│    return_type::check       — E0001                        │
│    ⟂ return_widening::run   — widen return exprs           │
│    range_check::check       — E0517 / E0518                │
│    double_await::check      — E0510                        │
│    launch_check::check      — E0729/E0769                  │
│    closeable_check::check   — E0511                        │
│    closure_capture::check   — E0734                        │
│    trait_edge_arity::check  — E0001 (trait clause arity)   │
│    trait_conformance::check — E0026 / E0029 / E0030        │
│    trait_qualified_members::check — E0801 / E0802          │
│    trait_redeclared_methods::check — E0803                 │
│    impl_target_shape::check — E0783 / E0784                │
│    impl_unsupported_call::check                            │
│    type_circuit::check      — E0001 (class/exception edge) │
│    enum_payload::check      — E0001 (unsupported payload)  │
│    nullable_repr::check     — E0001 (owning `T | null`)    │
│    shared_value_type::check — E0789 (`share` of a value)   │
│    extern_layout::check     — E0749 / E0750                │
│    catalogued_import::check — E0764                        │
│    bounded_foreign::check   — E0822                        │
│    unsupported_features::check  — E0700/E0701/E0705/       │
│                                   E0710-E0713              │
│    aggregate_equality::check — E0761                       │
│    carried_element_ops::check — E0804                      │
│    print_args::check        — E0775                        │
│    allocation_count::check  — E0762                        │
│    main_present::check      — E0001 (conditional)          │
│    ffi_string_ownership     — last row, a stamp:           │
│     HirLocal::owns_ffi_string, before machine lowering can   │
│     hide the `let x = <native call>` shape                 │
├────────────────────────────────────────────────────────────┤
│ 3.6 (second gate passed) string_array_release::run — a     │
│     local `string[]`'s release becomes a per-slot free     │
│     where the scope owns them all;                         │
│     then reach::drop_unemittable — a carried library body  │
│     codegen cannot lower becomes a declaration             │
├────────────────────────────────────────────────────────────┤
│ 4a. Machine lowering (machine_lowering, skipped with no code out) │
│     machine_lowering::run — every machine clone → its frame  │
│                           state machine; calls → CoroCreate│
├────────────────────────────────────────────────────────────┤
│ 4b. Post-check transforms (run_post_check)                 │
│    inline_trivial → self_tail_call → const_fold_cleanup    │
│    → peephole_cleanup → safe_field_narrow → div_guard      │
│    → gather_literal → gather_addresses                     │
│    → licm → cse                                            │
│    → dce → branch_outline → unzeroed_alloc                 │
│    → monotonic_break                                       │
│    → auto_vectorize → gather_prefetch → strength_reduce    │
│    → ptr_offset → slot_class                               │
├────────────────────────────────────────────────────────────┤
│ 4c. Final releases (ownership::final_exit::check),         │
│     only when code is emitted: reads back what each        │
│     finished body releases, refuses a second release       │
├────────────────────────────────────────────────────────────┤
│ 5. Analyses (hir_analyses::run_all over the                │
│    hir_analyses/schedule.rs table; row type in             │
│    schedule_row.rs), in this order                         │
│    error_numbering                                         │
│    may_throw · tail_call · call_effects · purity           │
│    termination · cold_fn · arena_usage · nofree · ctor_init│
│    zero_init                                               │
│    loop_shape · alloc_routing · loop_arena_scope           │
│    trip_count · loop_unroll · entry_buffer_counts          │
│    len_source                                              │
│    field_len · index_signedness                            │
│    scalar_signedness · range · bounds_dom                  │
│    bounds_redundancy · template_body · realloc_idiom       │
│    callee_writes                                           │
│    relational · accessor_shape · fault_lower               │
│    accessor_coalesce                                       │
│    narrowing_roundtrip                                     │
│    may_throw_post_fault · tail_call_post_fault             │
│    call_effects_post_fault                                 │
│    positive_range · loop_invariant_divisor                 │
│    main_signature · tail_expr · param_abi_attrs            │
│    param_ref_attrs · load_abi_attrs                        │
│    inline_decision · subclass_closure · trait_dispatch_rows│
│    thread_locality · trait_box_synth · trait_impl_closure  │
│    rtti_layout · field_inline · field_layout               │
│    shared_weak_usage · callee_writes_final                 │
│    loop_bounds_hoist                                       │
│    intrinsic_lowering · atomic_lowering · join_release     │
│    thread_result_release · abandoned_release               │
│    address_taken · call_convention · failure_record        │
│    return_pointer_claim · window_claims · nonneg_params    │
│    short_trip · unpredictable_branch                       │
│    array_count_check_downgrade · assume_utility            │
│    mersenne_modulo                                         │
│    access_bytes · field_receiver                           │
│    monitor_exclusion                                       │
│    hash_key_usage                                          │
├────────────────────────────────────────────────────────────┤
│ 6. Debug invariants (assert_invariants, debug builds only) │
│    program.assert_well_formed / assert_analyses_ran        │
│    / validate_references                                   │
├────────────────────────────────────────────────────────────┤
│ 7. Late trait checks (every build; they need               │
│    trait_dispatch_rows)                                    │
│    value_trait_use::check — E0605, and                     │
│    trait_field_gate::check — E0709; both gated on          │
│    entry_point required && !is_stdlib_module               │
│    trait_handle_dispatch::check — E0610, ungated           │
└────────────────────────────────────────────────────────────┘
```

## See also

- [`overview.md`](overview.md): the driver, the gates between the stages, and the pass tables.
- [`blocking-checks.md`](blocking-checks.md): the blocking stage in detail, row by row, with each `requires` edge.
- [`pre-passes.md`](pre-passes.md): the pre-passes that run before stage 2.
