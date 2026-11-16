# Control flow lowering — `if`, `while`, `for`, `match` and the value forms

**What.** How `if`, `while`, `do`-`while`, `for-of-range`, the value forms (`?:`, `??`, value `if`) and `match` become basic blocks and branches.

**Why.** Control flow is where a lowering most easily emits an unreachable or unterminated block, or a merge that a sibling construct shares. The shapes below use the kernel's typed regions, so a missing edge is a compile error and not an invalid module.

**How.** `stmt/` owns the statement forms (`if_stmt.rs`), `expr/control.rs` the value forms, `expr/match_expr.rs` the site of a `match` and `expr/match_pattern.rs` the pattern tests. Loops are on [`loops.md`](loops.md). How control leaves a scope (`break`, `continue`, `return`) is on [`scope-exit.md`](scope-exit.md). The checked narrowing `narrowChecked<T>(x)` is on [`narrow-checked.md`](narrow-checked.md).

## Which construct, which shape

| Construct | Shape | Blocks | Facts read from sema |
|---|---|---|---|
| `if` without `else` | `CondGuard` (one-armed) | `if.then`, `if.merge` | cold arm, predictability |
| `if` with `else` / `else if` | `CondBranch` (two-armed) | `if.then`, `if.else`, `if.merge` | cold arm, predictability |
| `while`, `do`-`while`, `for` | `HirLoopBuilder` | see [`loops.md`](loops.md) | trip count, arena scope, unroll directive |
| `for i of lo..hi` | the range form | see [`loops.md`](loops.md) | range signedness |
| `c ? a : b`, value `if` | `CondBranch` with a result | `then`, `else`, `merge` (φ) | none beyond the types |
| `lhs ?? rhs` | `select` when branchless, else `CondBranch` | none, or the diamond | `branchless` |
| `match` | an arm chain into a result slot | one test and one body block per arm | exhaustiveness, string nullability, constant patterns |

## `if` / `else`

```
cond = <expr>
br i1 cond, if.then, if.else        ; if.else is if.merge when there is no else

if.then:
  <stmts>
  br if.merge

if.else:                            ; only with an else arm
  <stmts>
  br if.merge

if.merge:
  <continuation>
```

`stmt/if_stmt.rs` assembles neither shape by hand. The `else` arm's presence picks it:

- A bare `if` is a one-armed kernel `CondGuard` (`GuardedEdge::WhenTrue`). The false
  edge branches straight to the merge, so no empty `if.else` block is appended.
- An `if` with an arm (`HirElseRef::Block` or `HirElseRef::ElseIf`) is a two-way
  `CondBranch`, with the arm lowered after `otherwise`.

What stays in `if_stmt.rs` is what the kernel has no view on:

| Hint | Read in | Attached as |
|---|---|---|
| the cold arm (`ColdArm`) | `lower_if_stmt`, from `cold_if_arm(cond.id)` | `!prof` branch weights, `attach_cold_arm`. An else-cold arm uses `branch_weights::attach_flipped` |
| the predictability (`BranchPredictability::Unpredictable`) | `lower_if_stmt`, from `branch_predictability(cond.id)` | `!unpredictable`, `unpredictable_md::attach` |

Both hints travel to `attach_hints` as one `IfHints`. An absent key is the neutral
value of each, so an unstamped `if` carries no weight and no marker. The two never
describe the same `if`: an arm that leaves the function is not a cheap assignment.

`seal_merge` terminates the merge with `unreachable` when every arm returned. The
merge is the site's own block, never shared with a sibling `if`. A shared merge
could let that `unreachable` cut a live edge.

Labels come from `LL_IF_THEN`, `LL_IF_ELSE` and `LL_IF_MERGE`
(see [`../types/labels.md`](../types/labels.md)).

```
            ┌──────── false ──────────────┐   (CondGuard: no if.else block)
cond ──► if.then ──► if.merge ◄───────────┘
```

## `while` / `do`-`while`

`while` and `do`-`while` are built by `HirLoopBuilder`. Their blocks and the
branch that carries `!llvm.loop` are on [`loops.md`](loops.md#the-common-sequence).
A `do`-`while` jumps first into its body, and a `while` jumps first to its header.

## `for-of-range`

Built in `loops/range/`, with its own blocks around a header φ. It shares the loop
context and the precheck machinery with the other loops. Its metadata comes from
the sema-stamped `LoopUnrollDirective` (see [`loop-metadata.md`](loop-metadata.md)).

## Value-position `if`, `?:` and `??`

`expr/control.rs` lowers `cond ? a : b`, `if (cond) a else b` and `lhs ?? rhs`
through the kernel's `CondBranch` region. The region opens on the condition, lowers
`then` and `otherwise` into their arms, and seals with the result type. It appends
the blocks, emits the branch, and reads each arm's exit block off the builder. It
covers the live and dead shapes, including an arm that ended early through
`return`, `throw` or `break`, and the case where both arms ended. What stays in
`control.rs` is the then/else type-agreement diagnostic.

**Branchless `??`.** `null_coalesce` dispatches on the sema-stamped
`HirNullCoalesce.branchless` bit, which `hir_passes::numeric::peephole` sets when
both arms are side-effect-free. When the bit is set, the value is one `select` on
the presence of `lhs` (`null_coalesce_select`). No block is built and no φ is
needed, so the value stays in a register across a hot loop. When the peephole
could not prove the arms safe to evaluate speculatively, the diamond above is used.

## `match`

Two files, because a match asks two questions. `expr/match_expr.rs` owns the
**site**: the arm chain, the result slot and the merge. `expr/match_pattern.rs`
owns the **test**: one function per pattern family, behind a dispatcher with one
arm per `HirPattern` variant. A test answers whether the arm matches, and records
the bindings the pattern brings into scope. An or-pattern tests each alternative
in its own block through the kernel's `GuardChain`, so a later alternative's
dereferencing sub-pattern never runs after an earlier one matched. The hit and
miss paths rejoin behind one φ. `expr/match_enum.rs` holds the variant half of
enum patterns.

Supported patterns:

| Pattern | Test |
|---|---|
| literals (int, char, bool, null) | a compare |
| enum variants and payloads (`E::Mixed(r, g, b)`) | a tag switch, then the variant struct GEP'd off the union storage |
| struct destructuring (`Point { x: 0 }`) | a field test per listed field |
| string literal against a `string` | `__stringEquals`. The scrutinee's nullability is a stamp, so the null guard is read, not inferred |
| ranges (`lo..hi`, `lo..=hi`) | compared in the scrutinee's signedness |
| or-patterns (`a \| b`) | `GuardChain`, one block per alternative |
| constant patterns (`ConstEq`) | a name sema resolved to a `const`, compared with one `icmp eq` |
| wildcard `_` | always matches |
| guard `pat if cond` | the guard runs after the bindings are in scope and before the body |

An enum `match` is checked for exhaustiveness in sema, so a fully covered match
needs no `_` arm.

### The arm chain

Each arm is one test. A failed test falls to the next arm's block, and the last
failure reaches the no-match tail.

```
arm 0 test ──match──► arm 0 body ─────────┐  (stores the result slot)
   │ no                                   │
   ▼                                      ▼
arm 1 test ──match──► arm 1 body ───────► merge ──► load the slot
   │ no
   ▼
no-match tail ──► axle_panic_msg (prints, aborts)
```

The result slot is an entry-block slot with no initial store. A pre-store would
make an unmatched scrutinee look matched, since it would materialise `""`, `0` or
`false`. Only an arm's store reaches the slot, and a fall-through aborts before the
merge reads it.

The no-match tail routes to `axle_panic_msg`, which prints a diagnostic and aborts.
Falling through to the merge would load the uninitialised slot. A bare
`unreachable` is `ud2` at `-O0` and `undef` above it. Neither tells the user what
went wrong.

## Reading the code

| Question | Where |
|---|---|
| Which `if` shape, and which hint | `stmt/if_stmt.rs`, `lower_if_stmt`, `attach_hints` |
| Value forms | `expr/control.rs` |
| The `??` select | `expr/control.rs`, `null_coalesce_select` |
| The match site | `expr/match_expr.rs`, `match_expr`, `lower_arm` |
| A pattern test | `expr/match_pattern.rs`, `expr/match_enum.rs` |

## See also

- [`loops.md`](loops.md) — the loop shapes and their blocks
- [`scope-exit.md`](scope-exit.md) — `break`, `continue` and `return`, and the cleanups each edge runs
- [`narrow-checked.md`](narrow-checked.md) — the checked narrowing, a cast that is control flow
- [`loop-metadata.md`](loop-metadata.md) — the `!llvm.loop` property node
- [`../pipeline/dispatch.md`](../pipeline/dispatch.md) — the statement and expression dispatchers
- [`../optimization/metadata.md`](../optimization/metadata.md) — the `!prof` and `!unpredictable` catalogue
- [`../../sema/analyses/lowering-stamps/loops-and-calls.md#loop_unroll`](../../sema/analyses/lowering-stamps/loops-and-calls.md#loop_unroll) — the unroll stamp

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Tuple patterns in `match` | not parsed into a `Pattern` form, so they never reach this lowering | the parser's `Pattern` grammar, plus a coverage rule for a labelled product so sema can prove exhaustiveness |
| Float literal patterns in `match` | not parsed into a `Pattern` form | a defined equality for a float match, decided in the parser and sema before `match_pattern.rs` can test it |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| Constant patterns (`ConstEq`): "compared with one `icmp eq`" | Only integer, bool and char consts take one `icmp eq`; a `string` const is compared by content through `__stringEquals`, guarded when the scrutinee is nullable | wrong | `crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_pattern.rs`, `match_const_eq` |
| Limits row: float literal patterns are "not parsed into a `Pattern` form" | The parser agrees (no float arm, it refuses with expected-pattern), but `sema/lowering/match-lowering.md` says a float literal reaches `HirPattern::Unsupported` on well-formed source; that sema arm is unreachable from source | contradiction | `crates/1-frontend/axle_parser/src/patterns.rs`, `parse_base_pattern`; `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/match_expr/pattern_lower.rs`, `convert_pattern` |
