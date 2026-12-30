# Formatter (`axle_fmt`)

**What.** `axle_fmt`, the Axle source formatter: it rewrites a file into one
canonical, width-aware layout, keeping every token and every comment.
**Why.** A formatter must never change what a program means, so it stops at the
parser and prints every modifier the AST carries.
**How to read it.** Find your question below; the pipeline comes first, then the
layout rules, then what the formatter may not change.

## Start from the question

| Question | Section or page |
|---|---|
| Which stages does a format run through? | [Pipeline role](#pipeline-role) |
| How is a line break decided? | [The Doc IR](#the-doc-ir-doc) |
| Which file lowers which construct? | [Lowering](#lowering-lower-split-by-language-taxonomy) |
| Which `[fmt]` keys exist? | [Configuration](#configuration-configconfigrs) |
| How is a chain, a literal, an `if` laid out? | [Layout rules](#layout-rules) |
| Can a format lose or change code? | [What the formatter is not allowed to change](#what-the-formatter-is-not-allowed-to-change), [The checked door](#the-checked-door-and-the-config-door) |
| What happens to comments? | [Comment preservation](#comment-preservation-commentsrs) |
| How do I keep a block untouched? | [Formatting directives](#formatting-directives) |
| How are `use` lines sorted? | [Use layers](#use-layers) |
| Which tools call the formatter? | [Drivers](#drivers) |
| Comment and extent facts moved into the AST | [`ast-trivia.md`](ast-trivia.md) |

## In the code

Paths are under `crates/6-tools/axle_fmt/src/`.

| Step | File | Entry point |
|---|---|---|
| Render only | `lib.rs` | `format_source` |
| Render and prove (what every driver calls) | `gate/checked.rs` | `format_checked` |
| AST to `Doc` | `lower/mod.rs` | `lower_program` |
| `Doc` to text | `doc/layout.rs` | `Doc::render` |
| Comment cursor | `comments/cursor.rs` | `Trivia` |
| Config from the manifest | `config/project.rs` | `config_for_project` |

It is an **L3 driver-shared tool**: `axle_cli` (`axle fmt`), `axle_lsp`
(`textDocument/formatting`) and `axle_mcp` (the `axle_fmt` tool) call into it.

- It depends on `axle_common`, `axle_ast`, `axle_lexer`, `axle_parser` and
  `axle_project` (the project model the layer table reads).
- It never reaches sema or codegen: **formatting stops at the parser.**

Comment spans come from the lexer and declaration extents from the parser.
Blank lines and `// fmt:` ranges are reconstructed from bytes.
[`ast-trivia.md`](ast-trivia.md) is the design for moving these facts into the
AST, in phases.

## Pipeline role

```text
source ──tokenize (axle_lexer)──► tokens ──parse (axle_parser)──► AST
       └─ comment spans ─┐                                         │
                         ▼                                         ▼
                       Trivia ───────────────► lower (AST → Doc IR) ─┐
                                                                     ▼
                                          layout (Doc IR → text, width-aware)
```

| Function | Signature | Used by |
|---|---|---|
| `format_source` | `format_source(source: &str, cfg: &FmtConfig) -> Result<String, Vec<FmtError>>` | renders without proof |
| `format_checked` | `format_checked(source, cfg, budget) -> Outcome` | the CLI, the LSP and the MCP |

**A formatter never rewrites source it cannot understand.** A lex or parse
failure returns `Err(Vec<FmtError>)`, and the callers leave the file untouched.
`FmtError::Lex` and `FmtError::Parse` carry the upstream phases' own typed
errors, with no god-type.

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

`Doc::render` (`doc/layout.rs`) renders the tree iteratively. **A `Group` is laid
out flat** when its flattened content, plus the text that follows on the line,
fits the remaining columns (the `fits` lookahead); otherwise it breaks.

The lookahead probes only the group under test flat. A breakable group in the
continuation is scanned as the break it will take, not at its whole flat width.

Probing it flat would make the outer decision read through a list that breaks
anyway. The same statement would then lay out differently depending on whether
that list was broken by width or by the author, which is not a fixed point.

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
| `lower/decls/aggregates.rs` | `class` / `struct` / `trait` / `enum` and their bodies |
| `lower/decls/members.rs`, `member_span.rs` | what one member reads as, and where it begins |
| `lower/decls/extern_block.rs` | the `extern … { … }` block printed back, empty ones included |
| `lower/decls/annotations.rs` | the one door annotations are printed through: declaration, method, field, block head |
| `lower/decls/head.rs` | `DeclHead`, the first line of a `class` / `struct` / `enum` / `exception` |
| `lower/stmts.rs` | `let`/`if`/`while`/`for`/`match`/`try`/`return`/`defer`/blocks/… |
| `lower/exprs/mod.rs` | the expression dispatcher |
| `lower/exprs/atoms.rs` | the precedence table and literal re-quoting; binding powers and spellings are `BinaryOp::binding_power` / `symbol` |
| `lower/exprs/matching.rs` | `match type T { Pattern => body, … }` rebuilt arm by arm |
| `lower/exprs/patterns.rs` | the value-`match` patterns: variants, literals, ranges, or-patterns, struct shapes |
| `lower/decls/types.rs` | type syntax (surface spelling, the `TypeList` trait that spells and joins a list of types, generics and their `+`-joined bounds, SIMD, nullable, the `extern "<abi>"` marker spelling, …) |

String escaping is `axle_lexer::escape_body`, the inverse of the lexer's decoder, which spells a NUL as `\0`.

Two context fields of `LowerCtx` carry the questions the `Doc` algebra cannot
answer:

| Field | Holds | Why it exists |
|---|---|---|
| `indent_cols` | how deep the node will sit; opened one level at a time by `LowerCtx::indented` | decides where a trailing comment goes |
| `in_interpolation` | marks a node inside a `${…}` hole | neither the author's breaks nor the renderer's mean anything there (`Doc::one_line`) |

`indent_cols` is one of the two column questions asked before the renderer runs;
the other is the run alignment in `lower/layout/align.rs`.

**Parentheses are not stored on the AST.** The expression lowerer reconstructs
them from a precedence table (`exprs/atoms.rs`). The table maps each expression
form onto the binding powers `axle_ast` publishes (`BinaryOp::binding_power`,
`PREFIX_BINDING_POWER`, `MEMBER_BINDING_POWER`). It is the contract that keeps a
reformatted expression re-parsing to the same tree.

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

**The layer table is not manifest data.** `FmtConfig::use_layers` names the
stdlib roots (`std` by default), the project's dependency crates and its own
crate (`crate`). `config_for_project` fills it from the project model. A root the
table does not name is an external package.

How a `[fmt]` table reaches the renderer:

```text
axle.toml [fmt] ──► axle_project: FmtSection on ProjectModel.fmt
                          │
                          ▼
                 axle_fmt::config_for_project ──► FmtConfig
                 (folds FmtOverrides, all optional, onto the defaults)
                          │
          ┌───────────────┼────────────────┐
          ▼               ▼                ▼
      axle fmt     LSP format-on-save   MCP axle_fmt
```

- One conversion, so the three drivers cannot disagree about what "formatted"
  means for a file.
- `axle_project` has no dependency on `axle_fmt`; the dependency runs the other
  way.

An unknown `[fmt] use_sort` spelling is the shared function's error:

| Driver | Reaction |
|---|---|
| CLI | surfaces the error |
| LSP | formats nothing for that file |
| MCP | answers with a failed `E_BAD_MANIFEST` |

## Layout rules

Beyond width-driven wrapping, the lowerer applies a few shape rules:

- **Member chains** (`exprs/calls.rs`). A method or safe-method call, a field or
  safe-field access, or an index access is one *link* of the chain rooted at its
  receiver. The whole chain emits a single `Group`:
  - break points sit **before the call links only**;
  - flat, the links stay glued as written;
  - broken (the `fits` lookahead counts the whole chain and what follows), each
    call starts a line with its leading separator, and field and index links stay
    attached to what they read (`self.env.vol` / `.bakeSun(…)`);
  - a field-and-index chain has no break of its own: it runs long rather than
    splitting `self.moving[b]`;
  - a chain never breaks inside a `${…}` hole (that would edit the literal);
  - a tuple access stays terminal: `a.0.1` re-lexes as a float, so its
    receiver-parenthesis rule is not flattened into links.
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
- **A run of numbers fills** (`Doc::filled_list` in `punct.rs`, `exprs/mod.rs`).
  An array literal whose every entry is a number
  (`Expression::is_number_literal`: decimal, hex or float, possibly behind a
  minus sign) packs as many entries per line as fit.
  - The author's line breaks do not count, unlike in the other bracketed lists.
  - A table of numbers written one per line is therefore re-packed.
  - A list of anything else keeps the author's stacking.
- **Use layers** (`lower/decls/uses.rs`) — see [Use layers](#use-layers).
- **Compact guard `if`** (`stmts::compact_if`). `if (cond) { stmt; }` stays on
  one line when **all** of these hold:
  1. the rule is enabled (`single_line_if_max_width > 0`);
  2. there is no `else`;
  3. the body is one *simple* statement: `return`, `break`, `continue`, `throw`,
     `drop` or a bare expression (anything owning its own block stays expanded);
  4. the flat form fits the width budget;
  5. **the author already wrote it on one line**.

  The rule is one-directional: it never collapses an `if` the author split, and
  an interior comment forces the multi-line form (`Trivia::has_comment_before`).
- **Field alignment** (`lower/layout/align.rs`, `decls/members.rs`). Within a run
  of fields that sit together, the name part is padded so the `:` line up.
  - A run ends at the first field the author separated: a blank line above it, or
    a leading doc-comment or annotation block.
  - The documented field is its own unit: the sequencer puts a blank line above
    its doc, so a run crossing one would align differently before and after that
    blank exists.
- **Field and method separation** (`lower_seq_spaced`).
  - A class guarantees a blank line at the field to non-field boundary, even when
    the author glued the blocks; a struct does the same at the field to method
    boundary.
  - The forced blank honours `max_blank_lines`, so a project banning blank lines
    is left untouched.
  - It lands above any leading comment block, never between a comment and its node.
- **Documented-item separation** (`lower_seq_spaced`). An item whose leading
  comments include documentation (`Comment::is_doc`: a `///` run or a `/** … */`
  block, mirroring `axle_lexer::doc_scan`'s opener test) is guaranteed a blank
  line above it, so `;` followed by `/**` does not read as one run of fields.
  The rule is bounded:
  - it applies only at [`SeqLevel::Item`](/crates/6-tools/axle_fmt/src/lower/mod.rs),
    for declarations and aggregate members; inside a block a doc comment is a
    remark on the next statement, and an enum variant is a *list entry*
    ([`SeqLevel::Variant`](/crates/6-tools/axle_fmt/src/lower/mod.rs));
  - never before the first entry of a body or file (`push_sep` emits no
    separator there);
  - never for an *undocumented* member, so a run of fields, with or without
    ordinary `//` or `/* … */` remarks, stays tight;
  - `max_blank_lines` stays authoritative for the cap.
- **`match type`** (`exprs/matching.rs`) — the compile-time type switch is
  rebuilt arm-by-arm (`Pattern => body,`) rather than sliced verbatim, so a
  nested switch re-indents and the output stays idempotent. A `_ where Self: A + B` blanket guard and an `unsupported "msg"` failure arm are
  rendered in their surface spelling.

## What the formatter is not allowed to change

**A construct the lowering forgets to print is a construct deleted from the
user's source**, because `axle fmt` rewrites the file in place.

Nothing goes red when that happens: the output still parses and still means
*something*. Examples are a `static` field that becomes a per-instance slot, an
`extern "C"` class whose layout the compiler is then free to rearrange, or an
enum whose methods are gone.

So **the lowering must name every modifier the AST carries**, and these tests
hold it:

| Scope | Test file (`crates/6-tools/axle_fmt/tests/`) | Asserts |
|---|---|---|
| per construct | `crates/6-tools/axle_fmt/tests/preserves_the_program.rs` | `static`, a call's explicit type arguments, an enum's methods, a class's `when T is Bound { … }` group and the `extern` marker survive a round trip |
| per tree | `crates/6-tools/axle_fmt/tests/declaration_identity.rs` | what the parser understood of each declaration is equal before and after a format |
| over the corpus | `preserves_the_program.rs` | the count of `static` / `extern` / `fn` does not drop |

- **Per tree** compares types, generic bounds with their arguments, annotation
  arguments, modifiers, file-scope `var` and extern blocks (empty or not). It
  finds what token counts miss: a bound list read as two parameters, or a
  function type swallowing the `| null` after it.
- **The corpus** is every `.axle` file under `tests/samples/compile_pass`,
  `examples` and `crates/5-stdlib` that `format_source` accepts; a declined file
  is skipped. Those three keywords can only be *lost*, so comparing them reports
  a deletion without reporting a reformat.
- The same corpus pass asserts that the output re-parses and that formatting it
  again changes nothing. **Idempotency is what `--check` rests on**: an output
  that is not a fixed point reports every file as unformatted, forever.

### Two spellings the AST cannot tell apart, and the flags that can

Some surface forms reach the lowering already collapsed into the form they are
sugar for, and the type alone then says the wrong thing. The parser records two
of them beside the value, the way `Expression::parenthesized` is recorded, and
only this crate reads them:

| written | reaches the AST as | the flag |
|---|---|---|
| `Vec3 { x, y }` | `FieldInit { name: "x", value: Identifier("x") }` | `FieldInit::shorthand` |
| `fn f() { … }` | `return_type: Void` | `FunctionDecl::return_clause_written` |

The formatter cannot recover either one by judging the value:

- a `FieldInit` whose value is the identifier of its own name may have been
  written either way;
- so may a `Void` return type.

Picking one spelling would rewrite the author's, in one direction or the other,
which is why both directions are tested.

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

**Every slice runs over the declaration's extent** (`Declaration::extent`): from
its first token, ahead of the annotations and `pub`, through its last (the `;`
or the closing `}`). The parser records it, so nothing is scanned.

- Lines are kept as written, trailing whitespace included (`Doc::Verbatim`): a
  string literal may span lines and its trailing spaces are part of its value.
- The verbatim path drains the interior comments from the trivia cursor, so they
  are not emitted twice and the pass stays idempotent.

A range that does not address the source emits nothing and is noted on the
context (`LowerCtx::note_unusable_span`, first one kept); `render` hands it to
`format_checked`, which refuses the file. `format_source` has no way to carry
it and returns the unproven text, which is why a driver that writes goes
through the checked door.

## Comment preservation (`comments.rs`)

The parser stores no comment on any AST node, so printing the AST alone would
delete every comment.

```text
axle_lexer::tokenize_with_trivia ──► comment spans
                                          │
                                          ▼
                      comments::Trivia (cursor sorted by start offset)
                                          │ drained in source order
                                          ▼
            sequencer re-emits each comment ahead of the nearest
                  following item or statement
```

The lexer's skip rule is what notes a comment down
(`crates/1-frontend/axle_lexer/src/trivia.rs`), so a backtick template holding
`'` or `//` is never misread as a comment.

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

**Granularity:** leading and standalone comments are preserved at item or
statement granularity. Same-line **trailing** comments (`x = 1; // note`) stay
on their node's line (`Trivia::take_trailing`). A run of consecutive trailing
comments is aligned to a common column (`lower_seq_spaced`: capture each node's
flat width, then `align_columns` picks the column).

The padding is decided *before* the node is rendered, so two things bound the
column:

| Bound | Rule | What goes wrong without it |
|---|---|---|
| node width | measured against `max_line_width` less `LowerCtx.indent_cols` | a statement that fits only by forgetting its indentation is called single-line |
| comment width | the column leaves room for the widest comment in the run | the comment lands after the broken tail, the next run moves it back: no fixed point |

Blank-line spacing between items is preserved up to
`max_blank_lines`, counted from the run of whitespace immediately before
each node (robust to a compound statement's AST span under-covering its
trailing block).

**Where a member's comments attach**
(`crates/6-tools/axle_fmt/src/lower/decls/member_span.rs`). "Ahead of the nearest
following item" is a byte offset. The parser opens the span of a method,
constructor, destructor or field at its first token (annotation, modifier or
keyword).

- Everything the trivia cursor holds before that offset re-emits above the member.
- A comment is therefore drained by the sequence of the member it documents,
  never by the body of the member above or inside it.
- A span that did not open at the first token would move the member's comments;
  `crates/6-tools/axle_fmt/tests/format_decls.rs` pins each shape.

The member walk itself reads no source, but two scans of the author's text
remain in this slice: a field opens an alignment run where a blank line or a
leading comment / annotation block precedes it (`decls/members.rs`), and a `use`
run is left unsorted when a comment touches it (`lower/decls/uses.rs`). An `extern … from` block's start is not one of them — the parser records the block's span.

### Extern blocks

An `extern "<abi>" from "<lib>" { … }` block reaches the AST desugared into one
import per member. Each import carries `ExternBlockOrigin`: the library, how many
leading annotations the block wrote, and the block's own span.

- **That span is the block's identity**: members that share it are one block, so
  two blocks over one library written side by side stay two.
- A block with no member has no declaration to carry the origin. The parser lists
  it on `Program::empty_extern_blocks`, and the formatter puts it back by
  position, printing `extern "<abi>" from "<lib>" {}` with its annotations and any
  comment written inside.
- A member is lowered with its marker and the block's annotations already printed
  (`Enclosure`), so nothing is stripped from its text afterwards.

The known gap, zero-init `T[N]` array constructors, is listed under Limits / Uncabled.

## Formatting directives

| Directive | Effect |
|---|---|
| `// fmt: off` … `// fmt: on` | fences a byte range the lowering re-emits untouched |
| `// fmt-ignore` | skips the one construct written on the next line |

The comment scan lifts the directives into byte ranges (`FmtOffRegion` in
`crates/6-tools/axle_fmt/src/comments/directives.rs`). An item whose span meets
one is sliced back out of the source (`lower::top_item_doc` →
`verbatim::verbatim_lines`). The markers re-emit as ordinary comments, so the
region is detected again on the next pass: that is the fixed point the feature
rests on.

**Item granularity is the contract.** The constructs the directives guard (a
SPIR-V table, a LUT, an atlas) are declarations. Slicing single statements would
have to re-indent their lines to the block's depth, which no byte scanner can do
faithfully.

| Case | Behaviour |
|---|---|
| a directive inside a function or item body | an ordinary comment; canonical layout applies |
| a directive written after code (`x = 1; // fmt: off`) | ordinary prose: a directive owns its line |
| `// fmt: off` never closed | runs to the end of the file |
| a fenced run of `use` declarations | not sorted |
| the gaps *between* fenced items | still the sequencer's: blank lines capped, trailing comment re-padded |

What a region keeps byte for byte is each item itself. The `trait` / `@derive`
verbatim path slices the same `Declaration::extent`.

## Use layers

A `use` block reads fastest grouped by how far it reaches
(`lower/decls/uses.rs`). Each contiguous run of `use` declarations sorts by
layer, lexicographically within a layer:

1. the standard library;
2. external packages (any root the layer table does not name);
3. this project's other crates;
4. this crate.

| Spacing rule | Behaviour |
|---|---|
| between layers of a run the sort ordered | one blank line (`SortedRuns::separation`); `max_blank_lines` caps it |
| inside a layer | glued: an authored blank belonged to the replaced order |
| a run the author's comments touch | left alone (`Trivia::has_comment_between`), and not forced apart |
| `use_sort = "none"` | no sort, and the blanks are the author's |

The guarded range is the comment block standing **directly** above the run
(`comments::leading_block_start`). A file header separated by a blank line
belongs to the file, so it does not stop the sort.

## Drivers

| Driver | Door | Output |
|---|---|---|
| **CLI** `axle fmt [files…]` | `format_checked` | rewrites, or reports |
| **LSP** `textDocument/formatting` | `format_checked` | one whole-document `TextEdit` |
| **MCP** `axle_fmt` | `format_checked` | `check` / `diff` / `full` over `inline` or `file` source |

**CLI flags.** `axle fmt [files…] [--check] [--diff] [--json]`. With no paths,
every `.axle` file under the current directory is formatted (`target`, `.git`
and `node_modules` are skipped). Config is resolved per file from its owning
project. The three reporting modes never write, and `--json --diff` adds the diff
to each JSON entry.

| Flag | Does |
|---|---|
| `--check` | lists files that would change, exits non-zero |
| `--diff` | shows the change as a coloured line diff (`axle_fmt/src/edits/diff.rs`), same exit contract |
| `--json` | prints the stable report editors and CI gate on: `schema_version` first, one entry per file with its status; with `--diff`, its plain-text diff |

**LSP.** It answers `Ok(None)` on a formatter error (un-parseable mid-edit), on a
`[fmt]` table it cannot read, and for a buffer already canonical. The buffer is
never damaged.

**MCP** (`crates/7-dev/axle_mcp/src/tools/handlers/fmt.rs`).

- A `file` resolves the owning project's config through `config_for_project`; an
  `inline` snippet uses the formatter default.
- It shares the line diff (`edits/diff.rs`) with the CLI.
- Source that does not lex or parse comes back with diagnostics, unrewritten.

## The checked door and the config door

**`format_source` renders; a driver that writes a file takes its text from
`format_checked`** (`crates/6-tools/axle_fmt/src/gate/checked.rs`). It returns an
`Outcome` (`Unchanged`, `Changed` with the text and minimal line edits, or
`Refused`) and proves five things first:

1. the source is inside the `FormatBudget` (size, and a deadline checked between
   stages);
2. the lowering copied every range it had to copy verbatim: a range that does
   not address the source (inverted, past the end, inside a character) is
   recorded on the `LowerCtx` and refused as `Refusal::UnusableSpan` with the
   range named, rather than surfacing as a token drift of the text it left out;
3. the source and the output agree (`verify_identity`, `gate/identity.rs`):
   - a source that does not lex is refused (`IdentityDrift::SourceDoesNotLex`),
     never passed;
   - the output lexes to the same token stream and the same ordered comment texts;
   - only these are erased before comparing: grouping parentheses, commas,
     semicolons, the `!is` spelling, whitespace inside a `${…}` hole (string text
     outside holes is compared exactly), and the order of a contiguous top-level
     `use` run under `use_sort = "layers"`;
   - everything else, statement position included, is compared in order, as are
     a call's parenthesis and a one-element tuple's comma;
4. the output parses;
5. formatting the output changes nothing.

`EditScript::between(before, after)` (`edits/edit.rs`) folds the line diff into contiguous
replacements an editor can apply without replacing its whole buffer.

**The config door.** A configuration enters through `config_for_file`
(`config/config_check.rs`):

- a nearest `axle.toml` that does not load is a
  `FmtConfigError::ManifestUnreadable`, never the defaults;
- every numeric key is range-checked: `max_line_width` and
  `single_line_if_max_width` up to 1000 columns, `indent_width` 1 to 16,
  `max_blank_lines` up to 16;
- `config_for_project` applies the same check to an already-discovered model.

**Files.**

- A CRLF source is written back with CRLF (`edits/line_ending.rs`): the renderer
  emits `\n` and the dominant ending is applied once to the finished text.
- `collect_axle_files` (`files/walk.rs`) does not follow symbolic links, and
  errors on a directory nested deeper than its cap rather than reporting an
  uncovered tree as clean.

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
