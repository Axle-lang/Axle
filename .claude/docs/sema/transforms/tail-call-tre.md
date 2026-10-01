# `self_tail_call` — tail-recursion elimination (TRE)

`hir_passes/loops/self_tail_call/` (`mod.rs` driver + `rewrite.rs` body rewriter).
Rewrites a function's **direct self-recursive tail calls** into a
`while(true)` loop with a simultaneous parameter update, turning
O(depth) stack frames into O(1).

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

1. **Detect** (`count_rewritable`): scan the body for *rewritable* tail
   self-returns. `is_tail_self(e, self_id, arity)` matches
   `return Call(Function(self_id), args)` with `args.len() == arity`.
2. **Shadow** (`prepare_shadows`): one mutable shadow local per
   parameter, seeded `let tre.param_i = param_i;`.
3. **Swap** (`swap_params`): a visitor rewrites every `Param(i)`
   read/write in the body to `Local(shadow[i])`.
4. **Expand** (`expand_block` / `emit_continue_seq`): each rewritable
   `return self(args)` becomes *evaluate args into temps → assign temps
   to shadows in order → `continue`*.
5. **Wrap**: the whole body goes inside `while(true)` at function level.

The two-phase (temps-then-commit) update is the soundness crux:
interdependent arguments like `fact(n-1, acc*n)` must read the *old*
shadows before either is overwritten.

## Eligibility (all required)

- Function kind is `Free` or `StaticMethod` (no implicit `self`).
- The body has no tail-expression result (`block.result == None`).
- **Every parameter is shadowable** (`is_tre_shadowable`) — reassigning
  its shadow each iteration must be a plain value copy. By-value scalars
  qualify; so does every **non-owning** parameter
  (`!OwnershipKind::retains_argument()`), since the callee never had to
  release the referent. The gate reads the ownership, not the type: a
  class-typed parameter is spelled `HeapOwned(User(..))` whether it is
  borrowed or owned. An `own` parameter is refused — overwriting its
  shadow would leak.
- The body terminates on every path, so `while(true)` can only leave via
  `return`.
- At least one *rewritable* tail self-return exists.

## Rewritability scope

A tail self-return is rewritable only at the function **top level** or
inside `if` branches — never inside an inner loop (a `continue` would
target the wrong loop) or inside `try` / `synchronized` / `defer`
(turning `return` into `continue` would skip finalisation). Self-calls
that don't qualify are left as ordinary recursive calls — correct, just
not loop-optimised.

## Owned body locals

Eligibility constrains only the **parameters**; the body may still declare
owned heap locals (`let b = new Thing()`, a `malloc<T>` array). Their
lifetimes stay correct because `drop_insertion` — a blocking-check
transform that runs *before* this pass — has already stamped the explicit
scope-exit drop (`DropOwnedObject` / `StackDtor` / `DropArray`) ahead of
the tail `return`. The rewrite re-emits those drops verbatim (they fall
through the enumerated pass-through arm) and only turns the `Return` into
the continue-sequence, so each drop still runs before the `continue` and
the next iteration re-initialises the local — no leak, no double-free.
Locked by `compile_pass/optimize/tre_owned_body_local.axle`.

## Non-terminating input

A recursion with no base case (`fn loop(n) { return loop(n+1); }`) still
satisfies `block_terminates` (every leaf is a `return`) and is eligible.
Both the original and the rewrite are non-terminating, so the "does it
stop" semantics is preserved — but the *manifestation* changes: the
original overflows the stack (`SIGSEGV` / abort, an observable abnormal
exit), while the `while(true)` rewrite no leaf can leave spins forever (a
hang). This is the intended effect of TRE (the whole point is to stop
overflowing the stack); a reader seeing a hang on an already-broken
program should not mistake it for a regression this pass introduced.

## Not wired

- Mutual recursion (only direct self-calls are detected).
- Non-tail self-calls (e.g. `return f() + 0;` — the call isn't terminal).
- Functions with an `own` parameter (overwriting its shadow would leak,
  so the whole function is ineligible — see the `is_tre_shadowable`
  gate above; a *non-owning* class parameter does qualify).

## Pipeline placement

Runs in `run_post_check` **after `inline_trivial`** (so it sees the
post-inline shape) and **before `slot_class`** (so the annotator keeps
the reassigned shadow locals as `Alloca`). Disabled on the LSP path
(`for_lsp()`): the rewrite replaces parameter reads with shadow locals,
which the span index would lose.

## Synthetic provenance

Every node the rewrite fabricates — the shadow-parameter seeds, the
`while(true)` condition, the `continue`, and the shadow commits — carries a
`Span::Inherited` stamped `SyntheticReason::TailCallElim`, so a downstream
diagnostic or the LSP span index can attribute a TRE-synthesised node to
this pass. The reason is its own variant, distinct from `StrengthReduce` /
`MonotonicBreak` / `AsyncLowering`, so the provenance is never conflated
across transforms.

## Relation to the `tail_call` analysis

Distinct from `hir_analyses::tail_call` (see
[`../analyses/tail-call-inline.md`](../analyses/tail-call-inline.md)),
which only *detects* tail position to stamp the LLVM `tail` qualifier on
a call that stays a call. TRE *removes* the recursion entirely when the
function qualifies.

## See also

- [`overview.md`](overview.md) — full transforms pipeline
- [`../pipeline/config.md`](../pipeline/config.md) — why the LSP disables it
