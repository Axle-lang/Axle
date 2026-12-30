# `nonneg_values`: assume and unsigned div/rem

**What.** The converged interval of each non-negative node, filed in `HirProgram::nonneg_values`.

**Why.** LLVM cannot recover a loop-carried or dynamic bound on its own, so codegen needs the proven interval as `assume`s and as the unsigned form of `div` and `rem`.

**How to read it.** The same proof travels two ways: the map, read by later sema passes, and claims stamped on the node, read by codegen.

```text
 range: eval (stamping round)
   │
   ├─▶ HirProgram::nonneg_values ──▶ nonneg_params, positive_range, accessor_coalesce,
   │   (node id to interval)         array_count_check_downgrade, assume_utility
   │
   └─▶ node stamps ────────────────▶ codegen: expr/args.rs (arg_ranges)
       (arg_ranges, DivFacts)                  ops/div_guard.rs (DivFacts)
```

| Field | Written by | Proves | Read by | If the proof fails |
|---|---|---|---|---|
| `HirProgram::nonneg_values` | `range` replaces it, `nonneg_params` extends it | the node's value lies in a `>= 0` interval | sema passes only | no entry, so each reader keeps its guard |
| `CallSiteFacts::arg_ranges` | `range` (`carry::call_args`), narrowed by `assume_utility` | the argument is within the interval | `expr/args.rs` | no `assume` |
| `DivFacts` operand ranges | `range` (`carry::div_operands`) | the operand is `>= 0` | `ops/div_guard.rs` | the signed `sdiv` / `srem` and its overflow clause stay |

`Guard:` `axle_cli/tests/integration/lcg_nonneg.rs`, `nonneg_div_pow2.rs`, `nonneg_div_zero_guard.rs`.

**The converged interval also feeds `HirProgram::nonneg_values: HashMap<HirNodeId, Interval>`**
(rebuilt each compile, not serialised). It carries the **full proven interval**, not a sign
flag: a masked index (`i & 1023`) or a `for`-of induction proves a finite `hi`, not just
`lo >= 0`.

On the stamping round, `eval` records a node at the positions a consumer reads:

| Recorded at | When | Consumed by | Effect |
|---|---|---|---|
| a `Call` **argument** | its interval is `>= 0` and its type is integer | `expr/args.rs`, through `arg_ranges` | `assume(arg >= lo)`, plus `assume(arg <= hi)` when `hi` is finite (not `POS_INF`) |
| a `Div` / `Mod` **divisor** | its own interval is `>= 0` | `positive_range` | the signed guard is dropped when the interval proves `>= 1` |
| a `Div` / `Mod` **dividend** | its own interval is `>= 0` | — | recorded beside the divisor; the unsigned form is chosen from the two operand claims stamped on the node (`DivFacts`), which need *both* |
| an **element count** (`new T[n]`) | its interval is `>= 0` | `array_count_check_downgrade` | the count check is downgraded |
| an **index** (`a[i]`, `a[i] = v`) and a **range bound** (`lo`, `hi` of `lo..hi`) | its interval is `>= 0` | later passes by node id, such as `accessor_coalesce` | the fact is on the node; `index_signedness` runs before `range`, so it cannot read it |

Details of the rows:

- **Argument.** The interval is stamped clamped to the argument type's window
  (`ProvenRange::clamped_to`): `[0, 300]` for a `u8` is `[0, 255]`, so the kernel never meets
  a bound its width cannot hold. The `assume`s are compared in the argument type's own
  signedness and width through `FnBuilder::assume_int_in_range`; a `u8` proven `[0, 255]`
  states nothing, since that is the type.
- **Divisor.** The recorded **bounds** are read one pass later: `positive_range` reads the
  divisor entry's interval and drops the signed div/mod UB guard when it proves `>= 1`. The entry
  is filed whenever the divisor is proven, whatever the dividend is: `let d = (k & 7) + 1; x / d`
  loses its guard for an `x` of unknown sign.

**The unsigned form needs both claims.** `ops/div_guard.rs` picks `udiv` / `urem` only when the dividend and the divisor are both proven; one proven operand drops the `INT_MIN / -1` clause alone. A zero clause stays until the `DivGuard` itself discharges it.

**The `assume` is what a dynamic accessor needs.** Once LLVM inlines a body like
`ArrayList.get` (which returns `T | null` and guards `if (index < 0 || index >= len)`):

1. `assume(index >= lo)`, dominating the call, folds the `index < 0` half.
2. A tight enough `assume(index <= hi)` also discharges the `index >= len` half.
3. Either way, the guard, the `T | null` box and the coalescing `select` of a `get(i) ?? d`
   collapse to a bare load.

LLVM cannot recover this on its own: it does not widen a loop-carried LCG, so the
non-negativity of `seed = (seed*k) % M`, and of `seed % size` used as an index, has to be
handed to it. The unsigned div/rem is the value-equivalent shorter form when both operands are
`>= 0`: `seed % 100000` converts, `seed % size64` does not (its divisor is an unproven runtime
`size`).

**Both are default-safe by omission**, like the `Elided` stamp. An empty `nonneg_values` emits
no `assume` and keeps the signed form. The map stores only what was proven: no entry, or
`hi == POS_INF` when only the sign was reached, and codegen never widens a recorded bound.

## Filter: `assume_utility` — only where a guard reads it

**An argument's `assume`s are withheld when the callee never reads the parameter as a bound.**
`range` records every non-negative integer argument, so `add(list, value)`'s stored element gets
the same two `assume`s as `get(index)`. For a parameter the callee never compares, indexes or
divides with, that is two `icmp`s and two `llvm.assume`s per call with no consumer, reaching
ISel at `-O1` (whose canonicalisation has no `assume` consumer).

`hir_analyses::assume_utility` runs after `nonneg_params` (the last writer of `nonneg_values`)
and narrows each inert argument's own range: its `CallSiteFacts::arg_ranges` entry goes
`Proven` → `ProvenButInert`. Codegen's `announce_arg_range`
(`crates/3-codegen/axle_codegen_lowering/src/expr/args.rs`) announces only `Proven`.

The inert state is a variant of `axle_hir_core::verdict::ProvenRange`, not a second table filtering the first.
A reader holding the node then tells "nothing was proved" from "proved and deliberately not
announced", and the verdict keeps one representation, positional on the call, with no
`HirNodeId` key to collide.

| Module | Question it settles |
|---|---|
| `verdict` | what one body does with its own parameters (copies into locals followed by `ParamAliases`) |
| `tested` | which caller parameter reaches which callee position, saturated with the kernel's `propagate` |
| `filter` | reads the resulting `ParamUses` table at each call and narrows the inert ranges |
| `mod.rs` | the pass entry |

**A local is a copy of a parameter only while nothing writes it.** `let m = n; if (m < 5)`
consumes `n`; `var n = start; while (n > 1) { n = n / 2; }` does not consume `start`. A local
assigned, updated in place or address-taken anywhere in the body is no alias at all (the relation
is flow-insensitive), which errs towards withholding for a copy read before its first write.

**The verdict is three-valued** (`verdict::ParamUse`):

| Verdict | When | `assume` |
|---|---|---|
| `Consumes` | compared against a constant, indexed or divided with, sizing a loop or an allocation — directly or through a callee | kept |
| `Unknown` | a callee with no statically known body, a forwarding edge that could not be recorded, a body with nothing to read | kept |
| `Inert` | only stored, returned or computed over with wrapping arithmetic, and every call it reaches is resolved and inert | withheld |

`Consumes` outranks `Unknown`, which outranks `Inert`: a parameter forwarded to a consumer and
to an unreadable callee is consumed.

**The fact is about the callee's parameter, not the argument's shape.** Two recognisers look
like they answer it and must not be used:

| Recogniser | Why it does not fit |
|---|---|
| `relational::fault::fault_summary` | only summarises a function whose *leading* statement is `if (P) { return null }` / `if (P) { throw … }` |
| `HirAccessor::BoundedRead` | demands the exact `i < 0 || i >= self.<field>` shape |

The sample pinning these `assume`s as load-bearing, `optimize/nonneg_interval_upper_bound.axle`,
calls a function returning `i32` that faults with `return -1`, tests against a literal and
indexes nothing. Neither recogniser sees it. The criterion is the weaker one: the parameter
appears in a comparison, an index or a divisor position, directly or forwarded to a call
position that does.

The forwarding half is a least fixpoint over `(function, parameter)` nodes —
`axle_sema_facts::call::param_index::ParamIndex`, the flattening `ownership::param::store_away`
saturates over, driven by the kernel's `dataflow::propagate` — so each node settles once rather
than the program being re-walked per round.

**Which way conservative runs.** The stamp is *negative*: only a proven-inert argument loses its
announcement. A withheld fact costs a bounds elision and a slower binary, never a failure, and
nothing reports it; an un-run pass reproduces the emit-everything behaviour exactly.

Every unresolved callee keeps its `assume`:

| Callee | Why the `assume` stays |
|---|---|
| indirect, trait-dispatched, builtin | no single body to read |
| constructor | `HirProgram::resolve_call_fid` declines it: `direct_uses` indexes a ctor's parameters against its own body, while an allocation's arguments are shifted by the implicit receiver, so a ctor row would compare argument `i` against parameter `i` and withhold on a misaligned row |
| native | beyond "no body": the `assume` dominates the *caller's* code after the call, where loop-trip reasoning and later guards on the same SSA value read it, so "the callee never reads the parameter" says nothing about those readers. No list of natives, and no `is_native` shortcut, belongs here |

Guard: `optimize/assume_only_where_a_guard_reads_it.axle`,
`optimize/assume_kept_through_a_forwarding_wrapper.axle` and
`optimize/assume_withheld_for_a_copy_that_is_reassigned.axle`, through
`crates/6-tools/axle_cli/tests/integration/assume_utility_ir.rs`. They pin both directions: two
calls differing only in what the callee does with the parameter, the real
`StringBuilder.appendI32` wrapper forwarding to a comparing callee, and a callee whose parameter
only seeds a reassigned local.

Guard: the unit tests in `crates/2-sema/axle_sema_passes/src/hir_analyses/arithmetic/assume_utility/tests.rs`,
one per `Unknown` path.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Callee with no statically known body | verdict `Unknown`: its `assume` is kept, so no elision is gained | `arithmetic/assume_utility/verdict.rs` `direct_uses` |

## See also

- [`range.md`](range.md) — the interpreter that converges the interval recorded here
- [`div-guard.md`](div-guard.md) — the signed div and mod guard that `positive_range` drops from the same interval
