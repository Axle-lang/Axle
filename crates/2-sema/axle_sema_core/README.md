# axle_sema_core

**Layer L2** — the vocabulary both halves of semantic analysis speak.

Depends on `axle_common`, `axle_diagnostics`, `axle_hir_core`, `axle_hir`, `axle_sema_kernel`, `axle_sema_ownership`.
Never on the AST, and never on a crate that lowers or rewrites a program: this
crate sits **below** them.

---

## What it holds

| Module | Holds | Read by |
|---|---|---|
| `error` | `SemanticError`, the `E0xxx` codes, the message factories | every sema crate |
| `assignability` | whether a value of one type enters a slot of another | the lowering and the passes |
| `int_eval` | the value of a literal integer expression, under an overflow policy | the lowering, `const_fold` |
| `options` | the choices a caller makes for a run: entry point, unreached bodies, optional passes, inlining | the lowering, the pass pipeline |
| `transform` | the names of the rewriting passes and the tier each claims | the public API, the pass tables |

## The membership rule

A thing belongs here when two of the crates above read it — the lowering, the
passes over the HIR, the driver — and it answers from the types or the
expression alone. It walks no program
and keeps no state.

A fact derived from a whole program belongs to `axle_sema_facts`; a mechanism
with no Axle type in it belongs to `axle_sema_kernel`.
