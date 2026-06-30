# Perf HIR — Monotonic/slot/uninit

**Date:** 2026-06-29
**Lens:** perf

> Consolidation audit, PERF lens. No code edited, no bench run (other session holds
> the branch). All findings are read-only static analysis of the HIR passes under
> `hir_passes/{monotonic_break,slot_class,uninit_alloc}` and the
> `hir_analyses/loop_unroll` directive stamper. Every optimization proposed is
> **semantics-preserving** (or, for hint-only passes, correctness-neutral). Line
> numbers are real at audit time; speculative gains are marked **(à confirmer)**.

---

## Résumé

The four passes are correct and conservative. The PERF lens finds that *correctness
conservatism has been over-applied to shape recognition*, leaving cheap, safe gains on
the floor — most of them in the exact hot kernels these passes exist to accelerate.

**P1 — hot path, high expected gain**

- **U1** — `uninit_alloc` rejects **dynamically-sized** buffers (`let a = i32[n]; for (i of 0..n) a[i]=…`) because `decl_array_zero_count` demands an `IntLiteral` count. The *most* bandwidth-sensitive case (the 40 MB `memset` the pass exists to kill) is the one it never fires on. The leak-guard already supports it.
- **L1** — `loop_unroll::random_access` builds and threads a `written_locals: HashSet` through six functions, inserts into it, and **never reads it**. Dead compile-time work *and* a half-wired refinement: without it the random-access boost fires on **loop-invariant** indexed reads (`arr[v]`, `v` never written in the loop), which LICM hoists — the unroll just bloats code with no latency to hide.

**P2 — real shapes, moderate gain**

- **S1** — `slot_class` never **coalesces disjoint-lifetime allocas**. LLVM `-O0` does no stack-coloring, so two large non-overlapping scratch buffers each get their own frame slot — directly erodes the "beat clang -O0" margin.
- **U2** — `uninit_alloc` only matches a `decl` **immediately** followed by the fill `for`; one unrelated statement between them (`let a=i32[N]; let sum=0; for…`) blocks the flip.
- **M1** — `monotonic_break` targets `ForOf` only; the identical body shape under a C-style `ForLoop` (induction in the loop header, body wholly `if(!flag){…}`) is never rewritten.

**P3 — niche / structural**

- **M2** — any `Lambda` anywhere in a function disqualifies *every* loop in it (`has_lambda` global kill), even loops whose flag the lambda cannot touch.
- **U3** — inclusive fill (`0..=N-1`) and multi-store exhaustive covers rejected though provably full.
- **S2** — mutated scalar locals are forced to `Alloca` (no sema-side SSA renaming); `-O0` never recovers them.
- **S3** — lambda-body locals are never downgraded to `Direct` (`HirLambda` has no `locals` Vec).

---

## Findings

### [P1] — `hir_passes/uninit_alloc/detect.rs:42`, Dynamically-sized fill buffers never lose their zero-fill

**Optimisation manquée.** `decl_array_zero_count` requires the repeat count to be a literal:

```rust
let HirExprKind::IntLiteral(n) = count.kind else {
    return None;
};
```

and `for_loop_writes_all` matches the range `hi` with `int_literal_eq(&range.hi, count)`
(`detect.rs:79`). So the canonical dynamic kernel —

```axle
let buf : i32[n] = i32[n];          // n is a parameter / runtime value
for (i of 0..n) { buf[i] = compute(i); }
```

— falls straight through, and codegen emits `calloc(n, 4)` → a full libc `memset(0)`
across the whole buffer immediately before the loop overwrites every byte. This is
*exactly* the 40 MB-bandwidth case the pass's own module doc (`mod.rs:11-16`) cites as
the motivation, but only the literal-count form is ever caught.

The soundness machinery is already in place for the dynamic form: a non-const count
routes to `HirAllocStrategy::LibcMalloc` in `decide_array_repeat`
(`alloc_routing/strategy.rs:203`), and `array_repeat_freed_when_uninit`
(`strategy.rs:174`) returns `true` for it (heap-freed) — so the leak-guard *already*
permits the flip. The only blocker is the `IntLiteral` shape requirement.

**Coût.** The fill-exhaustiveness proof becomes a **symbolic** equality instead of a
numeric one: prove the decl's `count` expression and the loop range's `hi` expression
are the *same* side-effect-free value (the common case is both being `Local(n)` /
`Param(n)` with `n` not written between the decl and the loop, and `lo == 0`). All the
other gates (`block_can_divert`, `stmts_mutate_local`, single read-only store,
no self-read) are already count-agnostic and stay as-is. Risk is contained: a wrong
match exposes uninitialised heap, so the symbolic compare must be exact (identical
binding id + provably unmutated between decl and loop) and bail otherwise.

**Où corriger.** `uninit_alloc/detect.rs` — return the count *expression* (not just
`i64`) from `decl_array_zero_count`, and in `for_loop_writes_all` compare it to
`range.hi` by structural identity of a read-only place rather than `int_literal_eq`.
Add a "count local unmutated between decl and for" check at the `scan_block` call site
(`mod.rs:75-82`), which already has both statements in hand.

**Gain attendu.** Removes one full-buffer `memset` per dynamic fill on the hottest
allocation shape in numeric code — the dominant cost for large `n`. **(à confirmer)**
by bench, but the module doc already measured the static form as decisive.

**ref:** CONV-001 (fact stamped in sema, codegen reads `uninit_ok`); module doc
`uninit_alloc/mod.rs:1-34`; `alloc_routing/strategy.rs:174-189`.

---

### [P1] — `hir_analyses/loop_unroll/random_access.rs:26-28,113-126`, `written_locals` computed but unused → both dead work and a missed boost-gating refinement

**Optimisation manquée (deux volets).** `has_non_affine_indexed_read` allocates a
second set and threads it through the entire collector:

```rust
let mut indexed_locals: HashSet<u32> = HashSet::new();
let mut written_locals: HashSet<u32> = HashSet::new();
collect_block(body, &mut indexed_locals, &mut written_locals);
indexed_locals.iter().any(|id| *id != induction.0)   // written_locals never read
```

`written_locals` is populated (`collect_lvalue_write`, `random_access.rs:115-116`) and
passed by `&mut` through `collect_block` / `collect_stmt` / `collect_expr` /
`collect_lvalue_write` / `walk_expr_children`, but the result function only consults
`indexed_locals`.

*Volet 1 — dead compile-time work.* A whole `HashSet` plus its insertions runs on every
loop body in the program for nothing.

*Volet 2 — a missed precision gate (the real perf bug).* The boost's premise
(module doc `random_access.rs:1-16`) is that `arr[v]` with `v ≠ induction` is a
cache-missing **random** access, so a higher unroll factor hides DRAM latency. But if
`v` is **loop-invariant** (never written in the body, not the induction), then `arr[v]`
is the *same address every iteration*: LICM hoists the load out of the loop and there is
no latency to hide — the `Boost(RANDOM_ACCESS_UNROLL_FACTOR)` then only bloats the loop
body (I-cache pressure, larger prologue) for zero benefit. `written_locals` is precisely
the set needed to distinguish "index varies per iteration" (genuine scatter/gather) from
"index is invariant" (hoistable): the boost should fire on
`indexed_locals ∩ (written_locals ∪ {induction-derived})` minus the affine induction —
i.e. only when the index actually changes per iteration.

**Coût.** Zero new walking — the set is already built. Either (a) **use** it: change the
final predicate to `indexed_locals.iter().any(|id| *id != induction.0 && written.contains(id))`,
or (b) if the team judges the invariant-index case too rare, **delete** the set and its
threading to reclaim the dead work. (a) is the perf-correct choice; (b) is the minimal
cleanup.

**Où corriger.** `loop_unroll/random_access.rs:28` (predicate) — and if keeping the set,
nothing else changes since population is already wired.

**Gain attendu.** Avoids code-bloat unrolls on invariant-index loops (smaller hot bodies,
less I-cache pressure) and removes dead analysis work. Hint-only, **no correctness
bearing** — safe to tune. **(à confirmer)** magnitude by bench.

**ref:** module doc `random_access.rs:1-16` ("not the induction variable" premise);
the pass is a directive stamper (CONV-001) so this is pure heuristic tuning.

---

### [P2] — `hir_passes/slot_class/mod.rs:77-91`, No disjoint-lifetime alloca coalescing

**Optimisation manquée.** `slot_class` decides exactly one axis per binding —
`Direct` (SSA register) vs `Alloca` (entry-block slot) — and the doc
(`slot-class.md:55-67`) confirms it "only downgrades". It never asks the orthogonal
question: *can two `Alloca` locals with non-overlapping live ranges share one stack
slot?* At `-O0`, LLVM performs **no** stack-coloring (`StackColoring` runs from `-O1`),
so each entry-block `alloca` is a distinct frame slot for the whole function. Two large
scratch buffers used in disjoint phases —

```axle
{ let tmpA : f64[4096] = …; …use A… }   // A dead here on
{ let tmpB : f64[4096] = …; …use B… }   // B could reuse A's 32 KiB slot
```

— consume `2 × 32 KiB` of frame instead of `32 KiB`. Since Axle's stated edge is
arriving at the backend with an IR already optimized *past* `clang -O0`, this is a slot
the competitor's `-O0` also wastes but which Axle could reclaim in sema and keep its
margin.

**Coût.** Needs a per-function liveness/live-range analysis over `Alloca` locals (the
HIR walkers already exist; `MutationVisitor` is a precedent) plus a same-size/compatible-
type bucket and an interval-overlap test. Emit the decision as a new stamped field
(e.g. `HirLocal.slot_group: SlotGroupId`) that codegen reads to alias the alloca —
**fact in sema, codegen reads** (CONV-001/004). Non-trivial but self-contained.

**Où corriger.** New sub-analysis under `hir_passes/slot_class/` (or a sibling pass run
just before it), stamping a coalescing group id on `HirLocal`; codegen's
`stmt/var_decl.rs` reuses the group's alloca.

**Gain attendu.** Smaller stack frames → better cache locality and fewer page faults on
deep/recursive call trees; most visible on kernels with several large disjoint scratch
arrays. **(à confirmer)**.

**ref:** `slot-class.md:55-67`; codegen consumption `slot-class.md:70-78`;
LLVM `StackColoring` is `-O1+` only.

---

### [P2] — `hir_passes/uninit_alloc/mod.rs:75-82`, Fill match requires decl and loop to be physically adjacent

**Optimisation manquée.** `scan_block` only inspects consecutive pairs:

```rust
for i in 0..n - 1 {
    let Some((local, count)) = decl_array_zero_count(&block.stmts[i]) else { continue; };
    if for_loop_writes_all(&block.stmts[i + 1], local, count) { to_mark.push(i); }
}
```

So a single innocuous statement between the buffer decl and its fill loop blocks the
optimization entirely:

```axle
let buf : i32[N] = i32[N];
let total = 0;          // <- defeats the (i, i+1) adjacency
for (i of 0..N) { buf[i] = i; }
```

This is a routine shape (initialising a couple of accumulators before the fill).

**Coût.** Low. Scan forward from the decl over statements that provably do **not**
reference `local` (reuse `stmt_references_local`, already imported in `detect.rs`) until
the fill loop is reached or a referencing/ diverting statement intervenes. Bail on any
statement that reads/writes `local` or can throw before the loop. Keeps the proof local
and conservative.

**Où corriger.** `uninit_alloc/mod.rs` `scan_block` — replace the rigid `[i+1]` lookahead
with a guarded forward scan to the candidate `ForOf`.

**Gain attendu.** Recovers the `memset`-drop on the common "decl, init a scalar, then
fill" shape that currently slips through. **(à confirmer)**.

**ref:** `local_uses.rs:52-59` (`stmt_references_local` ready to reuse).

---

### [P2] — `hir_passes/monotonic_break/mod.rs:120-123`, Early-exit rewrite limited to `ForOf` (C-style `for` ignored)

**Optimisation manquée.** The rewriter only descends into `ForOf`:

```rust
let body = match &mut stmt.kind {
    HirStmtKind::ForOf(f) => &mut f.body,
    _ => return,
};
```

The module doc justifies skipping `while`/`do-while` (their induction update sits in the
body, outside the `if(!flag)` guard, so the body is never *wholly* the guard). But a
C-style **`ForLoop`** carries its increment in the loop *header*, so its body can be
exactly `[ if(!flag){ …; flag = true; … } ]` — structurally identical to the `ForOf`
case the pass already accepts. A Mandelbrot/Newton kernel written with
`for (let i=0; i<maxIter; i=i+1) { if(!converged){…} }` therefore keeps iterating to
`maxIter` while the `for-of` spelling gets the -41% early-exit win
(`monotonic-break.md:54-58`).

**Coût.** Low. Add a `HirStmtKind::ForLoop(fl) => &mut fl.body` arm using the same
`detect_monotonic_flag_pattern` + `rewrite_body_with_break` already proven for `ForOf`.
The soundness gates (`ForbiddenLocals`, monotonicity, no `&flag`) are body-shape based
and transfer unchanged; only verify the `ForLoop` body has no `result`/extra stmts (the
detector already enforces single-stmt body).

**Où corriger.** `monotonic_break/mod.rs:120-123` (add the `ForLoop` arm).

**Gain attendu.** Same class as the measured `ForOf` win (~-41% on escape-style fixed-
trip loops) for kernels written in C-style form. **(à confirmer)**.

**ref:** `monotonic-break.md:46-58`; `rewrite.rs` is loop-kind agnostic (operates on a
`HirBlock`).

---

### [P3] — `hir_passes/monotonic_break/pattern.rs:50-55,103-106`, A single lambda disqualifies every loop in the function

**Optimisation manquée.** `ForbiddenLocals::contains` short-circuits on a function-global
flag: `self.has_lambda || self.forbidden.contains(&id.0)`. Any `HirExprKind::Lambda`
anywhere in the function makes *all* flags non-monotonic, so a function that happens to
build an unrelated closure loses the early-exit rewrite on every one of its loops — even
loops whose flag the lambda provably cannot reach (and the comment already notes
reference-capture is rejected by codegen today).

**Coût.** Medium. Replace the global bit with per-flag tracking: only disqualify locals
that actually appear free inside a lambda body (`HirProgram.lambdas[id]` capture set).
The comment keeps the global kill "sound by construction" for a future feature — a
precision trade rather than a correctness one.

**Où corriger.** `monotonic_break/pattern.rs` — gate `has_lambda` on whether the
candidate flag is in the lambda's capture set instead of an unconditional veto.

**Gain attendu.** Restores the rewrite on functions that incidentally use closures.
Low frequency; **(à confirmer)**.

**ref:** `pattern.rs:28-37` (the `has_lambda` rationale).

---

### [P3] — `hir_passes/uninit_alloc/detect.rs:76-78,134`, Inclusive ranges and multi-store exhaustive covers rejected

**Optimisation manquée.** Two provably-full covers are refused:
- Inclusive fill `for (i of 0..=N-1) a[i]=…` — explicitly bailed (`range.inclusive` →
  `return false`, line 77) though it writes the same N elements.
- A body whose writes tile the index range across **more than one** store
  (`total_writes == 1` at line 134), e.g. an unrolled `a[2*i]=…; a[2*i+1]=…`.

Both keep the `calloc` zero-fill needlessly.

**Coût.** Inclusive: low — accept `inclusive` when `hi` is `count-1` (or fold to the
exclusive bound). Multi-store: higher — needs an index-coverage proof (disjoint, total),
so likely not worth it. Recommend only the inclusive relaxation.

**Où corriger.** `uninit_alloc/detect.rs:76-81` (inclusive bound handling).

**Gain attendu.** Marginal (most fills are exclusive `0..N`); inclusive case is cheap to
add. **(à confirmer)**.

**ref:** comment `detect.rs:73-76` ("fill loops in the wild all use 0..count").

---

### [P3] — `hir_passes/slot_class/mod.rs:85`, Mutated scalar locals forced to `Alloca` (no sema-side SSA renaming)

**Optimisation manquée.** `apply_locals` sends any mutated local to `Alloca`:
`if mutated.contains(&l.id.0) || !l.ty.fits_in_ssa_value()`. A scalar reassigned in
straight-line code (`let x = a; x = x + 1; use(x);`) without its address taken could stay
a chain of SSA values, but it gets an alloca instead. The doc defers recovery to
mem2reg (`-O1+`) and `local_load_cache` (`-O0`) — but at `-O0` the alloca/store/load
chain survives into the emitted IR, eroding the `-O0` edge.

**Coût.** High — this is mem2reg-in-sema (dominance + phi insertion at join points). Out
of proportion to most kernels (which are dominated by array traffic, not scalar
reassignment). Noted for completeness, not recommended as a near-term item.

**Où corriger.** Would be a new sema SSA-construction analysis feeding `slot_class`;
codegen already reads `slot_class`, so no codegen change beyond honoring more `Direct`s.

**Gain attendu.** Reduces `-O0` load/store traffic on scalar-heavy code. **(à confirmer)**;
likely small versus the array-side wins above.

**ref:** `slot_class/mod.rs:10-19` (the doc's mem2reg deferral).

---

### [P3] — `hir_passes/slot_class/mod.rs:59-65`, Lambda-body locals never downgraded to `Direct`

**Optimisation manquée.** `annotate_lambda` only annotates lambda *params*; the comment
notes "`HirLambda` carries no `locals` Vec". If lambda bodies introduce locals stored
elsewhere, they never reach `apply_locals` and stay at the default `Alloca`, so a
read-only lambda local pays for an alloca it doesn't need.

**Coût.** Low *if* lambda locals are tracked somewhere annotatable; **(à confirmer)**
where lambda-body locals live and whether codegen reads a `slot_class` for them at all.
If lambdas always alloca their locals by construction, this is a non-issue.

**Où corriger.** `slot_class/mod.rs:59-65` `annotate_lambda` — extend to the lambda's
local storage once located.

**Gain attendu.** Small; bounded by how local-heavy lambda bodies are. **(à confirmer)**.

**ref:** `slot_class/mod.rs:62-64` (the "no locals Vec" comment).

---

## Synthèse priorisée

| # | Pass | Fichier:ligne | Optimisation manquée | Coût | Gain | Prio |
|---|------|---------------|----------------------|------|------|------|
| U1 | uninit_alloc | `detect.rs:42,79` | dynamic-count fill buffers keep their `memset` | moy. (symbolic eq) | élevé (hot) | **P1** |
| L1 | loop_unroll | `random_access.rs:26-28` | `written_locals` dead → boost fires on invariant index | nul (déjà calculé) | moy. + dead work | **P1** |
| S1 | slot_class | `mod.rs:77-91` | pas de coalescing d'allocas à durées disjointes (-O0) | moy. (liveness) | moy. (frame) | P2 |
| U2 | uninit_alloc | `mod.rs:75-82` | exige decl et `for` adjacents | faible | moy. | P2 |
| M1 | monotonic_break | `mod.rs:120-123` | `ForLoop` C-style ignoré (early-exit perdu) | faible | élevé sur kernels | P2 |
| M2 | monotonic_break | `pattern.rs:50-55` | un lambda tue tous les flags de la fonction | moy. | faible | P3 |
| U3 | uninit_alloc | `detect.rs:76-78,134` | ranges inclusives / multi-store refusés | faible (incl.) | marginal | P3 |
| S2 | slot_class | `mod.rs:85` | scalaires mutés forcés `Alloca` (pas de SSA sema) | élevé | faible | P3 |
| S3 | slot_class | `mod.rs:59-65` | locals de lambda jamais `Direct` | faible | faible | P3 |

**Recommandation d'ordre d'attaque (mesure d'abord, par règle d'or perf) :**

1. **L1** — zéro coût, déjà câblé : soit utiliser `written_locals` pour gater le boost,
   soit supprimer le set mort. Le seul finding "gratuit".
2. **U1** — le plus gros gain sur la hot path (le `memset` dynamique est le cas que la
   passe est censée tuer). Garde-fou anti-leak déjà en place.
3. **M1** + **U2** — extensions de forme à faible coût qui élargissent la couverture des
   passes existantes sans nouvelle analyse.
4. **S1** — vrai gain "-O0 edge" mais demande une analyse de liveness ; à planifier.

Toutes les propositions préservent la sémantique (U1/U2/U3/S1 = correctness-preserving
sous gardes ; L1/M1/M2/S2/S3 = hint-only ou downgrade-only). Aucune ne déplace une
décision vers codegen : chaque correctif reste un fait stampé en sema (CONV-001/004).
