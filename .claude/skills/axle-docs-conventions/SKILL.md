---
name: axle-docs-conventions
description: "How to write code in the Axle repository — the CONV-001…044 constitution (sema decides / codegen transcribes, single source of truth, SOUL/SSOT rules, file size, errors as data, comments say WHY, tests), generic Rust hygiene G-1…G-7, the CI watchdog gates, the definition of done, the ledger and CHANGELOG duties, and the agent routing table. Load before editing any `.rs`, `.axle` or doc in this repo, and before declaring any change done."
---

# Axle — the coding constitution

**Read this before editing.** It is the contract every change is reviewed
against, and `tools/watchdogs/check_*.sh` + `axle_internal_lint` enforce the
hard half mechanically.

## The rules

- @.claude/rules/CONVENTIONS.md — the full constitution: §0 meta (the three references and their roles), §1 the pipeline contract (CONV-001…004), §2 single source of truth (CONV-005…009), §3 method vs free function (CONV-010…012), §4 signatures, construction and naming (CONV-013…016, 041…044), §5 module size (CONV-017…019), §6 errors (CONV-020…024), §7 HIR/codegen invariants (CONV-025…028, 040), §8 comments (CONV-029…031, 038, 039), §9 tests (CONV-032…034), §10 the docs knowledge base (CONV-035…037), §11 the two enforcement mechanisms, §12 generic Rust hygiene G-1…G-7.
- @docs/internal/overview/watchdogs.md — what each CI gate holds, its file-header rationale, and the harness that proves a gate still looks for something.
- @docs/internal/overview/doc-integrity.md — the doc duty: `axle_doccheck`'s checks and the exceptions allowlist in `tools/doccheck.toml`.

## Process and navigation

- `CLAUDE.md` — the orientation map: non-negotiable rules, where things live, build and test commands, the ledger and CHANGELOG duties, the doctrine that a green check is a claim not a fact, and the agent routing table.
- `CONTRIBUTING.md` — prerequisites and the definition of done.
- `ARCHITECTURE.md` — pipeline, the 35 crates, the L0–L4 layering rules R-01…R-09.
- @.claude/roadmap/README.md — the open-work ledger by theme, and the stable `§N.M` id table. Fixing something it lists **deletes** the entry; a fix it never listed touches nothing.
- `CHANGELOG.md` — a version bump lands with its entry **and** the `README.md` version badge in the same change.
