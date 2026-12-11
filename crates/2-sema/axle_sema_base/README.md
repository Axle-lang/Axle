# axle_sema_base

**Layer L2** — the vocabulary both halves of semantic analysis speak.

Depends on `axle_ast`, `axle_common`, `axle_diagnostics`, `axle_hir`,
`axle_sema_kernel`. Never on a crate that lowers or rewrites a program: this
crate sits **below** them.

---

## What it holds

| Module | Holds | Read by |
|---|---|---|
| `error` | `SemanticError`, the `E0xxx` codes, the message factories | every sema crate |
| `assignability` | whether a value of one type enters a slot of another | the lowering and the passes |
| `int_eval` | the value of a literal integer expression, under an overflow policy | the lowering, `const_fold` |

## The membership rule

A thing belongs here when the lowering **and** a pass over the HIR both read
it, and it answers from the types or the expression alone. It walks no program
and keeps no state.

A fact derived from a whole program belongs to `axle_hir_facts`; a mechanism
with no Axle type in it belongs to `axle_sema_kernel`.
