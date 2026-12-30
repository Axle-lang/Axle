# Structural transforms — dce + inline_trivial + unzeroed_alloc

**What.** Three post-check passes that remove code or substitute a callee's body:
`dce`, `inline_trivial`, `unzeroed_alloc`.

**Why.** Later sema passes and codegen see a simpler program. They run after the
blocking checks, so none can change what a diagnostic reports.

**How to read it.** One section per pass.

```text
post-check:  inline_trivial ─► … folds, licm, cse ─► dce ─► branch_outline ─► unzeroed_alloc
             all three rows are PassTier::Optimise
```

## `dce` — dead code elimination

`hir_passes/redundancy/dce.rs`. `dce` removes two narrow shapes, and it repeats
the removal until a round removes nothing:

- **An unused local with a pure initializer.** A `let x = pure_expr;` whose
  binding is never read is dropped. A local that is written but never read is
  kept: its assignment survives, because it is not pure, and that assignment
  needs the declaration to write into. A closure's captured source keeps its
  local alive too. A binding named by a
  compiler-inserted teardown (`DropEnumPayload`, `DropClosureEnv`) is read too:
  those statements carry a `LocalId`, not an expression, so the pass reads it
  off the statement. After `inline_trivial` turns `let b = f(a)` into a pure
  init, dropping the declaration would leave the teardown on an unbound local.
- **A pure expression statement.** A bare expression statement with no side
  effect is dropped. `f();` is kept, because the call is the side effect.

"Pure" means `HirExpr::can_be_discarded`. It admits literals, locals,
parameters, `self`, and arithmetic, bit and comparison trees over those **in
which nothing can still trap**. An unread `a / b` or an unproven `a + b` is the
only place its abort is written, so it stays.

Anything reachable through a call, a field, an index or an allocation is kept. The
initializer may have allocated, written or thrown.

```axle
let a = 5;      // read only by b, which is dead: a is dropped on round 2
let b = a;      // nothing reads b: dropped on round 1
```

The fixpoint is bounded by the rewrite round budget. A capped run leaves dead
code standing. It never removes a live binding, so the cap costs an optimisation
and nothing else.

`dce` does not remove a dead store such as `x = a; x = b;`. An assignment is not
a pure leaf, so it stays.

## `inline_trivial` — function substitution

`hir_passes/dispatch/inline_trivial/`. `inline_trivial` replaces a call with its
callee's return expression. The parameters are substituted by the arguments, and
every node is renumbered from the program's allocator. The rewrite applies when
all of the following hold:

- The callee may be copied into a call site
  (`HirFunction::may_be_copied_into_call_site`): not `native`, not a machine,
  reached, and not kept out of line (`@inline(never)`, `@heat(cold)`, a
  `branch_outline` split). A carried generic body is admitted.
- The callee's whole body is one `return <e>`, and `e` is one of:
  - a **pure arithmetic leaf** (`HirExpr::is_pure_arith_leaf`), with no memory
    access at all; or
  - a **struct of reads**: a struct literal whose every field is a field or
    element read, or arithmetic over those reads (`is_read_only_expr`), of a
    struct that owns nothing (`is_inert_value_ty`). At the call site the reads run
    where the call did, after the same arguments, so a bounds guard traps at the
    same point. A value with no teardown needs none of the releases a call result
    would get.
- Every argument is a pure arithmetic leaf, so duplicating it changes nothing.
- Caller and callee have the same `@float` mode, or the body computes no float
  (see [below](#an-opened-body-keeps-its-float-mode)).
- The target is a `Function`, or a `Method` whose body the class's method table
  names (`HirProgram::resolve_call_fid`). `self` reads the receiver argument, and
  a body that reads `self` with no receiver parameter is refused.
- The call supplies every argument the callee takes, and the substituted value
  has the call's type.
- The call is not the target of a `spawn`: that stays a `Call`, and only its
  arguments are opened into.

It walks every function, round after round, until a round substitutes nothing
(within the rewrite round budget).

### An opened body keeps its float mode

`@float` belongs to a function, and codegen stamps each float instruction from the
mode of the function it is emitting. A strict body copied into a default caller
would be emitted with `contract`.

| The body | Caller of the same mode | Caller of another mode |
|---|---|---|
| computes a float | opened | stays a call |
| computes none (an accessor, an integer sum) | opened | opened |

`HirFunction::carried_float_mode` says which row a body is on, and
`dispatch/float_mode.rs` asks it for the three passes that open a body:
`inline_trivial`, `ctor_inline` and `factory_inline`. A refusal is journalled as
`Blocker::FloatModesDiffer`, once per site however many rounds the pass
runs. LLVM's own inliner still opens the call later, and
moves each instruction with its flags.

Some accessors keep their call:

- A **scalar** read such as `size()` or `get(i)` keeps its call, because the relational
  and conditional-fault analyses model the accessor at the call. A field read in its
  place would hand them a value they do not know.
- An accessor returning a `string`, an object or a `Shared<T>` keeps its call too.

```text
  before                                    after
  fn at(self, p) : Pair {                   (the call is replaced by the body
      return Pair { a: xs[p], b: xs[p] };   of at, with p := 1)
  }
  let q = t.at(1);                          let q = Pair { a: xs[1], b: xs[1] };
```

**What it buys.** LLVM's own inliner cannot give the later sema passes the
substituted body. `const_fold_cleanup` and `peephole_cleanup` fold the identities
that substitution exposes. `loop_bounds_hoist` sees an accessor's reads, such as
`table.at(position)`, as the loop's own. One precheck then covers them, instead of
one guard per call. See `tests/samples/compile_pass/functions/inline_method_struct_read.axle`.

**Skipped by LSP** ([`../pipeline/config.md`](../pipeline/config.md)). Inlining
breaks the `HirNodeId` to span mapping that the LSP uses for hover and go-to.

## `unzeroed_alloc` — skip zero-fill

`hir_passes/memory/unzeroed_alloc/`. When a `let arr = T[N];` is **provably
overwritten** by a following fill, a loop or the bulk copy one became,
`unzeroed_alloc` stamps `fill_elision` as `Elided` on the
`HirExprKind::ArrayRepeat`. Codegen then skips the zero-fill and allocates plain
memory. A buffer on a stack tier keeps its fill, because the free that makes
the skip safe is only registered on a heap tier.

A `let arr = new T[n];` is matched the same way and stamped
`DataInit::Unzeroed` instead (through `HirNewArray::set_data_init`, behind
`HirStmt::set_declared_array_unwritten`). Its count is a literal, or a local or
parameter read bare: `FillCount::Binding`. Such a count is the buffer's length only
while it keeps the value the allocation read, so the scan refuses a statement
between the allocation and the loop that writes it, and a loop body that does.
Only a plain scalar element qualifies (`HirNewArray::may_start_unzeroed`):
an owning element's store releases the previous occupant of its slot, which would
be garbage. A frame-resident buffer has no free to register, so the stack-tier
caveat above does not apply to it.

```axle
let arr = i32[1_000_000];        // zero-filled unless the loop below proves it unnecessary
for (i of 0..1_000_000) {
    arr[i] = compute(i);          // writes every element exactly once
}
```

The fill loop does not have to be the very next statement. A guarded forward scan
(`FillTarget::is_filled_by_a_following_statement`, run by `scan_block`) walks the rest of
the block. It accepts a fill only if
nothing in between reads or refers to the buffer, and nothing in between can
leave the block early.

The module is one responsibility per file, under `hir_passes/memory/unzeroed_alloc/`:

| File | Holds |
|---|---|
| `target.rs` | `FillTarget` (the declaration whose zeroing a loop could replace, `FillTarget::declared_by`) and `FillCount` (its element count in the terms a loop bound is matched against) |
| `store.rs` | `IndexedStore`: the top-level `buffer[index] = value;` every fill matcher reads, and `FillTarget::is_stored_once_by`, the one scan that finds exactly one such store; a `StoreIndexRule` says which index each fill accepts (the induction for one level, a row-major cell for the nest) |
| `single_loop.rs` | the one-level fill, a `for` or a counted `while`, and `ZeroedLocals` (the counters known to start at `0`) |
| `nest.rs` | the two-level fill over a literal `A * B` count |
| `bulk_copy.rs` | the fill a copy loop became: the `ArrayCopy` `array_idioms` left in its place |
| `scan.rs` | the pass: `run`, `scan_block`, and the forward scan across the statements after a declaration |
| `local_uses.rs` | the shared reference, divert and mutation scanners, riding `HirVisit` |
| `quiet_callees.rs` | `QuietCallees`: the functions a stored value may call without losing the proof |
| `tests.rs` | the pass's unit tests |

The match is **narrow**. Each clause is a way the proof could fail:

| Clause | Accepted form | Refused form |
|---|---|---|
| Store | Top-level `local[idx] = rhs`, with `rhs` read-only, not reading `local`, and every call in it a direct call to a function that declares no exception and is not a machine | A store nested under a condition, or any other statement touching `local`; a callee that may raise or suspend; a method, trait, builtin, indirect or imported callee |
| Loop head | `for (idx of 0..N)`, or `for (idx of 0..=N-1)` for a literal count; `for (idx of 0..n)` for a bare-binding count | A range that covers a different count, or `0..=n-1` over a binding |
| Counted `while` | `while (i < N)` where `i` starts at `0` and steps by `1` | A counter that starts elsewhere, is rewritten before the loop, or has another bound |
| Two-level nest | `for (o of 0..A) { for (n of 0..B) { buf[o * B + n] = rhs } }` over a literal count `A * B`, the index spelled out in either operand order or read from an immutable `let` holding it, in a type that represents every cell index | A stride other than `B`, a product other than the count, a store under a condition, a mutable alias, either induction written, a `break` / `continue` / `return` / `throw` in either body, any other statement of the outer body touching the buffer |
| Bulk copy | An `ArrayCopy` into the buffer whose range is a loop head accepted above | A shorter range, or a source or bound that reads the buffer |
| Induction | Written only by its own step | Mutated in the body, or its address taken |
| Aliasing | The buffer is not aliased | Its address is taken |
| Divert | Nothing in the body can `break`, `continue`, `return` or `throw` | Any of those before the store |

The matcher also refuses on the allocation and on what sits between it and the loop:

| Refusal | Why |
|---|---|
| A store whose value calls a function that may raise or suspend, or one with no single body | the tail of the buffer would stay raw for a `catch` to read |
| The buffer passed to a call (or otherwise referenced) before the fill | the callee could read a slot nobody wrote yet |
| A null fill (`T[N](null)`) | a buffer of pointers: a slot nobody wrote would read as a pointer |
| An owning element (`new T[n]` of objects, strings, `Shared<T>`) | the store releases the slot's previous occupant, which would be garbage |
| A count rewritten between the allocation and the loop, or whose address is taken | the loop would then cover a different count than the buffer holds |
| A statement between them that can leave the block early | the fill would not run to the end |

The nest matcher (`unzeroed_alloc/nest.rs`) rests on `(o, n) ↦ o * B + n` being
a bijection from `[0, A) × [0, B)` onto `[0, A * B)`: with the inner store run
once per inner iteration and nothing else touching the buffer, every cell is
written once before the nest ends. The extents are integer literals, which is
what a `const` reads as once constants are folded.

The callee clause asks one question: can evaluating the stored value leave the iteration?

A callee that raises would leave the tail of the buffer raw for a `catch` to read. So
`HirFunction::may_raise_or_suspend` decides, and the set of functions answering no is
collected before the pass rewrites anything (`QuietCallees`). It is read through
`HirExpr::is_read_only_but_for_quiet_calls`.

A trap aborts the process and observes nothing, so it does not count. A method may be
overridden, and a trait call selects its body at run time. Neither has a single body to
ask. A builtin is refused unasked.

One false positive would expose uninitialised memory. The matcher therefore
declines whenever it cannot prove the form, and a declined fill keeps its zero.

**Interaction with `array_idioms`.** The pre-check pass `array_idioms` rewrites a
fill loop into an `ArrayFill` before this pass runs. It then settles the
buffer's allocation itself: a non-zero fill over the whole buffer stamps `fill_elision` as `Elided`,
and a zero fill over a `calloc` is dropped as dead. This pass sees only the
loops that stayed as loops.

**Codegen effect.** An `Elided` `fill_elision` on an `ArrayRepeat` routes the allocation to a
plain `malloc`, or to the huge allocator above the huge threshold. The shape is
read from `decide_array_repeat`, and the `fill_elision` decision is checked against
the free that drop insertion registers (`array_repeat_freed_when_uninit`).

## See also

- [`overview.md`](overview.md)
- [`arithmetic-folds.md`](arithmetic-folds.md): peephole and const_fold (pre-check)
- [`../../memory/tiers/heap.md`](../../memory/tiers/heap.md): how codegen consumes `fill_elision`
