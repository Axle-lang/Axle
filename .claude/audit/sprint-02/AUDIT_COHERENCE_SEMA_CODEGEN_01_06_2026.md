# Architecture & coherence audit — CLOSED as a standalone audit

The mechanical socle was already clean (all watchdogs green). The soft-rule
divergences this audit catalogued are resolved or scheduled:

- **RESOLVED (2026-06-08):** I-06 / I-09 (caduc: `.ok_or_else(internal_err)` and
  `let _ =` already gone). I-07 (`Bool`/`Char`/`Null` literals route via
  `expr::leaves::literals`). I-08 (`StringFree`/`MutexDestroy`/`StackDtor`
  lowerings moved to `stmt/cleanup.rs`; the stmt dispatcher is a pure router).
  I-11 (`check_no_manual_full_hir_walk.sh` + `check_no_raw_ptr_outside_unsafe.sh`
  added to the §11 table of `CONVENTIONS.md`, declared the authoritative watchdog
  list; `CLAUDE.md` points at it instead of a stale subset).

- **OPEN — the large refactor (I-01..I-05):** the three pass-ordering mechanisms
  (`CheckRegistry` + `TransformsToggle` + `run_all`) collapse into one declarative
  `HirPass` registry; `run`/`compute`/`fold_program` entry-point names unify to
  `run`; `RuntimeCall` becomes the sole runtime-call path; and the CONV-037..045
  amendments land in `CONVENTIONS.md` with their watchdogs. Multi-week; tracked in
  `.claude/roadmap/remaining.md` §0.1 + §15.

The full charter text (CONV-037..045) and the target architecture diagrams live in
this file's pre-2026-06-08 git history; they will be re-derived when the I-01..I-05
refactor lands. This audit file is closed.
