---
name: axle-docs-codegen
description: "LLVM codegen (`axle_codegen`) — the 3-pass pipeline, the two HIR dispatchers and their exhaustiveness contract, the state carriers (`ProgramCodegen` / `ModuleCg` / `EmitState`), per-construct lowering (calls, control flow, loops, memory and GEPs, allocation, lifecycle, exceptions polling MVP, concurrency), the LLVM annotation catalogue (function and parameter attributes, metadata, TBAA, fast-math, lifetime intrinsics, divisor strength reduction), type mapping / labels / naming, the runtime interface (`AbiResolver`, `RuntimeCall`, `synchronized`) and binary emission (object emit, codegen units, in-process `lld`, staticlib lookup, `TargetSpec`). Load when adding or debugging a lowering, reading emitted IR, or changing an attribute, a metadata node or a label."
---

# Axle — codegen (HIR → LLVM IR → binary)

The other half of the founding contract: **sema decides, codegen transcribes**.
Codegen reads stamped fields; it never re-derives a fact from HIR shape.

## Read first

- @.claude/docs/codegen/README.md — the public surface (`Compiler` builder, terminal emitters) and the folder map.
- @.claude/docs/codegen/pipeline/overview.md — the three passes over the immutable HIR, and how errors accumulate.
- @.claude/docs/codegen/pipeline/state-carriers.md — `ProgramCodegen` / `ModuleCg` / `EmitState`: the two nested carriers, and why.
- @.claude/docs/codegen/pipeline/dispatch.md — the two dispatchers as pure match routers that emit no IR.
- @.claude/docs/codegen/pipeline/dispatch/contract.md — exhaustiveness, the adding-a-variant checklist, and the addressing unpackers.
- @.claude/docs/codegen/pipeline/dispatch/routing.md — the routing tables: which `HirExprKind` / `HirStmtKind` goes where.

## Lowering, by construct

- @.claude/docs/codegen/lowering/calls.md — how a value crosses a call boundary: argument marshalling, ABI types, call conventions.
- @.claude/docs/codegen/lowering/control-flow.md — `if` / `while` / `do-while` / `for` / `match` / `break` / `continue` / `return` statements.
- @.claude/docs/codegen/lowering/loops.md — `HirLoopBuilder` keyed on `LoopShape`, idiom recognition, loop metadata.
- @.claude/docs/codegen/lowering/memory.md — the entry point for all memory management: strategy dispatch, GEPs, lifecycle.
- @.claude/docs/codegen/lowering/memory/allocation.md — how the sema-stamped allocation strategy determines IR emission and the construct-in-place cases.
- @.claude/docs/codegen/lowering/memory/addressing.md — field and index GEP emission, and the guards around each.
- @.claude/docs/codegen/lowering/memory/lifecycle.md — release, cleanup, ownership transitions, and the sema-synthesised array statements.
- @.claude/docs/codegen/lowering/exceptions.md — the polling MVP: throw / catch lowering and class registration.
- @.claude/docs/codegen/lowering/concurrency.md — spawn thunk, coroutine create, and how the consumption verb is dispatched.

## LLVM annotations

- @.claude/docs/codegen/optimization/overview.md — the catalogue of annotations the backend is given, partitioned by kind.
- @.claude/docs/codegen/optimization/attrs-fn.md — function attributes: `alwaysinline`, `cold`, `nounwind`, `willreturn`, `memory(...)`.
- @.claude/docs/codegen/optimization/attrs-param.md — parameter attributes: `noalias`, `nonnull`, `nocapture`, `readonly`, `writeonly`, `dereferenceable`.
- @.claude/docs/codegen/optimization/runtime-attrs.md — the keyed table of pre-defined attributes for each runtime function declaration.
- @.claude/docs/codegen/optimization/metadata.md — `!tbaa`, `!range`, `!invariant.load`, `!nonnull`, `!dereferenceable`, `!noundef`, `!align`, `!prof`, `distinct !{}`, fast-math.
- @.claude/docs/codegen/optimization/lifetime-fn.md — `llvm.lifetime.start` / `.end` around allocas.
- @.claude/docs/codegen/optimization/const-div.md — constant divisor strength reduction and division-guard elision.

## Types, names, labels

- @.claude/docs/codegen/types/type-mapping.md — the single place `HirType` becomes the kernel's LLVM type.
- @.claude/docs/codegen/types/naming.md — `qualify` / `ctor_of` / `dtor_of` / `llvm_name`; names are never hand-mangled.
- @.claude/docs/codegen/types/labels.md — `labels.rs` carries every LLVM label string; no labelled literal lives outside it.

## Runtime interface

- @.claude/docs/codegen/runtime-interface/ffi-resolver.md — `AbiResolver`: internal role → concrete FFI symbol.
- @.claude/docs/codegen/runtime-interface/runtime-calls.md — the `RuntimeCall` builder, the one entry point for emitting a runtime call.
- @.claude/docs/codegen/runtime-interface/synchronized.md — lowering of `synchronized (mutex) { … }`.

## Binary emission

- @.claude/docs/codegen/binary/object-emit.md — module → object / assembly / binary through the kernel's `Machine`.
- @.claude/docs/codegen/binary/codegen-units.md — one program, several object files: the unit plan and the workers.
- @.claude/docs/codegen/binary/linker.md — the linker chosen by **target**, and the in-process `lld` path.
- @.claude/docs/codegen/binary/lib-lookup.md — how the precompiled Axle staticlibs are located.
- @.claude/docs/codegen/binary/target-spec.md — `TargetSpec`: arch / OS / ABI and the knobs derived from it.

## Introspection

- @.claude/docs/codegen/introspection.md — attributing an emitted value back to the HIR node that produced it.
- @.claude/docs/overview/introspection.md — the `axle_mcp` tools built on the decision journal and pass trace.
