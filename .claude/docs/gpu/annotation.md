# `@gpu` annotation

> **SPEC ONLY — NOT IMPLEMENTED.** No code in `crates/` provides this. Read it for intent; never cite it as shipped behaviour.

**What this page covers.** The surface a programmer writes (`@gpu`,
`gpu_enqueue`), how a launch relates to the shipped `Future<T>` model, the
kernel id a `@gpu` fn carries, and what the front end and sema already do with
the annotation as the compiler stands. The rules a kernel body must obey are in
[`kernel-restrictions.md`](kernel-restrictions.md).

## Surface syntax (proposed)

```axle
@gpu
fn matmul(a: ptr<f32>, b: ptr<f32>, c: ptr<f32>, n: i32): void {
    // kernel body — pure compute
}

fn main(): void {
    let f: Future<void> = gpu_enqueue(matmul, a, b, c, 1024);
    await f;
}
```

Two launch modes:

| Mode | Written as | Behaviour | Lowers to |
|---|---|---|---|
| Direct call | `matmul(a, b, c, 1024)` from CPU code | synchronous launch, blocks | `axle_gpu_enqueue_v1` then `axle_gpu_await_v1` |
| Enqueue | `gpu_enqueue(matmul, a, b, c, 1024)` | returns `Future<T>`; the kernel runs asynchronously on a GPU worker | `axle_gpu_enqueue_v1`; `await` settles it |

The synchronous form is a convenience: a thin wrapper over
`await gpu_enqueue(...)`. Both symbols are in [`runtime-abi.md`](runtime-abi.md).

## Kernel id

A `@gpu` fn carries a **kernel id**. `gpu_enqueue` lowers to
`axle_gpu_enqueue_v1(kernel_id, args_ptr, args_size)`, and the runtime resolves
the id to the blob the host object embeds for that kernel
([`fat-binary.md`](fat-binary.md)). The form of the id and who mints it are
open (see Open questions).

## Compatibility

| Construct | Backed by | Returns | Status |
|---|---|---|---|
| `spawn fn(...)` | stackful task | `Future<T>` | shipped |
| `async fn` + `await` | coroutine state machine | `Future<T>` | shipped |
| `gpu_enqueue(fn, ...)` | GPU worker | `Future<T>` | spec only |

`await` lowers to one call, `axle_await`, which reads the entry kind out of
the runtime's handle table and drives whichever backing the entry holds; the
HIR node (`HirAwait`) carries no backing choice. A GPU handle would slot in as
one more entry kind consumed by `await`, keeping the awaiter side identical
([`../concurrency/handle-space.md`](../concurrency/handle-space.md),
[`runtime-abi.md`](runtime-abi.md)).

## What the front end and sema do with `@gpu`

| Stage | Today | Where |
|---|---|---|
| Parse | `@gpu` parses as an ordinary `@Name(args)` annotation attached to a declaration; `@link` is another consumer | `axle_parser::declarations::annotations`; AST `Annotation` / `AnnotationArg` in `crates/0-base/axle_ast/src/declaration/annotation.rs` |
| Sema | `@gpu` is refused as an unknown name: E0011 | the closed vocabulary in `hir_builder::annotation`; the engine in `crates/2-sema/axle_sema_kernel/src/annotation/mod.rs` |

The spec work is therefore giving `@gpu` meaning (a vocabulary entry, a marker
on `HirFunction`, kernel rules, codegen), not adding an annotation slot.

## Open questions

1. What the kernel id is (index, hash of the mangled name, symbol) and which stage mints it.
2. Whether `gpu_enqueue` is a builtin, a stdlib function, or a stdlib facade over a builtin. The intent says "one stdlib call"; [`phases.md`](phases.md) places a builtin and a facade in phase 5.
3. How `gpu_enqueue` names its kernel argument in the type system: a `@gpu` fn used as a value is not a shipped surface.
4. What `T` of the returned `Future<T>` is for a kernel that returns `void`, and how the `i64` status of `axle_gpu_await_v1` surfaces to the awaiter.

## See also

- [`kernel-restrictions.md`](kernel-restrictions.md)
- [`runtime-abi.md`](runtime-abi.md)
- [`phases.md`](phases.md)

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| `@gpu` as a recognised function annotation | not built; `@gpu` is refused by sema with E0011 | the closed vocabulary in `hir_builder::annotation` |
| `gpu_enqueue(fn, args…)` returning `Future<T>` | not built | a builtin on the `Future<T>` handle space |
| Synchronous direct call of a `@gpu` fn | not built | a codegen launch through the device runtime |
| The kernel id | not defined | the marker `@gpu` puts on `HirFunction` (phase 1) |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| `await` lowers to `axle_await`, which "reads the entry kind … and drives whichever backing the entry holds" | The caller picks park or drive (a task parks, a plain frame drives); the entry kind picks the row and what the consume answers. Contradicts `.claude/docs/concurrency/handle-space.md` (the concurrency README repeats the page's wording) | wrong | `crates/0-base/axle_common/src/abi/symbol.rs` const `AWAIT`; `crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs` fn `wait_consumed` |
| Open question 3: a `@gpu` fn used as a value "is not a shipped surface" | Named fn values already ship: `HirExprKind::FnValue` lowers a top-level fn to a `{ code, env }` pair through a synthesised adapter; only the `@gpu` marker is absent | wrong | `crates/3-codegen/axle_codegen/src/hir_codegen/expr/fn_value.rs` module `fn_value` |
