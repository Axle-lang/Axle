# Inlining and tail calls

Two adjacent decisions the compiler makes on every function :
should the body be inlined, and should the LLVM `tail` call
qualifier be stamped on the matching `return f(args)` ?

## Inline decision

Every function is classified as one of three inline hints :

```
None    — emit no inline attribute; the LLVM cost model decides
Hint    — emit `inlinehint`; the optimiser should prefer inlining
Always  — emit `alwaysinline`; the optimiser must inline
```

The classifier looks at :

- **User annotation.** `@inline(always)` / `@inline(never)` on
  the declaration takes precedence.
- **Body size.** Functions with a top-level statement count
  below a small threshold get `Hint`. The threshold is a single
  compile-time constant shared by every consumer, so the
  inline-hint policy can't drift.
- **Trivial-return shape.** A one-statement `return <leaf>`
  body gets `Always` — these are usually accessors / forwarders.
- **Purity + may-throw.** Provably pure non-throwing fns are
  inlining candidates ; large or side-effecting fns aren't.

The decision is stamped on every function at compile time. The
code emitter reads it and attaches the matching LLVM attribute —
no shape inspection at emit time.

## Tail call detection

A dedicated analysis collects every `return f(args)` whose
arguments are all by-value scalars (no pointer-shaped arguments
that could alias into the caller's frame). At every such call
site the compiler stamps the LLVM `tail` qualifier on the
emitted `call` instruction. The matching `return` is rewritten so
the call result flows directly into the function's return slot
without an intermediate `alloca`.

By-value-scalar means: `i8` / `i16` / `i32` / `i64` / `f32` /
`f64` / `boolean` / `char`. Pointers, arrays, `Shared<T>`, and
class types are all rejected — any of them could carry a stale
address into the freed caller frame.

LLVM treats `tail` as a permission, not a requirement. The
optimiser is free to reuse the caller's frame for the tail jump,
which collapses iterative recursion into a single-frame loop.
The strict `musttail` variant — which requires LLVM to
unconditionally tail-call — is not stamped today : it requires
matching ABIs and stack-frame discipline that the front-end
doesn't yet verify, and an incorrect `musttail` is a
verification failure that aborts compilation.

### Why arg safety matters

A pointer to a caller stack slot passed through a `tail` call
would let LLVM deallocate the slot before the jump. The callee's
first stack push then clobbers the freed bytes. Refusing the
qualifier whenever any argument is pointer-shaped keeps the
contract sound ; the by-value-scalar predicate is the single
gate.

## What you'd notice

- A recursive function whose recursive call is the last act of
  every branch (`fn loop_step(state) : T { ... return loop_step(next); }`)
  runs at constant stack depth. The disassembly shows a `jmp` to
  the function entry instead of a `call`+`ret` pair, and the
  `RSP` register doesn't grow across iterations.
- A method body that's a one-line forwarder
  (`fn size() : i32 { return this.len; }`) doesn't show up as a
  call in the disassembly — LLVM inlines it everywhere. The
  generated IR contains the field load directly at every call
  site.
- An `@inline(never)` on a hot function correctly suppresses both
  the `Hint` / `Always` classifier (the user annotation wins) and
  any tail-call substitution at call sites — the latter requires
  the callee to be a candidate for inlining-then-tail-jump fusion,
  which `noinline` disables.

## See also

- [Escape analysis and promotion](./escape-and-promotion.md) —
  inlining sometimes exposes a fresh-then-discarded allocation
  that the promoter can move to the stack.
- [Loop and idiom rewrites](./loop-and-idiom-rewrites.md) —
  trivial inlining runs after the safety walkers, then later
  passes (dead-code elimination, slot classification) clean up
  the post-inline shape.
- [Under the hood overview](./README.md) — index of all
  internals pages.
- [Concept index](../concept-index.md) — every compiler-internal
  concept on one page.
