//! Keyword / operator hover.
//!
//! A keyword (`own`, `defer`, `spawn`, …) or an operator (`??`, `as`, `..`,
//! `>>>`, …) carries no HIR node, so the expression / declaration hover
//! paths can't reach it. This module is the fallback: it re-lexes the line
//! under the cursor, finds the token at the offset, and looks its spelling
//! up in a doc table that explains the construct — its ownership / memory
//! tier impact where that matters, the semantics otherwise.
//!
//! The table keys are real token spellings: the `keyword_docs_keys_lex`
//! test re-lexes every key and rejects any that the grammar would read as
//! a plain identifier, so the table can't drift away from `axle_lexer`.

use tower_lsp::lsp_types::{Hover, HoverContents, MarkupContent, MarkupKind};

use crate::document::Document;

/// A resolved keyword / operator hover, tagged with whether the token is an
/// operator. The caller gives operators precedence over the enclosing
/// expression (punctuation has no useful value hover — the operands already
/// show their types) but treats word keywords as a fallback, so `self` and
/// the like keep their richer typed expression hover.
pub struct KeywordHover {
    pub hover: Hover,
    pub is_operator: bool,
}

/// Resolve the keyword / operator at byte `offset`, or `None` when the token
/// there isn't a documented construct.
pub fn resolve(doc: &Document, offset: u32) -> Option<KeywordHover> {
    let text = token_at(doc, offset)?;
    let body = lookup(&text)?;
    let category = category_of(&text);
    let value = format!("```axle\n{text}\n```\n\n*{category}*\n\n{body}");
    Some(KeywordHover {
        hover: Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value,
            }),
            range: None,
        },
        is_operator: category == "operator",
    })
}

/// The spelling of the token at `offset`, located by re-lexing the cursor's
/// line (token spans are line-relative, so the line start is added back).
/// `None` when the offset isn't inside a token.
fn token_at(doc: &Document, offset: u32) -> Option<String> {
    let rope = &doc.rope;
    let off = offset as usize;
    if off > rope.len_bytes() {
        return None;
    }
    let line = rope.byte_to_line(off);
    let line_start = rope.line_to_byte(line);
    let line_end = rope.line_to_byte(line + 1).min(rope.len_bytes());
    let slice = rope.get_byte_slice(line_start..line_end)?.to_string();
    let rel = off - line_start;
    let hit = axle_lexer::tokenize(&slice).ok()?.into_iter().find(|t| {
        let (s, e) = (t.span.start() as usize, t.span.end() as usize);
        s <= rel && rel <= e && e > s
    })?;
    slice
        .get(hit.span.start() as usize..hit.span.end() as usize)
        .map(str::to_string)
}

/// A one-word category for the hover subtitle. Word-shaped spellings are
/// keywords, except `as` / `is` which read as operators; everything else
/// is punctuation.
fn category_of(spelling: &str) -> &'static str {
    let word = spelling.chars().next().is_some_and(char::is_alphabetic);
    if word && spelling != "as" && spelling != "is" {
        "keyword"
    } else {
        "operator"
    }
}

/// The documentation paragraph for a keyword / operator spelling.
fn lookup(spelling: &str) -> Option<&'static str> {
    KEYWORD_DOCS
        .iter()
        .find(|(k, _)| *k == spelling)
        .map(|(_, v)| *v)
}

/// `(spelling, explanation)` — the construct doc table. Explanations lead
/// with what the construct *does*, and call out the memory tier / ownership
/// consequence whenever there is one (that's the non-obvious part).
const KEYWORD_DOCS: &[(&str, &str)] = &[
    // — Declarations —
    ("fn", "Declares a function. A return type is written `: T` after the parameter list; omit the body for an `extern \"C\"` signature."),
    ("let", "Declares a local binding that is never reassigned: `let x : T = value;`. `x = …` is refused (E0004); writing a field, an element or calling a `mut self` method through it is not reassigning it. Write `var x` for a binding the body reassigns."),
    ("var", "Declares a local binding the body may reassign: `var n = 0;` allows `n = n + 1;`. A binding never reassigned is a `let`."),
    ("const", "Declares a file-scope constant. The value must fold at compile time (E0720) and is inlined at every use site, not stored."),
    ("class", "Declares a heap-allocatable reference type with fields, methods, a `constructor`, and an optional `drop`. Instances are created with `new` and live in the `own` / `shared` tiers."),
    ("struct", "Declares a value type laid out inline — copied by value, no heap allocation, no destructor."),
    ("trait", "Declares a capability contract: a set of method signatures a type satisfies, optionally with default bodies and impl blocks. Used as a polymorphic parameter / field type and a `<T : Trait>` bound."),
    ("dyn", "Marks a trait type used as an existential, vtable-dispatched value: `dyn Printable`. The concrete type is erased at the call site; method calls go through the vtable at runtime."),
    ("enum", "Declares a tagged union. A payload-free enum is a plain integer tag; a variant may also carry fields."),
    ("type", "Declares a transparent alias for an existing type — `type Id = i64;`."),
    ("exception", "Declares an exception class usable in `throw` / `catch` and a function's `! E` error set."),
    // — OOP —
    ("new", "Heap-constructs a class instance: `new Point(1, 2)` yields an `own` pointer (or `share new Point(...)` for a refcounted one). `new T[n]` allocates a heap buffer of `n` zeroed slots; the caller owns it and releases it with `drop`."),
    ("own", "Unique-ownership tier. An `own<T>` pointer is freed deterministically when its binding goes out of scope — no refcount, no GC."),
    ("mut", "On a parameter or a receiver: the callee writes what the caller passed — `fn reset(mut c : Counter)`, `fn bump(mut self)`. A parameter without it is read only (E0283). A number, a `bool` or a `string` has nothing to write through, so `mut` on one is refused (E0797). The caller grants it in front of the argument: `reset(mut c)` (E0798 when left out)."),
    ("self", "The receiver of the enclosing instance method — the object the method was called on. Read-only unless declared `mut self`; `own self` consumes it."),
    ("super", "Refers to the base class — `super.method(...)` calls the overridden implementation, `super(...)` chains the base constructor."),
    ("constructor", "The initialiser run by `new` — assigns the object's fields. A class with no explicit constructor gets a default one."),
    ("drop", "As a member, the destructor — runs when an `own` instance leaves scope or a `shared` refcount reaches zero. As a statement, `drop p;` ends the life of an owned value now: its destructor and element teardown run, then its storage is released."),
    ("static", "A `static fn` class method has no implicit `self`; it is called through the class (`Class::method(...)`), not an instance."),
    // — Memory —
    ("defer", "Schedules an expression to run at function exit, in reverse order — the idiomatic place for cleanup that must happen on every return path."),
    ("unsafe", "Opens a block where raw-pointer (`ptr`) operations are permitted. The author takes responsibility for the memory safety the checker can't prove."),
    ("ptr", "A raw, unmanaged pointer tier — no ownership, no automatic free. Dereferencing one is only allowed inside `unsafe`."),
    ("readonly", "Marks a field that may be assigned only in the constructor and never reassigned afterwards."),
    // — Control flow —
    ("if", "Conditional. The branch condition is a `bool`; `if (x != null)` additionally narrows a `Nullable<T>` to `T` inside the branch."),
    ("else", "The alternative branch of an `if`."),
    ("match", "Pattern match over an enum, integer, or type. Arms use `=>`; the compiler checks exhaustiveness."),
    ("for", "Range / collection loop: `for (i of 0..n) { ... }`."),
    ("while", "Loops while its `bool` condition holds."),
    ("do", "A `do { ... } while (cond);` loop — body runs at least once."),
    ("return", "Returns a value from the enclosing function (or returns from a `void` one)."),
    ("break", "Exits the innermost loop."),
    ("continue", "Skips to the next iteration of the innermost loop."),
    // — Concurrency —
    ("spawn", "Starts a stackful task on the carrier pool that runs a call concurrently, yielding a `Future<T>` you later `await`."),
    ("async", "Marks a function whose calls return a `Future<T>` instead of blocking — its body may `await`."),
    ("await", "Suspends until a `Future` completes and yields its value."),
    ("synchronized", "Runs a block while holding a lock, serialising access to shared state across threads."),
    // — Exceptions —
    ("try", "Begins a block whose thrown exceptions are routed to the following `catch` clauses; an optional `finally` runs on every path."),
    ("catch", "Handles an exception of a given type thrown in the `try` block (or inline: `expr catch e { ... }`)."),
    ("throw", "Raises an exception, unwinding to the nearest matching `catch`. The function must declare the type in its `! E` error set."),
    ("finally", "A block that always runs when leaving the `try`, whether it completed, threw, or returned."),
    // — Modules —
    ("use", "Imports a symbol from another module: `use std::collections::ArrayList;`."),
    // — Operators —
    ("as", "Explicit type cast: `x as i32`. Numeric conversions truncate / extend; an invalid cast is a compile error."),
    ("is", "Runtime type test: `x is Cat` is `true` when `x`'s dynamic type is `Cat`, and narrows `x` to `Cat` where the result is used."),
    ("??", "Null-coalescing: `a ?? b` evaluates to `a` when it is non-null, otherwise `b`. Unwraps a `Nullable<T>` to `T`."),
    ("?.", "Safe field / method access: `a?.f` yields `null` when `a` is null instead of faulting, propagating `Nullable`."),
    ("..", "Exclusive range `lo..hi` (upper bound excluded); `..=` includes it. Used by `for` and slicing."),
    ("..=", "Inclusive range `lo..=hi` — both bounds included."),
    ("<<", "Left bit-shift."),
    (">>", "Arithmetic (sign-preserving) right bit-shift."),
    (">>>", "Logical (zero-fill) right bit-shift — ignores the sign bit."),
    ("=>", "Match-arm / lambda arrow: separates a pattern from its result expression."),
];

#[cfg(test)]
mod tests {
    use axle_lexer::Token;

    use super::*;

    /// Every doc-table key must be a real token spelling — re-lex it and
    /// reject anything the grammar reads as a plain identifier. This keeps
    /// the table from drifting away from `axle_lexer` (a typo'd key would
    /// document a construct that doesn't exist).
    #[test]
    fn keyword_docs_keys_lex() {
        for (key, _) in KEYWORD_DOCS {
            let toks = axle_lexer::tokenize(key).expect("doc key must lex");
            assert!(
                !matches!(toks.first().map(|t| &t.token), Some(Token::Identifier(_))),
                "doc key `{key}` lexes as an identifier — not a keyword / operator"
            );
        }
    }

    /// No duplicate keys — a second entry would be unreachable.
    #[test]
    fn keyword_docs_keys_unique() {
        let mut keys: Vec<_> = KEYWORD_DOCS.iter().map(|(k, _)| *k).collect();
        keys.sort_unstable();
        let before = keys.len();
        keys.dedup();
        assert_eq!(before, keys.len(), "duplicate key in KEYWORD_DOCS");
    }
}
