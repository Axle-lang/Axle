---
name: axle-docs-codegen
description: "LLVM codegen (`axle_codegen`) — the 3-pass pipeline, the two HIR dispatchers and their exhaustiveness contract, the state carriers (`ProgramCodegen` / `ModuleCg` / `EmitState`), per-construct lowering (calls, control flow, loops, memory and GEPs, allocation, lifecycle, exceptions polling MVP, concurrency), the LLVM annotation catalogue (function and parameter attributes, metadata, TBAA, fast-math, lifetime intrinsics, divisor strength reduction), type mapping / labels / naming, the runtime interface (`AbiResolver`, `RuntimeCall`, `synchronized`) and binary emission (object emit, codegen units, in-process `lld`, staticlib lookup, `Target`). Load when adding or debugging a lowering, reading emitted IR, or changing an attribute, a metadata node or a label."
---

# Axle — codegen (HIR → LLVM IR → binary)

The other half of the founding contract: **sema decides, codegen transcribes**.
Codegen reads stamped fields; it never re-derives a fact from HIR shape.

## Read first

- @docs/internal/codegen/README.md — the public surface (`Compiler` builder, terminal emitters) and the folder map.
- @docs/internal/codegen/pipeline/overview.md — the three passes over the immutable HIR, and how errors accumulate.
- @docs/internal/codegen/pipeline/state-carriers.md — `ProgramCodegen` / `ModuleCg` / `EmitState`: the two nested carriers, and why.
- @docs/internal/codegen/pipeline/dispatch.md — the two dispatchers as pure match routers that emit no IR.
- @docs/internal/codegen/pipeline/dispatch/contract.md — exhaustiveness, the adding-a-variant checklist, and the addressing unpackers.
- @docs/internal/codegen/pipeline/dispatch/routing.md — the routing tables: which `HirExprKind` / `HirStmtKind` goes where.

## Start from the question

| You ask | Open |
|---|---|
| I add an HIR variant: what must I touch? | @docs/internal/codegen/pipeline/dispatch/contract.md |
| How do I emit an instruction, a branch or a φ safely? | @docs/internal/codegen/pipeline/ir-kernel.md, then @docs/internal/overview/kernels/ir-regions.md |
| Why does the length guard read this length? | @docs/internal/codegen/lowering/memory/length-source.md |
| Where is a field in its struct, and is the child inline? | @docs/internal/codegen/types/field-layout.md |
| How do `is` and trait dispatch know the class? | @docs/internal/codegen/types/rtti-tag.md |
| What runs on `break`, `continue`, `return`? | @docs/internal/codegen/lowering/scope-exit.md |
| Who frees a caught exception, and when does `finally` run? | @docs/internal/codegen/lowering/catch-and-finally.md |
| What runs between a failing call and its `catch`? | @docs/internal/codegen/lowering/unwind-edges.md |
| Which runtime entry does this `spawn` or `Thread` call? | @docs/internal/codegen/lowering/spawn-doors.md |
| Why was this loop not turned into a memset, or not unrolled? | @docs/internal/codegen/lowering/bulk-idioms.md, then @docs/internal/codegen/lowering/loop-metadata.md |
| Where does the inlined stdlib or runtime body come from? | @docs/internal/codegen/pipeline/bitcode-fold.md |
| A Windows link misses a library? | @docs/internal/codegen/binary/system-libs.md |

## Lowering, by construct

- @docs/internal/codegen/lowering/calls.md — how a value crosses a call boundary: argument marshalling, ABI types, call conventions.
- @docs/internal/codegen/lowering/control-flow.md — `if` / `while` / `do-while` / `for` / `match` / `break` / `continue` / `return` statements.
- @docs/internal/codegen/lowering/loops.md — `HirLoopBuilder` keyed on `LoopShape`, idiom recognition, loop metadata.
- @docs/internal/codegen/lowering/memory.md — the entry point for all memory management: strategy dispatch, GEPs, lifecycle.
- @docs/internal/codegen/lowering/memory/allocation.md — how the sema-stamped allocation strategy determines IR emission and the construct-in-place cases.
- @docs/internal/codegen/lowering/memory/addressing.md — field and index GEP emission, and the guards around each.
- @docs/internal/codegen/lowering/memory/lifecycle.md — release, cleanup, ownership transitions, and the sema-synthesised array statements.
- @docs/internal/codegen/lowering/memory/array-layout.md — the array header, the literal fill, and the one element size.
- @docs/internal/codegen/lowering/memory/length-source.md — the three ways a length reaches a bounds guard.
- @docs/internal/codegen/lowering/memory/address-of.md — `&place`, and the payload address of a `Shared<T>`.
- @docs/internal/codegen/lowering/memory/transitions.md — `share`, `unshare` and the `Weak<T>` operations.
- @docs/internal/codegen/lowering/memory/prefetch-hint.md — the gather's cache hint and its run-time size test.
- @docs/internal/codegen/lowering/bulk-idioms.md — `ArrayFill` / `ArrayCopy` / `ArrayMove` as one bulk call.
- @docs/internal/codegen/lowering/loop-metadata.md — `!llvm.loop` from a directive sema stamped.
- @docs/internal/codegen/lowering/scope-exit.md — the edges that leave a scope and the cleanups each runs.
- @docs/internal/codegen/lowering/narrow-checked.md — `narrowChecked<T>(x)`: a cast that is control flow.
- @docs/internal/codegen/lowering/narrow-convert.md — `T::from`, `T::clamp`, `char::from`: neither trap nor wrap.
- @docs/internal/codegen/lowering/exceptions.md — the two transports, `throw`, the post-call check and class registration.
- @docs/internal/codegen/lowering/catch-and-finally.md — the dispatch chain, the caught object, and `finally` on every exit.
- @docs/internal/codegen/lowering/unwind-edges.md — what a failing poll runs before its terminator, and which sites share it.
- @docs/internal/codegen/lowering/concurrency.md — the spawn thunk, and who releases each argument of a launch.
- @docs/internal/codegen/lowering/spawn-doors.md — which runtime entry a launch takes, and what a refused one gives back.
- @docs/internal/codegen/lowering/coroutine-await.md — the coroutine frame of an async call, and the verbs that consume its handle.

## The IR kernel and the folded bitcode

- @docs/internal/codegen/pipeline/ir-kernel.md — `cg.ir()`: the one carrier every lowerer emits through, and its doors.
- @docs/internal/codegen/pipeline/bitcode-fold.md — how a user module receives the stdlib and runtime bodies it calls.

## LLVM annotations

- @docs/internal/codegen/optimization/overview.md — the catalogue of annotations the backend is given, partitioned by kind.
- @docs/internal/codegen/optimization/attrs-fn.md — function attributes: `alwaysinline`, `cold`, `nounwind`, `willreturn`, `memory(...)`.
- @docs/internal/codegen/optimization/attrs-param.md — parameter attributes: `noalias`, `nonnull`, `nocapture`, `readonly`, `writeonly`, `dereferenceable`.
- @docs/internal/codegen/optimization/runtime-attrs.md — the keyed table of pre-defined attributes for each runtime function declaration.
- @docs/internal/codegen/optimization/metadata.md — `!range`, `!invariant.load`, `!nonnull`, `!dereferenceable`, `!noundef`, `!align`, `distinct !{}`, fast-math.
- @docs/internal/codegen/optimization/tbaa.md — which access may carry an alias tag, and which tag it gets.
- @docs/internal/codegen/optimization/tbaa-struct-path.md — the alias tag of a user field.
- @docs/internal/codegen/optimization/branch-weights.md — `!prof` weights and the `!unpredictable` hint.
- @docs/internal/codegen/optimization/lifetime-fn.md — `llvm.lifetime.start` / `.end` around allocas.
- @docs/internal/codegen/optimization/const-div.md — constant divisor strength reduction and division-guard elision.

## Types, names, labels

- @docs/internal/codegen/types/type-mapping.md — the single place `HirType` becomes the kernel's LLVM type.
- @docs/internal/codegen/types/field-layout.md — a field's slot in the struct, and the child stored inside its parent.
- @docs/internal/codegen/types/rtti-tag.md — the hidden `__type_id` word: its place, its width, its three doors.
- @docs/internal/codegen/types/naming.md — `qualify` / `ctor_of` / `dtor_of` / `llvm_name`; names are never hand-mangled.
- @docs/internal/codegen/types/labels.md — `labels/` carries every LLVM label string; no labelled literal lives outside it.

## Runtime interface

- @docs/internal/codegen/runtime-interface/ffi-resolver.md — `AbiResolver`: internal role → concrete FFI symbol.
- @docs/internal/codegen/runtime-interface/runtime-calls.md — the `RuntimeCall` builder, the one entry point for emitting a runtime call.
- @docs/internal/codegen/runtime-interface/synchronized.md — lowering of `synchronized (mutex) { … }`.

## Binary emission

- @docs/internal/codegen/binary/object-emit.md — module → object / assembly / binary through the kernel's `Machine`.
- @docs/internal/codegen/binary/codegen-units.md — one program, several object files: the unit plan and the workers.
- @docs/internal/codegen/binary/linker.md — the linker chosen by **target**, and the in-process `lld` path.
- @docs/internal/codegen/binary/lib-lookup.md — how the precompiled Axle staticlibs are located.
- @docs/internal/codegen/binary/system-libs.md — the import libraries of a Windows link and what a machine without them is told.
- @docs/internal/codegen/binary/target.md — `Target`: the one OS / architecture value of a build, who resolves it and the knobs derived from it.

## Introspection

- @docs/internal/codegen/introspection.md — attributing an emitted value back to the HIR node that produced it.
- @docs/internal/overview/introspection.md — the `axle_mcp` tools built on the decision journal and pass trace.
