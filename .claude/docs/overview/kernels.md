# The L0 kernels — language-agnostic mechanism

Two crates sit **below** every Axle domain type: `axle_sema_kernel` and
`axle_codegen_kernel`. They hold the reusable *mechanism* a compiler
phase repeats — a pass scheduler, fixpoint engines, abstract-domain
algebra, a guarded IR builder — while the *policy* (which passes, what a
lattice means, what IR to emit) stays in the L2/L3 consumer. This is
rule **R-09** (see [`crate-layout.md`](crate-layout.md)): the kernels
depend only on `axle_common` (`axle_sema_kernel`) or `inkwell`
(`axle_codegen_kernel`), and reference no Axle domain type
(`HirProgram`, `HirExpr`, `AxleType`, …). `tools/watchdogs/check_l0_purity.sh`
greps their sources and manifests; `tools/watchdogs/check_layers.sh` pins the
forbidden edges.

Why a kernel at all: the loop, the timing, the convergence, the φ-seal
guard are mechanical and identical across analyses. Isolating them makes
the mechanism reusable and — the real payoff — **testable apart from
Axle's semantics**. Each kernel module carries its own unit tests over
toy lattices / toy graphs, so a bug in the convergence loop cannot hide
behind a bug in the sema policy that rides it.

The soundness responsibility is deliberately split: the kernel owns
*termination* (structural — bounded working sets, hard iteration caps)
and the *algebra*; the **consumer** owns *soundness* (monotonicity of its
transfer functions, choosing the right widening thresholds, mapping HIR
onto the domain). A non-monotone consumer still terminates; it merely
converges to an order-dependent result. The kernel says so in every
contract.

---

## `axle_sema_kernel` — the semantic construction kernel

Seven modules, each a mechanism `axle_sema` would otherwise hand-roll per
analysis.

### `pass` — the pass scheduler

`Schedule<U, S, C>` runs an ordered list of `PassEntry` over a unit `U`,
writing into a sink `S`, gated by a context `C`. It provides
declared-order execution, per-pass timing (via `axle_common::Profiler`),
a conditional `gate`, and an `on_ran` post-run hook (e.g. flipping an
"analysis ran" bit). A pass is identified by its `&'static str` label —
the label *is* the id, so there is no parallel enum to keep in sync.

**Entry invariant: a `Schedule` only exists well-ordered.**
`Schedule::try_new` is the sole constructor and rejects a table whose
`requires` (declared predecessor labels) are unmet or whose labels
collide — in every build profile. The scheduler never re-sorts: order is
authored, not inferred, so the intermediate unit stays byte-stable.
`axle_sema` builds its checks / transforms / analyses tables on top; the
blocking-check order lives as data in
[`../sema/pipeline/overview.md`](../sema/pipeline/overview.md)'s schedule
table and is run by this scheduler.

### `dataflow` — the fixpoint engines

Language-agnostic fixpoint loops over bare `u32` / `usize` node ids and a
caller lattice:

- **`grow_fixpoint(candidates, admits)`** — least fixpoint of a monotone
  whole-set membership predicate. Termination is *structural*: the
  working set is append-only and bounded by the candidates, so it runs at
  most `candidates.len()` productive rounds regardless of the predicate.
  Consumer: `returns_owned_string`.
- **`propagate(seeds, successors)`** — worklist reachability over a
  sparse edge relation; each node enqueued once, `O(nodes + edges)`.
  Consumer: `may_throw` taint along inverse call edges.
- **`worklist`** — the general fixpoint: re-evaluates only the nodes a
  change can reach, and returns an **outcome** rather than a bare result.
  A round-based solver recomputes every node each round whether or not
  anything it reads moved; a worklist re-queues a node only when one of its
  inputs changed. The outcome is the load-bearing half — the solver carries
  a proved iteration bound, and a run that hits the cap returns "not
  converged" instead of a partial answer that reads like a converged one. A
  consumer that treats an unconverged lattice as a proof is exactly how an
  elision gets emitted on a fact nothing established.
- **`nodes_on_cycle(succ)`** — which nodes lie on a directed cycle (a
  recursion / feedback-loop test); iterative DFS per node. Consumer: the
  "always inline" stamp excluding recursive definitions.
- **`iterate_to_fixpoint(init, max_iters, step)`** — a bounded monotone
  fixpoint over an arbitrary lattice `S: PartialEq`, folding `step` until
  a round leaves the state unchanged or the cap elapses. Returns the
  state, the round count, and whether it converged. Hitting the cap is
  sound — the caller receives the last widening, never a half-updated
  state.
- **`forward_dataflow(preds, entry, init, meet, transfer, max_iters)`** —
  a forward dataflow fixpoint over an explicit CFG given by predecessor
  adjacency, built on `iterate_to_fixpoint` with chaotic (Jacobi) round
  iteration so the result is independent of node numbering. The caller
  supplies the CFG shape, the entry in-state, the branch `meet`, and the
  per-node `transfer`; the kernel owns the solve. A monotone lattice of
  height `h` converges within `h + 1` rounds.
- **`forward_dataflow_converged` / `forward_dataflow_widened`** — the same
  solve with the convergence flag surfaced, and the variant that applies a
  caller-supplied widening at loop headers so a lattice of unbounded height
  still terminates.
- **`refine_greatest_fixpoint` / `_batch`** — the dual direction: refine a
  *candidate* set down to its largest self-consistent subset, dropping any
  candidate whose own check fails under the others. Consumers: the relational
  class-invariant verify and the positivity tier.
- **`assume_verify_loop_invariants`** — guess-and-verify around a loop: assume
  the candidate at the header, verify it at the back edge, drop what does not
  survive. Consumer: the relational whole-program tier.

### `interval` — the integer interval abstract domain

The lattice a **range analysis** rides. An `Interval` is either `Empty`
(⊥ — an unreachable / contradictory state) or a `Range { lo, hi }` with
`lo <= hi`. Endpoints are `i128`, wide enough to hold every `i64` (and
narrower) Axle value with headroom, so `i128::MIN` / `i128::MAX` serve as
the `∓∞` sentinels no real value collides with. **All arithmetic
saturates** to those sentinels rather than wrapping — an abstract bound
that overflows i128 is simply "unbounded on that side", which is sound (a
superset of the concrete set).

The lattice operations:

| Op | Meaning |
|---|---|
| `top()` / `empty()` / `constant(c)` / `range(lo, hi)` | ⊤ / ⊥ / singleton / normalised range (`lo > hi` ⇒ ⊥) |
| `le` | lattice order `⊑` (subset) |
| `join` (⊔) / `meet` (⊓) | smallest covering range / intersection |
| `widen` (▽) | termination guarantee: an endpoint that moved outward jumps straight to ∓∞ so the ascending chain stabilises in one step |
| `widen_thresholds(new, ladder)` | the **precise** widening — an outward-moving endpoint snaps to the tightest ladder threshold still covering `new` instead of ∓∞, recovering a bound a modulus / mask re-establishes each iteration |

`widen_thresholds` is the key to a useful range analysis over loops.
Plain `widen` is correct but blunt: a loop counter's upper bound rockets
to `+∞` on the first outward step, losing every derived fact. The
threshold ladder lets the consumer name the landmarks a loop body
re-establishes every iteration — `x = y % C` keeps `x <= C-1`, so feeding
`C-1` into the ladder stops the widening there. The result still ⊇ `old
⊔ new` (sound) and the finite ladder plus ∓∞ is climbed monotonically
(terminating). Choosing the ladder — reading the modulus / mask constants
off the loop body — is *consumer policy*; the kernel owns only the snap.

The monotone transfer functions map an HIR arithmetic node onto the
domain: `add` / `sub` / `neg` / `mul` (min/max of the four endpoint
products), `and_mask(c)` (a non-negative constant mask bounds the result
to `[0, mask]` — the fact `slot = h & (cap-1)` relies on), `rem_const(c)`
(`[0, |c|-1]` for a proven-non-negative dividend, else the symmetric
signed remainder), and `shl_const(shift)` (= `× 2^shift`). The query
predicates a consumer reads back: `is_nonneg` / `is_positive` /
`excludes_zero` (a proven non-zero divisor) / `excludes_neg_one` (no
`INT_MIN / -1` overflow) / `fits_index(len)` (a valid `[0, len)` index —
the bounds-check-elision fact).

The kernel owns the algebra and the convergence; `axle_sema` maps HIR
expressions onto it, picks the thresholds, and drives it to a fixpoint
with `dataflow`. See the consumer at
[`../sema/analyses/value-range.md`](../sema/analyses/value-range.md).

### `scope` — the lexically-scoped shadowing stack

`ScopeStack<K, V>` is a non-empty stack of `key → value` frames. The
bottom frame is a permanent *root* (`push` enters a nested lexical scope,
`pop` leaves it but never removes the root, so a stray pop can't desync
the stack); a lookup searches inner frames first, so an inner binding
**shadows** an outer one. This is the frame-stack discipline every
flow-sensitive walker repeats for a scoped fact — type narrowings,
null-ness proofs, value ranges — so a fact proven in an `if` branch does
not leak to its siblings or its parent. The consumer wraps it in a domain
type that renames the operations to its vocabulary (`mark` / `narrowed` /
`is_non_null` / …); the mechanism lives here once.

### `graph` — CFG assembly + dominance

Three submodules over the same predecessor-list representation:

- **`graph::cfg`** — `CfgGraph<N>` owns the two parallel arrays every
  structured-CFG builder maintains — the predecessor lists and a per-node
  payload — and keeps them in lock-step (`push` appends both; a loop's
  back edge is added after the body with `add_edge`). Its `preds()` view
  feeds `forward_dataflow` directly, so a flow-sensitive sema analysis
  assembles its CFG here rather than hand-rolling a predecessor graph.
- **`graph::build`** — the structured-descent driver. A front-end lowering
  an `if` / `while` / `match` describes the **shape** of the construct and
  the kernel wires the nodes and edges, handing back the frontier that
  follows. Hand-wiring the same shapes per analysis is where a missing back
  edge hides: the graph looks well-formed, and only the fixpoint that reads
  it comes out wrong.
- **`graph::dominance`** — the dominance oracle, whole. `DomTree` is the
  immediate-dominator tree (Cooper–Harvey–Kennedy: iterate the idom array
  over reverse-postorder until it settles — simple and correct at
  single-procedure block counts, no Lengauer–Tarjan), answering `idom` /
  `dominates` / `reachable`. Three more questions ride the same
  representation, each one a different consumer's real question:
  - **`frontier`** — where a fact proven at a block *stops* being
    guaranteed. The join points a value-numbering or a narrowing must not
    carry a fact past.
  - **`post`** — the dual: does `a` always run *after* `b`? That is the
    question a cleanup or a release placement is actually asking, and
    dominance alone cannot answer it.
  - **`loops`** — natural loops: which blocks are *inside* a loop, not
    merely which block heads one. A back-edge target names a header; the
    body is what a hoist or an invariance proof needs.

### `relational` — the difference-bound domain

The between-variables layer `interval` cannot express. `Dbc` is a sparse set of
constraints `hi − lo ≤ c` over opaque `u32` keys — the standard zone
half-encoding, stored as a `MapLattice<DiffKey, MaxBound>` so the canonical-⊤
discipline and the deterministic iteration come from the lattice rather than
from new code. A **weaker** bound is **higher**, so a merge takes the max (only
what both paths prove survives) and a loosening bound widens straight to ⊤.

The transitive closure is deliberately **not** maintained — a dense zone costs
`O(V³)` per merge and densifies. Only the seeded edges are stored, and the
composed bound is computed lazily by a hop-capped Bellman–Ford: `query_diff` for
one pair, `relax_from` for a whole row at once (the distinction is compile time,
not precision — a `K × K` closure pair-by-pair costs a factor `K` more). Each
round reads the *previous* round's distances, so after `k` rounds the answer is
exactly the tightest bound over walks of ≤ `k` edges; relaxing in place would
make the result depend on how the caller numbered its keys.

Beside it: the zone transfers that move a state along a program (`tighten`,
`forget_keys`, `eliminate_key`, `shifted_edges`, `lower_edges`, `pin_pairs`,
`scale_bound`), the interprocedural `summarize` / `rename` / `instantiate` trio,
and `KeyIntern` — the term → key table with a reserved sentinel, a hard cap and
deterministic iteration.

### `bounds` — the access obligation, discharged from both stores

An indexed access poses one question — **is `0 ≤ index < bound`?** — and it is
stated here once rather than five times, in the vocabulary of each analysis
that asks it. The cost of five statements is not the duplication but the
failure to compose: an access whose *upper* half is relational and whose
*lower* half is a plain per-value fact would be proven by neither, and that is
the shape of every hot loop over a container.

`Obligation` states it once (`0 ≤ base + shift + off < bound`) and `discharge`
answers it from the `interval` **and** `relational` stores together, over one
shared key space. Both halves reduce to a single primitive, `diff_ub(hi, lo)` —
the tightest bound on `hi − lo`, the *minimum* of what the two stores say — so a
term ceilinged by one and floored by the other is bounded here.

Two consequences fall out rather than being coded. Key `SENTINEL_KEY` is the
constant zero, so `Bound::Const(n)` needs no separate machinery (`x − κ0` **is**
`x`), and a three-term index — a fact the domain cannot *store* — is still
answered by splitting the sum through κ0. And a caller's non-negativity proof
stops being a boolean consulted beside the query: it is carried as the ordinary
interval `[0, +∞)` and composes with everything else.

`false` means *unproven*, never *violated* — the caller keeps its check.
Unproven dominates every sum, so a tight bound on one addend can never cancel an
unknown on another. `verdict` reports the two halves apart, because they fail
for opposite reasons and want opposite fixes.

An empty (⊥) interval on a key is read as **unproven**, not as unreachable.
Read literally, ⊥ says the query point is contradictory, so every bound naming
the key holds vacuously and the obligation discharges — one map entry unguarding
that access and every other access on the term. What makes the literal reading
untenable is that ⊥ can be *arrived at* rather than asserted: `Interval::range`
normalises a crossed `lo > hi` to it, so a floor and a ceiling computed
independently and never cross-checked produce one by accident. Since the elision
it would buy applies only to code that never runs, the trade is a silent
unguarded write against nothing, and the store declines it.

`FactStore` is what *fills* the interval half. Several sources deposit what each
proved about a term (`meet_in`), the store **intersects**, and a floor from one
pass composes with a ceiling from another into a window neither concluded. Two
things follow. `is_nonneg` / `lower_of` / `upper_of` read the answer off the same
`diff_ub` against κ0 that the obligation's lower half already runs, so
"non-negative" and "the lower half discharged" cannot drift apart — they are the
same call, and a second non-negativity prover has somewhere to *deposit* instead
of somewhere else to stamp. And the deposit boundary normalises: a crossed
`Range { lo: 5, hi: 3 }` — the unnormalised spelling of ⊥ that `Interval::range`
never produces but a caller assembling endpoints separately can — becomes
`Interval::Empty` on the way in, so the store never holds a range that denotes no
value while answering as though it denoted one. `contradictions()` reports the
keys two sources disagreed on, which is never a precision problem and always a
defect in one of them.

`is_nonneg` differs from `Interval::is_nonneg` on exactly one input, and by
design: ⊥ is *vacuously* non-negative as a lattice reading and **unproven** as a
proof, for the reason above.

### `provenance` — the justification an engine computes

`Why` and `Proven<T>`: the reason an answer is what it is, reported beside it
instead of chosen by hand at the consumer. The proving variants name which store
decided (`Interval` with the `SourceTag` that deposited, `Relational` with the
hop budget, `Composed`); the refusing ones name which of three distinct failures
happened — `Unbounded` (no fact, no budget helps), `HopBudgetExhausted` (the walk
stopped on its budget, a larger one may reach it), `RefusedVacuous` (the store
contradicts itself). Those three collapse into one `false`, and into one
`POS_INF`, in the numeric API; they call for three different reactions.
`relational::query_diff_bound_traced` / `relax_from_traced` and
`bounds::nonneg_proof` are the traced entry points — the boolean and numeric
paths stay the hot ones and pay nothing for the extra answer.

---

## `axle_codegen_kernel` — the LLVM IR construction kernel

The HIR-agnostic mechanism `axle_codegen` builds its lowerers on. The
back-end reaches it through `ProgramCodegen::ir()`.

The crate is `#![deny(unsafe_code)]` — `deny` rather than `forbid` so
exactly three audited modules can carry an `#[allow(unsafe_code)]`, each
for an operation LLVM offers no safe path to, and no other module may
repeat the `allow`:

- `builder/gep.rs` — inkwell marks `build_gep` / `build_in_bounds_gep`
  `unsafe`; the in-bounds proof belongs to the caller and no wrapper can
  discharge it.
- `builder/flags.rs` — no constructor builds an `add` carrying both
  `nsw` and `nuw`; the flag bits are set through `llvm-sys`.
- `metadata/distinct.rs` — a self-referential node needs an operand
  rewritten in place.

The choice each one settles is *where* the `unsafe` lives: in one
audited kernel module, or re-derived at every back-end call site that
needs the operation. Centralising it keeps the guarded surface whole
with no exception carved out of it.

- **`builder`** — `FnBuilder<'ctx, 'a>` holds the `Context` + `Builder`
  and exposes intention-named operations (`append` / `position` / `br` /
  `cond_br` / `unreachable` / `phi` / `alloca_in_entry` / `zero_of` / …).
  It is the **guard** that keeps generated IR well-formed: the invalid-IR
  shapes only a downstream `module.verify()` would catch are refused up
  front as a typed `IrError::Shape` — an empty or type-mismatched φ, and
  any **second terminator** on an already-terminated block. The
  `expect_int` / `expect_float` / `expect_ptr` / `expect_struct` /
  `expect_vector` downcasts are the fallible `IrResult` alternative to
  inkwell's panicking `into_*_value()`: the caller states its operand-kind
  invariant and a mismatch surfaces as the named `Shape` error, which `?`
  propagates. `IrError::Shape { invariant, detail }` keeps both halves: the
  `&'static str` invariant is the stable wording the back-end phrases its
  diagnostic around (CONV-008), and `detail` carries the datum only the
  kernel held at the refusal — which symbol drifted, which slot exceeded
  the arity, which predecessor carried the conflicting φ value.
  **Emitting elsewhere in the function never moves the caller.**
  `alloca_in_entry` and the `with_position_before` / `with_position_after`
  scopes run their excursion on a *detached* builder. Nothing saves and
  restores an insertion point, because inkwell exposes no
  `get_insert_position`: `get_insert_block` yields the block and loses the
  position within it, so a save/restore helper silently promotes a
  mid-block caller to the end of its block. `position_before` — the one
  operation that can leave a builder mid-block — is therefore crate-private.
  Two watchdogs enforce the funnel:
  `check_no_burst_builder.sh` (every IR op goes through `cg.ir()`, no raw
  `cg.mcg.builder`) and `check_no_into_value_panic.sh` (no panicking
  `into_*_value()` / `into_*_type()` in codegen).
- **`diamond`** — `Diamond::seal` joins a 2-way control-flow diamond with
  a φ, handling both-live / one-live / both-dead shapes. Decoupled from
  any HIR carrier: the caller lowers each branch (reading the HIR) and
  hands in the resulting `(value, exit_block)` pairs.
- **`layout`** — `AbiLayout`, the datalayout-driven size / alignment
  oracle a back-end queries for concrete `align N` / `dereferenceable(N)`
  operands.
- **`dense_map`** — `DenseMap`, the monotone-`u32`-keyed id → slot store
  the back-end's per-function binding state rides instead of a `HashMap`
  (direct indexing for ids minted in order).
- **`globals`** — module-global definition (`get_or_define_tls_global`),
  the linkage / storage-class plumbing a back-end would otherwise
  open-code against inkwell. Get-or-define, like the sibling
  `get_or_create_internal_global`: a second call for one name returns the
  first global instead of letting LLVM rename it `name.1` — two
  thread-local slots where the caller means one is valid IR nothing else
  would catch.
- **`attr_plan`** — an LLVM attribute set as **data**, computed before it
  is applied. Attributes come from many independent facts (purity, nullness,
  escape, allocation shape, calling convention), and a back-end that
  attaches each one where it derives it ends up with a stamping chain whose
  order is tacit and whose result can only be inspected by parsing the
  printed IR back. `FnAttrPlan` splits derivation from effect: deriving
  yields a value a test can assert on, applying is one step. An attribute
  landing on the wrong parameter slot reads identically to one landing on
  the right slot in a substring search — which is why the plan is a value.
- **`builder::abi64`** — one value decides both directions of a uniform
  `i64` ABI boundary. A runtime that hands every result through one `i64`
  slot (a task handle, a resumed coroutine result) needs a widen and a
  narrow that are exact inverses; written as two independent `match`es,
  their drift is a value silently corrupted across a thread boundary,
  surfacing far from the site that encoded it. `Abi64Encoding` makes
  `widen_to_abi64` / `narrow_from_abi64` two projections of one enum, so a
  new encoding is a compile error in both — reciprocity becomes a property
  of the type instead of a convention.
- **`scoped_cache`** — scope-tagged value caches, invalidated without a
  hand-kept list. A back-end memoises SSA values it has materialised, and
  each cache is valid only within a scope: an entry made in one block is a
  wrong answer in a block that one does not dominate, and an entry
  describing memory is a wrong answer after a call that may have written
  through an alias. Hand-written, that is one `.clear()` per cache at every
  invalidation point, enumerated from memory — and a cache left out of one
  enumeration is neither a compile error nor a failing test, it is a stale
  value reused across a block boundary.
- **`strength_reduce`** — the pure integer-division magic-multiply
  constants (`signed_magic_64`); the number theory a back-end substitutes
  for a hardware `idiv`, IR-free.

`IrError` maps back to `CodegenError` through one `From` on the codegen
side (structural violations render via `error::msg::ir_shape_violation`).
The decision of *what* to emit stays in `axle_codegen`; the kernel only
assembles the IR it is told to.

## See also

- [`crate-layout.md`](crate-layout.md) — the L0–L4 layers and R-09
- [`pipeline.md`](pipeline.md) — where the kernels sit in the flow
- [`../sema/analyses/value-range.md`](../sema/analyses/value-range.md) — the range analysis riding the `interval` domain
- [`../memory/ownership/flow-lattice.md`](../memory/ownership/flow-lattice.md) — the ownership flow analysis riding `iterate_to_fixpoint`
- `crates/2-sema/axle_sema_kernel/README.md`, `crates/3-codegen/axle_codegen_kernel/README.md` — per-crate READMEs
