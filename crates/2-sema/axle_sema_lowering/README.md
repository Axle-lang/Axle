# axle_sema_lowering

**Layer L2** — the elaboration: an AST becomes a typed, resolved `HirProgram`.

Depends on `axle_ast`, `axle_common`, `axle_diagnostics`, `axle_hir_core`,
`axle_hir`, `axle_hir_exports`, `axle_sema_facts`, `axle_sema_core`, `axle_interval`, `axle_sema_kernel`. Not on the passes: what
runs on the HIR afterwards is not something lowering can ask.

It is the one crate of semantic analysis that reads the AST.

---

## What it holds

| Module | Does |
|---|---|
| `hir_builder` | resolves names and types, types every expression, selects overloads, instantiates generics and stdlib classes, places the coercions, refuses what is not well typed |
| `lowering` | the one ordered run over the crates of a build, and what a crate leaves its dependents |

`hir_builder` is private to the crate. Its design is
[`docs/internal/sema/lowering/`](/docs/internal/sema/lowering/ast-to-hir-contract.md).

## The door

A driver enters through `lowering` and nowhere else:

```
LoweringOptions ──► vet_and_select(ast) ──► the declarations this target selects,
       │                                    or the refusals of an unknown `@name`
       ▼
Lowering::of_program(ast, options, stdlib)
Lowering::of_workspace(crates, options, stdlib)
       │
       ▼
    .run(profiler) ──► Lowered { program, errors }
```

The program comes back with its name tables frozen and its node-id watermark
published, so a pass that mints an id continues from the same counter.

`lowering::declared_bindings` is the one question answered without lowering:
what a source's functions declare about how they bind (`@wait`, `@link`), read
off the AST alone for the stdlib build.

## Tests

Lowering rules are tested beside their code, on a hand-built context and on
real source through `axle_sema_testkit`, a dev-dependency that runs the whole
front end.
