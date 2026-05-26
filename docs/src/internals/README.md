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

## Pages

| Page | What it covers |
|---|---|
| [Escape analysis and promotion](./escape-and-promotion.md) | How the compiler picks stack / arena / heap for each `new T(...)` |
| [Loop and idiom rewrites](./loop-and-idiom-rewrites.md) | `memset` / `memcpy` recognition, monotonic-break collapse, `abs` idiom, arithmetic peepholes, dead-code elimination |
| [Inlining and tail calls](./inlining-and-tail-calls.md) | When the compiler inlines a body, when it stamps the LLVM `tail` qualifier |
| [Refcount and transitions](./refcount-and-transitions.md) | `Shared<T>` header layout, atomic ordering, `Shared.wrap` / `try_unwrap` lowering |
| [Exception dispatch](./exception-dispatch.md) | `throw` / `catch` polling model, post-call check, subclass closure |
| [SIMD CPU dispatch](./simd-cpu-dispatch.md) | How the same binary picks AVX2+FMA on a Haswell host and SSE2 fallback on Westmere, with no per-call overhead |

## How to read these

Each page starts with the **user-visible behaviour** ("`new T(...)`
that doesn't escape becomes a stack allocation"), then explains
the analysis or rewrite that produces it. None of them is a
prerequisite for writing Axle — but reading them tells you what
to expect in the generated code, and why two equivalent-looking
programs sometimes optimise very differently.

## See also

- [Memory model](../language/memory.md) — the user-facing tier
  rules that escape analysis implements.
- [`Shared<T>` reference counting](../language/shared.md) — the
  user-facing surface of the refcount machinery.
- [SIMD and auto-vectorisation](../language/simd.md) — the
  user-facing surface of the CPU-dispatch machinery.
- [Reading compiler errors](../language/errors.md) — what the
  analyses report when they reject a program.
- [Concept index](../concept-index.md) — every concept on one
  page with a link to where it's documented.
