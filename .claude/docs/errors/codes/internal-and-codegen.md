# Internal invariants and codegen errors

Diagnostics that report a compiler bug rather than a user error, and the `CodegenError` surface.

## Internal invariants (E0001)

When a compiler stage observes state an earlier pass should have prepared, it surfaces a **compiler-bug** diagnostic through the normal channel (all under the generic **E0001** code) rather than aborting the process — so a tooling change that skips a pass shows up as a real error. These are *not* user-programming errors; each ends with "this is a compiler bug — please report it" (or, for the stdlib-metadata family, "rebuild the stdlib"). They live in `error::msg::internal`:

| Factory | Surfaced when |
|---|---|
| `pre_pass_missing` | a declaration a pre-registration pass should have registered is absent |
| `field_layouts_missing` / `cleanup_local_type_missing` | a type / local table fell out of sync with a later pass |
| `drop_insertion_scope_imbalance` / `pass_schedule_invalid` | per-block push/pop or pass-order discipline drifted |
| `lowering_invariant_broken` | a lowering pass met input an earlier stage should have shaped — the message names the pass and the broken shape (async lowering's frame and state-machine drifts) |
| `stdlib_metadata_unknown_type` / `stdlib_metadata_missing` / `stdlib_metadata_id_drift` / `stdlib_metadata_class_cycle` | the compiled `stdlib_meta.bin` is out of sync with the running compiler (a carried body's type, string-literal, function or method-slot id has no user-program counterpart / injected metadata), or describes a class hierarchy that cycles through `extends` or through a field typed as its own class |
| `instantiation_shape_invalid` / `generic_method_clone_failed` / `builtin_generic_wrapper_desync` | a generic-instantiation invariant broke |
| `inferred_leaked_into_hir` / `pointer_peel_failed` / `invalid_compound_operator` / `vector_literal_construct_as_method` | a residual node reached a stage that a prior pass should have resolved / rejected |

One genuinely user-facing shape gate also rides E0001 rather than a dedicated slot: **`or_pattern_binding`** (`error::msg::flow`) — a binding inside an or-pattern branch (`Some(x) | None`) leaves the local uninitialised on the non-matching branches, so it is rejected with a "split the binding into its own arm" hint.

## Codegen errors

Codegen does not allocate `Exxxx` slots. It emits typed `CodegenError` variants:

| Variant | Trigger |
|---|---|
| `LlvmError { message }` | LLVM's own refusal, carried across the kernel boundary as `IrError::Builder(message)` |
| `EmitError { message }` | Module emission failure — the kernel's `machine::verify_and_write` door, bitcode serialisation, the link |
| `Unsupported { feature }` | HIR variant accepted by sema but not yet lowered (the corresponding sema rejection is the `E07xx` family above) |
| `Internal { message }` | Invariant violation — sema bug that slipped through, or a contract breach between codegen helpers |
| `RuntimeLibNotFound { lib_name, searched }` | `libaxle_runtime.a` / `libaxle_stdlib.a` missing from the search path |

Message templates live in `axle_codegen::error::msg::*` (one submodule per topic: `layout`, `runtime`, `cast`, `builtin`, `exception`, `linker`, `invariants`, `gate_violations`). The `*_LEAKED_PAST_SEMA` markers in `invariants.rs` cover the codegen-side counterpart of each `E07xx` sema rejection — if a sema-clean compilation triggers one, sema regressed. `invariants.rs` also carries `ir_shape_violation`, the wrapper for an `axle_codegen_kernel` IR-assembly refusal (`IrError::Shape`) surfaced as `Internal`; `IrError::IllegalArgument` reaches the same wrapper, because both are a compiler fault the user can do nothing about and the message carries the argument so the report names the call site's mistake rather than the IR it would have produced.

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`types-and-members.md`](types-and-members.md) — Types, members, and declarations
- [`ownership-and-bounds.md`](ownership-and-bounds.md) — Ownership, bounds, and iteration
- [`unimplemented.md`](unimplemented.md) — Unimplemented language features and the unsafe gate
- [`closures-and-arrays.md`](closures-and-arrays.md) — Closures, array spread, and join
- [`concurrency.md`](concurrency.md) — Concurrency — dispatch, verbs, and async gates
- [`simd.md`](simd.md) — SIMD — vector method dispatch and loop hints
