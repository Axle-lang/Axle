# Front end — source text to AST

**What.** `axle_lexer` turns bytes into tokens and `axle_parser` turns tokens into an
[`axle_ast::program::Program`](/crates/0-base/axle_ast/README.md). **Why.** A phase that decides nothing about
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
  │   block:     parse_statement / parse_block; the error's Recovery decides (Resync, DiscardStatement or AlreadyConsumed)
  │   expression: Pratt loop (parse_expression_bp); infix and postfix precedence in operator.rs
  ▼
axle_ast::program::Program  +  Vec<ParseError>        no semantic checks: sema starts here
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
| `axle_lexer/src/lexer.rs` | the `logos` driver; tracks spans and recovers rather than stopping, so one bad escape still yields the tokens around it. It settles the one boundary a rule cannot see: `!is` before a byte that continues a name is `!` and that name (`!isnew`). A byte order mark at the start of the file is stepped over |
| `axle_lexer/src/token.rs` | the token set, as one table with a row per spelling: the lexer's rule, the text a diagnostic quotes (`Token::spelling`) and the reserved words (`KEYWORDS`) all come from it |
| `axle_lexer/src/refusal.rs` | why a rule refused what it matched, and on which bytes; the wording is in `axle_lexer/src/error.rs` ([the table](parse-errors.md#what-the-lexer-refuses)) |
| `axle_lexer/src/literals/` | numbers (`number.rs`), what stands between quotes (`quoted.rs`), the holes of a string (`text.rs`) and escapes (`escape.rs`), the places bytes stop being themselves; also the encoder of the string alphabet (`escape_body`, `escape_string_body`), so the formatter re-quotes with the table the decoder reads |
| `axle_lexer/src/brackets.rs` | bracket matching over tokens: `matching_close` (a refusal is a value) and `innermost_open_before` (stray closers tolerated), three families kept apart |
| `axle_lexer/src/doc_scan.rs` | the documentation of a source, made of the comments `trivia.rs` noted down, for `axle_doc`, the stdlib build and the LSP |
| `axle_parser/src/parser/` | the cursor (`cursor.rs`), the recovery primitives (`recovery.rs`), `parse_program` |
| `axle_parser/src/declarations/`, `statements/`, `expressions/`, `types/` | one directory per syntactic family |
| `axle_parser/src/operator.rs` | precedence and associativity, in one table (token-keyed; `axle_ast`'s `BinaryOp::binding_power` is the node-keyed twin a printer reads, and the two must agree) |
| `axle_parser/src/error.rs`, `axle_parser/src/messages.rs` | an error's **shape** and its **wording**, split so a message is edited once |

## Reserved and contextual words

A word is **reserved** only when it can never be a name. A modifier or verb that is a word only where the
grammar needs it stays an ordinary identifier everywhere else — `share`, `unshare`, `downgrade`, `upgrade`
and `copy` before an operand, and `unzeroed` between `new` and an array head. `drop` is not among them: it is a reserved word, listed in `KEYWORDS`.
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
| expressions, types and patterns | a parenthesised operand, a generic argument, a lambda body, a right-associative operator, a nested pattern | `MAX_PARSE_DEPTH` | `with_depth(Nesting::Expression, …)` around `parse_expression_bp`, `parse_type` and the pattern parser (and the `extern` marker of a type, which re-enters the base-type parser) |
| statements | a block inside a block, one more `else if` on a ladder, a `defer` of a `defer` | `MAX_STATEMENT_DEPTH` | `with_depth(Nesting::Statement, …)` around `parse_statement` and around each `else if` link |
| chains | the operators of `a + b + c`, the calls and selectors of `a.b().c[0]`, the suffixes of `i32[][]` | `MAX_EXPRESSION_CHAIN` | `count_chain_link` in the Pratt loop and in `parse_array_suffix` |

A chain needs its own bound because a loop builds it: the parser's recursion stays flat however long it is, and yet
the tree is as deep as the chain is long. A statement nest needs its own because it never passes through an
expression entry. The numbers sit below the depth at which the heaviest reader overflows the smallest shipped stack
(a Windows main thread), with margin, and above anything the repository's own programs write; an `else if` ladder
that long is a `match`, and the diagnostic says so.

The bound is only worth its number if what it admits is readable, so a test in `axle_sema`
(`crates/2-sema/axle_sema/tests/pipeline/nesting_limits.rs`) builds the deepest program the parser accepts in each shape, and all of them at once,
and analyses it on a 1 MiB stack. A refusal is a signposted error that **discards the whole statement** it
interrupted (see [`parse-errors.md`](parse-errors.md)), so one construct past a bound earns one error.

## Recovery

`parse_program` calls `parse_top_level_item` and, on an error, records it and **synchronises** to the next
token that can start a declaration. One bad declaration therefore does not drop its well-formed siblings.

The stop set names every declaration head, `exception` included. It reaches `impl` through the contextual-word test `at_impl_block`, since no token variant spells it.

Inside a block the same idea is local:

- `synchronize_in_block` drops the rest of the refused statement, up to its `;`, the next statement start or the block's own `}`. That `}` is **not consumed**, because consuming the closer would discard the whole function body.
- `expect_semicolon_recovering` records a missing `;` at the end of the statement just parsed and keeps going.
- Inside a type body, `skip_type_member_from` does the same for a member. Both close the brackets the construct has opened first, so what is left of a parameter list, a literal or a body is not read as something new.

Every recovery step makes forward progress. A loop that can call a failing production without consuming a token is a defect.

The details of what an error carries, how a refusal consumes the construct it refused, and which constructs
of other languages are refused at which word are in [`parse-errors.md`](parse-errors.md).

## Invariants

- No panic on any input — the language server lexes and parses half-typed text continuously. The recursive entries (expressions, types, statements, `else if` links and expression chains) are each under a depth guard (see the Bounded depth section above).
- One mistake earns **one** error. A refusal consumes what it refused so the rest of the function is not read as something else.
- Infix and postfix precedence live in one table (`operator.rs`); the prefix and member binding powers are constants in `axle_ast`'s `expression/operators.rs`, and the postfix step is in `operator.rs`. None is restated per call site.
- Literals are read back from their span; the AST never re-derives a spelling from a parsed value.

## Tests

`cargo test -p axle_lexer -p axle_parser`. The parser's `fuzz_smoke` pushes deterministic random bytes through
`tokenize` and `parse_program` on every run, the stable-toolchain complement to the libfuzzer targets in
`crates/7-dev/axle_fuzz/`. The formatter's `preserves_the_program` holds the repository corpus through this parser at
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
- [`crates/1-frontend/axle_lexer/README.md`](/crates/1-frontend/axle_lexer/README.md) and [`crates/1-frontend/axle_parser/README.md`](/crates/1-frontend/axle_parser/README.md) — the two crates as shipped
