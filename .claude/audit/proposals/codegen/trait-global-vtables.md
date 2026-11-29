# Trait dispatch — global vtable arrays

> Last review: 2026-11-29

> **VIABLE, modest gain.** Trait dispatch is a `switch` over the receiver's
> `__type_id`, and the table it switches on is `HirProgram::trait_dispatch_rows`,
> an in-RAM `HashMap` — no vtable global is emitted. The tag is a name-keyed
> FNV-1a hash (`abi::rtti::tag_for_name`), stable across compilation units, and
> the switch is emitted **once per `(trait, method)`** in a synthesised
> dispatcher, not per call site. What remains is the swap of that switch for a
> table; the tag being a sparse 32-bit hash rules out a dense tag-indexed
> array.

## Current state

- A trait lowers to `HirTypeDef::Trait`; a trait-typed receiver is a **thin
  `ptr`**, no fat pointer. `dyn Trait` is a clarity marker over the same
  RTTI path. The `dyn` keyword is retired: the parser refuses it
  (`crates/1-frontend/axle_parser/src/types.rs`, `parse_base_type`).
- Dispatch: `hir_codegen/expr/trait_dispatch.rs` loads the `__type_id`
  at offset 0 through `cg.ir().load(…)` and `cg.ir().switch(tag, default,
  &cases)`, keyed by `abi::rtti::tag_for_name` of each implementer's qualified
  name; each case calls a concrete `FunctionId` from
  `HirProgram::trait_dispatch_rows[(trait, class)][method_index]`
  (filled by `hir_analyses::trait_dispatch_rows`). The default arm aborts
  through `axle_panic_msg` rather than emitting LLVM `unreachable`.
- E0609 (`hir_checks::traits::trait_conformance`) forbids a throwable class from
  implementing a trait, so every implementer's tag *is* the leading header
  word at offset 0.
- A header-less receiver — a primitive, a `struct`, an `enum` — reaches a
  trait-typed slot through a **synthesised box class** carrying the RTTI
  header (`hir_analyses::trait_box_synth`, `HirProgram::trait_box_rows`,
  `hir_builder/expr/dispatch/calls/traits/trait_box/`), with one unbox shim per
  contract method.

## What a global vtable buys

Replace the `switch` with, per `(trait, class)`, a constant global
`[fn-ptr × M]`, reached from the receiver without comparing against every
implementer. The representation stays a thin pointer; the dispatch result is
identical.

The gain is bounded: the switch is already emitted once per
`(trait, method)`, so the cost grows with implementers × methods, not with call
sites. A table pays only where the implementer count of one trait is large.

## Why a tag-indexed array does not apply

The tag is `tag_for_name`, a 32-bit hash with no dense range, so
`[vtable-ptr × maxTag]` has no `maxTag` to size it. A table keyed by the tag
needs either a probe (hash → slot, with the collision refusal the emitting side
already enforces), or a vtable pointer stored in the object header, which is an
ABI change to every polymorphic class. Decide between them before Commit B.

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

### Commit B — table dispatch in the per-`(trait, method)` dispatcher
- The synthesised dispatcher resolves the vtable by the keying chosen above and
  does `gep method → indirect call`.
- A tag that matches nothing, or a null vtable slot, takes the same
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
  the header, and a heterogeneous `Draw[]` mixing all three runs
  (`tests/samples/compile_pass/generics/dyn_trait_array_dispatch.axle`).
  What remains of the owned-trait representation — single-free of an
  escaping box, `String` boxing — is ledger work, not vtable work.
- **The home implementation of a trait for a value type and static dispatch.**
  Both are in the tree: an `impl Type : Trait { method => body }` block is
  reserved in `hir_builder/passes/preregister_ids.rs::on_trait`, lowered to free
  functions by `hir_builder/type_def/trait_impl.rs` into `HirProgram::impl_methods`,
  and resolved to `HirCallTarget::Function` by
  `hir_builder/expr/dispatch/calls/traits/trait_fallback.rs::try_impl_method`.
- **`Hashable` / `Comparable` stdlib bounds.** Tracked in
  [`.claude/roadmap/features.md`](../../../roadmap/features.md) §3.2 (`hashCode(t: T)`
  generic). Hashing is a codegen builtin today
  (`hir_codegen/builtins/hash.rs::lower_hash_key`); replacing it with a
  dispatched `hashCode` needs no vtable change — an `impl Type : Trait` block's
  static dispatch already handles a monomorphised concrete key.
