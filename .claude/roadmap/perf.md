# Perf ⚡

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Gains de débit ; sains par omission aujourd'hui (aucune régression de correction). Le catalogue détaillé, avec le prérequis qui bloque chaque levier, vit dans [`optimisations.md`](optimisations.md).*

---

#### 6.0 Métadonnées LLVM — les leviers bloqués côté moteur

Trois faits que `axle_sema` prouve déjà n'ont **aucun véhicule LLVM
atteignable depuis `axle_codegen`**. Chacun est bloqué sur une primitive
absente, pas sur une preuve absente.

- **`range(iN lo, iN hi)` en attribut de paramètre de site d'appel
  (LLVM 19+).** C'est le seul véhicule *sain* pour un intervalle
  flow-sensible : il est porté par l'appel, pas par la définition de la
  valeur, donc il ne survit pas à un hoisting comme le ferait un `!range`
  sur un load. Le fait existe (`CallEffect::arg_range`, aujourd'hui
  annoncé par deux `icmp` + deux `@llvm.assume` dans `expr::args`) ;
  l'attribut le rendrait gratuit. **Bloqué** : c'est un attribut
  ConstantRange (`LLVMCreateConstantRangeAttribute`) — inkwell n'expose
  que `create_enum_attribute` / `create_type_attribute` /
  `create_string_attribute`, et `AttrKind` n'a pas de variante `range`.
  Débloquer demande un ajout au kernel **et** un accès llvm-sys.
- **`align(n)` en position retour.** Le fait est le même que celui déjà
  projeté sur les paramètres (`AbiLayout::abi_alignment` du pointee).
  **Bloqué** : le kernel expose `apply_param_align` /
  `apply_call_param_align` mais pas `apply_return_align`, et
  `ReturnAttrPlan` ne porte pas de champ d'alignement.
- **`!range` sur un tag d'énumération** (le levier table-de-saut que le
  doc-comment de `range_md` promet). **Bloqué par la représentation, pas
  par un fait** : un enum se charge comme le struct `{ iN }` complet et
  le tag en sort par `extractvalue` — or LLVM n'accepte `!range` que sur
  un `load` / `call` / `invoke`. Il faudrait charger le tag par un
  `struct_gep` + `load` dédié pour que la métadonnée ait un porteur.

Ce qui reste **volontairement non émis**, et pourquoi : `!alias.scope` /
`!noalias` scopés et `!llvm.loop.parallel_accesses` (aucune passe sema de
disjonction ni d'analyse de dépendance portée par la boucle — une
assertion fausse y est le pire miscompile du catalogue) ; `hot` (aucun
écrivain, pas de jumeau de `cold_fn`) ; `!callees` (exige un ensemble de
callees *prouvé complet*, sinon dévirtualisation vers le mauvais callee).

#### 6.1 Tier arène — élargir la promotion du graphe possédé (Phase 3)

Le cas dominant (conteneur qui possède ses enfants) est promu par inlining
de ctor. Restent, **chaque cas à mesurer isolément** avant de garder :

- **Transitivité.** Un enfant qui est lui-même un conteneur possédant est
  exclu par le gate `ctor_inline` (il refuse un enfant à dtor : promu en
  arène il fuirait ses propres enfants). L'inliner récursivement.
- **Branches conditionnelles** moins conservatrices — aujourd'hui chaque
  branche `if` / `match` frame-escape (`escape/arena`).
- **Éléments de conteneurs** dont le type est une classe dtor-less /
  synth-only.

**Hors périmètre, et pourquoi.** Une valeur qui échappe la frame ne peut
jamais être arène (le rewind la libère) : `toString()`, concat de strings,
tout retour. Collections natives = handles `i64` opaques à l'escape (§3.1).
Là où la pile suffit, la pile gagne — la passe pile tourne d'abord.

#### 6.1b Tier arène — dette résiduelle

- **`axle_arena_reset` (free-all) est du code ABI mort.** Codegen ne
  l'émet plus ; seuls le fuzz target et un test runtime l'appellent. Le
  retirer réordonne `InternalRole` (l'ordre des variantes **est** le
  format bincode de `stdlib_meta.bin`), donc : bump de
  `CURRENT_SCHEMA_VERSION` + régénération du blob. Volontairement hors du
  commit de sûreté.
- **Deux curseurs sur les mêmes octets.** `ArenaChunk::legacy_cursor` sert
  `axle_arena_allocate`, le bump inline avance `@axle_arena_cursor`, et
  `axle_arena_alloc_slow` remet `legacy_cursor` à 0 en donnant un chunk au
  chemin inline. Mélanger les deux chemins sur un même chunk ferait aliaser
  deux allocations. Inatteignable aujourd'hui (aucun site codegen n'appelle
  `axle_arena_allocate`), mais c'est un piège armé : à traiter avec §3.2,
  qui veut justement exposer `axle_arena_allocate` au `.axle`.

#### 6.2 Sema → HIR enrichment (move decisions out of codegen)

The "sema decides, codegen reads" contract (CONV-001) holds: every
divergeable fact (nonnull on params / field loads / local loads,
auto-vectorize / loop hints, `tail_position` via `CallEffect`) is
sema-stamped and read off the field; the per-callee facts (`purity`,
`termination`, `arena_usage`, `throws`) are program maps read at
declaration time, not call-node facts.

The residual leaf-classification facts — TBAA leaf
(`optimization/metadata/tbaa/`), pointer alignment, Bool/Char range — are
matched on `&HirType`/the registered layout but are a pure total function
of the type (no competing sema decision), so there is nothing to diverge
today. Path-aware struct-field TBAA (per-`(TypeId, field offset)` access
tags, clang's struct-path scheme) is landed codegen-locally in
`tbaa/plan.rs`: the offsets come from the same `TargetData` oracle the
field GEPs use, so the tag can never claim an offset the GEP disagrees
with. The remaining "sema decides" win is scoped `noalias` (§6.3): once
an aliasing analysis stamps disjoint-provenance facts, stamp an
`AliasScope` on the access nodes and thread it to
`typed_load`/`typed_store`.

#### 6.3 LLVM metadata polish (sprint-01 LLVM_EMISSION_GAPS)

Three high-value annotations missing from codegen's emission path:

- **`allocsize` / `allockind` / `alloc_family` on allocators**
  (A-23). Stamp on `axle_arena_alloc_slow`, `axle_shared_alloc`,
  `huge_alloc`, `huge_calloc`, and libc-backed variants. Unlocks
  malloc-like CSE / DCE / hoist. Expected +1–3% at -O2.
- **`!dereferenceable` on the remaining load sites** (A-18, residual).
  `!align` is stamped on every pointer-valued `typed_load` and
  `!dereferenceable` on class field-pointer loads (`dereferenceable_md.rs`);
  the residual is array-indexing element loads and parameter dereferences,
  which still carry no `!dereferenceable`. Expected +1–2% at -O2.
- **`!alias.scope` / `!noalias` scoped metadata** (A-2). Intra-fn
  alias scope on distinct `calloc` / `arena_alloc` results so LLVM
  can vectorise loops over independent buffers without falling
  back to runtime checks. Expected +1–3% on matmul / GEMV.
  Open, gated on infrastructure: a wrongly-emitted `!noalias` is a
  miscompile `module.verify` does not catch, so this needs a real
  per-pointer alias oracle (the missing intra-fn provenance analysis)
  before any scope is stamped — not a metadata-only change. Return-
  position `noalias` (the fact the ownership system already proves)
  is the shipped subset; the scoped-load version waits on the oracle.
- **`memory(...)` / `willreturn` on pure native decls.** The
  purity pass (`hir_analyses/purity`) only classifies user
  functions (it needs a body), and `declare.rs::apply_purity_attrs`
  early-returns on `is_native` — so every `native fn` (the libm
  bindings, the pure string readers `axle_string_byte_len` /
  `stringByteAt`) carries only `nounwind`, never `memory(readonly)`
  / `memory(none)` / `willreturn`. That blocks CSE / LICM /
  const-fold across the call. Fix : a sema-side whitelist stamping
  `PurityInfo` for the faithful-pure native symbols (`sin` / `cos`
  / `exp` / `pow` as `memory(none)`, the string readers as
  `memory(read)`), read by `apply_purity_attrs` once the
  `is_native` early-return is dropped. Soundness note : an attribute
  that lies about a native's effects is a miscompile `module.verify`
  does NOT catch, so the whitelist must be per-symbol and
  conservative. Measured ROI at -O3 on the string / math benches is
  ~0 today (append / int are memcpy-bound, math is
  transcendental-bound — the surviving pure calls sit off the hot
  path), so this is a metadata-honesty cleanup, not a throughput
  lever.

Full LLVM-emission catalogue folded into this section (the sprint-01
snapshot it came from is retired — most of its findings had already
landed; the open long tail lives here).

#### 6.4 Codegen perf (open)

Medium difficulty, real gains:

- `!alias.scope` / `!noalias` metadata on distinct calloc
  results — extends Opt A. Gain: matmul vectorisable even when
  LLVM-O2 hesitates.
- **Loop strength reduction at sema** — detect
  `(loop_var * const) + invariant`. Gain: **20-40%** on matmul /
  Pascal / GoL at -O0. ~1 day in sema.
- **Stack-promote fixed-size arrays** — extend
  `escape::promote_stack_allocations` to `HirArrayRepeat ≤ 4 KB`
  that does not escape. Gain: **20-30%** on temporary arrays.

Multi-day:

- **True mem2reg sema-side** — phi-node SSA construction at the
  header of each loop. **The** big bottleneck at -O0. Expected
  gain **2-3×** on the O0/O2 ratio.
- **Const propagation HIR-side** — propagate literals through
  locals.
- **Inline expansion non-trivial** — extend `inline_trivial` to
  2-3 statement bodies.

HIR optimisation passes (open long tail; the sprint-01 snapshot this
was folded from is retired) :

- **Dead-store elimination (DSE)** (§A.1). Suppress stores
  immediately overwritten without intervening read while
  preserving side-effecting RHS. Gain : +1–3%.
- **Cross-statement const propagation** (§A.5). Propagate
  `let x = 5; let y = x + 3` so `y` folds to `8` at sema time.
  Gain : +2–5%.
- **CSE — beyond intra-block** (§A.9/A.10). Intra-block pure-arith CSE
  ships (`hir_passes/cse`); open: memory-read CSE behind an invalidation
  table, and cross-block / dominator-based CSE (→ GVN, needs liveness
  across block boundaries).
- **LICM — beyond top-level invariants** (§B.1). Scalar top-level
  `let x = <invariant>` hoisting, an invariant **sub-expression** spliced
  out of a larger still-variant term (a synthesised preheader temp via
  `LocalMinter`, staying inside the `trivial_leaf_children` family so no
  `Call` / `Field` / `Index` / `Match` boundary is ever crossed), and a
  `Call` to a function proven pure (`memory(none)`) + non-throwing all
  ship (`hir_passes/licm`); open: `ForIn`, and invariance through pointer
  stores (still gated behind the coarse `body_writes_memory` veto — no
  alias analysis).
- **Reduction recognition** (§B.15). Detect `sum`/`max`/`min`
  shaped accumulators so they can vectorise. Gain : +3–8% +
  vectorisation unlock.
- **Refcount inc/dec elision** (§C.1). Drop the pair when a local
  is provably unique-owned (no aliasing read). Gain : +2–5%.

#### 6.5 Codegen emission shape

Source (folded) : sprint-01 codegen emission audit.
Each refactor changes the IR shape codegen emits, with no surface
behaviour change.

- **Aggregate init via `insertvalue` chains** (A-1). Today
  tuple / struct / fixed-size array inits emit
  `alloca + memset + N stores`. When escape-analysis proves no
  address leak, lower to `insertvalue` chains (or const aggregate
  when fully literal) so LLVM keeps the aggregate in registers.
- **Unified function epilogue** (A-5). Replace the N `ret`
  blocks per function (one per exit path) with a single
  `epilogue` block all paths branch to. Reuses the now-unified
  `ctx/cleanup/unwind_chain` machinery on the clean side.
  Risk : the spawn thunk (`concurrency/thunk.rs:109`)
  **deliberately** bypasses the chain (see its top doc) ; any
  unified-epilogue implementation must preserve that escape
  hatch.
  **Its unwind half, and the constraints it must carry.** The same
  duplication exists on the unwind side: `post_call_check.rs:66-67` mints two
  fresh blocks per instrumented call and fills the unwind one in place, so
  `dijkstra_heap` at `-O0` carries 12 `post_call.unwind` edges and 12 inlined
  `__dtor` exits. Factoring them shares one preuve with A-5 and must not be
  attempted separately, because the hard part is the same and would be paid
  twice. Three constraints, each verified:
  - **Key by content, never by position.** `walker_ops.rs:64` mints fresh node
    ids per site precisely so two sites get independent statement copies, so a
    `HirNodeId` cannot serve as an equality key. The key is a structural
    fingerprint of the stamped `Vec<HirStmt>` modulo node id.
  - **It must include the four depths `unwind_chain::is_empty` reads**
    (`unwind_chain.rs:49-54`): cleanup depth, defer depth, owned FFI strings,
    arena mark. Two sites at different `synchronized` depths sharing a block
    unlock twice.
  - **The soundness argument is local today and the sharing breaks it.**
    `post_call_check.rs:122-129` reads "this edge propagates OUT of the frame,
    so the normal-path decs are never reached" — true because the block belongs
    to one site whose scope is known. A shared block makes it a claim about the
    union of entering sites, and it has to be re-proven. The current default
    protects against a double free and accepts a leak
    (`walker_ops.rs:77-79`); a mis-shared block inverts exactly that.

  Worth its own line in the risk column: the gain is binary size and IR
  readability, not runtime. `post_call_check.rs:69-74` already attaches
  `BranchProfile::ExceptionUnwind` (1/2000), so the edges are off the hot path
  by construction.

- **A duplicated rounding correction that never reaches machine code** — closed,
  measured, and recorded so it is not re-opened. `const_div.rs:86-89` emits the
  sign / bias / biased / quotient sequence once per operation, so `packed % 2²⁰`
  and `packed / 2²⁰` on the same value emit it twice: four redundant integer
  instructions in one block, surviving the `-O0` pipeline
  (`always-inline,mem2reg,sroa,simplifycfg` — no `early-cse`, no `gvn`, no
  `instcombine`). The block-scoped `arith_cache` cannot help: its key carries the
  operator (`cache_keys.rs:53`), correctly, and no shift ever enters it.

  It costs nothing anyway. `-O0` maps to `inkwell::OptimizationLevel::Less`
  rather than `None` (`config.rs:82-83`, a documented choice), so MachineCSE runs
  in the backend — and the assembly carries **one** `sarq $63`, not two. The
  redundancy dies before code generation.

  What would be worth doing, if a reason appears, is not a codegen cache but a
  sema `div_mod_pair` idiom: `x % C` and `x / C` on the same stable place in one
  block, quotient materialised once, remainder rewritten `x - q·C`. That reaches
  all three division paths — pow2, constant magic-multiply
  (`const_div.rs:155-158` recomputes the whole quotient), and runtime magic
  (`magic_div.rs`, where the shared part is a 128-bit `mulhi`) — where a cache
  keyed on the pow2 shape reaches one.

- **Skip `stamp_type_id` on never-downcast classes** (E-3).
  Add `has_dynamic_dispatch: bool` to `HirTypeDef::Class`, set by
  a sema scan ; codegen elides the type-id store at the alloc
  site when false. Saves 8 B per instance for value-only classes.
  Open, soundness-critical: the "never downcast" scan must also
  clear every class the exception machinery type-matches on
  (`catch (e : T)` reads the stored type-id), so the scan spans the
  exception-dispatch surface — do it with that owner, not in
  isolation. The read is at the object-init/alloc site, not an
  attribute.
- **Positive divisor with a possibly-negative dividend** (E-4, divisor
  half — residual). `positive_range` only reaches a divisor that is in
  `nonneg_values`, and the range engine puts it there only when it also
  proved the *dividend* non-negative at that site (`mark_nonneg` couples
  the two operands). Marking the divisor independently in `range/eval.rs`
  is the sound extension that recovers the rest of the variable-divisor
  guard elisions.
- **Skip `malloc_array` count<=0 guard when provably positive**
  (E-4, malloc half — open). The guard codegen now emits is
  `count >= 0` (a `count == 0` empty allocation is valid), so the
  `≥ 0` `nonneg` fact already suffices; the gap is that
  `decide_malloc_array` only elides on a literal count
  (`count.as_int_literal()`), never on a `Local` the range analysis
  proved `>= 0`. Wiring the proven interval into `decide_malloc_array`
  (as `positive_range` now does for `div_guard_safe`) closes it. A
  real `-O0` win — LLVM does not const-fold the surviving branch at
  `-O0`.

#### 5.8 Scalar-optimisation transform follow-ups

The post-check scalar optimisers (`self_tail_call`, `licm`, `cse`,
peephole) landed conservatively; each leaves a documented "not wired"
edge worth a future increment. Docs:
[`transforms/tail-call-tre.md`](../docs/sema/transforms/tail-call-tre.md),
[`licm.md`](../docs/sema/transforms/licm.md),
[`cse.md`](../docs/sema/transforms/cse.md).

- **TRE** — handles only *direct* self-recursion with by-value scalar
  params. Open: mutual tail-recursion (needs an SCC over the call graph);
  non-tail self-calls left as recursion; non-scalar params (would need the
  per-iteration drop/refcount machinery to be re-runnable).
- **LICM** — hoists a whole top-level `let x = <invariant>` binding, an
  invariant subexpression buried inside a larger still-variant term
  (synthesised temp + in-place rewrite, via `LocalMinter`), and a call to
  a function proven pure (`memory(none)`) + non-throwing. Open: non-scalar
  invariants (gated on drop-order reasoning); invariance through pointer
  stores (needs alias analysis).
- **CSE** — intra-block only, pure non-trapping arithmetic. Open:
  inter-block CSE across a control-flow merge (needs liveness across block
  boundaries); div/mod candidates (gated on a trap-position analysis).
- **Peephole** — the `x % 1` / `c ? x : x` collapses are purity-gated to
  literal/local/param/`this` leaves. Open: extend the purity oracle to
  recognise more provably-pure subtrees (e.g. a call to a `purity`-stamped
  `nofree`/`readnone` function) so the collapse fires on them too.

These are throughput wins, not correctness gaps — each is sound by
omission today.

#### 15.9 Perf opportunities catalogue (sprint-02 PERF_AUDIT)

Source : sprint-02 perf audit (git history) — opportunities + LLVM
attributes missing + HIR optimisation passes, with a prioritised
plan ordering ~30 opportunities by gain / cost ; the top-line items already
land in §6.3 / §6.4 here, but the long tail (escape→TBAA,
loop-unroll heuristics, partial inlining, branch hinting from
profile data) deserves a dedicated tracking pass when -O0 perf
work resumes.

---
