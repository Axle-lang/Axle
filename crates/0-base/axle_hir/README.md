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
  spec table in `axle_hir_core::tables::builtins`.

The consequence codegen feels: dispatch is one exhaustive match per IR concept,
and adding a variant breaks compilation until every lowerer handles it (CONV-003).

## What is here

**The model** — the representation itself. `program/` holds `HirProgram` and the
declarations it owns; `expr/`, `stmt/` and `pattern.rs` the node families.
The blob a precompiled library exports is one crate up, in `axle_hir_exports`.

What a node is made of is one crate down, in `axle_hir_core`: the newtype ids
(CONV-016), `HirType`, the operators, and the internal name conventions that
keep codegen from inventing a symbol. This crate re-exports none of it.

`suspension.rs` is the one classification the node kinds carry themselves —
`HirExpr::suspension_point` answers whether the expression gives the evaluating
frame up (`await`), hands its callee a frame of its own (`spawn`), or neither, and
`HirStmt::suspension_point` the same for the one statement form that parks
(`synchronized`). `HirExpr::holds_an_await` and `awaits_in_a_branch` ask it of a
whole subtree, so every consumer of that question reads a total match over
the node's own kind rather than re-deciding which variants suspend. That the two
are total is what makes a newly added parking form a compile error here instead
of a chain that silently starts nowhere.

**The proven facts** — and this is the part that distinguishes the HIR from a
tidier AST. Their vocabulary is defined in `axle_hir_core`; this crate is where
they ride on a node:

| `axle_hir_core` module | what it carries |
|---|---|
| `verdict/` | one total enum per decision a sema pass makes, riding on the node it is about, so a consumer holding the node holds the answer |
| `stamp/` | `Stamped<T>` — the same fact plus *which pass proved it, under which rule*. A wrong `Elided` is an unguarded out-of-bounds write, and finding it means answering that question without re-deriving the analysis by hand |
| `decision/` | the journal of what a pass **refused**. An unapplied optimisation otherwise leaves a default behind, and a default is indistinguishable from a pass that never looked |
| `verdict/effects/` | with the write summary, the result shapes the analyses park on the program: `PurityInfo`, `TerminationInfo`, `MemoryEffect` |

**The machinery**: `visitor/` (`HirVisit` /
`HirVisitMut` and their exhaustive walks — both traits name their node kind, not
their mutability, since the `&mut` is already in the signature), `build/` for
construction and id refresh, `query/` for read-only derivations. The static
lookup tables are `axle_hir_core::tables`.

**Questions about a subtree are asked of the node, once.** A pass that needs to
know what a body writes, reads or touches calls the method, never a private
visitor of its own:

| Question | Door |
|---|---|
| which locals / params a subtree reassigns or takes the address of | `HirBlock::binding_writes`, `HirStmt::binding_writes`, `HirExpr::binding_writes`; asked of one binding with `BindingWrites::contains` |
| which locals / params an expression reads, captures included | `HirExpr::binding_reads`, `HirExpr::local_reads` |
| which locals a block assigns directly | `HirBlock::local_writes` |
| whether any node of a subtree answers a question the caller states, stopping at the first yes and skipping a subtree that cannot hold it | `any_expr`, `any_stmt` and `any_node` on `HirBlock`, `HirStmt` and `HirExpr`, each taking a closure that answers `Probe::{Found, Skip, Descend}` (`query/flow/search.rs`); the fixed questions are `HirExpr::contains_call`, `HirExpr::contains_read_of`, `HirExpr::contains_self_read`, `block_contains_arena_alloc` |
| which field slots a block stores into or addresses | `HirBlock::field_slot_writes` |
| the name of a place: its root and the chain of fields read from there | `Place::read_by`, `Place::read_through` |
| what a block can do to a value read from memory | `HirBlock::memory_effects`, with `HirExpr::reads_an_element` |
| the local or parameter an expression names | `Binding::named_by` |
| the local or parameter a store replaces, a closure captures | `Binding::stored_by`, `Binding::captured_from` |
| whether an expression, or a literal, is the all-zero bit pattern | `HirExpr::is_all_zero_bits`, `LiteralRef::is_all_zero_bits` |
| the user type an expression names (struct literal, allocation, scoped path, cast or type-check target, constructor call) | `HirExpr::named_type_id` (`query/places/named_type.rs`), over `HirType::peel_class_id_through_future` (`axle_hir_core`, `ty/wrappers/peel.rs`) |
| a function's declaration-plus-body byte range, and the user function around an offset | `HirFunction::extent`, `HirProgram::user_function_at` (`query/lookup/function_extent.rs`); a method's class-wide span is replaced by its body block, so two methods of one class do not tie |

**The guards a program keeps are asked of the program.** Every program-wide inventory
of the guards over the bodies codegen emits rides one walk, `HirProgram::walk_emitted_bodies`
(`query/inventory/emitted_bodies.rs`), which hands each node to a `BodyInventory` with a
`BodyPosition` (the function and the loops around the node) and skips template
bodies. The block-level queries above (`binding_writes`, `field_slot_writes`,
`memory_effects`) answer for one block and do not ride it. Each guard kind answers
from the stamp that decides it:

| Question | Door |
|---|---|
| every indexed access and whether sema left its guard | `HirProgram::indexed_accesses`, `IndexedAccess::keeps_its_guard` |
| every guard outside an indexed access | `HirProgram::guard_sites` |
| a `realloc` standing for a growth copy that still checks both buffers | `HirNewArray::guards_its_growth_copy` |
| a word-access builtin that still checks its buffer | `HirCallTarget::is_checked_word_access` |
| the access groups a loop checks once before it runs | `HirLoop::bounds_prechecks` |

## The modules read downward

Every top-level module has a layer, and a module reads its own layer and the
ones under it. The compiler does not hold this inside one crate, so
`axle_internal_lint`'s `hir-module-direction` does. Everything under the tree
is `axle_hir_core`, which has a table of its own, and there cargo holds the
direction: the vocabulary cannot name a node.

```
┌───────────────────────────────────────────────────────────────────┐
│ build · query · pretty · integrity · suspension                   │  reads or rebuilds a finished program
├───────────────────────────────────────────────────────────────────┤
│ visitor                                                           │  the walk over the tree and the program
├───────────────────────────────────────────────────────────────────┤
│ program                                                           │  the program model
├───────────────────────────────────────────────────────────────────┤
│ expr · stmt · pattern                                             │  the tree
└─────────────────────────────────┬─────────────────────────────────┘
                                  ▼
┌───────────────────────────────────────────────────────────────────┐
│ axle_hir_core                                                     │
├───────────────────────────────────────────────────────────────────┤
│ verdict · vector · tables · decision                              │  what a node carries
├───────────────────────────────────────────────────────────────────┤
│ ty · cast_between                                                 │  the type language
├───────────────────────────────────────────────────────────────────┤
│ stamp                                                             │  the pass and rule behind a fact
├───────────────────────────────────────────────────────────────────┤
│ ids · positions · ops · naming                                    │  identities, positions, operators, shared names
└───────────────────────────────────────────────────────────────────┘
```

Three consequences decide where a new item goes:

- **A stored enum that two layers name is vocabulary.** It lives in
  `axle_hir_core`, under the lowest of them, whichever node carries it: in
  `verdict/` when the tree and
  the program model both hold it, in `ty/` when the type language answers in
  it (`ScalarSignedness`, `ProvenAlign`), in `naming/` when it says who may
  name a declaration (`Visibility`).
- **A question is a method of the type that owns the answer, written in that
  type's layer.** What an expression says about its own storage is asked of
  `HirExpr` from `expr/`, not from `ty/`; what the type table says is asked of
  the program from `program/`.

- **A method that walks goes above the walk.** `visitor` sits over the tree
  and the program, so a question answered by a traversal is written in
  `query/` when it is asked of a node, and in `integrity/` when it reads the
  whole program (the fingerprint, the invariants, the node-id census).

The rule lists no exception: a climb fails the lint.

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
  `set_address_taken`, `record_escape_analysis_ran`
  (CONV-040). Readers use the bare field.

The AST is deliberately **not** a dependency: the HIR is self-contained, and the
two spellings it shares with the parser are anchored in `axle_common`.

## See also

- [`docs/internal/sema/analyses/lowering-stamps.md`](/docs/internal/sema/analyses/lowering-stamps.md) — what is already stamped, before you add a field
- [`docs/internal/codegen/README.md`](/docs/internal/codegen/README.md) — the consuming side
- [`docs/internal/memory/runtime/allocator-routing.md`](/docs/internal/memory/runtime/allocator-routing.md) — how a slot class becomes an allocator call
