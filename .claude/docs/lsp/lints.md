# Editor lints — `lints.rs`

LSP-side diagnostics the compiler itself does not emit (sema returns
only hard errors; the `Warning` / `Note` severities are unused there).
Both lints are computed **only when sema succeeded** — the usage walk
runs on a well-formed HIR — and findings are filtered to the file being
published (a multi-file unit only lints the active document).

## The two lints

| Code | Severity | Trigger |
|---|---|---|
| `axle.unused` | `WARNING`, tagged `Unnecessary` (editors grey it out) | A local or parameter never read nor written |
| `axle.unused-mut` | `HINT` | A `let mut` binding sema proved is never written and never address-taken (`slot_class == Direct`) |

The unused-`mut` decision reads sema's stamp — `SlotClass::Direct`
means the binding needs no addressable slot and is never written, so
dropping the `mut` is always safe. No fact is re-derived in the LSP.

## Algorithm

`collect(hir, source)` walks every user `HirFunction` whose body lives
in `source`, skipping synthetic functions
(`naming::is_synthetic_function`). Per function, a `Usage` visitor
(`HirVisit`) gathers:

- `locals` / `params` — ids referenced anywhere in the body,
  **including the bodies of the lambdas it spawns** (lambdas live on
  `HirProgram.lambdas`, not inline, so the walk descends into them
  explicitly);
- `mut_locals` — ids introduced by a `let mut` declaration (the
  unused-`mut` candidate set). An immutable `let` is not a candidate:
  there is no marker to drop.

Bindings named `_` / `_foo` and the implicit `self` receiver are
intentionally allowed to be unused (`skip_name`). The unused message
suggests the `_` prefix as the silencing idiom.

## Wire-up

`diagnostics.rs` appends the lints to the sema diagnostics published
on every (re)analysis. `code_actions.rs` recognises the stable `code`
strings and offers quick fixes: delete / prefix-with-`_` for
`axle.unused`, and a drop-the-`mut` text edit for
`axle.unused-mut` (the `let` keyword is rewritten over `let mut `).

Tests: `crates/6-tools/axle_lsp/tests/lints.rs`.

## See also

- [`capabilities.md`](capabilities.md) — diagnostics + codeAction rows
- [`../errors/README.md`](../errors/README.md) — why these are not sema warnings
