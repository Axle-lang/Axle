# Control flow lowering — `if`, `while`, `for`, `match` and the value forms

**What.** How `if`, the value forms (`?:`, value `if`, `??`), `&&` / `||` and `match` become basic blocks and branches.

**Why.** Control flow is where a lowering most easily emits an unterminated block or a merge two sites share. The kernel's typed regions turn a missing edge into a compile error.

**How to read it.** Pick the construct in the table. Loops are on [`loops.md`](loops.md), leaving a scope (`break`, `continue`, `return`) on [`scope-exit.md`](scope-exit.md), and `narrowChecked<T>(x)` on [`narrow-checked.md`](narrow-checked.md).

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| `if` statement | `stmt/if_stmt.rs` | `lower_if_stmt`, `attach_hints` |
| Ternary, block value, `??` | `expr/control.rs` | `lower_diamond`, `block_expr`, `null_coalesce` |
| `&&`, `\|\|` | `expr/logic.rs` | `logic` |
| `match` site | `expr/match_expr.rs` | `match_expr`, `lower_arm` |
| Pattern test | `expr/match_pattern.rs` | `pattern_matches` |
| Enum variant arm | `expr/match_enum.rs` | `match_enum_variant`, `clear_moved_payload_slots` |
| Regions | `crates/3-codegen/axle_codegen_llvm_kernel/src/regions/` | `CondBranch`, `CondGuard` |

## Which construct, which shape

| Construct | Region | Blocks | Facts read from sema |
|---|---|---|---|
| `if` without `else` | `CondGuard` | `if.then`, `if.merge` | cold arm, predictability |
| `if` with `else` / `else if` | `CondBranch` | `if.then`, `if.else`, `if.merge` | cold arm, predictability |
| `c ? a : b`, value `if` | `CondBranch` with a result | `then`, `else`, `merge` (φ) | none beyond the types |
| `lhs ?? rhs`, branchless | `select` | none | `branchless` |
| `lhs ?? rhs`, otherwise | `CondGuard` | fallback block, merge (φ) | `branchless` |
| `a && b`, `a \|\| b` | `CondGuard` | rhs block, merge (φ) | none |
| `match` | an arm chain into a result slot | test and body per arm | patterns, string nullability |
| `while`, `do`-`while`, `for` | `HirLoopBuilder` | [`loops.md`](loops.md) | trip count, arena scope, unroll directive |

## `if` / `else`

**The `else` arm picks the region.** A bare `if` is a one-armed `CondGuard` (`GuardedEdge::WhenTrue`): the false edge goes straight to the merge and no empty `if.else` block exists. With an arm (`HirElseRef::Block` or `ElseIf`) it is a two-way `CondBranch`, the arm lowered after `otherwise`.

```text
            ┌──────── false ──────────────┐   (CondGuard: no if.else block)
cond ──► if.then ──► if.merge ◄───────────┘

            ┌──► if.then ──┐
cond ───────┤              ├──► if.merge     (CondBranch)
            └──► if.else ──┘
```

```llvm
br i1 %cond, label %if.then, label %if.merge
if.then:
  br label %if.merge
if.merge:
```

`if_stmt.rs` keeps only what the kernel cannot know, the two hints, carried together as one `IfHints` and attached to the `br` by `attach_hints`:

| Hint | Read through | Attached as |
|---|---|---|
| `ColdArm::Then` / `Else` | `read::program::cold_if_arm(cond.id)` | `!prof` weights (`UserColdArm`), flipped for an else-cold arm |
| `BranchPredictability::Unpredictable` | `read::program::branch_predictability(cond.id)` | `!unpredictable` |

An unstamped `if` carries neither. The two never describe the same `if`: an arm that leaves the function is not a cheap assignment.

`seal_merge` caps the merge with `unreachable` when every arm returned. The merge belongs to this site only: a shared merge could let that `unreachable` cut a live edge.

Labels are `LL_IF_THEN`, `LL_IF_ELSE`, `LL_IF_MERGE` ([`labels.md`](../types/labels.md)).

## Loops

`while`, `do`-`while` and `for` are built by `HirLoopBuilder` ([`loops.md`](loops.md#the-common-sequence)). A `do`-`while` jumps first into its body, a `while` to its header.

`for i of lo..hi` is built in `loops/range/` around a header φ and takes its metadata from the stamped `LoopUnrollDirective` ([`loop-metadata.md`](loop-metadata.md)).

## Value-position `if`, `?:`, `??`, `&&`, `||`

**`?:` and value `if`** open a `CondBranch` on the condition and seal with the result type. Each arm is coerced to it and, for a nullable slot, lifted into it. An arm that ended through `return`, `throw` or `break` contributes nothing. An arm-type mismatch is an internal error.

**A block used as a value** (`block_expr`) yields its trailing result. When a statement inside terminated the block, it yields a zero of the type.

**Branchless `??`.** `hir_passes::numeric::peephole` sets `HirNullCoalesce.branchless` when the fallback is droppable. The value is then one `select` on the presence of `lhs`, with no block and no φ.

**Branching `??`.** `null_coalesce_branch` tests `lhs` for absence, and a `CondGuard` lowers the fallback only on that edge, weighted `BranchProfile::NullCheck` flipped. `lhs` is evaluated once in both forms.

**`&&` / `||`** short-circuit. The guard skips `rhs`, and the φ takes `false` (`&&`) or `true` (`||`) on the skipped edge.

```llvm
br i1 %a, label %logic.rhs, label %logic.merge     ; a && b
```

Guard: the tests of `expr/logic.rs` and `expr/control.rs`.

## `match`

Two files, because a `match` asks two questions. `expr/match_expr.rs` owns the **site**: the arm chain, the result slot and the merge. `expr/match_pattern.rs` owns the **test**: one function per pattern family, behind a dispatcher with one arm per `HirPattern` variant.

A test answers whether the arm matches, and records the bindings the pattern brings into scope. An or-pattern tests each alternative in its own block through the kernel's `GuardChain`, so a later alternative's dereferencing sub-pattern never runs after an earlier one matched. The hit and miss paths rejoin behind one φ.

`expr/match_enum.rs` holds the variant half of enum patterns.

| `HirPattern` | Test |
|---|---|
| `IntLiteral`, `CharLiteral`, `BoolLiteral`, `NullLiteral` | a compare |
| `EnumVariant` | tag compare, then payload fields GEP'd off the union storage into binders |
| `Struct` | a test per listed field, the unlisted ones match anything |
| `StringLiteral` | `__stringEquals`, null-guarded when the stamp says nullable |
| `IntRange` | compare in the scrutinee's signedness |
| `ConstEq` | the same compare as a literal of its type; a `string` by content |
| `Or` | `GuardChain`, one block per alternative |
| `Binding` | always matches, stores the scrutinee in the local |
| `Wildcard` | always matches |
| `Unsupported` | refused with `Unsupported` |

A guard (`pat if cond`) runs after the bindings are in scope and before the body. Exhaustiveness is checked in sema, so a fully covered enum `match` needs no `_` arm.

### A binder that takes ownership of a payload

When a variant binder owns its payload (`read::local::binder_owns_payload`), the arm stores `null` into the scrutinee's union slot before the body runs. The enum's teardown then leaves it alone. The scrutinee must be a binding, else it is an internal error.

Guard: `crates/6-tools/axle_cli/tests/integration/payload_binder_move_ir.rs`.

### The arm chain

Each arm is one test into an entry-block slot (`match.slot`). A failed test falls to the next arm's block, and the last
failure reaches the no-match tail.

```text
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

## See also

- [`loops.md`](loops.md) — the loop shapes and their blocks
- [`scope-exit.md`](scope-exit.md) — `break`, `continue` and `return`, and the cleanups each edge runs
- [`narrow-checked.md`](narrow-checked.md) — the checked narrowing, a cast that is control flow
- [`loop-metadata.md`](loop-metadata.md) — the `!llvm.loop` property node
- [`../pipeline/dispatch.md`](../pipeline/dispatch.md) — the statement and expression dispatchers
- [`../optimization/metadata.md`](../optimization/metadata.md) — the `!prof` and `!unpredictable` catalogue
- [`../../sema/analyses/lowering-stamps/loops-and-calls.md#loop_unroll`](../../sema/analyses/lowering-stamps/loops-and-calls.md#loop_unroll) — the unroll stamp
- [`../../sema/lowering/match-lowering.md`](../../sema/lowering/match-lowering.md) — the sema half: where each `HirPattern` comes from.

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Tuple patterns in `match` | not parsed into a `Pattern` form, so they never reach this lowering | the parser's `Pattern` grammar, plus a coverage rule for a labelled product so sema can prove exhaustiveness |
| Float literal patterns in `match` | not parsed into a `Pattern` form | a defined equality for a float match, decided in the parser and sema before `match_pattern.rs` can test it |
