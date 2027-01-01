# Editor lints — `diagnostics/lints.rs`

**What it is.** Two warnings the editor shows that the compiler itself does not emit: an unused binding and a `var` nothing reassigns. **Why it matters.** They are cheap to see while typing and each has a quick fix. **How to use it.** Read the algorithm to see which fact each lint trusts.

The compiler returns only hard errors: every sema diagnostic is an `error`, and the `warning` and `note` severities are not used.

The LSP therefore computes these two lints itself, from the HIR, in `crates/6-tools/axle_lsp/src/diagnostics/lints.rs`.

They are appended to the published diagnostics for the active file only. In a multi-file unit, sibling files are not linted.

## Request flow

```text
publishDiagnostics for one file
        │
        ▼
diagnostics::collect_for_source(report, source)
        │
        ├─ lex / parse / sema errors        (the compiler's own, all severity ERROR)
        │
        └─ if report.analysis is present    (a recovered HIR counts, even with sema errors)
                 │
                 ▼
           lints::collect(hir, source, errors)
                 │
                 ├─ user functions only (no synthetic, no native)
                 ├─ Usage visitor per function body (lambdas included)
                 └─ one Lint per binding that fails the rule
```

## The two lints

| Code | Severity | Tag | Trigger |
|---|---|---|---|
| `axle.unused` | `WARNING` | `Unnecessary` (editors grey it out) | A local or a parameter that is never read and never written. |
| `axle.unused-var` | `HINT` | none | A `var` local that sema stamped `SlotClass::Direct`: it is never written and fits in an SSA value, so a `let` says the same. |

The never-reassigned rule reads one stamp. `SlotClass::Direct` is the sema decision that the binding needs no addressable slot, which holds exactly when the binding is never written and its type fits an SSA value. No fact is re-derived in the LSP.

A `let` is never a candidate for `axle.unused-var`, because it is already the binding the fix would write.

## Algorithm

`lints::collect(hir, source, errors)` walks the functions `HirProgram::functions_written_in` answers, which
leaves out synthetic constructors and destructors, and skips native functions, whose parameters no
Axle body reads.

A function imported from the stdlib points at its `use` line without being written there
(`Span::is_written_in`), so it is not linted either. For each function, a `Usage` visitor (an
`HirVisit` implementation) gathers:

- **`locals` and `params`**: the ids read or written anywhere in the body. Assignment targets count as uses, so a binding that is only written is not flagged. A lambda is a function of its own in the HIR: the binding it captures counts as used where the closure is built.
- **`var_locals`**: the ids introduced by a `var` declaration.

Then the lints apply:

```text
for each param  p:  not in usage.params            → axle.unused
for each local  l:  not in usage.locals            → axle.unused
                    else var_locals ∋ l
                         and slot_class == Direct  → axle.unused-var
```

Three kinds of name are exempt from the unused check, through `may_be_unused`:

1. a binding whose name starts with `_`;
2. a compiler-synthesised name (`naming::is_internal`);
3. the implicit `self` receiver.

The unused message suggests the `_` prefix as the silencing idiom.

**A body with an error is not linted.** A name used in an expression that did not resolve looks unused, and the quick fix would rename it for nothing. `collect` receives the errors of the file and skips the functions that hold one; the others are linted as usual.

## Wire-up

`diagnostics.rs` appends the lints to the sema diagnostics on every (re)analysis. `code_actions` recognises the two stable `code` strings (`lints::UNUSED` and `lints::UNUSED_VAR`) and builds these quick fixes:

| Diagnostic | Fix | Where |
|---|---|---|
| `axle.unused` (local) | **Prefix with `_`**, a zero-width insert at the identifier (read from the lexer's tokens over the diagnostic range, never at the statement start). **Remove unused `<name>`**, which deletes the whole `let … ;` statement; when the initialiser can have an effect (anything but a literal or a plain read) the statement is replaced by the initialiser alone and the title says so. | `code_actions/unused.rs`, `code_actions/binding_site.rs` |
| `axle.unused` (parameter) | **Prefix with `_`** only. | `code_actions/unused.rs` |
| `axle.unused-var` | **Make it a `let`**: the text from `var` up to the name is replaced by `let `. | `code_actions/var_let.rs` |

Removing a parameter would change the function's signature, so no removal is offered for one.

Tests: `crates/6-tools/axle_lsp/tests/lints.rs`, plus `diagnostics_exact.rs` for the wire shape, and `w3_inlay_quickfix.rs` for the quick fixes.

## See also

- [`capabilities.md`](capabilities.md): the diagnostics and codeAction rows.
- [`../errors/README.md`](../errors/README.md): why these two are not sema warnings.
- [`identifier-spans.md`](identifier-spans.md): the spans the lints report.
- [`project-model.md`](project-model.md) — the unit a file is analysed in, siblings included.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Unused module-level constants and globals | Not linted. `collect` visits only function bodies, so a global's initialiser is out of reach. | A pass over `HirProgram` globals in `lints::collect`. |
| Removal fix for an unused parameter | Not offered, because it would change the signature. This is a deliberate refusal, not a gap. | Not planned. |
| Lints when no analysis exists | Not computed, since there is no HIR to walk. Lex and parse failures with no recovered HIR show no lint. | `diagnostics::collect_for_source`, which gates on `report.analysis`. |

