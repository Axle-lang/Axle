# Kernel restrictions

> **SPEC ONLY — NOT IMPLEMENTED.** No code in `crates/` provides this. Read it for intent; never cite it as shipped behaviour.

A `@gpu` fn must satisfy strict rules. Each restriction emits a dedicated diagnostic — codes **not allocated until implementation starts**, and drawn from the catalogue's next free block (the `E06xx` range is already occupied by generics / traits).

## Disallowed

- **Allocation** (`new T[n]`, `new`, `arena_alloc`)
- **String operations** (kernels operate on numeric / POD)
- **Virtual method calls**
- **Exceptions** (a `! E` throwing signature, `try` / `catch`, `throw`)
- **FFI** (`extern "C" fn`)
- **`defer`**
- **Capturing refs to host globals**
- **Recursion** (or bounded only)

## Allowed

- `if`, `while`, `for`, `return`, `break`, `continue`
- Arithmetic, comparison, bitwise on primitives
- Reading / writing to `ptr<T>` parameters
- Calling other `@gpu` fns (same-target)

## Why

| Restriction | Reason |
|---|---|
| No alloc | No reliable cross-vendor generic GPU heap |
| No strings | No trivial cross device/host string ABI |
| No virtual dispatch | No cross-device vtable |
| No exceptions | No device-side stack unwinding |
| No FFI | No device-accessible host libs |
| No defer | Implies cleanup chain → transient alloc |
| No host globals | Would require device copy + sync, out of the first phase |
| No recursion | GPU stack is tiny (~16 KB) |

## Sema implementation

Each restriction is a `HirVisit` check walking the `@gpu` fn body, emitting `SemanticError::*` with span. Not a codegen-side check (codegen errors without context are incomprehensible).

## See also

- [`annotation.md`](annotation.md)
- [`phases.md`](phases.md)
- [`../errors/catalogue.md`](../errors/catalogue.md) — the E0xxx code table (no GPU codes allocated)

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Every restriction listed above | not built; no sema rule enforces any of them | a `HirVisit` check per restriction in sema, each with its own `SemanticError` |
| Diagnostic codes for the restrictions | not allocated; the catalogue's free block is not yet reserved (the generics and traits block is `E0601`–`E0610`) | the catalogue entry, minted when the implementation starts |
| The recursion restriction | not enforced. The direct-call cycle set already exists for the inliner (`recursive_functions`, `hir_analyses/shared/call_graph.rs`) and could back the rule | a `@gpu` check in sema that reads that set |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| Disallowed: `arena_alloc` as a surface allocation form | No user spelling: the parser has `new` only, and `ArenaAllocate` is minted by escape promotion, documented as compiler-inserted | wrong | `crates/1-frontend/axle_parser/src/expressions/alloc.rs` fn `parse_new`; `crates/2-sema/axle_sema/src/hir_builder/expr/mem/allocation.rs` fn `arena_allocate` |
| Allocation restriction checked on source forms (`new T[n]`, `new`, `arena_alloc`) | Allocations with no `new` exist: `ArrayConcat` (spread, `+`, `.concat`) builds a heap `T[]`, and a capturing closure builds a heap or stack environment. A check on `new` forms alone misses them | missing | `crates/3-codegen/axle_codegen/src/hir_codegen/aggregates/array/concat.rs` module `concat`; `crates/3-codegen/axle_codegen/src/hir_codegen/closures/create.rs` fn `lower_closure` |
| Reason for "no host globals": it "would require device copy + sync" | A top-level `let` / `const` global is a folded compile-time constant read inline at each use, with no storage and no address, so a kernel cannot reference host global memory at all | wrong | `crates/3-codegen/axle_codegen/src/hir_codegen/expr/leaves/globals.rs` module `globals` |
| Allowed: "Reading / writing to `ptr<T>` parameters" | Every deref, index and `ptr` cast is refused outside an `unsafe` block (E0707), so a kernel body must be wrapped in `unsafe` or the gate must be relaxed for `@gpu`; the page does not say which | missing | `crates/2-sema/axle_sema/src/hir_builder/expr/access_grp/pointer_ops.rs` fn `dereference` |
| Reason for "no virtual dispatch": "no cross-device vtable" | Trait calls are a `__type_id` switch over `trait_dispatch_rows`, not a vtable; `bound_dispatch` also rewrites many `TraitMethod` calls to direct calls, so a restriction check must say which side of that pass it reads | wrong | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/traits/trait_dispatch.rs` module `trait_dispatch`; `crates/2-sema/axle_sema/src/hir_passes/dispatch/shared_trait_call.rs` |
