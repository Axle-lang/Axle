---
name: axle-hunt-sema-passes
description: "Bug-hunt map of the sema transforms (`hir_passes`: memory with drop_insertion / escape / unzeroed_alloc / refcount balance, idioms with array idioms / realloc_idiom / calloc elision, loops, redundancy, numeric folds, nullability, dispatch, concurrency lowering, branch outline, and the schedule tables). Passes rewrite the HIR: the failures are a release missed or doubled on some exit, a rewrite that mints a node under an id-keyed map, a pass that is not removable although tiered optional, and an order dependency. Use when auditing or changing a transform or the pass schedule."
---

# Hunting in the sema passes

Part of `axle-guide-bug-hunt`. Analyses promise; **passes rewrite**. A rewrite is where nodes are
re-materialised (new ids), statements move, buffers are re-bound and releases are inserted — the
richest source of double frees and leaks, and the reason `-O0` already runs these.

## The region

`hir_passes/{memory, idioms, loops, redundancy, numeric, nullability, dispatch, concurrency, branch_outline, transforms_schedule}`
plus the `Transform` enum and each pass's `PassTier` (`crates/2-sema/axle_sema_core/src/transform.rs`, re-exported as `hir_passes::transform`) and `config.rs`.
`memory/` holds `drop_insertion/`, `escape/` (collector, promoter, arena frame-escape, handover,
owned-stack), `unzeroed_alloc/`, refcount balance, slot class.

## Read first

- @docs/internal/sema/transforms/overview.md (the pass table and tiers), @docs/internal/sema/transforms/drop-insertion.md, @docs/internal/sema/transforms/escape-promote.md, @docs/internal/sema/transforms/array-idioms.md, @docs/internal/sema/transforms/slot-class.md
- @docs/internal/sema/pipeline/overview.md and @docs/internal/sema/pipeline/pre-passes.md — what runs when.
- @docs/internal/memory/runtime/destructors.md and @docs/internal/memory/tiers/overview.md — what a release means at the end.
- `axle-guide-memory` — the diagnostic route for a leak or a double free.

## Relations worth knowing (discovered, not assumed)

- **Tiers are a contract.** Every pass declares `PassTier` (`Verify`, `Lower`, `Optimise`). `Optimise` means *removable with no change to any diagnostic or to observable behaviour*; `Lower` is the answer whenever something mandatory reads the pass's output (`escape_analyse` is `Lower`: without it `drop_insertion` frees a heap-resident owned local never stamped). The schedule is data; `check_order` rejects a table that breaks its own `requires` or places an `Optimise` before a `Verify`. Guards: `axle_sema/tests/transform_independence.rs`, `axle_cli`'s `opt_floor_equivalence`, and a unit test that pre/post-check row tiers agree with `Transform::tier`. A wrongly `Lower` pass costs time; a wrongly `Optimise` pass **miscompiles silently**.
- **Escape is two halves.** `AllocEscape` starts `Unproven` on every `HeapAlloc`/`Closure` and must leave `Escapes` or `Confined` (mandatory); the promoter and the arena frame-escape walk then act. A `spawn` argument carries an `ArgHandover` saying who keeps it alive. Under-marking reads a reset arena or a dead frame; over-marking costs a tier.
- **`drop_insertion` is built around the exit.** `ExitScene` / `ExitRetention` compute which locals the value *handed out* by a `return`, `throw` or block tail may name, and the release skips those; a `throw` is **more conservative** than a `return` (every local live at the call site). The release shape comes from the recorded local type (`mk_dec_stmt`); an unknown `LocalId` means the scope tracker drifted and must surface a typed diagnostic. A hand `drop x` must run the same release the scope exit would have (destructor then block), exactly once, whoever else names it.
- **Element ownership is shape-keyed.** The element-ownership rewrites key on node *shape* (an `Assign` to an index whose value is a bare param), and are blind to the unchecked intrinsics; generic stdlib bodies are compiled once against a non-refcounted type parameter and re-attached per instantiation as `carried_body`, which the balance and drop passes skip — that is why an `ArrayList<T>` sort core is safe and why `getUnchecked` on `Shared` elements is not.
- **Zeroing is decided twice and settled once**: the front end records `DataInit`; `unzeroed_alloc` may relax a proven full fill; `alloc_routing` settles per element (owning elements zeroed anyway); `realloc_idiom` folds a grow into one `realloc` and clears only the new tail.
- **Statement-position `unsafe` blocks are spliced at lowering**; any pass that walks blocks sees their statements in the parent.

## How a bug is born here

- A rewrite re-materialises a node and an id-keyed map (or a memo that let `HirNodeId::SYNTHETIC` in as a key) returns the old answer; `max(locals)+1` minting over a table with holes.
- **A release path forgets an exit**: early return, throw, `break`/`continue` out of a loop body, a `catch` handler's abrupt exit, a `try` body versus its enclosing frame, an `await` suspension.
- **An exit that keeps too little or too much alive**: what a `return`, a block tail or a `throw` still reads is one question, answered by `Walker::kept_at_exit` / `read_at_exit` and closed through the kernel's reach relation (a local that points into another keeps it). A new way of pointing into a value (a getter result, a pattern binder, a view) that is not recorded there frees the source first: safe code corrupting memory, with the allocation counts still balanced.
- **A slice of the scope stack made by hand**: which entries an exit runs is asked of the kernel's exit frames (`leaving_body`, `leaving_loop`, `raising`), which also say what each enclosing `try` withholds. A hand-made range over the frames is how a level gets run twice or never.
- **Idempotence and order**: a pass run twice, or after a pass it did not expect, double-inserts a release.
- **A pass disabled** (`-O0` floor, `axle_matrix` `without`) changes diagnostics or behaviour although tiered optional.
- **A rewrite that hoists across a side effect** (LICM, CSE, gather prefetch) without the purity / alias fact.

## Census

- `Grep` `Transform::` table rows against `PassTier` verdicts; each `Optimise` needs the independence guard to have covered it.
- `Grep` `HashMap<HirNodeId|HashSet<HirNodeId` and `HirNodeId::new\(0\)`.
- `Grep` `locals\.(len|iter)\(\).*max` — id minting.
- `Grep` `HirStmtKind::(Free|FreeArray|DropOwnedObject|DropArray|StringFree|StackDtor)` writers — every release the compiler inserts and the one that exists at each exit.
- `Grep` `_ =>` in statement walks (must be exhaustive).

## Tests and tools

The compile-and-run corpus is the anti-double-free tripwire (`cargo test -p axle_cli --test integration`; sweeps `alloc_balanced`, `opt_floor_equivalence`, `codegen_unit_equivalence` with `-- --ignored`); the `alloc_balanced` sweep holds **every** run sample to balance, a known leak opting out with `// ALLOC_UNBALANCED: <reason>` under a ceiling that only goes down (grep the marker for the open inventory, by family); `AXLE_OWNERSHIP_AUDIT=1 axle check` prints what each body acquired and never released, and the pass refuses such a body as an internal error; `axle_own` lists unreleased owning bindings; `--alloc-stats` counts what a site ran; a unit test per exit kind × owned-local kind; the pass tier guards; the real-front-end sample paired with every hand-built-HIR test.

## Reports

`.claude/audit/sema/HIR_PASSES_<subfolder>_<subject>_<date>.md` (`memory/drop_insertion`, `memory/escape`, `idioms`, `loops`, `redundancy`, …).
