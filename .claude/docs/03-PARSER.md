# 03 — Parser (`axle_parser`)

> **Layer** : L2 — Analysis. **Crate** : `crates/axle_parser/`.
>
> Le parser transforme le `Vec<SpannedToken>` du lexer en `ast::Program` (cf. 02-AST.md). Recursive-descent pour les déclarations, statements et types ; Pratt (top-down operator precedence) pour les expressions. Pure, sans I/O. Toutes les erreurs sont collectées avant retour.

> **Scope**: tokens → AST. Recursive-descent for declarations /
> statements / types, Pratt (top-down operator precedence) for
> expressions.
>
> **Layer**: L2. Pure, no I/O.
>
> **Inputs / outputs**:
>
> ```text
> Vec<SpannedToken>  →  Result<ast::Program, Vec<ParseError>>
> ```
>
> Sister docs: `01-LEXER.md` (token stream), `02-AST.md` (node
> shapes), `04-SEMA.md` (next phase). Error UX rules live in
> `specs/13-ERROR-MESSAGES.md`.

---

## 1. Architecture

### Two parsing styles, one driver

| Style | Used for | Why |
|-------|----------|-----|
| Recursive descent | declarations, statements, types | natural fit for unambiguous keyword-led grammar |
| Pratt (operator precedence) | expressions | clean precedence + associativity table, no left-recursion gymnastics |

`Parser::parse_program` is the single entry point exposed by
`lib.rs::parse`. It loops over top-level declarations, accumulating
errors and synchronising on parse failures so a broken file still
emits a partial AST + a diagnostic vector.

### Crate layout

```
crates/axle_parser/src/
├── lib.rs              entry: parse(tokens) -> Result<Program, Vec<ParseError>>
├── parser/
│   ├── mod.rs          Parser struct (state, NodeId allocator, parse_program)
│   ├── cursor.rs       peek / advance / check / expect / match_token
│   └── recovery.rs     error / add_error / synchronize / with_speculation
├── operator.rs         infix_binding_power + prefix/postfix tables (Pratt)
├── error.rs            ParseError type (kind, span, hint)
├── messages.rs         centralised user-facing diagnostic strings
├── types.rs            type expression parser
├── patterns.rs         match / destructuring patterns
├── declarations/
│   ├── mod.rs          parse_declaration dispatcher
│   ├── functions.rs    fn signatures, generics, throws, where clauses
│   ├── structs/        struct + class + interface + enum + type alias
│   ├── annotations.rs  `@vectorize(...)`, `@inline`, … attribute lists
│   └── use_decl.rs     `use` import statements
├── statements/
│   ├── mod.rs          parse_statement dispatcher
│   ├── if_stmt.rs      if / else
│   ├── loops.rs        for / while / do-while / for-of / for-in
│   ├── switch.rs       switch with case / default
│   ├── match_stmt.rs   match-as-statement
│   ├── throw_try.rs    throw, try-catch, try-with-resources
│   ├── jumps.rs        return / defer / unset / free / synchronized
│   └── variables.rs    let / const declarations
└── expressions/
    ├── mod.rs          Pratt driver (parse_expression / parse_expression_bp)
    ├── prefix.rs       prefix dispatcher: literals, ident, unary, `[...]`, struct-init, async primitives
    ├── infix.rs        binary, assignment, ternary, `??`, `as`, `is`, `..`
    ├── postfix.rs      call, `.`, `?.`, `[]`, `++` / `--`
    ├── alloc.rs        `new T(...)`, `malloc`
    ├── lambda.rs       paren / tuple / lambda disambiguation
    ├── strings.rs      `"…${expr}…"` interpolation lowering
    └── match_expr.rs   match-as-expression
```

Each file defines `impl Parser` blocks adding methods to a single
shared `Parser` struct — the type itself lives in `parser/mod.rs`.
This keeps state trivial and lets thematic groupings stay small.

### Parser state

Six fields, no more (see `parser/mod.rs`):

```rust
pub struct Parser {
    tokens: Vec<SpannedToken>,
    pos:    usize,
    errors: Vec<ParseError>,
    next_node_id: u32,
}
```

`next_id()` mints a fresh `NodeId` for every AST node. IDs are
dense u32 starting at 0 and are never reused — sema relies on this
for its `naming.ids` tables.

### Span propagation

Every AST node carries a `Span` (file id, byte range, line/col).
The pattern is uniform:

```rust
let start = self.current_span();
// … parse children …
let span = start.merge(self.previous_span());
self.make_expr(kind, span)   // or make_stmt
```

`make_expr` / `make_stmt` allocate the `NodeId` and bundle it with
the span. There are no spanless nodes; sema and the LSP both
depend on this invariant.

---

## 2. Operator precedence (Pratt table)

Source of truth: `operator.rs`. Higher number = tighter binding.
The Pratt loop in `parse_expression_bp` reads three queries —
`prefix_binding_power`, `infix_binding_power(l_bp, r_bp)`,
`postfix_binding_power` — and otherwise has zero precedence
knowledge. Adding an operator means *only* extending these
tables and the prefix/infix/postfix dispatchers.

```
27   prefix unary (*, &, ++, --, !, -, ~)
25/26 as                        (cast)
23/24 *  /  %
21/22 +  -
19/20 <<  >>  ..  ..=
17/18 <  <=  >  >=  is  !is
15/16 ==  !=
13/14 &
11/12 ^
 9/10 |
 7/ 8 &&
 5/ 6 ||
 4/ 3 ?:  ??                    (ternary, null-coalesce)
 2/ 1 =  +=  -=  *=  /=  %=
```

Right-associativity is encoded by the (left_bp, right_bp) pair —
e.g. assignment `(2, 1)` keeps a higher-bp expression on the right
hand side. Range / null-coalesce associativity rationale lives in
`operator.rs` comments (`a ?? b ? c : d` parses as `(a ?? b) ? …`).

---

## 3. Statement vs expression dispatch

Two completely separate dispatchers; a statement is never lifted
through the expression parser.

| `parse_statement` peeks for | Routes to |
|-----------------------------|-----------|
| `{`                         | `parse_block` |
| `if` / `for` / `while` / `do` | matching submodule |
| `@`                         | annotated-loop wrapper (carries `@vectorize` to the loop AST) |
| `switch` / `match`          | switch / match-stmt |
| `break` / `continue`        | jump literals |
| `return` / `throw` / `try` / `defer` / `unset` / `free` / `synchronized` | jumps / throw_try |
| `let` / `const`             | variables |
| anything else               | `parse_expression_statement` (Pratt + optional `;`) |

Block parsing is lossy on trailing semicolons — both
`expr;` and `expr` produce the same `ExpressionStmt`.

---

## 4. Declarations

`parse_declaration` dispatches on the leading keyword:

| Keyword | Module | Notes |
|---------|--------|-------|
| `fn`    | `declarations/functions.rs` | generics, params, `throws`, `where` |
| `struct` / `class` / `interface` | `declarations/structs/` | fields, methods, interface impl lists |
| `enum`  | `declarations/structs/` | tagged enums + plain |
| `type`  | `declarations/structs/` | type aliases |
| `use`   | `declarations/use_decl.rs` | imports (resolved later by sema) |
| `@…`    | `declarations/annotations.rs` | attribute prefix; loops back to declaration / statement |
| `const` | shares `variables.rs` | top-level constants |

Annotations attach to the *next* declaration / statement and are
parsed into a `Vec<Annotation>` carried on the AST node.

---

## 5. Types

`types.rs` parses everything reachable from a type position:
named types, generics (`Map<K, V>`), references (`&T`, `&mut T`),
arrays (`T[]`, `T[N]`), tuples, function types (`fn(T) -> U`),
nullable (`T?`), `void`. Type parameter lists in declarations
share the same parser. Nothing is resolved here — sema does name
resolution against the AST type expression.

---

## 6. Expressions — Pratt loop

`parse_expression_bp(min_bp)` (in `expressions/mod.rs`):

1. `parse_prefix()` — gets a left-hand side.
2. Loop:
   - if next token has a `postfix_binding_power(bp)` ≥ `min_bp`,
     fold it (`parse_postfix(left)`), continue;
   - else if it has an `infix_binding_power(l_bp, r_bp)` with
     `l_bp ≥ min_bp`, recurse with `r_bp`, build infix node,
     continue;
   - else break.
3. Return left.

Lambdas and parenthesised groups share a token shape (`(` …) —
disambiguation lives in `expressions/lambda.rs` using
`with_speculation` (cheap snapshot/restore on the token cursor).

String interpolation: `expressions/strings.rs` walks
`"a${e}b${f}c"` lexer fragments and produces a `StringInterp`
expression carrying parsed sub-expressions. The lexer pre-splits
the literal so the parser only sees `StringPart` tokens.

---

## 7. Error recovery

Three-layer strategy in `parser/recovery.rs`:

1. **Accumulator**. `add_error` pushes to `errors`; the caller
   returns a placeholder node and keeps going. `parse_program`
   collects everything before returning `Err(errors)`.
2. **`synchronize()`**. After a fatal `?`, advance until the next
   statement-level boundary (`fn`, `class`, `let`, `const`, `if`,
   `for`, `while`, `return`). Avoids cascading garbage errors.
3. **`with_speculation(f)`**. Snapshot `(pos, errors.len())`,
   try `f`, restore on `Err`. Used for paren-vs-lambda and
   similar two-token lookahead decisions.

Diagnostic strings live in `messages.rs`. New parse errors should
add a constant there, never inline `format!` at the raise site
(consistency with the codegen / sema rule in `core.md` §11).

---

## 8. Hints & UX

`ParseError` carries an optional `hint`. Use `error_hint(msg, hint)`
when a fix is mechanical:

- expected `;` → "did you forget a semicolon?"
- mismatched `)` → echo the open-paren span.
- reserved keyword used as ident → suggest renaming.

The full UX policy (severity ladder, hint phrasing, span pointing)
is in `specs/13-ERROR-MESSAGES.md`.

---

## 9. Tests

- Unit tests live next to the parsers: `parser/tests.rs`,
  `expressions/tests.rs`, `statements/tests.rs`.
- Snapshot tests use `insta`; the snapshot files cover full
  programs to catch precedence / associativity regressions.
- Speculative-backtracking tests live in `parser/tests.rs` and
  verify position + error-count restoration.

Run: `cargo test -p axle_parser`. Snapshots: `cargo insta review`.

---

## 10. Validation criteria

The parser is complete when, against any conformant Axle source:

- `parse(tokens)` returns `Ok(Program)` for valid input.
- `parse(tokens)` returns `Err(Vec<ParseError>)` with at least
  one diagnostic — every error has a `Span` and a `kind`.
- Every AST node has a unique `NodeId` and a non-empty `Span`.
- `cargo clippy -p axle_parser -- -D warnings` is clean.
- Pratt table matches `operator.rs` rationale comments and the
  precedence ladder above.
- Recovery: a single broken declaration does not prevent the
  rest of the file from parsing.
- No `panic!` / `unwrap` / `expect` outside tests.

In-flight work is tracked in `.claude/roadmap/remaining.md` under
`BUG-PARSER-*`.
