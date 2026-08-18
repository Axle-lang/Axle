# Signed div/mod guard elision (`div_guard`)

`hir_analyses/div_guard.rs` populates `HirProgram::div_guard_safe:
HashSet<HirNodeId>` — the `ArithBinary` `Div` / `Mod` nodes whose divisor
is provably `>= 1`. Codegen (`ops::arith`) drops the whole signed UB
guard for a node in the set.

## Why `>= 1` kills the whole guard

A signed `div`/`mod` instruction traps in exactly two shapes:

```
divisor == 0?  ──┬─ yes ──▶ divide-by-zero trap (SIGFPE)
                 └─ no

divisor == -1 && dividend == INT_MIN?  ──┬─ yes ──▶ overflow trap (INT_MIN / -1 undefined)
                                          └─ no ──▶ safe
```

When the divisor is proven `>= 1`, **both** conditions are impossible:
- `divisor >= 1` ⇒ `divisor != 0` (first trap ruled out)
- `divisor >= 1` ⇒ `divisor != -1` (second trap ruled out)

Dropping the guard lifts the `idiv`'s panic edge off the loop's critical path —
unblocking LLVM loop scheduling.

## Proof rule — sound, intentionally narrow

The divisor is accepted as `>= 1` **only when it is a positive integer
literal** (`>= 1`). That is the sole shape whose value is fixed at compile
time and cannot wrap.

A **variable** divisor proven `>= 1` by *arithmetic reasoning over the
surface syntax* is refused here. Axle integers wrap in two's complement, so a
"monotone" local (`let d = 1; d += C`) can wrap past `INT_MAX` back to `0` /
`-1`, at which point the elided guard was the only thing between the program
and a `SIGFPE` / an `INT_MIN / -1` overflow. This is exactly the wrap trap
`range`'s `fit_or_top` / `env_set` clamps defend against.

---

## `positive_range` — the sound recovery of the variable-divisor case

The variable divisor is recovered by a sibling pass rather than by relaxing
the rule above. `hir_analyses::positive_range` (`requires = ["div_guard",
"range"]`) reads the divisor's **converged interval** out of
`HirProgram::nonneg_values` — which `range` drains there for every `Div` /
`Mod` site whose operands it proved non-negative — and adds the node to
`div_guard_safe` when `Interval::is_positive` holds.

The distinction that makes it sound is where the bound comes from. That
interval is already confined to the divisor's two's-complement value range by
the range engine's widening and its `fit_or_top` / `env_set` clamps, so an
interval reporting `lo >= 1` genuinely excludes both `0` and `-1` — the two
signed-`idiv` trap inputs — where surface arithmetic reasoning does not. A
positive divisor kills the whole signed guard at once (`divisor == 0` **and**
`divisor == -1 && dividend == INT_MIN`), so codegen's `ops::arith` drops it
off the `idiv`'s critical path; the codegen read is the same
`div_guard_safe.contains(node_id)` test either pass's stamp lands in.

`positive_range` only ever *adds* to the set, so an un-run pass leaves the
strict literal-divisor classification of `div_guard` untouched — the same
default-safe direction, and the reason it too carries no `analyses_run` bit.

### Belt-and-braces

A literal divisor is usually strength-reduced to a magic multiply by
`codegen::ops::const_div` (no `idiv`, no guard at all), so this stamp is the
residual path for the literal `idiv` sites that survive that rewrite. Like
`range`, it is default-safe: an empty set (or un-run pass) keeps every guard
— correct, just unoptimised — so it carries no `analyses_run` bit.

---

## See also

- [range.md](range.md) — the interval-based recovery path via `positive_range`
- [interval-domain.md](interval-domain.md) — the lattice predicates (`is_positive`, `excludes_zero`)
- [bounds-dom.md](bounds-dom.md) — identical-guard elision
- [../value-range.md](../value-range.md) — parent index
