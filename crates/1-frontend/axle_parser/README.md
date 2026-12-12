# axle_parser

`Vec<SpannedToken>` → [`axle_ast::program::Program`](../../0-base/axle_ast/). Recursive
descent, with a Pratt table for expression precedence.

## What is here

`parser/` holds the cursor: lookahead, and the recovery primitives every other
module leans on. Around it, one directory per syntactic family — `declarations/`
(functions, classes, traits, enums, structs, imports), `statements/`,
`expressions/` (the Pratt parser), plus `patterns.rs` for match arms and
`types/` for the surface type syntax, ownership qualifiers included.

`operator.rs` is the precedence and associativity table, in one place because
precedence written per call site is precedence that disagrees with itself.
`error.rs` and `messages.rs` split the error's *shape* from its *wording*, so a
message is edited once (CONV-008).

## What it refuses to do

**No semantic validation.** Name resolution, type checking and ownership are
[`axle_sema`](../../2-sema/axle_sema/)'s, and a parser that starts answering
them is a parser that has to be re-run when an answer changes. What comes out
here is the shape that was written, right or wrong.

## Invariants

- Every AST node carries a span, taken from the tokens it spans.
- **Recovery, not surrender.** On a syntax error the cursor syncs to the next
  declaration head (at top level) or to the closing `}` / next block item (inside
  a block) and keeps going, accumulating errors — one
  typo should not hide the twenty real problems below it.
- No panic on malformed input.

## Tests

```bash
cargo test -p axle_parser
```

The integration tests assert AST shape over fixtures. `fuzz_smoke.rs` is the
one to know about: it runs a deterministic random-bytes loop through `tokenize`
and `parse_program` on *every* run, which is the stable-toolchain complement to
the libfuzzer targets in [`axle_fuzz`](../../7-dev/axle_fuzz/) — a panic on garbage
input fails an ordinary PR instead of waiting for a nightly fuzz job.

## See also

- [`docs/internal/overview/pipeline.md`](/docs/internal/overview/pipeline.md) — where the parser sits
