# Control flow lowering

`stmt/` + `expr/control.rs` + `expr/diamond.rs` + `expr/match_expr.rs`
— lowering of if/while/do-while/for/match/break/continue/return.

## `if` / `else`

```
%cond = <expr>
br i1 %cond, label %if.then, label %if.else  ; or %if.merge if no else

if.then:
  <stmts>
  br label %if.merge

if.else:                                       ; optional
  <stmts>
  br label %if.merge

if.merge:
  <continuation>
```

Labels via `LL_IF_THEN` / `LL_IF_ELSE` / `LL_IF_MERGE` (see [`../types/labels.md`](../types/labels.md)).

## `while` / `do-while`

```
while:
  br label %while.header

while.header:
  %cond = <expr>
  br i1 %cond, label %while.body, label %while.exit

while.body:
  <stmts>
  br label %while.header

while.exit:
  <continuation>
```

`do-while` jumps initially to `do.body` instead of the header. Branch metadata `!llvm.loop` attached at the latch (`br label %header` at body end) — see [`loops.md`](loops.md).

## `for-of-range`

Lowering of `for (i of 0..N)` via `HirLoopBuilder` (`loops/`). Shared infra with `while`; the loop payload carries a sema-stamped `LoopUnrollDirective` ([`../../sema/analyses/lowering-stamps/loops-and-calls.md#loop_unroll`](../../sema/analyses/lowering-stamps/loops-and-calls.md#loop_unroll)) that codegen reads at the latch to attach `!llvm.loop.vectorize.enable` / `!llvm.loop.unroll.count` metadata.

## Value-position `if` / ternary / `??`

`expr/control.rs` lowers `cond ? a : b`, `if (cond) a else b` and
`lhs ?? rhs` as 2-way diamonds joined by a phi at the merge block.
Common machinery — branch lowering, single-incoming phi for branches
that terminated early via `return` / `throw` / `break`, and the
"both arms terminated" fall-through — lives in `expr/diamond.rs`
(`seal_branches_with_phi`, `lower_branch_expr`) so other 2-way
value-producing diamond sites can reach the same helpers. The φ
assembly itself (all four live/dead-branch shapes) is the pure
`axle_codegen_kernel::Diamond::seal`; the wrapper keeps only the
HIR-informed then/else type-agreement diagnostic.

**Branchless `??`.** `null_coalesce` (`expr/control.rs`) dispatches on
the sema-stamped `HirNullCoalesce.branchless` bit (set by
`hir_passes::peephole` when both arms are side-effect-free): when true it
lowers to a single `select` on `is_null(lhs)` — **no basic blocks, no
phi at all** (`null_coalesce_select`) — and only falls back to the
diamond above when the peephole could not prove the arms safe to
speculate.

## `match`

`expr/match_expr.rs` (+ `expr/match_enum.rs` for variant patterns).
Supported patterns:
- Literals (int, char, bool, null)
- Enum variants (`E::A` tag dispatch) and payload destructuring
  (`E::Mixed(r, g, b)` — GEP the variant struct off the union storage and
  bind each field; see `expr/match_enum.rs`)
- Struct destructuring (`Point { x: 0 }`)
- Ranges (`lo..hi` / `lo..=hi`), or-patterns (`a | b`)
- Constant patterns (`ConstEq`): a pattern name that sema resolved to a
  `const` (local / param / global) — evaluated at the match site and
  compared with a single `icmp eq`, the same bound-evaluation path ranges use
- Wildcard (`_`), guards (`pat if cond`)

Enum `match` is checked for exhaustiveness in sema, so a fully-covered
`match` needs no `_` arm. Tuple patterns and string / float literal
patterns are unsupported (open work tracked in
[`../../../roadmap/README.md`](../../../roadmap/README.md)).

## `break` / `continue` / `return`

- `break`: jump to `LL_LOOP_EXIT` of the top of `EmitState::loop_stack`
- `continue`: jump to the loop header
- `return`: the full function-exit chain below

Both `break` and `continue` first emit everything registered *inside*
the loop body — cleanups, deferred statements, owned-`AxleString` frees
and `finally` bodies — above the depth snapshots the `LoopContext` took
at loop entry (`cleanup_depth` / `defer_depth` / `ffi_string_depth` /
`finally_depth`), so nothing leaks past the branch out. When sema stamped
`HirLoopMeta::arena_per_iteration`, each break / continue / body
fall-through edge also runs `arena_inline::emit_arena_reset_to_mark`
against the `LoopContext.arena_mark` snapshot, rewinding the arena to its
per-iteration mark (see [`loops.md`](loops.md)).

`return` runs the single `ProgramCodegen::emit_function_exit` chain
(`exit.rs`; see [`../../memory/runtime/destructors.md`](../../memory/runtime/destructors.md)),
in this order — every step guarded by the `current_block_is_terminated`
probe so a `finally`/`defer` that itself returns or throws supersedes the
rest:
1. Run every active `finally` body (`emit_finallies_above_depth(0)`)
2. Flush `defer_stack` LIFO
3. Cleanup chain — `synchronized` unlocks (`emit_pending_cleanups`)
4. Free owned FFI-string locals (`emit_owned_ffi_string_frees`)
5. Per-function arena rewind (`emit_arena_rewind_if_used`)
6. Close alloca lifetimes, then the terminator (`ret value` / `ret void` / `unreachable`)

**Every exit site reads the stacks; none of them drains.** A body has one
defer frame and as many exits as it has `return`s, `throw`s and a
fall-through, so a site flush that consumed what it emitted would let the
first exit lowered claim the frame and leave the others with nothing —
the release skipped on whichever path the source happens to write second,
which is the main return whenever a guard clause comes first. `defer`
(`flush_pending_defers`), `synchronized` unlocks
(`emit_cleanups_above_depth`) and owned-FFI-string frees all hold the same
non-draining contract; the frames themselves are popped by the owner that
pushed them (`functions::emit_body` for defers, `lower_synchronized` for
cleanups). The exception is deliberate and lives one function away:
`flush_pending_defers_above_depth` — the `break` / `continue` path — does
drain, because leaving the loop body for good spends the defers registered
inside it, and the function exit that follows must not run them twice.

The defer flush holds its frame aside (`mem::take`) for the duration of
the emission rather than iterating it in place. That is what keeps
`defer return;` finite: the recursive `lower_return` → `emit_function_exit`
→ flush sees an empty frame and stops. Anything a deferred body registers
on the way through is stacked back on top, so it fires first at the next
exit.

## `termination` / `exit`

- `termination.rs` — the block-termination probes (`branch_if_live` —
  a guarded fall-through `br` — and `current_function()`). It owns
  `current_block_is_terminated()` — the kernel `FnBuilder`'s
  insert-block terminator probe, read through `cg.ir()` — the guard
  every exit / cleanup site checks before emitting more IR.
  A `defer return;` (or any abrupt transfer inside a `defer` / `finally`
  body) leaves the current block already terminated; the guard makes the
  post-call check, the defer flush, the finally emission, and the
  function-exit chain bail rather than append an instruction past the
  block's terminator.
- `exit.rs` — the canonical function-exit chain (`emit_function_exit`):
  active `finally` bodies → defer flush → `synchronized` unlocks → owned-FFI-string
  frees → arena rewind → alloca-lifetime close → terminator. For `main` the
  terminator is `__axle_exit(code)` (bypassing the C-runtime exit sequence), not a `ret`.

## See also

- [`loops.md`](loops.md) — loop lowering detail
- [`../../sema/analyses/lowering-stamps/loops-and-calls.md`](../../sema/analyses/lowering-stamps/loops-and-calls.md) — `loop_unroll` heuristics + `LoopUnrollDirective` stamp
- [`../pipeline/dispatch.md`](../pipeline/dispatch.md) — stmt dispatcher
