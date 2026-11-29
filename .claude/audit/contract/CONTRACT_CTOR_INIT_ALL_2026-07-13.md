# Contract sema↔codegen — `ctor_inits_all`

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** CONTRACT of the fact `ctor_inits_all` (does the constructor initialise **all** the fields?) and of its
per-type projection `requires_zero_init`. Impact: the skip of the pre-constructor `memset(self, 0)`. Correction/UB
angle — we audit the soundness of the analysis (purely lexical) and the **downstream coupling to the destructor**,
which turns a wrong skip into `__dtor(garbage)`. Distinct from the sprint-11 record `CONTRACT_HIRFUNCTION_FIELDS` F3
(which only noted the indirect consumption). CONSOLIDATION — no edit.

---

## Summary

The contract is **safe by construction in the direction of the memset**: all default fall-throughs go towards
*emitting* the memset (absent key ⇒ `true`; any sema early exit ⇒ `ctor_inits_all = false`). Codegen **never** reads
the field `ctor_inits_all` directly — only the map `requires_zero_init` (`read/class/policy.rs:38`), projected by the pass
`zero_init` which `requires ctor_init` (order guaranteed by the scheduler, `schedule.rs:80-92`). The two-hop chain is
correctly ordered and one-way.

The real stake, and the angle of this record, is the **soundness of the producing analysis** `body_writes_every_field`
(`ctor_init.rs:103-137`): it is **purely lexical and top-level** (no dataflow, no merge of paths). The only way to get
a UB is for it to count a `self.field = …` that **does not always run** as if it initialised the field unconditionally.
Today the only such case — a write lexically **after** a top-level terminator (`return`/`throw`) — is explicitly
neutralised by the `break` guard (`ctor_init.rs:111-113`), with tested regressions (`:682-729`). This guard is
**load-bearing**: removing it would drop a required memset → a non-initialised field → and, for a `HeapOwned<T>` field,
the synthesised destructor would call `__dtor(garbage pointer)` (UB: wild free/deref), worse than a garbage read.

No active S1/S2: the guard is in place and tested. An S3 for the fragility of the lexical analysis coupled to the
destructor; S4 documentary points.

---

## Coverage matrix

| Element | Producer (sema) | Consumer | Safe default? |
|---|---|---|---|
| `HirFunction::ctor_inits_all: bool` (`crates/0-base/axle_hir/src/program/model/function.rs:255`) | `hir_analyses::ctor_init::run` (`ctor_init.rs:49-82`), computed at `:80` | **no direct codegen reader**; read by `zero_init` (sema) and `crates/7-dev/axle_mcp/src/introspect/facts.rs:137` (debug) | ✅ default `false` = memset emitted |
| `HirProgram::requires_zero_init: HashMap<TypeId,bool>` (`crates/0-base/axle_hir/src/program/hir_program.rs:323`) | `hir_analyses::zero_init::run` (`zero_init.rs:33`), `!ctor.ctor_inits_all` (`:76`) | `hir_codegen/read/class/policy.rs:38` `requires_zero_init.get(&id).copied().unwrap_or(true)` | ✅ absent key ⇒ `true` (memset) |
| skip of `memset(self,0)` | — | `alloc/heap.rs:208-210` `if read::class::needs_zero_init { emit_memset_zero }` | ✅ conservative |
| destructor of a `HeapOwned` field not set | `hir_builder/synth_dtor/field_cleanup.rs` emits `DropOwnedObject{nullable:true}` (`:406-409`) | runtime `__dtor` guarded against null | ⚠️ **depends** on `ctor_inits_all==false ⇒ memset` (see F2) |

Order: `ctor_init` (`schedule.rs:80-85`) then `zero_init` (`schedule.rs:87-92`, `requires = &["ctor_init"]`). The
dependency is declared to the scheduler, not only by convention.

---

## Findings

> **Re-verified on 14 September 2026.** F5 has gone with its subject: the pass `field_reclaim` no longer exists, folded
> into `drop_insertion::field_store`, which no longer avoids the constructor — `FieldStoreRule::Constructor` declines the
> **first** store of each field and any store off the straight line, and relaxes at the second. It still does not
> consult `ctor_inits_all`, and it states the same reason that F5 gave.

### F1 — Purely lexical / top-level analysis: safe in over-approximation, but blind (S3)
`body_writes_every_field` (`ctor_init.rs:103-137`) allocates `written[field_count]`, walks the **top-level positions** —
the statements *and* the final expression `HirBlock::result` (`:131-135`), where the lowering parks the last
`self.x = v` — and ticks a slot only for a `HirStmtKind::Expression → Assign → HirLValue::Field { origin==class,
receiver==SelfExpr }` (`mark_self_field_write`, `:178-200`). An `if cond { self.x = 1 }`, an initialisation through a
helper, a `for` loop — none of these tick: `ctor_inits_all` stays `false` ⇒ memset emitted. This is **safe** (a missed
opportunity, never a UB) in that direction. The early exits (`ctor_init.rs:58-74`) — non-constructor, absent layout,
`field_count == 0`, `has_base` — all fall back to `false`, and a `may_throw` constructor short-circuits the whole analysis
(`:79`): the field coverage only proves the normal path, whereas a `self.field = <expr that throws>` unwinds before the
store lands. The only dangerous direction would be a construct that the walker takes for an *unconditional* top-level
`self.field =` when it is not — see F2.

### F2 — The `break` guard on terminators is load-bearing and coupled to the destructor (S3, active but guarded)
`body_writes_every_field` breaks the loop on `HirStmtKind::Return(_) | HirStmtKind::Throw(_)` (`ctor_init.rs:111-113`),
because a write lexically after a top-level terminator never runs; counting it would drop the memset and leave a
non-initialised field. A second guard covers a terminator **nested** in an `if` / a loop / a `try`:
`contains_early_exit` (`:119-122`, probe `HirVisit` `:157-168`) stops the count at the same place, and also cuts the final
expression (`tail_runs`). These guards are **the only point** where a soundness bug would produce a UB. And the
downstream cost is amplified: `hir_builder/synth_dtor/field_cleanup.rs:400-409` relies on the complement of the contract — a
`HeapOwned<T>` field left unset by a non-total constructor is null-zeroed by the memset of `zero_init` (because
`ctor_inits_all == false`), and the destructor emits `DropOwnedObject { nullable: true }` (`:409`) to keep
`__dtor(null)`. If `ctor_inits_all` were **wrongly** `true` for a constructor leaving a `HeapOwned` unset, the memset
would be skipped ⇒ the field would contain garbage ⇒ `__dtor(garbage_ptr)` = wild free/deref (UB), strictly worse than
a garbage read. The guards hold today (tested `ctor_init.rs:350`, `:458`, `:478`, `:500`), but the record points at them
as the coupling to watch at every evolution of `body_writes_every_field`.

### F3 — `has_base` ⇒ always `false`: conservative, missed opportunity (S4)
`field_count == 0 || has_base` falls back to `ctor_inits_all = false` (`ctor_init.rs:68-74`): a class with a base never
skips the memset, since proving totality would require recursing into the base constructor (not modelled). Safe. Cost:
every constructor of a hierarchy pays the memset even when it initialises everything. Documented honestly at the head of
the file (`:11-20`).

### F4 — `calloc_elision` does not use `ctor_inits_all` (info, de-confusion)
`hir_passes/array_idioms/calloc_elision.rs` is an orthogonal peephole (dead store of array zero-fill, keyed on
`uninit_ok` / calloc semantics), **not** a reader of `ctor_inits_all`. The occurrences of "memset" / "zero_init" in it are
prose. No risk vector shared with the constructor contract — not to be amalgamated during an audit.


### F6 — No codegen re-derivation; no panic (info, contract OK)
Codegen reads only the map, through the reading surface (`hir_codegen/read/class/policy.rs:38`), never the field; the decision
`needs_zero_init` lives in sema (`zero_init.rs`). SSOT preserved, CONV-001 respected. No `unwrap`/`panic` in production in
`ctor_init.rs`, `zero_init.rs`, nor on the read path (the bounded `get_mut` at `ctor_init.rs:197` covers the slot access;
the `.unwrap_or(true)` of `read/class/policy.rs:38` is the conservative default).

---

## Drift channels

| # | Channel | Mechanism | Severity | Mitigation |
|---|---|---|---|---|
| D1 | `ctor_inits_all` (per function) → `zero_init` → `requires_zero_init` (per type) | two-hop derivation across passes | (safe) | order `requires=["ctor_init"]` (`schedule.rs:90`); absent key ⇒ `true` |
| D2 | lexical analysis ↔ real execution of the constructor | a counted `self.field=` must be unconditional and dominate the exit | S3 | top-level terminator guards (`ctor_init.rs:111-113`) **and** nested (`:119-122`), plus the `!may_throw` gate (`:79`), all tested |
| D3 | skip of the memset ↔ `__dtor` of a `HeapOwned` field | a wrong skip ⇒ `__dtor(garbage)` (UB), not a mere garbage read | S3 | `ctor_inits_all==false` ⇒ memset ⇒ field null ⇒ dtor `nullable:true` (`field_cleanup.rs:176`) |

---

## Synthesis

- **S1/S2:** none active. The chain is one-way towards the memset; all defaults emit the memset; codegen reads only the
  map, through `read/`, never the field.
- **S3:** **F1/F2/D2/D3** — the producing analysis stays syntactic and its only soundness point (the terminator guards)
  is coupled to the destructor: a bug there would escalate a garbage read into `__dtor(garbage)` (UB). Guard in place
  and regression-tested, but it is the edge to watch at every evolution.
- **S4:** **F3** `has_base` ⇒ always `false` (safe missed opportunity); **F4** de-confusion (calloc_elision does not read the field).

**Verdict:** contract **respected**, all fall-backs safe (memset direction), CONV-001 OK (codegen reads the map, not the
field; the decision logic is in sema). The useful consolidation is not a correction but a vigilance guard: any change to
`body_writes_every_field` must preserve the invariant "only unconditional top-level `self.field=` count", because its
failure is paid in UB on the destructor side, not in a simple garbage.

**Confidence:** high — the `ctor_init` pass, the `zero_init` projection, the scheduler order, the `read/class.rs` reader and
the `field_cleanup` coupling are all traced on the code.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| A class with a base never skips the constructor memset (`has_base` ⇒ `ctor_inits_all = false`) | Not started | `crates/2-sema/axle_sema/src/hir_analyses/memory/ctor_init.rs` (the early exit) | §328 |
