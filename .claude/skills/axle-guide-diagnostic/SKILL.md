---
name: axle-guide-diagnostic
description: "Task-shaped entry into adding, changing or retiring an Axle compiler diagnostic — minting an E0xxx, picking the factory that renders it, giving it a real Span, the compile_fail sample that holds the code stable, the catalogue entry that has to move with it, and the boundary between what sema must refuse and what codegen may only reject as an internal error. Names the error enum and the wire table, the seven message families, the five rendering rules, and the machine-readable payload the LSP reads instead of the prose. Load when the change is a diagnostic, or when a program compiles that should not (or does not that should)."
---

# Axle — a diagnostic, from the enum to the sample

A diagnostic is a **contract**: its code is stable across refactors, its text
is for a user, and its span points at the right bytes. Three artefacts move
together or the change is incomplete — the enum variant with its factory,
the `compile_fail` sample, and the catalogue entry.

## Where a code is minted and what holds it stable

- @docs/internal/errors/README.md — the five non-negotiable rendering rules, the wire format, and the two machine-readable fields (`ErrorCode::stable_id`, `SemanticError.data`).
- @docs/internal/errors/catalogue.md — the status vocabulary (**live** / **reserved** / **retired**) and the chain from enum variant to factory to check site to `compile_fail` sample.
- @docs/internal/errors/codes/ — the seven families: `types-and-members.md`, `ownership-and-bounds.md`, `concurrency.md`, `closures-and-arrays.md`, `simd.md`, `internal-and-codegen.md`, `unimplemented.md`. Read the family the new code joins, not just the catalogue row.
- @.claude/rules/CONVENTIONS.md §6 — CONV-020…024: a typed per-phase error enum, no `unwrap`, no `panic!`, no `Span::dummy()`, and what an `.expect("…")` is allowed to say.

The enum in `crates/2-sema/axle_sema_base/src/error/code.rs` is authoritative, and
`error_code_wire!`'s exhaustive `match` is what makes the wire spelling and the
enum unable to drift. A number is **reserved** when the slot exists and no
factory mints it, **retired** when it deliberately never will be — neither is a
free slot to reuse.

## Choosing the phase that refuses

- @docs/internal/errors/codes/unimplemented.md — parsed-but-unlowered surface, and the unsafe gate. A feature sema *can* see is sema's to refuse; `CodegenError::Unsupported` is the ratchet of last resort, capped by the `unsupported-ratchet` lint.
- @docs/internal/errors/codes/internal-and-codegen.md — the compiler-bug invariants: what codegen says when the program cannot be reached by a correct front end.
- @.claude/rules/CONVENTIONS.md §1 — the founding contract that decides this: **sema decides, codegen transcribes.** A shape the language forbids belongs in sema; codegen reaching a case it cannot lower is an internal error naming the invariant, never a user diagnostic.

## The two audiences

- @docs/public/errors/errors.md — the user-facing page: what a rendered diagnostic looks like and what each part means.
- @docs/internal/lsp/lints.md — editor lints computed by the LSP from the HIR, outside the sema diagnostic stream. A warning-shaped idea may belong here rather than as a sema diagnostic.
- @.claude/rules/CONVENTIONS.md §10 — CONV-035/036: the area page moves in the same commit, and `axle_doccheck` proves every reference still lands.

Follow the family's existing code when the wording can be modelled on it —
`error::msg::*` and `SemanticError::*` are the only place a message may be
written, and a second copy at the call site is what CONV-008 forbids.
