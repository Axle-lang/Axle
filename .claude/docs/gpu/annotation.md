# `@gpu` annotation

> **SPEC ONLY — NOT IMPLEMENTED.** No code in `crates/` provides this. Read it for intent; never cite it as shipped behaviour.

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

Two modes:
- **Direct call** from CPU → synchronous launch, blocks
- **`gpu_enqueue(fn, args…)`** → returns `Future<T>`, kernel runs async on a GPU worker

The synchronous form is mostly a convenience — a thin wrapper over `await gpu_enqueue(...)`.

## Compatibility

| Construct | Backed by | Returns |
|---|---|---|
| `spawn fn(...)` | Stackful task (shipped) | `Future<T>` |
| `async fn` + `await` | Coroutine state machine (shipped) | `Future<T>` |
| `gpu_enqueue(fn, ...)` | GPU worker (spec) | `Future<T>` |

The shipped `Future<T>` handle space ([`../concurrency/handle-space.md`](../concurrency/handle-space.md)) is the model `gpu_enqueue` would reuse — a GPU handle would slot in as one more `TaskEntry` variant consumed by `await`, keeping the awaiter side identical.

## Compiler changes — lexer/parser

Recognise `@gpu` as a function-level annotation. A generic annotation system already exists (`axle_parser::declarations::annotations` parses `@Name(args)` into the AST `Annotation` / `AnnotationArg` types, attached to declarations; `@link` is one consumer). `@gpu` therefore parses as an ordinary annotation, and sema refuses it (E0011) until it joins the closed vocabulary in `hir_builder::annotation` — the spec work is giving it meaning in sema / codegen, not adding the annotation slot.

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
