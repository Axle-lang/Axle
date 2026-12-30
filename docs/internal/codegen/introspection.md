# Lowering attribution — which HIR node produced which value

**What.** A record, kept during lowering, of which HIR node produced each SSA value the IR contains.

**Why.** Reading an IR dump, one cannot tell which source construct made an instruction. The record answers that, without changing the emitted IR at all.

**How.** The expression dispatcher notes the builder position before and after each node, and files the names that appeared under that node.

**This page covers** the recorder (`crates/3-codegen/axle_codegen_lowering/src/attribution.rs`), where it observes, how nesting is resolved, the guarantee that it changes nothing, and the one consumer (`axle_why ir:`). The tools built on it are in [`../overview/introspection.md`](../overview/introspection.md).

## The gap it closes

An IR dump cannot say why an instruction exists. The compiler emits no debug
info, and the label convention (`idx.bounds.cmp`) names a *kind* of lowering,
not a node — two bounds checks in one function are indistinguishable by label.
The decision journal says why a verdict was reached; the attribution is what
ties a verdict to the instructions it produced.

## The mechanism

`axle_codegen_lowering::attribution` records, per lowered node, the SSA names the lowerer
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

```text
  IR text:    %idx.bounds.cmp3
                   │  node_for_value(log, "idx.bounds.cmp3")
                   ▼
  Lowering { node, span_start, block, values }   ← one per expr lowering
                   │  decisions filtered by the same node
                   ▼
  axle_mcp `why ir:` answer
```

### Where the observation happens

The observation point is the expression dispatcher (`crates/3-codegen/axle_codegen_lowering/src/expr/dispatcher.rs`), which CONV-002 already declares as a router. `lower` notes the builder's position, calls `lower_kind`, and reads what appeared. No lowerer is touched.

The statement dispatcher (`crates/3-codegen/axle_codegen_lowering/src/stmt/dispatcher.rs`) does not call `note`, so a value emitted by a statement lowerer itself is filed only when an enclosing expression lowering ends in the same block.

Records with no named value are not filed. Value-less instructions (`store`,
`br`) carry no name and are left out of `values`.

### Nesting and blocks

A lowerer runs its children before itself, so a child's record is filed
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

That second claim is the licence for the whole facility, so it is a test rather than an assertion in prose: `attribution_observes_without_changing_the_module` (`crates/6-tools/axle_cli/tests/integration/attribution_ir.rs`) compiles a sample twice, once with a recorder live, and requires the two modules to be **byte-identical**.

Byte-identity alone would also hold for a recorder that observed nothing, so the same test requires the log to be non-empty and requires an SSA name taken out of the emitted text to resolve back to a HIR node.

## The recording mechanism

Shared with the decision journal: `axle_common::journal`
(see [`../sema/analyses/decision-journal.md`](../sema/analyses/decision-journal.md)).
One thread-local log, opt-in, refusing to nest.

## Boundary

The `axle_why` introspection tool (`crates/7-dev/axle_mcp/src/introspect/why.rs`) resolves `ir:<ssa-name>`, and it compiles at `-O0` by construction (`compile_recording_attribution`) with the compiler of the analysed unit, so a requested CPU or feature list shapes what is attributed; a busy recorder and a program that does not lower are told apart.

The recorder files the names the lowerers mint; the LLVM pipeline renames or removes values, so a name read out of an optimised dump may have no node to resolve to. The LLVM pipeline's own decisions are outside this record entirely — what is recorded is what *Axle* decided.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Values emitted by a statement lowerer outside any expression (its own alloca, branch or store plumbing) | Not filed: `note` is called only from the expression dispatcher | `stmt/dispatcher.rs`, calling `attribution::note` with the statement's node |
| `why ir:` at `-O1` and above | Not supported: the tool compiles at `-O0`, and the optimiser renames or removes values | Lowering attribution at the optimised pipeline in `axle_codegen` |
