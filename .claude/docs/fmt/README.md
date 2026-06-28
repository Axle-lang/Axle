# Formatter (`axle_fmt`)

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

## Lowering (`lower/`), split by language taxonomy

| Module | Owns |
|---|---|
| `lower/mod.rs` | `LowerCtx`, the program / block sequencer (`lower_seq`), blank-line preservation, the `punctuated` list helpers |
| `lower/decls.rs` | functions, variables, type aliases, `use`, annotations, the `pub` marker |
| `lower/aggregates.rs` | `class` / `struct` / `interface` / `enum` and their members |
| `lower/stmts.rs` | `let`/`if`/`while`/`for`/`match`/`try`/`return`/`defer`/blocks/… |
| `lower/exprs/` | expressions (`mod.rs` dispatcher) + operator precedence / literal escaping (`atoms.rs`) |
| `lower/types.rs` | type syntax (surface spelling, generics, SIMD, nullable, …) |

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

Project overrides arrive as `FmtOverrides` (all optional). `axle_project`
parses the `[fmt]` table into a plain-data `FmtSection` and exposes it on
`ProjectModel.fmt`; the L4 drivers map it field-by-field to `FmtOverrides`
and call `FmtConfig::from_overrides`. This keeps `axle_project` free of a
dependency on `axle_fmt` — the conversion lives at the call sites
(`axle_cli::commands::fmt`, `axle_lsp::requests`).

## Comment preservation (`comments.rs`)

The lexer discards comments and the parser stores none on AST nodes, so
the formatter would delete every comment if it printed the AST alone.
`comments::Trivia` re-scans the raw source (the span-based approach
`axle_lexer::doc_scan` uses) for every line / block / doc comment, sorted
by start offset. The sequencer drains this cursor in source order,
re-emitting each comment ahead of the nearest following item or
statement.

**Granularity (current state):** leading and standalone comments are
preserved at item / statement granularity. Blank-line spacing between
items is preserved up to `max_blank_lines`, counted from the run of
whitespace immediately before each node (robust to a compound
statement's AST span under-covering its trailing block).

**Known limitations (tracked, not yet implemented):**

- Same-line **trailing** comments (`x = 1; // note`) are reattached to the
  following node rather than kept on the line — full inline fidelity is a
  follow-up.
- `@vectorize` / `@unroll` **loop decorators** are parsed into a
  `vectorize_hint` (not a comment or annotation node) and are not yet
  re-emitted.
- A zero-init `T[N]` array constructor is rendered verbatim from the
  source slice, because the element type survives on the AST only as a
  synthesised default value.

## Drivers

- **CLI** — `axle fmt [files…] [--check]`. With no paths it formats every
  `.axle` file under the current directory (skipping `target` / `.git` /
  `node_modules`); `--check` lists files that would change and exits
  non-zero. Config is resolved per file from its owning project.
- **LSP** — `textDocument/formatting` returns a single whole-document
  `TextEdit`. On a formatter error (un-parseable mid-edit) it returns
  `Ok(None)` so the edit never crashes the buffer.
