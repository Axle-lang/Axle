# Codegen units — one program, several object files

**What.** How a binary build splits one program into several LLVM modules that are lowered and optimised in parallel, and then linked together.

**Why.** LLVM work is the bulk of a build, and a single module cannot use more than one thread. A split trades a fixed cost per unit (the stdlib merge) for parallel work.

**How.** The live bodies are read off sema's reach stamp, or off a reachability probe when nothing was stamped; a partition assigns each body to a unit, and shared module state is given one owner. The partition is deterministic, so the same program at the same unit count yields the same binary.

```text
 HirProgram
    │
    ├─► reach probe: whole-program module, lowered serially ─► defined_symbols
    │                                                          (live bodies only)
    ▼
 units::plan  (stretches of equal expanded_size; foldable bodies Replicated into every unit)
    │
    ├──────────────┬──────────────┬─────────── …
    ▼              ▼              ▼
 unit 0          unit 1        unit K-1       each: own LLVM Context,
 lower + opt     lower + opt   lower + opt    declares all types and fns,
 + write         + write       + write        defines only its bodies
    │              │              │
 module.obj    module.1.obj   module.K-1.obj
    └──────────────┴──────────────┴──► one link (linker.md)
```

`crates/3-codegen/axle_codegen_lowering/src/units.rs` (the plan),
`crates/3-codegen/axle_codegen/src/compiler/parallel.rs` (the workers),
`crates/3-codegen/axle_codegen/src/compiler/unit_planning.rs` (the count and
the choice between the two plans) and `.../compiler/emit.rs` (the entry point
that acts on it).

A binary build may lower the program into **K LLVM modules** instead of one,
build them concurrently, and link the K object files together. Only the binary
path splits: `--emit={llvm,asm,object,bitcode,hir,ast}` each produce one file,
so their artefact is one module by definition.

## Why the cut is at the HIR

LLVM's `Context` owns every type and value derived from it and is not `Send`, so
a `Module` built on one thread cannot be used on another. Each worker therefore
creates its own context and lowers **its own module from the shared HIR**.
Splitting an already-built module instead would need `llvm::SplitModule`, which
the LLVM kernel opens no door onto.

The consequence is the useful one: lowering per unit parallelises the HIR→IR
build and the LLVM pass pipeline, not only the backend.

Each worker builds, optimises and writes its own module and hands back only what it measured: no LLVM value crosses a thread boundary, and the object goes out through `binary/object/machine.rs::write_module`, the same door — and therefore the same `Module::verify` — every other emit path takes ([`object-emit.md`](object-emit.md)).

A worker that fails or unwinds is reported by index and the link never runs, so a build one object short cannot reach the linker.

The cut itself is one line of pass 3. `ProgramCodegen::compile` declares **every**
type (pass 1) and **every** function signature (pass 2) in every unit, and emits
only its own bodies (pass 3). A call to a function another unit owns therefore
lowers against a `declare`, which the linker resolves — no cross-unit machinery
beyond linkage.

## The four things a split has to get right

### 1. Which bodies go where

Round-robin is unusable: a real program concentrates its cost in a few
functions, and an assignment that ignores size can put the two heaviest in one
unit and leave the wall clock where it was.

Each function is charged its expanded size, `HirFunction::expanded_size`. Sema stamps it in `hir_analyses::dispatch::inline_decision`, from the same size table that `inline_expansion` builds (see [`tail-call-inline.md`](../../sema/analyses/tail-call-inline.md)).

It is the statement count the body reaches once every `alwaysinline` callee has been folded into it, which is the size the backend works on.

A body's own count is not that number and is not a usable proxy: a function that reads as a few dozen statements arrives as tens of thousands of IR lines once the Axle-side folding has happened.

Each unit owns one **stretch** of the program: `units::neighbouring_runs` cuts the
bodies, in program order, into consecutive runs of comparable weight.

```text
 program order   a  b  c  d  │  e  │  f  g  h  i  j
 weight          3  2  4  3  │ 14  │  2  3  2  4  1
                 └─ unit 0 ─┘ unit 1 └── unit 2 ──┘
```

| Question | Answer |
|---|---|
| Why neighbours | every unit folds its own copy of each replicated and library body it reaches; bodies declared together tend to reach the same ones, so they share a copy |
| Where a run stops | at the body that would carry it further past its share than leaving it out falls short |
| A body heavier than a share | it ends its run, and the share of the next runs is taken again from what is left |
| What balance it gives up | a run can miss its share by half a body, where dealing out the heaviest first evens the units more finely |

The
same program at the same unit count therefore yields the same partition, the
same objects, and the same binary.

The derived count follows the machine's parallelism, so
across machines that is one program per thread count; `--incremental` folds
the parallelism into its key for the same reason, and `--codegen-units N` pins
it.

**What this cannot do.** The wall clock of a split build is bounded below by its
single largest function. No unit count divides one function.

**What a split costs at the call.** `fastcc` is stamped on a free function that is internal to its module — in a whole-program build every one the `internal_linkage_default` knob makes internal, in a split build only the replicated bodies.

An owned body is called across object files through a declaration and keeps the C convention on both sides (`axle_codegen_lowering/src/optimization/attrs/call_conv.rs` is the one predicate both the definition and the call site read).

**A body the inliner may fold is replicated, not partitioned.** A callee
has to be a *definition* in the module that calls it, because a `declare` cannot
be inlined, and an inliner runs at every level from `-O1`.

| Stamp on the body | Role in a split build | What the unit's inliner sees |
|---|---|---|
| `Always` | `Replicated` | a definition: forced at `-O0`, an `inlinehint` the cost model weighs from `-O1`, and forced at every level for a fold the author or the compiler demanded |
| `Hint` | `Replicated` | a definition carrying `inlinehint` |
| none, expanded size within `limits::CODEGEN_UNIT_REPLICATE_MAX_STMTS` | `Replicated` | a definition with no attribute: the cost model may still fold it at a hot call site |
| none, past that ceiling | `Owned` by one unit | a `declare` everywhere else: every call from another unit stays a call |
| `Never` | `Owned` by one unit | the body was moved out of its caller or declared cold on purpose |
| an `extern "C"` export, the entry point | `Owned` | the binary owes the outside world exactly one of each |

A replicated body is emitted by every unit with `internal` linkage, so K copies
are not K definitions of one symbol, and `globaldce` drops the copies a unit
never calls before the backend sees them.

The ceiling for an unstamped body is where the cost of lowering it once per
unit stops being repaid by letting every unit's cost model see it. It sits above
the hint tier because sema stamps `Hint` only up to `INLINE_HINT_STMT_THRESHOLD`,
and a body somewhat past that is still one LLVM folds at a hot call site.

**The unit never changes the attribute.** A replicated body is offered to the cost
model exactly as in a whole-program build, and is never forced because it is a copy:

```text
 a ──► b ──► c ──► d        each one small, each calling the next several times

 offered (inlinehint)   a holds b, and the model stops when a has grown enough
 forced (alwaysinline)  d lands in c, all of it in b, all of it in a: the sizes multiply
```

A forced chain turns a unit into a few enormous functions. The backend's cost grows
faster than their size, in time and in memory.

Without replication a split build silently emits out-of-line calls where a
whole-program build inlines, and no exit-code guard would notice. The guards are
the plan tests in `units.rs` and `axle_cli/tests/integration/codegen_unit_equivalence.rs`.

### 2. Only live bodies are partitioned

A whole-program build internalises every ordinary function and lets `globaldce`
delete the ones nothing reaches. On a real program that is most of what sema
handed codegen — every stdlib facade and every pre-monomorphised instantiation
arrives whether the program calls it or not.

A split build cannot internalise a body another unit may call, so it cannot rely
on that deletion happening afterwards. The reachability question is therefore
answered **before** the partition, from one of two sources:

| Source | When | Cost |
|---|---|---|
| Sema's stamp (`HirFunction::reach`, see [`reach`](../../sema/transforms/reach.md)) | a function of the program is stamped unreached (`units::reach_is_stamped`) | none: `EmittedSet::whole_program` already is the reached set, and the units are planned from the HIR (`Compiler::units_from_stamped_reach`) |
| The probe | nothing is stamped: sema was not asked to prune, or had nothing to drop | one whole-program module, built serially, whose surviving names are read (`unit_planning::defined_symbols`, into `units::EmittedSet`) |

The stamp is the coarser of the two: it follows calls, while the probe reads
what `globaldce` left after inlining. A body every caller inlined is reached for
sema and gone for the probe, so a build planned from the stamp emits a few
bodies the probe would have dropped. That is size, never behaviour, and the
probe stays the answer whenever the stamp has nothing to say.

Bodies
nothing reaches are then lowered by no unit at all, rather than by one of them
and deleted.

That module is not thrown away when the answer is "one unit": it *is* the
single-module build, continued from `run_passes` onwards. A one-unit build
therefore makes exactly the calls it made before units existed.

Every body a unit does define is live, so it keeps `External` linkage:
`internalize_post_link` is handed the unit's own definitions as names to spare
(`post_link::link_visible_symbols`), and goes on internalising and
dead-stripping the merged stdlib exactly as before.

### 3. Module-scope state that the binary shares

Two things codegen puts in module globals are **state**, not data:

- the arena fast path's five thread-locals (`@axle_arena_cursor`,
  `@axle_arena_chunk_base`, `@axle_arena_chunk_end`, `@axle_arena_chunks_len`,
  `@axle_arena_bigs_len`) — the cursor and the chunk-table mirror that every
  allocation and every rewind read and write, against one Rust chunk pool;
- the two hash-key words (`@axle_hash_seed_lo` / `_hi`), written once from
  `main`'s prologue and read by every `hash_key`.

`internal` linkage in two modules is two slots. Two arena cursors over one chunk
pool hand out overlapping memory; two hash keys mean a key inserted in one
module is unfindable from the other. Both are valid IR with no diagnostic.

So the linkage follows the unit's
[`GlobalScope`](/crates/3-codegen/axle_codegen_llvm_kernel/src/module/globals.rs):
`Module` (`internal`) when one module is the whole binary, and one
`BinaryOwner` (`external`, with the initializer) plus N `BinaryImport`
(`external`, declaration only) when it is not.

Unit 0 is the owner, and it
defines all seven unconditionally — it is chosen before the partition is known,
so it may draw no arena allocation and no hash at all, and the importers'
declarations still have to resolve against something.

The two binary-wide scopes also pin the thread-local model to **local-exec**. An
`external` thread-local otherwise gets a general-dynamic access sequence — a
`__tls_get_addr` call per reference — and these globals exist precisely to keep
the allocator's fast path free of calls. Local-exec is sound because the
definition is linked into the executable, never into a shared object loaded
later.

**Read-only globals are the opposite case and are deliberately duplicated.** String literals are emitted `private constant unnamed_addr`: `unnamed_addr` is codegen's own statement that the global has identity by contents and not by address, which is what lets lld fold equal-content literals in a single-module build already.

Axle never compares strings by address — `string == string` routes to the stdlib `__stringEquals` content compare (`axle_codegen_lowering/src/ops/cmp.rs`), and a codegen unit test asserts it must not lower to a pointer `icmp`. So a per-unit copy costs bytes the linker can fold and observes nothing.

### 4. The stdlib merge is paid per unit

Each unit folds the stdlib and runtime bitcode into its own module and prunes it. The fold reads only the bodies the unit reaches ([`../pipeline/bitcode-fold.md`](../pipeline/bitcode-fold.md)), but reading the blobs' symbol lists and chasing the references is still paid once per unit: K units pay it K times, concurrently.

The same applies to any merged stdlib body two units both reach: each keeps its own internalised copy, so the binary grows.

That fixed cost is the reason a small program must not split.

`units::unit_count_for` holds the floor: below `axle_common::limits::CODEGEN_UNIT_MIN_WEIGHT` of expanded statements the build stays at one unit, and above it the count grows with the work, capped by `std::thread::available_parallelism` and by `axle_common::limits::CODEGEN_UNITS_MAX`.

Units past the thread count add fixed cost and cannot add throughput.

`units::plan` holds the ceiling itself, on the one path both the derived count and an explicit `--codegen-units N` go through: the count is lowered to `CODEGEN_UNITS_MAX` and to the number of bodies there are to own, and a count that lands at one is the whole-program plan.

An explicit request is therefore a ceiling, not a command — every unit runs its own LLVM `Context` on its own thread and re-merges the stdlib, so an unbounded `N` would be that many threads and that many merges at once, and a unit with no body to own would pay both for an empty object.

## The link line

`link_to_executable` takes the objects as a slice and passes them in unit
order, ahead of the four Axle archives. That tail order is load-bearing for its
own reason (`axle_reactor` and `axle_tls` after `axle_runtime`, or their
`__rust_alloc` shim reinstalls the system allocator — see
[`linker.md`](linker.md)); several user objects in front of it changes nothing
about it.

Inside the scratch dir the objects are `module.obj`, `module.1.obj`, … (`.o` off Windows, `binary/object/scratch.rs::object_path`) — index 0
keeps the name a one-object build has always used.

## What `axle build --verbose` reports

A split build reports the same rows a single-module build does —
`ir-build`, `llvm-opt`, `obj-emit` — as the **per-stage maximum across units**,
which is the wall clock of a stage every unit runs at once. Summing would report
CPU time and read as a regression against the serial build the row exists to be
compared with. `link` is the one link, unchanged.

```text
reach-probe            the whole-program module, lowered serially (absent when sema stamped the reach)
emit+link
├── ir-build           max across units
├── llvm-opt           max
├── obj-emit           max
└── link               the one link
```

Two things about that shape. The three maxima sit one level below `emit+link` because in a split build that is where they happen — the workers run inside it — and a row filed at its parent's depth renders as work done *beside* the parent.

And the probe has a row of its own rather than a second `ir-build`: it is a cost only a split build pays, and two rows under one name leave no way to tell which is which. A build planned from sema's stamp has no such row: no module was built to find out.

Which of the two names the whole-program module is filed under is decided
**before** it is built, by `Compiler::may_split` reading the HIR alone. That
estimate only ever over-counts — it weighs every emittable body, and asking the
built module for reachability can only remove some — so a "no" is final.

The
point of deciding early is the memory column: `Profiler::time` samples RSS
around the block it wraps, and a duration measured first and named afterwards
has no such block, so it would render `—` where every other stage renders a
figure. A build that could have split and did not is filed under `reach-probe`,
which is what it was built to answer.

Every row name and depth is in
`crates/3-codegen/axle_codegen/src/timings.rs`, because four modules record
into this one table and a row spelled differently in one of them does not
fail — it prints a second row nobody compares against the first.

## The flag

```text
axle build --codegen-units N <project>
```

`1` pins the single-module build — the reference every split build is compared
against, and the shape the IR-text tests go through. Omitting the flag lets the
count follow the program's weight and the machine's parallelism. A larger `N`
is bounded by `CODEGEN_UNITS_MAX` and by the body count, as above.

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Stdlib merge paid once per unit | each unit re-merges the blobs; a shared merged object is not built, so K units pay K merges | a stdlib object linked once and shared across units, instead of a bitcode fold per unit |
| A function split across units | not possible: the wall clock of a split build is bounded by its largest function | none in the partition; a body-level split would need a lowering that emits one function over several modules |

## See also

- [`object-emit.md`](object-emit.md) — the door each unit's object is written through
- [`linker.md`](linker.md) — the one link that consumes every unit's object
- [`lib-lookup.md`](lib-lookup.md) — the four archives each link line carries
