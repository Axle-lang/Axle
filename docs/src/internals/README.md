# Under the hood

These pages describe **what the compiler does** when you write
ordinary Axle code — the analyses it runs, the rewrites it
applies, and the LLVM IR shape it picks. Nothing here changes
the language you write ; it explains the machinery behind the
guarantees the user-facing chapters mention.

You don't need to read this section to write Axle programs. It's
here for the curious — readers who want to know **why** a
particular allocation went to the stack, or **how** `Shared<T>`'s
last-drop actually fires the destructor.

The contributor-side specs (`.claude/docs/` in the repository) go
one level deeper still — file-by-file algorithms, HIR field
shapes, codegen lowering matrices. Those are written for compiler
hackers ; this section is the user-facing summary of what they
deliver.

## Pages

| Page | What it covers |
|---|---|
| [Escape analysis and promotion](./escape-and-promotion.md) | How sema picks stack / arena / heap for each `new T(...)` |
| [Loop and idiom rewrites](./loop-and-idiom-rewrites.md) | `array_idioms`, `monotonic_break`, `abs_idiom`, `strength_reduce`, `dce` |
| [Inlining and tail calls](./inlining-and-tail-calls.md) | When the compiler inlines a body, when it stamps the LLVM `tail` qualifier |
| [Refcount and transitions](./refcount-and-transitions.md) | `Shared<T>` header layout, atomic ordering, `Shared::wrap` / `try_unwrap` lowering |
| [Exception dispatch](./exception-dispatch.md) | `throw` / `catch` polling MVP, post-call check, subclass closure |
| [SIMD CPU dispatch](./simd-cpu-dispatch.md) | How the same binary picks AVX2+FMA on a Haswell host and SSE2 fallback on Westmere, with no per-call overhead |
