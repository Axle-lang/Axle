# Hover — `hover.rs` + `render.rs` + `memory.rs`

`textDocument/hover` resolves the cursor in two steps and assembles a
markdown payload from up to three blocks: the type/signature render,
an optional documentation block, and an optional memory-behaviour
block.

## Resolution — expression first, declaration second

1. **Expression under the cursor** — the cursor offset maps to a
   `HirNodeId` via `SpanIndex::smallest_enclosing`, then
   `goto::find_expr_with_fn` locates the matching `HirExpr` and its
   enclosing `HirFunction`. Only expressions carry node ids
   (statements don't — see [`identifier-spans.md`](identifier-spans.md));
   for a well-formed file the enclosing expression always reaches the
   cursor.
2. **Declaration identifier** — a binding / type *name* carries no
   expression node, so when step 1 misses, `hover_declaration`
   resolves by declaration span (the `name_span` / `type_def_span`
   contract). This is what makes hover work on `let x|` and on the
   class name in `class Foo`.

Hover reads only the **current** report (never `last_good_analysis`):
a positional answer against stale bytes would point at the wrong code.

## Type rendering — one SSOT

Every user-facing type spelling (hover, signature help, inlay hints,
document outline, completion details) routes through `render.rs`,
which is a thin entry point onto `axle_sema::pretty::pretty_type` —
the same renderer sema uses for its error messages, so the LSP and
compiler diagnostics can never spell a type differently (`Point*`,
`Array<T>`, `null` are spelled once). `render::param_labels` skips the
synthetic `self` receiver stamped at `params[0]` of methods/ctors so
signature labels line up with what the user types.

## Documentation block

The declaration the expression refers to is doc-resolved in order:
**user doc-comment** in this document (the cached per-edit
`DocComments` scan — see [`doc-comments.md`](doc-comments.md)), then
**stdlib doc** from the embedded metadata (including the mangled-name
match for stdlib methods).

## Memory-behaviour block — `memory.rs`

For a local or parameter, `memory::describe` renders how the compiler
treats the binding — every fact read off sema's stamps, nothing
re-derived:

- **storage tier** (`HirType::type_tier`): stack / arena / owned heap
  / shared-refcounted / borrow;
- **parameter ownership contract** (`&` borrow / `mut` / `own`);
- **reassignment** — a precise write-target walk over the enclosing
  function (including spawned lambda bodies);
- **slot** (`slot_class`): kept in a register (`Direct`) or
  materialised as an addressable slot.

Tests: `crates/6-tools/axle_lsp/tests/hover_memory.rs`.

## See also

- [`doc-comments.md`](doc-comments.md) — where the doc text comes from
- [`../memory/README.md`](../memory/README.md) — the model the block summarises
- [`capabilities.md`](capabilities.md) — handler matrix
