# Function multiversioning — the `x86-64-v3` and `x86-64-v4` copies

**What.** A default x86-64 build targets the portable level (`x86-64-v2`:
128-bit registers, no FMA). For each vector function that would run faster
on an AVX2 + FMA host, sema appends a copy compiled for `x86-64-v3`; for each
function that holds a vector of 512 bits or more, a second copy compiled for
`x86-64-v4` (AVX-512). The original opens with one branch per copy, the v4 one
first, taken when the host runs that level.

**Why.** Most hosts have AVX2 and FMA, but a binary that requires them does
not start on the others. At the portable level an `f32x8` runs as two halves,
and an exact `.fma()` is a call into a CPU-selected runtime kernel: three
spills, an atomic load, an indirect call and a reload, per operation. The
copy makes the common host run the wide body. The rare host runs the body
the build always had, and no instruction it lacks is ever reached.

A 512-bit vector is worse off: one `zmm` register on an AVX-512 host, two `ymm`
in a v3 copy and four `xmm` in the build's body, and live state that overflows
onto the stack the narrower the target. The v4 copy gives it the register it was
written for. It is made only where a 512-bit vector exists: a 256-bit body is one
`ymm` at v3 and at v4 alike, so a second copy would only grow the binary.

**How.** Sema decides and codegen transcribes. The pass
`hir_passes::loops::simd_multiversion` picks the functions, builds each copy
and records it in `HirProgram::x86_v3_copies` or `x86_v4_copies`, which
`HirProgram::target_tier` reads as `TargetTier::X86V3` or `TargetTier::X86V4`.
Codegen reads that tier and does three things: it sets `target-cpu`, emits
`fma` inline, and lowers each switch to one byte load.

```text
fn post(src, dst, n) { body }          (holds a 512-bit vector)

        │  sema: simd_multiversion  (Optimise tier, before auto_vectorize)
        ▼
fn post(src, dst, n)                                  target_tier = Build
{   if (simd_host_runs_v4()) { return post$v4(src, dst, n); }
    if (simd_host_runs_v3()) { return post$v3(src, dst, n); }
    body                                              ← the build's level
}
fn post$v3(src, dst, n) { body' }                     in x86_v3_copies, fp_mode = Strict
fn post$v4(src, dst, n) { body' }                     in x86_v4_copies, fp_mode = Strict
                                                      body' calls the copies of its own level
        │  codegen
        ▼
simd_host_runs_v4()  ──►  load i8 @__axle_simd_cpu_level ; icmp uge, SIMD_CPU_LEVEL_V4
simd_host_runs_v3()  ──►  the same load,                   icmp uge, SIMD_CPU_LEVEL_V3
post$v3              ──►  "target-cpu"="x86-64-v3", llvm.fma inline (no runtime kernel)
post$v4              ──►  "target-cpu"="x86-64-v4", llvm.fma inline
```

## Which functions get a copy

The answer lives in `simd_multiversion::candidate::Selection`. There are two
kinds of copy per level, and one rule between the levels: no call passes by
value a vector that the two bodies split differently
(`HirProgram::passes_wide_vector` and `passes_avx512_vector`, which look through
structs, tuples, fixed arrays and nullables carried by value). The IR type is
the same on both sides, the machine convention is not, and a call that
disagrees reads registers the other side never wrote.

| A vector of | Build body | v3 body | v4 body |
|---|---|---|---|
| 128 bits | one `xmm` | one `xmm` | one `xmm` |
| 256 bits | two `xmm` | one `ymm` | one `ymm` |
| 512 bits | four `xmm` | two `ymm` | one `zmm` |

A row with two different registers across a pair of levels is a pair that may
not call each other with that vector. Hence three consequences:

- A v3 body calls v3 bodies for any vector above 128 bits.
- A v4 body calls v4 bodies for a vector of 512 bits or more. For a 256-bit
  vector it may call the v3 copy, the same register: a v4 body takes a callee's
  v4 copy when it has one and its v3 copy otherwise (`copy::call_copies` over a
  ladder of copy tables, highest level first).
- A switch opens a function only when its signature carries no vector above 128
  bits: the original is a build-level body, and the copy it enters is not.

| Copy | Entered from | Signature | Made when |
|---|---|---|---|
| v3 entry | the switch at the head of its original | carries no wide vector | the function gains from v3 |
| v3 inner | other v3 copies only, never a switch | may carry one | a v3 entry calls it with one, directly or through other v3 inner copies |
| v4 entry | the switch at the head of its original, ahead of the v3 one | carries no wide vector | the body holds a vector of 512 bits or more |
| v4 inner | v4 copies only, never a switch | may carry a 512-bit vector | a v4 entry calls it with one, directly or through other v4 inner copies |

Every v4 copy has a v3 sibling: the v4 entries are a subset of the v3 entries
and the v4 inner copies of the v3 inner ones. An AVX2 host without AVX-512 falls
through the v4 test into the v3 copy.

A function can be copied at all when every row below holds.

| Condition | Why |
|---|---|
| A free function, a static method, or a method whose receiver is its first parameter; not native, not a C export (the program entry is copyable) | A native or exported symbol is someone else's ABI |
| Not async, a closure, a template body or a carried body | Each carries a frame or calling protocol that a second body would have to share. |
| Does not throw and uses no arena | The unwind path and the arena frame are tied to one body. |
| No `own` parameter | The switch passes every parameter on. A parameter it owned would be handed over twice. |
| No `mut` struct parameter (`ParamPassing::ByAddress`) | Such a slot holds the caller's address, which `param_passing` lends by rewriting the argument. The switch is written after that pass and forwards the parameter bare. |
| Returns nothing, a `bool`, a number, a vector, or a value with no teardown (a struct of numbers, a nullable over one: `HirProgram::is_inert_value_ty`) | The switch returns the copy's answer as is. A result that needs a release decision would get that decision twice. |
| Every function it calls with a wide vector can be copied too | A callee that is not copied runs at the build's level |
| At most `limits::SIMD_MULTIVERSION_MAX_STMTS` statements | This caps how much the binary grows for one function. |

The last-but-one row makes the choice a fixed point: a function holds only if
the wide callees it needs hold. That is the kernel's conjunctive greatest
fixpoint (`dataflow::conjunctive::Requirements`), and it does not depend on the
level: a function that can be copied at all and whose wide callees hold, holds
at v3 and at v4.

Two rows of the table carry more than a cell holds:

- **A free function, a static method, or a method whose receiver is its first parameter.**
  - A method's copy is a free function under the method's `self_abi`, its `self` read as that first parameter: no method table names it, the switch passes the receiver on like any argument.
  - A constructor and a destructor are tied to the object's lifecycle and stay single.
  - The entry's prologue runs before the switch and its exit is the original's, which returns what the copy answered.
- **Every function it calls with a wide vector can be copied too.** A call into a method, a function value or an import with such a vector refuses the copy: none of them is a direct call a copy could point at another copy.
  - **For a builtin.** A builtin has no convention to disagree on: it is lowered in line, or through pointers.

What differs per level is which callees are needed
(`body_scan::CalleeWidth`: more than 128 bits at v3, 512 bits and more at v4)
and what makes an entry. The copies made, per level, are the gaining entries
plus the callees they reach (`dataflow::propagate`, run once per level over the
same fixpoint). A function that holds but that nothing enters costs nothing.

What a body must hold to gain, per level (`body_scan::BodyScan::gains_v3`, `gains_v4`):

| Level | The body holds | Gains only if it also… |
|---|---|---|
| v3 | a vector of 256 bits or more: one register instead of two halves | loops, or has at least `limits::SIMD_MULTIVERSION_MIN_LOOP_FREE_STMTS` statements |
| v3 | an exact `fma`: one `vfmadd` instead of a kernel call | nothing: even a one-line body gains |
| v4 | a vector of 512 bits or more | loops, or has at least that many statements |

The vector counts directly or inside a struct, a tuple or a fixed array
(`HirProgram::passes_wide_vector`: the state a hash threads through its rounds
is such an aggregate); at v4 the carriers are the same
(`HirProgram::passes_avx512_vector`, strictly wider than the 256-bit
`limits::SIMD_AVX2_LANE_BITS`). One definition, `BodyScan::of_stmt(..).gains`,
answers "holds wide work" here and for the outlining below.

**Wide work alone is not enough to be copied.** A copy is entered through a
call no caller of the build's level can inline, plus the switch. A body that
runs its few wide operations once per call pays that fixed cost with nothing to
spread it over, and costs more than 128-bit registers do for so little work: the
copy of a loop-free, five-operation `u32x16` kernel ran slower than the original
it replaced. An exact `fma` is exempt because, at the build's level, it is a
call into a CPU-selected kernel.

A function that is little more than loops the vectoriser rewrites on float
lanes at the copy's level gains at v3 as well (`GainingLoops::float_loops_make_up_most_of`,
over `auto_vectorize::accepted_loops`, the rewrite itself run on scratch
copies); such a loop gives no v4 copy, since the body holds no 512-bit vector
before the rewrite.

| The vectoriser rewrites a loop on… | At v3 it gains | Copied? |
|---|---|---|
| float lanes (`f32`, `f64`) | the 256-bit register, and the multiply-add a `Contract` body may fuse | yes |
| integer lanes only | the 256-bit register alone | no: the second body costs more than it gains |

The lane kind comes from the rewrite (`AcceptedLoop::lanes`, read off the
vectors the rewritten loop holds by `HirStmt::holds_float_vector`). A 128-bit
body with no `fma` and no such loop compiles to the same instructions at both
levels.

## A loop that calls an entry

An entry costs a switch and a call that no caller of the build's level can
inline, once per call. A small entry called from a loop pays them on every
iteration, and its copy gains nothing a short trip count can repay: the loop
should be entered once instead.

| The function | What the selection does |
|---|---|
| little more than loops that call an entry or hold wide work (`HotLoops::wide_or_entering_loops_make_up_most_of`; the float-lane loops are `GainingLoops`' count, which has its own admission) | becomes an entry itself, to a fixed point: its caller's loop may then call it |
| holds more than those loops | the loop moves into `<name>$loop<k>` ([Hot loops moved out](#hot-loops-moved-out)), which is little more than the loop, and becomes an entry |
| cannot be copied, or has no narrow signature | unchanged: its loop keeps paying per iteration |

A call inside the copy goes to the callee's copy, a method call included: the
copy is a free function over the same receiver, and the call already holds the
receiver first, as the switch forwards it.

LLVM's cost model prices the callee copy at each of its uses and keeps the
call, so the pass asks the fold itself (`HirFunction::demand_inlining`, the
state `@inline(always)` gives) of every copy a loop of another copy calls. The
demand is withheld from a body on a call cycle, where `alwaysinline` is an
LLVM error. The pass also compares the copy's `expanded_size` with
`limits::INLINE_HINT_STMT_THRESHOLD`, but that size is stamped by the inline
analysis, which runs after this transform, so the field still reads zero and the
comparison withholds nothing: a copy off a cycle is demanded whatever its size.

## Hot loops moved out

Copying a large function for one loop doubles it, and a function that cannot be
copied at all (it may throw, uses the arena, owns a parameter, is a
constructor) never reaches v3. `simd_multiversion::outline` runs first and moves
such a function's hot loops into functions of their own, which the selection
then copies like any other.

A loop is hot when the vectoriser rewrites it on float lanes at the copy's
level, when it already holds wide work (`BodyScan::gains`), or when it calls on
every iteration a function a switch enters ([A loop that calls an entry](#a-loop-that-calls-an-entry)).
Its form does not matter: `for … of`, `while`, `do … while`, C-style `for`.
Only the outermost hot loop of a nest moves.

The rounds run in that order: the loops that hold wide work or float lanes move
first, the selection then names the entries, and a second round moves the loops
that call one. A function that gave a loop up in the first round names the
second round's loops after the first's (`LoopMove::first_free_ordinal`: the first
`<name>$loop<k>` no function holds), so a name is minted once.

| The function | Its hot loops |
|---|---|
| copyable, and little more than its loops | stay: the whole function is copied |
| copyable, with at least `limits::SIMD_LOOP_OUTLINE_MIN_SURROUNDING_STMTS` statements besides them | move into `<name>$loop<k>` |
| not copyable | move into `<name>$loop<k>`: the loop is the only part that can reach v3 |
| a constructor or a destructor | stay: they run once per object, so a copy would cost its size and gain nothing |

What the loop touches is asked of the shared scan (`outlining::scan::Scan`,
which `branch_outline` reads too), and its captures cross the call by the shared
table (`outlining::capture`):

| The loop… | Becomes |
|---|---|
| reads the receiver of a method whose receiver is a pointer | the receiver, first, under the caller's `self_abi` |
| reads an outer local or parameter that owns nothing, or an outer local `T[]` | a borrowed parameter |
| writes through an outer local `T[]` (`d[i] = x`, or a bulk fill or copy into it) | a `mut` parameter; the write lands in the caller's array |
| writes through the elements of a `T[]` parameter of the caller (`dst[i] = x`) | the same parameter, its ownership kept: the address is copied, the elements it reaches are the caller's (`Scan::written_params`) |
| assigns one outer scalar whole (`acc = acc + x`, a `while` counter) | a parameter in and the result out: `acc = f$loop0(…, acc)` |
| reads an outer vector wider than 128 bits that can be recomputed | nothing crosses: its `let` is copied ahead of the loop in the new function |

A loop that does anything else stays where it is:

- it assigns a second outer local whole;
- it makes a write the call could not carry back (a fixed `T[N]` is passed by value, a value receiver is copied, a parameter assigned whole is the caller's binding);
- it touches a `mut` struct parameter, or `self` where the receiver is one: the call that replaces the loop is written after `param_passing` and would forward the parameter bare where the slot expects the caller's address;
- its anchor (`HirLoop::anchor`) names another loop of the body too;
- it reads an outer vector wider than 128 bits that cannot be recomputed (next section), which would put the vector in the signature and keep the new function from being an entry;
- it does something the scan refuses (a `return` or `throw` out of the loop, an `await`, a closure).

The locals the loop declares move with it under their ids, and its nodes keep
theirs: they move, none is copied. Because the pass runs before
`auto_vectorize`, the rewrite finds the loop in its new function and plans it for
that function's level.

### What the new function knows of its arguments

A moved loop has one caller (`HirFunction::split_from`), so what the caller
knows of an argument holds for the parameter it became. Two facts cross the call,
each a field the outlining writes once and the bounds proofs read:

| Fact | Written by | Read by |
|---|---|---|
| the element count of a `T[]` argument (`HirFunction::entry_buffer_counts`, parameter → count) | `outline::plan` reads the caller's `BufferCounts` for each array capture, and `outline::apply` stamps the new function through `set_entry_buffer_counts` | `BufferCounts::of_function`, whose readers are listed below the table |
| the first value of a carried counter | `outline::apply` reads the literal the caller declared it with, when that `let` is the statement just before the loop | the new function's own `let`, which starts at the literal instead of at the parameter |

The readers of `BufferCounts::of_function`:

- `len_source`: a `Param` receiver reads `Const(n)` like a local with a declaring count;
- `auto_vectorize`'s guard question: a literal span inside the count owes no precheck.

The literal start matters because the vectoriser asks for a literal start before it restates a guard, and a counter read from a parameter has none.

The count is a fact about the call, so it is sound under two premises, both held
by the one door (`BufferCounts`):

- **The caller never re-binds the local.** The door reads the caller's whole body,
  the loop included, before the loop leaves it: a local re-assigned anywhere (or
  borrowed by address) answers `Rebound` and nothing is stamped. A parameter the
  caller itself received a count for passes it on the same way.
- **The new function never re-binds the parameter.** The grant is true at entry
  only, so the door answers `Rebound` for a parameter the body assigns or takes
  the address of, as it does for a local.

A count is stamped for a dynamic `T[]` capture only: a fixed `T[N]` is copied
across the call and carries its length in its type. A copy of the moved function
(`$v3`, `$v4`) is a clone and carries the same count, since its one caller is the
switch of the original, which forwards every parameter. The field is not
persisted: it is a fact about one program's call.

### A wide vector the loop reads is defined again

The common kernel declares its constants once and reads them in the loop:

```text
let kk : f32x8 = f32x8.splat(k);                 caller keeps this declaration
while (i + 8 <= n) { … fma(kk, ones) … }
        │
        ▼
fn post$loop0(…, k, …) {
    let kk : f32x8 = f32x8.splat(k);             copied: fresh node ids, same local id
    while (…) { … }
}
```

`outline::remat::Rematerialisation` decides which wide locals may be copied. The
shape is `HirExpr::is_recomputable` (`axle_hir`), the bindings are sema's:

| The definition | Copied when |
|---|---|
| the `let` | immutable, with an initialiser |
| its initialiser | a `splat` or a literal lane list whose operands are literals, reads of bindings and scalar conversions of them (a checked narrowing traps and is not one) |
| an operand that is a local | an immutable `let` with an initialiser; it crosses the call as an ordinary borrowed capture |
| an operand that is a parameter | not `mut`, and the body never writes it or takes its address |

Anything else refuses the loop as before: a call, a load, an index or a field in
the initialiser, a mutable operand, a wide parameter, a vector that is itself
built from another wide local. The copy is a clone under the same local id; the
caller keeps its declaration and may read the vector after the loop, and each
loop that reads it takes a copy of its own.

When the build has no upgrade to switch to, nothing is copied:
`SimdCapabilities::runtime_upgrade` is `RuntimeUpgrade::None`. That is the case
for a `-C target-cpu=x86-64-v3` or `native` build on an AVX2 + FMA host, for a
build whose features already name `+avx2,+fma`, and for AArch64.

A path that
never asked for capabilities (tests, the editor) uses the baseline and also
gets no copy. The pass is in `SPAN_REWRITING`, so the editor preset turns it
off anyway.

`RuntimeUpgrade::X86V3` is the whole ladder: a build below v3 can
carry both copies, and `SimdCapabilities::upgraded` and `upgraded_v4` answer
what each executes.

## Why a function was or was not copied

Every function that holds wide work, and every function a copy exists for, files
one line per level under the subject `cpu level copy`
(`axle why --function <name>`, `axle build --emit=decisions`). A function with no
wide work and no gaining loop is no candidate and files nothing.

| Verdict | Filed when |
|---|---|
| applied, `CopyRepaysItsCall` | wide vectors in a body that loops or is long enough to spread the call |
| applied, `CopyExecutesFusedMultiplyAdd` | an exact `fma`, whatever the size |
| applied, `CopyHoldsFloatLoops` | the vectoriser's float loops make up most of the body |
| applied, `CopyCalledWithAWideVector` | a copied function hands it a wide vector: an inner copy |
| applied, `CopyHoldsAvx512Vectors` | the v4 copy of a body holding a 512-bit vector |
| applied, `CopyCallsACopyInALoop` | a loop of the body calls a copied function on every iteration: entered once, its copy calls the callee's copy; at v4 too, for a v4 entry that holds no 512-bit vector itself |
| declined, `WideWorkBelowTheCallCost` | wide work, no loop, fewer statements than the floor |
| declined, `BodyCannotBeCopied` | a clause of `Candidate::refusal`; the detail names it |
| declined, `WideCalleeCannotBeCopied` | it hands a wide vector to a body no copy can stand for |
| declined, `NoCopiedCallerEntersIt` | its signature carries a wide vector and no copy calls it |

The refusal is asked in that order: the function's own clauses, then what it
hands on, then its signature, then the call cost, so the line names the first
premise the reader has to change.

Each line ends with the evidence it rests on, in the program's own terms: the
first wide type found (`holds f32x8`), an exact `fma`, whether the body loops or
how many statements it has against the floor, and for an inner copy the copied
function that hands it the wide vector. A function holding a 512-bit vector
files its v4 line too, refused or applied, and so does every function a v4 copy
exists for: each level's line names the rule that earned the copy at that level
(`CalledWithAWideVector` for a v4 inner copy, `CallsACopyInALoop` for a v4 entry
made for its loop), because a verdict at one level is not the other's. The
filing is `journal::SelectionJournal`.

A build with no fused multiply-add of its own holds every function of the program
to one rounding per operation (`contraction.rs`), so a copy that has the unit
answers the bits the build does. The step changes functions that have no copy, so
it is filed once against the program under the subject `float contraction`, as
`FusionForbiddenForTheCopies`, and names the first function, by id, the
`x86-64-v3` level enters. A program that earns no copy files nothing, and so does
a build with its own fused multiply-add unit.

A hot loop is journalled under its own subject, `hot loop move`, filed against
the loop's anchor node:

| Verdict | Filed when |
|---|---|
| applied, `HotLoopLeftForACopy` | the loop moved into `<name>$loop<k>`, which alone is entered by a switch |
| declined, `HotLoopCannotLeave` | the loop stays; the detail names why it is hot (float lanes, wide work, or the entry it calls), the premise it broke down to the local or parameter, and why the whole function cannot be copied instead |

The premises are `LoopStays` (`crates/2-sema/axle_sema_passes/src/hir_passes/loops/simd_multiversion/outline/stays.rs`):

- a construct the new function cannot stand for (`RunRefusal`, named by the scan that refused it);
- a cleanup of an outer local;
- a receiver the call cannot lend;
- several outer scalars assigned whole, of whatever type (a call returns one);
- a carried value that is not plain;
- a parameter or outer local that owns storage, is passed by address, is wider than 128 bits or is written.

A loop that rides the whole copy of its function files nothing.

## What the pass costs the compiler

The pass is built so a program pays for what it gets:

| Question | Asked |
|---|---|
| does a body hold wide work, or a loop the vectoriser rewrites on float lanes? | once per function, with the skips listed below the table |
| the probe itself (`auto_vectorize::accepted_loops`, the rewrite on scratch copies) | once per body, kept in `gaining::GainingLoops` for the outlining and the selection, and forgotten for a caller that lost a loop |
| could this function move a loop, or be little more than its loops? | from the shape first (`outermost_loop_sizes`); the probe only when the shape leaves it open |
| the whole-program stamps the copy rules read (`may_throw`, `arena_usage`, `template_body`) | not at all for a program with no candidate, and not again when `branch_outline` derived them and no row since changed a body |

What the cells above leave out:

- A body without a loop skips the probe (`HirBlock::holds_loop`), and so does one with no `f32` or `f64` expression at any depth (`HirBlock::holds_float_value`), which a loop that only copies or converts floats still holds.
- `body_stamps::ensure` is the check behind the stamps row: the bit those rows clear unless they declare they keep it.
- A `$loop` function needs no stamps derived for it, its scan having refused every throwing call and every arena allocation.

## The copy answers what the original answers

The bodies must not disagree. Otherwise a program's output would depend on
the machine it runs on.

| Operation | At the build's level | In a v3 or v4 copy | Same bits? |
|---|---|---|---|
| `a.fma(b, c)` | runtime kernel, one rounding | `vfmadd`, one rounding | yes |
| `v.sum()` / `max` / `min` on floats | halving tree | the same tree | yes |
| `a * b + c` under the default `FpMode::Contract` | two roundings (no FMA unit) | **would** fuse to one | made yes: every function of the program is `FpMode::Strict` |
| any float op under `@float(fast)` | the program accepted a host-dependent answer | | not required |

The `Contract → Strict` step is the one cost a copy pays for agreement, and
it is taken by **every** function of a program that has a copy, not by the
copy alone: a callee the copy inlines keeps its own mode, and its `a * b + c`
would fuse under the copy's FMA unit while the original rounds twice.

The
original has no FMA unit, so the step changes none of its bits. A build with
its own FMA unit fuses in the original too and keeps `Contract`.

Code that
wants the fused answer writes `.fma()`, which is exact at every level and fast
at v3 and v4.

## The switches

`simd_host_runs_v3()` and `simd_host_runs_v4()` are builtins
(`fn_name::SIMD_HOST_RUNS_V3`, `SIMD_HOST_RUNS_V4`). No source can spell them:
sema inserts them, and codegen lowers both through one function in
`builtins::cpu_level`, parameterised by the level the row names.

Their answer is the byte `__axle_simd_cpu_level`
(`abi::symbol::SIMD_CPU_LEVEL`), compared with `limits::SIMD_CPU_LEVEL_V3` or
`SIMD_CPU_LEVEL_V4`. Two rows over one lowering, not a builtin taking the level
as an argument: the level is a fact of the row, and an argument would make
codegen read a literal off the HIR.

An original that has both copies opens with the v4 test and then the v3 one,
so a host at both takes the wider copy; an AVX2 host without AVX-512 fails the
first test and takes the second.

| Who | What |
|---|---|
| `__axle_simd_init` (runtime) | Writes the `CpuLevel` ordinal after `cpu_features::detect_host`. It runs first in `main` whenever `uses_simd` is set, and the pass sets it. |
| the byte's initial value | `0`: a read before the probe takes the build-level body, which runs everywhere. |
| `AXLE_SIMD_LEVEL` (`runtime_env::SIMD_LEVEL_ENV`) | Caps the recorded level; it can only lower it. `2` runs the v3 copies on an AVX-512 host, `1` the build-level body on a v3 host. |

A copy calls the copies of copied callees directly
(`simd_multiversion::copy::call_copies`). A call tree of one level therefore
never re-reads the byte.

LLVM does not inline a copy into a caller of another level, because the callee's
features are not a subset of the caller's. The branch stays one load and one
predicted jump per entry and level.

## Invariants

- A copy is pushed through `HirProgram::push_function`, and its node ids are
  fresh (`refresh_block_ids`). No two bodies share a `HirNodeId`, so no table
  keyed by node id can answer one body with a fact proven for another.
- The pass runs before `run_analyses`. A copy is then stamped like any other
  function: call effects, drops, ranges.
- `x86_v3_copies` and `x86_v4_copies` are program-level sets, like the other
  derived tables, disjoint, and read through `HirProgram::target_tier`. No
  stdlib blob carries a copy, because the pass is a build-level transform and
  the stdlib is compiled at the baseline.
- No call between two levels carries a vector the levels pass in different
  registers (the table above). This is the one invariant whose breach is
  silent: same IR, different registers, a wrong answer that depends on the
  host.
- `with_target` (codegen `functions::declare`) sets `"target-cpu"` to
  `x86-64-v3` or `x86-64-v4` on a copy, and `"target-features"` to what the
  build switches **on** (`features::enabled_features`). A feature the build
  enables is a demand on every host, so the copy may assume it too. A feature it
  disables describes the level the build was held to: inherited, it would undo
  the copy.
- `relabel_defs_as_*` (kernel `link`) strips CPU attributes only from the
  stdlib module it links in. A copy lives in the program's module and keeps
  its attributes.

## Guards

| Guard | Holds |
|---|---|
| `simd_multiversion::tests` | the cases listed below the table |
| `simd_multiversion::tests` (`moved_loop_knows_the_count…`, `moved_counted_while_starts_at_the_callers_literal`) | a throwing function's float loop over a `new f32[64]` local moves with the count `64` on its parameter, and with none when the caller re-binds the local; a moved counted `while` is still a loop the vectoriser accepts |
| `axle_hir_facts` `counts` tests, `len_source` tests, `auto_vectorize::bounds` and `auto_vectorize::tests` (`granted_param…`) | the door answers a granted parameter and refuses a re-bound one; `len_source` reads `Const(n)` through a granted `Param`; a literal span inside the grant owes no precheck and a span one element past it still does |
| `axle_hir` `query::recomputable` tests | which expressions are recomputable: constructors over literals, reads and scalar conversions; never a load, a call, a field or a trapping cast |
| `compile_pass/simd/multiversion_rematerialised_splat_agrees.axle` | a throwing function whose loop reads two outer `f32x8` splats: the moved loop's copy holds the inline `fma`, and both bodies give the fused `-e²` |
| `axle_hir` `vector_abi` tests | which types carry a wide vector, and which a 512-bit one, across a call; `target_tier` reading v4 before v3 |
| `compile_pass/simd/multiversion_v4_tier_agrees.axle` | a `u32x16` function with a 512-bit inner callee and an `f32x8` `fma` function, answering the same exactly under the host's level, `AXLE_SIMD_LEVEL=2` and `=1` |
| `compile_pass/simd/match_arms_yield_vector_value.axle` | `apply` takes and returns `f64x4` by value: an inner copy that only `main`'s copy calls, so every call carrying the vector stays at one level (it answered 1 instead of 0 when the switch opened `apply`) |
| `compile_pass/simd/multiversion_entry_and_inner_copies.axle` | the entry copied, an `f32x8 -> f32x8` inner copy, both bodies answering the same |
| `axle_common::target::features` tests `test_from_target_runtime_upgrade_exists_only_below_x86_64_v3`, `test_upgraded_v4_is_the_avx512_copy_or_the_build_itself` | which builds carry an upgrade, and what the v4 copy executes |
| `axle_runtime::simd_dispatch` tests `test_cpu_level_ordinal_matches_the_v3_constant_and_the_ladder`, `test_at_most_lowers_a_v4_host_one_rung_per_ordinal_and_never_raises` | the byte's scale agrees with the constants the switches compare against; `AXLE_SIMD_LEVEL` `2`, `1`, `0` lower an AVX-512 host to v3, v2, baseline |
| `axle_codegen` `declare` test `test_tiered_copies_are_stamped_with_their_own_cpu_not_the_builds` | a copy carries its tier's CPU, a body of no tier the build's |
| `axle_cli` tests `simd_isel_asm` and `simd_capabilities_from_target_ir` | the build's own CPU and lane width are read in every function but the `$v3` and `$v4` copies, which are compiled for their level on purpose |
| `axle_cli` test `simd_multiversion_ir` | the IR cases listed below the table |

What `simd_multiversion::tests` holds:

- the copy and its tier, the switch, the entry copied and still the one entry,
- an inner copy for a wide signature with no switch, a wide call into an uncopyable body refusing its caller,
- the `Strict` step taken by every function (and left alone by a build with FMA), copies calling copies, no copy without an upgrade,
- a method's free copy over its receiver, the hot loops of a large `main` and the `while` loop of a throwing body moved out and copied,
- a loop reading an outer 256-bit `splat` moved with the declaration copied, and left in place when the operand is mutable or the vector is loaded,
- a struct of numbers returned by a copy, wide state threaded through a struct counted as gain,
- a loop-free wide body under the statement floor left whole and the same body at the floor copied, a loop-free `fma` body copied whatever its size;
- a `u32x16` function with a v3 copy and a v4 copy each in its tier and the v4 test ahead of the v3 one, an `f32x8` function with no v4 copy,
- a 512-bit signature called only from bodies of its own level, a v4 body calling the v3 copy of a 256-bit callee;
- a function that is little more than a loop calling an entry entered itself, the same loop of a large function moved out, a method call pointed at the callee's copy,
- a loop calling an uncopied function leaving its function whole, the callee copy demanded inline and a recursive one left alone,
- the journal rule, the evidence each verdict cites, a v4 refusal filed, an inner copy naming its caller,
- the filed verdicts equal to the stamped copies, a hot loop that moves and one that stays with its premise named by binding.

What the `axle_cli` guards hold:

- `simd_isel_asm` and `simd_capabilities_from_target_ir`: the baseline asm guard also holds that `ymm` appears in a copy, so the scoping is not vacuous.
- `simd_multiversion_ir`: definitions with their `target-cpu` (v3 and v4, each read off its own attribute group), inline `llvm.fma` in the copy, the entry and an inner copy, the v4 test ahead of the v3 one, no `f32x8` v4 copy, no copy on a v3 build, and every sample passing under the host's level, `AXLE_SIMD_LEVEL=2` and `=1`.

## Limits

| Item | State |
|---|---|
| A build already at `x86-64-v3` (`--target-cpu x86-64-v3`, `native` on an AVX2 host) | Gets no v4 copy: `runtime_upgrade` is `None`, so nothing is switched. |
| A v4 copy of a function whose only 512-bit work is a loop the vectoriser rewrites | Not made: the selection reads the vectors the body holds before the rewrite. The rewrite still plans a v4 copy's loops at 512 bits. |
| Some cores execute 512-bit operations at 256 bits | The copy is still correct there; the gain is whatever the core gives. |
| An AArch64 SVE copy | Not made; the AArch64 baseline is NEON, which every host has. |
| `auto_vectorize` and the copy | Done by order. `simd_multiversion` runs before `auto_vectorize` |
| A hot loop reading an outer 256-bit vector | Moved when the vector is a pure `splat` or lane list over bindings that never change; otherwise not moved |
| A method reached through a vtable or a trait | Its body is copied like any method, and the switch at its head enters the copy; a wide vector passed to or from it refuses its callers, since only a direct call can be pointed at a copy. |

Details of the rows above:

- **`auto_vectorize` and the copy.** A loop the vectoriser rewrites on float lanes at the v3 level (`auto_vectorize::accepted_loops`, the rewrite itself on scratch copies) counts as gain; an integer loop does not.
  - The rewrite then plans each body for the level it runs at: 256 bits in a v3 copy (`SimdCapabilities::upgraded`), 512 in a v4 copy (`upgraded_v4`), the build's 128 in the original and in any function not copied.
- **A hot loop reading an outer 256-bit vector.** Its `let` is defined again in the new function. Not moved when it is a parameter, a load, a call result or built from a mutable operand: the vector would cross the two levels by value.

## See also

- [`cpu-dispatch.md`](cpu-dispatch.md) — the probe, `CpuLevel`, the `fma` kernels
- [`target-features.md`](target-features.md) — `SimdCapabilities` and `RuntimeUpgrade`; `upgraded` and `upgraded_v4`
- [`builtins/arithmetic-and-reduction.md`](builtins/arithmetic-and-reduction.md) — the exact `fma` and the reduction tree
