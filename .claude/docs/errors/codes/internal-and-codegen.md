# Internal invariants and codegen errors

Diagnostics that report a compiler bug rather than a user error, and the `CodegenError` surface.

A user program can reach none of the messages on this page by writing wrong
code. Each one means that an earlier stage left a state it promised not to leave,
or that the compiled standard library no longer matches the compiler that loads it.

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

These are *not* user-programming errors. The factories live in the sema crate,
`crates/2-sema/axle_sema/src/error/msg/internal.rs`:

| Factory | Surfaced when |
|---|---|
| `pre_pass_missing` | a declaration a pre-registration pass should have registered is absent |
| `field_layouts_missing` / `cleanup_local_type_missing` | a type or local table fell out of sync with a later pass |
| `drop_insertion_scope_imbalance` / `pass_schedule_invalid` | per-block push/pop discipline or pass-order discipline drifted |
| `lowering_invariant_broken` | a lowering pass met input an earlier stage should have shaped; the message names the pass and the broken shape (async lowering's frame and state-machine drifts) |
| `stdlib_metadata_unknown_type` / `stdlib_metadata_missing` / `stdlib_metadata_id_drift` / `stdlib_metadata_class_cycle` | the compiled `stdlib_meta.bin` is out of sync with the running compiler: a carried body's type, string-literal, function or method-slot id has no user-program counterpart, or the class hierarchy cycles through `extends` or through a field typed as its own class |
| `instantiation_shape_invalid` / `generic_method_clone_failed` / `builtin_generic_wrapper_desync` | a generic-instantiation invariant broke |
| `inferred_leaked_into_hir` / `pointer_peel_failed` / `invalid_compound_operator` / `vector_op_has_no_method_form` | a residual node reached a stage that a prior pass should have resolved or rejected |

One user-facing shape gate also rides E0001 rather than a dedicated slot:
**`or_pattern_binding`** (`error::msg::flow`). A binding inside an or-pattern
branch (`Some(x) | None`) leaves the local uninitialised on the non-matching
branches, so it is rejected with a "split the binding into its own arm" hint.

## Codegen errors

Codegen does not allocate `Exxxx` slots. It emits typed `CodegenError` variants,
declared in `crates/3-codegen/axle_codegen/src/error/mod.rs`:

| Variant | Trigger |
|---|---|
| `LlvmError { message }` | LLVM's own refusal. The kernel's `IrError::Builder(message)` maps here. |
| `EmitError { message }` | Module emission failure: the kernel's `machine::verify_and_write` door, bitcode serialisation, the link |
| `Unsupported { feature }` | HIR variant accepted by sema but not yet lowered (the corresponding sema rejection is in the `E07xx` family, see [`unimplemented.md`](unimplemented.md)) |
| `Internal { message }` | Invariant violation: a sema bug that slipped through, or a contract breach between codegen helpers. The kernel's `IrError::Shape` and `IrError::IllegalArgument` map here too (`From<IrError>`). |
| `RuntimeLibNotFound { lib_name, searched }` | `libaxle_runtime.a` or `libaxle_stdlib.a` is missing from the search path |

### How a kernel refusal reaches the user

```text
axle_codegen_kernel  IrError::Builder(msg)   ──▶ CodegenError::LlvmError
                     IrError::Shape{..}      ──▶ CodegenError::Internal  (ir_shape_violation)
                     IrError::IllegalArgument──▶ CodegenError::Internal  (ir_shape_violation_detailed)
```

### Message templates

Message templates live in `axle_codegen::error::msg::*`, one submodule per topic:
`layout`, `runtime`, `cast`, `builtin`, `exception`, `linker`, `invariants`,
`gate_violations`.

- The `*_LEAKED_PAST_SEMA` markers are the codegen-side counterpart of each `E07xx`
  sema rejection. The markers for the unsupported-feature gates sit in
  `error/msg/gate_violations.rs`. If a sema-clean compilation triggers one, sema
  regressed.
- `ir_shape_violation` lives in `error/msg/invariants/hir_contract.rs`. It is the
  wrapper for an `axle_codegen_kernel` IR-assembly refusal, surfaced as `Internal`.
- `IrError::IllegalArgument` reaches the same family, so the message carries the
  argument. The report then names the call site's mistake rather than the IR it
  would have produced.

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`types-and-members.md`](types-and-members.md) — Types, members, and declarations
- [`ownership-and-bounds.md`](ownership-and-bounds.md) — Ownership, bounds, and iteration
- [`unimplemented.md`](unimplemented.md) — Unimplemented language features and the unsafe gate
- [`closures-and-arrays.md`](closures-and-arrays.md) — Closures, array spread, and join
- [`concurrency.md`](concurrency.md) — Concurrency — dispatch, verbs, and async gates
- [`simd.md`](simd.md) — SIMD — vector method dispatch and loop hints

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `compile_fail` fixtures for the E0001 internal factories | None: a user program cannot reach them, so no sample can hold them. Their guard is the unit tests of each factory's trigger. | A regression test in the stage that raises the factory, not a sample. |
| `Unsupported { feature }` for a construct sema has not yet gated | Not an error code. It is reported as a codegen error, with no span. | A sema gate that rejects the shape with an `E07xx` code first. |
