# Front end — source text to AST

**What.** `axle_lexer` turns bytes into tokens and `axle_parser` turns tokens into an
[`axle_ast::Program`](../../../crates/0-base/axle_ast/README.md). **Why.** A phase that decides nothing about
meaning can be total: it returns a tree and every error it found, never a panic, never a hang, and it
leaves every semantic question to sema. **How.** A `logos` lexer that recovers, a recursive-descent
parser with a Pratt table for expressions, a recovering driver, and a speculation primitive for the places
a prefix does not decide the shape.

## Main path

```text
source text
  │ axle_lexer::tokenize → Result<Vec<SpannedToken>, Vec<LexError>>
  │   (tokenize_recovering returns the tokens and the errors together, for the IDE)
  ▼
tokens, ending in Token::Eof
  │ axle_parser::parse_recovering → parse_program
  │   top level: parse_top_level_item; on error, synchronise to the next declaration start
  │   block:     parse_statement / parse_block; on error, synchronize_in_block
  │   expression: Pratt loop (parse_expression_bp); precedence in operator.rs
  ▼
axle_ast::Program  +  Vec<ParseError>        no semantic checks: sema starts here
```

## Entry and exit

- **Entry:** `tokenize(source)` returns `Result<Vec<SpannedToken>, Vec<LexError>>`; the stream always ends in `Token::Eof`.
- **Exit:** `parse_recovering(tokens)` returns the recovered `Program` **and** every accumulated `ParseError`,
  unconditionally. `parse(tokens)` is the same with a verdict: `Ok(program)` only when no error was found.
- **No semantic validation.** Name resolution, types and ownership are sema's. What comes out is the shape
  that was written, right or wrong. A parser that starts answering semantic questions has to be re-run when an
  answer changes.
- Every node carries a span taken from the tokens it spans; declarations and members also carry their
  **extent** (see [`../fmt/ast-trivia.md`](../fmt/ast-trivia.md)), which is what lets the formatter and the
  language server address a whole declaration.

## The pieces

| Piece | Role |
|---|---|
| `axle_lexer/src/lexer.rs` | the `logos` driver; tracks spans and recovers rather than stopping, so one bad escape still yields the tokens around it |
| `axle_lexer/src/token.rs`, `axle_lexer/src/keywords.rs` | the token set and the keyword table, held in lock-step by a completeness gate |
| `axle_lexer/src/literals.rs` | string escapes and numeric forms, the two places bytes stop being themselves |
| `axle_lexer/src/doc_scan.rs` | `/** … */` blocks are skipped by the lexer proper and recovered here for `axle_doc` and the LSP |
| `axle_parser/src/parser/` | the cursor (`cursor.rs`), the recovery primitives (`recovery.rs`), `parse_program` |
| `axle_parser/src/declarations/`, `statements/`, `expressions/`, `types/` | one directory per syntactic family |
| `axle_parser/src/operator.rs` | precedence and associativity, in one table |
| `axle_parser/src/error.rs`, `axle_parser/src/messages.rs` | an error's **shape** and its **wording**, split so a message is edited once |

## Reserved and contextual words

A word is **reserved** only when it can never be a name. A modifier or verb that is a word only where the
grammar needs it stays an ordinary identifier everywhere else — `share`, `unshare`, `downgrade`, `upgrade`
and `copy` before an operand, `drop` as a statement head, and `unzeroed` between `new` and an array head.
`own` is the exception among the verbs: it is reserved for the parameter prefix, so `own a` in an expression
is read from its token and has no reading as a name. The guard is a
negative test: a class, an element type or a variable of that name must keep working
(`new unzeroed(1)` is a construction, `new unzeroed[4]` an array of `unzeroed`).

## Speculation

Where a prefix does not decide the construct (`new T[n]` against `new T(args)`, a `for` head, a generic
`>>`), the parser **speculates**. `with_speculation` runs an attempt and returns one of three answers:

- `Fit(value)` — the attempt parsed; commit.
- `NoFit` — it did not fit; the position, the error accumulator and any token splits (a `>>` rewritten into
  two `>`) are back where the attempt started, so another shape can be tried.
- `Refused(error)` — the attempt refused the author's text **by name** (a signposted error). There is no
  other branch to try, and replacing it with the next branch's "expected `)`" would blame a token nobody
  wrote.

## Bounded depth

The parser is the one place that can refuse a tree before the readers that come after it meet it. Sema's lowering,
the formatter and the language server each recurse once per level of what the parser built, and an overflow aborts
the process instead of earning a diagnostic. So the parser bounds the **depth of the tree**, in three shapes, each
with its own constant in `axle_common::limits`:

| Shape | What deepens the tree | Bound | Where it is counted |
|---|---|---|---|
| expressions and types | a parenthesised operand, a generic argument, a lambda body, a right-associative operator | `MAX_PARSE_DEPTH` | `with_depth(Nesting::Expression, …)` around `parse_expression_bp` and `parse_type` (and the `extern` marker of a type, which re-enters the base-type parser) |
| statements | a block inside a block, one more `else if` on a ladder, a `defer` of a `defer` | `MAX_STATEMENT_DEPTH` | `with_depth(Nesting::Statement, …)` around `parse_statement` and around each `else if` link |
| chains | the operators of `a + b + c`, the calls and selectors of `a.b().c[0]`, the suffixes of `i32[][]` | `MAX_EXPRESSION_CHAIN` | `count_chain_link` in the Pratt loop and in `parse_array_suffix` |

A chain needs its own bound because a loop builds it: the parser's recursion stays flat however long it is, and yet
the tree is as deep as the chain is long. A statement nest needs its own because it never passes through an
expression entry. The numbers sit below the depth at which the heaviest reader overflows the smallest shipped stack
(a Windows main thread), with margin, and above anything the repository's own programs write; an `else if` ladder
that long is a `match`, and the diagnostic says so.

The bound is only worth its number if what it admits is readable, so a test in `axle_sema`
(`crates/2-sema/axle_sema/src/tests/nesting_limits.rs`) builds the deepest program the parser accepts in each shape, and all of them at once,
and analyses it on a 1 MiB stack. A refusal is a signposted error that **discards the whole statement** it
interrupted (see [`parse-errors.md`](parse-errors.md)), so one construct past a bound earns one error.

## Recovery

`parse_program` calls `parse_top_level_item` and, on an error, records it and **synchronises** to the next
token that can start a declaration, so one bad declaration does not drop its well-formed siblings. Inside a
block the same idea is local: `synchronize_in_block` advances to the next statement start or to the block's
own `}` **without consuming it**, because consuming the closer would discard the whole function body.
`expect_semicolon_recovering` records a missing `;` at the end of the statement just parsed and keeps going.
Inside a type body, `synchronize_in_type_body` resumes at the next member start and leaves the body's `}` in place.
Every recovery step makes forward progress; a loop that can call a failing production without consuming a
token is a defect.

The details of what an error carries, how a refusal consumes the construct it refused, and which constructs
of other languages are refused at which word are in [`parse-errors.md`](parse-errors.md).

## Invariants

- No panic on any input — the language server lexes and parses half-typed text continuously. The recursive entries (expressions, types, statements, `else if` links and expression chains) are each under a depth guard (see below).
- One mistake earns **one** error. A refusal consumes what it refused so the rest of the function is not read as something else.
- Precedence lives in one table, never per call site.
- Literals are read back from their span; the AST never re-derives a spelling from a parsed value.

## Tests

`cargo test -p axle_lexer -p axle_parser`. The parser's `fuzz_smoke` pushes deterministic random bytes through
`tokenize` and `parse_program` on every run, the stable-toolchain complement to the libfuzzer targets in
`crates/axle_fuzz/`. The formatter's `preserves_the_program` holds the repository corpus through this parser at
a fixed point.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A lossless tree (trivia on every node) | not built; extents plus a comment scan were enough for the formatter | [`../fmt/ast-trivia.md`](../fmt/ast-trivia.md), Phase 3 |

## See also

- [`parse-errors.md`](parse-errors.md) — errors, hints and the constructs of other languages
- [`../language.md`](../language.md) — the surface the grammar accepts
- [`../fmt/README.md`](../fmt/README.md) — the main consumer of the extents
- [`../overview/pipeline.md`](../overview/pipeline.md) — where the front end sits
- [`../../../crates/1-frontend/axle_lexer/README.md`](../../../crates/1-frontend/axle_lexer/README.md) and [`../../../crates/1-frontend/axle_parser/README.md`](../../../crates/1-frontend/axle_parser/README.md) — the two crates as shipped

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| Reserved and contextual words: `drop` as a statement head stays an ordinary identifier everywhere else | `drop` is a reserved keyword token; the lexer lists it in `KEYWORDS` and its reserved-word test requires it | wrong | `crates/1-frontend/axle_lexer/src/token.rs` (`Token::Drop`), `crates/1-frontend/axle_lexer/src/keywords.rs` (`KEYWORDS`) |
| Main path and Recovery: block errors go to `synchronize_in_block`, top-level errors to `synchronize` | `parse_block` dispatches on `Recovery`: `DiscardStatement` drops the whole statement, `AlreadyConsumed` skips nothing; `parse_program` synchronises only when the error resynchronises | missing | `crates/1-frontend/axle_parser/src/statements/mod.rs` (`parse_block`), `crates/1-frontend/axle_parser/src/parser/mod.rs` (`parse_program`), `crates/1-frontend/axle_parser/src/error.rs` (`Recovery`) |
| Invariants: "precedence lives in one table"; Main path: "precedence in `operator.rs`" | `operator.rs` holds the infix and postfix tables; prefix operands bind at `PREFIX_BINDING_POWER` and catch at `CATCH_BINDING_POWER`, both in `expressions/mod.rs`; `prefix_binding_power` is `#[allow(dead_code)]`, read only by unit tests | wrong | `crates/1-frontend/axle_parser/src/operator.rs` (`prefix_binding_power`), `crates/1-frontend/axle_parser/src/expressions/mod.rs` (`PREFIX_BINDING_POWER`, `CATCH_BINDING_POWER`) |
| Bounded depth: `Nesting::Expression` counted around `parse_expression_bp` and `parse_type` only | Pattern parsing is also counted under `Nesting::Expression` | missing | `crates/1-frontend/axle_parser/src/patterns.rs` (`with_depth`) |
| Invariants: depth guard "(see below)" | The Bounded depth section sits above the Invariants list | stale | `crates/1-frontend/axle_parser/src/parser/mod.rs` (`with_depth`) |
