# Language surface — the proposals refused, and why

> Last review: 2026-11-29

> Seven proposals came back in the reviews of October and November 2026 (the review of
> `smalt`, its cross-reading, the audit of the public docs, the surface review). Each one was
> **refused** by the author. A reader who finds the proposal without the decision redoes the
> work backwards: that is what makes this record useful. The proposals themselves are no
> longer in `reviews/`; only the reason for the refusal survives here.

| Proposal | Decision | Reason kept |
|---|---|---|
| A `borrow` word for the default contract of a parameter (`fn read(borrow p : Point)`) | **refused** | Borrowing is the default: a word that writes what the absence of a word already says is noise. A public API documents its contract in prose, as it does for the rest. |
| An implicit `self` in a method declaration | **refused** — `self` stays written | The author's decision (6 Nov. 2026). The review judged it costly in typing for null information, and the author kept the explicit form: `mut self` and `own self` are written in place of `self`, so a receiver written everywhere keeps a single place for its contract. |
| A non-owning reference written in a type (`&T`, `ref T`, field or parameter) | **refused** | Axle's promise is inferred memory, with no lifetime annotation and no borrow checker. A reference type reopens exactly this surface. An object that another reads without owning it is shared through `Shared<T>` / `Weak<T>`, or the structure is reorganised so that a single one owns it. |
| Merging `exception` into `class` (`class NotFound : Exception`) | **refused** | The separate keyword is not a redundancy: it **guarantees** that an exception is not an ordinary class (a `class` cannot subclass `Exception`) and it anchors the constraints of the error model — no `@derive`, no type parameter, `!` mandatory at the constructor. The `cause` field that accompanied the proposal is a real gap and stays tracked on its own (`§257`). |
| Removing `new` (instantiation by function or by type) | **refused** | `new` says that there is an allocation, which the reading of an ordinary call does not say. See [`axle-syntax-coherence-audit.md`](axle-syntax-coherence-audit.md) §1 for `MyClass::new()`. |
| A mutable `let` by default, `const` for the immutable (going back to 0.17) | **refused** | An immutable `let` feeds the scope analysis, which exists only for immutables and elides bounds checks; it catches accidental rewrites; and it is the meaning that Rust, Swift and Kotlin have converged on for the same gesture. |
| The `T?` suffix for the nullable | **refused** — `T \| null` stays | See [`axle-syntax-coherence-audit.md`](axle-syntax-coherence-audit.md) §2. |

## What these refusals do not forbid

- **`mut` on a parameter** of a value `struct` writes through to the caller, as for a `class`. It **is not**
  refused: the author decided that it will write through (`.claude/docs/memory/ownership/aggregates.md`).
- **The `own x` marker at the call site** is kept, not removed: the caller writes the word the parameter
  claims, and E0795 and E0798 refuse a missing or wrong marker (`.claude/docs/sema/lowering/value-gestures.md`).
  `own` stays as a parameter contract. The removal decided in the proposal has not landed
  (`../proposals/memory/ownership-contract.md`, Limits, `§484`).

## Sources

These refusals were scattered: the register [`README.md`](README.md), the ledger (`§484`), and
the reviews of October and November 2026, whose cross-reading is deleted — its three method
lessons are in the section "The lesson that survives" of [`../reviews/README.md`](../reviews/README.md).

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| The `cause` of an exception wrap is lost, and nothing converts it at propagation (the gap that accompanied the `exception`-into-`class` refusal) | Not started | see the ledger entry | §257 |
