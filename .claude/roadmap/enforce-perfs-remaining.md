# `enforce-perfs` — closed out

Handover for the branch. Gate green at the last run: `cargo test --workspace`
**128 suites, 0 failed**, `cargo test -p axle_cli --test integration`
**76/76**, `clippy` clean, every `tools/watchdogs/check_*.sh`,
`test_watchdogs.sh` **9/9**, `cargo fmt`.

**Every item this file tracked is settled.** Four were fixed, two were closed by
a measurement that said not to build them, and the `string[]` element question was
closed by *answering* it — it leaked, so it became a defect of its own, and that
one is now fixed.

Closing it uncovered three further defects, and only one of the three could be
fixed. `&GLOBAL` turned out not to be a defect at all (my filing was wrong).
`put` / `add` discarding an owned key **remains open**, and not for want of
effort: two fixes were written, measured, and both produced a use-after-free. The
section below records what each actually was, because investigation changed the
answer for all three.

The branch's premise, which held all the way through: **the quality of the module
Axle hands to LLVM**, not the final binary. *"LLVM folds it at `-O3`"* was never a
defence. Measure with `--emit=llvm-raw`; the usual contract is an asymmetry — the
raw module shrinks, the `-O3` module is unchanged modulo SSA renumbering.

---

## What closed, and what proves it

| Item | Outcome | Guard |
|---|---|---|
| **S** + **T** — index through a `ptr<T>` | Fixed. One root cause: `peel_indexable` refused `Ptr(Some(T))` while `peel_pointer` accepted it, so sema typed `buf[i]` as `Unit`. Uncovered a second, unlisted half: the pointer *load* was gated on `is_pointer_like`, which a raw pointer fails by design. New predicate `slot_holds_buffer_pointer` names the storage fact. | `unsafe/ptr_index_read.axle` (244 vs 7 without the fix), `ptr_index_write_through_param.axle`, `ptr_index_read_outside_unsafe.axle`, `ptr_index_ir.rs` |
| **`bytes.axle` migration** | Done. `putByte` / `getByte` / `putStr` / `putStrLen` / `putUtf8` / `utf8Valid` take `ptr<i8>`. Measured: `csv` 21 → 2 `inttoptr`, `escape` 27 → 10. | the run corpus (17 samples went red mid-migration and caught the `&buffer[offset]` trap) |
| **G** — `llvm.assume` with no consumer | Done, as a sema stamp. 97 → 67 assume calls over the 41 bench programs. **3a does not exist in the tree**: the `2147483646` bounds the ledger called vacuous are on `i64` operands, where they are real facts. | `optimize/assume_only_where_a_guard_reads_it.axle`, `assume_utility_ir.rs`, 5 unit tests |
| **M** — the doubled widening | Closed as **deliberate**. Hoisting it breaks accessor recognition two ways: `fault_summary` reads the guard off the *leading* statement, and `non_fault_return` refuses a happy path mentioning a local because that subtree is spliced into the caller. One `sext` against the whole interprocedural fault elision. | `interproc_fault_ir.rs` (it caught the edit); rationale in `arraylist.axle` |
| **`&arr[i]` = the address of a copy** 🔴 | Fixed. The bug this branch *found*, and the only place the compiler was wrong. `addr_of` knew `Local` and `Param`; every projection fell into the spill-a-temporary fallback. They now go through the write path's own resolvers, so `&p` and a store to `p` name one location by construction. The stdlib workaround is gone: `putStr` / `putStrLen` write to `&buffer[offset]`, which removes the whole integer round trip (14 `inttoptr` + 8 `ptrtoint` → 0). | `unsafe/addr_of_index_is_the_element.axle`, `unsafe/addr_of_field_is_the_field.axle` (both exit 1 without the fix), and the run corpus through the reverted `bytes.axle` bridges |
| **Benchmark honesty** — `hashmap_string` | Fixed, and the gap was not the hasher: `HashMap<String, i64>::insert` takes an owned key, so the Rust reference cloned per insert while Axle passed the pooled handle. Split into `hashmap_string` (both borrow — the table and the hash, axle 89.9 ms vs rust 113.2 ms at `-O2` on this host) and `hashmap_string_owned` (both own — 268.9 ms / 60.0 MiB vs 290.0 ms / 91.7 MiB). The real gap is ~1.26x, not the published 2.4x. | the manifest blurbs + `axle bench --compare rust`; the weekly bench workflow re-measures both on fixed hardware |
| **Loose thread 4** — multiplicative induction | Built. `while (cap < need) { cap = cap * 2 }` is bounded by how many times the entry value doubles inside its own type, with positivity proven from the `if (cap < 16) { cap = 16; }` floor (both paths leave `cap >= 16`; the negated test is the proof, so an `else` arm disqualifies). Back-edge weight 1024 → 58. | `mul_induction_ir.rs` (bounded + control halves), 10 unit tests, 2 run samples |
| **Cross-target data layout** | Fixed as the infra half of item **U**. `new_with_opts` pinned the *host* triple before emitting IR, so `--target aarch64-…` produced an x86 layout (`f80:128`) under an AArch64 triple, with instructions built to match. `CodegenOptions::target` now reaches the pin. | `with_target_sets_matching_data_layout_not_the_host_one` (the sibling triple-only test stayed green throughout — which is why it never caught this) |
| **U** — AES-NI keyed hash | **Closed by decision, written down.** SipHash-1-3 ships: analysed, at parity with Rust's default, costing +17% to +27% on hash-dominated workloads. The aHash family has **no proof** — its author states DoS resistance by construction — and trading an analysed primitive for a fast plausible one is a choice that must read as a choice, since the hasher this one replaced claimed a property it had never argued. The route, both of its real constraints, and the verification bar live in `builtins/hash.rs`'s module doc. No cpuid probe was added: a mechanism with no consumer is exactly the defect item **G** closed. | the decision record itself |
| **Loose thread 5** — single-use pure-`let` forwarding | **Closed by measurement, not built.** It would make `peephole::narrow`'s chained-truncation fold fire, and that fold shows a **zero delta**: `hashmap.axle`'s `let h2Bits = …; let h2 = …` are two separate statements in the final HIR and `const_fold::propagate_let` forwards only constant initialisers. A new pass carrying its own soundness story (evaluation order, effect counts) for a measured-zero gain is what this branch's doctrine refuses. Reopen only with a consumer whose gain is measured first. | — |
| **`put` / `add` discard an owned key** 🔴 | **Still open — not fixable in the callee.** 17.3 MB of RSS for 500 000 overwrites on a container holding one entry. Two fixes written and reverted (store-to-trigger-the-reclaim; a `__release(x)` builtin): both close the leak and both use-after-free when the caller's key came from an array slot, because `container_move = Consumes` consumes a *binding* and an array slot is not one. Full analysis and the three routes that would actually close it in `remaining.md` §A.0.-2. | `collections/hashmap_string_key_overwrite_keeps_one_entry.axle` pins the half that holds either way (one live entry, intact) |
| **A local `string[]` leaked its payloads** 🔴 | Fixed. 4.8 MB of RSS at 100 × 1 000 strings and 157.9 MB at 5 000 × 1 000 (at `-O0`) → ~1.8 MB, flat. The scalar owned-string disqualifier turned out to *be* the position-sensitive walk this needed, so the array half reuses it under four conditions. | `owned_string_elems_ir.rs` (both directions, on the HIR) + `memory/string_array_{local_elements_freed,moved_into_map_not_freed}.axle` + the run corpus |
| **Loose threads 1–3** | Fixed earlier on the branch: `bounds_redundancy` no longer blacks out a whole function on `break`/`continue`; `affine_of` stability is encoded as rule 6 (measured redundant with `nonneg_locals`, kept so the coverage argument does not rest on another set's incidental definition); `realloc_idiom_ir`'s third case added. | `test_scan_does_not_bail_on_break_or_continue`, `bounds_redundancy_rebound_index.axle`, `realloc_idiom_folds_the_publish_a_temp_spelling` |

---

## The three defects this branch uncovered — all closed

They were filed with their measurements rather than fixed, and then fixed in the
follow-up. Investigation changed the answer for all three, which is the reason to
record what each turned out to be:

- **`remaining.md` §A.0.-3** 🔴 — the elements of a local `string[]` were never
  freed (4.8 MB of RSS at 100 × 1 000 strings against 157.9 MB at 5 000 × 1 000,
  at `-O0`; now ~1.8 MB, flat). The position-sensitive walk the entry called "all
  the work remaining" **already existed** as `ffi_string_ownership`'s scalar
  disqualifier, so the array half reuses it rather than reinventing it. Four
  conditions gate the upgrade; leaving out the one about an element bound to a
  `string` local crashed seven run samples, because that is how a container's
  rehash launders its payloads before moving them.
- **`remaining.md` §A.0.-2** 🔴 — **still open.** `put` / `add` discard the key
  they took ownership of (17.3 MB of RSS for 500 000 overwrites against 1.8 MB for
  1 000). The entry's original diagnosis was wrong (it said no release primitive
  could exist; `ReclaimSlot` and its place-agnostic codegen already did), but the
  fix that followed from correcting it was wrong too: releasing the key
  use-after-frees whenever the caller's source was an array slot the transfer
  never touched. Both attempts are recorded in the entry, with the reproduction
  and the three routes that would actually close it — the cheapest being a
  refcount in the string header, which already exists as a length + static-tag
  word.
- **`remaining.md` §A.0.-1, remainder** 🟡 — **not a defect, and the note was
  mine.** `&GLOBAL` was filed as yielding the address of a copy, needing an
  `HirLValue::Global` variant. That was inferred from the variant's absence
  without checking what a global is: `HirGlobal { init: HirConstValue }` is a
  compile-time constant materialised inline at each use, with no module-level
  storage, so there is no address to hand out and the temporary is the only thing
  `&GLOBAL` can mean — exactly as for `&42`. Retracted in the ledger.

---

## The one lesson worth carrying forward

Six separate defects on this branch — the hash seed, `realloc_idiom`,
`bounds_dom`, `mul_induction`, the element reclaim, and `release_lowering` —
failed for the **same underlying reason**: a mechanism that never saw the real
case.

- `uses_hash_key` had one writer, on a path no real program takes.
- `realloc_idiom` returned before the only body that mattered.
- `bounds_dom` reseeded an empty set at every statement, so nothing crossed one.
- `mul_induction` read the loop body's `stmts`, but lowering parks a block's last
  expression in `result` — so every real doubling loop arrived as an *empty*
  statement list. Its hand-built unit tests all passed.
- The per-slot element reclaim's own comment claimed it closed "the put-overwrite
  leak". It did nothing of the kind: it attaches to an element *store*, and
  `put`'s overwrite path had none.
- `release_lowering` classified a template's `TypeParam` argument as "nothing to
  release", `dce` deleted the resulting bare expression, and since instances are
  **cloned from the template** every instantiated `put` arrived with no release —
  the leak measuring exactly as it had before the primitive existed. Its unit
  tests passed; the RSS number did not.

In all four the published diagnosis blamed something else, and in all four the
measurement settled it. **When a pass "does not fire", check that it runs on the
input at all before debating its predicates.**

Corollary, paid for three times now: I stated the `string[]` leak wrongly twice
from reading alone. The third statement came from an RSS number and was right.
The `put` leak and the cross-target layout came from numbers first and needed no
correction. **Prefer the number.**

---

## Traps worth knowing before touching any of this

- **Rebuild `-p axle_cli`, not just `-p axle_stdlib`.** The CLI embeds the
  stdlib bitcode at build time; a stdlib-only rebuild measures the old stdlib.
- **A schema bump needs both.** `HirLoopMeta::trip_count` moved the metadata
  schema to 24, pinned in `crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs`.
- **`--emit=llvm-raw` writes `<stem>.raw.ll`; `--emit=llvm` writes `<stem>.ll`.**
  Two files, so they do not overwrite each other.
- **Normalise SSA renumbering before diffing two `-O3` modules.** Removing one
  instruction shifts LLVM's anonymous-name counter through the whole module.
  Digits inside `%…` tokens, inside quoted `%"…"` names, and inside block labels
  at their definition site all have to be blanked; anything surviving that is a
  real structural difference.
- **A leak measurement belongs at `-O0`.** At `-O3` LLVM deletes a dead
  allocation outright and the difference disappears.
- **A block's last expression is in `result`, not `stmts`.** Any recogniser that
  matches a single-statement body must read both, or it answers "no" on every
  real program while its unit tests pass.
- **A template body decides for every instance cloned from it.** A pass that
  answers a type question on a `TypeParam` bakes that answer into every clone.
  Leave the un-substituted node alone and let each instance be classified on its
  own type — and never leave it as something `dce` can delete, or the information
  is gone with no diagnostic.
- **An element reclaim attaches to a store.** A path that returns without storing
  gets no reclaim, however owned its argument was. `__release(x)` is the spelling
  for "give this up" that does not depend on there being a store, and it is
  confined to the stdlib because releasing a value the scope does not own is a
  double free.
- **Bench numbers are machine-bound.** This host runs ~1.35x faster than the CI
  reference at an identical axle/rust ratio, so hand-writing a local number into
  `benchmarks.json` mixes two machines in one table. The weekly `bench.yml`
  workflow re-measures the whole corpus and globs `tests/bench`, so a new
  program only needs to exist.
