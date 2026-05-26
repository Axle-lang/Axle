# Inlining and tail calls

Two adjacent decisions the compiler makes on every function :
should the body be inlined, and should the LLVM `tail` call
qualifier be stamped on the matching `Return(Some(Call(_)))` ?

## Inline decision

Sema picks one of three values per function and stamps it on
`HirFunction.inline_hint` :

```
InlineHint {
    None,    // emit no inline attribute — LLVM cost model decides
    Hint,    // emit `inlinehint` — LLVM should prefer inlining
    Always,  // emit `alwaysinline` — LLVM must inline
}
```

The classifier looks at :

- **User annotation.** `@inline(always)` / `@inline(never)` on
  the declaration takes precedence.
- **Body size.** Functions with a top-level statement count
  below a small threshold get `Hint`. The threshold lives in
  `axle_common::limits::INLINE_HINT_STMT_THRESHOLD`.
- **Trivial-return shape.** A one-statement `return <leaf>`
  body gets `Always` — these are usually accessors / forwarders.
- **Purity + may_throw.** Provably pure non-throwing fns are
  inlining candidates ; large or side-effecting fns aren't.

The decision is one variant on the HIR. Codegen reads it and
attaches the matching LLVM attribute — no shape inspection at
emit time.

## Tail call detection

`analysis::tail_call` collects every `Return(Some(Call(_)))` whose
arguments are all by-value scalars (no pointer-shaped arguments
that could alias into the caller's frame). Their `HirNodeId`s
land in `program.tail_call_sites`. Codegen consults the set at
every call site and stamps the LLVM `tail` qualifier on the
matching `call` instruction.

LLVM treats `tail` as a permission, not a requirement. The
optimiser is free to reuse the caller's frame for the tail jump,
which collapses iterative recursion into a single-frame loop.
The strict `musttail` variant — which requires LLVM to
unconditionally tail-call — is not stamped today : it requires
matching ABIs and stack-frame discipline that the frontend
doesn't yet verify.

### Why arg safety matters

A pointer to a caller alloca passed through a `tail` call would
let LLVM deallocate the alloca before the jump. The callee's
first stack push then clobbers the freed bytes. Refusing the
qualifier whenever any argument is pointer-shaped keeps the
contract sound ; sema's `is_by_value_scalar` predicate is the
single gate.

## What you'd notice

- A recursive function whose recursive call is the last act of
  every branch (`fn loop_step(state) : T { ... return loop_step(next); }`)
  runs at constant stack depth.
- A method body that's a one-line forwarder
  (`fn size() : i32 { return this.len; }`) doesn't show up as a
  call in the disassembly — LLVM inlines it everywhere.

## See also

- [Escape analysis and promotion](./escape-and-promotion.md) —
  inlining sometimes exposes a fresh-then-discarded alloca that
  the promoter can move to stack.
- [Loop and idiom rewrites](./loop-and-idiom-rewrites.md) —
  `inline_trivial` runs early so later walkers see the
  post-inline shape.
