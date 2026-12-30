# Conditional return summaries

**What.** The per-function summary `HirReturnBound { premise, result }` and how a call site uses it.

**Why.** An unconditional interval for a mixer is ⊤, so a caller's loop cannot carry the bound across the call without a premise the caller proves.

**How.** `hir_analyses/shared/return_summary.rs` derives each function's summary from its body and its callees' summaries, and `eval`'s `Call` arm checks the premise at every site.

| Field | Written by | Proves | Read by | If the proof fails |
|---|---|---|---|---|
| `HirProgram::fn_return_bounds` | `ReturnSummaries::publish`, from the `nonneg_params` tour loop | arguments inside `premise` give a return inside `result` | `CalleeSummaries` in `range` (`bounds/range/callees.rs`) | no entry, or an argument outside the premise: the call reads ⊤ |

```text
 body ──▶ modulus ladder: premises [0, C-1] (at most 3), then [0, +inf)
              │ interpret a clone under each premise
              ▼
          result ⊑ premise ? ── no ──▶ next premise, or no summary
              │ yes
              ▼
          unconditional probe (premise ⊤) wins when its result is contained
              ▼
          fn_return_bounds ──▶ eval of `s = mix(s, …)` at each call site
```

**`super::return_summary` publishes, per function, `HirReturnBound { premise, result }`**: what
the return value is proven to be **given** an interval its integer parameters stay within.
`eval`'s `Call` arm checks the premise against the intervals that site proved; one integer
argument outside it and the result is ⊤.

The result is also confined to the call's own integer type: an interval the type could not hold
would wrap on the way out, so it reads ⊤.

**Why conditional.** An unconditional interval for a mixer is ⊤ and says nothing.
`(s * 48271) % M` is non-negative only when `s` is (a signed `%` takes the dividend's sign), and
the product fits only when `s` has a ceiling. The premise carries both halves: the callee assumes
it, the caller proves it.

**What it unblocks is a cycle.** `s = mix(s, …)` in a caller's loop feeds the argument from the
callee's own return. With the `Call` read as ⊤, the local is unbounded from the second iteration
on, the join over the callee's call sites is never complete, and its parameter is seeded at no
number of tours.

## The join covers both return carriers

**A function returns through `HirStmtKind::Return(Some(e))` and through the body's tail in
`HirBlock::result`.** Lowering puts any trailing expression statement in the tail, because the
AST carries no "had a semicolon" flag. The tail is not a `HirStmt`, so a statement walk never
reaches it.

A producer walking statements joins over a **proper subset** of the returns while believing it
has them all. That is a false summary, not a weak one: `if (x < 0) { return 0; }` followed by a
tail `x + 3` publishes `[0, 0]`, and a caller indexing with the result drops a bounds check on an
out-of-bounds access.

So the set comes from `axle_hir::query::return_sites`, which both the recorder
(`interp::exec_function_body`) and the consumer ask, and a `debug_assert` in `interpret_function`
holds the two to the same list.

Guard: `return_summary_tail_ir` over `return_summary_tail_{covered,unproven}.axle`, whose halves
fail in opposite directions without it.

## Methods

**A class method is summarised like a free function** — a summary is keyed by the `FunctionId`
that runs — and read through the `(class, method)` slot a `Method` call names (`CalleeSummaries`,
built from `HirProgram::method_functions` because the interpreter holds the bodies mutably). It
is sound for three reasons:

| Reason | Why |
|---|---|
| dispatch on a class is static ([`../../typing/type-narrowing.md`](../../typing/type-narrowing.md)) | a slot is one body whatever the receiver's runtime class, and no override runs in its place; `(class, method)` is one `FunctionId` after monomorphisation, and a template body (`type_params`, `is_template_body`) is never summarised |
| a `TraitMethod` or `Indirect` callee selects its body at run time | `named_function` answers `None` and the call reads ⊤ |
| the receiver is no integer parameter | it takes part in neither the premise nor the derivation; a field it holds reads ⊤ in the body, so a result depending on one is not bounded and not published |

## Which summary is published

**An unconditional summary beats a conditional one, on containment only.** When the body proves a
result under premise ⊤ and that result lies inside what the modulus ladder proved, the summary is
published with premise ⊤. A `wrap` folding any integer into `[0, C-1]` has to answer for the
negative argument its caller holds, which the `[0, +inf)` premise of the ladder refuses.

The containment condition matters: a mixer `(s * a) % M` is `[0, M-1]` for a non-negative seed and
`[-(M-1), M-1]` for any, and replacing the first by the second would lose the sign a caller's
loop carries across its back edge.

**A parameter the body writes is not seeded.** A seed describes the parameter on entry, a `Param`
read answers it for the whole body, and the interpreter tracks writes of locals only. Source
code never re-binds a parameter (E0004): a body evolving one copies it, `var left = v;`, and the copy
is a local the interpreter tracks through every write. A pass may still write a parameter in the
HIR, so `collect_rewritten_params` drops every parameter the body assigns, updates or takes the
address of — in `interpret_function`, so the premise probe, the interprocedural seed and the
intraprocedural pass share it.

Guard: `optimize/param_copy_rewritten_return_keeps_trap.axle` (a copy stepped past the range the
caller proved) against
`param_read_only_return_needs_no_trap.axle`, and `remainder_method_index_needs_no_trap.axle`
against `remainder_method_unbounded_index_keeps_trap.axle`, through
`crates/6-tools/axle_cli/tests/integration/return_summary_ir.rs`.

Guard: the sema-level halves (same-named methods of two classes, recursion, the conditional
mixer) in `crates/2-sema/axle_sema/tests/pipeline/method_return_summary.rs`.

**The first summary.** `nonneg_params`' tour derives a summary even when it has no seed to apply
and no summary to consume; otherwise a program whose only interprocedural fact is a return bound
would never publish one.

**The premise candidates come from the body's own modulus ladder** — the rungs the widening
section uses — largest first, capped, with `[0, +inf)` last for a body with no modulus. Nothing
is published until the body **reproduces** the premise (`result ⊑ premise`): that
assume-guarantee step lets a caller's own loop fixpoint carry the bound across an iteration.
Recursion needs no special case: a callee with no summary yet reads ⊤, a cycle's return join is
therefore ⊤, and ⊤ is never published.

## Derived again only when a callee moved

**A summary depends on the body and on the summaries of the functions it calls by name, and on
nothing else.** `ReturnSummaries` derives each function under a `CalleeSummaries` restricted to
those callees (`CalleeSummaries::read_by`; `hir_analyses/shared/callee_lists.rs` names them, once
per run) and remembers the table it derived from. A later tour finding every named callee's summary unchanged skips the
function, since the answer would be the same.

Two facts hold this:

- the derivation interprets a throwaway clone of the body;
- the `Elided` stamps the re-interpretation of the real body writes are never read back for an
  interval.

A missed invalidation would cost precision, never soundness: each published summary is a true
premise-to-result claim on its own, and a looser one is not a false one.

---

## See also

- [`range.md`](range.md) — the interpreter whose `Call` arm reads these summaries
- [`sealed-tables.md`](sealed-tables.md) — the other read that goes beyond the local environment, for a table rather than a callee
- [`../../typing/type-narrowing.md`](../../typing/type-narrowing.md) — why dispatch on a class is static, which the Methods section depends on
