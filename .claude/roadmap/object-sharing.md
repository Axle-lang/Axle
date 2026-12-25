# Object sharing — a class held by more than one owning place is counted

> **Status**: P0 and P1 are in the tree (the `sharing` engine in `axle_sema_ownership`, the
> `object_sharing` analysis that stamps `ClassFacts.sharing`); only the MCP `axle_facts` dump reads the verdict, and
> P2a onward is not started. Closes §370, and the whole family of
> "two owners of one object" shapes the ledger has met under other names.
> **Goal**: `self.b[0] = self.a[0]` copies the **reference**, never the object,
> and is safe by construction: no double free, no use after free, no leak the
> aliasing caused. Zero cost for every class the compiler can prove has one
> holder; a stated, counted cost for the others.
> **Risk class**: a wrong "unique" verdict is a double free (corruption); a wrong
> "shared" verdict is a refcount on a class that did not need one (speed). The
> design errs towards the second, and says so in the journal.
> **Out of scope**: lifetime inference for borrowed views (§9, a second spec),
> cycle collection, classes that cross an `extern` boundary.

---

## 1. The defect

```axle
class Holder {
    a : Item[] = malloc<Item>(2);
    b : Item[] = malloc<Item>(2);
    pub fn fill(mut self) : void { self.a[0] = new Item(1); self.b[0] = self.a[0]; }
}
```

compiles without `unsafe` and runs `Item.drop()` twice, then aborts under
`--alloc-stats`. A monitor reaches it through the `DataGrid` of its widget library (`cells` and
`spare` hold the same widgets); the tracker's three call paths name
`DataGrid::__dtor > Row::__dtor > Flex::__dtor` for the allocation and for both
releases.

Why the kernel did not stop it:

| Where | What it assumes | What falsifies it |
|---|---|---|
| `synth_destructors::owned_field_cleanup` (`ElementOwnership::owns_objects()`, `FieldCleanup::DropObject`) | "a field is filled only by `own` / `new` — a borrow is E0513 — so the parent's destructor is its sole releaser" | a **projection of another owning place** stored into a field or element. E0513 tracks borrows rooted at a parameter and exempts `self`, so `self.a[0]` is not a borrow |
| `ReleaseLedger` | one release **per backing** | a slot's pointer is a runtime value; per-slot walks file nothing (`docs/internal/sema/ownership-engine.md`, "Why the two releasing arms need evidence") |
| local `T[]` | `elem_ownership` withholds the walk when a second name can reach a slot | works — this is why `dst[0] = src[0]` on **locals** leaks instead of corrupting; the field path has no such gate |

Everything that follows is one idea applied at that gap.

## 2. The decision: general first, then specific

**General (always correct).** A store into an owning place of a value that is
not a *proven unique transfer* makes the stored object's **family** `Counted`.
A counted family is represented exactly like `Shared<T>`: a 16-byte header, an
increment at every co-ownership store, a decrement at every release, the
destructor at zero. No new runtime, no new codegen: the existing `Shared`
machinery (`refcount_balance`, `drop_insertion`'s `RefcountDec`,
`thread_locality`, the bare-dealloc proof) applies unchanged because the
promoted program **is** a program that wrote `Shared<T>`.

**Specific (the optimisation).** A family stays `Sole`, at zero cost, as long as
every store into an owning place is a proven unique transfer. Provers reuse
what exists: a fresh allocation, `null`, a clean single-owner temp
(`clean_move_in_locals`), a call whose result the callee hands over
(`ReturnedStorage::caller_solely_owns`), an `own` parameter moved in. Every
prover that gets sharper later turns a counted family back into a sole one with
no change to the rule.

*Unique unless shown otherwise* is the wrong default for a corrupting direction;
*counted unless shown unique* is the right one, and the proof obligation falls
on the optimisation, not on safety.

### What the author sees

* `self.b[0] = self.a[0]` compiles and aliases. No annotation, no `take`.
* `Item.drop()` of a counted class runs at the **last release**, not at the
  owner's scope end. A sole class is unchanged. This is the one observable
  difference, and it is the same one `Shared<T>` already has.
* The cost is readable: `axle_why subject:"object sharing"` names each counted
  class and the store that made it so, `axle_own` marks every binding of a
  counted class, `axle build --emit=decisions` lists them.

## 3. The unit that is counted: a family, not a class

A pointer typed `Base*` may hold a `Derived`; a `Widget` slot may hold any
declarer. The header must be the same for every object a slot can hold, so
the verdict is per **family**: the connected component of

* a class and its base chain;
* the declarers of a trait that appears as a slot type of a holder
  that received an aliasing store.

`Families` is a union–find over opaque keys (kernel, §4). The monitor's
`Widget[]` makes every `Widget` declarer counted; that is correct and is
what the journal will say.

Exceptions, structs, enums, stdlib classes and classes reachable from an
`extern` signature are never promoted. A store that would need it files a
`Blocker::ForeignRepresentation` and the program keeps today's behaviour for
that class (a leak, never a corruption), reported, not silent.

## 4. Layer 0 — the kernel owns the lattice

`axle_sema_ownership::sharing` (new, language-agnostic, R-09):

```rust
pub struct SharingLedger<P, F> { /* places P, families F */ }
pub enum Source<P> { Fresh, Moved, Place(P) }       // how the stored value is known
pub enum Arity { Sole, Counted }

impl SharingLedger {
    fn hold(&mut self, place: P, family: F);                  // `place` can hold `family`
    fn unite(&mut self, a: F, b: F);                          // one representation
    fn store(&mut self, into: P, family: F, source: Source<P>, witness: W);
    fn mark(&mut self, family: F, because: Blocker<W>);       // foreign / ffi / forced
    fn close(self) -> Sharing<F, W>;                          // `#[must_use]`
}
impl Sharing { fn arity(&self, f: &F) -> Arity; fn witnesses(&self, f: &F) -> &[W]; fn families(&self) -> impl Iterator<Item = &F>; }
```

Invariants, each with a kernel test:

* **monotone**: `Sole → Counted` only; nothing demotes inside a walk;
* **order independent**: the verdict and the witness *set* are a function of the
  facts, not of the order they were filed (permutation test);
* **deterministic**: families iterate in first-seen order, witnesses sorted by
  `(function, node)`, so the MCP answer is byte-stable;
* **a store of `Source::Fresh | Moved` never counts**; of `Source::Place(_)` counts
  **unless** the place is the destination itself (self-assignment);
* `close()` is `#[must_use]`, like `ReleaseLedger::close`, so a consumer cannot
  ignore the answer.

The provers (what is `Fresh`, what is `Moved`) are **policy** and stay in sema.
The kernel only holds the lattice and the families.

## 5. Layer 1 — the HIR carries the facts

* `ClassFacts.sharing: ClassSharing` — `Sole` (default) | `Counted`. A fact about
  *this* class, so it belongs on the definition (class_facts.rs, "Why fields").
* `HirProgram.sharing_witnesses: Vec<SharingWitness>` — `{ class, function, node,
  kind }` (`kind`: `ProjectionStore`, `ElementStore`, `UnprovenCallResult`,
  `ForeignRepresentation`). Sorted; the MCP reads it, nothing derives from it.
* `decision::Subject::ObjectSharing`; `Reason::EveryStoreIsAUniqueTransfer`
  (applied — class stays sole) and `Blocker::StoreNotProvenUnique` /
  `ForeignRepresentation` (declined — class counted), each answering
  `what_would_unblock()` ("store a fresh object or move it with `own`").
* The fact is stamped by one writer through a named setter (`set_sharing`,
  CONV-040); codegen reads the result as `Shared` types and `SharedAlloc` nodes
  and never the fact itself (CONV-001).

## 6. Layer 2 — two passes, one decision

1. `hir_analyses::memory::object_sharing` (analysis): walks every body and every
   field store, files the stores into a `SharingLedger`, stamps
   `ClassFacts.sharing`, `sharing_witnesses` and the journal. **Reads, rewrites
   nothing.** Lands first and alone (phase P1).
2. `hir_analyses::memory::object_sharing_promote` (transform, tier `Lower`: the
   program is unsound without it, so it is not optional): for each counted
   family, rewrites `HeapOwned(User(C))` to `HeapShared(User(C))` in every type
   position (locals, parameters, fields, returns, array elements, casts) and
   `HeapAlloc(C)` to `SharedAlloc(C)`. It uses an exhaustive type walk
   (`HirType::map_leaves` + `HirTypeIdRewrite`'s shape, no `_ =>`), so a new type
   position breaks the build.

Order: after `instantiation` and `bound_dispatch` (a devirtualised `copy()` call is
what proves `toArray` hands objects over), **before** `synth_destructors`
(field cleanup is chosen from field types, so it must see the promoted ones) and
before `escape_analyse` (a counted allocation must not be stack-promoted). The
schedule row gets `requires` edges to both, and `whole_order.rs` pins them.

Why a rewrite and not a new codegen path: the entire refcount discipline
(inc at alias sites, dec at exits, the last-drop destructor, atomicity, weak)
already exists, is tested, and has an optimiser (`thread_locality`,
`refcount_pair_is_net_zero`, `Borrows` parameter convention, `program_weak_free`).
Reusing it makes the *specific* layer free: those optimisations apply to counted
families automatically.

## 7. Layer 4 — what the tools return

All three are deterministic (sorted, no map iteration, no addresses).

* `axle_facts` gains `classes: [{ name, family, sharing, because: [{function,
  node, kind, detail}] }]`, one row per class with facts; the `HirFunction`
  destructure rule is untouched (the record is per class, not per function).
* `axle_own` adds `sharing: "sole" | "counted"` and, for counted, the witness
  that decided it, to each binding whose type peels to a class.
* `axle_why subject:"object sharing"` lists every declined (counted) class with the
  blocker and what would unblock it; `fn:` reaches the store by node.
* `axle build --emit=decisions` and `--emit=hir` print `Shared<Row>` for a
  promoted type, so the HIR dump shows the decision instead of hiding it.

## 8. Phases, each with the guard that makes it red without the fix

| Phase | Delivers | Guard |
|---|---|---|
| **P0** | kernel `sharing` module | kernel unit tests: monotone, permutation-invariant, deterministic order, fresh/moved never count, self-assign |
| **P1** | analysis only; `ClassFacts.sharing`, witnesses, journal, MCP fields. **No behaviour change** | `axle_mcp` tests on the 15-line repro (`counted`, witness at the store) and on a unique-transfer program (`sole`); a **census** over `tests/samples` and the programs under `tests/programs/`: how many classes would be counted — the data that calibrates the provers before anything is rewritten |
| **P2a** | promotion of non-trait-typed families behind `AnalyzeOptions::object_sharing` (default off) | `compile_pass/memory/object_sharing_*.axle`, all `ALLOC_BALANCED`: the repro, a double buffer, a base/derived chain, an upcast; `MARKED_FLOOR` raised; `integration` green with the option on **and** off; for a program with no aliasing the emitted IR is byte-identical (the zero-cost proof, via `bench_ir_floor`) |
| **P2b** | shared form of the release of a trait-typed value | a `Widget[]` double buffer sample (the `DataGrid` shape) balanced; `na.exe --snap 3000` exit 0 |
| **P3** | default on; the `owns_objects` comment in `synth_destructors` and the E0513 text now describe a proven fact; §370 leaves the ledger; the monitor exits 0 after a snapshot run | the full definition of done; its snapshot run recorded in the commit |
| **P4** | sole-demotion after inlining, and the borrowed-view proof (second spec) | per-benchmark IR floors only ratchet down |

## 9. What this does not do, stated

* **Cycles** among counted objects leak, as for any `Shared<T>`; the compiler
  cannot choose the weak edge. The journal lists counted families that are
  recursive so the author can.
* **Raw `ptr<T>`** aliasing under `unsafe` is the author's.
* A counted class changes *when* `drop()` runs (last release). Sole classes do not.
* Stdlib collections of owned user classes keep E0604; the cure is unchanged.
* Lifetimes: a zero-cost *view* (`b` borrows `a`'s object, `a` outlives `b`)
  needs region reasoning the language deliberately does not have (E0513). It is
  the natural **P4** optimisation and its own design; P0–P3 do not depend on it.

## 10. What the preparation found, and what it changed in this spec

Read from the tree, not assumed.

1. **The "unique transfer" prover already exists, twice.**
   `FieldDisqualifier::moves_in_unique_owner` (`drop_insertion/fields/field_plan.rs`,
   for a field store) and `Disqualifier::stores_fresh_object`
   (`drop_insertion/elements/elem_disqualifier.rs`, for an element store) answer
   the same question over the same helpers: `is_safe_move_in`,
   `clean_move_in_locals`, `is_fresh_owned_alloc`,
   `ReturnedStorage::caller_solely_owns`. Today a "no" leaks. P1 makes
   `object_sharing` their **single owner** (one `Source` classifier in sema; both
   walkers ask it), so a "no" becomes `Counted` instead of a silent leak and the
   two copies cannot drift.
2. **Who may be promoted is already a fact.** `ClassOrigin::layout_is_mutable_here()`
   (`axle_hir_core/src/verdict/class/definition.rs`) is false for every stdlib class, whose layout
   is frozen into the embedded bitcode. The gate is that call, not a new list.
   Exceptions and structs carry no `ClassFacts` (`class_facts()` is `None`).
3. **The ordering has a consequence.** `synth_destructors` (stage 2) precedes the
   pre-check transforms, and the blocking checks run after them; they diagnose
   the program *as transformed*. Promotion sits before `synth_destructors`, so
   the checks see `Shared<C>` for a counted class: a diagnostic that prints a type
   will print `Shared<Row>` for a type the author wrote `Row*`. P2 must resolve
   this before default-on (candidate: `pretty_type` renders a promoted type with
   its authored spelling, carried by a `promoted_from` mark on the type def, not
   on every node). `own` moves of a promoted binding stay checked: the flow
   lattice walks both variants (E0501/E0504–E0506).
4. **A trait-typed slot is the real blocker for the monitor.** `DropTraitObject` and
   `__axle_trait_destroy$<Trait>` (`hir_passes/dispatch/shared_trait_destroy.rs`)
   release an *owned* trait object: dtor then `free`. There is no shared form, so
   a counted `Widget` family has nowhere to release through. P2 splits:
   **P2a** non-trait-typed families (the 15-line repro, a base/derived chain);
   **P2b** a shared form of the trait release (decrement, and at zero the
   tag-dispatched destructor, then free of the header-preceded block), which is
   what `DataGrid.cells/spare` needs. Until P2b, a trait-typed family that would be
   counted files `Blocker::ForeignRepresentation` and keeps today's behaviour.
5. **A new `Subject` needs a producer in the same commit.** The lint
   `subject-has-a-producer` rejects a variant nobody files, and the label test
   pins the variant count: P1 adds `Subject::ObjectSharing`, files its decisions,
   and bumps that count together.
6. **Serialised shapes.** `ClassFacts` is part of `HirTypeDef::Class`. If the
   stdlib blob embeds it, a new field bumps `CURRENT_SCHEMA_VERSION`, adds a
   `METADATA_VERSIONS.md` entry, and re-pins the version and the `size_of`
   snapshot in `crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs`. To be confirmed in P1 before
   the field is added; if it is embedded, the verdict lives in a side table on
   `HirProgram` instead (a stdlib class is never counted, so the blob has nothing
   to carry).
7. **The corpus gate has a floor.** `alloc_balanced::MARKED_FLOOR` pins how many
   samples carry `// ALLOC_BALANCED`; the new samples raise it in the same commit.
8. **Existing design to reconcile.** `.claude/audit/proposals/memory/owned-collections.md`
   (`own U` vs `Shared<U>` elements) and the refusals E0604 / E0737 exist because
   a copy "gives two owners of one object". With counted families that premise
   disappears for user classes held by a stdlib collection. Lifting them is a
   later phase (**P5**), not part of this spec's guarantee.
9. **Already free once promoted:** `refcount_balance` (inc at field/index
   co-ownership stores, tail-result stores), `param_rc_convention` (`Borrows`
   elides the inc), `refcount_pair_is_net_zero`, `thread_locality` (plain counts
   for a class that never crosses a `spawn`), `program_weak_free`. The
   "specific/optimised" layer needs no new pass for these.
10. **The tools' shape is fixed by their tests.** `axle_own` reports one JSON object
    per binding (`local_report`), `axle_why` already groups by subject and blocker
    with `what_would_unblock`, `axle_facts` is per function. The new
    per-class record is a new top-level `classes` array, not a field wedged into
    the per-function one.

## 11. Docs to move in the same commits (CONV-035)

`docs/public/memory/shared.md` (user page, and `docs/public/SUMMARY.md` if a page is added),
`docs/internal/sema/ownership-engine.md` (the third arity: counted), `memory/ownership/*`,
`memory/tiers/shared-refcount.md` (the "automatic promotion … not implemented"
row becomes a section), `sema/transforms/drop-insertion.md` (Field reclaim),
`sema/checks/borrow-escape.md` (the `self` exemption and its proof),
`sema/analyses/decision-journal.md` (new subject), the `axle_mcp` README,
`docs/` (a user page: "sharing a reference"), CHANGELOG, and the ledger (§370).
