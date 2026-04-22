# Axle Compiler — Test Sample Corpus

`.axle` source programs consumed by the integration test harnesses of
`axle_lexer`, `axle_parser`, `axle_sema`, `axle_codegen`, and `axle_cli`.

## Layout

```
tests/samples/
├── compile_pass/       Programs that must lex, parse, type-check, and lower to IR.
├── compile_fail/       Programs that must be rejected with a specific error code.
└── pending_features/   Programs that exercise features not yet implemented end-to-end.
```

### `compile_pass/`

Every file here is exercised by the full pipeline. Sub-directories group
by language area (`arrays/`, `control_flow/`, `imports/`, `integers/`,
`oop/`, `operators/`, `ownership/`, `strings/`, `structs/`,
`concurrency/`, `variables/`). Root-level files like `hello.axle`,
`variables.axle`, `return_value.axle`, `exit_code.axle` cover the basics.

### `compile_fail/`

Each file asserts that a specific diagnostic is produced. The test
harness verifies failure, and most rules in the audit (`AXLE_AUDIT_*`)
require that the *error code* stay stable across refactors — a sample
that used to emit `E0280` must keep emitting `E0280`.

### `pending_features/`

Kept as live documentation of features tracked but not yet fully
implemented (async/spawn, malloc/free, destructuring in for-of, type
checks `is`/`as`, local multi-file import resolution). These files are
skipped by sema/codegen tests but still lex + parse — they ensure the
surface syntax remains parseable while the backends catch up.

## Canonical syntax reminders

- Function: `fn name(p : Type) : ReturnType { ... }`
- Variable: `let x : i32 = 42;`  /  `const PI : f64 = 3.14159;`
- Control flow: `for (i in 0..n) { ... }`, `while (cond) { ... }`,
  `match x { 0 => ..., _ => ... }`
- Struct init: `Point { x: 10, y: 20 }` (classes use `new ClassName(...)`)
- Methods: `impl Person { fn new(...) { ... } }` (Rust-style) or inline
  in a `class` / `struct` body
- Exceptions: `fn foo() : T throws E`, `catch (E e) { ... }`

## Adding a new sample

1. Place it under the matching sub-directory of `compile_pass/` (or
   `compile_fail/` with a self-evident name and an inline comment
   documenting the expected error code).
2. Keep it minimal — one concept per file.
3. Use colon-separated type annotations (`x : i32`, not `x: i32`).
4. `cargo test --workspace` must stay green after the change.
