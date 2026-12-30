# Parse errors — what one carries, and when it names the fault

**What.** A `ParseError` is a message, a span, an optional **hint**, and optional labelled secondary spans.
**Why.** The first thing a user reads about a mistake is the parser's sentence: it must point at the wrong word,
once, and say what to write.
**How to read it.** A **signposted** error is one that carries a hint. It claims the author wrote something
wrongly, which changes how speculation and recovery treat it.

| Question | Section |
|---|---|
| What fields does an error carry? | [The error](#the-error) |
| Why did the parser not try another shape? | [Signposted against "did not fit"](#signposted-against-did-not-fit) |
| `switch`, `loop`, `elif`, `native`, `async` … | [Constructs refused by name](#constructs-of-another-language) |
| Why did a whole statement vanish after one error? | [A refusal of the whole statement](#a-refusal-of-the-whole-statement) |
| What does the lexer refuse? | [What the lexer refuses](#what-the-lexer-refuses) |
| How do I add a refusal? | [Adding a refusal](#adding-a-refusal) |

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

A refusal that stops at the wrong word leaves the rest to be parsed as something else. `loop { i = i + 1; }`
read as a name followed by a struct literal fails at the first `.`, and recovery then reads the function body as
class members.

So the refusal **consumes the construct it introduced** (`skip_head_and_block`):

- a head of balanced parentheses, a signature or a type, then the `{ … }` block;
- for `elif` and `unless`, also a trailing `else` chain.

Parsing resumes after it, and one mistake earns one error.

## Constructs of another language

Refused at the word that is wrong, **only in the shape that cannot be anything else**.

| Refused in | Rows |
|---|---|
| `statements/foreign.rs` | most rows of the table below |
| `expressions/` | the word operators (`and`, `or`, `not`), `println!`, `.` on a primitive type |
| `declarations/mod.rs` | a stray `}` (top-level arm) |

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
| `new shared C(…)` | `new` followed by `shared` and then a second identifier | `shared` | `share new C(…)` |
| a stray `}` | a closer with no block open | the brace | an earlier `}` already closed it, or a `{` is missing above |

None of these words is reserved, so the guard is the **negative case**: a function named `switch`, a variable
named `loop`, `def` or `and`, and a function named `not` called with parentheses keep working.

Guard: `statements/foreign_tests.rs` asserts, for each refusal, **one** error, a span on exactly the word, a hint
naming the correct form, and the lookalike identifier still parsing.

### Other spellings refused by name

| Written | Where | Hint names |
|---|---|---|
| `native fn`, `native struct`, `native class` | `declarations/retired_spelling.rs` | `extern "C"` |
| `async` before a declaration, `fn` or `impl` | `declarations/retired_spelling.rs` | `spawn f(…)`, or remove `async` |
| `i32.member` (a static of a primitive) | `expressions/primitive_type.rs` | `i32::member` |
| `unzeroed` not before an array head | `expressions/alloc.rs` | an array allocation |
| a class method with no receiver | `declarations/structs/class.rs` | both receiver spellings |

`native` and `async` are refused only ahead of a declaration keyword, so a variable or field of that name keeps
working.

## A refusal of the whole statement

Most errors leave the cursor mid-statement, and resynchronising from there (`synchronize_in_block`: skip to the
next token that can start a statement) is the right guess.

A refusal of the **shape** of a statement is different. A nest or a chain past its bound
([`README.md`](README.md#bounded-depth)) stops the parser deep inside the construct, where every token left looks
like the start of a statement. Resynchronising would give one error per token for one mistake.

So such an error carries `Recovery::DiscardStatement` (`ParseError::discarding_statement`). The block loop that
catches it returns to where the statement began and consumes all of it (`discard_statement_from`).

Where a statement ends depends on how it begins:

| The statement | Ends at |
|---|---|
| Carries a block | The `}` of its body, then goes on through `else`, `catch`, `finally`, or the `while` of a `do` |
| Anything else | Its `;` |

Brackets are balanced on the way. A closer with nothing open belongs to the enclosing block and is left alone.

Returning to the start also undoes the `>>` splits made inside the dropped statement (`undo_token_splits_to`, the door `with_speculation` rolls back through). The token array is then what the lexer produced.

A `do … while (cond);` ends at the `;` after its condition. An `@annotation(…)` or `defer` in front of a statement does not change what kind of statement it is.

The refusals are signposted (a hint names the way out: a `let`, a function, a `match`), so a speculative parse
reports one instead of retrying another reading of the same text.

## What the lexer refuses

A token rule that knows the mistake says so (`Refusal`: a reason and the bytes at fault), instead of leaving the
bytes to be read as other tokens. A `LexError` is one message and one span: the message carries what to write.

| Written | Span | What is read next |
|---|---|---|
| `"abc` with no closing `"` on its line | from the quote to the end of the line | the next line |
| `'a` with no closing `'` on its line | from the quote to the end of the line | the next line |
| a backtick or a `/*` nothing closes | the opener | nothing: the opener encloses the rest of the file |
| `''`, `'ab'` | the literal | what follows it |
| `"\q"`, `"\u{zz}"` | the escape alone | what follows the literal |
| a `${` with no `}` in its string | the `${` | what follows the literal |
| `123abc`, `1e10`, `0b12` | the digits and the letters stuck to them | what follows them |
| `99999999999999999999` | the number | what follows it |
| `#`, an accented letter, an invisible space | the character | what follows it |

The rule for an opener that nothing closes costs nothing on a sound file: the longest match reaches it only when the
rule for the closed form fails.

## Adding a refusal

1. Name the shape that cannot be anything else; write the **negative** test first.
2. Put the message and the hint in `messages.rs` as constants (CONV-008).
3. Consume the construct (`skip_head_and_block`) so no cascade follows.
4. Mark the error `ParseError::already_consumed` (`Recovery::AlreadyConsumed`, read through
   `ParseError::resynchronises`). The block, the type body and the top level skip a token before they scan for the
   next item, so an unmarked refusal loses the first token of what follows.
5. Assert in a test: error count is one, the span covers exactly the word, the hint names the form, and the
   lookalike name still parses.
6. Update the public table in `docs/public/errors/errors.md` ("A construct from another language").

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Constructs of other languages not listed above | not refused by name; they surface as the generic "expected …" | `statements/foreign.rs`, one more `ForeignStatement` arm |

## See also

- [`README.md`](README.md) — the front end as a whole
- [`../errors/README.md`](../errors/README.md) — the diagnostic rules sema's errors follow
