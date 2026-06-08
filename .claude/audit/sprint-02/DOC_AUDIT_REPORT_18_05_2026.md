# Documentation audit — CLOSED (2026-06-08)

All actionable residuals from this audit have been applied:

- root `README.md` — dead `STDLIB_API.md` refs removed (→ `docs/src/stdlib/reference/`), E0280 → E0501/E0281;
- `BUILD_AND_RUN.md` — rewritten (native `axle build`, no `lli`/`a.out`);
- `crates/axle_common/README.md` + `crates/axle_diagnostics/README.md` — created;
- `crates/axle_runtime/README.md` — refcount header corrected to `AtomicU32 strong | AtomicU32 weak | u64 size` (16 B);
- `crates/axle_codegen/src/binary/README.md` — rewritten to the real `module_to_binary_with_cpu` path (no fake `llc/lld` shelling, `OptLevel`-driven);
- `crates/axle_lsp/src/lib.rs` — docstring points at `.claude/roadmap/lsp-roadmap.md` (was a nonexistent `specs/` path);
- `crates/axle_stdlib/README.md` — dead `.claude/audit/api/*` refs removed.

Already-fixed before this pass (verified): `.claude/agents/reviewer.md` dead spec
refs, `.claude/docs/sema/analyses/shape.md` (loop_shape / ctor_init now accurate),
`docs/src` carries no `E0280`.

Remaining doc debt (internal `.claude/docs/` long tail — `consume.rs`/E0280
mentions, missing per-analysis fiches, glossary, etc.) is tracked in
`.claude/roadmap/remaining.md` §17. This audit file is closed.
