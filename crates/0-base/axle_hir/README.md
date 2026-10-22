# axle_hir

Resolved, typed, ownership-annotated. What `axle_sema` produces and what
`axle_codegen` consumes — **codegen never sees the AST.**

## Why an HIR and not just the AST

Because the founding contract needs somewhere to write things down. *Sema
decides, codegen transcribes*: a shape decision is taken once, by an analysis
that can see the whole program, and codegen reads the answer instead of
re-deriving it from the tree. A fact with no carrier is a fact that travels in a
side table, and a side table is where sema and codegen come apart.

So every question codegen would otherwise have to ask has an answer on the node:

- **Names resolved** — every identifier is a typed newtype id (`TypeId`,
  `FunctionId`, `LocalId`, `MethodId`, …), never a bare integer or a string.
- **Types resolved** — every expression carries a `HirType`, with no surface
  syntax left to interpret.
- **Ownership classified** — every allocation already names its slot: stack,
  arena, heap, shared.
- **Exception flow explicit** — checked exceptions and catch shapes are
  desugared, so a throw edge is a node and not an inference.
- **Stdlib desugared** — `print`, `abs`, `hash_key`, the bit-count and
  string-byte intrinsics become `HirExprKind` variants, all driven by the one
  spec table in `tables::builtins`.

The consequence codegen feels: dispatch is one exhaustive match per IR concept,
and adding a variant breaks compilation until every lowerer handles it (CONV-003).

## What is here

**The model** — the representation itself. `program/` holds `HirProgram` and the
declarations it owns; `expr/`, `stmt/`, `ty/`, `pattern.rs` and `ops.rs` the node
families; `ids.rs` every newtype id (CONV-016); `naming.rs` the internal name
conventions, so codegen never invents a symbol; `stdlib_metadata/` the codec for
the serialised export blob that crosses from build time to user-compile time.

`suspension.rs` is the one classification the node kinds carry themselves —
`HirExpr::suspension_point` answers whether the expression gives the evaluating
frame up (`await`), hands its callee a frame of its own (`spawn`), is a body none
of which runs here (`async { }`), or none of these, and
`HirStmt::suspension_point` the same for the one statement form that parks
(`synchronized`) — so every consumer of that question reads a total match over
the node's own kind rather than re-deciding which variants suspend. That the two
are total is what makes a newly added parking form a compile error here instead
of a chain that silently starts nowhere.

**The proven facts** — and this is the part that distinguishes the HIR from a
tidier AST:

| module | what it carries |
|---|---|
| `verdict/` | one total enum per decision a sema pass makes, riding on the node it is about, so a consumer holding the node holds the answer |
| `stamp/` | `Stamped<T>` — the same fact plus *which pass proved it, under which rule*. A wrong `Elided` is an unguarded out-of-bounds write, and finding it means answering that question without re-deriving the analysis by hand |
| `decision/` | the journal of what a pass **refused**. An unapplied optimisation otherwise leaves a default behind, and a default is indistinguishable from a pass that never looked |
| `analysis.rs` | the result shapes the analyses park on the program: `PurityInfo`, `TerminationInfo`, `MemoryEffect` |

**The machinery**, re-exported at the crate root: `visitor/` (`HirVisit` /
`HirVisitMut` and their exhaustive walks — both traits name their node kind, not
their mutability, since the `&mut` is already in the signature), `build/` for
construction and id refresh, `query/` for read-only derivations, `tables/` for
the static lookup tables.

## Invariants

- Every `HirExpr` has a resolved `HirType`; every `HirNodeId` is unique within
  its `HirProgram`.
- Allocations are pre-classified, and codegen does not reclassify (CONV-001).
- Each function's exception spec is normalised from its body and signature.
- The id-indexed tables grow only through `push_*`, which mints the id from the
  table length — a direct `.push` could compute its own id and shift a slot every
  consumer has already indexed (CONV-027, held by
  `check_program_tables_pushed_through_one_door.sh`).
- A whole-program fact a pass concludes is published through one named door:
  `set_may_throw_table`, `set_tail_call_sites`, `record_escape_analysis_ran`
  (CONV-040). Readers use the bare field.

The AST is deliberately **not** a dependency: the HIR is self-contained, and the
two spellings it shares with the parser are anchored in `axle_common`.

## See also

- [`.claude/docs/sema/analyses/lowering-stamps.md`](../../../.claude/docs/sema/analyses/lowering-stamps.md) — what is already stamped, before you add a field
- [`.claude/docs/codegen/README.md`](../../../.claude/docs/codegen/README.md) — the consuming side
- [`.claude/docs/memory/runtime/allocator-routing.md`](../../../.claude/docs/memory/runtime/allocator-routing.md) — how a slot class becomes an allocator call
