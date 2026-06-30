# Design — collections of owned / `Shared` elements

Turnkey design for letting a generic stdlib collection (`ArrayList<T>`,
`HashMap<K,V>`, `HashSet<T>`) hold elements that need per-element teardown —
`Shared<U>` (refcounted co-ownership) and, later, `own U` (move ownership) —
so the collection frees / releases its elements on drop. Today neither
compiles; the carried-body cleanup is frozen as `None`, so the leak it would
cause is unreachable (see `stdlib/collections.md`,
`sema/lowering/stdlib-generic-monomorphisation.md`).

## The blockers (today)

0. **Writing the nested type — RESOLVED.** `ArrayList<Shared<Point>>` once
   failed at the parser: the lexer's longest-match DFA fuses the two closing
   `>` into one `>>` token. `Parser::expect_generic_close` now splits the fused
   token in place, so nested generics parse. (Was the actual first wall — the
   ABI / E0513 blockers below were never reached.)
1. **ABI flattening — already handled, NOT a blocker.** `mono_dimension_in`
   (`stdlib_class/instantiate/mod.rs`) calls `ty.peel_class_id()`
   (`axle_hir/src/ty/peel.rs`), which peels `HeapShared` / `HeapOwned` /
   `HeapWeak` / `Borrow` / `Nullable` / `ArenaRef` recursively to the inner
   `User(id)` and returns `i64`. So `HeapShared<HeapOwned<User(id)>>` flattens
   fine — a `Shared<U>` *is* a flat 64-bit refcounted pointer. (Earlier drafts
   of this plan listed an E0001 "no flat ABI" rejection; that is stale — the
   live rejection is the store escape below.)
2. **Element store escapes — the live blocker (E0513).** `add(value : T)` takes
   `value` as a borrow and stores it into `this.data[i]` (a field that outlives
   the call), so the borrow escapes — for both a `Shared<U>` and an `own U`
   element. The compiler already suggests the fix: take the element as `own`
   (transfer) or `Shared` (co-own).

## Ownership contract — the decision

Two models. **`Shared<U>` co-ownership is the primary path; `own U` move
ownership is a deferred follow-up.**

| | `Shared<U>` (co-own, refcounted) | `own U` (move, exclusive) |
|---|---|---|
| `add` | takes `Shared<U>`; collection co-owns (refcount++) | takes `own U`; collection becomes sole owner |
| `get` | returns `Shared<U>` (a new co-owner, refcount++) — **sound, no escape** | can only return a **borrow** into storage — needs a collection-tied lifetime Axle does not have → **unsound / unsupported** |
| `removeAt` / `remove` | returns `Shared<U>` (ownership of one ref moves out) | returns `own U` (moves out) — sound |
| drop | `RefcountDec` per live slot | dtor + free per live slot |
| `contains` / `indexOf` | compares by value/identity on the `Shared` — fine | needs a borrow to peek — same escape problem as `get` |

The decisive asymmetry is **`get`**: with `Shared`, peeking returns another
co-owner (clean); with `own`, peeking must return a borrow that outlives the
call only as long as the collection holds the element — Axle has no
lifetime-parameterised borrow, so a sound `get` is impossible. Therefore:

- **Ship `Shared<U>` elements first** — it makes the full surface
  (`add`/`get`/`remove`/`contains`/iterate) sound via refcounting.
- **`own U` elements**: defer, and when done restrict to a **move-only**
  surface (`add(own)`, `removeAt → own`, consuming iteration) with **no
  borrowing `get`**; a peeking accessor would need the borrow-lifetime work
  first. Out of scope here.

## Design — `Shared<U>` element collections

### A. Lift the ABI rejection (sema)
`mono_dimension_in` must accept a `Shared<class>` arg whatever its inner
wrapping. Peel through `HeapShared`/`HeapOwned`/`Borrow`/`ArenaRef` to the
inner `User(id)` (recursively) and return `Some("i64")` — every such value is
a 64-bit pointer at the ABI. A `Shared<primitive>` stays rejected (no class
to co-own; surface is `ArrayList<i32>`, never `ArrayList<Shared<i32>>`). One
focused change to the `user_id` match in `instantiate/mod.rs:92-103`.

### B. Per-element refcount discipline (the hard part — carried-body interaction)
A `Shared<U>` element lives in the backing array as a refcounted pointer. Two
refcount events must exist **per instance**:

- **store into the backing slot** (`this.data[i] = value`, `this.values[slot]
  = value`) → `RefcountInc` (the collection becomes a co-owner). Normally
  `hir_passes::refcount_balance` inserts this; for a carried body it is
  **skipped** (`carried_body`), and at stdlib-build time the element was a
  `TypeParam` (not a known `Shared`), so the inc was never inserted.
- **drop the collection** → `FreeArray.element_cleanup = RefcountDec(dtor?)`
  per live slot. Frozen as `None` at template time; `drop_insertion` skipped
  for carried bodies.

The carried-body skip of `refcount_balance` + `drop_insertion` is exactly what
blocks this. **Do not un-skip the full passes** (they would re-process the
rest of the body → double-free / unbalanced). Instead add a **targeted
per-instance "element-ownership re-derivation"** that runs on a carried body
after monomorphisation (when the element type is concrete), doing only:

1. **Re-classify** every `FreeArray.element_cleanup` from the concrete element
   type via `ArrayElementCleanup::classify(elem_of(ptr.ty), has_dtor)` —
   `RefcountDec` for `Shared<U>`, `DtorThenFree` for an owned class, `None`
   for a primitive. **Safe**: a discriminator upgrade on an existing
   statement, no structural insert; codegen emits the per-slot loop. This is
   the fix already scoped in the review.
2. **Insert `RefcountInc`** on each store of a `Shared<U>` element into a
   backing-array slot. This is the genuinely new piece: walk the body for
   `this.<arr>[i] = value` (or the `HirLValue::Index` assign) whose stored
   value type is `HeapShared`, and wrap the stored value in
   `HirExprKind::RefcountInc` — mirroring what `refcount_balance` does for the
   non-generic "shared stored in collection" case (the `VariableDecl`-only
   path documented in the `refcount-shared-aliasing-sound` note). Reuse that
   pass's store-detection so the two stay in lockstep.

Run this targeted pass from the instantiation path (after `BodySubstituter`,
where the element type is concrete) gated on `carried_body && element is
Shared/owned` — primitives skip it entirely (no change, no risk).

### C. Method signatures (stdlib `.axle`)
For the **value-type** dimensions nothing changes (`add(value: T)` with a
primitive is a copy). For a `Shared<U>` element the contract is co-ownership
and the existing borrow rules already permit storing a `Shared` (it is
co-owned, not a borrow) — so `add(value: T)` with `T = Shared<U>` should
**already pass the borrow checker** once blocker A is lifted (a `Shared` store
is not an escaping borrow). Verify: if E0513 still fires for the `Shared`
case, mark the element param `own`/`Shared`-aware so the store is accepted.
`get`/`getOrDefault` returning `T = Shared<U>` returns a co-owner — sound.

### D. `get` returning a `Shared` co-owner
`get(k) : V | null` with `V = Shared<U>` returns the stored `Shared` as a new
co-owner. The return path must `RefcountInc` the returned slot (the caller now
co-owns). Same targeted re-derivation as B, on the return expression. Confirm
the `V | null` nullable-of-Shared lowering is sound (a `HeapShared` is a
non-null pointer; `null` is the absent case).

## Implementation steps (each green-able)
1. **Blocker A** — extend `mono_dimension_in` to accept `Shared<class>`; add a
   compile_pass sample `ArrayList<Shared<Point>>` that builds (will leak until
   step 3, but compiles + runs). Verify E0001 gone.
2. **Targeted re-derivation scaffold** — the per-instance pass (B/D) gated on
   `carried_body`, initially doing only the **FreeArray re-classification**
   (the safe half). Now `Shared` elements are released on collection drop.
   Test: build + run + (if a leak harness exists) assert no leak; the
   integration corpus' double-free tripwire must stay green (a wrong
   RefcountDec → double-free → SIGSEGV/exit None).
3. **Store/return `RefcountInc`** — add the inc-on-store and inc-on-get,
   reusing `refcount_balance`'s store detection. Test refcount balance with a
   value escaping the collection (`get` then drop both).
4. **Samples + docs** — `compile_pass` covering add/get/remove/iterate of
   `Shared<U>`, drop balance; promote the limitation notes (collections.md,
   destructors.md, the mono doc) from "unreachable leak" to "supported".
5. **(Deferred) `own U` move elements** — `add(own)`, `removeAt → own`,
   consuming iteration, `DtorThenFree` element cleanup; **no borrowing `get`**
   until lifetime-tied borrows exist.

## Risks
- **Double-free / unbalanced refcount** is the dominant hazard: a `RefcountInc`
  without its matching `Dec` (or vice-versa) leaks or double-frees. Mitigation:
  the inc-on-store and the dec-on-drop are the two halves of one pairing —
  keep them in one targeted pass, reuse `refcount_balance`'s store detector so
  the inc sites match exactly the slots the dec loop releases. The
  compile-and-run integration corpus (the anti-double-free tripwire) is the
  gate; a regression shows as exit None / SIGSEGV.
- **Carried-body re-processing**: never un-skip the full `drop_insertion` /
  `refcount_balance` for a carried body — only the targeted element pass runs.
- **`get` aliasing**: returning a co-owner must inc; missing it → use-after-free
  when the collection drops while the caller still holds the value.

## Files
- Sema: `stdlib_class/instantiate/mod.rs` (`mono_dimension_in`),
  a new targeted pass beside `instantiate/` or in `hir_passes/refcount_balance`
  (reuse its store detector), `instantiate/body_subst.rs` (invoke after subst).
- HIR: `ArrayElementCleanup::classify` (reuse), `HirExprKind::RefcountInc/Dec`.
- Stdlib `.axle`: collection method signatures (only if the `Shared` store
  still trips E0513 after blocker A).
- Docs: `stdlib/collections.md`, `memory/runtime/destructors.md`,
  `sema/lowering/stdlib-generic-monomorphisation.md`, this plan.
