---
name: axle-hunt-hir
description: "Bug-hunt map of the shared vocabulary every phase reads — `axle_hir_core` (ids, types, stamps, verdicts, the decision journal, the builtin tables), `axle_hir` (the tree, the program, the serialised stdlib metadata blob, the visitor), `axle_ast`, `axle_common` (ABI symbols, limits, layout, shared language enums), `axle_diagnostics` and `axle_sema_facts` (the ownership/call/cfg/place fact crates). Where ids collide, sentinels lie, a field has two writers, a serialised layout drifts, or a 'conservative' default runs the wrong way. Use when auditing or changing the HIR model or a fact crate."
---

# Hunting in the HIR and its vocabulary

Part of `axle-guide-bug-hunt`. This region is **read by everything**: a hole here is a hole in
every pass, and a *rich* HIR is the cheapest bug prevention there is.

## The region

- `axle_hir_core/src/`: `ids.rs`, `ops/`, `ty/`, `stamp/`, `verdict/`, `vector/`, `decision/` (the journal), `tables/`, `naming/`.
- `axle_hir/src/`: `build/` (node and id construction), `pattern.rs`, `expr/`, `stmt/`, `program/` (tables, model, `push_*` doors, fingerprint), `query/`, `integrity/`, `pretty/`, `suspension.rs`, `visitor/`.
- `axle_hir_exports/src/`: `schema/` (the serialised shapes and the schema version), `codec.rs`, `lookup/`, `defaults.rs`.
- `axle_ast`, `axle_common` (`abi`, `limits`, `layout`, `lang`, `word_access`, …), `axle_diagnostics`.
- `axle_sema_facts/src/{ownership,call,cfg,int,loops,place}`: the fact crates sema consults.

## Read first

- @docs/internal/sema/analyses/lowering-stamps.md — what is stamped, by whom, read by whom.
- @docs/internal/sema/lowering/ast-to-hir-contract.md, @crates/0-base/axle_hir/README.md, @crates/2-sema/axle_sema_facts/README.md.
- @crates/0-base/axle_hir_exports/METADATA_VERSIONS.md — the schema history.

## How a bug is born here

- **Sentinel confusion.** `TypeId(0)` is the "unresolved" sentinel, and so is `HirNodeId(0)` (`HirNodeId::SYNTHETIC`): no minter issues it, every synthesized or hand-built node carries it, and it is never a table key — a recorder asks `names_one_node()`. A memo keyed by a real `HirNodeId` still goes stale when a pass re-materialises the node; key by node identity over a live immutable tree, and clear between rewrites.
- **Id minting from holes.** `f.locals` has holes (a `for`-of induction is bound to a phi and gets a `LocalId` with no `HirLocal`); `max(locals) + 1` can alias a live induction. Mint from the allocator, never from a table length that is not dense.
- **A field with two writers.** A stamp a pass concludes is written through its one named `set_<fact>` (CONV-040); a bare assignment from elsewhere breeds a second opinion. Look for `\.<fact> = ` outside the declaring folder.
- **Append-only tables bypassed.** `HirProgram::{functions, types, globals}` are minted through `push_*`; a direct `.push` shifts nothing but skips the door's invariants.
- **Serialised layout drift.** The stdlib metadata blob is positional bincode: a new serialisable field needs a `CURRENT_SCHEMA_VERSION` bump and a `METADATA_VERSIONS.md` entry, because `#[serde(default)]` cannot save it; `stdlib_metadata()` panics on a bad blob. Check every new field against the canary test in `axle_stdlib`.
- **Defaults that change meaning.** A new field added through `..Default::default()` must default to the *safe* direction; a `Default` that happens to equal a meaningful value (`Zeroed`, `Borrowed`) is a stamp nobody wrote.
- **"Conservative" runs two ways.** A defaulting rule protects against one failure and opens another: `retains_arg`'s `None => true` is safe against double free and **anti-conservative for leaks**. For each default, name both directions in a doc comment.
- **Doc says one thing, the enum another.** `OwnershipKind::Borrowed` is documented as read-only but is **not enforced** (self and class params are written through): never derive `readonly`/`nocapture` from it.
- **Non-exhaustive consumers.** A `_ =>` over `HirExprKind`/`HirStmtKind`/`HirType` hides the next variant; the visitor traits are exhaustive on purpose.

## Census

- `Grep` `HirNodeId::new\(0\)|NodeIdAllocator::new\(0\)` and any `HashMap<HirNodeId`/`HashSet<HirNodeId`.
- `Grep` `locals.len\(\)|max\(.*locals` — id minting from table shape.
- `Grep` `pub [a-z_]+: ` on stamped structs and compare against the `set_` doors.
- `Grep` `#\[serde\(default` on blob types; `Grep` `bincode`.
- `Grep` `Default::default\(\)` where a safe direction is not obvious.

## Tests to grow

Round-trip (serialise → deserialise) of **every** HIR type that reaches the blob; property tests that an id minted after a rewrite is unique; a visitor test that fails to compile when a variant is added; `fuzz_hir_meta_roundtrip` in `axle_fuzz`; per-fact tests that the setter is the only door.

## Reports

`.claude/audit/hir/HIR_<subfolder>_<subject>_<date>.md` (`expr`, `stmt`, `ty`, `program`, `stamp`, `verdict`, `exports`), `…/HIR_FACTS_<subfolder>_…`, `…/COMMON_<module>_…`.
