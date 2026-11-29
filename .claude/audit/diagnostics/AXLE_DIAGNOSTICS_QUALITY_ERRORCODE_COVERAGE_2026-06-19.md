# Diagnostic quality & error-code coverage — `sema`

> Last review: 2026-11-29

> **Campaign**: 19 June 2026. **Still open, verified against the tree on 9 August 2026.**
> **Severity**: compiler ergonomics — structural for a public project.

The poverty of hints is largely resolved: messages go through `def_error!`,
which carries the hint in the declaration itself, and 318 of the 398 factories
carry one. The rest is no longer a defect of mechanism but of content, code by
code.

The coverage of E0xxx codes is measured by `cargo run -p axle_doccheck -- --full`
(`crates/7-dev/axle_doccheck/src/coverage.rs`); the figure is not copied here,
where it would go stale.

---

## 1. The form of messages is not uniform

The factories mix phrasings (“cannot X”, “X is not allowed”, “X rejected”), the
presence of the subject, and the final punctuation. The style guide exists in
`.claude/docs/errors/`; this is a conformity audit, not a rewrite. An
informational script — in the spirit of `tools/watchdogs/track_hardcoded_strings.sh`,
without a CI gate — would list the messages that deviate from the pattern without
imposing a mass workstream. It does not exist.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Wording-conformance report for the sema factories (section 1) | Not started | an informational script beside `tools/watchdogs/track_hardcoded_strings.sh`, no CI gate; the pattern is the style guide in `.claude/docs/errors/README.md` | §880 |
| `compile_fail` coverage of E0xxx codes (two codes without a sample, two diagnostics that disagree with their rule) | Not finished | the coverage count of `axle_doccheck --full`, named in the introduction | §542 |
