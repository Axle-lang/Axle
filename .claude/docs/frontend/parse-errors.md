# Parse errors — what one carries, and when it names the fault

**What.** A `ParseError` is a message, a span, an optional **hint**, and optional labelled secondary spans.
**Why.** The first thing a user reads about a mistake is the parser's sentence; it must point at the word that
is wrong, once, and say what to write. **How.** An error is *signposted* when it carries a hint; a signposted
error is a claim that the author wrote something wrongly, which changes how speculation and recovery treat it.

## The error

| Field | Meaning |
|---|---|
| `message` | what is wrong, in the language's words; the text lives in `messages.rs`, never inline at the site |
| `span` | the token (or construct) the error is about — **exactly** the wrong word, not the token after it |
| `hint` | what to write instead; its presence makes the error *signposted* (`is_signposted`) |
| `labels` | secondary spans, e.g. "opening `{` here" on a missing `}` |

Builders: `error` (at the current token), `error_at` (an explicit span, for a construct already consumed),
`error_hint` (current token, with a hint), `ParseError::with_hint` and `with_label`.

## Signposted against "did not fit"

Two situations look alike from the outside and must not be treated alike:

- A branch **did not fit** (`expected )`): the parser tries another shape; the error is discarded.
- A refusal **names the fault** (`loop` is not a statement): the author wrote a specific thing wrongly.
  There is no other branch, so it is returned as `Speculation::Refused`, kept in the accumulator, and reported —
  discarding it would hand the author the next branch's "expected `)`" about a token they never typed.

```text
speculative attempt (with_speculation)
  ├─ parses                            → Fit(value)      commit
  ├─ fails, error without a hint       → NoFit           rewind position and errors; try the next shape
  └─ fails, signposted (has a hint)    → Refused(error)  keep it, report it; no other branch
```

## A refusal consumes what it refused

A refusal that stops at the wrong word leaves the rest of the construct to be parsed as something else:
`loop { i = i + 1; }` read as a name followed by a struct literal fails at the first `.`, and recovery then reads the
function body as class members. So the refusal **consumes the construct it introduced** (`skip_head_and_block`: a
head of balanced parentheses, a signature or a type, then the `{ … }` block; for `elif` and `unless` also a trailing
`else` chain) and parsing resumes after it. One mistake earns one error.

## Constructs of another language

Refused in `statements/foreign.rs`, at the word that is wrong, **only in the shape that cannot be anything else**:

| Written | Shape that triggers it | Span | Hint names |
|---|---|---|---|
| `loop { … }` | `loop` before `{` | `loop` | `while (true) { … }` |
| `switch (x) { … }` | `switch` before a `( … ) {` head | `switch` | `match` |
| `foreach (x in xs) { … }` | `foreach` before a head and block | `foreach` | `for (item of items)` |
| `elif`, `elsif`, `elseif` | before a head and block | the word | `else if` |
| `unless (c) { … }` | before a head and block | `unless` | `if (!condition)` |
| `function` / `def` / `fun` / `func` | before a name and `(` | the word | `fn name(…) : ReturnType` |
| `for x in xs`, `for (x : xs)` | after `for`, an identifier then `in` or `:` | the separator | `of` |
| `fn f() -> T`, `fn f() T {` | after the parameter list | the arrow or the type | `: ReturnType` |
| `a and b`, `a or b`, `not a` | after a finished operand (or before an operand) | the word | `&&`, `\|\|`, `!` |
| `println!(…)` | a call with `!` | the `!` | the call without it |
| `new shared C(…)` | `new` followed by `shared` | `shared` | `share new C(…)` |
| a stray `}` | a closer with no block open | the brace | the brace is not open |

Because none of these words is reserved, the guard is the negative case: a function named `switch`, a variable
named `loop`, `def` or `and`, and a function named `not` called with parentheses keep working. Each refusal is
pinned by tests that assert **one** error, a span on exactly the word, a hint naming the correct form, and the
lookalike identifier still parsing (`statements/foreign_tests.rs`).

## A refusal of the whole statement

Most errors leave the cursor in the middle of the statement, and resynchronising from there
(`synchronize_in_block`: skip to the next token that can start a statement) is the right guess. A refusal of the
**shape** of a statement is different: a nest or a chain past its bound
([`README.md`](README.md#bounded-depth)) stops the parser deep inside the construct, where every token left still
looks like the start of a statement, and resynchronising would read them one by one, each earning an error of its
own for one mistake.

So such an error carries `Recovery::DiscardStatement` (`ParseError::discarding_statement`), and the block loop that
catches it returns to where the statement began and consumes all of it (`discard_statement_from`). Where a
statement ends depends on how it begins: one that carries a block ends at the `}` of its body and goes on through
`else`, `catch`, `finally`, or the `while` of a `do`; any other ends at its `;`. Brackets are balanced on the way,
and a closer with nothing open belongs to the enclosing block and is left alone.
A `do … while (cond);` ends at the `;` after its condition, and an `@annotation(…)` or `defer` in front of a
statement does not change what kind of statement it is.

The refusals are signposted (a hint names the way out: a `let`, a function, a `match`), so a speculative parse
reports one instead of retrying another reading of the same text.

## Adding a refusal

1. Name the shape that cannot be anything else; write the **negative** test first.
2. Put the message and the hint in `messages.rs` as constants (CONV-008).
3. Consume the construct (`skip_head_and_block`) so no cascade follows, and mark the error
   `ParseError::already_consumed`: the block, the type body and the top level skip a token before they scan for the
   next item, so a refusal that already consumed its construct would otherwise lose the first token of what
   follows (`Recovery::AlreadyConsumed`, read through `ParseError::resynchronises`).
4. Assert in a test: error count is one, the span covers exactly the word, the hint names the form, and the
   lookalike name still parses.
5. Update the public table in `docs/src/errors/errors.md` ("A construct from another language").

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Constructs of other languages not listed above | not refused by name; they surface as the generic "expected …" | `statements/foreign.rs`, one more `ForeignStatement` arm |

## See also

- [`README.md`](README.md) — the front end as a whole
- [`../errors/README.md`](../errors/README.md) — the diagnostic rules sema's errors follow

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| Constructs of another language table: every row is "refused in `statements/foreign.rs`" | `and`, `or`, `not` and `println!` are refused in `expressions/`, not in `foreign.rs` | wrong | `crates/1-frontend/axle_parser/src/expressions/mod.rs` (`WORD_OPERATORS`, `parse_expression_bp_inner`), `crates/1-frontend/axle_parser/src/expressions/prefix.rs` (`parse_prefix`) |
| Stray `}` row is refused in `foreign.rs` | The stray-brace refusal is a top-level declaration arm | wrong | `crates/1-frontend/axle_parser/src/declarations/mod.rs` (`parse_annotated_declaration`) |
| `new shared C(…)`: shape is "`new` followed by `shared`" | Refused only when `shared` is followed by a second identifier; `new shared(1)` builds a class named `shared` | wrong | `crates/1-frontend/axle_parser/src/expressions/alloc.rs` (`refuse_retired_new_shared`) |
| Stray `}`: hint column reads "the brace is not open" | The hint is "an earlier `}` already closed it, or a `{` is missing above"; "not open" is the message text | wrong | `crates/1-frontend/axle_parser/src/messages.rs` (`HINT_UNMATCHED_CLOSING_BRACE`, `ERR_UNMATCHED_CLOSING_BRACE`) |
