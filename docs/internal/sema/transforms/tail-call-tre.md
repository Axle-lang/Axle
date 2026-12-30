# `self_tail_call` — tail-recursion elimination (TRE)

**What.** **Tail-recursion elimination** turns a self-call in tail position (its
result returned unchanged) into a loop.

**Why.** The recursion needs one stack frame per call; the loop needs one in total.

**How to read it.** The before/after, then eligibility and the rewrite.

Module: `crates/2-sema/axle_sema_passes/src/hir_passes/loops/self_tail_call/` (`mod.rs`
driver, `transform.rs` per-function decision, `eligibility.rs` gates,
`rewrite.rs` body rewriter, `journal.rs` refusal records). The row runs in the
post-check schedule and is `PassTier::Lower`: the program would exhaust the stack
without it, so it also runs at `-O0`.

```text
  recursive form                          after TRE
  fact(5, 1)                              one frame, reused:
    fact(4, 5)                              n, acc  <- overwritten each turn
      fact(3, 20)
        fact(2, 60)
          fact(1, 120) -> 120
  O(depth) frames                         O(1) frame
```

## The transformation

```axle
fn fact(n : i32, acc : i32) : i32 {
    if (n <= 1) { return acc; }
    return fact(n - 1, acc * n);
}
```
becomes (conceptually):
```axle
fn fact(n : i32, acc : i32) : i32 {
    let tre.n = n;            // per-parameter mutable shadow locals
    let tre.acc = acc;
    while (true) {
        if (tre.n <= 1) { return tre.acc; }
        let t0 = tre.n - 1;   // evaluate new args into temps first …
        let t1 = tre.acc * tre.n;
        tre.n = t0;           // … then commit, so the update is atomic
        tre.acc = t1;
        continue;
    }
}
```

## Algorithm (data flow)

1. **Detect** (`TailSelfCalls::in_block`): scan the body for *rewritable* tail
   self-returns. `is_tail_self(e, self_id, arity)` matches
   `return Call(Function(self_id), args)` with `args.len() == arity`.
2. **Shadow** (`prepare_shadows`): one mutable shadow local per
   parameter, seeded `let tre.param_i = param_i;`.
3. **Swap** (`swap_params`): `axle_hir::build::ParamRename` rewrites every read,
   store and closure capture of `Param(i)` in the body to `Local(shadow[i])`.
   A capture left on the parameter would read its slot, which keeps the first
   call's argument: a closure built on a later turn would see a stale value.
4. **Expand** (`expand_block` / `emit_continue_seq`): each rewritable
   `return self(args)` becomes *evaluate args into temps → assign temps
   to shadows in order → `continue`*.
5. **Wrap**: the whole body goes inside `while(true)` at function level.

The two-phase (temps-then-commit) update is the soundness crux:
interdependent arguments like `fact(n-1, acc*n)` must read the *old*
shadows before either is overwritten.

Before detection, a body whose value is a final expression rather than an
explicit `return` has that expression moved into a trailing `return`. Otherwise
the rewrite, which works on `return` statements, would not see the self-call.

## Eligibility (all required)

- Function kind is `Free` or `StaticMethod` (no implicit `self`), and it is not a
  machine.
- The body has no tail-expression result after that normalisation.
- **Every parameter is shadowable** (`is_tre_shadowable`). Reassigning its
  shadow each iteration must be a plain value copy. The parameter must be passed
  by value (`ParamPassing::ByValue`, not through an address). A by-value scalar
  then qualifies. So does a non-owning parameter (`!OwnershipKind::retains_argument()`),
  because the callee never had to release the referent. The gate reads the
  ownership, not the type: a class-typed parameter is spelled `HeapOwned(User(..))`
  whether it is borrowed or owned. An `own` parameter that is not a scalar is
  refused, because overwriting its shadow would leak.
- The body terminates on every path, so `while(true)` can only leave via
  `return`.
- At least one *rewritable* tail self-return exists.

## Rewritability scope

A tail self-return is rewritable only at the function **top level** or inside
`if` branches. The rewrite does not descend into a loop, because a `continue`
there would target the wrong loop.

It does not descend into a bare block,
`try`, `synchronized` or `defer` either, because turning `return` into `continue` would
skip the finalisation those constructs run.

A self-call that does not qualify is
left as an ordinary recursive call, which is correct, just not loop-optimised.

## Owned body locals

Eligibility constrains only the **parameters**. The body may still declare
owned heap locals (`let b = new Thing()`, a `new T[n]` array). Their lifetimes
stay correct because `drop_insertion`, a blocking-check transform that runs
before this pass, has already placed the explicit scope-exit drop
(`DropOwnedObject`, `StackDtor` or `DropArray`) ahead of the tail `return`.

The
rewrite re-emits those drops unchanged and changes only the `Return` into the
continue sequence.

Each drop therefore runs before the `continue`, and the next
iteration re-initialises the local. The sample
`tests/samples/compile_pass/optimize/tre_owned_body_local.axle` covers this.

## Non-terminating input

A recursion with no base case (`fn loop(n) { return loop(n+1); }`) still
satisfies `HirBlock::terminates`, since every leaf is a `return`. It is therefore
eligible. The original and the rewrite are both non-terminating, so the "does it
stop" answer is the same.

> **Unverified:** the manifestation changes. The original is expected to exhaust
> the stack and abort, and the rewrite to spin without end. No test in the tree
> pins either behaviour.

A reader who sees a hang from an already non-terminating program should not take
it for a regression from this pass.

Guard: `tests/samples/compile_pass/optimize/tre_owned_body_local.axle`, and the
unit tests under `loops/self_tail_call/`.

## Pipeline placement

Runs in `run_post_check` **after `inline_trivial`**, so it sees the post-inline
shape. It runs **before `slot_class`**, so the annotator keeps the reassigned
shadow locals as `Alloca`. It requires nothing else in the table. Its position
is stated by the authored order, and a test pins that order.

The pass is disabled on the LSP path (`for_lsp()`). The rewrite replaces
parameter reads with shadow locals, which the span index would lose.

## Synthetic provenance

Every node the rewrite fabricates (the shadow-parameter seeds, the
`while(true)` condition, the `continue`, and the shadow commits) carries a
`Span::Inherited` stamped `SyntheticReason::TailCallElim`. A downstream
diagnostic or the LSP span index can therefore attribute a synthesised node to
this pass. The reason is its own variant, distinct from `StrengthReduce`,
`MonotonicBreak` and `MachineLowering`, so provenance is never conflated across
transforms.

## Relation to the `tail_call` analysis

This pass is distinct from `hir_analyses::tail_call` (see
[`../analyses/tail-call-inline.md`](../analyses/tail-call-inline.md)). That
analysis only *detects* tail position, in order to stamp the LLVM `tail`
qualifier on a call that stays a call. TRE *removes* the recursion entirely when
the function qualifies.

## See also

- [`overview.md`](overview.md): the full transforms pipeline
- [`../pipeline/config.md`](../pipeline/config.md): why the LSP disables it

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Mutual recursion | Not detected: only a self-call whose target is the function itself is matched | `calls_itself` and `is_tail_self` in `hir_passes/loops/self_tail_call/` |
| Non-tail self-call (for example `return f() + 0;`) | Not rewritten: the call is not the whole of what the function returns. Refused with `RecursionNotInTailPosition` | `is_tail_self` in `hir_passes/loops/self_tail_call/rewrite.rs` |
| `own` parameter that is not a by-value scalar | Refused by design: overwriting its shadow would leak. Refused with `ParameterOwnsItsArgument` | `is_tre_shadowable` in `hir_passes/loops/self_tail_call/eligibility.rs` |
| Self-call inside a loop, `try`, `synchronized` or `defer` | Left as a call: the `continue` would target the wrong construct, or skip finalisation | `TailSelfCalls::in_stmt` and `expand_stmt` in `hir_passes/loops/self_tail_call/` |
