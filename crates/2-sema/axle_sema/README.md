# axle_sema

`&axle_ast::Program` → [`axle_hir::HirProgram`](../../0-base/axle_hir/) plus a
diagnostic list. This is the crate that **decides**; everything downstream
transcribes.

## The six stages

```
1. Stdlib synth          preregister the builtin classes (String, List, Future, …)
2. Pre-passes            preregister ids and signatures, lower declarations, freeze
3. Pre-check transforms  const_fold, peephole, array idioms, factory and constructor inlining, escape → stack promotion
4. Blocking checks       ownership, exception and return flow, ranges, unsupported gates
5. Post-check transforms inline_trivial, self-tail-call, licm, cse, dce, monotonic_break, branch_outline, auto_vectorize
6. Analyses              effects (may_throw, purity), tail-call and inline, shape
```

The ordering is not incidental and its rationale is a page of its own:
[`docs/internal/sema/pipeline/overview.md`](../../../docs/internal/sema/pipeline/overview.md).
Two properties of it are worth knowing before touching anything: a **pre-check**
transform may never produce HIR that a later check would reject, and a
**post-check** transform may never introduce a diagnostic. Break either and a
program's acceptance starts depending on the optimisation level.

## What is here

**`hir_builder/`** is stage 1–2: the AST walk that resolves names, resolves
types, and lowers declarations, statements and expressions into HIR nodes. It
carries the scope environment, the id tables and their freeze, compile-time
integer evaluation, builtin-class synthesis, bounds inference and
nullable-narrowing.

**`hir_passes/` and `hir_checks/`** are stages 3–5: the rewrites and the gates.
**`hir_analyses/`** is stage 6 — the stamping passes, and the reason the whole
crate exists. Every field they write on a node is a question codegen will not
have to ask (CONV-001).

**`pass/`** is the Axle half of the scheduler. The kernel
([`axle_sema_kernel`](../axle_sema_kernel/)) owns the mechanism — declared
order, `requires` / `provides` / `forbids`, tier validation, timing, the
fixpoint budget — and this side supplies what the kernel cannot know: the facts,
the report, and the watches. A pass is a **row of that table**, never a
statement in a driver; `check_pass_is_scheduled.sh` holds the difference.

Below them, in [`axle_sema_base`](../axle_sema_base/): `assignability` for
coercion and numeric promotion, `error` with its `msg/` factories, and
`int_eval`. The HIR printer and `pretty_type` are `axle_hir::pretty`.

## Invariants

- **No panics.** Every failure is a `SemanticError` carrying a span and a hint
  (CONV-020…024).
- **Messages live in `error/msg/`.** A `format!` at a diagnostic site is a copy
  that has to be found again when the wording changes (CONV-008).
- `analyze` is pure: the same input yields the same HIR and the same diagnostic
  set, which is what makes the sample corpus a contract rather than a sample.
- A pass declares its tier, and `Optimise` means it can be left out with no
  change to any diagnostic **and** no change to observable behaviour (CONV-037).
  Two guards hold that claim, because getting it wrong the other way is a `-O0`
  that miscompiles.

## Tests

```bash
cargo test -p axle_sema
```

Fixtures are [`tests/samples/`](../../../tests/samples/) — `compile_pass` and
`compile_fail`, with at least one failing fixture per E-code. Those, plus the
cross-pass invariants in `tests/invariants.rs`, are the end-to-end language
contract: a change that flips one is a change to the language (CONV-034).

## See also

- [`docs/internal/sema/analyses/lowering-stamps.md`](../../../docs/internal/sema/analyses/lowering-stamps.md) — what is already stamped, before adding a field
- [`docs/internal/errors/catalogue.md`](../../../docs/internal/errors/catalogue.md) — the E-code reference
