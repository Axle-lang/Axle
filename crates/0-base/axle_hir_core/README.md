# axle_hir_core — the vocabulary of the HIR

What a program's nodes are typed by and stamped with: the ids, the types, the
operators, the verdicts, the stamps, the builtin tables
and the names. Nothing here names an expression, a statement, a function or a
program.

| | |
|---|---|
| **Layer** | L1 — data / core |
| **Depends on** | `axle_common` (ABI names, `IntKind`, limits), `axle_interval` (the interval a proven range stores) |
| **Depended on by** | `axle_hir` (the tree is built out of it), every sema crate, `axle_codegen_lowering`, `axle_codegen`, the tools; `axle_project` stops here and names no tree |
| **Gates** | `tools/watchdogs/check_layers.sh` (it names no engine of sema and carries no span), `axle_internal_lint` rule `hir-module-direction` (the order of its modules) |
| **Design pages** | `docs/internal/overview/crate-layout.md`, `docs/internal/sema/analyses/lowering-stamps.md` |

## The membership rule

A type belongs here when its definition needs only ids, types and other
vocabulary. It may be *about* a node; it may not *name* one.

| Belongs here | Belongs in `axle_hir` |
|---|---|
| an id (`TypeId`, `LocalId`, `HirNodeId`) | a node or a node's payload (`HirExpr`, `HirCallExpr`) |
| `HirType` and what is asked of a type alone | what is asked of a type *given the program's tables* |
| a total enum a node carries for a decision (`DivGuard`, `HirAllocStrategy`) | the node that carries it |
| `Stamped<T>`, `PassId`, `Reason` | the pass schedule (`axle_sema_passes`) |
| a builtin table keyed by id | a row of a table `HirProgram` owns |

The compiler holds the rule: `axle_hir` depends on this crate, so a `use` that
reached for a node would be a cycle cargo refuses.

The consequence for behaviour is the orphan rule read the right way round. A
method that needs a node is a method of that node, written in `axle_hir`; a
method of a vocabulary type is written here and asks nothing of the tree.

## Modules

The order below is the order `hir-module-direction` holds: a module names only
the rows above its own.

| Tier | Module | Holds |
|---|---|---|
| 1 | `ids` | one newtype per domain, never a bare `u32` |
| 1 | `positions` | where a member stands in its declaration: `FieldIndex`, `VariantIndex`, `TraitMethodIndex`, `TypeParamIndex`; built from a walk by `at`, `first` and `numbered` |
| 1 | `ops` (private, re-exported at the root) | `operators`: `ArithOp`, `CmpOp`, `LogicOp`, `BitOp`, `UnaryOp`, `CastKind`; `update`: `CompoundOp`, `IncDecOp` |
| 1 | `naming` | member keys, visibility, synthetic-local and language names shared across the sema / codegen boundary |
| 2 | `stamp` (private, re-exported at the root) | `Stamped<T>`: a fact, the pass that proved it, the rule it rests on |
| 3 | `ty` | `HirType`, `ArraySize`, `FunctionSig`, and what is asked of a type alone, in folders: `repr/` (dimension, declared layout, alignment, nullable form), `wrappers/` (peeling, elements, indexing, leaves), `memory/` (tier, ownership, reach, aliasing), `numeric/` (conversion, signedness, bounded integers), `classify/`, `hierarchy/` (the bounded walk of a class's base chain and the ordered walk over its supertraits — `walk_chain`, `walk_ordered`) |
| 3 | `cast_between` (private) | the cast a pair of types converts through |
| 4 | `verdict` | the total enums a node carries, in folders by what the verdict is about: `abi/`, `access/`, `arithmetic/`, `class/`, `control/`, `effects/`, `function/`, `memory/` — among them the verdicts the ownership engine answers with and `HirFunction` carries (`Retention`, `ResultAlias`, `UnwindOwner`, `LeakReason`, `DepartureKind`) |
| 4 | `vector` | the lane kinds and shapes of a `Vec<elem, lanes>`, and the builtin operations over them |
| 4 | `tables` | `builtins`, `primitive_methods`, `intrinsics`, `atomics`, `integer_intents`, `builtin_properties`, `vector_math` |

Every name a reader needs is published at the crate root (`axle_hir_core::ids::TypeId`,
`axle_hir_core::ty::HirType`, `axle_hir_core::stamp::Stamped`). `axle_hir` re-exports none
of them: a reader names the crate that defines the thing.

## A verdict has a conservative default

Each verdict enum is total and documents the `Default` a node holds before any
pass has ruled, with the failure that default protects against. A new verdict
states which way its conservative side runs: the answer that costs a check, or
the answer that costs a leak.
