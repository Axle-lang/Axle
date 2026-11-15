# Formatter (`axle_fmt`)

**What.** The Axle source formatter: it rewrites a source file into one canonical layout, keeping every token and every comment.

**Why.** A formatter must never change what a program means. So it stops at the parser, and it prints every modifier the AST carries.

**How.** Source is parsed, its comments are re-scanned, and the tree is lowered to a width-aware document. A layout pass then renders the document to text.

`axle_fmt` is the Axle source formatter: a configurable, Prettier-style
pretty-printer. It is an **L3 driver-shared tool** — `axle_cli` (`axle fmt`),
`axle_lsp` (`textDocument/formatting`) and `axle_mcp` (the `axle_fmt` tool) call
into it. It depends on `axle_common`, `axle_ast`, `axle_lexer`, `axle_parser`
and `axle_project` (for the project model the layer table reads), and never
reaches sema or codegen: **formatting stops at the parser.**

The facts the parse does not yet carry — comment and blank-line trivia,
declaration extents, `// fmt:` ranges — are reconstructed from bytes today.
[`ast-trivia.md`](ast-trivia.md) is the design for moving them into the AST,
in phases.

## Pipeline role

```
source ──tokenize (axle_lexer)──▶ tokens ──parse (axle_parser)──▶ AST
       └─ scan comments ─┐                                         │
                         ▼                                         ▼
                       Trivia ───────────────▶ lower (AST → Doc IR) ─┐
                                                                     ▼
                                          layout (Doc IR → text, width-aware)
```

Entry point: `format_source(source: &str, cfg: &FmtConfig) -> Result<String, Vec<FmtError>>`.

A formatter must never rewrite source it cannot understand, so a lex or
parse failure returns `Err(Vec<FmtError>)` (`FmtError::Lex` /
`FmtError::Parse` — the upstream phases' own typed errors, no god-type)
and the callers leave the file untouched.

## The Doc IR (`doc/`)

Lowering produces a Wadler/Prettier document algebra rather than text
directly, so line-breaking is decided by a single width-aware pass:

| Variant | Flat | Broken |
|---|---|---|
| `Nil` | nothing | nothing |
| `Text(s)` | the literal | the literal |
| `Verbatim(s)` | the line as written, trailing whitespace kept | the same |
| `Line` | a space | newline + indent |
| `SoftLine` | nothing | newline + indent |
| `HardLine` | newline + indent (always) | newline + indent |
| `Group(d)` | lays `d` flat **iff** it fits `max_line_width` | breaks `d` |
| `Indent(d)` | `d`, +1 indent level on its breaks | same |
| `IfBreak(b, f)` | `f` | `b` (e.g. a trailing comma) |
| `Concat(v)` | left to right | left to right |

`doc::layout` renders the tree iteratively: each `Group` is laid out flat
when its flattened content **plus the text that follows on the line**
fits the remaining columns (the `fits` lookahead), broken otherwise. The
lookahead probes only the group under test flat; a breakable group in the
continuation is scanned as the break it will take, not at its whole flat
width — probing it flat makes the outer decision read through a list that
breaks anyway, and the same statement then lays out differently depending
on whether that list was broken by width or by the author, which is not a
fixed point. A final pass trims trailing whitespace and guarantees a
single terminating newline.

`doc::flat(d)` resolves every break in `d` at build time — `Line` and
`HardLine` become a space, `SoftLine` nothing, `IfBreak` its flat side — so
what comes back carries no decision for the renderer to take. It is for a
document that is part of a *token* rather than part of the layout: inside the
`${…}` hole of a string literal, a break the renderer chose does not lay the
expression out, it edits the literal, and the lexer — which ends a string at
the closing quote and not at a line end — accepts the result in silence.

A `Group` is the only decision the renderer takes. The same document lays out
one way or the other depending on the width left on its line:

```text
Group( "foo(", Indent( SoftLine, "a,", Line, "b" ), SoftLine, ")" )

fits (max_line_width leaves room):   foo(a, b)

does not fit:                        foo(
                                         a,
                                         b
                                     )
```

## Lowering (`lower/`), split by language taxonomy

| Module | Owns |
|---|---|
| `lower/mod.rs` | `LowerCtx` and its two context fields, below; the `SeqLevel` enum; the top-level item dispatcher (which honours the formatting directives) |
| `lower/sequence.rs` | the program / block sequencer (`lower_seq`) and blank-line preservation |
| `lower/punct.rs` | the `punctuated` list helpers, delimiter break parameterised by list shape |
| `lower/braces.rs` | the one brace-attachment rule every compound form shares (`brace_on_same_line` read in one place) |
| `lower/align.rs` | the shared run-alignment rule (field `:` columns, trailing-comment columns) and its spread bound |
| `lower/verbatim.rs` | every construct sliced back from source: the trait / `@derive` path, `Error` nodes, and the formatting-directive regions |
| `lower/uses.rs` | the `use`-line layer sort |
| `diff.rs` | the line diff both reporting drivers show ("what would change?") |
| `project.rs` | the one project-model → `FmtConfig` conversion every driver shares |
| `source.rs` | the byte-offset questions the lowering asks of the author's text: where a line starts and ends, how many blank lines precede an offset |
| `lower/decls.rs` | functions, variables, type aliases, `use`, annotations, the `pub` marker; the parent of the declaration slice below |
| `lower/decls/` | aggregate types — `aggregates.rs` (`class` / `struct` / `trait` / `enum` and their bodies), `members.rs` (one member reads as), `member_span.rs` (where a member begins), `extern_block.rs` (the `extern … { … }` block printed back) |
| `lower/stmts.rs` | `let`/`if`/`while`/`for`/`match`/`try`/`return`/`defer`/blocks/… |
| `lower/exprs/` | expressions (`mod.rs` dispatcher) + operator precedence / literal escaping (`atoms.rs`); `exprs/matching.rs` reconstructs a `match type T { Pattern => body, … }` arm-by-arm; `exprs/patterns.rs` lowers the value-`match` pattern grammar (variants, literals, ranges, or-patterns, struct shapes) |
| `lower/types.rs` | type syntax (surface spelling, generics, SIMD, nullable, …) |

The two context fields of `LowerCtx` carry the questions the `Doc` algebra
cannot answer:

- `indent_cols` is how deep the node will sit. It is opened one level at a
  time by `LowerCtx::indented`. The `Doc` algebra is free of columns on
  purpose, so this is one of the two column questions asked before the
  renderer runs (the other is the run alignment in `lower/align.rs`), and its
  answer decides where a trailing comment goes.
- `in_interpolation` marks a node inside a `${…}` hole, where neither the
  author's line breaks nor the renderer's mean anything. See `doc::flat`.

Because parentheses are **not** stored on the AST, the expression lowerer
reconstructs them from a precedence table (`exprs/atoms.rs`) mirroring the
parser's binding powers — that table is the load-bearing contract that
keeps a reformatted expression re-parsing to the same tree.

## Configuration (`config.rs`)

`FmtConfig` is fully resolved (no `Option`s reach the renderer). Defaults
live as `const`s:

| Key (`[fmt]` in `axle.toml`) | Type | Default | Effect |
|---|---|---|---|
| `max_line_width` | usize | `100` | width past which a breakable group wraps |
| `indent_width` | usize | `4` | columns per indent level |
| `use_tabs` | bool | `false` | indent with hard tabs instead of spaces |
| `brace_on_same_line` | bool | `true` | `if (cond) {` on one line; `false` = brace on its own line |
| `trailing_comma` | bool | `true` | trailing comma on a broken array / struct-literal list |
| `max_blank_lines` | usize | `1` | cap on consecutive blank lines kept between items |
| `single_line_if_max_width` | usize | `50` | ceiling, in printable columns, under which an author's single-line `if (cond) { stmt; }` (no `else`) is kept compact; `0` disables the rule |
| `use_sort` | `"layers"` \| `"none"` | `"layers"` | how `use` lines are ordered — see [Use layers](#use-layers) below |

The layer table itself is not manifest data: `FmtConfig::use_layers` names the
stdlib roots (`std` by default), the project's dependency crates and its own
crate (`crate`), and `config_for_project` fills it from the project model —
the manifest cannot carry what the model knows. A root the table does not
name is an external package.

Project overrides arrive as `FmtOverrides` (all optional). `axle_project`
parses the `[fmt]` table into a plain-data `FmtSection` and exposes it on
`ProjectModel.fmt`; `axle_fmt::config_for_project` folds it onto the
defaults in one place — so `axle fmt`, the LSP's format-on-save and the
MCP's `axle_fmt` tool cannot disagree about what "formatted" means for the
same file. This keeps `axle_project` free of a dependency on `axle_fmt`;
the one dependency this crate takes in return is on `axle_project`, for
the model the layer table reads. An unknown `[fmt] use_sort` spelling is
the shared function's error: the CLI surfaces it, the LSP formats nothing for
that file, and the MCP answers with a failed `E_BAD_MANIFEST`.

## Layout rules

Beyond width-driven wrapping, the lowerer applies a few shape rules:

- **Member chains** (`exprs/calls.rs`) — a method/safe-method call, a
  field/safe-field access or an index access is one *link* of the chain
  rooted at its receiver. The whole chain emits a single `Group`, but its
  break points sit **before the call links only**: flat, the links stay
  glued exactly as written; broken (the renderer's width call, with the
  `fits` lookahead counting the whole chain and what follows on the line),
  each call starts a line with its leading separator while field and index
  links stay attached to what they read (`self.env.vol` /
  `.bakeSun(…)`). A field-and-index chain has no break of its own and runs
  long rather than splitting `self.moving[b]` into three lines. A chain
  never breaks inside a `${…}` hole (a break there edits the literal), and
  a tuple access stays terminal: `a.0.1` re-lexes as a float, so its
  receiver-parenthesis rule must not be flattened into links.
- **Binary expressions** (`exprs/mod.rs`) — every operator except `..` /
  `..=` carries a break *before* it, so an operator chain that overflows
  continues on the next line with the operator leading it. Without it a
  `||` chain or a `+` of strings was one unbreakable line, and the author's
  own wrap was joined back into a line the formatter could not split again.
- **A lone brace literal is hugged** (`exprs/calls.rs::lower_args`) —
  `f(Vec3 { … })` breaks the literal's fields and keeps the parentheses
  against it, instead of putting the whole literal on a line of its own.
- **Use lists fill** (`decls::use_doc`, `punct::filled`) — a braced `use`
  group breaks when it does not fit, then packs each line with as many
  imports as fit: every import after the first carries its own break
  decision, measured against the import that follows and not the whole list.
  One import per line is wasteful when three of them fit.
- **A run of numbers fills** (`punct::filled_list`, `exprs/mod.rs`) — an array
  literal whose every entry is a number (`Expression::is_number_literal`: a
  decimal, hex or float literal, or one behind a minus sign) packs as many entries
  per line as fit. The author's line breaks do not count here, unlike the other
  bracketed lists: a table of numbers one per line is what the formatter itself
  used to write for a long run, and honouring it would keep it for good. A list of
  anything else keeps the author's stacking.
- **Use layers** (`lower/uses.rs`) — see [Use layers](#use-layers).
- **Compact guard `if`** (`stmts::compact_if`) — a single-statement `if`
  with no `else` is kept on one line (`if (cond) { stmt; }`) when the rule
  is enabled (`single_line_if_max_width > 0`), the body holds exactly one
  *simple* statement (`return` / `break` / `continue` / `throw` / `drop` /
  a bare expression — anything owning its own block stays expanded), the
  flat form fits the width budget, **and the author already wrote it on one
  line**. The rule is one-directional: it never collapses an `if` the
  author split across lines, and an interior comment forces the multi-line
  form (`Trivia::has_comment_before`).
- **Field alignment** (`lower/align.rs`, `decls/members.rs`) — within a run
  of fields that sit together, the name part is padded so their `:` line up.
  A run ends at the first field the author separated: a blank line above it,
  or a leading doc-comment / annotation block. The documented field is its
  own unit — the sequencer puts a blank line above its doc — so a run that
  crossed one would align the file differently before and after that blank
  exists.
- **Field/method separation** (`lower_seq_spaced`) — a class guarantees a
  blank line at the field→non-field boundary even when the author glued the
  blocks together; a struct does the same at the field→method boundary. The
  forced blank still honours `max_blank_lines`, so a project banning blank
  lines is left untouched. The blank lands above any leading comment block,
  not between a comment and its node.
- **Documented-item separation** (`lower_seq_spaced`) — an item whose
  leading comments include documentation (`Comment::is_doc`: a `///` run or
  a `/** … */` block, mirroring `axle_lexer::doc_scan`'s opener test) is
  guaranteed a blank line above it. A doc comment opens a new documented
  unit, so `;` immediately followed by `/**` would otherwise read as one run
  of fields with the comment glued to the wrong side of the boundary. Three
  bounds keep the rule from spreading: it applies only at
  [`SeqLevel::Item`](../../../crates/6-tools/axle_fmt/src/lower/mod.rs)
  (declarations and aggregate members — inside a block a doc comment is a
  remark on the next statement and its spacing is the author's, and an enum
  variant is a *list entry*, so documented variants stay together at
  [`SeqLevel::Variant`](../../../crates/6-tools/axle_fmt/src/lower/mod.rs)),
  never before the first entry of a body or file (`push_sep`
  emits no separator there), and never for an *undocumented* member, so a
  plain run of fields — or one carrying an ordinary `//` / `/* … */` remark
  — stays tight. Like the field/method blank it shares the forcing path, so
  `max_blank_lines` stays authoritative for the cap.
- **`match type`** (`exprs/matching.rs`) — the compile-time type switch is
  rebuilt arm-by-arm (`Pattern => body,`) rather than sliced verbatim, so a
  nested switch re-indents and the output stays idempotent. A `_ where
  Self: A + B` blanket guard and an `unsupported "msg"` failure arm are
  rendered in their surface spelling.

## What the formatter is not allowed to change

`axle fmt` rewrites the file in place, so a construct the lowering forgets to
print is a construct deleted from the user's source. Nothing goes red when that
happens: the output still parses, and it still means *something* — a `static`
field that became a per-instance slot, a `dyn` parameter that became a class of
that name, an `extern "C"` class whose layout the compiler is free to rearrange, an enum whose methods are simply gone.

So the lowering must name every modifier the AST carries, and two tests hold it
(`crates/6-tools/axle_fmt/tests/preserves_the_program.rs`):

- **per construct** — `static`, `dyn`, a call's explicit type arguments, an
  enum's methods, a class's `when T : Bound { … }` group, and the `extern`
  marker each survive a round trip;
- **over the corpus** — every `.axle` file under `tests/samples/compile_pass`,
  `tests/programs` and `crates/5-stdlib` is formatted, and the count of
  `static` / `dyn` / `extern` / `fn` must not drop. Those four can only be
  *lost*; what the formatter is entitled to change — where a line breaks, how
  a list is spaced, `,` and `;` normalised between members — only ever adds
  tokens, so comparing these four reports a deletion without reporting a
  reformat.

The same corpus pass asserts the output re-parses and that formatting it again
changes nothing. Idempotency is what `--check` rests on: a formatter whose
output is not a fixed point reports every file as unformatted, forever.

### Two spellings the AST cannot tell apart, and the flags that can

Some surface forms reach the lowering already collapsed into the form they are
sugar for, and the type alone then says the wrong thing. Two are recorded
beside the value by the parser, the way `Expression::parenthesized` is, and
read by nothing but this crate:

| written | reaches the AST as | the flag |
|---|---|---|
| `Vec3 { x, y }` | `FieldInit { name: "x", value: Identifier("x") }` | `FieldInit::shorthand` |
| `fn f() { … }` | `return_type: Void` | `FunctionDecl::return_clause_written` |

Neither is a loss the formatter could route around by judging the value. A
`FieldInit` whose value is the identifier of its own name was written either
way, and a `Void` return type was written either way; picking one spelling for
both rewrites the author's, and picking the *other* one rewrites it just as
much in the other direction — which is why both directions are tested.

**A `MethodCall` carries a `generic_args` field the grammar has no spelling
for**, so the lowering must not print one — inventing a syntax is what made a
formatted function type unparseable once already, and
`test_the_grammar_has_no_method_call_turbofish` is the guard that says so.

## Verbatim re-emission (`lower/verbatim.rs`)

Constructs the lowering cannot rebuild are re-emitted **verbatim** from
their source slice rather than reconstructed from the AST:

- a **`trait`** — its `impl` blocks are not rebuilt from the AST, so
  slicing preserves them exactly instead of dropping them.
- a **`@derive` class** — the parser expands the derives into in-place
  methods, so reconstructing the AST would print those synthesised methods,
  which `@derive` then re-synthesises on the next compile (a
  duplicate-method error).
- an **item inside a formatting-directive region** — see [Formatting
  directives](#formatting-directives) above.
- an **`Error` node** and a zero-init `T[N]` array constructor — shapes
  whose surface spelling survives only in the source (`exprs/from_source.rs`).

Every slice runs over the declaration's **extent** (`Declaration::extent`): from
its first token, ahead of the annotations and `pub`, through its last — the `;`
or the closing `}`. The parser records it, so nothing is scanned. Lines are kept
as written, trailing whitespace included (`Doc::Verbatim`), since a string literal
may span lines and its trailing spaces are part of its value. The
verbatim path drains the interior comments from the trivia cursor (the
slice already contains them) so they are not double-emitted before the
following declaration, keeping the pass idempotent.

## Comment preservation (`comments.rs`)

The lexer discards comments and the parser stores none on AST nodes, so
the formatter would delete every comment if it printed the AST alone.
`comments::Trivia` re-scans the raw source (the span-based approach
`axle_lexer::doc_scan` uses) for every line / block / doc comment, sorted
by start offset. The sequencer drains this cursor in source order,
re-emitting each comment ahead of the nearest following item or
statement.

**Granularity:** leading and standalone comments are
preserved at item / statement granularity, and same-line **trailing**
comments (`x = 1; // note`) are kept on their node's own line
(`Trivia::take_trailing`), with a run of consecutive trailing comments
aligned to a common column (`lower_seq`'s two-phase pass: capture each
node's flat width, then `align_columns` picks the shared column).

Two things bound that column, and both exist because the padding is decided
*before* the node is rendered. A node's width is measured against what the line
actually has — `max_line_width` less `LowerCtx.indent_cols` — so a statement
that fits the page only because the measurement forgot eight columns of
indentation is not called single-line. And the column itself must leave room
for the widest comment in the run: one that does not breaks the very node it
was measured against, the comment lands after the broken tail instead, and the
next run of the formatter moves it back — the output was never a fixed point. Blank-line spacing between items is preserved up to
`max_blank_lines`, counted from the run of whitespace immediately before
each node (robust to a compound statement's AST span under-covering its
trailing block).

**Where a member's comments attach**
(`crates/6-tools/axle_fmt/src/lower/decls/member_span.rs`). "Ahead of the nearest
following item" is a byte offset, and the parser records the one a member starts
at: the span of a method, a constructor, a destructor or a field opens at its
first token — its annotation, its modifier or its keyword — so everything the
trivia cursor holds before that offset re-emits above the member. A comment is
therefore drained by the sequence of the member it documents, never by the body
of the member above or inside it, which would be a reformat a reader reads as
damage. Nothing is searched in the source: a member whose span did not open at
its first token would move its comments, and the tests in
`crates/6-tools/axle_fmt/tests/format_decls.rs` pin each shape.

The known gap, zero-init `T[N]` array constructors, is listed under Limits / Uncabled.

## Formatting directives

`// fmt: off` … `// fmt: on` fences a byte range the lowering must re-emit
untouched, and `// fmt-ignore` skips the one construct written on the next
line. The comment scan lifts the directives into byte ranges
(`comments::FmtOffRegion`); an item whose span meets one is sliced back out
of the source (`lower::top_item_doc` → `verbatim::verbatim_lines`) instead
of reconstructed. The markers themselves re-emit as the ordinary comments
they are — which is what makes the region re-detectable on the next pass,
the fixed point the feature rests on.

**Item granularity is the contract.** The constructs the directives guard
(a SPIR-V table, a LUT, an atlas) are declarations; per-statement slicing
inside a block would have to re-indent the slice's lines to the block's own
depth, which no byte scanner can do faithfully. A directive inside a
function body is therefore an ordinary comment, and the statements keep the
canonical layout. Slicing needs a real extent, and the parser records one:
`Declaration::extent` runs from the first token — ahead of the annotations and
`pub` — through the `;` or the closing `}`. The `trait` / `@derive` verbatim path
slices the same extent.

A directive owns its line: one written after code (`x = 1; // fmt: off`) is
ordinary prose. One written inside an item's body fences nothing, and a
`// fmt: off` that is never closed runs to the end of the file. A fenced run of
`use` declarations is not sorted. The gaps *between* fenced items are still the
sequencer's — blank lines are capped at `max_blank_lines` and a trailing comment
after an item's last token is re-padded — so what a region keeps byte for byte is
each item itself.

## Use layers

A `use` block is a map of what a file reaches for, and it reads fastest
grouped by how far the reach goes (`lower/uses.rs`): each contiguous run of
`use` declarations sorts by layer — the standard library first, then the
external packages (any root the layer table does not name), then this
project's other crates, then this crate — lexicographically within a layer,
with a blank line between layers inside a run the sort actually ordered
(`SortedRuns::separation` forces it through the sequencer, so `max_blank_lines`
stays authoritative for the cap; spacing and order are one promise). Inside a
layer the run is glued: a blank line the author wrote there belonged to an
order the sort replaced, and carried along it would land between two imports
that were never adjacent.

A run the author's comments touch is left alone: reordering would move the
remarks to statements they were not written about, and a formatter that
relocates a comment to the wrong side of a rewrite reads as damage
(`Trivia::has_comment_between` answers the range question before the sort).
The guarded range is the comment block standing **directly** above the run
(`comments::leading_block_start`): a file header separated by a blank line is
the file's, not the imports', so it does not stop the sort. A run the sort
did not order is never forced apart at a layer boundary either — spacing and
order are one promise. `use_sort = "none"` opts a project out, and with it the
forced layer blanks are the author's too.

## Drivers

- **CLI** — `axle fmt [files…] [--check] [--diff] [--json]`. With no paths
  it formats every `.axle` file under the current directory (skipping
  `target` / `.git` / `node_modules`); `--check` lists files that would
  change and exits non-zero; `--diff` shows the change as a coloured line
  diff (the LCS walk in `axle_fmt/src/diff.rs`) on the same
  exit contract; `--json` prints the stable report editors and CI gate on
  (`schema_version` first, one entry per file with its status and, under
  `--json --diff`, its plain-text diff). The three reporting modes never
  write. Config is resolved per file from its owning project.
- **LSP** — `textDocument/formatting` returns a single whole-document
  `TextEdit`. On a formatter error (un-parseable mid-edit) it returns
  `Ok(None)` so the edit never crashes the buffer. A `[fmt]` table that cannot
  be read gets the same `None`, and so does a buffer already in the canonical
  layout.
- **MCP** — the `axle_fmt` tool (`crates/7-dev/axle_mcp/src/tools/handlers/fmt.rs`)
  answers `check` / `diff` / `full` over `inline` or `file` source, at the
  owning project's config. It shares `config_for_project` and the line
  diff (`diff.rs`) with the CLI, so the three drivers read one canonical
  layout; source that does not lex or parse comes back with its
  diagnostics and is never rewritten.

## See also

- [`../overview/crate-layout.md`](../overview/crate-layout.md) — where
  `axle_fmt` sits, and why it is reached by both drivers
- [`../lsp/README.md`](../lsp/README.md) — the second driver's side of the
  `textDocument/formatting` contract, and the source-position model the
  formatter's re-emission has to preserve
- [`../../../crates/6-tools/axle_fmt/README.md`](../../../crates/6-tools/axle_fmt/README.md)
  — the crate's own module map

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| A zero-init `T[N]` array constructor | rendered verbatim from the source slice; the element type is on the AST only as a synthesised default value | the array-constructor arm of `lower/exprs/`, once the element type is kept on the node |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| Verbatim re-emission covers a zero-init `T[N]` and an `Error` node, the spellings the AST lost | `from_source.rs` also re-reads integer and float literals from their span (`int_lit`, `float_lit`), so a hex mask keeps its spelling; the page never names this | missing | `crates/6-tools/axle_fmt/src/lower/exprs/from_source.rs`, `int_lit` / `float_lit` |
| The corpus pass checks every `.axle` file under the three roots "is formatted" | The test skips any file `format_source` declines (`let Ok(once) = ... else { continue; }`), so declined files are never checked | wrong | `crates/6-tools/axle_fmt/tests/preserves_the_program.rs`, `test_repo_corpus_keeps_every_declaration_and_reaches_a_fixed_point` |
| The MCP `axle_fmt` tool answers "at the owning project's config" | An `inline` snippet has no owning project and uses `FmtConfig::default()`; only `file` input resolves through `config_for_project` | wrong | `crates/7-dev/axle_mcp/src/tools/handlers/fmt.rs`, `format` |
| The comment section attributes the two-phase capture and `align_columns` pass to `lower_seq` | That two-phase pass lives in `lower_seq_spaced`; `lower_seq` only delegates to it | stale | `crates/6-tools/axle_fmt/src/lower/sequence.rs`, `lower_seq_spaced` |
| `lower/verbatim.rs` "owns" the `trait` / `@derive` path and the directive regions | `verbatim.rs` only holds `verbatim_lines` and `verbatim_expr`; the trait / `@derive` choice is `is_verbatim_decl` in `lower/decls.rs`, the directive slice is `verbatim_item` in `lower/mod.rs` | wrong | `crates/6-tools/axle_fmt/src/lower/decls.rs`, `is_verbatim_decl` |
