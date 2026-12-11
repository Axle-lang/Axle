# axle_sema_passes

**Layer L2** — everything semantic analysis does to a program once it is HIR.

Depends on `axle_common`, `axle_diagnostics`, `axle_hir_core`, `axle_hir`,
`axle_sema_facts`, `axle_sema_ownership`, `axle_sema_decisions`, `axle_sema_core`,
`axle_interval`, `axle_sema_kernel`. On no AST crate, and not on the lowering:
how the HIR was produced is not something a pass can ask.

---

## What it holds

| Module | Does | Takes |
|---|---|---|
| `hir_checks` | verifies, and refuses with an `E0xxx` | `&HirProgram` |
| `hir_passes` | rewrites the program in place | `&mut HirProgram` |
| `hir_analyses` | stamps the facts codegen reads | `&mut HirProgram` |
| `pass` | the Axle half of the kernel scheduler: facts, report, watches | |
| `pipeline` | the one ordered run of the four pass tables | |

## The door

A driver enters through `pipeline` and nowhere else:

```
RunRequest ──► config(&mut errors) ──► PipelineConfig
                                            │
HirProgram ──► ProgramRun { program, errors, request, config } .run()
                                            │
                                            ▼
                      stamped HirProgram, or the errors of a blocking check
```

`pipeline::report_if_invalid` reads the order of the four tables as one
sequence, before any of them runs.

## Tests

A pass is tested on hand-built HIR beside its code and on real source through
`axle_sema_testkit`, a dev-dependency that runs the whole front end. Both
kinds sit beside the module they hold, in a `tests.rs` or a `*_tests.rs`.
