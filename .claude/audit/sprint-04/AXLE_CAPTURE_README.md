# Axle — Exception capture (`!` postfix)

> Feature spec for Claude Code.
> Adds the `!` postfix operator to convert a throwing expression into a
> `Result<T, E>` value, alongside Axle's existing Java-style `throws` and
> `try/catch` statement.

---

## Overview

Axle's error handling has three orthogonal mechanics. Each has one
purpose. No overlap.

| You write | You get |
|---|---|
| `f()` (where `f` is declared `throws E`) | Value if OK ; the exception propagates implicitly otherwise |
| `f()!` | `Result<T, E>` value — capture, manipulate with stdlib methods |
| `try { ... } catch (X) { ... }` | Multi-statement block with type-branched handlers |

The signature side stays Java-style :

```axle
fn parse(s : string) : i32 throws ParseException { ... }
```

The call site picks its style.

---

## The `!` postfix

### Syntax

```
<primary-expression> !
```

`!` is a postfix operator on the primary expression preceding it. The
operator yields a `Result<T, E>` where :

- `T` is the declared return type of the expression
- `E` is the type from the `throws` clause (parent of all thrown types if multiple)

```axle
parse(s)!                          // Result<i32, ParseException>
fetch(url)!                        // Result<string, NetworkException>
service.compute(x)!                // Result<U, ServiceException>
```

### Chaining

`!` is a postfix operator at the same precedence level as `.`, `[]`,
`()`. It chains naturally :

```axle
parse(s)!.unwrapOr(3)              // = (parse(s)!).unwrapOr(3)         → i32
fetch(url)!.map(parseJson)         // = (fetch(url)!).map(parseJson)    → Result<Json, E>
arr[i]!.value                      // = (arr[i]!).value                 → field on Result (type error in practice)
```

No parens needed for the common chain.

### Capture vs propagate

Calling a throwing expression **without** `!` propagates the exception
to the caller. This requires the enclosing function to declare a
compatible `throws` clause.

```axle
fn pipeline(s : string) : i32 throws ParseException {
    let a = parse(s);              // implicit propagation
    let b = compute(a);            // idem
    return b + 1;
}

fn safePipeline(s : string) : i32 {                  // no throws clause
    let a = parse(s);              // ❌ sema error E0xxx: unhandled throwing call
    return a + 1;
}

fn fixed(s : string) : i32 {
    let a = parse(s)!.unwrapOr(0); // ✓ exception captured, no propagation
    return a + 1;
}
```

The compiler **forbids silent ignore**. Every throwing call must be :
- Propagated (enclosing `throws` matches), or
- Captured by `!` (yielding a Result), or
- Handled by `try { } catch (X) { }` statement.

### Useless capture

Applying `!` to an expression that cannot throw emits a warning :

```axle
let x = 42!;                       // ⚠ W01xx: useless capture, expression cannot throw
let y = pureFunction()!;           // ⚠ idem
```

The expression is still typed as `Result<T, Never>` for consistency, but
the warning encourages removal.

---

## Disambiguation : `!` prefix vs `!` postfix

| Position | Meaning |
|---|---|
| `!expr` (before primary) | logical negation (boolean) |
| `expr!` (after primary) | exception capture |

The parser distinguishes by position. In the prefix expression phase,
`!` consumes one expression following it (negation). In the postfix
expression phase, `!` consumes the preceding primary and produces a
Result.

### Tokenization edge case

`!=` is a single token (inequality). The lexer greedily eats `!=`
together. To capture and then test, write with explicit chain :

```axle
parse(s)! != Ok(0)                 // ❌ lexer reads `!=` as one token, parse error
parse(s)!.isErr()                  // ✓ idiomatic
```

The user should not need `!` followed directly by `=`. The Result API
covers comparison via methods (`.isOk()`, `.isErr()`).

### Double capture

```axle
parse(s)!!                         // ⚠ W01xx: double capture, second ! has no effect
```

The first `!` produces a Result, the second one captures a value that
cannot throw. Warn, treat as identity on the second.

---

## API `Result<T, E>`

### Variants

```axle
enum Result<T, E> {
    Ok(T),
    Err(E),
}
```

### Methods — phase 1 (no closures required)

```axle
impl Result<T, E> {
    fn isOk() : bool;
    fn isErr() : bool;
    fn unwrap() : T throws RuntimeException;     // re-throws as runtime if Err
    fn unwrapOr(default : T) : T;
    fn ok() : Option<T>;
    fn err() : Option<E>;
}
```

### Methods — phase 2 (require lambdas)

```axle
impl Result<T, E> {
    fn unwrapOrElse(f : fn(E) -> T) : T;
    fn map<U>(f : fn(T) -> U) : Result<U, E>;
    fn mapErr<F>(f : fn(E) -> F) : Result<T, F>;
    fn andThen<U>(f : fn(T) -> Result<U, E>) : Result<U, E>;
    fn orElse<F>(f : fn(E) -> Result<T, F>) : Result<T, F>;
}
```

Ship phase 1 with the feature. Phase 2 lands when closures are wired.

### Note on `Option<T>`

`Result.ok()` and `Result.err()` return `Option<T>` (not `T?`). Axle's
`T?` nullable suffix is only valid on non-primitive types, but
`Option<T>` works for any `T` including primitives (it's a stdlib enum,
not a nullable pointer).

```axle
enum Option<T> {
    Some(T),
    None,
}
```

Option is a sibling feature, shipped alongside Result.

---

## Real-world examples

### Constant fallback

```axle
let port = parseI32(getEnv("PORT"))!.unwrapOr(8080);
```

### Fallback with context

```axle
let timeout = parseI32(v)!.unwrapOrElse(|e| {
    throw new ParseException("bad timeout `" + v + "`: " + e.message, lineNo);
});
```

### Exhaustive match

```axle
match fetch(url)! {
    Ok(body) => process(body),
    Err(e)   => log("fetch failed: " + e.message),
}
```

### Functional chaining

```axle
let payload = fetch(url)!
    .map(parseJson)
    .andThen(validate)
    .unwrapOr(emptyJson());
```

### Mixed propagation and capture

```axle
fn handleRequest(req : Request) : Response throws ServerException {
    let body = fetch(req.url);                                 // propagate
    let parsed = parseJson(body);                              // propagate
    let cached = cache.get(parsed.key)!.unwrapOr("");          // capture, default empty
    return new Response(parsed, cached);
}
```

### Java-style multi-branch (unchanged)

```axle
try {
    let n = parse(input);
    use(n);
} catch (ParseException e) {
    log("parse: " + e.message);
} catch (IOException e) {
    log("io: " + e.message);
}
```

---

## Parser rules

### Grammar

```
postfix_expr  ::= primary_expr postfix_op*
postfix_op    ::= '.' ident
               |  '[' expr ']'
               |  '(' arg_list ')'
               |  '!'                          // capture
               |  '?.' ident                   // safe navigation (existing)
```

### Precedence

`!` postfix is at the **same** level as `.`, `[]`, `()` (the postfix
group, very high precedence, left-associative).

```axle
f()!.g()!.h()          // = ((f()!).g()!).h()
f().g!                 // = f().(g!)      → applies to `g`, not `f().g`
f().g()!               // = (f().g())!    → captures the call
```

### Lookahead

When the lexer sees `!`, decision depends on tokenizer state :
- After whitespace alone, peek next char. If `=`, emit `!=` (no postfix
  capture possible in that position anyway).
- Otherwise, emit `Bang`. Parser places it as prefix or postfix
  depending on phase.

---

## Sema rules

### Type inference

| Expression `expr` | Type of `expr!` |
|---|---|
| `T` with `throws X` | `Result<T, X>` |
| `T` with `throws X, Y` | `Result<T, P>` where P = common ancestor |
| `T` with no throws | `Result<T, Never>` + W01xx warning |

### `throws` consumption

`expr!` consumes the `throws` clause of `expr`. The enclosing function
does NOT need to declare `throws E`.

```axle
fn caller() : i32 {                          // no throws
    let r = parse(s)!;                       // ✓ throws consumed
    return r.unwrapOr(0);
}
```

### Propagation requirement (existing rule, restated)

A throwing call **without** `!` requires the enclosing function to
declare a `throws` clause that covers it (or a parent class thereof).

```axle
fn caller() : i32 {                          // no throws
    let n = parse(s);                        // ❌ E0xxx: unhandled throwing call
    return n;
}

fn caller2() : i32 throws ParseException {   // has throws
    let n = parse(s);                        // ✓ propagates
    return n;
}
```

This is the rule that **forces every error to be addressed** —
implicitly propagated, explicitly captured, or block-handled.

### No coercion to nullable

```axle
let r : Result<i32, ParseException> = parse(s)!;   // ✓
let n : i32? = parse(s)!;                          // ❌ type error
let n : i32  = parse(s)!.unwrapOr(0);              // ✓
```

The Result is **always** a Result. `.ok()` or `.unwrapOr` collapse it
to a usable value.

### `.unwrap()` re-throws

`Result.unwrap()` is declared `throws RuntimeException`. Calling
`.unwrap()` on an `Err` re-throws. In a non-throwing function, this is
a sema error unless captured again :

```axle
fn caller() : i32 {                           // no throws
    let n = parse(s)!.unwrap();               // ❌ unwrap re-throws RuntimeException
    return n;
}

fn caller2() : i32 throws RuntimeException {  // declares it
    let n = parse(s)!.unwrap();               // ✓
    return n;
}

fn caller3() : i32 {                          // no throws
    let n = parse(s)!.unwrap()!.unwrapOr(-1); // ✓ second ! captures the RuntimeException
    return n;
}
```

---

## HIR

### New expression variant

```rust
pub enum HirExprKind {
    // ... existing variants
    Capture(Box<HirExpr>),
}
```

The inner expression is the throwing expression. The capture's type is
`HirType::Result(Box<T>, Box<E>)`.

### New type variant

```rust
pub enum HirType {
    // ... existing variants
    Result(Box<HirType>, Box<HirType>),
    Option(Box<HirType>),
}
```

Both Result and Option are user-visible in type annotations.

---

## Codegen

### Landing pad strategy

Generate a local landing pad around the throwing expression :

```
%result_slot = alloca Result<T, E>

invoke @throwing_expr() to %success_bb unwind to %catch_bb

success_bb:
    %value = <returned value>
    store {tag=0, ok=%value} in %result_slot
    br %continue_bb

catch_bb:
    %exc = landingpad ... catch <any>
    store {tag=1, err=%exc} in %result_slot
    br %continue_bb

continue_bb:
    <continuation uses %result_slot>
```

Reuses the existing `try/catch` statement machinery. Difference :
- No user-supplied catch block; catch-all is internal
- Result value is materialized instead of branching to a handler

### Result memory layout

```c
struct Result {
    int32_t tag;            // 0 = Ok, 1 = Err
    union {
        T   ok_value;        // value layout if T fits inline
        E*  err_ptr;         // exception pointer (already heap-allocated)
    } payload;
};
```

For non-trivial `T`, the Result may be heap-allocated. Escape analysis
can promote to stack when not captured.

---

## Stdlib

### `crates/axle_stdlib/axle/lang/result.axle`

```axle
enum Result<T, E> {
    Ok(T),
    Err(E),
}

impl Result<T, E> {
    fn isOk() : bool {
        match this {
            Ok(_)  => return true,
            Err(_) => return false,
        }
    }

    fn isErr() : bool {
        return !this.isOk();
    }

    fn unwrap() : T throws RuntimeException {
        match this {
            Ok(v)  => return v,
            Err(_) => throw new RuntimeException("unwrap on Err"),
        }
    }

    fn unwrapOr(default : T) : T {
        match this {
            Ok(v)  => return v,
            Err(_) => return default,
        }
    }

    fn ok() : Option<T> {
        match this {
            Ok(v)  => return Some(v),
            Err(_) => return None,
        }
    }

    fn err() : Option<E> {
        match this {
            Ok(_)  => return None,
            Err(e) => return Some(e),
        }
    }
}
```

### `crates/axle_stdlib/axle/lang/option.axle`

```axle
enum Option<T> {
    Some(T),
    None,
}

impl Option<T> {
    fn isPresent() : bool { ... }
    fn isEmpty() : bool { ... }
    fn unwrap() : T throws RuntimeException { ... }
    fn unwrapOr(default : T) : T { ... }
}
```

### Prelude additions

Export `Result`, `Ok`, `Err`, `Option`, `Some`, `None` by default.

---

## Tests

### compile_pass

- `capture_basic.axle` — `let r = parse(s)!; match r { Ok ... Err ... }`
- `capture_unwrap_or.axle` — `parse(s)!.unwrapOr(3)`
- `capture_chained.axle` — `fetch(url)!.map(...).andThen(...)` (phase 2)
- `capture_with_propagation.axle` — coexistence in same function
- `capture_multi_throws.axle` — inference of common ancestor `E`
- `capture_in_match.axle` — `match expr! { ... }`
- `result_methods.axle` — exercise all phase-1 methods
- `option_methods.axle` — exercise Option methods

### compile_fail

- `propagation_without_throws.axle` — throwing call without `!` in non-throws fn → E0xxx
- `capture_on_pure.axle` — `!` on pure expression → W01xx
- `capture_to_nullable_primitive.axle` — `let n : i32? = expr!` → type error
- `unwrap_in_non_throwing.axle` — `.unwrap()` without throws clause → propagation error
- `bang_eq_lex_error.axle` — `expr! = value` → parse error (lexer eats `!=`)

### runtime

- `capture_ok_path.axle` — successful execution → Result is Ok
- `capture_err_path.axle` — throwing execution → Result is Err with exception preserved
- `unwrap_panics.axle` — `.unwrap()` on Err re-throws RuntimeException

---

## Dependencies

| Item | Status | Required for |
|---|---|---|
| Enums with data (PROP-045) | partial | `Result`, `Option` |
| Sub-patterns in match (PROP-047) | missing | `match Ok(v) ...` |
| Generic monomorphization | partial | `Result<T, E>` for `(i32, X)`, `(string, X)`, etc. |
| Lambdas (PROP-016) | gated E0700 | phase-2 methods (`.map`, `.andThen`, etc.) |

Phase 1 ships without lambdas. Methods using closures (`map`, `andThen`,
`unwrapOrElse`, `mapErr`, `orElse`) ship when lambdas land.

---

## Implementation plan

1. **Lexer + parser** — `Token::Bang` already exists for prefix
   negation. Extend the postfix expression parser to consume `!` as a
   capture operator. Handle `!=` lexer greedy edge case. (~1 day)

2. **HIR** — add `HirExprKind::Capture(Box<HirExpr>)`,
   `HirType::Result(Box<HirType>, Box<HirType>)`,
   `HirType::Option(Box<HirType>)`. Extend `HirVisitMut`. (~0.5 day)

3. **Sema** — infer `E` from inner expression's throws clause, consume
   the clause (do not propagate), emit W01xx if expression cannot
   throw. Type-check method calls on `Result` / `Option`. (~2 days)

4. **Stdlib** — author `result.axle`, `option.axle`. Add to prelude.
   Requires PROP-045 (enums with data) and PROP-047 (sub-patterns) to
   be wired first. (~1.5 days)

5. **Codegen** — generate landing pad for `Capture`, populate Result
   slot, dispatch on tag for method calls. Reuse `try/catch` machinery
   for the landing pad. (~3 days)

6. **Tests** — author ~15 compile_pass, ~5 compile_fail, ~3 runtime.
   (~1 day)

7. **Doc** — add `Error handling` section to
   `.claude/docs/language.md`, covering the three mechanics and when
   to use which. (~0.5 day)

**Total : ~9 days** (≈ 2 weeks with margin).

---

## Acceptance criteria

- [ ] `expr!` produces `Result<T, E>` with correct `E` inference
- [ ] `.unwrap()` re-throws as `RuntimeException` (Result), captured by
  outer `!` or propagated via outer `throws`
- [ ] `.unwrapOr(default)` returns value or default at runtime
- [ ] Exhaustive `match` on `Ok(...)` / `Err(...)` works
- [ ] `!` consumes the `throws` clause — enclosing function does not
  need `throws E`
- [ ] Compiler rejects throwing call without `!` in non-throwing
  function (E0xxx)
- [ ] W01xx emitted on capture of non-throwing expression
- [ ] Java-style `try { } catch (X) { }` statement unchanged
- [ ] All cross-pass invariants (`try_catch_basic`, `try_catch_caught`,
  `try_catch_function_throw`) still pass
- [ ] `stdlib_meta.bin` updated with `Result` and `Option` types (bump
  version or `#[serde(default)]`)

---

## Out of scope

- **Question-mark propagation (`expr?`)** — Axle has implicit
  propagation through `throws`. No need for `?` postfix.
- **`try` / `safe` / `trap` prefix** — `!` postfix covers the use case
  with better DX (no parens for chaining).
- **Destructuring `let v, err = f()!`** — primitives can't be nullable
  in Axle. Use `match expr!` instead.
- **`AsyncResult<T, E>`** — async error handling is a separate
  feature, not covered here.
- **Operator overloading on Result** — not planned.
- **`!` as type suffix** — `T!` does not denote anything. `!` is
  purely an expression operator.

---

## Tripwires (audit §14)

| Tripwire | Impact |
|---|---|
| §14.1 `stdlib_meta.bin` serialization | New `Result`, `Option` types added — bump version or `#[serde(default)]` |
| §14.4 `escape::promote_stack_allocations` | Result slots may be promoted ; revisit escape rules |
| §14.5 `HirVisitMut` exhaustiveness | New `HirExprKind::Capture` and `HirType::Result/Option` — extend walkers |
| §14.7 `build.rs` stdlib mangling | New `Result_*` / `Option_*` symbols added naturally |
| §14.8 no panic outside tests | `Result.unwrap()` uses `throw new RuntimeException(...)`, not `panic!()` |

All additive. No existing invariant violated.

---

## Notes for the reviewer

The `!` postfix has been chosen deliberately for DX. Compared to a
prefix keyword (`trap`, `safe`, `wrap`), the postfix form :

- Chains naturally with method calls (no parens for `.unwrap()`)
- Matches Rust's `.unwrap()` density without virally `Result<>`-ing
  signatures
- Visually marks each capture site with a single character —
  scannable, but not invisible

The `!` symbol echoes Swift's `!` force-unwrap, with a different
semantic (capture, not force-unwrap). Devs familiar with Swift will
need to read the doc once.

The decision NOT to add `?` postfix (Rust's propagation) is
intentional. Axle has implicit propagation through `throws` ; adding
`?` would create two ways to do the same thing.
