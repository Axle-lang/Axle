# Axle language coherence audit — open proposals

> Last review: 2026-11-29

> The syntax coherence proposals **still open** (PROP-029, PROP-047, PROP-049), each with its stable identifier `PROP-XXX`, referenced from
> [`../../../roadmap/features.md`](../../../roadmap/features.md) §15.5.
> **No implementation here** — only the actionable description.
>
> **Checked one by one against the tree on 14 September 2026.** Fourteen of the nineteen proposals in the original catalogue were closed and have gone; what follows is what still holds, each reproduced in the tree. The detail of what was delivered lives in `git log` and in
> [`../../decisions/axle-syntax-coherence-audit.md`](../../decisions/axle-syntax-coherence-audit.md), which keeps the two decisions taken *against* the original proposal.

Severity conventions:

| Severity | Criterion |
|---|---|
| **P1** | Visible inconsistency that can be worked around, or future source of sema bugs (e.g. two equivalent syntaxes) |
| **P2** | Writing comfort, expected completeness (e.g. a missing standard operator) |

Status legend: **HARM** = harmonize, **COMP** = complete, **DOC** = document.

---

## §1 Syntax proposals (parser)

### PROP-029 · P1 · HARM — Class field separator: make `;` mandatory

**Scope**: parser + samples.

`declarations/structs/mod.rs::parse_field_separator` (`crates/1-frontend/axle_parser/src/`, lines 91-99) accepts three forms:

```rust
self.match_token(&Token::Comma);     // optional
self.match_token(&Token::Semicolon); // optional
Ok(())
```

```axle
class A {
    x : i32,
    y : i32;
    z : i32
}
```

… parse without error, mixing `,`, `;` and nothing.

**Proposal.** Require **a mandatory `;`** between fields (consistent with Java/C++/TS class fields). A trailing `;` before `}` accepted. Sed over stdlib + samples.

**Complexity.** Medium (wide test impact but sed-able).

---

### PROP-047 · P1 · COMP — Sub-patterns in variants not supported

**Scope**: parser + AST.

```axle
match opt {
    Some(x) => f(x),         // OK
    Some(0) => g(),          // PARSE ERROR — expected identifier
}
```

`patterns.rs` (`crates/1-frontend/axle_parser/src/`, line 40) accepts only identifiers in variant bindings:

```rust
loop {
    bindings.push(self.expect_identifier()?);   // identifier only
    ...
}
```

**Proposal.** Replace `expect_identifier` with a recursive `parse_pattern`. Rename `bindings : Vec<String>` → `subs : Vec<Pattern>`.

**Complexity.** Medium.

---

### PROP-049 · P1 · COMP — `?.` SafeNav: no indexed access

**Scope**: parser + AST + HIR + sema + codegen.

```axle
obj?.method()       // SafeMethodCall — short-circuits on null
obj?[idx]           // PARSE ERROR
```

`Token::SafeNav` branches only on `(` or an identifier (`crates/1-frontend/axle_parser/src/expressions/postfix.rs`, line 77); `SafeIndexAccess` exists neither in the AST nor further down.

**Proposal.** Extend `parse_postfix` on `SafeNav`:

```text
obj?[idx]          → SafeIndexAccess { receiver, idx }
```

Add the matching HIR / sema / codegen variants.

**Complexity.** Medium (4 stages).

---
