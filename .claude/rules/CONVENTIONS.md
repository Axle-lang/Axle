# CONVENTIONS.md — Axle compiler coding constitution

> Optimised for LLM reading. Every rule carries a stable `CONV-XXX` id.
> A rule exists here only if it is backed **either** by an existing
> `tools/watchdogs/check_*.sh` watchdog **or** by a real pattern found in
> `crates/`. Nothing is invented.

---

## 0. Meta

**Scope.** All of `crates/` (examples are drawn from `axle_sema` /
`axle_codegen`, but the rules hold for the whole workspace unless noted).

**Three references, three roles — do not conflate them:**

| File | Answers | Does not |
|---|---|---|
| `CLAUDE.md` | *How to navigate / build / test the repo* (commands, LLVM prerequisites, where the specs live) | does not describe how to write the code |
| `.claude/rules/CONVENTIONS.md` (this file) | *How to write the code* (style, structure, invariants, anti-drift) | does not perform mechanical checks |
| `tools/watchdogs/check_*.sh` | *Mechanical verification* (CI grep-gates, one invariant per script) | does not carry the prose rationale |

When a `CONV-XXX` is *hard* (greppable) it points to its watchdog.
When it is *soft* (judgement) it points to `reviewer` (the review agent).
The full mapping is in §11.

**The founding contract**, repeated everywhere: **sema decides, codegen
transcribes.** Every other rule follows from it or protects it.

---

## 1. Pipeline contract — "sema decides, codegen reads"

The pipeline is HIR-first: `AST → HIR (axle_sema) → LLVM IR
(axle_codegen) → binary`. A **shape decision** (does this need a memset?
is this loop unrollable? is this local non-negative?) materialises as a
**field stamped on the HIR** by an `axle_sema::hir_analyses::*` pass.
Codegen only **reads** that field.

### CONV-001 — Codegen derives no fact from HIR shape
**Rule**: no `axle_codegen` function takes an HIR reference to extract a
fact (`fn(&HirExpr) -> bool/Option/u64/u32/usize/String`); the fact is
stamped by a sema analysis and read off the field.
**Why**: if codegen re-derives a fact sema already knows, the two can
diverge silently — the binary stops honouring the verified semantics.
That is the costliest drift in a compiler (IR corruption with no
diagnostic).
**✅**: `crates/3-codegen/axle_codegen/src/hir_codegen/mem/index/gep.rs` reads
`i.idx_signedness` (stamped by `hir_analyses::index_signedness`) instead
of recomputing non-negativity.
**❌**: `fn loop_has_memset_shape(&HirBlock) -> bool` in codegen — idiom
recognition lives in `hir_analyses` / `hir_passes::array_idioms`.
**Enforcement**: watchdogs `tools/watchdogs/check_no_hir_walker_in_codegen.sh` +
`tools/watchdogs/check_no_hir_visit_in_codegen.sh` +
`tools/watchdogs/check_hir_read_is_confined.sh` (the HIR is reachable only
from `hir_codegen/read/`, so a lowerer has nothing to re-derive from) +
`tools/watchdogs/check_no_hir_fact_call_in_codegen.sh` (the same rule read at
the **call**: those three ask where a helper is *declared*, so a
`fn(&HirExpr) -> fact` hosted in L0 passes all of them and is still codegen
deriving a fact from HIR shape when codegen calls it —
`PointerNullability::of_operand` was exactly that, deciding at emission whether
a refcount decrement keeps its null guard. The forbidden names are **derived**
from `axle_hir`'s own signatures rather than carried as a list, since a list
would not know about the next such helper. A `&HirType` parameter is not
collected: a type is data codegen must read to choose its LLVM types, and that
is the line CONV-001 draws).

### CONV-002 — `match &expr.kind` / `match &stmt.kind` is banned outside declared dispatchers
**Rule**: matching on `HirExprKind` / `HirStmtKind` is allowed only in
the canonical dispatchers and the declared variant-unpackers; anywhere
else it is a shape decision that belongs in sema.
**Why**: a `match &x.kind` buried in a lowerer is an emission decision
taken by codegen — exactly what the contract forbids. The whitelist
names the only legitimate routing / addressing points.
**✅**: `crates/3-codegen/axle_codegen/src/hir_codegen/expr/dispatcher.rs`
`match &expr.kind { … }` — a declared dispatcher: emits no IR, routes
each variant to a focused lowerer.
**❌**: a `match &arg.kind` inside an arbitrary lowerer that picks an
emission shape.
**Enforcement**: watchdog `tools/watchdogs/check_no_kind_match_outside_dispatcher.sh`.
Whitelist: `expr/dispatcher.rs`, `stmt/dispatcher.rs`,
`assignment/mod.rs`, `concurrency/spawn.rs`, `mem/index/gep.rs`,
`mem/index/receiver.rs`, `loops/range/compare.rs`, `expr/args.rs`,
`read/place.rs`. The last two are addressing unpackers: `expr/args.rs`
resolves the backing-storage pointer of a static array argument, and
`read/place.rs` recovers the `(class, field)` pair a stamped layout
decision is keyed on from the single `HirExpr` a statement lowerer is
handed. Neither decides anything — the answer comes from the stamp.

### CONV-003 — Dispatchers are exhaustive (no premature `_` arm)
**Rule**: the `HirExprKind` / `HirStmtKind` dispatchers carry no
wildcard arm; adding an HIR variant must break codegen compilation until
it is handled.
**Why**: a `_ =>` turns an omission (unhandled variant) from a compile
error into a silent runtime bug. Exhaustiveness makes the Rust compiler
the guardian.
**✅**: `expr/dispatcher.rs` ends with
`HirExprKind::Error => Err(internal_err(msg::HIR_ERROR_REACHED_CODEGEN))`
— every variant named, no `_`.
**❌**: `match kind { HirExprKind::Call(c) => …, _ => Ok(default) }`
masking future variants.
**Enforcement**: compile-time (Rust exhaustiveness) + `reviewer`.

### CONV-004 — `EmitState` never mirrors a fact already stamped on the HIR
**Rule**: `EmitState` (per-function codegen state) carries no map that
duplicates a `HirLocal` / `HirParameter` field (`nonneg_locals`,
`heap_buf_sizes`, `local_slot_classes`, `owned_ffi_string_locals`).
**Why**: a codegen cache that re-stores HIR data reopens the drift
channel. The fact is read off `HirLocal` via `cg.current_local(id)`.
**✅**: `crates/3-codegen/axle_codegen/src/hir_codegen/functions/emit_body.rs`
reads `owns_ffi_string` / `static_buf_count` directly off the
`HirLocal`.
**❌**: `struct EmitState { nonneg_locals: HashSet<u32>, … }`
reintroducing a mirror.
**Enforcement**: watchdog `tools/watchdogs/check_no_state_mirror_in_emit_state.sh`.

---

## 2. Single source of truth (anti-drift)

A string or threshold shared between two modules exists **once**. Any
local literal / `const` duplicating an SSOT is a drift channel.

### CONV-005 — Runtime ABI symbols → `axle_common::abi`
**Rule**: every FFI symbol name (`__axle_*`) is a `pub const` in
`axle_common::abi::*` (submodules `symbol`, `runtime_symbol`,
`stdlib_symbol`, `fn_name`, …); never an inline literal on the compiler
side.
**Why**: a runtime rename must propagate mechanically to codegen. A
hard-coded literal breaks that — the linker fails, or worse, links the
wrong symbol.
**✅**: `crates/3-codegen/axle_codegen/src/abi_resolver.rs` resolves roles via
`AbiResolver` backed by `axle_common::abi`.
**❌**: `module.add_function("__axle_arena_allocate", …)` instead of
importing the `const`.
**Enforcement**: watchdog `tools/watchdogs/check_no_inline_abi_symbol.sh`.

### CONV-006 — LLVM labels → `axle_codegen::labels`
**Rule**: every label / global / intrinsic name handed to inkwell goes
through a `const LL_*` or an `ll_*(…)` factory in `labels.rs`; no inline
`format!("some.label.{}", …)`.
**Why**: a label naming convention scattered across `format!` calls
contradicts itself at the first refactor. The central table keeps it
consistent and dedup-able.
**✅**: `crates/3-codegen/axle_codegen/src/hir_codegen/expr/args.rs`
`labels::LL_HEAP_PTR_LOAD`.
**❌**: `builder.build_load(ty, p, &format!("field.gep.{}", idx))`.
**Enforcement**: watchdog `tools/watchdogs/check_no_inline_ll_label.sh`.

### CONV-007 — Shared numeric thresholds → `axle_common::limits`
**Rule**: every routing threshold sema and codegen must share
(`*_THRESHOLD`, `*_MAX_BYTES`, `*_MIN_BYTES`, `*_MAX_LEN`, `*_MAX_DEPTH`,
…) lives in `axle_common::limits`; no local copy.
**Why**: a local copy drifts. If sema routes an allocation by
`STACK_ALLOC_BYTES_MAX` and codegen by a different value, the binary
allocates into the wrong tier.
**✅**: `axle_common::limits::MAX_INHERITANCE_DEPTH` honoured by
`assignability::is_subclass_of` (sema) AND `expr::rtti` (codegen).
**❌**: `const STACK_MAX: u64 = 32768;` redefined in a codegen module.
**Enforcement**: watchdog `tools/watchdogs/check_no_inline_threshold.sh`.

### CONV-008 — Diagnostic messages are centralised
**Rule**: every user-facing message lives in a typed factory —
`axle_codegen::error::msg::*` on the codegen side, `SemanticError::*` on
the sema side; no multi-line `format!(…)` at the diagnostic site.
**Why**: an inline duplicated message forces chasing every copy on the
slightest wording change. The factory is the single point.
**✅**: `crates/3-codegen/axle_codegen/src/error/msg/*.rs` (factories); call sites:
`Err(unsupported(msg::top_level_global_unsupported(&name)))`.
**❌**: `Err(CodegenError::Unsupported { message: format!("feature {} not\n supported in {}", f, ctx) })`
at the site.
**Enforcement**: watchdogs `tools/watchdogs/check_no_format_in_diag.sh`
(multi-line) + `tools/watchdogs/check_no_debug_format_in_diag.sh` (forbids
`format!("{:?}", *_ty)`, see CONV-009).

### CONV-009 — No `{:?}` on a type inside a diagnostic
**Rule**: rendering a type for the user goes through
`axle_sema::pretty::pretty_type(types, ty)`; never `format!("{:?}", *_ty)`.
**Why**: `{:?}` exposes the internal representation
(`HeapOwned(User(TypeId(3)))`) instead of the source form (`Point*`).
The diagnostic becomes unreadable.
**✅**: `crates/2-sema/axle_sema/src/pretty/mod.rs` `pretty_type`.
**❌**: `format!("expected {:?}, found {:?}", expected.ty, found.ty)`.
**Enforcement**: watchdog `tools/watchdogs/check_no_debug_format_in_diag.sh`.

---

## 3. Method vs free function vs static function

The choice between `x.action(…)` and `action(x, …)` is a **semantic**
decision, taken case by case — never a blanket "everything is a method"
or "everything is a free function". The only question that settles it is:
**who is the subject of the action?**

- **Reason by object — a method `carrier.action(…)`** — when the carrier
  is the genuine receiver: the action is *about it*, it owns the coherent
  bundle of state the operation reads or mutates, and the call reads as
  "the carrier does this to itself" (`animal.dormir()`,
  `module.freeze()`, `cache.insert(…)`).
- **Reason by transformation — a free function `action(ctx, subject, …)`**
  — when the first parameter is *threaded context / environment* and the
  real subject is the value being produced or transformed. The call reads
  "do X to the subject, within this context", not "the context does X to
  itself" (`lower(cg, expr)` — the expr is the subject, `cg` is the
  codegen environment carried along).

Deciding factors, in order: **who receives the action**, **who owns the
state it touches**, **whether it reads/mutates the carrier's own internal
state or merely uses it as plumbing**. Several pieces of state that move
and change together as one entity make that entity an object that earns
methods; a stateless step over a passed-in value is a free function. The
carriers in this codebase are `ProgramCodegen` / `EmitState` (codegen)
and `LowerCtx` / `FunctionCtx` (sema).

### CONV-010 — Method when the carrier is the subject and owns the state touched
**Rule**: write a method `fn …(&mut self)` on a carrier (`ProgramCodegen`
/ `LowerCtx` / …) when the action is *about that carrier* — it reads or
mutates the carrier's own coherent state: cache, runtime declarations,
LLVM module, driver, RAII guard, table freezing. The call must read as
"the carrier does this to itself".
**Why**: a method is a claim of ownership — "this state is mine, this
operation belongs to me". Using one when the carrier is mere plumbing
mislabels the relationship; *not* using one when the carrier truly owns
the state scatters its invariants across free functions that cannot
protect them.
**✅**: `ProgramCodegen::declare_runtime_fn` (mutates `mcg.module`),
`ModuleCg::freeze` / `declare_function` (freeze `functions`),
`cache_api::*`, `abi(&self)` — each is *about* the carrier's own state.
**❌**: a method `fn lower_some_node(&mut self, n: &HirX)` whose subject
is the node, not the carrier (see CONV-011).
**Enforcement**: `reviewer`.

### CONV-011 — Free function when the carrier is context and the value is the subject
**Rule**: lower / transform an HIR node with a free function
`fn(cg: &mut <carrier>, node, …)` when `cg` is the threaded codegen
environment and the subject of the action is the node being transformed.
Using `cg`'s helpers (`cg.lower_expr`, `cg.resolve_local`) is *using
context*, not the operation being *about* `cg` — that distinction, not
the mere presence of `&mut cg`, is what keeps it a free function.
**Why**: the subject of `lower(cg, expr)` is the expr; `cg` is the ambient
environment every lowerer needs. Modelling it as a free function states
that truth and lets the dispatcher read as a routing table of "lower
*this* / emit *that*". When the operation instead becomes about the
carrier's own state, CONV-010 applies and it is promoted to a method.
**✅**: `fn lower(cg: &mut ProgramCodegen, expr: &HirExpr) -> Result<…>`
(`expr/dispatcher.rs`), `fn field(cg, …)`, `fn arith(cg, …)`,
`args::lower_args(cg, …)`.
**❌**: `impl ProgramCodegen { fn lower_arg(&mut self, arg) … }` —
dressing a node transformation up as a method on the environment.
**Enforcement**: `reviewer`.

### CONV-012 — Pure static function for a stateless helper; never a synthetic `self`/`SelfExpr`
**Rule**: a stateless helper is a free `fn` with no carrier; a static
function (an Axle class method with no receiver) never receives a
synthetic `self` prepended to its arguments.
**Why**: prepending a `SelfExpr` on the static path creates one more argument
than the LLVM signature expects → assertion or ABI mismatch.
**✅**: `hir_builder/expr/dispatch/calls/method.rs` dispatches a static
call via `HirCallTarget::Function(fid)` with exactly the user arguments.
**❌**: `if is_static { args.insert(0, ctx.make_expr(…, HirExprKind::SelfExpr)); }`.
**Enforcement**: watchdog `tools/watchdogs/check_static_fn_dispatch.sh`.

---

## 4. Signatures & arguments

### CONV-013 — Carrier first; ≤3 orthogonal HIR-ref/scalar positionals
**Rule**: when a carrier exists, it is the first argument. Beyond ~3
*orthogonal* positional HIR refs / scalars, group them.
**Why**: a 6-positional call is unreadable and invites argument
inversion. The leading carrier is the convention the dispatcher expects.
**✅**: `super::mem::index(cg, &i.receiver, &i.idx, i.idx_signedness, &expr.ty)`
— carrier first, orthogonal args.
**❌**: `fn emit(cg, a, b, c, d, e, f, flag1, flag2)` flattened out.
**Enforcement**: `reviewer`.

### CONV-014 — A `XxxPlan` / `XxxSpec` / `XxxLayout` param-object when a group travels together
**Rule**: when a group of arguments travels together through several
calls, OR there are several scalars of the same type (inversion risk),
introduce a named struct `XxxPlan` / `XxxSpec` / `XxxLayout`.
**Why**: the named group documents the cohesion and removes inversion.
Precedents are already in place.
**✅**: `SpawnArgsPlan` (`concurrency/spawn.rs`), `SpawnArgsLayout`
(`concurrency/spawn_args_layout.rs`), `TryCatchLayout`
(`exceptions/try_layout.rs`), `TargetSpec` (`target.rs`).
**❌**: threading 5 spawn-layout fields positionally through
`spawn_expr` → `build_thunk` → `emit`.
**Enforcement**: `reviewer`.

### CONV-015 — No bare positional `bool`; enum / newtype instead
**Rule**: no bare positional `bool` for a semantic flag; use a
two-variant enum or a newtype.
**Why**: `emit(x, true, false)` is undecipherable at the call site;
`emit(x, Inclusive::Yes, Signedness::Unsigned)` reads.
**✅**: `idx_signedness` is a dedicated type (not a `bool`) read by
`mem::index`.
**❌**: `range_binary(cg, lo, hi, true, elem)` where `true` means
inclusive (prefer an `Inclusive` type).
**Enforcement**: `reviewer`.

### CONV-016 — IDs are always newtypes
**Rule**: every identifier (`FunctionId`, `TypeId`, `LocalId`,
`MethodId`, `StringId`, …) is a newtype, never a bare `u32` / `u64` /
`String` in signatures.
**Why**: prevents swapping a `TypeId` for a `LocalId` — a silent bug that
corrupts a GEP / vtable.
**✅**: `HirExprKind::Local(LocalId)`; `string_literal::lower(cg, id.0)`
unwraps `.0` only at the last moment.
**❌**: `fn resolve(id: u32)` instead of `fn resolve(id: TypeId)`.
**Enforcement**: `reviewer`.

---

## 5. Boundaries & module size

### CONV-017 — ≤450 production lines per file
**Rule**: no file exceeds 450 lines of *production* code (excluding
inline test modules). Beyond that: split into focused submodules, or — if
the bulk is a data table with no natural cohesion split — add the path to
the watchdog's organic allowlist with a one-line justification.
**Why**: a focused file stays readable and reviewable; the cap has driven
the major splits already landed.
**✅**: `expr/dispatcher.rs` (~154 lines) — one responsibility, routing.
**❌**: a file padding past the cap with mixed responsibilities — split
by language taxonomy instead.
**Enforcement**: watchdog `tools/watchdogs/check_file_lengths.sh` (hard cap) +
`tools/watchdogs/report_large_files.sh` (informational). Organic allowlist:
`limits.rs`, `labels.rs`, `arena.rs`, etc.

### CONV-018 — 1 file = 1 responsibility; folders by language taxonomy
**Rule**: a file carries one responsibility; folders follow the taxonomy
of the compiled language (`ops/`, `mem/`, `aggregates/`, `concurrency/`,
`loops/`, `exceptions/`…), not the Rust type.
**Why**: you look for "where is index lowering" → `mem/index/`, not
"where are the `impl`s of `Foo`".
**✅**: `hir_codegen/{ops,mem,aggregates,alloc,loops,exceptions,concurrency}/`
— split by language construct.
**❌**: a `structs/` folder grouping all the Rust `struct`s of codegen.
**Enforcement**: `reviewer`.

### CONV-019 — `mod.rs` = wiring + re-exports
**Rule**: a `mod.rs` declares submodules and re-exports the public
surface; it carries no heavy logic.
**Why**: separates the wiring plan from the content and keeps a folder's
entry point readable.
**✅**: `expr/leaves/mod.rs` (~8 lines), `expr/binary/mod.rs` (~7 lines)
— pure wiring.
**❌**: a 300-line `mod.rs` mixing module declarations and lowering.
**Enforcement**: `reviewer` (size via CONV-017).

---

## 6. Errors

### CONV-020 — `Result<_, Vec<PhaseError>>` per phase; no god-type
**Rule**: each phase returns its errors as data in its own typed enum
(`SemanticError`, `CodegenError`, `ParseError`, …). No single
`CompileError`, no `Box<dyn Error>` in a public API.
**Why**: the caller must be able to handle each variant; a vague type
makes the error uninterpretable.
**✅**: `axle_sema::analyze_with_opts(&Program, …) -> Result<HirProgram, Vec<SemanticError>>`.
**❌**: `fn analyze(p) -> Result<HirProgram, Box<dyn Error>>`.
**Enforcement**: `reviewer`.

### CONV-021 — Zero `.unwrap()` in production
**Rule**: no `.unwrap()` outside `#[cfg(test)]` / `tests/`. Replace with
`?`, `.unwrap_or*`, or `.expect("<invariant>")`.
**Why**: `.unwrap()` is an undocumented panic; a production-grade
compiler returns its errors as data.
**✅**: `expr/dispatcher.rs` `.unwrap_or_else(|| ll_unknown_global_label(id.0))`.
**❌**: `let g = self.hir.globals.get(id).unwrap();`.
**Enforcement**: watchdog `tools/watchdogs/check_no_unwrap.sh`.

### CONV-022 — `.expect("…")` tolerated ONLY when the message IS the invariant
**Rule**: `.expect(msg)` is allowed only if `msg` states the invariant
that makes the panic unreachable. No vague message.
**Why**: the message documents why the case cannot happen; a hollow
message (`"should work"`) is no better than `unwrap`.
**✅**: `hir_passes/drop_insertion/walker_ops.rs`
`.expect("a call with a live owned binding must be stamped")` — the message
names the stamp that makes the `None` unreachable, so a reader can check it.
**❌**: `.expect("ok")`.
**Enforcement**: watchdog `tools/watchdogs/check_no_panic_family.sh` (flags an
empty `.expect("")`); message quality is reviewed by `reviewer`.

### CONV-023 — Zero `panic!` / `unreachable!` / `todo!` / `unimplemented!` in production
**Rule**: none of these macros in production code. An "impossible" case is
modelled as a propagated typed internal error
(`internal_err(msg::…)` / `SemanticError::*`), or as `.expect("<invariant>")`
when genuinely unreachable. A debug-only invariant harness may use
`assert!` / `debug_assert!`.
**Why**: a panic macro is a crash with no user diagnostic, and its unwind
can cross the FFI boundary. Every helper returns `Result` / `Option`.
**✅**: `expr/dispatcher.rs`
`Err(internal_err(msg::HIR_ERROR_REACHED_CODEGEN))` instead of
`unreachable!`.
**❌**: `unreachable!("float_bits: …")` in a lowering helper.
**Enforcement**: watchdog `tools/watchdogs/check_no_panic_family.sh`.

### CONV-024 — Real `Span`, never `Span::dummy()` in production
**Rule**: every diagnostic carries a real typed `Span` (`Span::Source(…)`
for source bytes, `Span::RuntimeSynth { function }` for a synthesised
node); `Span::dummy()` is reserved for tests.
**Why**: a dummy span points the ariadne diagnostic at the wrong place in
the source.
**✅**: synthesised codegen nodes → `Span::RuntimeSynth { … }`.
**❌**: `SemanticError::… { span: Span::dummy(), … }` in production.
**Enforcement**: watchdog `tools/watchdogs/check_no_dummy_span.sh`.

---

## 7. HIR / codegen invariants

### CONV-025 — No `TypeId::new(0)` outside seeding
**Rule**: `TypeId(0)` is the "unresolved" sentinel: ids are minted in
registration order by `HirProgram::push_type`
(`crates/0-base/axle_hir/src/program/mod.rs`), so index 0 belongs to the first
type sema pre-registers (`hir_builder::passes::preregister_ids`
`RegisterVisitor::take_type`). No production sema/codegen code
constructs `TypeId::new(0)`.
**Why**: a fabricated `TypeId(0)` aliases whichever type owns slot 0;
feeding it to codegen silently corrupts GEP / vtable / alignment.
**✅**: sema resolves the type via the naming table / stdlib metadata
before constructing the `TypeId`.
**❌**: `let placeholder = TypeId::new(0);` in a sema lowering.
**Enforcement**: watchdog `tools/watchdogs/check_no_typeid_zero.sh`.

### CONV-026 — `HirFunction` via `..Default::default()` for analysis-phase fields
**Rule**: a `HirFunction { … }` literal never explicitly sets the fields
populated by analysis passes (`may_throw`, `uses_arena`, `ctor_inits_all`,
`effective_return_type`, `inline_hint`, `fp_mode`, `link_name: None`); it
absorbs their default via `..Default::default()`.
**Why**: writing those fields by hand creates debt: adding a new analysis
field forces updating N sites instead of one.
**✅**: `HirFunction { id, name, kind, params, return_type, body, …, ..Default::default() }`.
**❌**: `HirFunction { …, may_throw: false, uses_arena: false, effective_return_type: HirType::Unit, inline_hint: InlineHint::None, … }`.
**Enforcement**: watchdog `tools/watchdogs/check_no_handwritten_hir_function_literal.sh`.

### CONV-027 — Function / id table is "write-once", frozen between passes
**Rule**: an index addressed by `FunctionId.0` / `TypeId.0` is written in
one pass and frozen (`freeze`) before the reading pass; any post-freeze
write panics by construction.
**Why**: a late push shifts indices already observed → silent IR
corruption. The freeze materialises the write-once contract (mirror of
`IdTable::freeze` in sema).
**✅**: `ModuleCg::freeze` + `declare_function` with `assert!(!self.frozen, …)`.
**❌**: `self.mcg.functions.push(f)` during pass 3 (body emission).
**Enforcement**: runtime `assert!` + `reviewer`.

### CONV-028 — `HirVisit` / `HirVisitMut` exhaustive; never in codegen
**Rule**: every HIR walker goes through `HirVisit` / `HirVisitMut`
(exhaustive: adding a field breaks the walkers, intentionally).
`axle_codegen` neither imports nor implements these traits.
**Why**: exhaustiveness forces every consumer to update when the HIR
changes; codegen walking the HIR re-derives what sema should have stamped
(CONV-001).
**✅**: escape collector, termination walker, ownership walker in sema
ride `HirVisit`.
**❌**: `impl HirVisit for SomeCodegenPass` in `axle_codegen`.
**Enforcement**: watchdog `tools/watchdogs/check_no_hir_visit_in_codegen.sh` +
compile-time exhaustiveness.

---

## 8. Comments

### CONV-029 — INTENT and WHY, never the WHAT
**Rule**: a comment explains why the code exists / why a guard is there,
not what the line literally does.
**Why**: the WHAT is in the code; the WHY is the non-recoverable
information.
**✅**: `program_codegen.rs` documents *why* the `functions` table is
frozen (index shift = corruption).
**❌**: `// increment the counter` above `count += 1;`.
**Enforcement**: `reviewer`.

### CONV-030 — Module `//!` = pipeline role + entry/exit invariants; concrete `// SAFETY:`; doc on `pub` surface
**Rule**: every module carries a `//!` situating its role in the pipeline
and stating its entry/exit invariants; every `unsafe` block carries a
concrete `// SAFETY:`; every `pub` item carries a doc comment.
**Why**: the `//!` is the first thing a reader (human or LLM) sees; a
hollow `// SAFETY:` invalidates the guarantee; an undocumented `pub` is an
unwritten contract.
**✅**: `expr/dispatcher.rs`
`//! HIR expression dispatcher — pure match … router. … emits no IR.`.
**❌**: a lowering module with no `//!`, an `unsafe { … }` with no
`// SAFETY:`.
**Enforcement**: `reviewer`.

### CONV-031 — Absolute ban on any temporal or process marker
**Rule**: no comment contains a temporal/process marker: no "audit B.7",
"G.14", "sprint-03", "S4-9", "C-06", "P6.2", "vague 6", "in this commit",
"a future PR will", "for now", "TODO/FIXME/XXX/WIP", "recently", "no
longer / used to / previously / historic" narration of how the code
evolved. The comment describes the **current state as definitive and
timeless**.
**Why**: these markers rot — the audit is gone in three months, "no
longer X" only makes sense to someone who knew the before. The code
describes what *is*. Live notes go in `.claude/roadmap/README.md`, not
dated into the code.
**✅**: "The element type comes from `expr.ty`'s `Range(elem)` payload set
by sema." (current state).
**❌**: "codegen no longer re-derives X", "previously open-coded in
codegen", "in this commit …".
**Enforcement**: watchdog `tools/watchdogs/check_no_temporal_marker.sh` (process /
audit markers) + `reviewer` (historical narration, which collides with
legitimate present-tense English when grepped mechanically).

### CONV-038 — No measured figure in a comment
**Rule**: a comment carries **no number that came from running something**:
no byte counts ("11 776 bytes", "9.7 %", "~250 KB smaller"), no timings
("28 ms", "1.13 ms against 252 ms"), no symbol or instruction tallies
("214 symbols", "68 raw calls", "1 555 bounds checks"), no
allocation counts from a benchmark. State the **mechanism and its
direction** instead: *what* is paid, and *why* it is paid, never *how
much it measured here*.

A magnitude that is part of the design — a named threshold, a buffer
size, an ABI offset, a documented limit — is not a measurement and stays.
The test is provenance, not the presence of a digit: did this number come
from the design, or from a run?
**Why**: a measured figure is true for one machine, one toolchain, one
commit, and one input. It is stale the day after and the reader has no way
to tell — which is worse than absent, because a wrong number is read with
confidence. Same failure mode as CONV-031's markers: it rots and nothing
goes red. The measurement's home is the **ledger** entry (where it sits
beside the method that produced it and can be re-run) and the **commit
message** (where it is dated by construction).
**✅**: "A runtime guard cannot keep the cost off an unmeasured build:
code that is unreachable at runtime is still linked. Only deciding at
codegen lets the linker drop the chain."
**✅**: `const MAX_READ_BYTES: usize = 65536;` — a design bound, named.
**❌**: "the chain weighed 11 776 bytes in every binary", "costs ~5-15 ms
with host CPU + features", "measured: 200 000 calls retained ~6 MB".
**Enforcement**: `reviewer`. Not greppable: a digit beside a unit is
legitimate in a threshold, a layout, and an error message, so a mechanical
gate here would flag mostly correct code — and a gate that cries wolf is a
gate somebody silences.

---

## 9. Tests

### CONV-032 — Naming `test_<unit>_<scenario>_<expected>`
**Rule**: a test is named `test_<unit>_<scenario>_<expected_result>`.
**Why**: the name alone says what breaks when it goes red, without reading
the body.
**✅**: `test_parse_function_declaration_*`, `test_lower_index_unsigned_*`.
**❌**: `test1`, `it_works`.
**Enforcement**: `reviewer`.

### CONV-033 — Happy path + error case; `unwrap` tolerated in tests
**Rule**: each tested unit covers the nominal path AND at least one error
case; `.unwrap()` / `.expect()` are tolerated *only* in tests.
**Why**: a test that covers only success lets diagnostic regressions
through; in a test a panic IS the assertion.
**✅**: `crates/2-sema/axle_sema/src/tests/core/error_cases.rs` covers the E0xxx.
**❌**: a test module with no `is_err()` case.
**Enforcement**: `reviewer`.

### CONV-034 — Samples are the ground truth
**Rule**: `tests/samples/{compile_pass,compile_fail,pending_features}` and
`crates/2-sema/axle_sema/tests/invariants.rs` are authoritative on what compiles
/ fails; every change must preserve them.
**Why**: these are the end-to-end contracts; breaking them = breaking the
language. The 9 cross-pass invariants lock the pass ordering.
**✅**: `try_catch_basic.axle` + `try_catch_caught.axle` +
`try_catch_function_throw.axle` must stay green.
**❌**: a refactor that flips a `compile_fail` or reddens an invariant
with no explicit justification.
**Enforcement**: `cargo test --workspace` + `reviewer`.

---

## 10. `.claude/docs/` knowledge base

`.claude/docs/` is **the** source of truth for how this compiler works — read
before the code, written before the code, and true at the end of every change.
The `.rs` says what happens; the page says what was decided and why, which is the
half that cannot be recovered by reading harder. `docs/` is its user-facing
counterpart, and the two are updated by the same duty, not by different ones.

### CONV-035 — The docs are read first and updated in the SAME commit
**Rule**: three obligations, one duty.
1. **Read first.** Before touching an area, open `.claude/docs/<area>/README.md`
   then the targeted sub-page. A page that contradicts the code is a bug in one
   of them — settle which and fix that one; never route around a page silently.
2. **Update with the behaviour.** Any behaviour change updates the relevant area
   doc in the same commit. The page is timeless (CONV-031): it states what *is*,
   never how it got there.
3. **Update the public tree too.** When the change is observable to someone
   *using* the language — syntax, stdlib surface, CLI flags, a diagnostic they
   read — `docs/` is updated in the same commit, and the CHANGELOG carries what
   they need to know. A release ships all three or it is incomplete.

The ledger is the opposite direction and is not covered by this rule: fixing
something `.claude/roadmap/` lists **deletes** the entry.
**Why**: a doc that lies is worse than an absent one — an absent page sends the
reader to the source, a lying page sends them to a wrong conclusion with
confidence. And the cost is asymmetric in time: the page is cheap to fix in the
commit that invalidates it, and expensive for every reader afterwards.
**✅**: `sema/analyses/lowering-stamps.md` describes the fields actually stamped;
a new stdlib method lands with its `docs/` entry and its CHANGELOG line.
**❌**: adding an HIR field without touching the area doc; a stdlib rename that
leaves `docs/` naming the old symbol; a page describing a removed codegen path.
**Enforcement**: `reviewer` + `coherence`.

### CONV-036 — Area search must yield the truth
**Rule**: the area-indexed docs (`memory:` → memory model, `sema:` →
passes, …) must be complete and accurate so search returns the truth;
file references point to existing targets.
**Why**: an agent reading `memory/` must find the complete memory model,
not a partial one; a broken reference sends it nowhere.
**✅**: `.claude/docs/overview/{pipeline,crate-layout}.md` describe the
real pipeline + R-01…R-08.
**❌**: a reference to a file that does not exist at the cited path.
**Enforcement**: hard — `axle_doccheck` (`crates/6-tools/axle_doccheck/`) runs
over both trees on every `cargo test --workspace` and in CI: every markdown
link, `#anchor`, backticked repository path, `file.rs:120` citation and
closed-namespace name (`E0xxx`, `CONV-XXX`, `check_*.sh`, `Hir*Kind::Variant`)
must resolve. Only closed namespaces are checked, deliberately — a scanner that
also verified open sets would report the 87% of backticked spans that are
ordinary prose, and a gate that cries wolf is a gate somebody silences.
Exceptions live in `tools/doccheck.toml` with one justification each, and an
entry that silences nothing fails the run. Plus `reviewer` + `coherence` for
what no gate can decide: whether the page is *complete*.

### CONV-037 — A pass declares its tier; "optional" is a claim two guards hold
**Rule**: every row of a sema pass table declares a
[`PassTier`](../../crates/2-sema/axle_sema_kernel/src/pass/order.rs) — `Verify`,
`Lower` or `Optimise` — and `Optimise` means the pass can be left out with **no
change to any diagnostic and no change to observable behaviour**. `Lower` is the
answer whenever something mandatory reads what the pass produced; it does not
mean "an optimisation too valuable to skip". A `Verify` row is built from
`VerifyPass`, whose body takes `&HirProgram`, so a check cannot rewrite the
program.
**Why**: a table that cannot say which work is optional cannot answer either of
the two questions that matter — *does this configuration still produce a correct
program* and *what did that pass buy*. And the mistake is asymmetric: a wrongly
`Lower` pass costs a `-O0` that runs more than it must, while a wrongly
`Optimise` pass is a `-O0` that miscompiles, silently. `escape_promote` was the
proof — classified optional, and without it `drop_insertion` emits no destructor
for a heap-resident owned local (ledger §0.0.4).
**✅**: `Transform::tier` — an exhaustive match, each `Lower` verdict naming what
reads the pass's output.
**❌**: adding a transform to `TransformsToggle` without a tier verdict, or
claiming `Optimise` without running the two guards.
**Enforcement**: hard — `check_order`'s two tier rules (no `Optimise` before a
`Verify`; no `Verify`/`Lower` `requires` an `Optimise`) reject a violating table
in every build profile; `axle_sema/tests/transform_independence.rs` holds the
diagnostics half of the claim and `axle_cli`'s `opt_floor_equivalence` the
behaviour half. Both run over the real corpus, and both carry a non-vacuity
assertion so a green result cannot mean "compared nothing". The verdict is also a
refusal: `Transform::is_mandatory` is derived from `tier()`, and the two doors
that accept a "run without X" request — `TransformsToggle::try_disable` for a
typed caller, `axle_matrix` for one holding text — reject a `Lower` name rather
than granting a configuration in which no reading of the HIR is correct.

### The CHANGELOG is part of a release
A version bump in the root `Cargo.toml` (which drives the `v$VERSION` tag and
the release pipeline) lands with a matching [`CHANGELOG.md`](../../CHANGELOG.md)
entry in the same change — a release with no changelog entry is incomplete. The
entry is written for people who *use* the language (Added / Breaking / Changed /
Fixed, in Keep a Changelog form), not for the commit log: internal refactors,
kernel plumbing, CI/test churn, and test counts stay out. The mechanics and the
per-heading contract are in [`CLAUDE.md`](../../CLAUDE.md) §"Releasing".
**Enforcement**: `reviewer`.

---

## 11. Enforcement mechanism

Hard rule (greppable) ⇒ a `tools/watchdogs/check_*.sh`. Soft rule (judgement) ⇒ the
`reviewer` agent. Mapping:

| CONV | Mode | Tool |
|---|---|---|
| CONV-001 | hard | `check_no_hir_walker_in_codegen.sh`, `check_no_hir_visit_in_codegen.sh`, `check_hir_read_is_confined.sh`, `check_no_hir_fact_call_in_codegen.sh` |
| CONV-002 | hard | `check_no_kind_match_outside_dispatcher.sh` |
| CONV-003 | hard (compile) | Rust exhaustiveness + `reviewer` |
| CONV-004 | hard | `check_no_state_mirror_in_emit_state.sh` |
| CONV-005 | hard | `check_no_inline_abi_symbol.sh` |
| CONV-006 | hard | `check_no_inline_ll_label.sh` |
| CONV-007 | hard | `check_no_inline_threshold.sh` |
| CONV-008 | hard | `check_no_format_in_diag.sh`, `check_no_debug_format_in_diag.sh` |
| CONV-009 | hard | `check_no_debug_format_in_diag.sh` |
| CONV-010 | soft | `reviewer` |
| CONV-011 | soft | `reviewer` |
| CONV-012 | hard | `check_static_fn_dispatch.sh` |
| CONV-013 | soft | `reviewer` |
| CONV-014 | soft | `reviewer` |
| CONV-015 | soft | `reviewer` |
| CONV-016 | soft | `reviewer` |
| CONV-017 | hard | `check_file_lengths.sh` (+ `report_large_files.sh` info) |
| CONV-018 | soft | `reviewer` |
| CONV-019 | soft | `reviewer` (+ CONV-017) |
| CONV-020 | soft | `reviewer` |
| CONV-021 | hard | `check_no_unwrap.sh` |
| CONV-022 | hard (empty msg) + soft | `check_no_panic_family.sh` + `reviewer` |
| CONV-023 | hard | `check_no_panic_family.sh` |
| CONV-024 | hard | `check_no_dummy_span.sh` |
| CONV-025 | hard | `check_no_typeid_zero.sh` |
| CONV-026 | hard | `check_no_handwritten_hir_function_literal.sh` |
| CONV-027 | hard (assert) + soft | runtime `assert!` + `reviewer` |
| CONV-028 | hard | `check_no_hir_visit_in_codegen.sh` + exhaustiveness |
| CONV-029 | soft | `reviewer` |
| CONV-030 | soft | `reviewer` |
| CONV-031 | hard (process markers) + soft | `check_no_temporal_marker.sh` + `reviewer` |
| CONV-032 | soft | `reviewer` |
| CONV-033 | soft | `reviewer` |
| CONV-034 | hard | `cargo test --workspace` + `reviewer` |
| CONV-035 | soft | `reviewer` + `coherence` |
| CONV-036 | hard | `axle_doccheck` + `reviewer` + `coherence` |
| CONV-037 | hard | `check_order` tier rules + `transform_independence` + `opt_floor_equivalence` |
| CONV-038 | soft | `reviewer` |

Enforcement not tied to a single CONV: `check_unsupported_in_codegen.sh`
(a ratchet on the `CodegenError::Unsupported` sites — each one is codegen
deciding what CONV-001 gives sema, so a user who wrote the expression gets a
codegen message where a spanned E0xxx belongs. The ratchet turns **both
ways**: above the baseline fails, and *below* it fails too, naming the number
to write. A baseline left above the real count is slack, and slack is room for
a removed site to return with nothing going red — it sat at 13 against 8 for
exactly that reason), `check_layers.sh` (R-01…R-08 layering, see §0/§1 — it also pins the
five edges that would invert the shared fact layer: `axle_hir_facts` sits below
every pass family, so it depends on neither `axle_sema` nor the front end nor
codegen. Those are not cycles, which is why cargo does not refuse them and a
gate must),
`check_layer_declaration.sh` (R-07: every library `lib.rs` declares
`//! Layer: L<0-4>` and a `//! Depends on:` list, **cross-checked against the
manifest's `[dependencies]`**. The cross-check is the rule: the directory tree
encodes the pipeline stage and the layer model encodes dependency depth, and the
two disagree exactly at the L0 kernels — filed under the phase that consumes
them — so `crates/0-base/axle_hir` depending on
`crates/2-sema/axle_sema_kernel` reads as an upward edge and is not one. A
header answers that where the question is asked, and a header nothing verifies
is a comment about a list that changes, which rots on the first edit (CONV-031).
`[dev-dependencies]` are out of scope — a test edge is not a layering edge),
`track_hardcoded_strings.sh` (informational literal tracking, supports §2),
`check_no_hir_stmt_walk_wildcard.sh` (a hand-rolled HIR statement walk
outside an `impl HirVisit*` carries no wildcard arm, so a new
`HirStmtKind` breaks the build instead of being silently skipped — the
exhaustiveness principle of CONV-003/CONV-028 applied to the sema
statement walkers), `check_no_manual_full_hir_walk.sh` (stricter sibling
of the wildcard gate: a statement-kind `match` covering ≥4 loop variants
— the signature of a full statement walk — is rejected even when fully
enumerated, unless it sits inside an `impl HirVisit* / HirStmtRewrite` or
delegates descent to `walk_hir_stmt*`, so the `axle_hir::visitor` descent
skeleton is never re-rolled by hand), `check_no_raw_ptr_outside_unsafe.sh`
(every `… as ptr` cast in the stdlib `.axle` surface is confined to an
`unsafe { … }` block — the early-warning mirror of the sema E0707 gate),
`check_facade_delegates.sh` (a stateless static façade class never
re-declares an `extern "C" fn` its module already exposes as a free fn — it
delegates, so one FFI symbol keeps one Axle-side contract),
`check_single_libc_binding.sh` (every libc/libm symbol has exactly one
`@link_name` binding, under `ffi/`; consumers go through
`use std::ffi::…`), `check_test_module_is_last.sh` (an inline test module is the
last item in its file — `check_file_lengths.sh` measures production as
everything above the first test module, so an item below it is not counted
against the 450-line cap: `instantiate/fuse_entries.rs` shipped a test module
at line 122 with 650 production lines beneath it and measured 121 against a cap
it was ~320 over, green because blind), `check_no_vestigial_handle.sh` (a `handle : i64`
field only lives on a real handle class — one with a constructor or
methods that populate it), `check_every_subject_has_a_producer.sh` (every
`axle_hir::decision::Subject` variant is filed by at least one pass — an axis a
reader can query but nobody answers returns empty forever, and empty is what a
satisfied query also returns; `Subject::TailCall` and `Subject::ParameterAbi`
both shipped with no producer, so "why is my recursion not a loop" answered
nothing while the schedule observer called the pass opportunity-free. The gate
reads the variants out of the enum rather than carrying a list, since a
hand-kept list is the same failure one level up), `check_no_local_id_in_metadata_label.sh` (an LLVM metadata node label is
built from a **name**, never from an id. A `TypeId` is minted in
registration order within one compilation and this metadata outlives one:
the stdlib compiles each `.axle` module to its own bitcode blob, the blobs
are merged, and LLVM unifies TBAA type nodes by name. Spelled
`axle_struct.{TypeId}`, one label named one class in one module and a
different class in another — after the merge the two nodes became one, and
every optimisation above `-O1` was told that two unrelated field accesses
had the same type. The gate is on the *signature*, because that is what
makes the mistake unwritable: a factory taking `&str` cannot be handed an
id. Second rule: the prefix has one producer, so no second place can mint a
label the factory never saw), `check_hash_seed_before_use.sh` (freezes the
hash-seed ordering invariant: `emit_hash_seed_init` stays in `main`'s
prologue and no pre-main static initialiser is emitted, so no `hash_key`
ever hashes against the zero key — the HashDoS guard at the codegen
boundary), `check_windows_cross.sh` (the
platform-bearing crates — `axle_runtime`, `axle_stdlib` — must
`cargo check` for **both** `x86_64-pc-windows-gnu` and
`x86_64-unknown-linux-gnu`: every OS specific lives behind a single
seam (`os_thread`'s two `sys` blocks, `global_alloc`'s aligned pair,
`net/async_io_sys.rs`, `io_poller`'s `add_raw` / `modify_raw` /
`delete_raw` raw-handle trio, …) and an import outside it must fail
the gate, not break the other platform silently. Both directions,
because a Windows-only gate leaves every unix seam uncompiled on a
Windows host — which is how a `pthread_create` handed an `unsafe fn`
where the platform takes a safe one reached a green branch),
`check_release_filed_through_one_door.sh` (the ownership ledger grants a
release only against a backing whose `Origin` somebody stated, and
`drop_insertion::release::file_release` is the door that states it — it joins
the backing, originates, claims, and registers the cleanup the claim earns. A
producer calling `claim` or `originate` on its own does none of that, and can
grant a release on storage this body never obtained: a getter's buffer, freed
by its caller. Two sites are allowlisted with their reason — an `own`
parameter's origin, known before the walk begins and deliberately claimless,
and the field-alias promotion whose release is owed at *another* block's exit.
The other ledger operations are deliberately not gated: `alias`, `repoint`,
`withhold` and `withdraw` state what happened to a *name*, and the sites that
know that are spread by construction, so gating them would be a list of
everywhere — which is not an invariant), `check_pass_is_scheduled.sh` (a sema pass invoked as a statement in
`hir_builder/pipeline/`'s driver rather than as a row of a pass table is
rejected. A row declares its tier, its `requires` / `forbids` edges and its
gate, is timed, and is seen by the decision journal's observer; a statement in
the driver declares nothing, and `Pipeline::try_new` has nothing to validate
about its position — its ordering constraint survives only as prose in the
comment above it. The ten that predate the tables are listed in the gate with a
reason each; the list exists so an eleventh cannot arrive the way they did,
which was silently. The table files themselves are deliberately not scanned:
naming a pass is what a row *is*), `check_memory_writer_invalidates.sh` (codegen caches loads per block, so a
`memset` / `memcpy` / `memmove` must drop what was cached through the memory it
moves. That was a *duty*: nine of the ten writers did not discharge it, and the
one that did discharged it on the line below its own call — where the next
writer would have had to notice and copy it. The invalidation belongs to the
operation, so `ProgramCodegen::{memset,memcpy,memmove}_buffer` emit the write
*and* drop the value caches, and this gate says they are the only way in. The
narrow invalidation is deliberate: a bulk write changes a buffer's contents,
not its SSA identity, so the pointer caches survive. Exempt: `ctx/llvm_helpers.rs`,
where the three facades call the kernel, and comment lines — the idiom lowerers
spell out the `@llvm.memset` they emit in their docs, and a gate that read
those would cry wolf on the files it protects), `check_visibility_decided_once.sh` (one ladder governs every class member, and
`hir_builder::visibility::is_visible_here` is the single function that turns a
rung into a verdict. A second `match` over it is not a style problem: the two
copies answer the same question, and the day one learns a new rung — or reads
`declared_by` where the other reads the receiver — a member is reachable
through one kind of access and refused through the other, with nothing red to
say so. That is the drift the shared resolver removed: the method half used to
answer by *name*, a `__` prefix, while the field half answered by rung. The
signature of a full resolution is a `match` naming the three rungs no partial
reading needs together — `Derived`, `File`, `Crate` — so a projection onto the
coarser rungs the metadata blob records mentions at most two and is not caught.
Two allowlisted paths, each with its reason in the script), `check_l0_purity.sh` (R-09: the L0 kernel crates — `axle_sema_kernel`,
`axle_codegen_kernel` — are language-agnostic mechanism; they depend
only on `axle_common` (+ `inkwell` for the codegen kernel) and reference
no Axle domain type (`HirProgram`, `HirExpr`, `AxleType`, …), so the
pass scheduler / fixpoint engine / IR builder stay reusable and testable
apart from Axle's semantics), `check_no_burst_builder.sh` (every codegen
IR op goes through the kernel's guarded `FnBuilder` via `cg.ir()`; a raw
`cg.mcg.builder` use — a burst binding or an inline `build_*` — bypasses
the terminator / φ / type guards and is rejected, the sole exception
being the `unsafe` GEP builders, which the `#![deny(unsafe_code)]`
kernel confines to one audited `#[allow(unsafe_code)]` module),
`check_no_into_value_panic.sh` (no panicking inkwell
`into_*_value()` / `into_*_type()` downcast in codegen production — the
kernel's fallible `expect_*` value family and `expect_*_type` type family
each surface a typed `IrError::Shape` that `?` propagates via
`From<IrError>` instead of aborting the process; one documented
`Option`-returning exemption in `hir_codegen/ops/mod.rs`),
`check_alloca_in_entry.sh` (every stack allocation is emitted in the
function's entry block — `build_entry_alloca` (`alloc/stack.rs`) →
`FnBuilder::alloca_in_entry`; a raw `.alloca(` elsewhere is a
wrong-block hazard: a body-positioned alloca re-allocates per loop
iteration and overflows the stack, and only entry allocas are promoted
by `mem2reg`), `check_hir_read_is_confined.sh` (every read of `cg.hir`
in `axle_codegen` happens inside `hir_codegen/read/`, the reading
surface that carries one function per stamped fact — the access-level
enforcement of CONV-001. Gating the *access* rather than the *shape* of
a helper is deliberate: a signature gate such as "no `fn(&HirType) ->
bool` in codegen" catches one spelling, while a lowerer that opens
`cg.hir` and branches inline is the same drift with nothing to grep. A
lowerer that cannot reach the HIR cannot re-derive a fact from it.
Exempt: `hir_codegen/ctx/resolve.rs`, the addressing layer `read/` is
built on — `current_fn` / `type_def` answer *which node*, the `read/`
functions answer *what it says*, and a bounds-checked lookup decides
nothing).

This §11 table is the **authoritative** list of watchdogs; `CLAUDE.md`
and `.claude/docs/overview/pipeline.md` reference it rather than
maintaining a divergent subset.

**A gate is tested or it is decoration.** `tools/watchdogs/test_watchdogs.sh` runs each
covered gate against a fixture that must be **rejected** and one that must be
**accepted** (`tools/watchdogs/fixtures/<gate>/`). Adding a gate means adding both;
changing a gate's pattern means re-running the harness, because the fixture is
the only thing that distinguishes "this gate found nothing" from "this gate
looks for nothing". That distinction is not academic:
`check_no_burst_builder.sh` passed for months over 68 violations — its pattern
assumed `cg.mcg.builder.build_*` on one line, and rustfmt splits long chains
across three. A grep gate must be written against the *formatted* shape of what
it forbids, and the fixture is what proves it was.

Shared helpers: `tools/watchdogs/lib/test_boundary.sh` computes the inline
test **regions** for the line-scanning watchdogs — `test_region_lines`
returns one `start end` pair per `#[cfg(test)]`-attributed module **with a
body**, and `filter_production_hits` keeps a hit only when it falls outside
all of them. Regions rather than a single "everything below the first test
module" boundary, because that model under-scans in three ways and each one
hides real production code from every gate at once: a mid-file
`#[cfg(test)] use …;` (a `#[cfg(test)]` is a marker only when it introduces
a module), `#[cfg(test)] mod tests;` — a *sibling-file* declaration in a
module's wiring header, which hid 1832 lines across 34 files
(`relational/cfg.rs` was scanned for 46 of its 334 lines) — and a mid-file
`#[cfg(test)] mod test_override { … }` helper, which hid the 400 production
lines after it and is not fixable in the boundary model at all, because a
test module in the middle of a file is legitimate and production resumes
below it. The region scan tracks raw and plain string literals, so a test
module embedding Axle source does not close at that source's own column-0
brace. `check_test_module_is_last.sh` then keeps the one remaining
boundary reading honest (see §11's list). `tools/watchdogs/lib/scan.sh`
(`scan_production_hits` / `filter_production_hits`) is the fast scanner
those watchdogs ride: one `grep` tree walk per gate, test files
(`tests.rs`, `*_tests.rs`, `src/tests/`) dropped, and the regions
probed lazily only for the files a pattern actually flags.

---

## 12. Appendix — catalogued anti-patterns

| Bad pattern (❌) | Good pattern (✅) | CONV |
|---|---|---|
| `match &x.kind` in a non-dispatcher lowerer | route via the dispatcher / stamp a field in sema | CONV-002 |
| `fn(&HirExpr) -> bool` deriving a fact in codegen | stamp the fact via `hir_analyses::*`, read the field | CONV-001 |
| mirror map (`nonneg_locals`) in `EmitState` | read the field off `HirLocal` via `cg.current_local(id)` | CONV-004 |
| `module.add_function("__axle_x", …)` | imported `axle_common::abi::*` const | CONV-005 |
| `format!("label.{}", n)` at the site | `labels::ll_*` factory | CONV-006 |
| local `const FOO_MAX: u64 = …` | `axle_common::limits::FOO_MAX` | CONV-007 |
| multi-line `format!(...)` at a diagnostic site | `error::msg::*` / `SemanticError::*` factory | CONV-008 |
| `format!("{:?}", ty)` in a message | `pretty::pretty_type(types, ty)` | CONV-009 |
| `&mut self` method whose subject is the node, not the carrier | free function `fn(cg: &mut …, node)` (`cg` is context) | CONV-010/011 |
| `args.insert(0, SelfExpr)` on the static path | dispatcher `HirCallTarget::Function(fid)` with no receiver | CONV-012 |
| 6 orthogonal positionals | carrier first + `XxxPlan` / `XxxSpec` | CONV-013/014 |
| bare positional `bool` | enum / newtype | CONV-015 |
| `id: u32` in a signature | `id: TypeId` / `LocalId` / … newtype | CONV-016 |
| file > 450 production lines | split by language taxonomy | CONV-017/018 |
| `.unwrap()` in production | `?` / `.unwrap_or*` / `.expect("<invariant>")` | CONV-021/022 |
| `unreachable!` / `panic!` / `todo!` in production | propagated `internal_err(msg::…)` | CONV-023 |
| `Span::dummy()` in production | `Span::Source` / `Span::RuntimeSynth` | CONV-024 |
| `TypeId::new(0)` outside seeding | resolve via naming table / metadata | CONV-025 |
| handwritten `HirFunction { may_throw: false, … }` | `..Default::default()` | CONV-026 |
| `// audit B.7` / `// no longer …` / `// in this commit` | timeless description of the current state | CONV-031 |
| `// 11 776 bytes smaller` / `// costs ~15 ms` | the mechanism and its direction; the figure goes in the ledger | CONV-038 |
| out-of-sync area doc | update in the same commit | CONV-035 |

---

## 13. Generic Rust hygiene

These five hold across the workspace but are not Axle-specific and carry no
watchdog — they are judgement calls the `reviewer` agent enforces. (Everything
mechanically gated lives in §1–§12 above.)

### G-1 — Clone with a reason
Clone only when the value must outlive its source, needs an independent
mutation, or must cross a thread boundary. A `.clone()` used to dodge the borrow
checker is a design smell — understand the lifetime instead. A reference is the
default; `clone()` is the exception you can justify.

### G-2 — Explicit lifetimes when several are in play
Lifetime elision is fine for the single-input case. When two references of
different provenance flow through a function or struct, annotate the lifetimes so
the relationship is documented, not inferred by the reader.

### G-3 — Immutable by default
`let`, not `let mut`, unless a mutation is genuinely needed. A `mut` binding
signals "this changes"; using it where it doesn't applies an unwarranted warning
to the reader.

### G-4 — Iterators over imperative loops
Prefer `.iter().filter().map().collect()` to a `for` loop that pushes into a
fresh `mut Vec`, when it reads at least as clearly. Reach for the imperative loop
only when control flow (early break with side effects, fallible steps) makes it
genuinely clearer.

### G-5 — `derive(Debug)` on data types; no `Copy` on large types
Derive `Debug` on data types so they print in diagnostics and tests. Do not
derive `Copy` on a large struct (e.g. an inline `[u8; N]` buffer): an implicit
stack copy at every move is a silent cost.
