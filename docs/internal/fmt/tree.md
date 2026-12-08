# `axle_fmt` — module inventory

**What.** A map of the formatter's files, with the production lines of each, and the boundaries the formatter keeps.

**How to read it.** The tree block at the end is generated. The prose above it says which module owns which rule.

Every file of the formatter with its production lines, so a question about
where a rendering rule lives, or how large the printer is, is answered by
lookup rather than by a tree walk.

[`README.md`](README.md) says what the formatter guarantees — above all that
formatting never changes a token — and how it is laid out; this page states the
tree it describes, counted.

## The stop rule

Formatting stops at the **parser**. `format_source` tokenizes and parses exactly
as the front end does, lowers the AST to a `Doc`, and lays that out; the crate
depends on `axle_common`, `axle_ast`, `axle_lexer`, `axle_parser` and, for the
`[fmt]` table of a manifest, `axle_project`: it can reach neither sema's passes nor codegen. That boundary is the design and not an
omission: a formatter that consulted semantic facts would produce different text
once a type resolved differently, and reformatting is meant to be a function of
the source alone.

The failure side is the same boundary. A lex or parse failure returns
`Err(Vec<FmtError>)` — the upstream phases' own typed errors, no god-type — and
the caller **leaves the file untouched**. Both drivers follow it: the CLI
reports and moves on, the LSP returns `Ok(None)` so an un-parseable mid-edit
buffer is never edited.

## The `Doc` IR

Lowering builds a Wadler/Prettier document algebra rather than text, so
line-breaking is decided by one width-aware pass. The variants are `Nil`,
`Text`, `Line`, `SoftLine`, `HardLine`, `Concat`, `Group`, `Indent` and
`IfBreak`, in `crates/6-tools/axle_fmt/src/doc/mod.rs`. Two properties carry the
intent:

- **Lowering is free of columns.** A `Group` records only "one line if it fits,
  broken otherwise" and an `Indent` a relative depth; nothing commits to an
  absolute column until the renderer runs. `doc/layout.rs` is iterative rather
  than recursive, and decides each `Group` by the `fits` lookahead, which
  measures the group flat **plus the text already queued to follow on the same
  line** — a group that fits alone but not with its continuation is not called
  flat.
- **`Doc::flattened` resolves the breaks at build time.** A document that is part of
  a *token* rather than of the layout — the `${…}` hole of a string literal —
  must carry no break for the renderer to choose: a break there does not lay the
  expression out, it edits the literal, and the lexer accepts the result in
  silence. Two column questions are settled before the renderer runs:
  `LowerCtx.indent_cols`, which decides where a trailing comment lands (a fit
  measured at column zero for a node that will sit indented is a wrong answer
  with nothing to catch it), and the run alignment in `lower/layout/align.rs`.

## What must not change, and what holds it

`axle fmt` rewrites the file in place, so a construct the lowering forgets to
print is a construct **deleted** from the user's source. Nothing goes red when
that happens — the output still parses and still means *something*: a `static`
field that became a per-instance slot, an `extern "C"` class whose layout the compiler may now rearrange, an
enum whose methods are simply gone. The guard is a **test**, not a construction:
`crates/6-tools/axle_fmt/tests/preserves_the_program.rs` round-trips each
modifier per construct and, over the repository corpus, asserts the count of
`static` / `extern` / `fn` never drops — those three can only be *lost*,
since what the formatter is entitled to change only ever adds tokens — and that
the output re-parses and formats to itself.

Two declaration kinds sidestep reconstruction for the same reason: a `trait` and
an `@derive` class are re-emitted **verbatim** from their source slice, because
the `trait`'s `impl` blocks are not rebuilt and the `@derive` expansion the
parser already performed would print synthesised methods `@derive` then
re-synthesises. Two surface forms the AST cannot tell apart are recorded beside
the value by the parser and read by nothing but this crate —
`FieldInit::shorthand` (`Vec3 { x, y }`) and
`FunctionDecl::return_clause_written`. A `MethodCall`'s `generic_args` has no
grammar spelling, so the lowering must not print one; a test is again the guard.

## What this crate does not hold

- **Comments as AST data.** The lexer discards comments and the parser stores
  none, so preservation is a re-scan of the raw source (`comments.rs`) drained
  in source order. Leading and standalone comments are reattached ahead of the
  nearest following item or statement at item / statement granularity; a member
  whose declaration span under-covers its head has that offset *derived* by the
  member walk rather than read (`lower/decls/member_span.rs`).
- **Config ownership.** The `[fmt]` table is parsed by `axle_project` into plain
  data and mapped onto `FmtOverrides` at the call sites, so `axle_project` keeps
  no dependency on this crate — the conversion lives with the two drivers.

## What is not held

Comment fidelity is **granularity-bounded, not total**. A zero-init `T[N]` array constructor is
rendered verbatim from the source slice because its element type survives on the
AST only as a synthesised default value. A file carrying one is formatted
with that piece displaced, and nothing goes red. So the formatter's central
promise — that it deletes nothing — rests on the corpus test above, not on a
construction that cannot drop a node.

## Full tree

Generated by `axle_doccheck --write`, and gated by the same run: a file added
or a body grown cannot leave the block behind. A number is a file's production
lines — its total minus every `#[cfg(test)]` module. `[test]` marks a file its
parent declares under `#[cfg(test)] mod …`, listed with its raw lines so its
size is visible without being counted. Files come first in name order, then
subdirectories.

```
src/
  comments.rs                                 24
  error.rs                                    47
  lib.rs                                     114
  comments/                                  442  (4 fichiers)
    comment.rs                               125
    cursor.rs                                175
    directives.rs                            100
    neighbourhood.rs                          42
  config/                                    425  (4 fichiers)
    config.rs                                185
    config_check.rs                          162
    mod.rs                                    11
    project.rs                                67
  doc/                                       351  (2 fichiers)
    layout.rs                                218
    mod.rs                                   133
  edits/                                     321  (4 fichiers)
    diff.rs                                  169
    edit.rs                                  105
    line_ending.rs                            42
    mod.rs                                     5
  files/                                     124  (3 fichiers)
    mod.rs                                     4
    source.rs                                 61
    walk.rs                                   59
  gate/                                      593  (4 fichiers)
    budget.rs                                 83
    checked.rs                               131
    identity.rs                              374
    mod.rs                                     5
  lower/                                    4227  (28 fichiers)
    mod.rs                                   200
    stmts.rs                                 426
    decls/                                  1737  (14 fichiers)
      aggregates.rs                          234
      annotations.rs                          51
      binding.rs                              87
      dispatch.rs                            109
      enclosure.rs                            33
      extern_block.rs                        250
      function.rs                            113
      head.rs                                 86
      member_span.rs                          38
      members.rs                             242
      mod.rs                                  24
      types.rs                               168
      use_decl.rs                             67
      uses.rs                                235
    exprs/                                  1116  (6 fichiers)
      atoms.rs                               122
      calls.rs                               346
      from_source.rs                         117
      matching.rs                             55
      mod.rs                                 419
      patterns.rs                             57
    layout/                                  748  (6 fichiers)
      align.rs                                33
      braces.rs                               64
      mod.rs                                  12
      punct.rs                               250
      sequence.rs                            320
      verbatim.rs                             69
```

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Zero-init `T[N]` array constructors | rendered verbatim from the source slice, because the element type is on the AST only as a synthesised default value | the array-constructor arm of `lower/exprs/`, once the element type is kept on the node |
