# `@gpu` annotation

> **STATUS** : SPEC ONLY.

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
| `spawn fn(...)` | OS thread (shipped) | `Task<T>` |
| `async fn` + `await` | Coroutine state machine (shipped) | `Future<T>` |
| `gpu_enqueue(fn, ...)` | GPU worker (spec) | `Future<T>` |

The shipped `Task<T>` / `Future<T>` handle space ([`../concurrency/handle-space.md`](../concurrency/handle-space.md)) is the model `gpu_enqueue` would reuse — a GPU handle would slot in as one more `TaskEntry` variant consumed by `await`, keeping the awaiter side identical.

## Compiler changes — lexer/parser

Recognise `@gpu` as a function-level annotation. A generic annotation system already exists (`axle_parser::declarations::annotations` parses `@Name(args)` into the AST `Annotation` / `AnnotationArg` types, attached to declarations; `@link` is one consumer). `@gpu` therefore parses as an ordinary annotation, and sema refuses it (E0011) until it joins the closed vocabulary in `hir_builder::annotation` — the spec work is giving it meaning in sema / codegen, not adding the annotation slot.

## See also

- [`kernel-restrictions.md`](kernel-restrictions.md)
- [`runtime-abi.md`](runtime-abi.md)
- [`phases.md`](phases.md)
