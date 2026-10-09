# Trait dispatch — global vtable arrays

> **BLOCKED — on a stable cross-unit RTTI identity.** Trait dispatch is a
> per-call-site `switch` over the receiver's `__type_id`
> (`hir_codegen/expr/trait_dispatch.rs`), and the table it switches on is
> `HirProgram::trait_dispatch_rows`, an in-RAM `HashMap` — no vtable global
> is emitted. Replacing the switch with a tag-indexed vtable array requires
> the tag to mean the same thing in every compilation unit, and it does not:
> `TypeId` is a dense index minted per unit, which is
> [`.claude/roadmap/bugs.md`](../../roadmap/bugs.md) §21.12. That bug's fix
> touches `stamp_type_id`, `trait_dispatch_rows`, `trait_impl_closure`,
> `subclass_closure`, `rtti_layout`, `instanceof` and the codegen switch —
> the same surface as this plan. **Design the two together, or not at all.**

## Current state

- A trait lowers to `HirTypeDef::Trait`; a trait-typed receiver is a **thin
  `ptr`**, no fat pointer. `dyn Trait` is a clarity marker over the same
  RTTI path (`AxleType::Named { is_dyn }`, `axle_ast/src/types.rs`).
- Dispatch: `hir_codegen/expr/trait_dispatch.rs` loads the i32 `__type_id`
  at offset 0 through `cg.ir().load(…)` and `cg.ir().switch(tag, default,
  &cases)`, each case calling a concrete `FunctionId` from
  `HirProgram::trait_dispatch_rows[(trait, class)][method_index]`
  (filled by `hir_analyses::trait_dispatch_rows`). The default arm aborts
  through `axle_panic_msg` rather than emitting LLVM `unreachable`.
- E0609 (`hir_checks::trait_conformance`) forbids a throwable class from
  implementing a trait, so every implementer's tag *is* the leading header
  word at offset 0.
- A header-less receiver — a primitive, a `struct`, an `enum` — reaches a
  trait-typed slot through a **synthesised box class** carrying the RTTI
  header (`hir_analyses::trait_box_synth`, `HirProgram::trait_box_rows`,
  `hir_builder/expr/dispatch/calls/trait_box/`), with one unbox shim per
  contract method.

## What a global vtable buys

Replace the per-call-site `switch` with, per `(trait, class)`, a constant
global `[fn-ptr × M]`, plus optionally a per-trait tag-indexed
`[vtable-ptr × maxTypeId]` so the call site becomes
`gep tag → load vtable → gep method → indirect call`. The representation
stays a thin pointer; the dispatch result is identical.

The gain is on the call-site side: one switch per call site, per trait,
over every implementer, is emitted today — the cost grows with
implementers × call sites, where a table is implementers + one indirect
call.

## Why it is blocked

The tag-indexed table is a map from `__type_id` to a vtable, so it is only
correct if a `__type_id` denotes the same class everywhere the table is
read. It does not: `stamp_type_id`
(`hir_codegen/alloc/heap.rs`) writes the most-derived `TypeId.0` at the
`new` site, and `TypeId` is minted in registration order by
`HirProgram::push_type` **within one compilation** — while the stdlib
compiles each `.axle` module to its own bitcode blob. An object built in
one blob and dispatched in another already fails today ("receiver
`__type_id` matched no implementor"). A vtable array indexed by that value
turns the same drift from an abort into a wrong-function indirect call.

The per-call-site switch is not immune either — §21.12 *is* that bug — but
it fails loudly on the default arm. A table lookup does not.

**Precondition**: a cross-unit-stable RTTI identity (an id keyed by name,
as the exception registry already does, or a reserved id space distinct
from `TypeId`). Landing that is §21.12's work; this plan is what becomes
buildable on top of it.

## Commit sequence, once unblocked

### Commit A — emit the per-`(trait, class)` vtable globals
- New `hir_codegen/vtables.rs`: one constant global `[fn-ptr × M]` per
  `(trait, class)` row of `trait_dispatch_rows`, in contract-method order.
- Keep the `switch` dispatch as it is; the globals are unused. This isolates
  "the table is emitted and its contents are right" from "the call site
  reads it".
- The globals are **constant** fn-ptr arrays with no runtime initialiser, so
  `check_hash_seed_before_use.sh`'s no-pre-main-static-initialiser rule
  holds. Keep them constant.
- Every function placed in a vtable is address-taken other than as a direct
  callee, so it must be in `HirProgram::address_taken` (stamped by
  `hir_analyses::address_taken`) — otherwise the calling-convention policy
  stamps it `fastcc` on its definition while the indirect call site assumes
  `ccc`, which is UB. `trait_dispatch_rows` membership already implies it;
  confirm the new globals add no row the set does not cover.

### Commit B — tag-indexed dispatch at the call site
- Per trait, a `[vtable-ptr × maxTag]` array; the call site does
  `gep tag → load vtable → gep method → indirect call`.
- A tag outside the array, or a null vtable slot, takes the same
  `axle_panic_msg` abort the switch's default arm takes today — the drift
  must stay loud.
- Verify: `tests/samples/compile_pass/generics/dyn_trait_dispatch.axle`,
  `dyn_trait_array_dispatch.axle`, `dyn_trait_array_class_only.axle`,
  `oop/trait_is_narrowing.axle` and the stdlib trait params
  (io / collections / concurrent) all stay green and keep their exit codes.
  `crates/6-tools/axle_cli/tests/integration/trait_dispatch_poll_ir.rs` is
  the IR-text guard on this path.

## Not part of this plan

- **A `dyn` fat pointer.** The problem it was for — dispatching on a
  receiver with no RTTI header — is solved by `trait_box_synth`: a
  primitive / `struct` / `enum` is boxed into a synthesised class carrying
  the header, and a heterogeneous `dyn Draw[]` mixing all three runs
  (`tests/samples/compile_pass/generics/dyn_trait_array_dispatch.axle`).
  What remains of the owned-trait representation — single-free of an
  escaping box, `String` boxing — is ledger work, not vtable work.
- **`impl Self` lowering and static dispatch.** Both are in the tree:
  `HirProgram::impl_self_methods` (`axle_hir/src/program/dispatch_tables.rs`),
  reserved in `hir_builder/passes/preregister_ids.rs::on_trait`, lowered by
  `hir_builder/type_def/trait_def.rs::lower_impl_self_bodies` (restricted to
  single-method traits), and resolved to `HirCallTarget::Function` by
  `hir_builder/expr/dispatch/calls/trait_fallback.rs::try_impl_self_method`.
- **`Hashable` / `Comparable` stdlib bounds.** Tracked in
  [`.claude/roadmap/features.md`](../../roadmap/features.md) §3.2 (`hashCode(t: T)`
  generic). Hashing is a codegen builtin today
  (`hir_codegen/builtins/hash.rs::lower_hash_key`); replacing it with a
  dispatched `hashCode` needs no vtable change — `impl Self` static dispatch
  already handles a monomorphised concrete key.
