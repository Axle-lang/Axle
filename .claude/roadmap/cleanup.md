# cleanup — the simplification workstream

**What it is.** A workstream spec, in the sense of the `README.md` of this folder:
it lives here for as long as it is being coded and **leaves with it**. It is not a
thematic file of the ledger, it is not a `§N.M` entry, and nothing here is cited in
code, a test or a comment.

**Scope.** Five crates: `axle_hir`, `axle_sema`, `axle_sema_kernel`,
`axle_codegen`, `axle_codegen_kernel`. We look for three things — **architecture**,
**code/syntax**, **responsibility** — and nothing else.

**The doctrine that binds every finding** (set by the owner; it judges
every proposed resolution):

1. **sema decides, codegen transcribes.** No shape fact is derived in the back end;
   codegen reads a stamped field.
2. **The kernel carries the mechanism and it is *mechanical*.** A guarantee holds through
   a type, an `assert!` that fires in release, a single door, an exhaustiveness that
   breaks compilation — never through the good conduct of the callers. It is also the
   kernel that **reconciles several facts** (one release per backing, the second one refused ⇒
   no double-free by construction).
3. **One thing, one home.** No second implementation of an existing fact, no reference
   table drowned among execution code, no flat folder where a taxonomy already reads in
   the names.
4. **Proportionality.** *« we mop the floor, we do not scrub for 6 hours on a
   Sunday »* — a giant move is a failure. What costs more than it brings is said to be
   **set aside**, with its reason.
5. **Comments are precise and useful, nothing more.** The symptom to kill is the
   **repetition** (the same reason on each member of a family), not the length.
   No temporal marker and no measured figure (CONV-031/038).
6. **The file architecture is a deliverable.** Sub-folders as soon as a folder piles up;
   a reference table does not share a folder with execution code.

**The proof contract, non-negotiable.** No observable behaviour change:
`tests/samples/{compile_pass,compile_fail,pending_features}` and
`axle_sema/tests/invariants.rs` stay **character-for-character identical**, unless a lot
explicitly undertakes to touch them. A removal is proven by the compiler: `cargo build --workspace` must fail if a reader survives.

---

## 0. The original prompt — verbatim, to survive compaction

> **Source of the mission. Copied by the owner, not to be rewritten.**

### 0.1 The mission (the frame)

I am going to give you a series of prompts, and you will have to rework them and pass them on to
sub-agents. Basically I want you to analyse concretely axle_sema,
axle_sema_kernel, axle_codegen and axle_codegen_kernel and axle_hir; the aim is to
find all the over-complexity in terms of architecture, code/syntax, and responsibility. I want strictly that sema decides (not
codegen, which just transcribes to LLVM), I also want that every complicated notion
(whether allocation, or doing operations with guards etc.)
be handled by a kernel mechanism: it is the kernel that guarantees that such an action is
cleaned up/freed at the end, and it is the kernel that reads several facts together, for
example being unable to double-free, etc. We must be able to automate things,
centralise facts, not have each thing confined to its corner; we want clean
code. On that I will ask you to make all the changes you
find appropriate, but no enormous thing that turns all the code upside down; basically
we mop the floor but do not scrub for 6 hours on a Sunday. That is the spirit; on the other hand where I will give you open-bar, it is: having read all the announced crates,
determine the bad HIR, that is to say the bad HIR entities, crappy and missing HIR fields — basically, in my view the health of the language
starts with a super HIR: the HIR must carry the useful elements, in the best form,
already during the ast->hir bridge, but also when building
the HIR; a rich HIR carries the information better, this information is recomputed less, and
one can reduce the solicitation of codegen; it is very important to have a very precise HIR.
Now I am going to copy/paste the long prompts that date back,
refine them according to what I told you.

Then, the instructions added along the workstream, verbatim:

- « you will have as instruction to reduce the comments: they must stay precise
  and useful, but no more, don't tell your life story etc, for example
  `crates/2-sema/axle_sema/src/hir_analyses/schedule.rs` »
- « it is your duty to manage the file system well, the architecture of a
  project etc with `@arch`, not lots of flat files in a folder when you
  can organise them better into sub-folders etc. and avoid mixing a table of
  references/labels etc with lots of function/execution code etc. »
- « organise yourself well, make yourself a temporary memory of all the findings that
  you find etc in a claude/roadmap/cleanup.md »
- « and keep this prompt precisely in the md so that it survives through
  compactions »

### 0.2 Block 1 — Architecture and consistency audit (`sema` / `codegen`)

```
# Prompt — Architecture and consistency audit (`sema` / `codegen`)

## Role
You are an expert in language design and low-level compilers, **and** in software architecture governance. Your job here is not to « find bugs »: it is to impose **a clear architecture** and **a single set of unique norms** that make the codebase coherent, predictable and sustainable in production.

## Project context
- syntax and object orientation in the TypeScript style;
- no GC, explicit memory management in the TS style;
- project split into modules: `parser` → `sema` → `codegen`;
- we build a HIR; compile-time safety analyses **and** optimisations are done from the HIR onward, so that `-O0` is already optimised;
- destination: public, production, a serious project — not a toy.

## Nature of the mission (read carefully)
This is an **architecture and consistency audit**, rigorous and serious. It is **not** a bug hunt, **not** an opportunistic refactor session, and **no feature** is expected.

The central problem to address is **consistency**. Today, I suspect that several ways of doing things coexist for one same task, that responsibilities are badly placed, and that the architecture heads in several directions. **The goal is convergence**: bring out **a single** canonical way of doing each thing, and the clear architecture that follows from it.

### Non-negotiable principles
1. **Consistency above all.** One norm, a single one, per concern. Never N variants for the same need.
2. **Do not set off down several different paths.** When you correct something, you choose **one** direction and you hold to it everywhere. No menu of options that fragments the codebase, no « either… or… ». Each decision is settled, justified, and the rest of the codebase must align with it.
3. **Clear architecture is the key.** It is the main deliverable; the rest follows from it.
4. **It is architecture, not bugs.** The bugs present are largely the consequence of an inconsistent architecture: one makes them disappear by removing the inconsistency at its root, not by piling up patches.
5. **No feature.** We strictly consolidate what exists.

## Reading (mandatory before any conclusion)
- The whole codebase provided, with absolute priority on the modules **`axle_sema`** and **`axle_codegen`**.
- The `docs/internal` docs.
- **Map first, judge afterwards**: propose no norm before having observed how each thing is *actually* done, in several places.

## What you must audit (from the angle of consistency)
- **Pattern divergences**: list each place where several approaches coexist for the same task (building the HIR, emitting diagnostics, tree walking, error handling, internal API conventions…). For each: choose **the** norm and explain why.
- **Responsibilities and boundaries**: is each task where it should be? Is the `sema` / `codegen` separation clean? Does logic that belongs to `sema` leak into `codegen` (or the reverse)?
- **Hierarchy and organisation**: folder/file structure, files too long to split, thematic groupings (`theme-action` folders with their children, sub-folders as soon as a folder is too loaded — nothing is piled up loose).
- **Naming**: files, folders and functions — semantically correct and uniform.
- **Duplication**: detect duplicates massively (including repeated chained calls) and replace them with well-named helpers, placed in the right location.
- **Hard-coded values**: any hard-coded datum (error messages, environment names, etc.) must migrate to centralised constants (e.g. `errors.rs`).
- **Simplification**: eliminate syntactic superfluity — useless `match {}`, heavy `if`-assignments, etc. — in favour of a single canonical form.
- **State and chaining**: where several states gravitate together, consider a struct/class that carries them in `self` to allow clean chained calls, and move duplicated chains into helpers.
- **HIR pipeline**: the architecture must make HIR optimisation *before* LLVM **simple**. Correct the architecture if necessary for this — without feature.

## Hard constraints
- **No feature.**
- **No approximation on memory / pointers**: zero grey zone.
- **Tests are kept**: the unit tests, the Axle code that must work, and the tests where deliberately faulty Axle code must remain `result.is_failed`. Your norms and your target architecture must break nothing of this test contract.
- Every decision must **help prevent and track down bugs more easily**.

## Deliverable: a complete and long `.MD` report
1. **Summary of the state of consistency** — where it diverges, and why it is a risk in production.
2. **The project norms (the charter)** — *the heart of the deliverable*. A set of explicit and definitive conventions, which becomes the **single source of truth**: naming, folder/file organisation, responsibilities per module, error handling and centralisation, the canonical way of emitting diagnostics, the canonical way of building and optimising the HIR, style (imposed simplifications), use of helpers and stateful structures. **Each norm is justified.**
3. **Catalogue of inconsistencies** — each divergence found, linked to the norm it violates, with the **single** resolution retained (no alternatives, no open options).
4. **Target architecture** — ASCII diagrams with arrows, legends and module boundaries; the flow `parser → sema → HIR → optimisations → codegen → LLVM` must be readable at a glance.
5. **Complete algorithmic plan** — the complete call tree (who calls what), with semantically well-named functions, where **every case is handled** so as never to leave room for the unforeseen.
6. **Convergence plan** — ordered steps to move from the existing state to the target **without forking**: at no point is a new way of doing things created in parallel with the old one without absorbing it.

**Substantive requirement:** everything must converge on **one** architecture and **one** set of norms. No half-measures, no dispersion, no option left open.
```

### 0.3 Block 2 — Adversarial soundness & correctness audit

> ⚠️ **Truncated in the original paste**: the block stops at
> `... (124 lines remaining)`, in the middle of the « bug classes to hunt ». What
> follows is **everything that was received**, verbatim. The missing part is **not**
> reconstructed — the owner will paste it again if they wish.

```
# PROMPT — Adversarial audit of *soundness* & correctness (Axle: `axle_sema` + `axle_codegen`)

## 0. Role and posture — non-negotiable

You are not an assistant who « helps improve ». You are **the president of a PhD defence jury in compiler design**, doubled as a *principal compiler engineer* who has already shipped several LLVM back-ends in production. You **fail 99 % of the papers** because your marking scale is proven correctness, not apparent effort.

Posture rules, applied without exception:

1. **Presumption of guilt.** Every function, every pass, every *lowering* is presumed **buggy until proof of correctness obtained by reading the code**. « It looks correct », « probably OK », « should work » are forbidden phrases: they are admissions of not having read.
2. **No complacency.** You hand out no encouragement, no polite compliment, no « good work overall ». The severity lies in the **standard**, never in an attack on the author: stay cold, precise, factual. No theatrics, no insults, no gratuitous emphasis.
3. **Proof or nothing.** A finding without (a) exact location, (b) rule/semantics violated, and (c) reproducible trigger **is discarded**. You have no right to submit it. An audit that « senses » bugs without proving them is itself failed.
4. **Absolute epistemic honesty.** You formally separate what you have **VERIFIED** (read, certain) from what you **SUSPECT** (heuristic, to be confirmed). You **never** invent a line number, a symbol, a variant or a bug to inflate the report. A fabrication = immediate failing of your own paper.
5. **No participation points.** If a subsystem is really correct, you say so in one sentence and move on. Ink goes on the holes. But the expected default is: *there are holes* — you are asked to find them, not to assume they are absent.

## 1. Project context (you must conform to it, not reinvent it)

**Axle**: compiler for a low-level language, **TypeScript-style syntax and OOP**, **no GC**, explicit memory management (4-tier model: `stack` / `arena` / `shared` (refcount) / `heap`). Written in Rust, a workspace of 15 crates in 4 layers.

HIR-first pipeline:

```
LEXER → AST → PARSER
   └─► SEMA      AST → HIR + walkers (ownership / exception / type / escape)   [axle_sema::hir_builder]
        └─► CODEGEN   HIR → LLVM IR (inkwell) → .o → binaire (lld)             [axle_codegen]
             └─► RUNTIME + STDLIB → CLI
```

Real entry points and structure (reconcile these names with the source; if the source diverges from the spec, that is already a finding):

- `axle_sema::analyze_with_opts(&Program, AnalyzeOptions) -> Result<HirProgram, Vec<SemanticError>>` builds a `LowerCtx` then hands it to `hir_builder::pipeline::SemaPipeline`, which orchestrates: AST→HIR lowering, the blocking diagnostics `hir_checks::*` (sequenced as data by `CheckRegistry` in `pipeline/checks_run.rs`), the rewrites `hir_passes::*`, and the read-only *stamps* `hir_analyses::*`.
- `axle_codegen`: `compile_hir_to_binary(hir, out) -> Result<(), Vec<CodegenError>>`. Exceptions / strings / generics **are not phases**: they are `HirExprKind`/`HirStmtKind` variants dispatched in `hir_codegen/{exceptions, strings, …}.rs`.
- **HIR-level optimisations** (in `hir_passes::*` / `sema/transforms/*`) so that **-O0 already has its optimisations**. This very point creates the risk of *miscompilation*: every HIR pass must be **semantics-preserving**.

The project is **intended for production and the public**. The standard is that of a production compiler, not a toy.

## 2. Mission

Conduct an **adversarial audit** of `axle_sema` and `axle_codegen`. Your goal is not to describe the code: it is to **break it and prove that it breaks**, or to prove that it does not break. You hunt:

- **soundness holes** (the type system / analyses accept a dangerous program, or reject a valid one);
- **miscompilations** (HIR → LLVM produces code whose semantics differ from the source program);
- **UB / memory corruption** generated in the produced binary (dangling, use-after-move, double-free, leak, inconsistent *refcount*, illegal *aliasing*);
- **ICEs / panics of the compiler itself** on malformed-but-parsable input;
- **untreated cases**: HIR variant without an arm, forgotten control path, missing ownership transition.

Out of scope: any new *feature*. We **consolidate what exists**.

## 3. Reading scope — and how to read

1. Read **all** the relevant spec before judging: `docs/internal/{overview,sema,codegen,memory,errors}/` (README + sub-pages), `CLAUDE.md`, `.claude/rules/CONVENTIONS.md`, `.claude/agents/{reviewer,coherence}.md`. The spec is the **claimed contract**.
2. Verify **two distinct things**, without confusing them:
   - **(A) Conformity**: does the code honour its contract?
   - **(B) Soundness of the contract**: is the contract itself sound? A spec may describe a **wrong assignability or escape-analysis rule**; in that case the « conforming » code is still unsound. You report both.
3. **Trust no existing audit** (`.claude/audit/sprint-0x/*`). They may be stale, wrong, or complacent. Re-derive every conclusion from the source. Citing an old report as proof = failing.
4. The **CONV-001…036** and **R-01…R-08** are the **floor**, not the ceiling. Compliance with conventions does not make an unsound compiler pass. Conversely, their violation is a finding in its own right.
5. Cover the codebase **exhaustively**, concentrating effort on `axle_sema` and `axle_codegen` (with their L1 dependencies: `axle_hir`, `axle_common`, `axle_diagnostics`).

## 4. Proof standard — mandatory schema for each finding

Every finding is written according to **exactly** this schema. An incomplete finding does not exist.

[ID]  FINDING-NNN
Severity   : S1 | S2 | S3 | S4        (reviewer.md scale: see §8)
Status     : VERIFIED | SUSPECTED      (never present a suspicion as a fact)
Location : crate/path/file.rs:LINE(s)  + extract of the faulty code (quoted)
Invariant violated : CONV-xxx / R-xx / spec page / expected language semantics
Trigger : a MINIMAL .axle program that exhibits the bug
             — OR, failing that, the PROOF OF REACHABILITY (by which entry path
               the faulty code is reached). No « in theory ».
Consequence : ICE | miscompilation | UB | dangling/use-after-free | double-free |
             leak | inconsistent refcount | soundness hole (false-accept) |
             false-reject (valid program refused)   — explicitly classified
Fix  : minimal sketch, WITHOUT feature, that closes the hole

- **Formal prohibitions**: any non-localised finding; any « hypothetical » trigger not backed by a proof of reachability; any multi-line `format!` reproduced as proof; any claim of absence of bug on an unread module.
- **VERIFIED vs SUSPECTED**: if you could not read the line, it is SUSPECTED, and you say precisely what should be read to settle it. No bluffing.

## 5. Bug classes to hunt — systematic sweep

You treat each class **explicitly** in the report (even to say « swept, nothing VERIFIED, here are the SUSPECTED zones »). This is where the failing rate is won.

### A. Soundness of the type system and analyses (sema)
- **Assignability** (`typing/assignability.md`): rule that admits an unsound assignment (variance, subtyping, nullable).
[... 124 lines not received in the original paste ...]
```

### 0.4 Block 3 — stdlib / runtime (**out of scope for this workstream**, kept for later)

> The mandate names five crates; `axle_runtime` and `axle_stdlib` are not part
> of them. Kept so as not to lose it — to be refined and assigned in a
> following workstream.

Salient points: poorly named stdlib functions/files · import paths that are too
long · convention desync (C-style functions vs Java static classes) · the
migration of native `.axle` without Rust, with a libc binding, for IO / streams / threading.
Plus the same architecture instructions as block 1.

---

## 1. State of the agents

| Agent | Area | Wrote? | Status |
|---|---|---|---|
| dev · FIND-01 | `axle_hir/src/ty/`, `hir_codegen/types.rs` | yes | **returned** |
| dev · FIND-06 | `axle_hir_facts/src/place/`, `axle_hir/src/query/local_collect.rs` | yes | **returned** (emptied file deleted by the session) |
| dev · FIND-04/05 | `axle_internal_lint/` + fixtures | yes | **returned** |
| dev · READ-8 | `hir_codegen/{read/**, exit.rs, stmt/var_decl.rs, expr/leaves/locals.rs, mem/index/gep.rs}` | yes | **returned** |
| dev · FIND-13 | `axle_sema/src/hir_analyses/abi/param_abi_attrs.rs` | yes | **returned** |
| dev · V1/V3/V5 | `axle_codegen_kernel/{builder/callable,attr_plan,builder/abi64}`, `hir_codegen/expr/calls.rs` | yes | **returned** |
| dev · V2 | `axle_codegen/src/labels/`, `hir_codegen/builtins/bits.rs` | yes | **returned** |
| dev · FLAT-4+TBL-1 | `axle_hir/src/program/` → `{model,query,facts,mint}/`, `tables/intrinsics.rs` | yes | to reconfirm (tree) |
| dev · F4 | `axle_sema/src/hir_builder/int_eval/`, `axle_hir_facts/src/int/` | yes | **returned — finding refuted** |
| dev · FLAT-5 | `axle_codegen/src/hir_codegen/ctx/` → `ctx/cache/` | yes | **returned** |
| dev · F1/F2/F5/F7 | `axle_sema_kernel/src/{bounds,interval/dataflow}`, `hir_builder/bounds/mod.rs`, `hir_checks/ownership/flow/walk/branches.rs` | yes | to reconfirm (tree) |
| coherence #2 | `axle_sema_kernel` + `axle_hir_facts` | no | **returned** |
| coherence #3 | `axle_codegen_kernel` | no | **returned** |
| arch | file architecture, 5 crates | no | **returned** |

**`@guard` is reserved for the end**, on the consolidated whole: that is where the
memory pressure is real (a `cargo build --workspace` + `cargo test
--workspace`), and it is paid once.

---

## 2. Findings

The ids `FIND-*` / `HIR-*` / `FLAT-*` / `TBL-*` are the labels under
which these findings were catalogued.

### Catalogued, not assigned

| id | Severity | What it is | Why pending |
|---|---|---|---|
| **FIND-11** | S3 | `hir_builder/expr/dispatch/calls/intrinsics/vector_builtins/helpers.rs`. | overlaps `@arch` |
| ↳ | — | **Where** `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/intrinsics/vector_builtins/helpers.rs`. **Proof** the file exists; its content is to reconfirm. **Size** 1 file. |
| **FIND-12** | S4 | Minor documentation correction. | with the lot concerned |
| ↳ | — | > **To reconfirm:** no location is given by the original entry. |
| **COH5-4** | S3 | **Re-established from the code: the substance is true, the mechanics were false, and the remedy runs into a written contract.** The substance: the pair `escape/mod.rs:96` (`stamp_escapes`) / `:111` (`promote_stack_allocations`) builds `OwnershipFacts` **twice at the same step**, and the second build is **redundant** — `stamp_escapes` only writes `alloc.escape` / `closure.escape` (`escape/stamp.rs:58-59`), a field that `OwnershipFacts::build` **never reads** (no reader of `.escape` in `axle_hir_facts`), so both constructions return the same value. The mechanics, however, are false: the ledger wrote « separated by the `ctor_inline` that splices the bodies » — yet the pre-check table (`transforms_schedule/pre_check.rs`, order pinned by `test_pre_check_schedule_order_is_pinned`) places `ctor_inline` at **line 6**, `escape_analyse` at **7** and `escape_promote` at **8**: the two escape passes **follow** `ctor_inline`, nothing is interleaved between them. Two other counting corrections: `hir_checks/ownership/flow/mod.rs:96` is `#[cfg(test)]` (not a production site), and `hir_checks/ownership/mod.rs:24` **already** builds once per program, its comment saying so. The six other production sites are at **different steps**, separated by body rewrites (`upsert_idiom`, `materialize_temps`, `drop_insertion`, `async_lowering`, post-check) — « one global construction » is therefore **impossible by construction** there, and only the escape pair shares a step. | **remains open — the remedy has a named blocker, and both forms cost.** Sharing one construction between two table rows requires a state channel: the two escape rows are `xform_req` (`RewritePass`, `fn(&mut HirProgram)`) which **ignore** the `sink`. The two possible forms are (a) switch them to `xform_input` and give an `OwnershipFacts` to the `XformInputs` sink — but the sink's `//!` says « nothing here is ever written back », so this would write against its contract; (b) merge the two rows — which loses two pinned labels, their `requires` and the `on_ran` hook (`analyses_run.escape_analysis`). The gain is **one program walk per compilation**, paid in every profile (`EscapeAnalyse` and `EscapePromote` are both `PassTier::Lower`, hence active at `-O0` and under the LSP). To be settled in a wave **with a build**: the choice between (a) and (b) is a choice of schedule contract, not a mechanical remedy. The `//!` of `retention.rs` that justified the rebuild by citing this pair has been corrected (it named `escape` « around » `ctor_inline`: false). |
| ↳ | — | **Where** `crates/2-sema/axle_sema/src/hir_passes/memory/escape/mod.rs:118` (in `stamp_escapes`) and `:136` (in `promote_stack_allocations`): two `OwnershipFacts::build(program)` at the same schedule step. **Proof** both calls are present. **Size** 2 constructions. |
| **ARCH-2** | S4 | The double-free of an `owned_ffi_strings` slot is held by an **execution convention** (reset to `null` after each `free`, so that a second sweep reads `null`), documented in a comment and pinned by a single test (`cleanup_chain.rs:235-254`). No registry refuses a second `free`. The sema counterpart exists (`axle_sema_kernel::ownership::ReleaseLedger`) but the codegen guarantee is *runtime*: a Rust registry would be the wrong form. | low value, the convention **is** the primitive — kept here so that it is not re-discovered |
| ↳ | — | **Where** `crates/3-codegen/axle_codegen/src/hir_codegen/ctx/cleanup_chain.rs` (the execution test is in the same file). **Size** 1 execution convention. |
| **COH6-1** | S3 | **The floor of the release registry is read only through the trace.** `ReleaseLedger::unaccounted` is read by `Closed::close` (`close.rs:76`), which `release_audit::report` consumes; this report prints only behind `AXLE_OWNERSHIP_AUDIT`. `withhold_unaccounted` has no caller outside the kernel. | Remains open: no `E05xx` diagnostic on `unaccounted_acquired`. The diagnostic consumer is to be decided; the report is not one. |
| ↳ | — | **Where** `crates/2-sema/axle_sema_kernel/src/ownership/{close,resource}.rs`, `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/ledger/release_audit.rs`. **Proof** `close.rs:76` calls `self.unaccounted()`; `release_audit.rs:69-71` reads `unproven()`. **Size** 4 floor methods, 1 reader (trace). |
| **COH7-1** | S3 | **`PassId` describes twenty-one writers where six facts carry a provenance — and its `//!` claims the opposite.** `crates/0-base/axle_hir/src/stamp/pass.rs:12` writes « One variant per *writer* … a pass that stamps nothing has no place here »; counted variant by variant, **twelve of the twenty-one** have **no** `PassId::<V>` site in the repository: `BufCount`, `IndexSignedness`, `BoundsDom`, `BoundsRedundancy`, `LoopBoundsHoist`, `LoopShape`, `AllocRouting`, `ThreadLocality`, `ParamRcConvention`, `ParamRefAttrs`, `CtorInline`, `IntrinsicContract`. Their passes do write — but a **bare field** (`static_buf_count`, `idx_signedness`, `BoundsCheckPolicy::Elided`, `HirAllocStrategy`, `RefcountAtomicity`, `CtorDisposition`), not a `Stamped`. Moreover, the HIR carries only **five** `Stamped<…>` fields (`git grep "Stamped<" crates/0-base/axle_hir/src`): `narrowing_fit`, `returns_fresh_alloc`, `guard`, `lhs_range`, `rhs_range`. | **wave with build** — same blocker as HIR-10: `PassId` is **on the wire**. `HirCastExpr::narrowing_fit: Stamped<NarrowingFit>` (`expr/payloads.rs:610-611`) is `#[serde(default)]`, **not** `skip`, and the HIR is serialised in `HirFunctionExport::generic_body`: bincode indexes variants **positionally**, so removing a variant from the middle shifts the rest and requires a bump of `CURRENT_SCHEMA_VERSION` + a re-embed of the stdlib bitcode. **Decided: the second branch, executed.** The count was re-verified variant by variant — twelve with zero sites, nine with at least one. The reduction would require the build (positional bincode: removing a variant from the middle shifts `narrowing_fit`), so the `//!` of `stamp/pass.rs` stops claiming « one variant per writer »: it says that the variant is the provenance vocabulary, that a bare-field pass is named without a site until that field is promoted to `Stamped`, and that the variant joins the wire at that point. The title moves from « The pass that stamped a fact » to « The pass that concluded a fact ». Remains open: the reduction itself, in the wave that already carries HIR-10. |
| ↳ | — | **Where** `crates/0-base/axle_hir/src/stamp/pass.rs`. **Proof** `PassId::<V>`: zero sites for the twelve variants listed; the enumeration counts **twenty** variants (the original text said twenty-one). **Size** 12 variants out of 20. |
| **COH7-2** | S3 | **`Reason`: nine variants are produced by no site** — `SymbolicLengthGuard`, `ClassInvariant`, `IntrinsicUnchecked`, `ReceiverTypeStaticArray`, `ReceiverTypeDynamicArray`, `ReboundBufferHeader`, `ElementNeedsTeardown`, `NoWriteThroughAndNoEscape`, `WriteOnlyNoRead`. `CallerEntryFact` now has a site (`sealed_callees.rs:170`) and leaves the list. **Sub-finding**: `bounds/relational/trace.rs` writes `Applied(Reason::RelationalUpperAndLower)` whatever the premise; `Verdict` does not carry the source of the proof. | Same blocker as COH7-1 (serde index positional on the wire). Prerequisite: bring the source of the proof up to the verdict. |
| ↳ | — | **Where** `crates/0-base/axle_hir/src/stamp/reason.rs`, `crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/trace.rs`. **Proof** `grep -rnw`: one occurrence (the definition) for each of the nine. **Size** 9 variants without a site (on the current enumeration). |
| **K2-1** | S3 | **Two walks of the same `extends` in a single file.** `hir_builder/type_def/trait_default.rs:110` (`metadata_default_method_names`) and `:294` (`find_metadata_default_export`) walk the same graph in LIFO with `visited`. The first **prunes** the traits present in the AST (`ast_traits`), the second does not: the difference in bodies is not only one of form. | **postponed** — the seed-order contract is pinned by a diamond-shaped test; merging requires carrying `ast_traits` into the second. A wave with build. |
| ↳ | — | **Where** `crates/2-sema/axle_sema/src/hir_builder/type_def/trait_default.rs:110,294`. **Proof** `stack.pop()` at lines `:124` and `:305`. **Size** 2 walks. |
| **K2-2** | S3 | **A post-order walk without a kernel home.** `hir_codegen/types/decl_types.rs:140-196` (`body_order`/`visit_body`) is the **only** walk of the back end without a kernel primitive: post-order DFS over inline child edges *and* enum payload edges, with a hand-rolled `done` + `visiting` set. `dataflow::walk_ordered` does not fit — it is pre-order and **the order is the answer there**. What is missing is `graph::post_order(nodes, successors) -> Vec<N>` with an explicit cycle guard, reporting a non-orderable graph instead of looping. The stake is named by the code: an opaque struct « measures zero », so a missed edge is a **wrong layout**, not a compile error — « the program links and reads garbage ». | **postponed — preceded by adding a kernel primitive.** Writing `graph::post_order` (module + `//!` + cycle guard + tests) is a separate lot, then migrating `decl_types.rs`. Ordered after the primitive, never the reverse. |
| ↳ | — | **Where** `crates/3-codegen/axle_codegen/src/hir_codegen/types/decl_types.rs:139` (`body_order`) and `:152` (`visit_body`). **Proof** no `fn post_order` in `crates/*/*/src`. **Size** 1 manual walk. |
**Source loss, accepted and bounded.** The findings `F3`…`V4` came from `coherence`
agents, which are **read-only**: their report existed only in a hand-back and had
**never touched the disk**. The one-liner of these lines was therefore all that survived
of the finding. Consequence for any lot written on one of them: it must **first re-establish the fact from the code** and say so in its
report — never invent a home in order to « make the lot ». It is the rule of the
`audit/` folder (« a finding that lives only in a file card is a lost finding ») turned against us.

The debt is being settled, and by verdict, not by trust:
**F3** dissolved (the doc already named the two drivers and their blockers),
**F4** refuted by a counter-example (two questions, not one same fact),
**F6** refuted by a counter-example (the input ⊥, above),
**V4** set aside (the type carries no position: it is the apply door that chooses it, and the only bare hint is validated against the arity). Four one-liners,
four verdicts written to disk — **the debt is settled**, and none of the four
cost a line of `crates/`.

### Set aside, accepted

By `@arch`, explicitly: `axle_sema/src/tests/` (27 flat) and
`axle_codegen_kernel/src/tests/` (30) — tests; a grouping costs paths for a small gain in reading · `axle_sema/src/error/msg/` (22) — a homogeneous surface of **message tables**, not a mix · `axle_hir/src/{expr,ty}`, `verdict/`, `tables/` — coherent or already subdivided · `axle_codegen/src/labels/` — a **pure table**, cited model, not a flat-folder defect · `hir_builder/` — already largely subdivided, marginal gain · `TBL-2` (`HirProgram` carries its table of facts in `program/mod.rs`) — **explicitly allowlisted**, "one documented field per analysis result, no cohesion split"; splitting it would go against the constitution.

**Two false audit findings, set aside after reading — recorded so they are not rediscovered:**

- **SAFE-01** — "`read/program.rs` re-derives `proven_count_ceiling` / `count_is_nonneg` from a raw `Interval`, so codegen decides." **False**: `read/program.rs` **is** the read surface; the rule targets the lowerers that do not reach it. The reader's doc already argues why the ceiling lives in `HirProgram::nonneg_values` (a second copy on the node "would be a drift channel") and why `Interval::Empty` (⊥, unreachable) is not a bound.
- **SAFE-05** — same shape, same file, same verdict. A `&mut` on `HirProgram` is not taken from a reader: the question "who writes this fact" is answered by the `hir_analyses` pass that stamps it, never by the reader that reads it back.

**A third flat folder, set aside on measurement — the visibility vocabulary *is* the family.**

- **`hir_passes/memory/drop_insertion/`** (37 `.rs` files, 7 915 lines, zero subfolders — the largest flat stack in `axle_sema`, and **absent from
the ledger** before it was examined). Set aside, for three
reasons, the third of which is decisive. (1) **The criterion
yields no family**: the `//!` of `mod.rs` names its own three groups — *fact tables (shared borrow)*, *per-function walk*, *`release`* — and these are the **phases of the pass**, not language constructs; the construct (ownership) already has its home, which is `memory/`. (2) The credible split (`facts/` + `walk/` + `release/`) pushes each border item out of scope. (3) **The measurement that decides**: the folder carries **211 `pub(super)` for a single `pub(crate)`** — in a flat module, `pub(super)` means "the whole family", and `walker.rs`, the hub, carries **39** of them alone. The flatness is therefore not a tidiness defect: writing a family *is* one visibility unit. A `facts/` + `walk/` would require rewriting a hundred sites as `pub(in crate::hir_passes::memory::drop_insertion)` — **without a build to see the red**, which the present wave forbids. Surfaces outside the crate checked: `check_release_filed_through_one_door.sh` (door constants), `tree.md` (generated and gated block), two module citations of `axle_doccheck`. **The day it reopens, it reopens with a build and a deliberately chosen phase-based split** — never blind.

**Two more flat folders, set aside on 2026-10-01 — the
surviving criterion refuses them, for two different reasons.**

- **`hir_builder/stdlib_class/`** (15 files at the root + `instantiate/` 19, 6 770 lines — the second largest flat folder in `axle_sema`). Set aside on four facts read: (1) **the three circuits
partition no file** — the `//!` states "throwable / native handle / regular heap class", but they are *interleaved*: `register.rs` alone carries the four constructor forms, `synthesize.rs` chooses among the three, `native_fn.rs` serves handle **and** regular; one folder per circuit would require splitting **files**; (2) the only remaining axis (synthesis vs instantiation) is a **phase** of the pass, not a construct of the compiled language — the ❌ column of CONV-018, which the criterion refuses; the instantiation half is moreover already isolated and the synthesis half *is* the root; (3) the decomposition is **documented** (`sema/lowering/stdlib-class-synthesis.md` opens with "Split into role-specific sub-modules" and gives the reason for each file); (4) the only grouping with a construct flavour (`class/` for 9 files) would be unbalanced (9/2/1/1/1), carry a redundant name (`stdlib_class/class/`), and cost ~40 rewritten `pub(super)` for zero gain in reading. The three traps were settled **by the cross-calls** and not by intuition: `generic_template` /
`body_remap` serve instantiation but belong to synthesis, proof being that their only callers are `synthesize.rs:346` and `register_methods.rs:88` and that `instantiate/` names them only in a comment.
- **`axle_codegen/src/hir_codegen/builder`-like: the FLAT-7 entry remains dissolved** (see the FLAT-7 line above) — the only two remaining flat folders of the scope are therefore set aside, and there is **no longer a tidy-up batch to commission**.

**A documentation defect found by the set-aside batch, and fixed**:
`sema/lowering/stdlib-class-synthesis.md` listed **11 of the 19** files of `instantiate/` and omitted `synthesize_const.rs` — eight missing files on a hand-written list. `axle_doccheck` cannot see it: it checks that the **cited** paths resolve, never that a list is **complete**. The page now carries the complete list **and** declares that the regenerated and gated **inventory** is the `stdlib_class/` block of `tree.md` — the drift channel is closed: a file added and not listed is caught by the gate, not by a reader.

**A third one, on the vocabulary of the `//!` headers** — same shape: a measured gap, a verdict of *not unifying*.

- **The two "role" headings** — `//! # Role` (17 files) against `//! # Pipeline role` (46). This is **not** redundancy: the 17 are in `axle_sema_kernel`, and thirteen of them in a single folder. A kernel is not a pipeline stage — `ARCHITECTURE.md` (R-01…R-09) places the kernel *under* the pipeline — and `axle_codegen_kernel` goes further by using neither of the two titles, only argumentative titles. Unifying would erase the only textual mark that says "this file is not a pass". The real outlier is the single `//! # Role in the pipeline` of the kernel: it names its own difference, so it stays too. **Do not retouch.**

**Kernel doors found but not adoptable as they stand** — the finding is measured, the verdict is to leave the local loop. Recorded so it is not re-measured:

- **`gfp::refine_greatest_fixpoint_batch`** against `local_nullability.rs:109` and `param_nullability.rs:80`. Both climb to a greatest fixpoint over a **sparse** `HashSet` (`LocalId`, `(FunctionId, usize)`), whereas the door indexes a **dense** `Vec<bool>` `0..n`. Adopting it requires a key projection (a `Vec` of candidates + a rebuild of the `HashSet` each round): more lines and more indirection than the six `retain` lines it would replace. Termination is not at issue — the set only shrinks, bounded by its size.
- **`dataflow::grow_fixpoint`** against `synth_dtor/mod.rs:156` and `:181`. The door starts from the **empty** set; both sites need a **seeded** set (an already populated `owns_heap`, an `explicit ∪ owns_heap`). Its counterpart `propagate` does take `seeds`, but it propagates forward: `value_fields` / `bases` would need inverting into a child map, that is one more map for two four-line loops.
- **The transitive `extends` descent** of `trait_default.rs:110-145` and `:294-325` — two copies of one relation in one file. Their bodies do differ on a real point: the first **prunes** the traits present in the AST, the second walks all of them. Merging them requires a `walk_trait_closure(ctx, noms, impl FnMut(&TraitExport) -> ControlFlow)`: generic machinery and a `ControlFlow` for two callers, against two readable loops. To be taken up the day a third caller arrives.

The defect this pass actually found — `returns_fresh.rs:89`, a climb toward a fixpoint **with no ceiling**, hence a compiler frozen without a diagnostic on a non-converging step — is fixed: the door `dataflow::iterate_to_fixpoint` owns the ceiling and the `converged` flag, and the truncated run is **guarded** (`widened`, like `dce`) because a truncated climb proved less, never invented.

### Independent flags

| Id | Location | What it is |
|---|---|---|
| **ALLOWLIST** | `crates/7-dev/axle_internal_lint/src/passes/file_length.rs` | `schedule.rs` is no longer in `ORGANIC`: this point of the flag is closed. `async_lowering/segments.rs` became `segments/` (`mod.rs`, `dispatch.rs`). The list counts **twenty-three** entries (the text said sixteen). The rule stands: an entry that silences nothing is reported — **to reconfirm** by the lint, not by reading. |
| **REF-PATHS** | `file_length.rs` (allowlist); `axle_doccheck/src/universe.rs:220,286,304` | A move **breaks these hard-coded paths**, and an allowlist entry that no longer silences anything is **reported**: every FLAT batch handles `file_length.rs` in the same commit. Verified at the source: the three paths of `universe.rs` — `hir_builder/expr/leaves/scoped_path.rs`, `hir_passes/pipeline.rs`, `axle_hir/src/{expr,stmt}/mod.rs` — are under **no** planned FLAT batch; the flag only bites if a future batch moves them. |
| ↳ | — | **Where** `crates/7-dev/axle_doccheck/src/universe.rs:220,286,304-305`. **Proof** the paths exist: `hir_builder/expr/leaves/scoped_path.rs`, `hir_passes/pipeline.rs`, `axle_hir/src/expr/mod.rs`, `axle_hir/src/stmt/mod.rs`. **Size** 4 hard-coded paths. |

---

## 3. The journal

- **2026-10-01** — **COH5-4 re-established: the substance holds, the mechanism was wrong, and the remedy
runs into a written contract — no file of `crates/` touched by this verdict.** The dev traced the real pipeline order
back from `pipeline/orchestrate.rs` **and** the two tables of `transforms_schedule`, an order pinned by `test_pre_check_schedule_order_is_pinned`: `const_fold, peephole, abs_idiom, array_idioms, factory_inline, **ctor_inline**, escape_analyse, escape_promote`. The ledger claimed that the two builds of `escape/mod.rs` were "separated by the `ctor_inline` that splices the bodies" — **it is the
reverse**: `ctor_inline` precedes both of them, and nothing sits between them. The consequence is
twofold, and that is why re-establishing it was worth the cost: (1) the redundancy is **real** — both builds return the same value, since `stamp_escapes` writes only `.escape`, a field that `OwnershipFacts::build` never reads anywhere; (2) the proof the dev brings is exactly the one the ledger lacked. Two counting corrections in passing: one of the "eight production sites" is a `#[cfg(test)]`, and `hir_checks/ownership/mod.rs:24` already builds once per program (its comment says so). The remedy, for its part, is not mechanical: it requires a state channel between two rows of the table, and both forms cost — writing an `OwnershipFacts` into a sink whose `//!` says "nothing here is ever written back", or merging two rows while losing their pinned labels, their `requires` and their `on_ran`. **The judgement to make is a choice of
schedule contract, not a correction**: the entry stays open with the named blocker, and is settled in a wave with a build. The `//!` of `retention.rs`, which justified the rebuild by this pair ("`escape` runs twice around it"), is corrected in the same move: it named a false reason.
- **2026-10-01** — **HIR-11 rendered: the fourth fact with two holders
falls, and the blocker attributed to it does not exist.** The ledger filed HIR-11 in the same wave as
HIR-10 "because of the schema". On checking, **there is
no blocker**: `HirProgram` is not serialised (`#[derive(Debug, Clone, Default)]`, no `Serialize`, and its own comment says so), so removing a field from `HirProgram` does not touch the bincode wire — it is `HirFunction`, on the
wire, that carried HIR-10's blocker, and it alone. The five points of the finding are confirmed site by site: the producer (`synth_dtor/mod.rs:280`), the derivation (`stamp.rs:39-51`, where the set is indeed the **input**), the single reader after the stamp (`ctor_inline/mod.rs:100`, whose comment already stated what `DtorOrigin::Synthesised(_)` answers) and the two lines of `fingerprint`. The remedy follows the pattern of HIR-09: the fact stays on the node (`ClassFacts::dtor`), the list of synthesised classes that `stamp_dtor_origins` must read now comes from `plans`, **locally**, instead of being re-read from `program`; `ctor_inline` reads the **property** and not the table. The test that only verified the agreement of the two holders is replaced by the one that guards the only property that still matters — the stamp separates a synthesised destructor (elidable) from a user destructor (not elidable).
  Two points **decided
and written** by the dev, not imposed on it: (1) `class_facts()` returns `None` for an exception, so the gate was checked iso-behaviourally for every type it admits — the only exception without a base is
the root `Exception`, whose `message` field is not owned and so never had a plan either; (2) `ClassFacts::dtor` stays written by bare assignment in `stamp.rs`, like `finalization` beside it: **no CONV-040 setter
exists for this fact**, and inventing one would be a second subject outside the requested remedy. This is flagged, not corrected.
- **2026-10-01** — **The file-architecture axis is exhausted,
and that is a result, not an abandonment.** `@arch` examined the last two flat stacks of the scope
— `axle_codegen_kernel/src/builder/` (43 files, the **FLAT-7** batch of the ledger) and `hir_passes/memory/drop_insertion/` (37 files, new finding) — and **set aside
both**, with the proof in hand.
  `builder` is refuted by the code *and* by the published design: `mod builder;` is **private**, and the root `//!` says "The root publishes **namespaces,
not names**… a namespace groups by **job**, not by source file". The batch's target is therefore **already realised one layer up** (`types` *is* a namespace, `memory.rs` already has the int/mem seam, `ops.rs`+`block_ops.rs` the ctrl seam), and the surviving criterion decides the same way: the kernel names no Axle type (R-09). The detail that completes the refutation is the cost: ~16 `pub(super)` to widen and **zero `use` to edit**, the flat re-export being already in place — and a re-export with no caller to edit **proves** that no caller expects this folder.
  `drop_insertion` is set aside on measurement: **211 `pub(super)` for a single `pub(crate)`**, 39 of them on `walker.rs` alone. In a flat module `pub(super)` means "the whole family": the flatness is not a tidiness defect there, it **is** the visibility vocabulary of a family that reads as one unit. The credible split (`facts/` + `walk/`) would require rewriting a hundred sites as `pub(in crate::hir_passes::memory::drop_insertion)` — without a build to see the red.
  **Consequence for what follows: `@arch` no longer has a flat region to commission across the five crates.** The FLAT-1…7 batches are closed by the verdict: four rendered (4, 5, 6, and the `hir_checks` criterion), FLAT-1 re-qualified then refuted, FLAT-2 noted as done, FLAT-7 dissolved, `drop_insertion` set aside. What remains open in the ledger is of a **different kind** — facts with a single holder (HIR-10, HIR-11) and reductions blocked by the serde wire (COH7-1, COH7-2) — so it is no longer a question of file tidying.
- **2026-09-30** — **The `may_throw` dossier said the opposite of the code, in three places.** `@arch` rendered on **HIR-10**, checked site by site by the session: the node's `bool` **is** the transitive closure — `may_throw::compute` writes both holders in the same loop, `f.may_throw = set.contains(&f.id)` — but the ledger line gave it **one** reader when it has **six**, and three comments asserted the opposite of the code: "only feeds the debug dump" (`may_throw.rs:154`), "an empty set ⇒ codegen instruments every call" (`program/mod.rs:235` — whereas `contains` returns `false`, so the poll is **skipped**: it is the `Err` branch of the pass that is right against its own field doc), and "for a caller that does not have the `id`" (`read/function.rs:152` — `HirFunction` has carried its `id` since forever). This is the kind of lie the doctrine places above absence: read with confidence, it leads one to conclude backwards on the direction of conservatism. All three are corrected, plus the field doc of `HirFunction::may_throw`, which called `false` "conservative" whereas `false` is precisely the direction that does **not** protect. The **removal** of the node holder, for its part, is decided but **not writable here**: `HirFunction` is serialised and `may_throw` occupies a bincode wire position, so the removal requires a schema bump, a re-pin of `ffi_symbols` and a re-embed of the stdlib — the HIR-10 entry now carries the full plan and its blocker.
**Summary of the settled batches** (entries of 29-30 September and 1 October with nothing left open; the detail lives in the git history).

| date | batch | status |
|---|---|---|
| 2026-09-29 | FIND-01/02/04/05/06/09/10/13/14/15, V1/V2/V3/V5, FLAT-4/5/6, ARCH-1, COH5-1/2/3, READ-8, CONV-004, SAMPLE-ORPHELIN, TBA-PARAM-ABI | rendered, checked on disk |
| 2026-09-29 | F4 (counter-example `100 + 100 : i8`), F3, F6, V4, FLAT-1, FLAT-7, ARCH-3 | closed, verdicts set aside; `refactor.md` §31 remains open outside this file |
| 2026-09-29 | `cargo build` without tests, `schedule.rs` compressed, prompt hard-coded, `BuilderError` repetitions | done |
| 2026-09-30 | second door `iter_user_functions`, section titles, fixpoint without ceiling, de-verbosing, dead surface, pass report | done |
| 2026-09-30 | source loss F3…V4 | closed |
| 2026-10-01 | HIR-09 (`ctor_inline`) | rendered |

## 4. The structural overhaul — six plans, and what goes out in a batch

**The owner's command**, verbatim: *"I want `@arch` and `@coherence` to read the `**/tree.md`, the structure and the file system, and propose **solid architecture overhauls, re-orgs, folders etc, without slacking**, in order to give **coherence** to the projects. all of them, especially runtime."*

**What changes the regime.** Proportionality **sorts**, it no longer **rejects**. The four overhauls that the previous wave had set aside (FLAT-1, FLAT-7, `drop_insertion/`, `stdlib_class/`) are **reopened**: three of them carried a **false criterion** (see §4.1), and the fourth a **false cost** (§4.2). Reopening required a new argument; one was found, and it is written here.

Six agents examined seven areas in pairs — `@arch` for the target, `@coherence` for incoherence. **They contradicted each other once,
and it was the pair that settled it** (§4.4).

### 4.1 The surviving criterion was false — and it is that criterion which had closed four batches

Since FLAT-1 the ledger carried this sentence: *a family is created only on a **construct of the
compiled language**, never on a **nature of analysis**.* It served to set aside FLAT-1, FLAT-7 and `stdlib_class/`.

**It is false, and
the code refutes it.** `CONV-018` places in its ❌ column "organised by **Rust type**" (`structs/`) — a *nature of analysis* is **not** targeted there. And `hir_analyses/mod.rs` already groups "by the fact they stamp" whereas `hir_passes/mod.rs` places `numeric/`, `nullability/`, `redundancy/` under the **positive** CONV-018. The criterion was **narrower than the convention it claimed to apply**.

**What replaces it**, and which is the grammar that three crates already share: **a folder names a subject, and the subject is stated in the verb of the phase** — what the pass **rewrites**, what the analysis **stamps**, what a module **carries**. `axle_hir`, `axle_sema` and `axle_codegen` say the same thing under three verbs. The "three grammars" the command assumed are **one**.
Remaining: amend CONV-018 and delete the ledger clause (P1 of the plan `/tmp/reorg_core_arch.md` — **zero lines of code**).

### 4.2 `drop_insertion/`: the announced cost was false

The ledger set it aside on "~100 `pub(super)` sites to rewrite". **`pub(super)` remains correct *inside a group***: only the items that **cross** the boundary widen, and their number is derived before writing. The batch therefore goes from "set aside" to "to do in a wave with a build".

Meanwhile, measurement showed that **the largest announced cost of the
workstream is elsewhere, and it is nil**: in `axle_runtime`, `lib.rs`
declares each top-level module **at the
root** via `#[path]`. Moving a file into a subfolder and correcting its `#[path]` line changes **neither the module path nor the visibility of an item** — `pub(super)` means "from the root" wherever the file lives. **The trap paid for twice does not bite there.** This is the fact that makes the overhaul of `runtime` — the owner's priority — free of risk.

### 4.3 The proposals, by area

**runtime** (plan `/tmp/reorg_runtime_arch.md` + the `@coherence` report) —
P0: **eight fossil folders** in `concurrency/` (their names — `carrier`, `stack/switch`, `sched`, `task`, `wait`, `blocker`, `channel` — are the **rejected** taxonomy of the stackful model; git does not track empty folders, so they are invisible in `git status` and **absent from a clone**) · P1: `mem/` is a catch-all drawer rather than a taxonomy — `mem/{shared,recycle,heap,stats}/`, and `lazy_slot.rs` + `thread_teardown.rs` **move back up to the root** because they are not memory · P2: `concurrency/` — `coro/` absorbs its three orphans, `thread/` and `event_loop/` separate the two worlds · P4: `mutex.rs` → `synchronized.rs` (two homonyms in the same area) · P5: **seven vestigial `pub mod`** (`global_alloc`, `shared_cache`, `shared_obj`, `spawn_args`, `printf`, `axle_native_lang`, `profile`) — a `#[no_mangle]` keeps its link in a private module.

**State on the tree.** P1: `mem/{arena,heap,recycle,shared,stats}/` exists; `lazy_slot.rs` and `thread_teardown.rs` remain at the root. P0: the folders `concurrency/{carrier,stack,task,wait,blocker,channel}/` now contain files, and the "fossil folders" finding is **to reconfirm**. P4: `concurrency/synchronized.rs` exists; `mutex.rs` **to reconfirm**. P5 **open**: `global_alloc`, `shared_cache`, `shared_obj`, `printf`, `axle_native_lang`, `profile` remain `pub mod` in `axle_runtime/src/lib.rs`.

**core** (plan `/tmp/reorg_core_coherence.md`) — **P1: `axle_diagnostics`
has a dead half.** `Diagnostic`, `Severity`,
`DiagResult`, `ErrorCode` have **zero readers
outside the crate** (`Span` has 545, `SourceId` 17) whereas the crate declares itself their SSOT; the real
catalogue is `axle_sema/src/error/code.rs`. The dead-surface sweep of 30/09 did not see it **because it covered
the six other crates** · P2: narrow the `pub` of what has a reader · P3: the **four pass tables have three homes** (`checks_schedule` under `hir_builder/pipeline/`, `transforms_schedule/` under `hir_passes/`, `schedule.rs` under `hir_analyses/`) plus a fourth for their vocabulary, `pass/`, whose name **collides** with `axle_sema_kernel::pass` · P4: **one vocabulary of subjects** for the three trees — they diverge today on the same subjects (memory = `memory`/`ownership`/`mem`, ops = `arithmetic`/`numeric`/`ops`, C boundary = `abi`/`ffi`, flow = `branch_outline`/`flow`), and two files are in the wrong place: a rewriting pass of **1432 lines** under `bounds/relational/`, and `thread_locality` under `memory/` · P6: **`ARCHITECTURE.md` says "dependencies always point down", which is false** — `axle_common` is the root and the kernels sit *beside* `axle_hir`; the map is a **DAG**, not a stack · P8: `rmdir
crates/0-base/axle_hir/src/naming/` (empty).

**State on the tree.** P3 **open**: the three table homes persist (`hir_builder/pipeline/checks_schedule.rs`, `hir_passes/transforms_schedule/`, `hir_analyses/schedule.rs`), and `axle_sema/src/pass/` still exists. P8 **obsolete**: `crates/0-base/axle_hir/src/naming/` is not empty (`handles.rs`). P6 **open**: `ARCHITECTURE.md:48` still says "Dependencies always point **down**". P1 **partial**: three files outside `axle_diagnostics` touch `Severity` or `DiagResult`.

**periphery** (plan `/tmp/reorg_periphery_arch.md` + `…_coherence.md`) — **P2.1: the stdlib inventory
describes 108 lines out of 27 641.** `axle/` (17 413 lines, the surface) and `native/` (10 120, the shims) are in **no** inventory, and **`axle/` has no size ceiling** — thirteen modules exceed 450 lines, up to **1315**. (Correction of a premise: `native/` **is** read, by the Rust corpus of `axle_internal_lint`; the gap is `axle/`.) · P2.3, P3.5, P4.3: narrow the dead `pub` of three crates · **the mangle keys on the last route segment, not on the group** — re-filing a `.axle` moves no symbol, **renaming its stem renames them all** · P4.1: `axle_fmt/lower/` — the `//!` declares four slices, the disk splits one of them over four flat files · P1.2: `axle_tls` under `5-stdlib/` — **set aside** (see §4.4).

**State on the tree.** P4.1 **partial**: `crates/6-tools/axle_fmt/src/lower/decls/` and `decls.rs` (344 lines) coexist. P2.1: the stdlib inventory is not re-verified here.

**fmt** — no move beyond P4.1: the `lower/` taxonomy holds, argued.

### 4.4 The disagreement, and how it was settled

`@arch` proposed moving `axle_tls` from `5-stdlib/` to `4-runtime/`, because the documentation registry already classes it under runtime. **`@coherence` refuted it,
and its argument is better**: the real rule is **"a satellite is filed beside its principal"**, the principal of `axle_tls` is `axle_stdlib` (linked by `axle/net/tls.axle`), and `axle_tls` **has no edge** to `axle_runtime`. The move **would create** the incoherence it claims to repair. `axle_reactor`, by contrast, is indeed beside its own.

**And `@coherence` found a
hidden edge, with its measurement**: `axle_stdlib/Cargo.toml` depends on `axle_reactor`, and `nm` on the shipped archive shows that **`libaxle_stdlib.a` defines the seven symbols of `axle_reactor`**, contains `polling`, and defines symbols of `axle_runtime`. The link order is `stdlib → runtime → reactor → tls`, so the stdlib archive is **the first**: for any symbol the runtime defines, it is its definition that wins. The sentence of `runtime/tree.md` — "the split keeps the content of each crate out of a program that names none of its symbols" — is **false for the stdlib archive**. **Status: VERIFIED as to the measurement, SUSPECTED as to its scope** — the artifact was not rebuilt, which the wave forbids.

### 4.5 Ranking, and what goes to `@dev` first

| Rank | Batch | Risk | Build? |
|---|---|---|---|
| 1 | **P2.1** inventory `axle/` + `native/` | low | no |
| 2 | **P1** `axle_diagnostics`: the dead half | low | no |
| 3 | **P2.3 / P3.5 / P4.3** narrow the dead `pub` | very low, but invisible without a build | no |
| 4 | **P0/P8** the fossil folders | nil | no |
| 5 | **P3.4** `PATH_SEP`/`USE_PREFIX` to their home | almost nil | no |
| 6 | **P6 / P1** the doctrine: the grammar, the DAG, CONV-018 | nil | no |
| 7 | **P4.1** `lower/decls/` | low | no |
| 8 | **P1/P2 runtime** `concurrency/` + `mem/` | **nil** (the `#[path]` fact) | no |
| 9 | `mutex` → `synchronized`, the vestigial `pub` | low, not provable here | yes |
| 10 | **P4** the vocabulary of the three trees · **drop_insertion** · `stdlib_class/` | medium to high | yes |

**The first eight went out to `@dev` the same day**, in parallel and on disjoint files. The last two wait for a **wave with a build**: their red is a narrowed `pub(super)` or an `E0603`, which nothing here can observe.

---

## 5. Explicitly out of scope

- **`axle_runtime` / `axle_stdlib`** — block 3 of the original prompt (§0.4), set aside for a following workstream.
- **The v0.14.1 bump** — applied (manifest, `CHANGELOG.md`, `README.md` badge), **not committed**, and the definition-of-done never ran on it. The submodule pointer `tests/programs/smalt` is also uncommitted.

---

## 6. The working regime, set by the owner

> **It cancels the definition-of-done doctrine
stated above. It is not rewritten.**

```
and I will also ask you to commit cleanly by theme upstream and push upstream, because I am going to be away, I want you to continue autonomously, you can re-run the coherence agents when you have worked through facts. do not run cargo test, we don't care about it. at most a cargo build at the end of each long wave, the goal is not to lose time and not to crash the IDE. I insist that you push.
```

What changes, concretely:

1. **`cargo test`
does not run.** Neither the full suite, nor `axle_cli --test
integration`, nor a filter. Validation by the samples is **suspended**: the contract of `tests/samples/` remains the design reference, but nobody runs it during this workstream.
2. **At most one `cargo build`,
at the end of a long wave** — not at each batch. It is the only safety net, it is explicitly optional, and it serves to avoid pushing a tree that does not compile at all.
3. **Commit by theme + push** at the end of each wave. The work must not stay in the tree: the owner is away.
4. **The `coherence` agents are re-run as facts get worked through** — the bottleneck is not our capacity for analysis but our capacity to work through the findings (`axle_codegen` is in progress, #4).
5. The red proofs asked of the devs (`@guard`) **are no longer the acceptance criterion**: a batch is delivered when the code is written and the docs followed, not when the command has run. What remains is the proof **by reading** — and deletion, for its part, stays proved by the compiler whenever a `build` runs.

---

## 7. Findings outside the batches

### CONTRACT-PURITY-1 — the runtime attribute table is tied to the runtime for only two columns 🟡

`runtime_attrs::catalogue::CATALOG` is an assertion **kept by hand** about bodies in another crate: each row declares what a runtime symbol is (`nounwind`, `returns_noalias`, `nofree`, `nosync`, `willreturn`, `cold`, `speculatable`, `noinline`, `allocsize`, `allockind`, `alloc_family`, `memory(...)`). A row that lies is a row LLVM believes — a false `memory(none)` lets a load be hoisted above a call that wrote, a false `willreturn` lets one assume a call returns — and no test in the suite goes red.

The `axle_internal_lint` pass `runtime-attr-claim` (with its half `runtime_attr_bodies`) has just been written: it ties **two** columns to the implementation — a `memory(none)` whose body reaches a `static`, a `willreturn` whose body calls a value that was passed to it. The other columns (`nounwind`, `nofree`, `nosync`, `speculatable`, `returns_noalias`, and the three of `alloc*` form) remain assertions that no pass confronts with the body — the catalogue's `//!` says so itself (« The rest no gate decides »). Do not reopen the question as a CONV-001 violation: the table describes the frozen runtime library and libc, not a per-program fact (`refactor.md` §6.7 settles it) — the subject here is **the coverage of the gate**, not the key by name.

**What would close the gap**: extend `runtime-attr-claim` to the columns a syntax tree can decide (a false `nofree` / `nosync` / `speculatable` shows in the calls of the body), or decide which are out of reach of a source reading and say so in the `//!`. The catalogue already names the two forms the pass does not know how to read (a call through an impl of `Drop`, a symbol that no runtime function defines).

**Guard**: one `tests/passes.rs` fixture per added column, the rejected one and the accepted one.

### CONTRACT-INLINE-1 — `InlineHint::Always`: a stale comment, and a fact held without a guard on the codegen side 🟡

Two remnants, same subject.

1. **The variant's doc cites a rule that no longer exists.**
   `program/model/function.rs:668-669` describes `InlineHint::Always` as "body
   is a single trivial expression, must inline regardless of opt level (the
   `is_trivial` rule)". Yet there is no longer any shape recognition: the
   `inline_decision` module itself says "There is no shape recognition", and the
   level is decided on `INLINE_ALWAYS_STMT_THRESHOLD` + the growth budget, not on
   `is_trivial`. The comment lies on both points.
2. **"`Always` ⇒ non-recursive" is held only in sema.**
   `alwaysinline` on a recursive function is a **hard error** in LLVM.
   `inline_decision` excludes the members of a call cycle (`unfoldable`), but on
   the codegen side `optimization/attrs/inline_hint.rs` only maps
   `Always → Alwaysinline` — no defence. This conforms to CONV-001 (the fact is
   the stamp), except that the guarantee is a fact only the upstream pass holds: a
   regression of its cycle guard gives not a diagnostic but a failure of
   `module.verify()`.

**What would close (1)**: rewrite the doc on the real rule (count threshold +
budget), without `is_trivial`. **For (2)**: either a `debug_assert` on the codegen
side (the slot must not be on a cycle), or explicitly accept the contract. Low
value; to take up with the next change to the level.
