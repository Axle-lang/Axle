# IR control-flow regions — how each shape opens, seals and why

**What.** The regions of `axle_codegen_llvm_kernel` that give a control-flow shape one door: a diamond's φ join, a counted loop, a loop's blocks, the predicate a branch tests, the two-way, chained and tag-dispatch branches, a hot path with a shared fallback, and a function the compiler synthesises mid-lowering.

**Why.** Each shape has a way to be written wrong that no verifier reports at the site: a φ keyed on the wrong block, a switch emitted in the wrong block, a helper that returns the caller's insertion point to the wrong place. A region answers those questions once.

**How.** A region opens by appending its blocks and emitting the branch, the caller fills the arms, and a seal or close emits the join. A region is `#[must_use]`, so a region left open does not compile. Predicates are a type of their own, so a branch can only test a truth.

## `diamond` — the φ-join every region shares

`Diamond::seal` joins a 2-way split with a φ, handling the three live shapes —
both arms live, one, neither.

It is **not a door**: it is `pub(crate)`
(`crates/3-codegen/axle_codegen_llvm_kernel/src/regions/diamond.rs`), and every
caller reaches it through a region — `CondBranchElse::seal`, `CondGuard::seal` /
`CondGuard::seal_cond`, and `NullGuard`'s pair, each documented under its own
`cond_branch` section below.

`FastPath::otherwise` hands back a `CondBranchElse`, so the hot-path shape seals
through the same one. A back end names none of them.

The split is the point. Which shapes a φ can have is a property of LLVM and is
written once here; *which blocks the arms actually end in* is a property of the
lowering, and it is the half a hand-rolled copy gets wrong (see `cond_branch`
below for the three ways). Handing `Diamond::seal` an `(value, exit_block)`
pair directly is exactly the mistake the regions exist to remove, which is why
no caller outside this crate can.

## `counted_loop` — `for i in 0..bound`

Five blocks, two branches and an induction variable, as one value. The counter
slot is the caller's, because where a stack slot is allocated is a rule the
back-end owns: a walk may itself run inside a user loop, and only an entry-block
alloca survives that without growing the frame once per iteration.

`open` leaves the builder in the body with `iv()` live; `close` emits the latch
and reaches the exit. `#[must_use]`, because an open loop that is never closed
is a body with no way back.

## `loop_skeleton` — the blocks a source loop runs through

`LoopSkeleton::open` appends header, body, the optional update block and exit,
in that order, and wires nothing. It is not a `CountedLoop`: there is no counter
slot and no latch, because a `while`, a `do-while`, a `for` and a range loop
each branch their own way.

What they share is the order the blocks exist in; appended as each predecessor
wants them, they would read in emission order, which dumps as a different loop.
The door refuses an open on a terminated block, or on no function, before the
first append, so a refused open leaves the function as it found it.

`update: None` appends no block.

## `compare` — the relation, and how the operands are read

LLVM packs two decisions into one token: `slt` and `ult` are the same relation
over the same bits, and the letter is a claim about the operands that nothing
checks. A wrong one verifies — a negative index read unsigned is a huge
positive that passes an upper-bound test — and nothing between there and the
binary says a word.

`IntCmp` splits them. Only an ordering carries a `Signedness`, because only an
ordering has one; equality is a single instruction either way, and a door that
asked for a reading there would be asking for an answer it discards. `FloatCmp`
is the same split over the axis floats have instead: one variant per source
operator, each carrying the NaN answer that operator means, since `==` answers
false on a NaN and `!=` answers true.

`Signedness` is one name for the question the counted loop's bound, the window
guard and every ordered comparison all ask. They pass the same value through,
so a reading proven at one door is the reading another reads.

## `cond` — the `i1` a branch is allowed to test

LLVM spells a predicate and an integer the same way — both are `iN`, and `br`
accepts any `i1` — so nothing in the type system stops a caller branching on the
low bit of a truncated `i64`. That is not a predicate; it is whatever the bottom
of some arithmetic left there. The IR verifies, the program runs, and it takes
the wrong arm exactly on the values where the low bit and the comparison
disagree.

`Cond` makes it unwritable instead of discouraged.

It is minted only by operations that *produce* a truth — `int_compare`,
`float_compare`, `ptr_compare`, `is_null`, `is_not_null`, `const_bool`, the
overflow bit of `call_overflow_intrinsic` — and consumed by the ones that need
one: `cond_br`, `select`, `guard_split`, and every region built on them.

There is no conversion from an integer, because no operation on integers
*produces* a truth: the ones that look like it (`and`, `trunc`) produce a number
the caller then interprets, and interpreting is what the type exists to stop
being implicit.

Boolean combination stays inside the type — `cond_and`, `cond_or`, `cond_not` —
for the same reason: the combination of two truths is a truth, and sending the
caller through the integer `and` would be the one place the type could be
laundered without writing a word that reads wrong. They are branchless: the
short-circuiting `&&` of the source language is two blocks and a φ, not these.

`Cond::assume` is the one door in from outside, and it is named for what it is.
Four guarantees, each made elsewhere, can stand behind a call:

| Ground | Where the `i1` comes from |
|---|---|
| a `bool`-typed HIR expression | sema typed it and the mapper made it `i1`; reached through `ProgramCodegen::lower_cond` |
| a runtime callee | its ABI declares it answers `i1` |
| an LLVM intrinsic | `vector.reduce.or` over a mask |
| a layout | the present flag of a tagged nullable is field 0, and the struct type says `i1` |

`lower_cond` states the first assumption once rather than at each `if`, loop and
guard.

`as_int` is the way back out, for the paths that *store* or *return* a predicate
rather than branch on it — a `bool` local, a `bool` return, a call argument. It
answers the same `i1`: an operation wanting a wider integer still has to widen
it, which is the cast it would have needed anyway.

When both arms of a guard are predicates, `CondGuard::seal_cond` and its
`NullGuard` twin answer a `Cond` rather than the union. There is no type
argument either: a predicate's is `i1` and nothing else. That closes the last
place a region hands out less than it knows. Passing the seal's answer through
`Cond::assume` would use the door meant for facts the kernel *cannot* see, for
one it has just held.

`select` and `blend` are separate for the same reason the type exists. LLVM
spells both with `select`, but a vector mask answers per lane and has no arm
taken or skipped — it is not a predicate, so it cannot be a `Cond`, and letting
one operation accept both would put the conflation back.

## `cond_branch` — the two-way branch on a condition

`CondBranch::open(cond)` appends the three blocks, emits the `cond_br` and
positions the builder in the `then` arm. `otherwise(fb, value)` seals that arm
and hands back a `CondBranchElse` with the builder in the other one, and only
that closes: `seal(ty, else_value, label)` for the φ, `close()` for a region
that produces nothing.

Two types because there are two states, and the second is reachable only
through the first. A caller cannot close a region whose first arm it never
sealed — there is no value of the right type to call `close` on — so the "what
if `otherwise` was skipped" case has no runtime answer to get wrong, and the
one-armed shape is `CondGuard`'s alone.

`Diamond::seal` already owned the φ's live-shape cases — two live arms, one, or
neither. What `CondBranch` adds is the pair of exit blocks that φ is keyed on,
and that is the half a hand-rolled copy gets wrong:

| mistake | what LLVM reports |
|---|---|
| the φ names the arm's **entry** block, but the arm opened control flow of its own and ends elsewhere | a φ whose incoming block is not a predecessor — a malformed function |
| an arm that `return`ed is still given a branch to the join | a block with two terminators |
| an arm that `return`ed is still given a φ incoming | a φ operand with no reaching edge |

None of the three is visible at the arm. No region here asks the caller for a
block: one `FnBuilder::branch_to_with` reads the builder's position when the
arm is sealed, which is by construction the block the arm ends in, and answers
a `BranchOutcome` — an arm that terminated itself reads as the dead outcome,
with no edge and no value. All three regions call it, so they cannot answer
that question differently.

The condition, the values and the branch stay the caller's. The branch is
handed back by `CondBranch::branch` for a caller with a weight profile to
attach, the way `NullGuard::branch` does: which side is hot is a fact about the
program, and the kernel has none.

`CondGuard` is the one-armed form — `open` / fill / `close`, two blocks, no φ,
or `seal` for the version that answers a question. Two blocks and not three:
its skip edge branches straight to the join instead of through an empty `else`,
which LLVM would remove but a reader of a `-O0` dump would still have to
account for.

Which edge runs the work is a `GuardedEdge`, not a positional `bool`: at a call
site `true` says only that somebody chose, and a guard opened on the wrong edge
produces IR that verifies and runs the wrong body — the one failure here that
nothing downstream reports.

`NullGuard` is that guard with its condition and its edge already chosen
(`is_null`, `WhenFalse`), and it carries no mechanism of its own. A null test
reads as "skip when null", so spelling it `WhenTrue` would need an `xor` in the
IR for a symmetry nobody reads.

Because the three share one implementation, the refcount increment's valueless
region and the decrement's value-producing one are the same code with the same φ
rules — which keeps the decrement from tracking its own φ predecessor by hand.

## `fast_path` — a hot path whose preconditions share one fallback

`FastPath::open(fb, labels)` appends the fallback and the join and leaves the
builder where it is; `require(cond, next)` appends `next`, emits the `cond_br`
that reaches it when `cond` holds and the fallback otherwise, and positions the
builder in `next`.

`otherwise(fb, value)` seals the hot path, moves the fallback behind it, and
hands back a `CondBranchElse` positioned in the fallback. That region is the
one that closes the shape: its `seal(fb, ty, else_value, label)` joins with the
φ, and its `close()` joins without one.

At one precondition that is exactly `CondBranch`. Past one it is not, and the
difference is why the sites that need it cannot use a two-way region: the second
test lives *inside* the first's then-arm, after work the first made safe, and
its false edge has to reach the region's `else` block.

A two-way region hands that block out only through `otherwise` — deliberately,
because an arm branching into its sibling is how a join ends up with a
predecessor nobody planned for. So the fallback is named once, at the open, and
every test routes to it by construction rather than through a block each step
carries down.

`__string_clone` is the shape: three preconditions — a non-null source, a
payload under the allocation ceiling, an allocator that answered — and one slow
block that is the runtime shim, which owns the out-of-memory contract.

The blocks are re-ordered at the close. The fallback has to exist before the
first test can branch to it, so it is appended first and every later step lands
behind it; left that way the dump opens on the cold block and reads backwards.

`otherwise` sinks the fallback and the join behind the hot path, so the listing
is the order control takes. That is invisible to `verify()` and to every
assertion about the CFG, which is why it is held by a test on the block order
itself.

Each `require` answers the branch it emitted, the way `CondBranch::branch`
does: which edge is cold is a fact about the program — an exhausted arena
chunk, a null string argument — and the kernel has none.

## `GuardChain` — several tests that share one hit block

`GuardChain` (`cond_branch/guard_chain.rs`) is the shape of an **or-pattern**: each test runs only while every earlier one failed. A sub-pattern may dereference the subject, so folding the tests into one block would evaluate all of them.

```text
  test 0 ──fail──▶ test 1 ──fail──▶ … ──fail──▶ miss ──▶ join   φ = unmatched
    │hit             │hit
    └───────────────▶└──▶ hit ────────────────────────▶ join   φ = matched
```

`open` appends `hit`, `miss` and `join`; `test(cond, index)` emits `cond ? hit : next test` and leaves the builder in that next block; `seal` routes the last failure to `miss` and answers a `Cond`. A link on a terminated block is refused before anything is appended. The match-pattern lowerer (`expr/match_pattern.rs`) is the caller.

## `tag_switch` — the `n`-way branch on a tag

`TagSwitch::open` remembers the block the builder sits in and appends the
continuation; `arm(tag)` appends a case block and positions the builder in it;
`close(default)` emits the `switch` **in the remembered block** and leaves the
builder at the continuation.

Three things go wrong when the shape is written by hand, and none of them is
visible in the source:

| mistake | what LLVM reports |
|---|---|
| the `switch` emitted in the last case rather than the block that dominates them | a malformed function — the cases are unreachable |
| a case block left without a branch to the continuation | a block with no terminator |
| a branch added to a case that already returned | a block with two terminators |

All three are reported by `verify()` far from the site that caused them, which
is the argument for one copy. The tag constants stay the caller's — only it
knows whether a case is a discriminant, a class id or an exception tag — and so
does the default arm: what an unmatched tag *means* is the dispatch's decision,
not the kernel's.

### `tag_routes` — the same branch, to blocks that already exist

`TagSwitch` appends one block per tag. A `try` holds its handlers already, and
many classes lead to one of them: `TagRoutes::on(tag)` files `(value, target)`
pairs and `close(otherwise)` emits the `switch` where the builder sits. A value
filed twice keeps its first target, so filing the clauses in source order is
what makes the first `catch` win; two cases of one value would not verify. `route_unless_taken(value, target)` files one value under the same rule.

## `synth_fn` — a function the compiler invents, mid-lowering

A spawn thunk, a function-value adapter, a join-resume state machine: none of
them is in the source, each is built while a lowering is part-way through a
caller's body, and each is finished before that body resumes. `SynthFn::open`
takes a `SynthFnPlan` — symbol, signature, entry label, named rather than three
positionals of which two are strings that nothing would catch transposed.

Two properties, and both fail silently without the region.

**The caller's insertion point comes back.** `open` remembers the block the
builder was in and `close` returns to it. Forgotten, the caller's next
instruction lands in the helper's body: the lowering continues, the module
verifies, and the program computes something else. Nothing goes red — which is
why `close` consumes the region and the type is `#[must_use]`, so dropping one
instead is a compile error.

**The helper is never externally visible.** `Internal` linkage is decided here
rather than at each site, because the failure is not local: an `External` helper
survives `globaldce`, is interposable, and collides with the same-named helper of
another module.

What the region opens is the entry block and nothing else. The body is the
caller's to emit and to terminate, since what a synthesised function computes is
exactly the part the kernel cannot know.

Guard: the region tests under `crates/3-codegen/axle_codegen_llvm_kernel/src/tests/`.

## See also

- [`ir-builder.md`](ir-builder.md) — the builder every region is opened on, and the guard that refuses a region that cannot be built.
- [`ir-emission.md`](ir-emission.md) — the module, call and attribute doors a region's blocks are filled through.
- [`../../codegen/pipeline/ir-kernel.md`](../../codegen/pipeline/ir-kernel.md) — the region table from the codegen side: which lowerer takes which region.
- `crates/3-codegen/axle_codegen_llvm_kernel/src/regions/` — implementation.
