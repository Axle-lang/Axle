# Flow & reachability — E0001 + E0008 + E0009 + E0010 + E0013

**What.** The control-flow rules in `hir_checks/flow/`: every path reaches the end
the signature promises, a variable is set before it is read, and `break`,
`continue` and conditions are legal where written.

**Why.** Without them the program would reach codegen, where a missing piece of
information is an internal error, not a diagnostic a user can act on.

**How to read it.** One section per rule, plus the two neighbours emitted
elsewhere (E0021 and the missing `main`). The `flow` row of
`pipeline/checks_schedule.rs` runs them.

```text
function body ──► reachable_return   every path ends in return/throw  (E0009)
              ├─► bare_return         `return;` in a non-void function (E0009)
              ├─► break_continue      break/continue inside a loop     (E0008 / E0013)
              ├─► bool_condition      condition has type bool          (E0001)
              └─► definite_assignment every read follows an assignment (E0010)
```

## Codes

| Code | Trigger |
|---|---|
| E0001 | Non-bool condition in `if` / `while` / `do-while` / `for` |
| E0008 | `break` outside a loop |
| E0009 | Missing return at end of a non-void function, or a bare `return;` (no value) inside one |
| E0010 | Read of a local uninitialised on every path reaching the read |
| E0013 | `continue` outside a loop |

The `flow/` check runs five rules per function: `bool_condition` (E0001),
`break_continue` (E0008 / E0013), `bare_return` (E0009, non-void
functions only), `reachable_return` (E0009, non-void functions only),
and `definite_assignment` (E0010, every function). Unreachable-code
(E0021) is **not** part of this check — it is emitted earlier, during
AST → HIR lowering (see "E0021 — unreachable" below).

`return_type` and `range_check` live in `hir_checks/types/` and are their own rows
of the blocking-check table; their codes are documented on their own pages. See
[`exception-and-return.md`](exception-and-return.md) for `return_type`.

## `flow/reachable_return.rs` — E0009 (missing return)

It walks the CFG: every path of a non-void function must end in one of these (the
terminator set of `HirBlock::terminates`, `axle_hir::query::control_flow`), else
E0009:

| Terminator | Note |
|---|---|
| `return`, `throw` | |
| a call that never returns (`exit`, `panicMsg`) | the `CallReturn` stamp on the call |
| `while (true)` with no `break` | diverges |

- A nested loop keeps the `break` of its body, but not one written in its test or
  update: that one leaves the `while (true)`, which then does not diverge.
- A statement that leaves the block by itself (`return`, `throw`, a diverging
  expression statement) ends the block wherever it sits: `{ exit(1); log(); }`
  terminates exactly as `{ return; log(); }`.
- An expression statement diverges when `HirExpr::diverges` says so: a call
  stamped never-returning, or a statement-position `match` or block whose every
  arm exits. A block's diverging tail expression counts too.

```axle
fn classify(x : i32) : string {
    if (x < 0) {
        return "negative";
    }
    // E0009: missing return for the 'else' path
}

fn classify(x : i32) : string {
    if (x < 0) {
        return "negative";
    }
    return "non-negative";       // OK
}
```

## `flow/bare_return.rs` — E0009 (missing return value)

A bare `return;` (no expression) inside a non-void function emits
**E0009**. Only invoked for functions whose declared return type is
non-Unit.

## `flow/break_continue.rs` — E0008 / E0013 (break / continue outside loop)

Tracks `loop_depth` during the walk. A `break` at `loop_depth == 0`
emits **E0008**; a `continue` at `loop_depth == 0` emits **E0013**.
Both `break` and `continue` resolve only against the innermost loop.

Which part of a loop its own jumps are written in is
`axle_sema_facts::cfg::loop_parts::LoopParts`'s answer: the body alone. The
test, the update and a `for`'s init are walked at the enclosing depth, so a
jump written in one (a `match` arm in a `for` update, say) leaves the enclosing
loop, and is E0008 / E0013 when there is none — the same target codegen gives
it, since it opens a loop's `break` and `continue` blocks around the body only.

## `flow/definite_assignment/` — E0010 (init before use)

A local declared without an initialiser (`let x : i32;`) read before it
is assigned a value on **every** path reaching the read emits **E0010**.
Without this rule such a program parses and lowers cleanly, then trips an
`internal_err` in codegen (a `Direct` local with no initialiser) — an
ICE rather than a user diagnostic. The rule makes the illegal program a
clean compile-fail and keeps the codegen "must have an initialiser"
message a genuinely-unreachable invariant (`sema decides, codegen
reads`). The control-flow walk is not this rule's own: it is
`crates/2-sema/axle_sema_passes/src/hir_checks/flow/assignment_flow.rs`, the one reading of how branches, loops, `try`,
short-circuit operands and `match` arms combine assignments, shared with
`ctor_field_init` (E0740 / E0777) through the `AssignmentFacts` trait and
the kernel's `dataflow::must_assigned::MustAssigned` lattice. This directory
holds what is specific to the rule: `definite_assignment/mod.rs` (which keys
a site defines, what a read reports) and `definite_assignment/collect.rs`
(declaration / assignment collection).

The rule judges what the program wrote, so its row stands right after `ownership`, ahead of
every pass that adds a read or a store of its own:

```text
 ownership ─► flow (E0010) ─► refcount_balance ─────────► drop_insertion
                              a store over a `Shared<T>`   a name declared without a
                              gives back the old count:    value starts at null:
                              a read nobody wrote          a store nobody wrote
```

Read after them, the first refuses a valid program and the second hides an unassigned read.

The analysis is a conservative forward definite-assignment dataflow. It fires only
on a read that **no** path initialised, never on one *some* path did.

- At a branch join it keeps the **intersection** of the surviving arms (`join`
  over the `run_branch` post-states, each forked from the pre-branch `assigned`
  set).
- An arm that leaves the join drops out of it (`HirBlock::leaves_join`): it exits
  by `return`, `throw`, a never-returning call, or a terminal `break` /
  `continue`. So such an arm never drops a local the surviving arm assigned.

A loop is read through `LoopParts` (which end of the cycle runs the test,
whether the test can end the loop, where the update sits) by
`crates/2-sema/axle_sema_passes/src/hir_checks/flow/assignment_flow/loops.rs`, and walked once: the assigned set only grows along
a path, so the back edge brings nothing the entry lacks.

| Point | State it is read under |
|---|---|
| the body | the state after the test (`while`, `for`, `for-of`) or before the loop (`do-while`) |
| the `for` update, a `do-while` test | the meet of the body's fall-through and every `continue` |
| after the loop | the meet of every way out: the failing test, when the test can fail, and every `break` |

So a `while (true)` whose every `break` follows an assignment leaves it
assigned, a `do-while` body's assignments survive through its test, and a
`for` update reached by a `continue` that skipped an assignment reads the local
unassigned. A jump written in the test or the update belongs to the enclosing
loop and is recorded there. The stack of loops and the rule that picks the
frame of a jump are `axle_sema_kernel::dataflow::loop_jumps::LoopJumps`, the
same engine the ownership and closeable walks use; this walk opens a frame
around the body alone.

Which locals are tracked depends on how their type is given a value:

| Type of the local | Tracked | Why |
|---|---|---|
| a number, `bool`, `char`, `string` | yes | one store gives the whole value |
| an object, a handle, a pointer, any `T \| null` | yes | same |
| `T[]`, a function, a `Future<T>` | yes | same: before the store there is no buffer, no code, no task |
| an enum | yes | same: before the store no variant is chosen |
| a struct, a tuple, `T[N]` | no | storage of its own, which a program may fill part by part |

Address-taken locals (`&x`) are dropped from tracking.

Every branch-joining shape is handled explicitly. Statement and expression `match`
arms are **enumerated with no variant-hiding wildcard**: a new HIR variant that
introduces a join breaks the build here (a straight-line walk would
over-approximate the assigned set and mask an E0010). Beyond `If` and the loops:

| Shape | How it is played |
|---|---|
| `TryCatch` | each handler from the pre-try state (a throw may precede any try assignment): `HandlerEntry::StartOfTheBlock`, read through `ProtectedBlock::start_of_the_block`; the join keeps only locals assigned on every falling-through path; `finally` threads over it |
| `Ternary`, `Match` | a `match` joins over its arms only (lowering refuses a non-exhaustive one); an arm that exits leaves the join |
| `LogicBinary` (`a && b`, `a \|\| b`), `NullCoalesce` (`a ?? b`) | the right side is conditional: played as a branch and joined with the skipped state |
| `Defer` | checked against `assigned_anywhere`, so a read of a later-assigned local is not flagged; its own assignments do not leak |

```axle
fn f() : i32 {
    var x : i32;
    return x;                    // E0010: read before assignment
}

fn g() : i32 {
    var x : i32;
    if (cond) { x = 1; } else { x = 2; }
    return x;                    // OK — assigned on every path
}
```

## `flow/bool_condition.rs` — E0001 (non-bool condition)

Checks `if (cond)`, `while (cond)`, `do { } while (cond)`, `for (...; cond; ...)` have a `bool` `cond`. No truthy coercion: `if (0)` and `if ("")` are rejected. The diagnostic shares E0001 with the generic type-mismatch family — a dedicated code is not split out today (cf. [`../../errors/catalogue.md`](../../errors/catalogue.md) §"Every code").

## E0021 — unreachable (emitted during lowering, not by `flow/`)

E0021 is emitted by `hir_builder/stmt/block.rs::lower_stmts_with_dead_code_check`
while a block is lowered from AST to HIR: once an unconditional
terminator (`return` / `throw` / `break` / `continue`) has fired, every
remaining statement in the block gets an `E0021 unreachable_code`
diagnostic but is still lowered, so other errors on the dead tail surface
in the same compile.

```axle
fn process() {
    return;
    let x = 42;                  // E0021: unreachable
}
```

## `hir_checks/main_present.rs` — no entry point

`hir_checks/main_present.rs` requires a top-level `fn main(): i32` or `fn main(): void`
with no parameters. Without it the CLI would compile to an object file and fail
late with an undefined-`main` linker error.

| Situation | E0001 reported |
|---|---|
| no top-level `main` at all | at the file-start span |
| `main` with parameters or another result type | at its own declaration, with the shape it has |

The check is gated by `AnalyzeOptions::entry_point` (default `EntryPoint::Required`): off for stdlib modules (libraries by construction — the user binary brings its own entry point) and off for the LSP path (mid-edit sources naturally lack `main` and shouldn't drown the diagnostics view).

```axle
// no fn main, no fn at all
class Foo {}                     // E0001: this program has no `main` function
```

## See also

- [`exception-and-return.md`](exception-and-return.md) — return type compat (different E0001)
- [`../typing/nullable-narrowing.md`](../typing/nullable-narrowing.md) — reachability use for narrowing
- [`../../errors/catalogue.md`](../../errors/catalogue.md)

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A dedicated code for a non-bool condition (today E0001, shared with the type-mismatch family) | deferred split | `hir_checks/flow/bool_condition.rs`, with a new `E0xxx` in `error/code.rs` |
