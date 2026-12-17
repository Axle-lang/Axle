# Auto-vectorize — sema rewrite + `@vectorize` + loop hints

**What.** How a scalar loop becomes a vector loop: a rewrite in sema for counted loops whose iterations are independent lanes, and loop hints that hand the rest to LLVM.

**Why.** LLVM's cost model does not always vectorise a loop the program can prove safe. The rewrite makes the vector form certain for the shapes it covers, and the hints let the programmer force the decision elsewhere.

**How.** The pass is two translations around one engine. The *entry door* describes a `for … of` loop in the engine's vocabulary; the engine
([`axle_sema_kernel::vectorize`](../overview/kernels/vectorize.md)) answers with a plan or a refusal; the *exit door* builds the plan as HIR. Any loop the engine refuses gets a `!llvm.loop` hint, and LLVM decides.

> **STATUS** : PARTIAL — the sema rewrite covers same-index and constant-offset
> element-wise stores, reads of whole records at a constant stride, `let`
> temporaries, conditional values (a ternary, an `if … else`, a `match` over an
> integer), integer conversions and the packed float ones, shifts by a shared count, `%` by a
> literal, float negation and the reductions listed below, over a
> `for … of` range or a counted `while`; shifted-index stencils over aliasing
> buffers stay scalar. See the status table in
> [`README.md`](README.md) and [`## Limits`](#limits).

Axle vectorises along two complementary paths:

1. **Sema rewrite (`hir_passes::loops::auto_vectorize`).** A recognised loop is
   rewritten **in sema** into vector loops plus a remainder. The whole decision
   is the engine's; the pass holds no second opinion on whether a loop
   vectorises.

2. **LLVM-delegated hints.** Every other loop keeps the previous behaviour: sema
   stamps a `LoopUnrollDirective` (`hir_analyses::loops::loop_unroll`) that
   codegen translates into `!llvm.loop.*` metadata, and **LLVM's** loop pipeline
   decides. This is the fallback for everything the rewrite leaves scalar.

Explicit SIMD remains available through the typed builtins
([`builtins.md`](builtins.md)).

## The two doors and the engine

```text
  HIR  for i of lo..hi { … }
        │
        ▼  enter   (hir_passes/loops/auto_vectorize/enter/)      the one door in
  vectorize::Loop      accesses at a constant offset · invariants · lane-wise ops
        │              `let` temporaries · selects · stores · reductions
        ▼
  vectorize::plan()    legality (every refusal) ─► plan (lanes, remainder, accumulators)
        │
        ▼
  Verdict::Vectorise(Plan)  │  Verdict::Refuse(Refusal)
        │                           └──► journal + `!llvm.loop` hint, loop untouched
        ▼  leave   (hir_passes/loops/auto_vectorize/leave/)      the one door out
  Block { seeds · let iv · main loop · cleanup loop · fold · remainder }
```

| Side | Owns | Never does |
|---|---|---|
| `enter` | reading the loop's HIR: what each access, operator and statement *means*; the guard each scalar access owed; which buffers are provably distinct | say "vectorisable". A form it cannot express becomes an `Opaque` node the engine refuses by name |
| the engine | every legality rule, lane choice, remainder strategy, accumulator count, fusion, guards | name an Axle type — it is L0 and parameterised over the caller's |
| `leave` | building the plan as HIR, restating each guard as a `HirBoundsPrecheck` | re-derive any choice the plan names |

The engine's reasons are one enum; `auto_vectorize/refusal.rs` words each in the
decision journal under `Subject::Vectorisation`, and its one `match` over them is
exhaustive, so a reason added to the engine breaks the build until it is worded.

## What is recognised

A candidate is a `for i of lo..hi` (or `lo..=hi`) with a plain induction, or a
counted `while` (next section). Its body is any run of the statements below.

| Body statement | Meaning to the engine | Vector form |
|---|---|---|
| `d[i] = <expr>` | store at the induction's own index | `Store` of the rebuilt value |
| `d[i] ⊕= <expr>`, ⊕ ∈ `+ - * & \| ^ << >> >>>` | the store of `d[i] ⊕ <expr>`, the element read and written at one access | `Load`, the operator, `Store` |
| `let t = <expr>;` | temporary | a vector local, read by every use |
| `if (c) { d[i] = a } else { d[i] = b }` (any `else if` chain ending in `else`) | store of a select | `Select` over a comparison mask |
| `acc = acc ⊕ <expr>` or `acc ⊕= <expr>`, ⊕ ∈ `+ * & \| ^` | reduction | per-lane partials, folded after the loop |
| `if (x > acc) { acc = x; }` and `acc = x > acc ? x : acc` (and `<`, `>=`, `<=`, either arm order) | running maximum or minimum | `laneMax` / `laneMin`, or a select for floats |

A reduction's operand is read where the statement sits in the body; only the fold
into the scalar accumulator is deferred to after the chunk. A body that reduces a
buffer and later writes it therefore keeps the scalar order.

A store's destination must be a buffer the rewrite can address by lanes: a
pointer-like place (a `T[]` binding, a parameter, a field of one) or a dynamic
array. A fixed-size `T[N]` destination stays scalar, with its per-element
guards.

An expression is built from:

| Expression | Lane form |
|---|---|
| `s[i]`, `s[i + k]`, `s[i - k]` (`k` a literal; the buffer one place — a binding, `self` or a global through fields) | `Load` at `iv + k` |
| `s[w * i + m]` (`w` a literal from 2 to 4, `m` a literal in `[0, w)`), every member of the record read and the buffer proven apart from every stored one ([records](#records-read-at-a-stride)) | `LoadInterleaved { stride: w, member: m }` at `w * iv` |
| `match k { 0 => a, 1 => b, _ => c }` over an integer key: literal arms, a closing `_`, no guard, no binding, at most 16 arms, every arm a pure expression of this table | nested `Select`s over `Eq` masks, the first arm outermost |
| a literal, a `const` global, a local or parameter the body never writes | `Splat` |
| `+ - *`; `/` and `%` by a literal other than `0` and `-1`, or any float `/` (a float `%` is refused: it is a library call per lane) | `ArithBinary` on the vector type |
| `& \| ^`, `~x`, `-x` | `BitBinary`, bit-not, a lane-wise negation (the sign bit flipped on a float lane, so `-0.0` and `+0.0` stay distinct; wrapping on an integer one) |
| `x << n`, `x >> n`, `x >>> n` and their in-place forms on an element (`d[i] <<= n`), `n` the same in every lane (a literal, or built from values the loop never writes) | `BitBinary` on the vector type, the count a `Splat`; `>>` is arithmetic on a signed lane and logical on an unsigned one, `>>>` logical on both |
| `c ? a : b` with `c` a comparison (`< <= > >= == !=`) | `Select`, built as the notes below the table say |
| the same tests joined by `&&`, `\|\|` and `!` | one mask over the clauses ([tests](#tests-joined-and-named)) |
| a `bool` bound to a test: `let m = a[i] > b[i];` | a mask named once ([tests](#tests-joined-and-named)) |
| `x as T` between integer types, from an integer of at most 32 bits (unsigned: under 32) into a float, or between `f32` and `f64` | `Convert` |
| a float `a * b + c` when the target has an FMA unit and the function is not under `FpMode::Strict` | one `Fma` |

How the comparison of a `c ? a : b` is built:

- An integer `<=` is `>` and `>=` is `<`, each with the arms swapped, so one comparison does it.
- A float keeps `lt|eq` and `gt|eq`, since a NaN makes `!(a > b)` true where `a <= b` is false.
- `!=` is `eq` with the arms swapped.

The lane count is the widest register the target executes **that the trip count
fills**: the widest lane in the loop (a conversion's wider side) divides the
register. Taking the widest register unconditionally would lose loops — twelve
iterations fill eight 32-bit lanes but not sixteen — so the engine halves down to
`SIMD_BASELINE_LANE_BITS` (128) until the count fills.

### The trip-count floor

"Too short to vectorise" is one question, `TripEvidence::is_below_floor`
(`axle_sema_kernel::vectorize::floor`), asked against `AUTOVEC_MIN_TRIP_COUNT`
by three readers. What differs is the evidence, never the rule:

| Evidence | Short when | Asked by |
|---|---|---|
| `Exact(n)`, a count proven literally, or an `AtMost` bound compared strictly | `n < floor` | the engine's lane choice; `loop_unroll`'s ladder |
| `Ceiling(n)`, the most iterations the intervals allow | `n <= floor` | `short_trip` |

A ceiling at the floor is short because the loop reaches it only on its longest
run and mostly runs fewer. An exact count at the floor is long enough.

`loop_unroll` reads its stamped `AtMost` bound as `Exact`, so a bound at the
floor is not called short either: the loop may reach the floor. The engine adds
its own second condition, a count of at least one vector, on top.

### A counted `while`

The entry door reads a `while` that steps a counter by one as the range the
counter walks (`enter/counted.rs`), so the engine sees one vocabulary and no
rule of it changes.

```text
  let mut i : i32 = lo;                    for (iv of lo..hi)        [lo..=hi for <=]
  while (i < hi) {                ──►          body, iv read for i
      body                                 after the loops:  if (hi > lo) { i = hi; }
      i = i + 1;
  }
```

The counter is renamed to an induction of its own (no `HirLocal` backs it, as for
a `for … of`) and stays an ordinary local the exit door sets once the loops have
run: to the end of the range (`hi`, or `hi + 1` for `<=`), or left at the seed
when the range is empty, which is what the scalar loop leaves. Code after the
loop reads the same counter either way.

The reading holds only when the `while` runs as the range does. Each premise is a
refusal, journalled under `Subject::Vectorisation` once the statement has the
shape of a counted `while`; a `while` without it is no candidate and files nothing.

| Premise | Refused as |
|---|---|
| the statement just before the loop is the counter's `let mut`, an `i32` or `i64` with an initialiser | no candidate |
| the test is `counter < hi` or `counter <= hi`, `hi` of the counter's type and not the counter | no candidate |
| the last statement of the body is the one step by `1` (`i = i + 1`, `i += 1`, `i++`, `++i`) | no candidate |
| the loop is not `@vectorize(disable)` | the author asked for the scalar loop |
| nothing else of the body writes or borrows the counter | a second write moves it by another amount |
| no `break` or `continue`, at any depth | a skipped step is no value of the range |
| the body writes no name a bound reads | a `while` tests its bound each trip, a range reads it once |

A step by another amount is not recognised: the engine's range steps by one. The
vector main loops and the remainder are the engine's plan for that range; the
probe of `simd_multiversion` reads a `while` the same way, with the statement
before it.

### Float semantics

A float result changes only where the function's contract allows it. Element-wise
operations are lane-for-lane identical to the scalar loop under every contract, and
a float reduction is refused unless the function is `@float(fast)`
(`FpMode::Fast`), because splitting it would reassociate.

Under `Fast` float
`+ * min max` reductions split into per-lane partials. A float `a * b + c` fuses
into one `Fma` when the target has an FMA unit and the function is not
`FpMode::Strict`: the default `FpMode::Contract` permits the fusion (the scalar
loop may contract too), and `Strict` keeps the multiply and the add apart.

Integer `+ * & | ^ min max` are exact in any order, so an integer reduction
vectorises under every contract.

## Remainder, accumulators and lane planning

2. **LLVM-delegated hints.** Every other loop keeps the previous behaviour: sema
   stamps a `LoopUnrollDirective` (`hir_analyses::loops::loop_unroll`) that
   codegen translates into `!llvm.loop.*` metadata, and **LLVM's** loop pipeline
   decides. This is the fallback for everything the rewrite leaves scalar.

| Choice | Rule (all the engine's) |
|---|---|
| **Overlapping final vector** replaces the scalar remainder | the body only stores (no reduction), and every loaded buffer is *provably distinct* from every stored one, so replaying an iteration changes nothing |
| **Interleaved accumulators** (up to `AUTOVEC_REDUCTION_ACCUMULATORS`) | a reduction with an exact operator: `accumulators` independent vector partials hide the latency of the dependent chain |
| **Seed** | an idempotent operator (`& \| min max`) starts every lane from the accumulator's own value; `+ ^` start at `0`, `*` at `1`, and the scalar accumulator is folded in once |
| **Lane register width** | the level the body runs at; `HirProgram::target_tier` names the level |

How each choice is settled:

- **Overlapping final vector.** Distinct means both are bare locals the function's alias map traces to different fresh allocations (`array_idioms::alias`); two parameters are never distinct. A constant trip count is at least one vector, so it always runs; a runtime count runs it only after a full vector ran, else the scalar loop covers the short range.
- **Interleaved accumulators.** A single-vector cleanup loop covers whole vectors the interleaved loop leaves; the partials are combined once, then folded into the scalar accumulator.
- **Lane register width.** It is `SimdCapabilities::max_lane_bits` of the build for an original body, of `SimdCapabilities::upgraded` (256 bits) for an `x86-64-v3` copy and of `SimdCapabilities::upgraded_v4` (512 bits) for an `x86-64-v4` copy ([`multiversion.md`](multiversion.md)).
- `simd_multiversion` runs first, so each body is planned in registers it holds whole; one 256-bit plan for both cost the original a third more on a widening loop, its lanes run as halves plus the shuffles a conversion needs.

## Preconditions for the sema rewrite

### Bounds-guard preservation

The vector `Load`/`Store` builtins are always emitted with
`BoundsCheckPolicy::Elided` — intentionally unchecked. A scalar access that was
guarded cannot simply become one: the `axle_panic_oob` it would have raised turns
into a read or a write past the buffer, with no `unsafe` anywhere. So `enter`
asks every access what its scalar guard was
(`hir_passes/loops/auto_vectorize/bounds.rs`):

- **The length source is the one the access ends with.** The completion
  (`hir_analyses::len_source`) runs after the rewrite and gives a buffer whose
  declaration fixes its count — `T[N]`, `new T[N]` — a `Const(N)` its type did
  not carry, so a guard. The entry door asks the same door it does,
  `BufferCounts::len_source_of`, before reading the lowering stamp: a stamp read
  as `Unknown` here would leave the lanes unguarded where the scalar access
  traps.
- **Nothing is owed** when that access emitted no guard: its `check` is `Elided`
  or `Waived`, or its `len_source` is `Unknown` — a bare `ptr<T>`, which codegen
  addresses with the flat GEP — or the buffer is a `new T[N]` local with constant
  `N` (or a parameter whose one caller grants a count: a loop moved out by
  `simd_multiversion`, see [`multiversion.md`](multiversion.md)) and the literal
  span, shifted by the access's offset, stays inside `[0, N)`. The `Unknown` case
  is asked before `check`, because codegen refuses a precheck whose stamp names
  no length.
- **Otherwise a guard is owed.** The engine restates it once: a
  `HirBoundsPrecheck` per guarded access on the main loop, against the end of the
  whole range. It traps when the range leaves the buffer, which is exactly when
  the scalar loop would have trapped inside it — before the first lane rather
  than at the offending element, unobservable past the abort.
- **The remainder rides on the restated guard.** The precheck sits in the main
  loop's preheader and runs whenever the range is not empty, whatever the main
  loop's trip count. The remainder walks the last values of the same range
  through the same accesses, so each access the precheck speaks for is stamped
  `Elided` in the remainder (`PassId::AutoVectorize`, `Reason::HoistedPrecheck`;
  `leave/covered.rs`). An access whose guard was not owed keeps its stamp.
- **The restated guard is judged later, like an access.** The rewrite runs
  before the bounds analyses, so at the entry door every guarded access still
  carries its guard. The relational analysis then reads the main loop's
  precheck as the access at the range's last index and removes it when a
  dominating relation (`n <= a.length`) proves it
  ([`../sema/analyses/relational/dataflow.md`](../sema/analyses/relational/dataflow.md)).
  That is why the precheck is stated over the range's own end and not over the
  aligned end of the vector span, which no relation can name. The remainder loop
  starts at that aligned end, a non-affine term no analysis relates to the
  buffer: the restated guard is what covers it.

### Facts the emitted loops carry

The analyses run after the rewrite and read the emitted loops as written.

| Fact | Stamped by | On the emitted loop |
|---|---|---|
| `HirLoopMeta::role = VectorMain` | `auto_vectorize` | the interleaved loop and the single-vector loop; read by `loop_unroll` for the interleave boost |
| the restated guards | `auto_vectorize`, then removed by `relational` | `bounds_prechecks` of the interleaved loop |
| the remainder's guards | `auto_vectorize` for each access the restated guards cover; `range`, `relational`, `loop_bounds_hoist` for the rest | the cloned scalar body |
| index exactness (`nuw` / `nsw`) of the vector `Load` / `Store` index | `auto_vectorize`, from the plan's `exact` list; the index is an argument of a builtin call, not a covered access, so no bounds analysis reaches it | on the `counter + k` addition of an access whose guard covered the range, the claim [the engine states](../overview/kernels/vectorize.md#the-claim-about-a-lane-index); wrapping on any other |

A guard bounds the span from above, so an owed guard requires `lo` to be a
non-negative literal that no negative offset takes below zero; otherwise the loop
stays scalar. A parameter or a local of unknown length is guarded like any other
buffer: reading it as "already unchecked" is the premise that let `sum_n(a, 100)`
over a four-element `a` read ninety-six elements past it
(`tests/samples/compile_pass/arrays/loop_hoist_bound_traps.axle`).

### Records read at a stride

A buffer of interleaved records — three bytes a pixel — is read as
`image[3 * i]`, `image[3 * i + 1]`, `image[3 * i + 2]`. The engine calls the three
accesses one group of stride 3 and reads the records whole:

```text
  scalar     r0 g0 b0 │ r1 g1 b1 │ r2 g2 b2 │ r3 g3 b3          one lane per iteration
  vector     one load of 12 bytes at `3 * iv`                    LoadInterleaved
             ├─ member 0:  r0 r1 r2 r3   shufflevector 0 3 6 9
             ├─ member 1:  g0 g1 g2 g3   shufflevector 1 4 7 10
             └─ member 2:  b0 b1 b2 b3   shufflevector 2 5 8 11
```

The wide read touches the elements of the members the other lanes read, so the
engine accepts a group only when it has no gap (`InterleaveGroupHasGap`), names
no element outside the record (`InterleaveOffsetOutsideStride`), and the buffer is
**provably a different allocation from every buffer the body stores into**
(`InterleavedBufferMayBeWritten`): the entry door hands the engine the same
`distinct` pairs the overlapping final vector asks, read from the function's alias
map (`array_idioms::alias`), so two parameters, two fields or a buffer and a copy
of it are never distinct and the loop stays for LLVM.

When the proof holds the
vector loop carries no runtime overlap check of its own: LLVM sees one wide read
and three plane stores.

A local bound to an expression that moves with the induction (`let t = 3 * i`,
which common-subexpression elimination leaves when several reads share the
product) names an index: the entry door reads each use of `t` as the recurrence it
was bound to, describes no statement for the binding, and refuses a use of `t` as
a value, since the lanes never form it.

The guard of a member is restated at the whole record, not the member: the wide
load reads `stride * lanes` elements, so the precheck reaches the last element of
the last record (`stride * end`), and a buffer one element short keeps it.

The reads go through the loop's own induction. A record cursor kept in a local
(`source = source + 3` at the end of the body, indexed `source`, `source + 1`) is
a second induction the description has no way to state, and a call that inlining
left in the body is a statement the vocabulary has no form for: such a loop stays
scalar.

### Tests joined and named

A comparison is `Compare`, `a && b` and `a || b` are `MaskBinary`, `!a` is
`MaskNot`, and one `Select` reads the result, so a chain costs one operation per
clause. A mask has a width and no class: a float comparison joins an integer one
of the same width, whichever comes first.

| Case | Verdict |
|---|---|
| A clause that can trap | refused: every clause runs on every lane |
| A load only a right clause makes | refused (`SpeculatedLoadUnreached`) |
| `a[i] > b[i] && b[i] > 0` | accepted: the left clause reads both buffers |
| `a[i] > 0 && b[i] > 0` | refused: `b[i]` is read by the right clause alone |
| `let m = <test>;` | the mask is computed once, and every reader of `m` reads the vector |
| `m` stored, added, returned or reassigned | the loop stays scalar (`MaskUsedAsValue`) |
| A `bool` parameter or a local the loop never writes, read as a test | the loop stays scalar (`Unsupported::Flag`) |

The engine walks a chain within its visit budget (`EXPANSION_LIMIT`) and refuses
past it as `TooLarge`; the entry door recurses along the test only as deep as the
parser's chain and nesting caps allow.

### Speculated lanes

A select evaluates both arms for every lane, and a joined mask evaluates its right
operand for every lane too. A load under an arm or under a right operand is
therefore accepted only when the same offset of the same buffer is read
unconditionally in the iteration (the left clause, another statement, the store's
own destination): the scalar loop already reached it. Any other such load could
touch memory the scalar loop never would, and an integer division is refused for
the same reason.

### Dependence

A vector iteration loads a whole chunk before it stores one. A lane may read
what a *later* lane stores, never what an earlier one does.

So a load at a negative offset, or at a nonzero offset after a store of the same
body, from a buffer that may overlap a stored one, is refused; against a
provably distinct buffer it is fine. A record read at a stride is refused
against *any* buffer that may overlap a stored one, whatever the order of the
statements.

### Degenerate runtime span (`hi < lo`) stays iso-semantic

A scalar `for i of lo..hi` with `hi < lo` runs zero times; the rewrite preserves
that for a runtime span through **signed** division in the `n_vec` computation.
`n_vec = lo + ((hi - lo [+1]) / width) * width`: when `hi < lo`, `hi - lo` is
negative, the signed `/ width` truncates toward zero, and `n_vec ≤ lo`, so the
vector loop's `iv < n_vec` is false on the first test and the remainder
`n_vec..hi` is empty.

A change that recomputed the span as **unsigned** would break this (locked by
the `vectorize_degenerate_runtime_range` sample). The overlapping vector is
entered only when a full vector ran (`n_vec > lo`), so it holds too.

### The ranges the rewrite's arithmetic is exact on

The vector loops are bounded by `hi - lo`, and by `hi + 1` for an inclusive
range, computed in the counter's width. Both wrap on a range the scalar loop
walks correctly, and a wrapped bound sends the vector loop, its restated guards
and the remainder over iterations the source never ran.

`leave/span.rs` asks three premises of the bounds and tests at run time the
ones they do not prove:

| Premise | Proven by the bounds when | Otherwise tested as |
|---|---|---|
| `hi - lo` cannot wrap | `lo` is the literal `0`, or both ends are literals | `hi >= lo`, and `lo >= 0` for a signed counter whose first value is not a non-negative literal |
| `hi + 1` exists (inclusive range only) | `hi` is a literal below the counter's largest value | `hi < MAX` |

```text
 every premise proven          a premise tested                 no test can be written
 ┌──────────────────┐   ┌───────────────────────────┐   ┌──────────────────────────┐
 │ the vector form  │   │ if (test) { vector form } │   │ the source loop, every   │
 │ alone            │   │ else      { source loop } │   │ access under its guard   │
 └──────────────────┘   └───────────────────────────┘   └──────────────────────────┘
```

The source loop on the other side is the loop as written, every access under
its own guard.

Guard: `crates/2-sema/axle_sema/tests/pipeline/autovec_exact_span.rs`.

## `@vectorize` user annotation

```axle
@vectorize
for (i of 0..n) {
    c[i] = a[i] + b[i];
}
```

Emits `!llvm.loop.vectorize.enable = true` at the loop latch. Forces LLVM to vectorise (unless it proves impossible — alias, dependencies, etc.).

Without annotation, LLVM decides per its cost model. The annotation is a **user hint** to force the decision when we know it's worth it.

`@vectorize(disable)` is honoured by the sema rewrite too: the entry door
refuses a loop carrying it, with its own journal detail, and the loop reaches
LLVM scalar with `llvm.loop.vectorize.enable = false`. It is also how a program
or a test keeps one loop's scalar shape, for instance to read the covered-index
arithmetic of a scalar loop. The other hints (`width`, `unroll`) leave the
rewrite's decision to the engine.

## `@unroll(factor)`

```axle
@unroll(4)
for (i of 0..n) {
    arr[i] = compute(i);
}
```

Forces LLVM to unroll the loop by 4. Emits `!llvm.loop.unroll.count = 4`.

## Auto-hint heuristics

Without a source annotation, sema's `hir_analyses::loops::loop_unroll`
([`../sema/analyses/lowering-stamps.md`](../sema/analyses/lowering-stamps.md))
stamps one `LoopUnrollDirective` on each loop. Each loop shape runs a short
ladder of questions and stops at the first yes; codegen reads the stamped
directive at the latch and turns it into `!llvm.loop.*` metadata.

`for-of` loops (`decide_for_with_induction`):

1. a source `@vectorize` / `@unroll` hint;
2. a small constant outer range (`0..K`, `K` within `SMALL_TRIP_MAX`) around a
   heavy inner loop: `unroll.disable` on the **outer** loop. The inner loop is
   decided on its own shape by the same pass (see
   [`loops-and-calls.md`](../sema/analyses/lowering-stamps/loops-and-calls.md));
3. a trip count too short to vectorise: `NoVectorize`;
4. a scattered indexed read in a cheap, call-free body: `unroll.count` =
   `RANDOM_ACCESS_UNROLL_FACTOR`;
5. default.

`while`, `do-while` and `for` loops, which have no induction local
(`decide_no_induction`):

1. a source hint;
2. a trip count too short to vectorise: `NoVectorize` (a literal-bounded or
   doubling trip count, proven before the interval analyses run; a counting
   `while` whose limit the intervals bound under the same floor is refined to
   `NoVectorize` afterwards by `hir_analyses::loops::short_trip`, only over a
   directive still left to the back end);
3. a loop `auto_vectorize` emitted over whole vectors, its main loop or the
   single-vector loop after it, which the rewrite stamps
   `HirLoopMeta::role = LoopRole::VectorMain` as it builds them: the interleave
   boost `AUTOVEC_INTERLEAVE_FACTOR`, so several vector iterations run in
   flight. The boost is read off the stamp, never off the shape of a body;
4. a strided scatter (`arr[i] = c; i = i + s;` with a non-constant stride,
   `loops/loop_unroll/strided.rs`): an unroll stamp, because LLVM's cost model
   misjudges that shape on x86-64;
5. default.

## SimdCapabilities

`axle_common::SimdCapabilities` carries the lane-relevant capabilities (`has_sse2_or_neon` / `has_avx2` / `has_avx512f` / `has_fma`) of the code being emitted and the `RuntimeUpgrade` the build may switch to.

`SimdCapabilities::from_target` builds it from the CPU and feature pair the build stamps on its functions: the CPU name sets the starting level from two tables, then the feature string is applied token by token.

Sema consumes the snapshot via `AnalyzeOptions::simd_capabilities` (a `SimdCapabilities`, never absent).

The CLI takes it from the compiler it emits with, so `--target`, `--target-cpu` and `--target-features` decide the lane widths.

The LSP and the tests keep the default, `SimdCapabilities::baseline()`.

Sema rejects `@vectorize(width: N)` requests the emitted target cannot satisfy through `vectorize_width_unsupported` (**E0292**, `error::msg::simd`).

Sema rejects `@vectorize(width: N)` requests the emitted target cannot satisfy through `vectorize_width_unsupported` (**E0292**, `error::msg::simd`).

The snapshot also reaches `hir_passes::loops::auto_vectorize`, through `PipelineConfig::simd_capabilities` and the transform schedule's `XformInputs` sink:

- `max_lane_bits()` of the body's level (`upgraded()` for a v3 copy, `upgraded_v4()` for a v4 one) is the register width the engine plans against; and
- `has_fma` licenses the FMA contraction (with the function's `FpMode`, which also decides whether a float reduction may be reassociated).

See [`target-features.md`](target-features.md).

## Limits

What the **sema rewrite** refuses. Each refusal is a variant of the engine's
`Refusal`, the gate is in the engine unless the table says `enter`, and every one
leaves the loop scalar — the conservatism runs towards *not vectorising*, never
towards dropping a guard.

| Refusal | Gate | Why |
|---|---|---|
| The statement is neither a `for … of` over a range with one induction nor a counted `while` | `enter` | A destructuring pattern names no single induction to index by; a `while` that fails a premise of [its reading](#a-counted-while) stays as written |
| The loop carries `@vectorize(disable)` | `enter` | The author asked for the scalar loop |
| A body statement outside the table above (a call, a nested loop, `break`, a store through a field, an `if` with no `else` that stores) | `Unsupported::Statement` | The soundness argument is "lane `i` touches only column `i`"; a statement with no lane meaning has none |
| A load whose buffer is not one place (`c.next()[i]`, `t[k][i]`) | `enter` (`names_one_buffer`) | The vector loop evaluates the receiver once per `lanes` elements where the scalar loop did it per element: a call would run fewer times, an indexed buffer could change under the loop |
| An index that is neither the induction plus a literal nor a member of a record (`s[j]`, `s[i + n]`, `s[5 * i]`, `s[-i]`), or a store at a stride | `NonUnitStride`, `IndexDoesNotMove`, `OffsetNotConstant` | One lane per iteration at a literal distance, or one member of a record of at most four elements, is what a vector load reads |
| A record read with a member missing (`s[3*i]` and `s[3*i + 2]` only), or naming an element outside the record (`s[3*i + 3]`) | `InterleaveGroupHasGap`, `InterleaveOffsetOutsideStride` | The wide read would touch elements the scalar loop never does |
| A record buffer that may be one the body stores into | `InterleavedBufferMayBeWritten` | See [records](#records-read-at-a-stride): the statements run in the body's order, so a wide read after a store would see the stored records |
| A `match` with a guard, a binding, an enum key, a range pattern or no closing `_`, or with more than 16 arms | `Unsupported::Expression`, `Unsupported::ElementType` | The chain of selects is built from literal arms and a catch-all over an integer lane |
| A load that reads what an earlier lane stores | `LoopCarriedDependence` | The dependence rule above |
| The induction used as a value | `InductionUsedAsValue` | A lane's value of `i` differs from the scalar loop's |
| A read of an accumulator, or of a local the body writes | `AccumulatorRead`, `Unsupported::Expression` | It changes every iteration, so it cannot be splatted |
| An integer division or remainder by anything but a safe literal | `MayTrap` | A lane the scalar loop would skip could trap, changing which stores happened first |
| A bitwise operator over floats; a remainder over floats | `BitwiseOnFloat`, `RemainderOnFloat` | They have no lane form: a float remainder is one library call per lane |
| A float into an integer; a 64-bit or unsigned 32-bit integer into a float | `ConversionWithoutPackedForm` | The scalar `as` saturates and reads a NaN as zero, which no packed instruction does, and the baseline has no packed form for the others |
| A shift whose count is read from a buffer, the induction or a temporary | `ShiftCountVaries` | A per-lane count has no single-instruction form before AVX2. A count the front end confined (`k & 31`) is built from invariants and passes |
| Operands in different lanes | `MixedLanes` | The vector types would not agree |
| A mask not as wide as the values it selects between, or as the masks it joins or negates | `MaskWidthMismatch` | The vector types would not agree |
| A select condition, or an operand of `&&` / `\|\|` / `!`, that is no mask | `MaskExpected` | Only a mask is a test of the lanes |
| A comparison, or a `bool` bound to one, read as a number | `MaskUsedAsValue` (blocker `MaskReadAsValue`) | A mask has no lane value; only a condition reads it |
| A `bool` read as a test that the body reassigns, binds to something no comparison computes, or never writes | `Unsupported::Flag` (blocker `FlagNotATest`) | No mask can name it, and one value for every lane is no test of them |
| A select arm, or the right clause of `&&` / `||`, that loads a place nothing else in the iteration reads | `SpeculatedLoadUnreached` (blocker `ClauseReadsPlaceNothingElseReads`) | See *Speculated lanes* |
| A float reduction without `@float(fast)`; a bitwise float reduction | `FloatReassociation`, `BitwiseReductionOnFloat` | Splitting a float sum reorders it |
| A reduction whose accumulator is also one of its bounds, or a bound the body writes | `BoundWrittenByLoop` | The fold writes the accumulator before the remainder is built, and the remainder re-reads both bounds |
| A bound that could carry an effect (a call, an index) | `BoundNotDuplicable` | The bound is duplicated across the loop condition, the guards and the remainder. Only a local read, a parameter or an integer literal may be |
| Constant trip count below `AUTOVEC_MIN_TRIP_COUNT` (8) or below the lane count at every width | `TripCountBelowVectorFloor` | A vector loop plus a remainder costs more than the scalar loop it replaces. A **runtime** trip count is always considered profitable |
| A guard is owed and `lo` is not a non-negative literal that the offsets keep non-negative | `StartNotNonNegativeLiteral` | A guard bounds the span from above only |
| An element type with no vector lane (`bool`, `char`, a struct) | `LaneNotVectorisable`, `Unsupported::ElementType` | There is no `Vec` of it |

Three rows carry a detail their cell leaves out:

- **A statement outside the table.** A one-armed conditional store would write the old value back to elements the scalar loop never read.
- **A float into an integer; a 64-bit or unsigned 32-bit integer into a float.** LLVM expands each into one scalar conversion per lane, so the loop would gain a vector prologue and nothing else.
- **A bound that could carry an effect.** A read of a top-level `const` arrives already resolved to its literal (`hir_passes::const_fold`).

Two further boundaries are worth naming because they are not refusals:

- **The remainder is not free.** It is a scalar loop over up to a vector's
  worth of elements, with its own branch per iteration. Its guards are covered by
  the restated ones, but an access that owed none and that no analysis proves
  keeps its own. The plan's `Empty` remainder (a literal trip count that is a
  multiple of the lane count) and `Overlap` remainder exist so that cost is not
  paid when it can be avoided.
- **The clone is re-stamped.** The rewrite duplicates the bound, the body and
  index expressions into several shapes, so the finished statement is re-numbered
  once at its single installation point (`refresh_stmt_ids`). A duplicate
  `HirNodeId` would let each id-keyed table on `HirProgram` answer one node's
  question with another's stamped fact, with no diagnostic anywhere.

Outside the rewrite, path 2 (`@vectorize` / `@unroll`) stamps `!llvm.loop.*`
metadata and delegates: whether LLVM's loop vectoriser then fires is outside
Axle's record. A `@vectorize(width: N)` the emitted target cannot satisfy is rejected at
sema with **E0292** rather than silently downgraded.

Samples that hold these shapes:

- `tests/samples/compile_pass/simd/autovec_axpy_vs_manual_simd_agree.axle` — the rewritten AXPY against the hand-written SIMD form.
- `tests/samples/compile_pass/simd/autovec_reduction_before_store_agrees.axle` — a reduction reads a buffer before the same iteration writes it.
- `tests/samples/compile_pass/simd/vectorize_degenerate_runtime_range.axle` — the `hi < lo` span.
- `tests/samples/compile_pass/simd/autovec_counted_while_agrees.axle` — a counted `while` and the counter it leaves, against a scalar twin.
- `tests/samples/compile_pass/arrays/loop_hoist_bound_traps.axle` — the bounds precheck.

Each shape added since carries an `autovec_<shape>_vs_scalar_agree` sample that compares the vector result with a hand-written scalar loop over edge values:

- `autovec_interleaved_stride3_vs_scalar_agree.axle` — a record of three bytes split into three planes.
- `autovec_match_select_vs_scalar_agree.axle` — a `match` over an integer key.

IR guards that pin the emitted shape:

- `crates/6-tools/axle_cli/tests/integration/autovec_bounds_precheck_ir.rs`
- `crates/6-tools/axle_cli/tests/integration/autovec_interleaved_ir.rs` — the wide read and its shuffles; the overflow flags of the lane index, over `tests/samples/compile_pass/simd/autovec_index_exactness_ir.axle`.
- `crates/6-tools/axle_cli/tests/integration/fast_float_reduction.rs`

## See also

- [`vec-types.md`](vec-types.md) — manual vec types
- [`builtins.md`](builtins.md) — manual SIMD
- [`cpu-dispatch.md`](cpu-dispatch.md) — how the host's widest register is discovered at startup
- [`multiversion.md`](multiversion.md) — the `x86-64-v3` copy planned at 256 bits, the `x86-64-v4` copy at 512
- [`target-features.md`](target-features.md) — the `SimdCapabilities` snapshot this pass reads
- [`../overview/kernels/vectorize.md`](../overview/kernels/vectorize.md) — the engine
- [`../sema/analyses/lowering-stamps.md`](../sema/analyses/lowering-stamps.md) — `loop_unroll` directive stamp

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| A counted `while` stepping by another amount than `1` | not built: the engine's range steps by one | a `step` in the engine's `Loop` description, then the same reading in `enter/counted.rs` |
| A `match` over an enum, over a range pattern or an or-pattern | not built; the key of a payload-less enum has no lane | an enum tag lane in `lane.rs`, then `Or` of `Eq` masks for an or-pattern |
| A record cursor kept in a local (`source = source + 3`, then `source`, `source + 1`, `source + 2`) | not built: a second induction the description cannot state, and the buffers of the jpeg encoder are fields, which the alias map does not prove distinct | a secondary induction in the engine's `Loop` and a constant difference between the members' origins in `Access::shape`; a parameter-level `noalias` fact on the `distinct` pairs |
| A store at a stride (an interleaved write) | not built; refused as `NonUnitStride` | a `StoreInterleaved` op and the matching dependence rows |
| The overflow claim on the lane index of a read ahead of the induction over a runtime range (`a[i + 1]`), and on the product that forms a record's index | not made: the restated guard carries no ceiling on the counter's type, and the language lowers a product with no flags | an `index_limit` on the restated guard (which the relational discharge of the guard must then accept), and a flagged product in `ops/arith.rs` |
| A shift by a count that differs per lane | not built; refused as `ShiftCountVaries` | lift the uniform-count rule of the engine's `check_node` once a target-level cost is known |
| A constant-offset load against a buffer the alias map cannot trace (a parameter) | refused when it may alias a store (`LoopCarriedDependence`) | a parameter-level `noalias` fact on the entry door's `distinct` pairs |

## What the journal says of a loop

A vectorised loop is filed with the plan it was given, not a fixed phrase: the
lane count, how the remainder is covered (a scalar residual, an overlapping
final vector, or none), the accumulators a reduction was split across, whether
multiply-adds were fused, and how many masks the conditions computed (each
comparison, join and negation counts one; a read of a named mask counts none). A refused
loop is filed under the blocker of the premise it missed, with the remedy that
blocker carries.
