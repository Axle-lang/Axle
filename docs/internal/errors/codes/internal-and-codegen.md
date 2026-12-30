# Internal invariants and codegen errors

**What this page covers.** The diagnostics that report a compiler bug rather than
a user error: the sema factories that share the generic `E0001` code, and the
`CodegenError` enum, which has no codes at all.

A user program can reach none of the messages on this page by writing wrong
code. Each one means that an earlier stage left a state it promised not to leave,
or that the compiled standard library does not match the compiler that loads it.

## Internal invariants (E0001)

When a compiler stage observes state an earlier pass should have prepared, it
surfaces a **compiler-bug** diagnostic through the normal channel rather than
aborting the process. Every factory is minted with the generic **E0001** code, so a
tooling change that skips a pass shows up as an ordinary error.

```text
earlier pass skips its work ──▶ a later pass reads the missing fact
                                   │
                                   ▼
             error::msg::internal::<factory>  = E0001
             "this is a compiler bug — please report it"
             (or, for the stdlib family: "rebuild the stdlib")
```

These are *not* user-programming errors. The factories live in `axle_sema_core`,
`crates/2-sema/axle_sema_core/src/error/msg/internal.rs`:

| Factory | Surfaced when |
|---|---|
| `pre_pass_missing` | a declaration a pre-registration pass should have registered is absent |
| `cleanup_local_type_missing` | a type or local table fell out of sync with a later pass |
| `drop_insertion_scope_imbalance` / `drop_insertion_without_escape_verdict` / `pass_schedule_invalid` | per-block push/pop discipline, or pass-order discipline (drop insertion ran before escape analysis, or a schedule failed its `requires` validation), drifted |
| `callee_returns_refinement_lost` | the call verdict `drop_insertion` re-solves with the taken-element refinement lost a hand-over the early table (read by `synth_destructors`, `object_sharing`, `result_alias`) proved |
| `allocation_without_release_verdict` / `store_without_release_verdict` | `drop_insertion` left an allocation or a store with no release verdict |
| `value_released_twice` | the finished body releases a value every path to that point released already: a pass copied or moved a release after `drop_insertion` filed it ([the walk](../../sema/ownership-engine.md#the-walk-that-feeds-it)) |
| `constructor_field_release_not_named` | a raising constructor releases a field its raising-path owner does not name |
| `enum_teardown_not_sole` / `enum_teardown_missing` | the field plan and a destructor disagree on the sole holder of an enum payload |
| `ownership_loop_unsettled` | an ownership loop walk (`flow`, `place_aliases` or the closeable check) did not settle within its argued `TurnBound`: the loop's state was still changing after more turns than its body and lattice allow, so the walk refuses instead of accepting a use of a moved or released binding on a truncated ascent |
| `retention_unconverged` | the constructor retention solve does not converge; every verdict only climbs, so a refusal means the kernel lost that property |
| `inheritance_clause_refused` | a class or exception clause finds its reserved slot is neither a class nor an exception: pre-registration and the clause pass disagree |
| `reached_body_already_dropped` | a body the reach pruning dropped is reached by a call minted after pruning |
| `drop_insertion_unreleased_storage` | a body acquires storage that no exit releases and no producer handed to another owner; `AXLE_OWNERSHIP_AUDIT` names the allocations |
| `handle_store_not_cleared` | a store of a launch handle was not followed by the statement clearing it, so the exit cancel would abandon a task its new holder still awaits |
| `suspension_graph_unbuildable` | the call graph the frame-suspension fact is derived from could not be built, so no frame form can be told (see [`spawn-backing.md`](../../concurrency/spawn-backing.md#step-1-the-frame-form)) |
| `lowering_invariant_broken` | a lowering pass met input an earlier stage should have shaped; the message names the pass and the broken shape (machine lowering's frame and state-machine drifts) |
| `stdlib_metadata_unknown_type` / `stdlib_metadata_id_drift` / `stdlib_metadata_class_cycle` | the compiled `stdlib_meta.bin` is out of sync with the running compiler: a carried body's type, string-literal, function or method-slot id has no user-program counterpart, or the class hierarchy cycles through `extends` or through a field typed as its own class |
| `stdlib_metadata_cross_class_method_slot` / `stdlib_metadata_parent_layout_unfinished` | a carried generic body calls a method on another class whose slot table the remapper is not handed, or a class inherits a parent whose layout is not finished when it is reached |
| `instantiation_shape_invalid` / `instance_name_not_registered` / `generic_method_clone_failed` / `builtin_generic_wrapper_desync` | a generic-instantiation invariant broke: a template produced a shape that reduces to no class, an instance was not registered for the crate being lowered, a method clone failed, or the wrapper list and its resolver disagree |
| `inferred_leaked_into_hir` / `invalid_compound_operator` / `vector_op_has_no_method_form` | a residual node reached a stage that a prior pass should have resolved or rejected |

One user-facing shape gate also rides E0001 rather than a dedicated slot:
**`or_pattern_binding`** (`error::msg::flow`). A binding inside an or-pattern
branch (`Some(x) | None`) leaves the local uninitialised on the non-matching
branches, so it is rejected with a "split the binding into its own arm" hint.

## Codegen errors

Codegen does not allocate `Exxxx` slots. It emits typed `CodegenError` variants,
declared in `crates/3-codegen/axle_codegen_lowering/src/error/codegen_error.rs`:

| Variant | Trigger |
|---|---|
| `LlvmError { message }` | LLVM's own refusal. The kernel's `IrError::Builder(message)` maps here. |
| `EmitError { message }` | Module emission failure: the kernel's `machine::verify_and_write` door, bitcode serialisation |
| `Unsupported { feature }` | HIR variant accepted by sema but not yet lowered (the corresponding sema rejection is in the `E07xx` family, see [`unimplemented.md`](unimplemented.md)) |
| `Internal { message }` | Invariant violation: a sema bug that slipped through, or a contract breach between codegen helpers. The kernel's `IrError::Shape` and `IrError::IllegalArgument` map here too (`From<IrError>`). |
| `Link(LinkError)` | the link step's own error, declared in `crates/3-codegen/axle_link/src/error/mod.rs` and carried whole. Its three variants follow. |
| `LinkError::Failed { message }` | the linker could not be run, or refused the link line |
| `LinkError::RuntimeLibNotFound { lib_name, searched }` | one of the four staticlibs a binary links (`axle_link::lib_lookup`'s `ARCHIVES` table) is missing from every searched location; detected before the module is produced, with the tried paths and `AXLE_LIB_DIR` named |
| `LinkError::SystemLibsNotFound { missing, searched }` | the Windows system libraries an image links are absent; the message names the two ways out (Visual Studio Build Tools, or `AXLE_SYSROOT`) |

None of the variants carries a span or a hint: `CodegenError::span()` and `hint()` always answer `None`, and the printers fall back to a header-only report.

### How a kernel refusal reaches the user

```text
axle_codegen_llvm_kernel  IrError::Builder(msg)       ──▶ CodegenError::LlvmError
                     IrError::Shape{.., None}    ──▶ CodegenError::Internal  (ir_shape_violation)
                     IrError::Shape{.., Some(d)} ──▶ CodegenError::Internal  (ir_shape_violation_detailed)
                     IrError::IllegalArgument    ──▶ CodegenError::Internal  (ir_shape_violation_detailed)
```

### Message templates

Message templates live in `axle_codegen_lowering::error::msg::*`, one submodule per topic:
`layout`, `runtime`, `cast`, `builtin`, `exception`, `linker`, `invariants`,
`gate_violations`.

- The `*_LEAKED_PAST_SEMA` markers are the codegen-side counterpart of each `E07xx`
  sema rejection. The markers for the unsupported-feature gates sit in
  `error/msg/gate_violations.rs`. If a sema-clean compilation triggers one, sema
  regressed.
- `ir_shape_violation` lives in `error/msg/invariants/hir_contract.rs`. It is the
  wrapper for an `axle_codegen_llvm_kernel` IR-assembly refusal, surfaced as `Internal`.
- `IrError::IllegalArgument`, and a `Shape` refusal that carries a detail, reach
  the detailed form, so the message carries the argument. The report then names
  the call site's mistake rather than the IR it would have produced.

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`types-and-members.md`](types-and-members.md) — Types, members, and declarations
- [`ownership-and-bounds.md`](ownership-and-bounds.md) — Ownership, bounds, and iteration
- [`unimplemented.md`](unimplemented.md) — Unimplemented language features and the unsafe gate
- [`closures-and-arrays.md`](closures-and-arrays.md) — Closures, array spread, and join
- [`concurrency.md`](concurrency.md) — Concurrency — dispatch, verbs, and what a task may borrow
- [`simd.md`](simd.md) — SIMD — vector method dispatch and loop hints

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `compile_fail` fixtures for the E0001 internal factories | None: a user program cannot reach them, so no sample can hold them. Their guard is the unit tests of each factory's trigger. | A regression test in the stage that raises the factory, not a sample. |
| `Unsupported { feature }` for a construct sema has not yet gated | Not an error code. It is reported as a codegen error, with no span. | A sema gate that rejects the shape with an `E07xx` code first. |
