# axle_sema

`&axle_ast::program::Program` → [`axle_hir::program::HirProgram`](/crates/0-base/axle_hir/) plus a
diagnostic list. This is the door every caller of semantic analysis takes — the
CLI, the editor server, the stdlib build — and the driver behind it. Sema
**decides**; everything downstream transcribes.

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
[`docs/internal/sema/pipeline/overview.md`](/docs/internal/sema/pipeline/overview.md).
Two properties of it are worth knowing before touching anything: a **pre-check**
transform may never produce HIR that a later check would reject, and a
**post-check** transform may never introduce a diagnostic. Break either and a
program's acceptance starts depending on the optimisation level.

## What is here

**`api.rs`** is the public surface: `AnalyzeOptions`, `CrateInput` and the
three entry points. It splits the caller's options into what lowering reads and
what the passes are asked, so neither half sees the other's knobs.

**`driver/`** owns one ordering and one gate: lower, then run the passes on a
program lowering left clean.

Stages 1–2 are a crate of their own,
[`axle_sema_lowering`](/crates/2-sema/axle_sema_lowering/): the AST walk that resolves
names and types and lowers declarations, statements and expressions into typed
HIR, entered through its `lowering` module. It is the only crate of sema that
walks the AST: this one receives the tree and hands it on.

Stages 3–6 are a crate of their own too,
[`axle_sema_passes`](/crates/2-sema/axle_sema_passes/): the rewrites, the gates and the
stamping passes, entered through its `pipeline` module. Every field an analysis
writes on a node is a question codegen will not have to ask (CONV-001). A pass
is a **row of a table** there, never a statement in a driver;
`check_pass_is_scheduled.sh` holds the difference.

Below both, in [`axle_sema_core`](/crates/2-sema/axle_sema_core/): `assignability` for
coercion and numeric promotion, `error` with its `msg/` factories, `int_eval`,
and the names a caller configures a run with. The HIR printer and `pretty_type`
are `axle_hir::pretty`.

**`tests/`** holds the tests that run a source through the whole pipeline; the
harness they share is `axle_sema_testkit`.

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

Fixtures are [`tests/samples/`](/tests/samples) — `compile_pass` and
`compile_fail`, with at least one failing fixture per E-code. Those, plus the
cross-pass invariants in `tests/invariants.rs`, are the end-to-end language
contract: a change that flips one is a change to the language (CONV-034).

## See also

- [`docs/internal/sema/analyses/lowering-stamps.md`](/docs/internal/sema/analyses/lowering-stamps.md) — what is already stamped, before adding a field
- [`docs/internal/errors/catalogue.md`](/docs/internal/errors/catalogue.md) — the E-code reference
