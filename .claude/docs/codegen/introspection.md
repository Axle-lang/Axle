# Lowering attribution — which HIR node produced which value

## The gap it closes

"Why does this instruction exist" had no answer. The compiler emits no debug
info, and the label convention (`idx.bounds.cmp`) names a *kind* of lowering,
not a node — two bounds checks in one function are indistinguishable by label.
The decision journal says why a verdict was reached; nothing tied a verdict to
the instructions it produced.

## The mechanism

`axle_codegen::attribution` records, per lowered node, the SSA names the lowerer
emitted:

```rust
pub struct Lowering {
    pub node: u32,        // HirNodeId
    pub span_start: u32,
    pub block: String,
    pub values: Vec<String>,
}
```

The join back from IR text is the name itself, which is **already printed
there**: `%idx.bounds.cmp3` in a dump leads to the node, the node leads to its
span and its decisions.

One observation point: the expression dispatcher (`expr/dispatcher.rs`), which
CONV-002 already declares as a router. `lower` notes the builder's position,
calls `lower_kind`, and reads what appeared. No lowerer is touched.

Nesting: a lowerer runs its children before itself, so a child's record is filed
first and a parent's range contains its children's. A value belongs to the
**first** record that claims it — the innermost node that produced it.

Only the block the lowerer *ended* in is scanned. A lowerer that opened new
blocks leaves earlier ones to its children, which claimed them; a parent range
sweeping them up would file the same value twice under two nodes.

## What it deliberately does not do

**It emits nothing.** No metadata, no `!dbg`, no extra instruction, no changed
name. Real debug info would answer the same question and would change the IR for
every build — the one thing this must not do.

**It decides nothing.** Codegen may not derive a fact from HIR shape (CONV-001);
reading `expr.id` to file a record is not deriving one, because no emitted
instruction depends on it. Turning the recorder on and off cannot change the
program.

That second claim is the licence for the whole facility, so it is a test rather
than an assertion in prose: `axle_cli` integration test `attribution_ir`
compiles a sample twice, once with a recorder live, and requires the two modules
to be **byte-identical**. Byte-identity alone would also hold for a recorder that
observed nothing, so the same test requires the log to be non-empty and requires
an SSA name taken out of the emitted text to resolve back to a HIR node.

## The recording mechanism

Shared with the decision journal: `axle_common::journal`
(see [`../sema/analyses/decision-journal.md`](../sema/analyses/decision-journal.md)).
One thread-local log, opt-in, refusing to nest.

## Boundary

`axle_why ir:<ssa-name>` is wired to `-O0` by construction. SSA names do not
survive the LLVM pipeline, so a name read out of an `-O3` dump has no node to
resolve to. The LLVM pipeline's own decisions are outside this record entirely —
what is recorded is what *Axle* decided.
