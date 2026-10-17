# Kernel restrictions

> **SPEC ONLY — NOT IMPLEMENTED.** No code in `crates/` provides this. Read it for intent; never cite it as shipped behaviour.

A `@gpu` fn must satisfy strict rules. Each restriction emits a dedicated diagnostic — codes **not allocated until implementation starts**, and drawn from the catalogue's next free block (the `E06xx` range is already occupied by generics / traits).

## Disallowed

- **Allocation** (`malloc<T>`, `new`, `arena_alloc`)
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
