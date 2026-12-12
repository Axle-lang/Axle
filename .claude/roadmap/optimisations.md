# Optimisations — the catalogue, by missing fact

*One of the seven thematic files of the ledger. What is delivered **leaves** here:
it is a list of what remains, not a log of what was done.*

---

## How this file is read

**An entry is a fact the compiler could establish and does not establish.**
Not a symptom, not an optimisation level, not a bench: the fact, the pass that
would stamp it, and what prevents writing it today. The rest — which bench shows
it, by how much — serves to sort, not to rank.

**`-O0` is not an axis of measurement.** At that level *nothing* optimises: the
LLVM IR pipeline does not run at all (`pass_target_machine` yields `None`), and
on the Axle side `AnalyzeOptions::run_optional_passes` is off, so
`TransformsToggle::floor()` keeps only the transforms of tier `Lower` — those
without which the program is *wrong*, not those which make it fast. Comparing
`-O0` with anything else therefore measures the presence of a pipeline, not the
quality of a fact. **The reference measurement is `-O1`**: the first level where
both engines run.

**The "-O0 only, LLVM fixes it at -O2" category has been removed**, and it must be
said why it existed: the file carried, at the head of two audits, an
"architectural fact framing everything" — *"the HIR transforms are identical at
all optimisation levels, so any -O0→-O2 delta comes from the backend"*. It was
true when it was written and it is no longer true, since every transform declares
a `PassTier` (CONV-037). All the sorting of the four audits flowed from it. What
remains true, and is enough:

> A guard that LLVM removes is still a guard that **we** should have proven.
> It is the missing fact that is the subject, not the microsecond.

An item whose only effect would be on emission quality at `-O0` is therefore not
a missing fact. There are some — codegen's unconditional emission (`const_div`
and the guards) runs at every level — and they are gathered in §5.6, named for
what they are: comfort of the debug build.

**Where each thing lives.** The detail per lever is here; the items numbered
`§6.x` (LLVM metadata, arena tier, codegen emission shape) live in
[`perf.md`](perf.md), and the table saying which id is in which file is in
[`README.md`](README.md). The architecture convention — decision in sema,
transcription in codegen — is CONV-001, not a rule of this file.

**Measurement protocol**, when an entry calls for one: `axle bench
--min-seconds 15 --warmup 15`, at `-O1` and `-O3`, alternating the order of the
two variants on each pass and validating the harness first on an **identical**
pair — it must answer "noise". The gap between passes can be wide: the harness
must be validated before any conclusion.

---

## Index

One line per entry. `status`: *open* = the fact is not established; *partial* =
part is established (the guard names the proof), the rest is listed in the
entry; *blocked* = the prerequisite is in another entry or another layer. The
numbers are stable (`README.md`).

| n | missing fact | Cost | Status |
|---|---|---|---|
| 1.1 | `ctrl` mirror and store indexed by the masked probe | 🔴 | partial (reading established) |
| 1.2 | Interval of the elements of a modifiable array | 🟡 | partial (sealed tables) |
| 1.3 | Emit the non-negativity already proven | 🔴 | open |
| 1.4 | Loop guard and `while` inductions | 🟡 | partial (`for-of` established) |
| 1.5 | Saturating accumulator | 🔴 | open |
| 1.6 | Ceiling of a class method parameter | 🟡 | open |
| 1.7 | Growth computed in the helper | 🟡 | open |
| 1.8 | Interface term for a receiver field | 🟡 | blocked (§1.12) |
| 1.9 | number retired | — | — |
| 1.10 | Short tail: `trip_count` without a bound interval | 🟢 | open |
| 1.11 | Width proof on container sizes | 🟢 | partial (`narrowing_fit` emitted) |
| 1.12 | Three interprocedural pieces | 🟡 | open, not attacked |
| 1.13 | Postcondition of a window predicate | 🟡 | blocked (§1.12) |
| 2.1 | Masked reduction not vectorised | 🔴 | blocked (§1.5) |
| 2.2 | number retired (cache-miss: `decide.rs` and `RANDOM_ACCESS_UNROLL_FACTOR` established) | — | — |
| 2.3 | External unroll ceiling | 🟢 | open |
| 2.4 | Loop fusion: absence of dependence | 🟡 | open |
| 2.5 | Quantiser: transposition into registers | 🟡 | blocked (shape of the data) |
| 2.6 | number retired | — | — |
| 2.7 | The vectoriser picks the wrong loop of the nest | 🔴 | open |
| 2.8 | The colour conversion (three stores, stride-3 reads) stays scalar: two thirds of the `-O1` → `-O3` gap | 🟡 | open |
| 3.1 | number retired | — | — |
| 3.2 | number retired | — | — |
| 3.3 | number retired | — | — |
| 3.4 | Cold path of a `catch` and class registration | 🟢 | partial |
| 3.5 | A spawn with a boxed result pays a poll even when the target does not throw | 🟢 | open |
| 3.6 | The catch chain is an `icmp eq`/`or` cascade in O(subclasses) | 🟢 | open |
| 4 | String length as a fact carried by sema | 🟡 | open |
| 5.1 | TBAA / `noalias` for parallel arrays | 🟡 | partial (struct-path tree established) |
| 5.2 | Alignment promised by the allocator | 🟡 | open |
| 5.3 | `noalias` at the site of a non-escaping allocation | 🟡 | partial (`noalias` return established) |
| 5.4 | The two `malloc` guards | 🟡 | blocked (§1.6) |
| 5.5 | Null guard at teardown | 🟢 | open |
| 5.6 | What concerns only the debug build | 🟢 | outside missing fact |
| 5.7 | Fast-math as opt-in | 🟡 | open |
| 5.8 | Temporary static array copied at each call site | 🟢 | open |
| 5.9 | A receiver of array-value type is rematerialised at each access site | 🟢 | open |
| 6 | Backend and linker | 🟢 | open, table |
| 7 | Blocked on a missing prerequisite | — | blocked, table |
| 8 | Explicitly refused | — | refused, table |
| 9 | What benches must not do | — | guard rail |

---

## 1. The domain of values and relations — the master key

The common fact: range analysis (`range`) and the relational domain do not carry
through to the sites that would need them, or do so only for part of the cases.
Entries 1.2 and 1.11 are partly established; 1.1 is so for reading. This is the
largest block of the catalogue, and most of the other sections depend on it.

### 1.1 — Masked probing: the `ctrl` mirror and the "put" half

SwissTable / open-addressing probing indexes `slot = X & self.mask` into
runtime-length arrays sized `cap`, with `mask == cap-1` and `arr.len == cap`
(`ctrl`: `cap+16`). `slot ∈ [0,mask] < len` is provable, and the **read** of a
masked field is: the relational engine infers `buf.length == cap` and
`mask == cap - 1` at construction **and at rehash**
(`relational/invariant/class_invariant.rs`, published as
`HirProgram::class_invariants`), and consumes them —
`relational_consume.rs::test_masked_field_index_elides_under_a_capacity_guard`
elides `self.buf[pos & self.mask]`. The proof goes through the guard
`probed < self.cap`, which gives `cap >= 1` then `mask >= 0`; without that guard
the same access keeps its check, which is the
soundness boundary (no test holds that half; `test_masked_field_index_elides_under_a_capacity_guard` holds the other) — `x & mask` is bounded only if `mask >= 0`.

**What is still missing**:

- the `ctrl.len == cap + 16` mirror: the bound `slot + cap < ctrl.len` cannot be
  stated in any of the class-invariant vocabularies;
- the "put" half: a **store** indexed by the same probe does not have the
  consumption route that the read has.

**Benches**: `hashmap_int`, `hashmap_string`, `hashset`, `strmap`.

### 1.2 — The interval of the **elements** of an array

If *every* write to an array falls within an interval, that interval holds for
the **loads**, which elides the derived checks and allows a `!range` on the load.

**Benches**: `nucleotides` — `seq` is only written masked `& 3`, so
`seq[i] ∈ [0,3]`, so `k = Σ seq[i]·cᵢ < 4^L = count.len` (the derived checks);
`simd_sort` — `counts[key]` where `key = trunc(buf[i]) ∈ [0,2^20)` via a bounded FMA.

**Established for sealed tables**: `Interval::cell_contents` joins the stored
values and the initialiser, and `hir_analyses/bounds/range/sealed_tables/`
carries the result (test `test_element_ranges_element_literal_is_the_join_of_its_elements`).

**Missing fact (remainder)**: the element interval of a *modifiable* array, under
two soundness conditions (no alias that escapes, no partial write), and its
emission as `!range` on the loads: today the only element `!range` is the one for
`bool` and `char` (`optimization/metadata/range_md.rs`, `attach_for_hir_load`).
**Where**: `hir_analyses/bounds/range/sealed_tables/` extended to unsealed arrays.
> **To reconfirm:** the exact scope of `sealed_tables` (which arrays it covers
> today) before writing the pass.

### 1.3 — Emit the non-negativity already proven

`seed % C` on an LCG stream keeps a dead sign correction
(`sar 63; shr 63; add`) because the magic is **signed**: LLVM does not prove
`seed ≥ 0`.

**Benches**: `hashset` (`%2147483647`, `%800000`, the modulo on an LCG stream),
`hashmap`, `arraylist` (plus a dead negative-index branch and a redundant `?? 0`
cmov), `strmap`.

**Missing fact**: nothing to prove — `range` **already** proves `seed ≥ 0` (the
0-threshold clamp of the fixpoint). Only the **emission** is missing: stamp
`!range` on the proven non-negative values, and InstCombine chooses the unsigned
magic. It is the most tractable entry of the section: the proof exists, the
channel is missing.

The channel is narrower than "the values". On an image-compression program, the
`!range` is stamped and does not survive to the final IR; the reads of a `bool` /
`char` get it only on part of the paths. The header length already carries its
`!range` (`array_length_range_ir`); it is the values that remain.
> **To reconfirm:** the entry assumed a single producer (`mem/index/read.rs`).
> `optimization/metadata/range_md.rs::attach_for_hir_load` is now the single
> dispatch point for `Bool` and `Char`; check which read paths call it before
> concluding where the channel is lost.

### 1.4 — Guard-narrowing and `while` inductions

A loop guard `i < N` bounds `i` from above; an induction `j = i*i; j += i`
(non-constant init, reassigned in a `while`) is provably within `[i*i, N)`.

**Missing fact**: (a) the condition of a `while` bounds the induction, (b) the
inductions with a non-constant init or reassigned in a `while`. The first part is
established for `for-of`: the relational graph places `lo <= v < hi` on the true
guard of the header (`hir_analyses/bounds/relational/graph/cfg/stmt.rs`,
`range_guard`, test `test_cfg_forof_range_seeds_the_induction_bounds`).

**Where**: `hir_analyses/bounds/relational/graph/cfg/stmt.rs` (writing of the
guard) and `hir_analyses/bounds/range` (interval of the induction).
> **To reconfirm:** that the guard of a `while` is not already consumed by the
> same `assume` path; the test above only covers `for-of`.

**What blocks**: the induction with a non-constant init has no entry interval,
and the `while` has no header shape recognised by `range_guard`.

**Bench / repro**: `euler10` `sieve[j]` — the hottest loop, and the check there is
**redundant with the guard `j < N` itself**; `arraylist` (LCG); `simd_sort`
(`while (i < N)`).
**Guard**: to write — a `compile_pass` sample where the check of `sieve[j]`
disappears under `-O1`, and a counter-example where the induction is not bounded
and the check stays.
**Cost**: 🟡.
**Depends on**: none.

### 1.5 — The saturating accumulator

```
acc += x;
if (acc > 1e9) { acc -= 1e9; }
```

The clamp's `select` creates a dependence carried by the loop on `acc`, and
LLVM's cost model then refuses to vectorise.

**Missing fact**: prove `acc + max_x < 2e9`, hold the accumulator in `i64` within
the loop and clamp only once at the exit.
**Where**: the bound proof comes from `hir_analyses/bounds/range`; the repacking
is a sema transform, `hir_passes/loops/auto_vectorize/reduce.rs`
(`analyze_reduction`), which today only recognises the bare accumulator.
**What blocks**: no interval is established on the sum carried by the loop, and
the form with a conditional clamp is refused as a non-reduction body.
**Bench / repro**: the body form above (`acc += x` followed by a clamp).
**Guard**: to write — a test of `reduce.rs` that sees the reduction vectorised in
the clamped form, and that fails without the proof.
**Cost**: 🔴.
**Depends on**: unblocks §2.1 (the vector reduction), the largest isolated gain of
the catalogue.

### 1.6 — The ceiling of a class method parameter

`arr.size.ovf` has its whole mechanism — `nonneg_values` carries the interval,
`read::program::proven_count_ceiling` reads it (`axle_codegen_lowering/src/read/program.rs`),
`mem/array_size.rs` emits the bare product — and it lacks a ceiling on the real
counts. The `newCap` of `__rehashInto` / `__growTo` is a **parameter**, and
`nonneg_params` does not seed class methods.

**Missing fact**: a finite, proven ceiling on the `newCap` parameter of a class
method, so that the product `newCap × sizeof(elem) + header` fits.

**Where**: the write is `hir_analyses/arithmetic/nonneg_params/` (the seeding pass); the
read is `read/program.rs::proven_count_ceiling`, already in place.
> **To reconfirm:** that the seeding excludes only class methods.

The `carried_body` skip of `range` was suspected and then **measured inert**:
lifted, it does not change a single character of the `-O0` IR of
`hashmap_mixed`, `hashset_intensive` or `strmap_intensive`.

**Soundness condition, without exception**: `lo ≥ 0` proven, `hi` finite and
convertible to `u64`, `hi × sizeof(elem) + header` in checked arithmetic over
**the same** `elem_size` as the query, and floor and ceiling taken from the
**same** converged interval. A ceiling without a floor removes both nets at once.

**What blocks**: class methods do not receive a seed of non-negative parameters,
so the ceiling has nothing to read.
**Bench / repro**: `hashmap_mixed`, `hashset_intensive`, `strmap_intensive` (the
`malloc` guards of `arr.size.*`, see §5.4).
**Guard**: to write — a sample where the product of `__growTo` becomes a bare
`mul`, and a counter-example without a floor where the guard stays.
**Cost**: 🟡.
**Depends on**: unblocks §5.4.

### 1.7 — Growth computed *inside* the helper

The growth transfer proves `cap' ≥ cap` by reading the product `self.cap * k`
**at the call site** (`bounds/relational/container/grow.rs`: `GrowHelper` requires that the value come from a
parameter). A container that computes its new capacity inside the helper is
invisible to this transfer. Two forms coexist in the stdlib. `ArrayList.__growTo(self.cap * 2)` makes the growth readable at the call site, and
`len ≤ data.length` is proven; `StringBuilder._reserve`, which doubles in a loop,
does not allow it.

`len ≤ data.length` is what bounds `self.data[self.len]` — the source of the
`panic_oob` of `strmap_intensive`. **Aligning the stdlib is not the way out**:
`_reserve` must cover `need` in one go, and a loop of `__growTo` calls would do a
malloc + copy per doubling.
**Missing fact**: the monotone loop invariant `newcap ≥ self.cap` across
`while (newcap < need) { newcap = newcap * 2; }` — base and step, the form that
the whole-program tier already offers and that the class-invariant solve does
not have.

**Where**: `hir_analyses/bounds/relational/trace.rs::wp_loop_check` (base / step
form, established at the whole-program tier); `grow.rs` (growth transfer, on the
call-site side).
**What blocks**: the class-invariant solve does not recognise the doubling loop
as a monotone step.
**Bench / repro**: `strmap_intensive` (`panic_oob` on `self.data[self.len]`).
**Guard**: to write — a `compile_pass` sample where `_reserve` no longer leaves a
guard on `data[len]`, and a counter-example where `need` is not bounded.
**Cost**: 🟡.
**Depends on**: none. A fix by aligning the stdlib is refused (see the text above).

### 1.8 — An interface term for a field of the receiver

The 5 `panic_oob` of `strmap_intensive` are in `StringBuilder._writeI64` /
`._reverseRange` (`text/text.axle`), not in the bench. The expected chain is a
postcondition of `_reserve` and a precondition of `_reverseRange` — **two
relations on the fields of the receiver**. `whole_program/keys.rs` only
enumerates `Term::Param(i)` and `Term::ContainerSize(Place::Param(i))`, and
`TERMS_PER_PARAM = 3`: the fact cannot be stated in either direction, whereas
`terms::PlaceField` / `PlaceFieldLen` already exist.

**Missing fact**: state, in the relational domain, a relation on a field of the
receiver (`PlaceField` / `PlaceFieldLen`) instead of the parameter alone.
**Where**: `hir_analyses/bounds/relational/interproc/whole_program/keys.rs` (enumeration of the terms),
`TERMS_PER_PARAM` in `interproc/interface.rs`.
**What blocks**: `keys.rs` only enumerates `Term::Param(i)` and
`Term::ContainerSize(Place::Param(i))`; the fact is stated in neither direction.
**Bench / repro**: `strmap_intensive` (5 `panic_oob` in `StringBuilder._writeI64`
and `._reverseRange`, `text/text.axle`).
**Guard**: to write — a sample where the postcondition of `_reserve` covers
`_reverseRange`.
**Cost**: 🟡.
**Depends on**: blocked on §1.12.

### 1.10 — The short tail of the stdlib still carries its decision in the source

`trip_count` runs before `loop_unroll`, which reads the stamped count: a loop
proven under `AUTOVEC_MIN_TRIP_COUNT` receives `NoVectorize`. The mechanism is in
place. **What is missing is the proof**: `trip_count` only proves the literal
`for-of` range and the doubling `while`. The tails of `text/hashing.axle` and
`text/text.axle` are `while (j < rem)` loops with step `+1` against a bounded
local — so `HirTripCount::Unknown`, and they keep their `@vectorize(disable)`
written in the source.

**Missing fact**: "step `+1`, constant start, exit against a local of known
interval ⟹ `AtMost(hi(rem))`". `range` computes this interval (position 21,
before `trip_count`) but only stores it for two positions — call arguments and
division operands. A third stamped position is needed, or `trip_count` must ask
for the interval at the moment it needs it.

**Where**: `hir_analyses/loops/trip_count.rs` (`record_trip`) and
`hir_analyses/shared/mul_induction.rs::while_trip_count` (only the doubling
`while` is proven there); the `HirTripCount` verdict lives in
`crates/0-base/axle_hir_core/src/verdict/control/trip_count.rs`.
**What blocks**: `range` stores the interval of `rem` at only two positions.
**Bench / repro**: the tails of `text/hashing.axle` and `text/text.axle` (`while
(j < rem)` with step `+1`, `@vectorize(disable)` written in the source).
**Guard**: to write — a sample where the tail no longer has `@vectorize(disable)`
and a `trip_count` test that returns `AtMost`.
**Cost**: 🟢.
**Depends on**: none.

### 1.11 — A proof of **width**, not of value

Established: `HirCastExpr::narrowing_fit` (stamped by
`hir_analyses/bounds/range/carry.rs`, read by `expr/casts.rs::narrow`) makes it
emit `trunc nsw` where `range` proves that the operand fits the target. LLVM does
not fold `sext (trunc nsw x)` from the flag: `narrowing_roundtrip` (sema) removes
the pair from the tree.
**The sites that IR reviews cite are not part of it**: `dijkstra_heap`
(`ArrayList.get(i as i32)` in the two sift loops) and `graph_bfs_hashset`
(`queue.size() as i64` per turn) keep their casts unchanged, because their values
come from memory or from a container size, and no interval bounds them.

**Missing fact (remainder)**: a container size returned as `i32` does not exceed
`i32::MAX`. The ceiling computation exists for class invariants
(`relational/interproc/size_ctx.rs`, `size_ceiling`); making it available to the
truncation witness would cover these sites without asking for an interval on the
value.
> **To reconfirm:** that `size_ceiling` can be called from `narrowing_fit`.

### 1.12 — The three interprocedural pieces

Documented, not attacked. The first two close the gap of `dijkstra_heap`:

- **The join-recovery** intra `if (size < h.size()) set else add` (meet-drop;
  requires the `size` subgraph in `close_over`).
- **The dataflow → `fault_lower` bridge** for the idiom `recv.get(i)` /
  `recv.set(i)` — `fault_lower` is a syntactic guard walk and does not read the
  dataflow.
- **The general interprocedural summary** (`interface.rs`): tested substrate,
  dead.

**Missing fact**: the three facts above, each a projection of the relational or
dataflow state onto the site that uses it.
**Where**: `hir_analyses/bounds/relational/` (join-recovery, `close_over`);
`fault_lower` (syntactic guard walk, no reading of the dataflow).
> **To reconfirm:** the exact paths of `fault_lower` and `interface.rs`.
**What blocks**: two of these pieces are not wired; the third has no caller.
**Bench / repro**: `dijkstra_heap` (`recv.get(i)` / `recv.set(i)` in the sift
loop).
**Guard**: to write — a `dijkstra_heap`-like sample where the bounds check
disappears under `-O1`.
**Cost**: 🟡.
**Depends on**: blocks §1.8 and §1.13.

### 1.13 — The postcondition of a window predicate does not reach the bounds

`if (!spanFits(buf, offset, len)) { throw … }` establishes, over the whole rest of
the body, `offset ≥ 0`, `len ≥ 0` and `offset + len ≤ buf.length`. No analysis
knows it: tier 0 (`bounds::infer`) only narrows from a written comparison
(`docs/internal/sema/typing/bounds-analysis.md`, table "Tier 0"), and `relational`
composes comparative guards, not the result of a call. Yet the predicate is a
conjunction of comparisons on its parameters and the length (`std/text`
`spanFits`).

Three sites of an md5 program pay for it, each worked around in the source:

| site | guard kept | workaround |
|---|---|---|
| `tail[len - (len / 64) * 64]` on an `i8[64]` | the bound: `len ≥ 0` unknown, and the identity `a - (a / b) * b ∈ [0, b)` is not modelled | `len & 63`, which the mask rule bounds |
| a word read as four bytes indexed `data[base + 64·blk + 4·k + j]` | four guards against the header length per word | a read typed by `ptr<u32>` in an `unsafe`; `getU32LE` now makes it a checked access, which the bounds hoisting covers in the loop |
| `self.block[self.blockLen] = 0x80` | `blockLen < block.length`: `update` writes `blockLen = left` with `left = len - (len / 64) * 64`, and the class invariant does not close without the identity above | none — one comparison per `finish` |

`toHex` adds a variant: `out[2 * i]` with `out.length == 2 * bytes.length`, a
coefficient relation that the difference domain does not express.

The same fact is missing in another form in a growing write buffer: `putWord`
calls `reserve(4)` then writes a word at `length`, and the write's extent guard
survives at every site (`length + 4` in `i32` can wrap around, and nothing knows
that `reserve` established `length + count ≤ bytes.length`). It is a method
postcondition on a field, not a comparison written in the calling body. Worked
around in the source: `reserve` compares in `i64`, and the writes that follow it
are unchecked under `unsafe`, justified by its postcondition.

**Missing fact**: project at the site `if (!f(args)) { exit }` the postcondition
of a pure predicate whose body is a conjunction of comparisons; and, in `range`,
the interval `[0, b)` of `a - (a / b) * b` is constant when `a ≥ 0` and `b > 0`;
and, for the `reserve` case, the postcondition of a method projected onto the
fields of its receiver at the call site.

**Where**: the reference reading is `docs/internal/sema/typing/bounds-analysis.md`
(table "Tier 0"); the write would be in `hir_analyses/bounds/range` for the rule
`a - (a / b) * b`, and in `hir_analyses/bounds/relational` for the two
projections.
**What blocks**: the two projections wait on §1.12; the `range` rule depends on
nothing and can go on its own.
**Bench / repro**: the program `tests/programs/md5` (`tail[len - (len / 64) * 64]`,
`self.block[self.blockLen] = 0x80`, `putWord` after `reserve(4)`).
**Guard**: to write — a `range` rule on `a - (a / b) * b` and a sample that no
longer keeps `tail[…]`.
**Cost**: 🟡.
**Depends on**: §1.12 for the two projections; the `range` rule is free.

### 1.14 — A bounded field whose address is taken, and the dead arm of `r.inclusive`

Two remainders of the reading of field windows and held ranges. (1) A bounded field whose address is taken (`&c.v`) is still read as its window, whereas a write through that address skips the storage gate; a parameter has the same precedent, a local is poisoned on `&`. A whole-program `AddrOf(Field)` set is needed. (2) `for (i of r)` on a held range writes two loops under `if (r.inclusive)`; the inclusive arm is dead at runtime when the constructor is a `lo..hi`, but `0..=4` on an `i32[4]` keeps its test there. **Repro**: `let r = 0..4; for (i of r) { s += a[i]; }`, first `Index` of the HIR `Checked`. **Missing fact**: the value of `r.inclusive` known at the constructor, and the notion of an unreachable arm in the interpreter. **Guard**: to write. **Cost**: 🟡.

### 1.15 — Range stamps arrive after the transforms that would read them

What `range` proves is a flow fact, set in phase 5 after `cse`, `licm` and `auto_vectorize`: these three rows do not see it (a divisor bounded only by `range`, such as the induction of `for (d of 1..n)`, is neither hoisted nor merged), and the ceiling that `range` stamps on a `for` (`range/counter.rs`) arrives after `loop_unroll` and `auto_vectorize/legality.rs`, so it only reaches the `!prof` weight. `index_signedness` runs before `range` and does not read its intervals: `seed & 255` stays `Signed` and a `lo..hi` bounded by `range` stays `MixedSigned`. **Repro**: `let i : i32 = seed & 255; a[i]` expects a `zext`; `for (i of 0..n)` with `n` only bounded by the call sites keeps its original `loop_unroll`.

**What is decided.** Running `range` before the movers is **wrong**: a flow fact is true at the node's position, and `licm` moves a `let` to a loop preheader that may never run (a divisor `≥ 1` only under `while (d > 0)`, once hoisted, becomes an `sdiv` by 0). Until the last movement row has run, the HIR carries only **position-independent** facts: literals, and declared windows of slots that the body neither writes nor takes by address (`BoundedSlots`, which already feeds `div_guard`, `trip_count`, `LaneSpan::is_profitable` and `window_seed`). Flow facts remain set after the movements, on the node, by `range`.

**What remains (P, no further interpretation).** `range` raises, on the node, monotonically and through one gate each: `idx_signedness` towards `KnownNonNeg` and `RangeBinary.signedness` towards `BothNonNeg`. Rejected: an interval pass before the transforms (unsafe), the same pass twice (doubles the cost of `range`), an incremental pre-pass (the `len_source` is missing before). **Guard**: to write, a test where `range` raises `idx_signedness` without ever lowering it. **Measure before starting**: compile time on `tests/programs/jpeg`, `md5`, `mario3d` (`axle build -O 2 --timings`, median of 5) and `--emit=decisions` before/after. **Cost**: 🟡.

### 1.16 — What a loop's ceiling still does not reach

The `trip_count` is stamped from the intervals for a `for` (`range/counter.rs`), but
`short_trip` only refines `while`; `auto_vectorize/bounds.rs` (`owed_prechecks`) refuses a runtime start even
`i32<0..3>` and does not remove the precheck when `n : i32<0..N>` covers the buffer; `hir_passes/idioms/array_idioms/array_move.rs` refuses
any memset/memmove with a runtime bound; `bind_induction_range` only binds literal bounds;
`mul_induction.rs` ignores the window of the variable; `licm/load_hoist.rs` treats every `Index` as trapping
even `Elided`. **Repro**: `for i of 0..n { t = t + a[i]; }` with `n : i32<0..6>` then `memmove`
over the same range. **Missing fact**: read the interval of `hi` in each. **Trap**: `AtMost` is an upper bound;
an empty range is clamped. **Cost**: 🟡.

### 1.17 — Non-negativity is rewritten, and `range` does not feed `index_signedness`

`range` now records the indices and loop bounds proved `≥ 0` in `nonneg_values`, and a window `lo >= 0` seeds
`index_signedness`; nothing reads these entries yet. What remains: the order (`index_signedness` runs before
`range`, see 1.15), and the literal-only reads of `hir_passes/numeric/strength_reduce.rs` (`dividend_is_nonneg`),
`loop_bounds_hoist/exactness.rs` and `keys.rs`. **Repro**: `let i : i32 = seed & 255; a[i]` expects a
`zext`. **Missing fact**: that `index_signedness` reads the interval fact through the single gate
`nonneg_facts`. **Cost**: 🟡.

### 1.19 — The facts LLVM does not receive

Three leftovers. (1) `NarrowingFit` has no unsigned read: an `UnsignedValue` would give `trunc nuw`
when the operand's interval fits in `[0, 2^N − 1]`, whatever the sign of the source type, and
`range/carry.rs::narrowing_fit` and `hir_builder/expr/primitive_members/convert.rs` are the two writers
(`settle_value_fit(fits: bool)`), both to be extended to three verdicts; `casts.rs::narrow` would read the variant. **Repro**: `let b : u8 = (n & 255) as u8` with `n : u64`
emits `trunc` without `nuw`. **Missing fact**: the variant and its stamp, an operand whose interval is
non-negative being the only case where the unsigned read equals the signed read. (2) A bounded field carries
no `!range` at the read, deliberately: a foreign or `unsafe` write, and the zero of a new object, would
falsify the promise; it depends on §1.21. (3) The window is announced only on a function that only direct
calls reach (`HirFunction::windows_are_kept`): a function value, a trait dispatch entry or a `spawn` target
receives none, although their callers pass through the same gate (`check_indirect_signature`, the exact
equality of trait and function-value signatures). **Repro**: `fn f(c : i32<0..28>) : i32 { … } let g = f; g(3)`
— `f` comes out without `range`. **Missing fact**: a proof that every caller emitted outside the argument
coercer (the dispatch table, the `spawn` thunk, the coroutine driver) passes values already held to the
window. **Cost**: 🟡.

### 1.20 — Language decisions that the windows make possible

Not to be decided alone. `match` on `i32<0..2>` without `_` (exhaustiveness reads no window; interval
coverage lives in the kernel, `Window::declared`); `E::from(r)` with `r` in the set of discriminants (the
final `null` is unreachable); ceiling of a known `new T[n]` (`CountCeiling`) to choose the stack
(`alloc_routing` runs before `range`); packed bounded fields (`i32<0..28>` in one byte, ABI impact on
`extern "C"`); `E0809` raised for `i32<0..28>[]` and `Range<i32<0..28>>`; stdlib surface in `Range<T>` (no
`Range<` in the stdlib). **Cost**: 🟠 per point.

### 1.21 — A bounded field whose window excludes 0 is not a premise

An object is born at zero: a class without a constructor that assigns it, or `var s : S;` for a struct left
at its default, writes 0 into the field without going through the storage gate. A window `[1, 5]` is therefore
false at the first instant, and `range` reads a field window only if it contains 0. **Repro**:
`class Cell { pub v : i32<1..5>; } … a[new Cell().v - 1]` indexed −1 when the field was read as `[1, 5]`.
**Missing fact**: require, for such a field, an assignment in every constructor (the E0740 check on fields
whose zero is a dangling owner, extended to zero outside the window) or a default value, and refuse
`var s : S;` for a struct that carries one. Then the window becomes a premise for every field.
**Guard**: a `compile_fail` for the missing assignment and the sample `bounded_field_window_without_zero_stays_checked`.
**Cost**: 🟡.

### 1.22 — Shape debts left by the window work

`range/eval.rs` is 447 lines of production code (cap 450) with an `eval` of about 400 lines: cut it by family
(arithmetic, containers, control, calls, fields). `HirUnaryExpr.exactness` only makes sense for integer `Neg`,
but every unary carries it: a negation payload. The exported signature of a stdlib module loses `Bounded`
(`build_modules/metadata.rs`, `build/metadata.rs`): a caller reads the base type and skips the check on which
the parameter's premise rests; inert as long as no stdlib source uses a bounded type, to be refused at the
export gate the day one does. `tables/builtin_properties.rs::code_property` is a free function (CONV-041).
**Cost**: 🟢.

---

## 2. The shape of loops

### 2.1 — The **masked** reduction is not vectorised

`euler1`: `sum += i` guarded by `i%3==0 || i%5==0`, scalar. LLVM
turns even the branchless form back into a branch. **The largest isolated gain in the
catalogue**
(figure in the bench, not copied here).

`auto_vectorize` **has** a reduction path (`hir_passes/loops/auto_vectorize/reduce.rs`,
`ReducePlan`); what it does not do is the *masked* reduction, and its loop body is an
`Assign` to a vector accumulator, not a `VectorOp::Store` — hence the fact that
`loop_unroll::vector_main` ignored it for a long time.

**Missing fact**: recognise the masked reduction, and prove that the i64 accumulator does not overflow on a
vector step — **gated on §1.5**.

**Where**: `hir_passes/loops/auto_vectorize/reduce.rs` (`analyze_reduction`, which refuses a body that is not
a single accumulator assignment).
**What blocks**: the masked body is not a bare accumulator assignment, and the overflow bound of the vector
step is not proved (§1.5).
**Bench / repro**: `euler1` (`sum += i` guarded by `i%3==0 || i%5==0`).
**Guard**: to write — a test in `reduce.rs` where the masked reduction is vectorised, red without the recognition.
**Cost**: 🔴.
**Depends on**: §1.5.

### 2.3 — External unroll ceiling

`for pass of 0..5 { … }` around a hot loop is fully unrolled:
copies of an already unrolled body, with no gain.

**Missing fact**: a verdict "no unrolling" for a small-count outer loop (≤ 8) that contains a non-trivial inner loop.
**Where**: `hir_analyses/loops/loop_unroll/mod.rs` (stamps `LoopUnrollDirective` on
every loop); the verdict is `crates/0-base/axle_hir_core/src/verdict/control/loop_unroll.rs`.
> **To reconfirm:** that the heuristic of `loop_unroll` does not already handle this case, before writing the rule.
**What blocks**: no verdict exists for "small-count outer loop".
**Bench / repro**: the `for pass of 0..5` form described above, in a bench with a hot inner loop.
**Guard**: to write — a test of `loop_unroll` that sees `Disable` on the outer loop.
**Cost**: 🟢 (gain in IR and binary size, not in run time).
**Depends on**: none.

**Measurement (blockland, 2026-11-12).** The case is not handled, and it compounds: the directive is set at
**each level** of a nest, so the factors multiply. `McLight.copyNibble`
(`ludax/games/blockland/src/render/render_light.axle`, 17 lines: four nested loops
`sec`, `ly`, `lz`, `lx`, the three inner ones with a count of 16, a body of two accesses) comes out of codegen
as 194 lines of IR, of which the four latches carry `!{!"llvm.loop.unroll.count", i32 8}`. After
`-O 3`: 284 527 lines, 25 914 blocks, 8^4 = 4 096 copies of the body (8 194 `axle_panic_oob`
guards, 17 408 stores). That is 36 % of the module's lines and, passed through `llc -O3`,
1 501 793 bytes of code out of the 3 285 653 of the whole program, that is 46 % of the text for a
function that runs twice per lit column. Same shape, smaller: `pkShrink`
(`ludax/src/render/pathlight/pathlight_post.axle`, two stamped latches) goes from 184 to 15 632
lines and 100 KB; `McView.fillCache` (three stamped latches) from 403 to 27 509 lines. Measured on
`axle 0.20.0-dev` (`cc52237` then `9dff274`) and identical on the `0.20.0` release. The cost is therefore
not only size: build time (`-O 3`: 59 s for the binary) and the instruction cache of the thread that runs
1.5 MB of linear code are to be measured, and the **Cost** line above is to be revised accordingly. Minimal
rule the measurement suggests: do not stamp a count on a loop that contains a loop which is itself stamped.

### 2.4 — Loop fusion

`nucleotides` re-reads `seq` in each of its loops: a single sliding-window pass would divide the traffic by 5
(`seq` is immutable, the counting tables are disjoint). Same shape, smaller, on `fill` then `consume`
of the same array.
**Missing fact**: the proof that there is no dependence between the two bodies.
**Where**: no fact of this kind is stamped today; the writing would be a pass in `hir_analyses/loops`, the
verdict being read by `loop_unroll`.
**What blocks**: there is no inter-loop dependence analysis, and `seq` is not identified as immutable across
the two loops.
**Bench / repro**: `nucleotides` (`seq` re-read in each loop).
**Guard**: to write — a sample where the two loops are fused, and a counter-example where a `seq` written between
them forbids the fusion.
**Cost**: 🟡.
**Depends on**: none.

### 2.5 — The quantiser has no vectorisable shape: it is a transposition

`quantizeBatchScalar` is not blocked by an induction step but by the shape of the data. Vectorised on `lane`,
the store `coefficients[… + 64·lane + …]` is a scatter with step 64 (the worst instruction of §2.7); vectorised
on `position`, it is the read `samples[16·position + lane]` that becomes a gather with step 16. No loop order
is contiguous at both ends: the SoA → block pass is a transposition, and the vector kernel would do it in registers.

`auto_vectorize` also refuses, in the order it tests them: the non-trivial destination index, the shifted source
(`16·position + lane`), the `Cast` and the `quantizeWith` call in the value, the mixed widths (i32 → i16), and a
body with ternaries, i64 multiplications and variable shifts once inlined. `pmullw` would further require a
16-bit interval proof (§1) and the idiom `(a*b)>>16`.

**Missing fact**: a transposition in registers, recognised or written at the surface (`shuffle` on `Vec`s),
rather than a loop vectoriser. Admitting the shifted source `s[offset + i]` alone vectorises only a cold loop of
an image reader (the header parser) and breaks the module's "same index" argument for absence of dependence: it
would need `offset ≥ 0` or two buffers proved distinct.

**Where**: `hir_passes/loops/auto_vectorize` (refusals listed, in the order of the test); the transposition in
registers would be a surface writing (`shuffle` on `Vec`s, `crates/0-base/axle_hir_core/src/vector/op.rs`).
**What blocks**: no `VectorOp` transposes, and the SoA → block shape is not recognised.
**Bench / repro**: `quantizeBatchScalar`.
**Guard**: to write — a `simd` sample that transposes 16 lanes and compares with the scalar version.
**Cost**: 🟡.
**Depends on**: blocked on the shape of the data, not on a pass; §1.3 for `pmullw` (16-bit interval proof, §1).

### 2.7 — The vectoriser picks the wrong loop of the nest

`BlockBatch.fill` fills an array by blocks (`samples[p · 16 + b]`). At the raw IR, the function contains **no**
`masked.scatter`; the final IR carries some `vpscatterqd`. It is LLVM that created them: facing a nest of three
loops, it vectorised the inner loop `x` (step 16 in memory) instead of the loop `lane` (step 1), and a
vectorisation with step 16 is a scatter.

**Where**: `hir_analyses/loops/loop_unroll/strided.rs` (detector of a scatter with a non-constant step, which
stamps a directive) and `loop_unroll/mod.rs` (one `LoopUnrollDirective` per loop, with no verdict on the order of
the nest).
**What blocks**: no fact says "this loop is the wrong one"; the detector looks at only one loop at a time.
**Bench / repro**: `BlockBatch.fill` (fill by blocks of 16).
**Guard**: to write — an IR test where the `lane` loop carries the hint and the `x` loop no longer vectorises into a scatter.
**Cost**: 🔴.
**Depends on**: none.
`vpscatterqd` is the worst vector instruction on Zen — centred on a hardware `vpscatterqd`, then on an unrolled
scalar loop, for an eight-byte fill.

**Missing fact**: an interchange order (`llvm.loop.interleave` / the swap of the nest) — or, on the Axle side, the
recognition that the contiguous loop of the nest is the outer one, and the stamping of a hint accordingly.
`loop_unroll` already stamps one `LoopUnrollDirective` per loop; it has no verdict for "this loop is the wrong one".

---

### 2.8 — A body with several stores is not vectorised, and that is the colour conversion

`auto_vectorize` only admits a body with **one** write, indexed like its sources:
"the body is not one `d[i] = <expression>`", 39 of the 70 refusals that the decision journal records on
`tests/programs/jpeg` (22 others fall on "a bound is not a literal", 2 on "not a same-index rebuild").
The RGB → YCbCr conversion of `convertRowsScalar` is three stores and three reads at step 3
(`pixels[3x]`, `[3x+1]`, `[3x+2]`): it is refused. At `-O3`, LLVM vectorises it itself — `<48 x i8>` loaded,
three `shufflevector` at step 3, the fixed multiplication in `<16 x i32>`, readable between the entry and
`convertRowsScalar.exit` of `transformMcuRow`. At `-O1`, where LLVM's vectoriser does not run (`vector.body`:
zero in the `-O1` IR of jpeg), it stays scalar.

**Measurement.** `tests/programs/jpeg`, kodim01, `-q 75 --sampling 420 --bench 7`, by duplicating the call (the
second pass rewrites the same result): the colour step costs 0.625 ms at `-O1` against 0.220 ms at `-O3`, on an
encoding that goes from 1.49 to 0.90 ms. Two thirds of the `-O1` → `-O3` gap therefore rest on this single loop,
and `-O1` is the default level.

**Missing fact**: the two facts that sema already knows how to state separately but does not use together: the loop
has a bound common to the three stores, and the three destination arrays do not alias (each is a field of a
distinct object). The second is the alias proof that §5.1 calls for.

**Where**: `hir_passes/loops/auto_vectorize/` (the "one store" refusal); the framework already exists
(scalar residue, reduction version).
**What blocks**: admitting a multi-store body requires a non-alias proof between destinations, which the module
cannot read (§5.1). The shifted source `s[3·i + k]` is already recognised by LLVM's vectoriser; it is the alias
that is missing.
**Bench / repro**: `tests/programs/jpeg` (`bench/run_matrix.ps1`), the scalar oracle already being written
(`src/color/ycbcr_scalar.axle`).
**Guard**: a sample that compares the vectorised conversion with the scalar oracle over three widths
(a multiple of 16, a residue, 1 pixel).
**Cost**: 🟡.
**Depends on**: §5.1 (alias fact); §1.3 if the 16-bit width (`pmullw`) is the target.

---

## 3. The effects — what a call does not do

### 3.4 — The cold path of a `catch` is not marked cold

Partly established: `branch_weights.rs` carries a `BranchProfile::ExceptionUnwind`
(`!prof`) on the raise branch after the `axle_has_exception` poll
(`optimization/metadata.md`, section `!prof`). Two points remain. The entry points of the
`try`/`catch` carry no attributes. The table of exception classes is registered once per process in any program that
contains a `try`, and these calls survive `-O3`.

**Missing fact (residue)**: for the registration, decide at emission whether this program can raise this class
(the question section 7 asks about the raising call). For the `catch` itself, a `BranchProfile` on the poll test,
to be distinguished from `ExceptionUnwind`.
> **To reconfirm:** that the `catch` branch (and not only the raise path) stays unweighted, and that the
> registration of the table is emitted unconditionally.

---

### 3.5 (§392) — A spawn with a boxed result pays an exception poll even when the target is proved non-throwing

`widen_call_result` emits `axle_has_exception()` before boxing any composite result (`Tuple`, `Array`, `User`
that is not a handle), without consulting the `may_throw` fact of the callee — although the fid is available on
both forms (`ConstructorLaunch.ctor_fid`, `resolve_callee`). Every other site in the file sanctions its poll by
the stamp; the rule documented in `exceptions.md` ("codegen skips the check for calls proven non-throwing")
is not followed here.

**Where**: `crates/3-codegen/axle_codegen_lowering/src/concurrency/thunk.rs` (`widen_call_result`).

**Docs**: `docs/internal/codegen/lowering/exceptions.md`, `docs/internal/codegen/lowering/concurrency.md`.

**What is missing**: nothing — the fact exists (`callee_may_throw`); it is the read that is not done at this
site. The cost is a runtime call that cannot be folded, per spawn with a non-throwing composite result.

**Guard**: an IR-text test: a spawn of a function proved non-throwing with a boxed result does not emit `axle_has_exception`.

### 3.6 (§393) — The catch chain builds an `icmp eq`/`or` cascade of O(subclasses) per clause

Each `catch` clause compares the exception's type id against each catchable subclass through a chain of
`icmp`/`or` — O(classes) per clause, O(clauses × classes) per site. The same file knows another way: trait
dispatch already builds a `TagSwitch` in O(1) per arm.

**Where**: `crates/3-codegen/axle_codegen_lowering/src/exceptions/dispatch.rs` (the catch chain, `match_any_id`);
`expr/trait_dispatch.rs` holds the `TagSwitch` form to follow.

**Docs**: `docs/internal/codegen/lowering/exceptions.md`.

**What is missing**: the switch on the ids for the catch chain — the form exists in the file, the catch clause
does not use it.

**Guard**: an IR-text test on a multi-class catch: the arm is a `switch`, not a cascade of `icmp`.

## 4. Strings

Four levers, one fact: the **length of a string** is not a fact that sema carries.

- The hash is in **two passes** (scan for the NUL for the length, then FNV) →
  single-pass, hash up to the NUL.
- `.equals` compares byte by byte → `memcmp` (the lengths are already equal,
  the buffers are noalias).
- The invariant `byte_len` is not hoisted → `speculatable`.
- The length should be materialised **once** and reused by the hash and by `equals`,
  instead of a scan plus two FFI calls.

**Benchmarks**: `hashmap_string`, `strmap`.

**Missing fact**: a string length materialised once by sema and read by the hash and by `equals`.
**Where**: no length stamp is found; the lowering of strings is `axle_codegen_lowering/src/` (to reconfirm before writing the pass).
> **To reconfirm:** the exact path that computes the length today at the hash and at `equals`.
**What blocks**: the length is not a fact of `HirProgram`; the hash rescans the NUL.
**Guard**: to write — an IR test on the hash: a single scan.
**Cost**: 🟡.
**Depends on**: none.

---

## 5. Memory, and what is said about it to LLVM

### 5.1 — Distinct TBAA / noalias for parallel arrays

`keys`/`vals`, `ctrl`/`data`, `states`/`values`: spurious may-alias between arrays that sema knows are disjoint.

**Missing fact**: the disjointness of two arrays of the same object, stamped by sema, so that codegen
transcribes it as `noalias` or as a distinct tag.
**Established**: the struct-path TBAA tree exists (`tbaa/tree.rs::field_tag`, a tag `{struct, leaf, offset}`
per field): two **fields** of the same type are therefore already distinct. The residue is the case of parallel
arrays, which are `T[]` pointers to the same element, hence of the same leaf.
**Where**: the writing would be a `hir_analyses` pass (the disjointness), the reading `axle_codegen_lowering/src/optimization/metadata/tbaa/`.
> **To reconfirm:** that the disjointness of `keys`/`vals` is not already carried by the `AliasMap`.
**What blocks**: no disjointness fact between two `T[]` of the same object.
**Bench / repro**: the pairs `keys`/`vals`, `ctrl`/`data`, `states`/`values`.
**Guard**: to write — an IR test where two loads from parallel arrays carry distinct tags.
**Cost**: 🟡.
**Depends on**: none.

### 5.2 — The real alignment of large allocations

`huge_calloc` returns pages; the vectors are stamped `align 8`, never 64.
The fact exists on the allocator side; it is not stamped.

The defect is wider than large allocations: **every** allocation claims the alignment of the **element** and
nothing more — `align 1` on a `u8[]`, `align 2` on an `i16[]`, `align 4` on an `i32[]` — whereas `malloc`
guarantees 16 and the allocator's class table guarantees more at the next tier. The module of
`vector_builtins::memory` states the rule and justifies it (the low bound is *safe*, the high bound would be
false for a free `i`), so the gap is not in the formula but in the **fact that
feeds it**: `align(base)` today
means "what the allocation claimed" and should mean "what the allocator promised for this tier". A
`load <16 x i32>` on an `i32[]` comes out at `align 4`.

And the formula itself is conservative on one point that the DCT pays for: it computes
`gcd(align(base), sizeof(elem))`, correct for a **free** `i`, but the index of a DCT loop is `i ≡ 0 (mod 16)`.
The real guarantee is then `min(align(base), align(elem) << ctz(i))` — the `gcd` ignores the zero low bits of
the index, which are exactly the information available.

**Missing fact**: an `AllocGuarantee` stamp (what the allocator promises for this tier), read by `lane_align`
in place of the claimed alignment; and the `ctz` of the index when it has one. Same subject as §6.0 (the
`align(n)` in return position, blocked on the kernel side).

**Established**: the transport of a proven alignment exists (`ProvenAlignment` in
`axle_codegen_llvm_kernel/src/annotate/attributes/align.rs`, and `lane_align` in `vector_builtins/memory.rs`, which reads the
alignment of the element).
**Where**: the writing would be an `AllocGuarantee` stamp on the `hir_analyses` side, read by `lane_align`.
**What blocks**: no stamp carries what the allocator promises per tier.
**Bench / repro**: a `load <16 x i32>` on an `i32[]`, which comes out at `align 4`.
**Guard**: to write — `crates/6-tools/axle_cli/tests/integration/vector_access_align_ir.rs` extended to the tier case, red without the stamp.
**Cost**: 🟡.
**Depends on**: §6.0 of `perf.md` (the `align(n)` in return, on the kernel side).

### 5.3 — `noalias` at the **call site** of an allocation that does not escape

The declaration of `malloc` carries `noalias` on return (attribute catalogue);
what is missing is the attribute at the site, when sema knows that the result does not
escape.

**Established**: the return `noalias` is only set on an allocation proved fresh
(`docs/internal/codegen/optimization/attrs-param.md`, "noalias on the return";
`axle_codegen_llvm_kernel/src/annotate/attr_plan.rs::allocator_plan`).
**Missing fact (residue)**: the same attribute at the call site, when the object does not escape, decided by
sema and not at lowering.
**Where**: the writing would be in `hir_analyses/escape`; the reading at the call site in `axle_codegen_lowering/src/mem/`.
> **To reconfirm:** the exact point of the call site where the attribute would be set.
**What blocks**: the escape analysis does not stamp a "not escaped" fact readable at the site.
**Guard**: to write — an IR test on a non-escaping `malloc` that carries `noalias` at the site.
**Cost**: 🟡.
**Depends on**: none.

### 5.4 — The two `malloc` guards, and what blocks them

Two patterns remain in the IR of the `collections/` benches: the sign guard of the count (`arr.size.cmp`) and
the checked size product (`umul.with.overflow`). Both mechanisms are in place and fire as soon as a bound exists:
`array_count_check_downgrade` downgrades the sign guard on a count that `range` has bounded, and
`proven_count_ceiling` + `array_total_bytes` emit the bare product when `ceiling × sizeof(elem) + header` fits.
The two guards remain **separate**: non-negativity is what makes the unsigned reading of the product
*meaningful*; it cannot discharge the overflow.

**What blocks them is §1.6**: on containers the argument is `self.cap * 2`, and the interval domain does not
bound the read of a field. The fact `cap ≥ 1` exists, but in the other system (the relational engine, as a
class invariant). Two routes: make `range` follow the fields, or export to `nonneg_values` the precondition that
`grow_precondition` already computes. The second is smaller and half-built.

### 5.5 — The null guard at teardown

`arr.free.guard.null` remains at every release of an array field. The fact "this field receives a fresh
allocation at the constructor and is never reset to null" is stamped nowhere, and it touches `synth_destructors`.

**Where**: `hir_passes/memory/synth_destructors/mod.rs` (the synthesised destructor, tested by
`synthesises_dtor_for_owned_array_field`); the guard is emitted by `axle_codegen_lowering/src/mem/`.
**What blocks**: no fact "field allocated at the constructor, never reset to null" is stamped; the destructor
cannot omit it.
**Bench / repro**: `arr.free.guard.null` in the IR of the `collections/` benches.
**Guard**: to write — an IR test where the destructor of an array field no longer emits the guard.
**Cost**: 🟢.
**Depends on**: none.

### 5.6 — What only concerns the debug build

Gathered here so as not to pollute the rest, and named for what it is: codegen's **unconditional** emission
runs at every level, `-O0` included, so improving it is only visible where nothing else runs. This is not a
missing fact, it is build comfort.

- `const_div` gates the magic-multiply on `width == 64`, so a `% C` in i32 /
  i16 / i8 stays a raw `srem`. Extend it to the widths below 64.
- A `srem` with a constant non-power-of-two divisor could be lowered to a Granlund sequence at HIR level.

The rest of what the audits classed as "-O0 only" — no mem2reg / LICM /
CSE on field loads, inter-block CSE, scalar reductions, non-CSE'd casts —
**is not an entry**: it is the definition of `-O0`.

### 5.7 — Fast-math, opt-in

`simd_sort`: `fdiv /1000` → multiplication by the reciprocal (`arcp`); the NaN fixups of `fmax` → `nnan`;
`fptosi.sat` → `fptosi` when the operand is bounded and non-NaN (divides the guard chain per lane). On the
`math` side: const-fold of `cbrt`/`hypot`, `round` → `@llvm.round`. And `Math::sinCos` is **two calls**
(`sin` then `cos`, no `sincos` fusion).

**Floating-point** reductions are not here: reassociation is illegal under `FpMode::Contract`, and it is
`@float(fast)` that opens it, at the one source that writes it.

**Established**: `FpMode` (`crates/0-base/axle_hir/src/program/model/functions/function.rs`) and the refusal of float sums
without `FpMode::Fast` (`auto_vectorize/reduce.rs`).
**Missing fact**: the transformations above, each under a fact stamped by sema, so that a `@float(fast)` opens
the way without codegen deciding it again.
**Where**: `hir_passes/` (the stamp) and `optimization/intrinsics/fast_math.rs` (the reading, driven by
`HirFunction.fp_mode`).
**What blocks**: `arcp`, `nnan` and `fptosi.sat` are not stamped by sema.
**Bench / repro**: `simd_sort` (`fdiv /1000`, NaN fixups of `fmax`); `math` (`cbrt`, `hypot`, `round`).
**Guard**: to write — an IR test where `fdiv` by a constant carries `arcp` only under `@float(fast)`.
**Cost**: 🟡.
**Depends on**: none.

---

### 5.8 — A static array passed through a temporary expression is copied at each site

`array_arg_pointer` (`crates/3-codegen/axle_codegen_lowering/src/expr/args.rs`)
has an address to pass only for a `Local` or a `Param`. For any other static array — a literal as an argument,
the result of a call — it lowers the value and spills it into an entry alloca, once per occurrence. Semantically
sound; the rest is a copy of the array per call site.

**Missing fact**: that sema stamps, for the argument, that it is a temporary array whose address can be passed
without a copy (or that it is a `Local` after materialisation). Today the decision is taken at lowering.
**Where**: `expr/args.rs::array_arg_pointer` (reading); the writing of the stamp would be in `hir_passes` / `hir_analyses`, per CONV-001.
**Bench / repro**: no known hot site; to be taken up the day a hot site passes temporary arrays.
**Guard**: `test_array_arg_pointer_spills_each_computed_argument_for_itself` (`expr/args_tests.rs`) holds that an occurrence
has its own spill; to be replaced by the test of the stamp once it exists.
**Cost**: 🟢.
**Depends on**: none.

---

### 5.9 (§394) — An array-value receiver is spilled into an entry alloca at each access site

For a non-`Local`/`Param` array-value receiver, each access `arr[i]` materialises the receiver in its own entry
alloca (alloca + copy), with no CSE across sites: `arr[i]` and `arr[j]` on the same computed expression
duplicate the spill.

**Where**: `crates/3-codegen/axle_codegen_lowering/src/mem/index/receiver.rs` (`entry_alloca_init` per site).

**Docs**: `docs/internal/codegen/lowering/memory.md`.

**What is missing**: a fact "this access receiver is already materialised in this block" (the family of per-block
caches in `ctx/cache/` is the gate); the prerequisite is to prove that the receiver expression is pure and free of
side effects between the two sites — a fact the decision journal could carry.

**Guard**: an IR-text test: two accesses on the same computed receiver share one alloca.

## 6. The backend and the linker

| Item | What blocks |
|---|---|
| `.eh_frame` / `.eh_frame_hdr` emitted even for a 100 % `nounwind` binary | inkwell 0.9 exposes no seam `TargetOptions` equivalent to `-fno-asynchronous-unwind-tables`. The sema fact (`may_throw` empty) already exists; only the emission channel is missing. |
| `internal_linkage_default` set to `false` for emission paths outside the CLI | A policy decision (harden the default, or document that every path producing a standalone executable must enable it), not yet taken. |
| The runtime `.a` is built `target-cpu=generic`, never re-tuned `--native` | Really open, but only for calls that stay out of line (inline declined, cross-compile, or the documented exceptions `axle_weak_decrement` / `axle_mutex_lock` / `_unlock`) — a fully inlined native-IR leaf is codegen'd into the host-tuned body of its caller, whatever its own attributes. Minor. |
| RELR (`-z pack-relative-relocs`) | Deliberately deferred: requires a glibc loader ≥ 2.36, below the supported floor. To revisit if that floor rises. |

---

## 7. Blocked on a missing prerequisite

What has come out of the sheets without being implementable as it stands. Each entry says
what blocks, not only what is missing.

| Item | Missing prerequisite |
|---|---|
| CSE: redundant load elimination (`Key::Field`) | An aliasing fact stamped by an `hir_analyses::*` pass. None exists. |
| Inter-block CSE / GVN (PRE) | A dominator tree over the HIR. None exists; the only building block is `axle_sema_kernel::cfg::CfgGraph` + `solve_forward`, used by `drop_insertion` alone. |
| LICM: invariant pure calls | The pass has no access to the `HirProgram`; purity lives in `HirProgram::purity`, **not** on `CallEffect`. |
| Escape: merge the two walkers | The stack collector does not have the "held-by-container" fixpoint of the arena walker. Structural gain (arena → generalised stack), high soundness risk. |
| `slot_class`: coalescing of allocas | `HirLocal` has no `slot_group`; requires a liveness analysis plus a codegen read. |
| `slot_class`: lambda locals | `HirLambda` has **structurally no** `locals: Vec` — the locals of a lambda body have no `HirLocal` entry to annotate. |
| memcpy param → param | Two `T[]` params can alias at the call: the memcpy would be UB. Requires an `own` / `noalias` fact stamped in the `AliasMap`. |
| Coalesced 2D fill/copy | Requires detecting a pair of perfectly nested `ForOf`, proving the affine inner indexing `row * stride + col` with `stride` equal to the inner bound (contiguity **proved**, not assumed — Axle has no native 2D array), and generalising `recognise_fill_or_copy` to two levels. A dedicated pass, once a sample isolating the shape exists. |
| Vector gather | New `VectorOp`: no `Gather` in the enum (`crates/0-base/axle_hir_core/src/vector/op.rs`). |
| Mutual tail recursion | Analysis of tail-call cycles and multi-body fusion. |

---

## 8. Explicitly refused

Kept so that the reason is not rediscovered at every audit.

| Item | Reason |
|---|---|
| `SharedAlloc` → `HeapOwned` | The escape is function-local; an alias out of view would break the refcount (UAF / double-free). |
| `NewArray` → arena tier, outside the scalar confined case | Only a `new T[n]` confined to its frame (`HirNewArray::lives_in_arena`: scalar elements, never grown, declared outside any loop, size outside the stack slot) goes to the arena; any other keeps libc. A loop is refused because the per-iteration rewind is decided after the release; elements that release themselves wait for a per-array finaliser (`§671`). `ArrayRepeat` stays refused: `aggregates/array/repeat.rs` hard-errors on `ArenaBump` (locked by a test). |
| `x * (2^k ± 1)` → shift+add | Exact under wrap, but the gain depends on the target: a pipelined `imul` often beats shift+add on an OoO core. To gate behind a bench. |
| Floating-point reductions | Reassociation is illegal under `FpMode::Contract`; `@float(fast)` opens it at the source that writes it. |
| `unzeroed_alloc`: multi-store cover | The index-coverage proof is not worth its cost. |
| `monotonic_break`: kill only the free flag in a lambda body | Residual precision; low frequency. |
| Acquire on *store* and not on *call* | **Refused.** Acquisition at the call site copies on every call; the callee stored only once per insertion. On `hashmap_string`, part of the copies is released straight away by the
overwrite reclaim. The cost is real and its measure is in the benchmark, not copied here. Recovering it would require the callee to know whether the caller keeps the source: a second contract for `put` (a flag per call, or `putIfAbsent`), hence a conditional path — refused by construction. And these copies are not a *relative* handicap: Rust's `HashMap<String, i64>` also clones on each insert (checked in the asm), and the load stays **ahead of** it despite them. The real lever is not a second contract but a refcounted `string` — a counter in the header, at the offset where `Shared<T>` already carries its own — which replaces each copy with an inc. |

---

## 9. What the benchmarks must not do

Two moves that would make benchmarks faster are ruled out.

- **Masking the k-mer index** (`count8[k & 65535]`) removes the bounds checks of the
  `-O3` dump, and the mask is a semantic no-op. But in C and C++ there is no check to remove: the mask there
  **adds** an `and`. The move transfers a cost from the checked languages to the others. And it would erase the
  only end-to-end signal of §1.2, which owns that check as a workstream.
- **The rolling form of the k-mer** (`k = ((k << 2) | seq[idx]) & mask`) is exact and faster in all four
  languages, but it removes an axis that the benchmark's header names — and it does not make it "more
  bandwidth-bound": the read throughput stays far from a single-core stream throughput. The benchmark
  would move from ALU-bound to recurrence-latency-bound. If the form is wanted, it is a benchmark **beside**
  this one, not a rewrite of this one.

---

## Open items consolidated from the audits

Open findings the `.claude/audit/` and `.claude/ideas/` documents carried, verified against the
code when they were moved here. Each entry names the guard that keeps it fixed.

### §883 — Final Linux executables bind external calls lazily: no opt-in `-z now`, `-fno-plt`, or explicit RELRO 🟡

The final ELF executable is linked non-PIE (`RelocMode::Static`, `-no-pie`; `crates/3-codegen/axle_codegen/src/compiler/mod.rs`), and libc/libm/pthread stay dynamic. The Unix link argv (`crates/3-codegen/axle_link/src/linker/argv.rs`) passes no `-z now`, no `-fno-plt`, and no RELRO directive (the only `-z` is `noexecstack`). Each external call of a hot loop (libm `sin`/`cos`/`pow`) therefore goes through a PLT stub and lazy resolution, and the RELRO level is whatever the local driver defaults to, so two build machines can differ.

Repro: a loop of one million `pow` calls in an `axle bench` program; compare its `nm`/`objdump` output (a PLT call, lazy binding) with a link that adds `-Wl,-z,relro,-z,now -fno-plt`.

MISSING FACT: a performance mode, opt-in and measured, that adds `-Wl,-z,relro,-z,now` and `-fno-plt` on the Linux executable path, and an explicit RELRO level chosen by the mode rather than by the distribution. The `pin_reloc_flags` guard (module flags follow the `RelocMode`) must not change.

**Guard**: a link-argv test that the opt-in mode emits `-z now` and `-fno-plt` and that the default mode does not change its argv; a bench that shows the gain on a libm-heavy program.
**Where**: `crates/3-codegen/axle_link/src/linker/argv.rs`, `crates/3-codegen/axle_codegen/src/compiler/builder.rs` (`reloc_mode`), `crates/3-codegen/axle_codegen_llvm_kernel/src/machine/module_target.rs` (`pin_reloc_flags`), `docs/internal/codegen/binary/linker.md`.
**Size**: S
**Source**: `.claude/audit/perf/linker/PERF_LINKER_PIE_RELRO_2026-07-13.md` (S3 lazy binding, S3 RELRO).

### §890 — A `match` over dense integers or enum tags lowers to a compare cascade, not to an LLVM `switch` 🟠

`match_expr` (`crates/3-codegen/axle_codegen_lowering/src/expr/match_expr.rs`) tests the arms one by one: each arm emits an `icmp eq` and a `cond_br` to the next arm, so a `match` over 32 opcodes costs 32 comparisons for its last arm. `SimplifyCFG` rebuilds a `switch` only from a chain of equality tests on one value with no binding, guard or composite pattern; the arms of `match_expr` carry those forms (binders, guards, or-patterns, ranges, struct patterns), so the cascade stays. The `switch` primitive already exists (`FnBuilder::switch` in `crates/3-codegen/axle_codegen_llvm_kernel/src/builder/blocks/ops.rs`) and serves the enum drop (`stmt/drop_enum.rs`) and the trait dispatch (`expr/trait_dispatch.rs`), but no sema pass stamps a "dense dispatch" fact that a `match` could read; a search of `crates/2-sema` finds no such fact.

Repro: a `match op { 0 => …, …, 31 => … }` in a bytecode loop; `axle build --emit=llvm` shows a chain of 32 `icmp`/`br` instead of one `switch`.

MISSING FACT: a sema stamp on the `Match` node, "every arm is a single distinct discriminant without guard" (integer literal, bool, char, enum tag without binding), read by codegen, which then emits `cg.ir().switch(...)` with one block per arm; arms with a payload keep their destructuring inside their own block. The same stamp covers the enum match (which today does not share the enum drop's `switch`) and lets the merge be a `phi` instead of the per-match merge slot.

**Guard**: a sample whose IR shows one `switch` for a dense opcode `match` (IR test), and a `compile_pass` sample where a guard or a binding in one arm keeps the cascade (no behaviour change, the non-dense case).
**Where**: `crates/3-codegen/axle_codegen_lowering/src/expr/match_expr.rs`, `crates/3-codegen/axle_codegen_lowering/src/expr/match_enum.rs`, `crates/3-codegen/axle_codegen_llvm_kernel/src/builder/blocks/ops.rs` (`switch`), `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/match_expr/mod.rs` (the stamp).
**Size**: L
**Source**: `.claude/audit/perf/codegen/PERF_CODEGEN_SWITCH_TABLE_2026-07-13.md` (S1, S3, S3; the audit names S1 "the highest-value codegen item of the campaign").

### §920 — A `match` on an enum is a chain of tests, not a jump table 🟠

REPRO (read in the code, not run): `axle_codegen_lowering/src/expr/match_enum.rs` and `match_expr.rs` emit one `cond_br` per arm; a `switch` is built only in `drop_enum` and `trait_dispatch`. No density fact is stamped by sema.

**Guard**: an IR-text test on a dense six-variant `match`: the arm selection is a `switch`, not a cascade of `icmp`.
**Where**: `crates/3-codegen/axle_codegen_lowering/src/expr/match_enum.rs`, `match_expr.rs`; the fact is stamped in sema (`hir_analyses`).
**Size**: L.
**Source**: `.claude/audit/perf/codegen/PERF_CODEGEN_SWITCH_TABLE_2026-07-13.md`; `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md` §21 (lever "dense match as a jump table").

### §921 — No devirtualisation on sealed classes 🟡

REPRO (hypothesis, to be confirmed by running it): a trait call on a receiver whose class has no descendant keeps the `switch` over `__type_id`. `hir_passes/dispatch/sole_class_bodies.rs` removes that `switch` only when every descendant shares one body.

**Guard**: an IR-text test: a call on a class with no descendant is a direct call; a test that adding an override brings the `switch` back.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/dispatch/sole_class_bodies.rs` (the fact); read on the codegen side.
**Size**: M.
**Source**: `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md` §21 (lever "devirtualisation on sealed types").

### §922 — No profile-guided optimisation (PGO) input is consumed 🟢

REPRO (searched, not run): `grep -ri "pgo\|profile-guided"` over `crates/` and `.claude/roadmap/` returns no entry; the pipeline reads no profile.

**Guard**: a build flag that reads a profile, and an IR-text test that a hot arm receives a branch weight taken from it.
**Where**: `crates/6-tools/axle_cli/src/pipeline/`, `crates/3-codegen/axle_codegen_lowering/src/opt_level.rs` (the pass spec).
**Size**: L.
**Source**: `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md` §21 (lever "Profile-Guided Optimization").
