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

`Doc::render` (`doc/layout.rs`) renders the tree iteratively. Each `Group` is laid out flat
when its flattened content **plus the text that follows on the line**
fits the remaining columns (the `fits` lookahead), broken otherwise.

The lookahead probes only the group under test flat. A breakable group in the
continuation is scanned as the break it will take, not at its whole flat
width. Probing it flat makes the outer decision read through a list that
breaks anyway, and the same statement then lays out differently depending
on whether that list was broken by width or by the author, which is not a
fixed point.

A final pass trims trailing whitespace and guarantees a single terminating newline.

`Doc::one_line` (`d.one_line()`) gives the text of `d` with every break resolved flat:

| Break | Flattened to |
|---|---|
| `Line` | a space |
| `HardLine` | a space |
| `SoftLine` | nothing |
| `IfBreak` | its flat side |

It is for a document that is part of a *token* rather than part of the layout: the
code of a `${…}`. The quotes of the string around it follow from that code:

| A hole holds | Quotes | Why |
|---|---|---|
| a string | backticks | the `"` of the code would close a `"…"` |
| no string | `"…"` | the one spelling of a plain string |

A break the renderer chose there would not lay the expression out: it would edit
the string, or cut it at the end of the line.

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
| `lower/layout/sequence.rs` | the program / block sequencer (`lower_seq`) and blank-line preservation |
| `lower/layout/punct.rs` | the delimited-list builders, written as associated functions of `Doc` (`Doc::punctuated`, `Doc::braced_list`, `Doc::filled_list`, `Doc::tuple`, …), delimiter break parameterised by list shape |
| `lower/layout/braces.rs` | the one brace-attachment rule every compound form shares (`brace_on_same_line` read in one place) |
| `lower/layout/align.rs` | the shared run-alignment rule (field `:` columns, trailing-comment columns) and its spread bound |
| `lower/layout/verbatim.rs` | every construct sliced back from source: `Error` nodes, literal spellings, and the formatting-directive regions (the trait / `@derive` choice is `is_verbatim_decl` in `lower/decls/dispatch.rs`) |
| `lower/decls/uses.rs` | the `use`-line layer sort |
| `edits/diff.rs` | the line diff both reporting drivers show ("what would change?") |
| `config/project.rs` | the one project-model → `FmtConfig` conversion every driver shares |
| `files/source.rs` | the byte-offset questions the lowering asks of the author's text: where a line starts and ends, how many blank lines precede an offset |
| `lower/decls/mod.rs` | wiring and re-exports of the declaration slice below |
| `lower/decls/dispatch.rs` | the declaration dispatcher: annotations, the `pub` marker, the verbatim choice, type aliases |
| `lower/decls/function.rs` | functions: signature, parameter list, `throws` clause, body |
| `lower/decls/binding.rs` | `let` / `var` / `const` and destructuring, and `DeclEnd` (who terminates the binding) |
| `lower/decls/use_decl.rs` | one `use` declaration rebuilt from its path and tree |
| `lower/decls/enclosure.rs` | `Enclosure` (what a construct around a declaration already printed for it) and `MarkerPolicy` |
| `lower/decls/` | aggregate types — `aggregates.rs` (`class` / `struct` / `trait` / `enum` and their bodies), `members.rs` (one member reads as), `member_span.rs` (where a member begins), `extern_block.rs` (the `extern … { … }` block printed back, empty ones included); and the two engines every declaration site shares — `annotations.rs` (the one door annotations are printed through: a declaration, a method, a field, a block head) and `head.rs` (`DeclHead`, the first line of a `class` / `struct` / `enum` / `exception`) |
| `lower/stmts.rs` | `let`/`if`/`while`/`for`/`match`/`try`/`return`/`defer`/blocks/… |
| `lower/exprs/` | expressions (`mod.rs` dispatcher) + the expression-kind precedence table and literal re-quoting (`atoms.rs`; operator binding powers and spellings are `axle_ast`'s `BinaryOp::binding_power` / `symbol`, and the escape encoding is `axle_lexer::escape_body`, the inverse of the lexer's decoder, which spells a NUL as `\0`); `exprs/matching.rs` reconstructs a `match type T { Pattern => body, … }` arm-by-arm; `exprs/patterns.rs` lowers the value-`match` pattern grammar (variants, literals, ranges, or-patterns, struct shapes) |
| `lower/decls/types.rs` | type syntax (surface spelling, the `TypeList` trait that spells and joins a list of types, generics and their `+`-joined bounds, SIMD, nullable, the `extern "<abi>"` marker spelling, …) |

The two context fields of `LowerCtx` carry the questions the `Doc` algebra
cannot answer:

- `indent_cols` is how deep the node will sit. It is opened one level at a
  time by `LowerCtx::indented`. The `Doc` algebra is free of columns on
  purpose, so this is one of the two column questions asked before the
  renderer runs (the other is the run alignment in `lower/layout/align.rs`), and its
  answer decides where a trailing comment goes.
- `in_interpolation` marks a node inside a `${…}` hole, where neither the
  author's line breaks nor the renderer's mean anything. See `Doc::one_line`.

Because parentheses are **not** stored on the AST, the expression lowerer
reconstructs them from a precedence table (`exprs/atoms.rs`) that maps each
expression form onto the binding powers `axle_ast` publishes for the
operators (`BinaryOp::binding_power`, `PREFIX_BINDING_POWER`,
`MEMBER_BINDING_POWER`) — that table is the load-bearing contract that
keeps a reformatted expression re-parsing to the same tree.

## Configuration (`config/config.rs`)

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
- **Use lists fill** (`use_decl::use_doc`, `punct::filled`) — a braced `use`
  group breaks when it does not fit, then packs each line with as many
  imports as fit: every import after the first carries its own break
  decision, measured against the import that follows and not the whole list.
  One import per line is wasteful when three of them fit.
- **A run of numbers fills** (`Doc::filled_list` in `punct.rs`, `exprs/mod.rs`) — an array
  literal whose every entry is a number (`Expression::is_number_literal`: a
  decimal, hex or float literal, or one behind a minus sign) packs as many entries
  per line as fit. The author's line breaks do not count here, unlike the other
  bracketed lists: a table of numbers one per line is what the formatter itself
  used to write for a long run, and honouring it would keep it for good. A list of
  anything else keeps the author's stacking.
- **Use layers** (`lower/decls/uses.rs`) — see [Use layers](#use-layers).
- **Compact guard `if`** (`stmts::compact_if`) — a single-statement `if`
  with no `else` is kept on one line (`if (cond) { stmt; }`) when the rule
  is enabled (`single_line_if_max_width > 0`), the body holds exactly one
  *simple* statement (`return` / `break` / `continue` / `throw` / `drop` /
  a bare expression — anything owning its own block stays expanded), the
  flat form fits the width budget, **and the author already wrote it on one
  line**. The rule is one-directional: it never collapses an `if` the
  author split across lines, and an interior comment forces the multi-line
  form (`Trivia::has_comment_before`).
- **Field alignment** (`lower/layout/align.rs`, `decls/members.rs`) — within a run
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
  [`SeqLevel::Item`](/crates/6-tools/axle_fmt/src/lower/mod.rs)
  (declarations and aggregate members — inside a block a doc comment is a
  remark on the next statement and its spacing is the author's, and an enum
  variant is a *list entry*, so documented variants stay together at
  [`SeqLevel::Variant`](/crates/6-tools/axle_fmt/src/lower/mod.rs)),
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
field that became a per-instance slot, an `extern "C"` class whose layout the compiler is free to rearrange, an enum whose methods are simply gone.

So the lowering must name every modifier the AST carries, and two tests hold it
(`crates/6-tools/axle_fmt/tests/preserves_the_program.rs`):

- **per construct** — `static`, a call's explicit type arguments, an
  enum's methods, a class's `when T is Bound { … }` group, and the `extern`
  marker each survive a round trip;
- **per tree** (`crates/6-tools/axle_fmt/tests/declaration_identity.rs`) — what the parser understood of
  each declaration (types, generic bounds with their arguments, annotation
  arguments, modifiers, file-scope `var`, extern blocks empty or not) is equal
  before and after a format, over the same corpus. A construct the printer gets
  wrong but still reparses — a bound list read as two parameters, a function type
  swallowing the `| null` after it — is found here and not by the token count;
- **over the corpus** — every `.axle` file under `tests/samples/compile_pass`,
  `examples` and `crates/5-stdlib` that `format_source` accepts is
  formatted (a file it declines is skipped, not reported), and the count of
  `static` / `extern` / `fn` must not drop. Those three can only be
  *lost*; what the formatter is entitled to change — where a line breaks, how
  a list is spaced, `,` and `;` normalised between members — only ever adds
  tokens, so comparing these three reports a deletion without reporting a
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

## Verbatim re-emission (`lower/layout/verbatim.rs`)

Constructs the lowering cannot rebuild are re-emitted **verbatim** from
their source slice rather than reconstructed from the AST:

- a **`trait`** — its `impl` blocks are not rebuilt from the AST, so
  slicing preserves them exactly instead of dropping them.
- an **`impl` block**, for the same reason.
- a **`@derive` class** — the parser expands the derives into in-place
  methods, so reconstructing the AST would print those synthesised methods,
  which `@derive` then re-synthesises on the next compile (a
  duplicate-method error).
- an **item inside a formatting-directive region** — see [Formatting
  directives](#formatting-directives) above.
- an **`Error` node** and a zero-init `T[N]` array constructor — shapes
  whose surface spelling survives only in the source (`exprs/from_source.rs`).
- an integer or float literal — `from_source.rs` re-reads it from its span
  (`int_lit`, `float_lit`), so a hex spelling is kept as written.

Every slice runs over the declaration's **extent** (`Declaration::extent`): from
its first token, ahead of the annotations and `pub`, through its last — the `;`
or the closing `}`. The parser records it, so nothing is scanned. Lines are kept
as written, trailing whitespace included (`Doc::Verbatim`), since a string literal
may span lines and its trailing spaces are part of its value. The
verbatim path drains the interior comments from the trivia cursor (the
slice already contains them) so they are not double-emitted before the
following declaration, keeping the pass idempotent.

A range that does not address the source emits nothing and is noted on the
context (`LowerCtx::note_unusable_span`, first one kept); `render` hands it to
`format_checked`, which refuses the file. `format_source` has no way to carry
it and returns the unproven text, which is why a driver that writes goes
through the checked door.

## Comment preservation (`comments.rs`)

The lexer discards comments and the parser stores none on AST nodes, so
the formatter would delete every comment if it printed the AST alone.
The lexer reports every comment span beside its tokens
(`axle_lexer::tokenize_with_trivia`, `crates/1-frontend/axle_lexer/src/trivia.rs`):
a comment can only sit in the gap between two tokens, so the lexer's own string
forms (a backtick template holding `'` or `//`) can never be misread as one.
`comments::Trivia` turns those spans into a cursor sorted by start offset. The
sequencer drains it in source order, re-emitting each comment ahead of the
nearest following item or statement.

**Trailing rule.** A comment trails a node when it starts on the node's last
line and no later sibling starts before it. `a(); b(); // note` trails `b`, and
`var a = 1; while (c) { // loop` leaves `// loop` to the loop's body.

`Trivia::take_trailing` takes the next sibling's start for that test, because a
member's own span can be zero-width.

A comment on a later line also trails when what precedes it on its own line ends
in `;` or `}`, because a compound node's recorded span ends at its first token.

The text between that recorded end and the comment must also close every
delimiter it opens. This is read off the lexer's tokens: a bracket inside a
string, a character literal, a template or a comment is never counted, and a gap
that does not lex counts as open.

A comment inside a header (`if (x == // note`) or on the line that opens a body
(`while (c) { // loop`) belongs to the node's own lowering. That lowering drains
it ahead of its first inner statement, and it is never claimed as trailing.

**Granularity:** leading and standalone comments are
preserved at item / statement granularity, and same-line **trailing**
comments (`x = 1; // note`) are kept on their node's own line
(`Trivia::take_trailing`), with a run of consecutive trailing comments
aligned to a common column (`lower_seq_spaced`'s two-phase pass: capture each
node's flat width, then `align_columns` picks the shared column).

Two things bound that column, and both exist because the padding is decided
*before* the node is rendered. A node's width is measured against what the line
actually has — `max_line_width` less `LowerCtx.indent_cols` — so a statement
that fits the page only because the measurement forgot eight columns of
indentation is not called single-line. And the column itself must leave room
for the widest comment in the run. A column that does not would break the very
node it was measured against: the comment would land after the broken tail, the
next run would move it back, and the output would not be a fixed point.

Blank-line spacing between items is preserved up to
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
damage. A member whose span did not open at its first token would move its
comments, and the tests in `crates/6-tools/axle_fmt/tests/format_decls.rs` pin
each shape.

The member walk itself reads no source, but two scans of the author's text
remain in this slice: a field opens an alignment run where a blank line or a
leading comment / annotation block precedes it (`decls/members.rs`), and a `use`
run is left unsorted when a comment touches it (`lower/decls/uses.rs`). An `extern …
from` block's start is not one of them — the parser records the block's span.

### Extern blocks

An `extern "<abi>" from "<lib>" { … }` block reaches the AST desugared into one
import per member, each carrying `ExternBlockOrigin` — the library, how many
leading annotations the block wrote, and the block's own span. That span is the
block's identity: members that share it are one block, so two blocks over one
library written side by side stay two. A block that wrote no member has no
declaration to carry the origin, so the parser lists it on
`Program::empty_extern_blocks` and the formatter puts it back by position,
printing `extern "<abi>" from "<lib>" {}` with its annotations and any comment
written inside. A member is lowered with its marker and the block's annotations
already printed (`Enclosure`), so nothing is stripped from its text afterwards.

The known gap, zero-init `T[N]` array constructors, is listed under Limits / Uncabled.

## Formatting directives

`// fmt: off` … `// fmt: on` fences a byte range the lowering must re-emit
untouched, and `// fmt-ignore` skips the one construct written on the next
line. The comment scan lifts the directives into byte ranges
(`FmtOffRegion` in `crates/6-tools/axle_fmt/src/comments/directives.rs`); an item whose span meets one is sliced back out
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
grouped by how far the reach goes (`lower/decls/uses.rs`): each contiguous run of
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
  diff (the LCS walk in `axle_fmt/src/edits/diff.rs`) on the same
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
  answers `check` / `diff` / `full` over `inline` or `file` source. A `file`
  resolves the owning project's config through `config_for_project`; an
  `inline` snippet has no owning project and uses the formatter default. It shares the line
  diff (`edits/diff.rs`) with the CLI, so the three drivers read one canonical
  layout; source that does not lex or parse comes back with its
  diagnostics and is never rewritten.

## The checked door and the config door

`format_source` renders. A driver that writes a file takes its text from
`format_checked` (`crates/6-tools/axle_fmt/src/gate/checked.rs`), which returns an
`Outcome` — `Unchanged`, `Changed` (text plus the minimal line edits) or
`Refused` — and proves five things first:

1. the source is inside the `FormatBudget` (size, and a deadline checked between
   stages);
2. the lowering copied every range it had to copy verbatim: a range that does
   not address the source (inverted, past the end, inside a character) is
   recorded on the `LowerCtx` and refused as `Refusal::UnusableSpan` with the
   range named, rather than surfacing as a token drift of the text it left out;
3. the source lexes (`verify_identity` refuses a `before` that does not lex as
   `IdentityDrift::SourceDoesNotLex`, never a pass) and the output lexes to the same token stream and the same ordered comment texts
   (`gate/identity.rs`); grouping parentheses, commas, semicolons, the `!is`
   spelling, whitespace inside a `${…}` hole (the text of a string outside its
   holes is compared exactly) and the order of the declarations of a contiguous
   top-level `use` run under `use_sort = "layers"` are the only things erased
   before the comparison. Everything else, a statement's position included,
   is compared in order; a call's parenthesis and a one-element tuple's comma
   are kept in the comparison;
4. the output parses;
5. formatting the output changes nothing.

`EditScript::between(before, after)` (`edits/edit.rs`) folds the line diff into contiguous
replacements an editor can apply without replacing its whole buffer.

A configuration enters through `config_for_file` (`config/config_check.rs`): a nearest
`axle.toml` that does not load is a `FmtConfigError::ManifestUnreadable`, never
the defaults, and every numeric key is range-checked (`max_line_width` and
`single_line_if_max_width` up to 1000 columns, `indent_width` 1 to 16,
`max_blank_lines` up to 16). `config_for_project` applies the same range check
to an already-discovered model.

A CRLF source is written back with CRLF (`edits/line_ending.rs`): the renderer emits
`\n` and the dominant ending of the source is applied once to the finished text.
`collect_axle_files` (`files/walk.rs`) walks a directory without following symbolic
links, and returns an error for a directory nested deeper than its cap rather than
reporting a tree it did not cover as clean.

## See also

- [`../overview/crate-layout.md`](../overview/crate-layout.md) — where
  `axle_fmt` sits, and why it is reached by both drivers
- [`../lsp/README.md`](../lsp/README.md) — the second driver's side of the
  `textDocument/formatting` contract, and the source-position model the
  formatter's re-emission has to preserve
- [`crates/6-tools/axle_fmt/README.md`](/crates/6-tools/axle_fmt/README.md)
  — the crate's own module map

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| A zero-init `T[N]` array constructor | rendered verbatim from the source slice; the element type is on the AST only as a synthesised default value | the array-constructor arm of `lower/exprs/`, once the element type is kept on the node |
| A comment inside an expression, an argument list, a match arm or between `}` and `else` | no lowerer there reads the cursor, so it re-emits above the next sibling statement | a claim door for sub-expression lowerers |
| A grouping that differs only by parentheses | the identity gate erases grouping parentheses, so it cannot see `(a + b) * c` read as `a + b * c`, a semicolon moving, or the parenthesis of a call that does not follow an identifier (`f<T>(x)`); the precedence tests pin the first | an AST-shape comparison |
| Display width | columns are code points, not terminal cells | a measure function used by layout and fit alike |
| An authored multi-argument list break | a list the author broke after `(` stays broken (`authored_layout`) | a canonical-layout decision |
| A directive inside a class member or a statement | an ordinary comment; regions fence top-level items only | a verbatim door for members |
