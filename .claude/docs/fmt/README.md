# Formatter (`axle_fmt`)

**What.** The Axle source formatter: it rewrites a source file into one canonical layout, keeping every token and every comment.

**Why.** A formatter must never change what a program means. So it stops at the parser, and it prints every modifier the AST carries.

**How.** Source is parsed, its comments are re-scanned, and the tree is lowered to a width-aware document. A layout pass then renders the document to text.

`axle_fmt` is the Axle source formatter: a configurable, Prettier-style
pretty-printer. It is an **L3 driver-shared tool** — both `axle_cli`
(`axle fmt`) and `axle_lsp` (`textDocument/formatting`) call into it. It
depends only on `axle_common`, `axle_ast`, `axle_lexer`, and `axle_parser`
(it never reaches sema or codegen): **formatting stops at the parser.**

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
| `Text(s)` | the literal | the literal |
| `Line` | a space | newline + indent |
| `SoftLine` | nothing | newline + indent |
| `HardLine` | newline + indent (always) | newline + indent |
| `Group(d)` | lays `d` flat **iff** it fits `max_line_width` | breaks `d` |
| `Indent(d)` | `d`, +1 indent level on its breaks | same |
| `IfBreak(b, f)` | `f` | `b` (e.g. a trailing comma) |
| `Concat(v)` | left to right | left to right |

`doc::layout` renders the tree iteratively: each `Group` is laid out flat
when its flattened content **plus the text that follows on the line**
fits the remaining columns (the `fits` lookahead), broken otherwise. A
final pass trims trailing whitespace and guarantees a single terminating
newline.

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
| `lower/mod.rs` | `LowerCtx` and its two context fields, below; the `SeqLevel` enum |
| `lower/sequence.rs` | the program / block sequencer (`lower_seq`) and blank-line preservation |
| `lower/punct.rs` | the `punctuated` list helpers |
| `lower/decls.rs` | functions, variables, type aliases, `use`, annotations, the `pub` marker; the parent of the declaration slice below |
| `lower/decls/` | aggregate types — `aggregates.rs` (`class` / `struct` / `trait` / `enum` and their bodies), `members.rs` (one member reads as), `member_span.rs` (where a member begins), `extern_block.rs` (the `extern … { … }` block printed back) |
| `lower/stmts.rs` | `let`/`if`/`while`/`for`/`match`/`try`/`return`/`defer`/blocks/… |
| `lower/exprs/` | expressions (`mod.rs` dispatcher) + operator precedence / literal escaping (`atoms.rs`); `exprs/matching.rs` reconstructs a `match type T { Pattern => body, … }` arm-by-arm; `exprs/patterns.rs` lowers the value-`match` pattern grammar (variants, literals, ranges, or-patterns, struct shapes) |
| `lower/types.rs` | type syntax (surface spelling, generics, SIMD, nullable, …) |

The two context fields of `LowerCtx` carry the questions the `Doc` algebra
cannot answer:

- `indent_cols` is how deep the node will sit. It is opened one level at a
  time by `LowerCtx::indented`. The `Doc` algebra is free of columns on
  purpose, so this is the one column question asked before the renderer runs,
  and its answer decides where a trailing comment goes.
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

Project overrides arrive as `FmtOverrides` (all optional). `axle_project`
parses the `[fmt]` table into a plain-data `FmtSection` and exposes it on
`ProjectModel.fmt`; the L4 drivers map it field-by-field to `FmtOverrides`
and call `FmtConfig::from_overrides`. This keeps `axle_project` free of a
dependency on `axle_fmt` — the conversion lives at the call sites
(`axle_cli::commands::fmt`, `axle_lsp::requests`).

## Layout rules

Beyond width-driven wrapping, the lowerer applies a few shape rules:

- **Compact guard `if`** (`stmts::compact_if`) — a single-statement `if`
  with no `else` is kept on one line (`if (cond) { stmt; }`) when the rule
  is enabled (`single_line_if_max_width > 0`), the body holds exactly one
  *simple* statement (`return` / `break` / `continue` / `throw` / `free` /
  a bare expression — anything owning its own block stays expanded), the
  flat form fits the width budget, **and the author already wrote it on one
  line**. The rule is one-directional: it never collapses an `if` the
  author split across lines, and an interior comment forces the multi-line
  form (`Trivia::has_comment_before`).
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
  (declarations, aggregate members, enum variants — inside a block a doc
  comment is a remark on the next statement and its spacing is the
  author's), never before the first entry of a body or file (`push_sep`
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

## Verbatim re-emission (`lower/decls.rs`)

Two declaration kinds are re-emitted **verbatim** from their source slice
rather than reconstructed from the AST (`is_verbatim_decl` →
`verbatim_decl`, using `brace_balanced_end` to recover the full extent
when the AST span covers only the leading keyword):

- a **`trait`** — its `impl` blocks are not rebuilt from the AST, so
  slicing preserves them exactly instead of dropping them.
- a **`@derive` class** — the parser expands the derives into in-place
  methods, so reconstructing the AST would print those synthesised methods,
  which `@derive` then re-synthesises on the next compile (a
  duplicate-method error). The verbatim slice starts before the
  annotations and `pub`, so it carries them and skips the shared decl
  prelude.

The verbatim path drains the interior comments from the trivia cursor (the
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
node's flat width, then `align_columns` picks the shared column, bounded by
`ALIGN_MAX_SPREAD`).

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
following item" is a byte offset, and a class member does not carry the one it
starts at: a method's AST span opens at its body's `{`, and the comments
documenting it are on no AST node at all. The offset is therefore *derived* —
the walk answers the member's declaration keyword (`fn` / `constructor` /
`drop`), and everything the cursor holds before that keyword re-emits above the
member. Get it wrong in either direction and nothing disappears: the comment is
drained by the *body* sequence of the member it documents, i.e. printed inside
it, which is a reformat a reader reads as damage.

Two properties make the walk land where it should, and each is pinned by a test
in `crates/6-tools/axle_fmt/tests/format_decls.rs`:

- **the keyword is searched, not assumed at one position.** The walk starts at
  the nearest `;` / `{` / `}`, and that start is a *lower bound* on where the
  previous member ended rather than that end: a member may be terminated by a
  `,`, which no byte-level scan can tell from the comma inside a signature. So
  the walk steps over what it meets — comments, literals, the tail of the field
  above — and takes the keyword as a whole word, closed on both sides against a
  longer identifier.
- **a comment's body is not source.** The backward scan that finds the start
  skips the comment bodies it crosses — a `/* … */` block *and* a `//` line —
  because a `;` written inside a banner is not a member boundary. Without that,
  the forward walk begins inside the prose and reads the rest of it as code,
  answering a keyword the banner happens to spell.

The known gap, zero-init `T[N]` array constructors, is listed under Limits / Uncabled.

## Drivers

- **CLI** — `axle fmt [files…] [--check]`. With no paths it formats every
  `.axle` file under the current directory (skipping `target` / `.git` /
  `node_modules`); `--check` lists files that would change and exits
  non-zero. Config is resolved per file from its owning project.
- **LSP** — `textDocument/formatting` returns a single whole-document
  `TextEdit`. On a formatter error (un-parseable mid-edit) it returns
  `Ok(None)` so the edit never crashes the buffer.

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
