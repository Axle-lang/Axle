# CONVENTIONS.md — Axle compiler coding constitution

> Optimised for LLM reading. Every rule carries a stable `CONV-XXX` id.
> A rule exists here only if it is backed **either** by an existing
> `tools/watchdogs/check_*.sh` watchdog **or** by a real pattern found in
> `crates/`. Nothing is invented.

---

## 0. Meta

**Scope.** All of `crates/`, workspace-wide unless noted; the examples are drawn
from `axle_sema` / `axle_codegen`.

**Three references, three roles — do not conflate them:**

| File | Answers | Does not |
|---|---|---|
| `CLAUDE.md` | *How to navigate / build / test the repo* (commands, LLVM prerequisites, where the specs live) | does not describe how to write the code |
| `.claude/rules/CONVENTIONS.md` (this file) | *How to write the code* (style, structure, invariants, anti-drift) | does not perform mechanical checks |
| `tools/watchdogs/check_*.sh` | *Mechanical verification* (CI grep-gates, one invariant per script) | does not carry the prose rationale |

A *hard* rule points to its watchdog, a *soft* one to `reviewer`; the
`Enforcement:` line of each rule **is** the mapping.

**The founding contract**, repeated everywhere: **sema decides, codegen
transcribes.** Every other rule follows from it or protects it.

---

## 1. Pipeline contract — "sema decides, codegen reads"

The pipeline is HIR-first: `AST → HIR (axle_sema) → LLVM IR
(axle_codegen) → binary`. A **shape decision** (does this need a memset? is this
loop unrollable? is this local non-negative?) materialises as a **field stamped
on the HIR** by an `axle_sema_passes::hir_analyses::*` pass. Codegen only **reads** it.

### CONV-001 — Codegen derives no fact from HIR shape

**Rule**: no `axle_codegen` function takes an HIR reference to extract a fact
(`fn(&HirExpr) -> bool/Option/u64/u32/usize/String`); the fact is stamped by a
sema analysis and read off the field.

**Why**: two derivations of one fact diverge silently, and the binary stops
honouring the verified semantics (IR corruption, no diagnostic) — the costliest
drift in a compiler.

**✅**: `crates/3-codegen/axle_codegen_lowering/src/mem/index/gep.rs` reads
`i.idx_signedness` (stamped by `hir_analyses::index_signedness`).

**❌**: `fn loop_has_memset_shape(&HirBlock) -> bool` in codegen — idiom
recognition lives in `hir_analyses` / `hir_passes::array_idioms`.

**Enforcement**: `axle_internal_lint` rules `hir-walker-in-codegen`,
`hir-visit-in-codegen` and `hir-read-outside-reading-surface` ask where a
fact-deriving helper is *declared* (the HIR is reachable only from
`axle_codegen_lowering/src/read/`); `hir-fact-call-in-codegen` asks it at the **call**, its
names derived from `axle_hir`'s own signatures rather than carried as a list. A
gate that cannot decide refuses rather than passing in silence.

### CONV-002 — `match &expr.kind` / `match &stmt.kind` is banned outside declared dispatchers

**Rule**: matching on `HirExprKind` / `HirStmtKind` is allowed only in the
canonical dispatchers and the declared variant-unpackers; anywhere else it is a
shape decision that belongs in sema.

**Why**: a `match &x.kind` buried in a lowerer is an emission decision taken by
codegen — exactly what the contract forbids.

**✅**: `crates/3-codegen/axle_codegen_lowering/src/expr/dispatcher.rs`
`match &expr.kind { … }` — a declared dispatcher: emits no IR, routes each
variant to a focused lowerer.

**❌**: a `match &arg.kind` inside an arbitrary lowerer that picks an emission
shape.

**Enforcement**: `axle_internal_lint`, rule `kind-match-outside-dispatcher` — an
arm naming a `HirExprKind` / `HirStmtKind` variant outside the whitelist, asked
of the matched variants rather than of the scrutinee's spelling. Whitelist:
`expr/dispatcher.rs`,
`stmt/dispatcher.rs`, `assignment/mod.rs`, `concurrency/launch/spawn.rs`,
`loops/range/compare.rs`, `expr/args.rs`, `read/place.rs`.

### CONV-003 — Dispatchers are exhaustive (no premature `_` arm)

**Rule**: the `HirExprKind` / `HirStmtKind` dispatchers carry no wildcard arm;
adding an HIR variant must break codegen compilation until it is handled.

**Why**: a `_ =>` turns an omission from a compile error into a silent runtime
bug; exhaustiveness makes the Rust compiler the guardian.

**✅**: `expr/dispatcher.rs` ends with
`HirExprKind::Error => Err(internal_err(msg::HIR_ERROR_REACHED_CODEGEN))` — every
variant named, no `_`.

**❌**: `match kind { HirExprKind::Call(c) => …, _ => Ok(default) }`.

**Enforcement**: compile-time (Rust exhaustiveness) + `reviewer`.

### CONV-004 — `EmitState` never mirrors a fact already stamped on the HIR

**Rule**: `EmitState` (per-function codegen state) carries no map duplicating a
`HirLocal` / `HirParameter` field (`nonneg_locals`, `heap_buf_sizes`,
`local_slot_classes`, `owned_ffi_string_locals`).

**Why**: a codegen cache that re-stores HIR data reopens the drift channel; the
fact is read off `HirLocal` via `cg.current_local(id)`.

**✅**: `crates/3-codegen/axle_codegen_lowering/src/read/local.rs`
reads `owns_ffi_string` directly off the `HirLocal` through `cg.current_local(id)`.

**❌**: `struct EmitState { nonneg_locals: HashSet<u32>, … }`.

**Enforcement**: `axle_internal_lint`, rule `emit-state-mirror`.

---

## 2. Single source of truth (anti-drift)

A string or threshold shared between two modules exists **once**. Any local
literal / `const` duplicating an SSOT is a drift channel.

### CONV-005 — Runtime ABI symbols → `axle_common::abi`

**Rule**: every FFI symbol name (`__axle_*`) is a `pub const` in
`axle_common::abi::*` (submodules `symbol`, `runtime_symbol`, `stdlib_symbol`,
`fn_name`, …); never an inline literal on the compiler side.

**Why**: a runtime rename must propagate mechanically to codegen; a hard-coded
literal breaks that — the linker fails, or worse, links the wrong symbol.

**✅**: `crates/3-codegen/axle_codegen_lowering/src/abi_resolver.rs` — `AbiResolver` backed
by `axle_common::abi`.

**❌**: `module.add_function("__axle_arena_allocate", …)`.

**Enforcement**: `axle_internal_lint`, rule `inline-symbol-literal`.

### CONV-006 — LLVM labels → `axle_codegen_lowering::labels`

**Rule**: every label / global / intrinsic name handed to inkwell goes through a
`const LL_*` or an `ll_*(…)` factory in `labels/`; no inline
`format!("some.label.{}", …)`.

**Why**: a convention scattered across `format!` calls contradicts itself at the
first refactor; the central table keeps it consistent.

**✅**: `crates/3-codegen/axle_codegen_lowering/src/mem/index/receiver.rs`
`labels::LL_HEAP_PTR_LOAD`.

**❌**: `builder.build_load(ty, p, &format!("field.gep.{}", idx))`.

**Enforcement**: `axle_internal_lint`, rule `inline-symbol-literal` — asked of a
literal in **argument position**, because naming a label locally is the fix the
kernel is given, not the fault.

### CONV-007 — Shared numeric thresholds → `axle_common::limits`

**Rule**: every routing threshold sema and codegen must share (`*_THRESHOLD`,
`*_MAX_BYTES`, `*_MIN_BYTES`, `*_MAX_LEN`, `*_MAX_DEPTH`, …) lives in
`axle_common::limits`; no local copy.

**Why**: a local copy drifts; if sema routes an allocation by
`STACK_ALLOC_BYTES_MAX` and codegen by another value, the binary allocates into
the wrong tier.

**✅**: `axle_common::limits::STACK_ALLOC_BYTES_MAX` honoured by
`hir_analyses::alloc_routing` (sema, which routes) AND `aggregates::array::alloc`
(codegen, which emits the entry-block slot).

**❌**: `const STACK_MAX: u64 = 32768;` redefined in a codegen module.

**Enforcement**: `axle_internal_lint`, rule `inline-threshold` — a `const`
re-declaring a name `axle_common::limits` already holds; the subject list is
*read from* that file, so a threshold added there is covered at once, and a local
`const` initialised from `limits::<the same name>` is that constant widened.

### CONV-008 — Diagnostic messages are centralised

**Rule**: every user-facing message lives in a typed factory —
`axle_codegen_lowering::error::msg::*` on the codegen side, `SemanticError::*` on the sema
side; no multi-line `format!(…)` at the diagnostic site.

**Why**: an inline duplicated message forces chasing every copy on the slightest
wording change.

**✅**: `crates/3-codegen/axle_codegen_lowering/src/error/msg/*.rs` (factories); call
sites: `Err(unsupported(msg::super_base_no_ctor(base_id)))`
(`crates/3-codegen/axle_codegen_lowering/src/expr/super_call.rs`).

**❌**: `Err(CodegenError::Unsupported { feature: format!("…") })` at the site.

**Enforcement**: `axle_internal_lint`, rule `diag-message-inline` — a `format!`
holding prose, reached from a diagnostic construction, plus the
`{:?}`-over-a-type half of CONV-009.

### CONV-009 — No `{:?}` on a type inside a diagnostic

**Rule**: rendering a type for the user goes through
`axle_hir::pretty::pretty_type(types, ty)`; never `format!("{:?}", *_ty)`.

**Why**: `{:?}` exposes the internal representation (`HeapOwned(User(TypeId(3)))`)
instead of the source form (`Point`), making the diagnostic unreadable.

**✅**: `crates/0-base/axle_hir/src/pretty/mod.rs` `pretty_type`.

**❌**: `format!("expected {:?}, found {:?}", expected.ty, found.ty)`.

**Enforcement**: `axle_internal_lint`, rule `diag-message-inline`.

---

## 3. Method vs free function

The choice between `x.action(…)` and `action(x, …)` is a **semantic** decision,
never a blanket rule. The only question that settles it: **who is the subject of
the action?**

- **A method `carrier.action(…)`** when the carrier is the genuine receiver —
  the action is *about it*, it owns the state the operation reads or mutates
  (`module.freeze()`, `cache.insert(…)`).
- **A free function `action(ctx, subject, …)`** when the first parameter is
  *threaded context* and the subject is the value produced or transformed
  (`lower(cg, expr)`: the expr is the subject, `cg` the environment carried
  along).
- **A free function with no carrier** only for a stateless helper with no
  subject value (CONV-012). Everything else that works on a value is a method
  (CONV-041).

Deciding factors, in order: who receives the action, who owns the state it
touches, whether it uses the carrier as plumbing. The carriers are
`ProgramCodegen` / `EmitState` (codegen) and `LowerCtx` / `FunctionCtx` (sema).

### CONV-010 — Method when the carrier is the subject and owns the state touched

**Rule**: write a method `fn …(&mut self)` on a carrier (`ProgramCodegen` /
`LowerCtx` / …) when the action is *about that carrier* — it reads or mutates
the carrier's own coherent state: cache, runtime declarations, LLVM module,
driver, RAII guard, table freezing.

**Why**: a method is a claim of ownership; using one when the carrier is mere
plumbing mislabels the relationship, and *not* using one when the carrier owns
the state scatters its invariants across functions that cannot protect them.

**✅**: `ProgramCodegen::declare_runtime` (mutates `mcg.module`),
`ModuleCg::freeze` / `declare_function` (freeze `functions`), `cache_api::*`,
`abi(&self)`.

**❌**: a method `fn lower_some_node(&mut self, n: &HirX)` whose subject is the
node (see CONV-011).

**Enforcement**: `reviewer`.

### CONV-011 — Free function when the carrier is context and the value is the subject

**Rule**: lower / transform an HIR node with a free function
`fn(cg: &mut <carrier>, node, …)` when `cg` is the threaded codegen environment
and the subject is the node being transformed. Using `cg`'s helpers
(`cg.lower_expr`, `cg.resolve_local`) is *using context*, not the operation
being *about* `cg` — that distinction, not the presence of `&mut cg`, keeps it a
free function.

The codebase keeps two free-function shapes, and no others:

- the lowerer table of a dispatcher (this rule);
- a stateless helper with no subject value (CONV-012).

Anything else that reads or derives something from a value of a type we own is a
method (CONV-041).

**Why**: the subject of `lower(cg, expr)` is the expr, and `cg` is the ambient
environment every lowerer needs; a free function lets the dispatcher read as a
routing table. When the operation becomes about the carrier's own state, CONV-010
applies.

**✅**: `fn lower(cg: &mut ProgramCodegen, expr: &HirExpr) -> Result<…>`
(`expr/dispatcher.rs`), `fn field(cg, …)`, `args::lower_args(cg, …)`.

**❌**: `impl ProgramCodegen { fn lower_arg(&mut self, arg) … }`.

**Enforcement**: `reviewer`.

### CONV-012 — Pure static function for a stateless helper; never a synthetic `self`/`SelfExpr`

**Rule**: a stateless helper is a free `fn` with no carrier; a static function
(an Axle class method with no receiver) never receives a synthetic `self`
prepended to its arguments.

**Why**: prepending a `SelfExpr` on the static path creates one more argument
than the LLVM signature expects → assertion or ABI mismatch.

**✅**: `hir_builder/expr/dispatch/calls/method/static_call.rs` owns the static path —
`static_method_call` / `static_identifier_call` desugar `ClassName::method(args)`,
and the shared tail drops the receiver for a static one instead of prepending it
(`ReceiverSource` is the one axis on which the two dispatch paths differ).

**❌**: `if is_static { args.insert(0, ctx.make_expr(…, HirExprKind::SelfExpr)); }`.

**Enforcement**: `axle_internal_lint`, rule `static-fn-self-arg`.

---

## 4. Signatures, construction and naming

### CONV-013 — Carrier first; ≤3 orthogonal HIR-ref/scalar positionals

**Rule**: when a carrier exists, it is the first argument. Beyond ~3 *orthogonal*
positional HIR refs / scalars, group them.

**Why**: a 6-positional call is unreadable and invites inversion.

**✅**: `super::mem::index(cg, &i.receiver, &i.idx, i.idx_signedness, &expr.ty)`.

**❌**: `fn emit(cg, a, b, c, d, e, f, flag1, flag2)` flattened out.

**Enforcement**: `reviewer`.

### CONV-014 — A `XxxPlan` / `XxxSpec` / `XxxLayout` param-object when a group travels together

**Rule**: when a group of arguments travels together through several calls, OR
there are several scalars of the same type (inversion risk), introduce a named
struct `XxxPlan` / `XxxSpec` / `XxxLayout`.

**Why**: the named group documents the cohesion and removes inversion.

**✅**: `SpawnArgsPlan` (`concurrency/launch/spawn.rs`), `SpawnArgsLayout`,
`TryCatchLayout`, `LinkRequest`.

**❌**: threading 5 spawn-layout fields positionally through `spawn_expr` →
`build_thunk` → `emit`.

**Enforcement**: `reviewer`.

### CONV-015 — No bare positional `bool`; enum / newtype instead

**Rule**: no bare positional `bool` for a semantic flag; use a two-variant enum
or a newtype.

**Why**: `emit(x, true, false)` is undecipherable at the call site;
`emit(x, Inclusive::Yes, Signedness::Unsigned)` reads.

**✅**: `idx_signedness` is a dedicated type (not a `bool`) read by `mem::index`.

**❌**: `range_binary(cg, lo, hi, true, elem)` where `true` means inclusive.

**Enforcement**: `reviewer`.

### CONV-016 — IDs are always newtypes

**Rule**: every identifier (`FunctionId`, `TypeId`, `LocalId`, `MethodId`,
`StringId`, …) is a newtype, never a bare `u32` / `u64` / `String` in
signatures.

**Why**: prevents swapping a `TypeId` for a `LocalId` — a silent bug that
corrupts a GEP / vtable.

An id of the HIR is declared by `id!` (`axle_hir_core/src/ids.rs`). A table is asked
through the door that takes the id (`program.try_function(id)`), a table parallel to
it at `id.index()`, a set or a map is keyed by the id itself, and a message prints
`{id:?}`. The number inside is private: `u32::from(id)` is the one way out, for a
constant of the emitted program, a hash, or a kernel that knows no HIR.

The place of a member in its declaration is typed the same way
(`axle_hir_core/src/positions.rs`): `FieldIndex`, `VariantIndex`, `TraitMethodIndex`,
`TypeParamIndex`. A walk over the members builds it with `FieldIndex::numbered(fields)`,
never by casting the counter of an `enumerate`. The LLVM slot of a field is another
number, and stays a `u32`.

**✅**: `HirExprKind::Local(LocalId)`; `HashSet<FunctionId>`;
`program.try_type_def(id)`.

**❌**: `fn resolve(id: u32)` instead of `fn resolve(id: TypeId)`;
`program.functions.get(u32::from(id) as usize)`; a `HashSet<u32>` of functions.

**Enforcement**: `axle_internal_lint`, rule `bare-id` — a field or a parameter whose
name announces an id or a position of the HIR and whose type is an integer, alone or in
a collection. `reviewer` for the ones a name does not give away.

### CONV-041 — Behaviour has a receiver: a method on the type it works on

**Rule**: a function that reads or derives something from a value of a type is a
method of that type, or of the type that owns the question, written in an `impl`
beside it.

- No free `fn helper(&x)` created at the call site to be applied to a value.
- No `fn names_of(items: &[T])` over a slice: the owner is the declaration, the
  struct or the set that holds the slice.
- A constructor-like `fn of(..)` is an associated function on the type it builds.
- Threaded context is the receiver of the method that uses it (`ExitRetention`),
  not an argument repeated through a free function.
- A free function stays only when no value can be its subject.

**Excluded**: the lowerer table of a dispatcher, `fn lower(cg, node)`, where the
node is the subject and `cg` the ambient context (CONV-011).

**Why**: a free function hides which type owns the knowledge. It is found by
guessing a name, duplicated by the next author who did not find it, and read as a
phrase with no subject. A method is found from the value in hand and cannot be
reinvented one module over.

**✅**: `exit_retention.locals_kept_by(result)`; `decl.generic_param_names()`.

**❌**: a free `fn names_of(params: &[GenericParam])` applied as
`names_of(&decl.generic_params)`; a free `fn retained_by(expr, facts, strings)`
rebuilt in every test module.

**Enforcement**: `axle_internal_lint`, rule `hir-shape-free-fn-in-sema`, for the
free functions of sema that take nothing but HIR nodes: a ceiling per crate that
only goes down. `reviewer` for the rest.

### CONV-042 — Build a struct with a named-field literal, not a positional constructor

**Rule**: a value is constructed by a struct literal whose field names say what
each part is.

- A positional `T::new(a, b, c)`, `T::value(a, b)` or `T::from_parts(..)` that
  only forwards its arguments into fields is a literal with its labels removed.
- A constructor is justified when it enforces an invariant or derives a field, and
  then it takes few arguments of distinct types (CONV-014 for a group that
  travels together).
- When a type must grow a second shape, add a sibling type, or a field absorbed
  through `..Default::default()` on a type that derives `Default` (CONV-026), so
  the existing literals keep compiling untouched; do not replace every literal
  with a constructor.

**Why**: the labels are the documentation. `FrameFieldDrop::value(field_index,
SlotDropKind::String)` hides which argument is the field and which the kind, and
rewrites every call site of a type to absorb one new variant.

**✅**: `FrameFieldDrop { field: field_index, kind: SlotDropKind::String }`.

**❌**: `FrameFieldDrop::value(field_index, SlotDropKind::String)`;
`ExitRetention::new(facts, strings, fresh_arrays)` over three references of
neighbouring types.

**Enforcement**: `reviewer`.

### CONV-043 — A field has a name: no tuple struct read through `.0`

**Rule**: a wrapper names its field, an id included, and is read as `self.params`,
not `self.0`.

- `self.0.iter()`, `(self.0)(e)` and `struct Count(usize)` say nothing at the use
  site.
- An id is built by `TypeId::new(n)` and has no positional field either (CONV-016).

**Why**: a wrapper whose content is read through `.0` forces the reader to open the
definition to learn what it holds; the name costs nothing and is read at every use.

**✅**: `struct ExceptionClasses { classes: HashSet<TypeId> }`
(`hir_passes/memory/exception_message.rs`), read as `self.classes`.

**❌**: `struct ExceptionClasses(HashSet<TypeId>)`, read as `self.0`;
`struct Count(usize)`.

**Enforcement**: `reviewer`.

### CONV-044 — No magic number: a named constant that says what it measures

**Rule**: a numeric literal other than `0`, `1` or a plain index is a named `const`.

- The constant's doc says what it measures: a byte offset, a width, a tag, a count.
- It lives beside the thing it describes: an ABI offset next to the struct, an LLVM
  label in `labels/` (CONV-006), a shared threshold in `axle_common::limits`
  (CONV-007), a wire symbol in `axle_common::abi` (CONV-005).
- Assembly takes its offsets as `const` operands computed with `offset_of!`, never
  as digits inside the string.
- A test names its fixtures too: `const ARGUMENT: u32 = 7;`, not a bare `7`
  repeated across assertions.
- Exempt: bit widths, shift counts, and layout-pinning asserts whose digits are
  the point (`assert!(offset_of!(T, f) == 40)` states the layout the assembly
  relies on).

**Why**: a bare `40` in `[rcx + 40]` is read as a number, not as "the word the
switch moves"; a field reordered or added makes it silently wrong, where a
`const` computed from the struct fails to compile.

**✅**: `ctx_activation_stack = const context_offsets::ACTIVATION_STACK` as an
operand of the switch assembly
(`crates/4-runtime/axle_runtime/src/concurrency/stack/switch/x86_64_win64.rs`),
the constant being `offset_of!(TaskContext, activation_stack)` in `context.rs`.

**❌**: `mov r11, qword ptr [rcx + 40]`.

**Enforcement**: `reviewer`.

---

## 5. Boundaries & module size

### CONV-017 — ≤450 production lines per file

**Rule**: no file exceeds 450 lines of *production* code (excluding inline test
modules). Beyond that: split into focused submodules, or — if the bulk is a data
table with no natural cohesion split — add the path to the watchdog's organic
allowlist with a one-line justification.

**Why**: a focused file stays readable and reviewable; the cap has driven the
major splits.

**✅**: `expr/dispatcher.rs` (~154 lines) — one responsibility, routing.

**❌**: a file padding past the cap with mixed responsibilities.

**Enforcement**: `axle_internal_lint`, rule `file-too-long` (hard cap) +
`tools/watchdogs/report_large_files.sh` (informational); the allowlist lives in
the rule itself, one justified row per path.

### CONV-018 — 1 file = 1 responsibility; folders by language taxonomy

**Rule**: a file carries one responsibility; a folder names a **subject of the
compiled language**, never a Rust type. What the subject's files *do* is the verb
of the phase that owns the crate area, and the verb is not repeated in the
folder name:

| Area | A folder names… | Its files… | Folders |
|---|---|---|---|
| `axle_codegen_lowering/src/` | the construct being lowered | **lower** it | `ops/`, `mem/`, `aggregates/`, `concurrency/`, `loops/`, `exceptions/` |
| `axle_sema_passes/src/hir_passes/` | what the passes **rewrite** | rewrite the HIR in place | `numeric/` (an arithmetic or comparison shape), `nullability/` (a `Nullable<T>` narrowed to `T`), `redundancy/` (work that need not be redone), `memory/`, `loops/`, `dispatch/` |
| `axle_sema_passes/src/hir_analyses/` | the **fact** the passes stamp | **stamp** it on the HIR | `effects/` (what a call does), `bounds/`, `length/`, `layout/`, `abi/` |
| `axle_hir/` | the part of the program model it **carries** | define and carry it | `expr/`, `program/`, `pretty/` |

A new pass picks the folder by asking *what does it rewrite* (`hir_passes/`) or
*which fact does it stamp* (`hir_analyses/`), not what its Rust type is called.
A module no folder can hold stays beside `mod.rs` (`hir_analyses/schedule.rs`,
`hir_passes/config.rs`), and in `hir_analyses/` a module with no schedule row
is a mechanism the rows share (`shared/`), not a pass.

**Why**: you look for "where is index lowering" → `mem/index/`, "which pass
narrows a nullable" → `nullability/`, "who stamps `may_throw`" → `effects/`; not
"where are the `impl`s of `Foo`". One grammar per area means a reviewer places a
new file by reading, instead of deciding the placement again.

**Module layout**: `foo/mod.rs` is the rule. The sibling form `foo.rs` + `foo/`
exists once (`crates/3-codegen/axle_link/src/linker.rs`); a second needs a page that records why.
Every module a folder holds is re-exported by its parent, so a folder is
organisation and not a path (`hir_analyses::may_throw` reaches
`effects/may_throw.rs`).

**✅**: `hir_passes/numeric/` (rewrites an arithmetic shape);
`hir_analyses/effects/` (stamps what a call does);
`axle_codegen_lowering/src/{ops,mem,loops,exceptions}/` (lower a construct).

**❌**: a `structs/` folder grouping all the Rust `struct`s of codegen; a
`hir_analyses/visitors/` folder grouping passes by the trait they implement.

**Enforcement**: `reviewer`, from the `//!` of `hir_passes/mod.rs` and
`hir_analyses/mod.rs`, which list the folders and what each holds. The one
mechanical part is the size of each file (CONV-017); the grouping itself is not
gated.

### CONV-019 — `mod.rs` = wiring + re-exports

**Rule**: a `mod.rs` declares submodules and re-exports the public surface; it
carries no heavy logic.

**Why**: separates the wiring plan from the content and keeps a folder's entry
point readable.

**✅**: `axle_codegen_lowering/src/optimization/intrinsics/mod.rs` and its sibling
`axle_codegen_lowering/src/optimization/metadata/mod.rs` — declarations and re-exports only.

**❌**: a 300-line `mod.rs` mixing module declarations and lowering.

**Enforcement**: `reviewer` (size via CONV-017).

---

## 6. Errors

### CONV-020 — `Result<_, Vec<PhaseError>>` per phase; no god-type

**Rule**: each phase returns its errors as data in its own typed enum
(`SemanticError`, `CodegenError`, `ParseError`, …). No single `CompileError`, no
`Box<dyn Error>` in a public API.

**Why**: the caller must be able to handle each variant; a vague type makes the
error uninterpretable.

**✅**: `analyze_with_opts(…) -> Result<HirProgram, Vec<SemanticError>>`.

**❌**: `fn analyze(p) -> Result<HirProgram, Box<dyn Error>>`.

**Enforcement**: `reviewer`.

### CONV-021 — Zero `.unwrap()` in production

**Rule**: no `.unwrap()` outside `#[cfg(test)]` / `tests/`. Replace with `?`,
`.unwrap_or*`, or `.expect("<invariant>")`.

**Why**: `.unwrap()` is an undocumented panic; every other helper returns its
errors as data.

**✅**: `axle_codegen_lowering/src/expr/rtti.rs` `result.unwrap_or_else(|| cg.const_bool(false))`.

**❌**: `let g = self.hir.globals.get(id).unwrap();`.

**Enforcement**: `axle_internal_lint`, rule `no-unwrap` — a method call named
`unwrap` taking no arguments, outside every `#[cfg(test)]` item, asked of the
syntax tree.

### CONV-022 — `.expect("…")` tolerated ONLY when the message IS the invariant

**Rule**: `.expect(msg)` is allowed only if `msg` states the invariant that makes
the panic unreachable. No vague message.

**Why**: the message documents why the case cannot happen; a hollow message
(`"should work"`) is no better than `unwrap`.

**✅**: `hir_passes/memory/drop_insertion/walk/walker_ops.rs`
`.expect("a call with a live owned binding must be stamped")` — the message names
the stamp that makes the `None` unreachable.

**❌**: `.expect("ok")`.

**Enforcement**: `axle_internal_lint`, rule `no-panic-family` (flags an empty
`.expect("")`); message quality is reviewed by `reviewer`.

### CONV-023 — Zero `panic!` / `unreachable!` / `todo!` / `unimplemented!` in production

**Rule**: none of these macros in production code. An "impossible" case is
modelled as a propagated typed internal error (`internal_err(msg::…)` /
`SemanticError::*`), or as `.expect("<invariant>")` when genuinely unreachable.
`assert!` / `debug_assert!` sit outside the family, and a panic-family macro
inside a **`const` initialiser** is a build failure, not a crash.

**Why**: a panic macro is a crash with no user diagnostic, and its unwind can
cross the FFI boundary; every helper returns `Result` / `Option`.

**✅**: `expr/dispatcher.rs` `Err(internal_err(msg::HIR_ERROR_REACHED_CODEGEN))`.

**❌**: `unreachable!("float_bits: …")` in a lowering helper.

**Enforcement**: `axle_internal_lint`, rule `no-panic-family`.

### CONV-024 — Real `Span`, never `Span::dummy()` in production

**Rule**: every diagnostic carries a real typed `Span` (`Span::Source(…)` for
source bytes, `Span::RuntimeSynth { function }` for a synthesised node);
`Span::dummy()` is reserved for tests.

**Why**: a dummy span points the ariadne diagnostic at the wrong place.

**✅**: synthesised codegen nodes → `Span::RuntimeSynth { … }`.

**❌**: `SemanticError::… { span: Span::dummy(), … }` in production.

**Enforcement**: `axle_internal_lint`, rule `no-dummy-span`.

---

## 7. HIR / codegen invariants

### CONV-025 — No `TypeId::new(0)` outside seeding

**Rule**: `TypeId(0)` is the "unresolved" sentinel: ids are minted in
registration order by `HirProgram::push_type`
(`crates/0-base/axle_hir/src/program/mod.rs`), so index 0 belongs to the first
type sema pre-registers (`hir_builder::pre_passes::preregister_ids`). No production
sema/codegen code constructs `TypeId::new(0)`.

**Why**: a fabricated `TypeId(0)` aliases whichever type owns slot 0; feeding it
to codegen silently corrupts GEP / vtable / alignment.

**✅**: sema resolves the type via the naming table / stdlib metadata before
constructing the `TypeId`.

**❌**: `let placeholder = TypeId::new(0);` in a sema lowering.

**Enforcement**: `axle_internal_lint`, rule `no-typeid-zero`.

### CONV-026 — `HirFunction` via `..Default::default()` for analysis-phase fields

**Rule**: a `HirFunction { … }` literal never explicitly sets the fields
populated by analysis passes (`uses_arena`, `ctor_inits_all`,
`effective_return_type`, `inline_hint`, `fp_mode`, `link_symbol: None`); it
absorbs their default via `..Default::default()`.

**Why**: writing them by hand creates debt: a new analysis field forces updating
N sites instead of one.

**✅**: `HirFunction { id, name, kind, params, return_type, body, …, ..Default::default() }`.

**❌**: `HirFunction { …, uses_arena: false, ctor_inits_all: false, … }`.

**Enforcement**: `axle_internal_lint`, rule `handwritten-hir-function` — asked of
the **assigned value**, because restating a default is the debt and stating a
real fact is not.

### CONV-027 — Function / id table is "write-once", frozen between passes

**Rule**: a table addressed by a `FunctionId` / a `TypeId` is written in one
pass and frozen (`freeze`) before the reading pass. Two mechanisms hold the two
halves: the **name → id maps** (`IdTable`, `ModuleCg`) refuse any post-freeze
write with an `assert!` that fires in release too; the **id-indexed vectors**
(`HirProgram::{functions, types, globals}`) are *append-only*, never frozen:
`push_*` mints the id from the table length, so an append (`synth_destructors`,
`machine_lowering`) moves no id already handed out. What it forbids is the write
bypassing the door: a direct `.push` on the `pub` field.

**Why**: a late push that shifts an index already observed is silent IR
corruption.

**✅**: `ModuleCg::freeze` + `declare_function` with `assert!(!self.frozen, …)`;
`ctx.program.push_function(f)` after the freeze.

**❌**: `self.mcg.functions.push(f)` during pass 3;
`ctx.program.functions.push(f)` anywhere outside `axle_hir`.

**Enforcement**: runtime `assert!` on the maps +
`check_program_tables_pushed_through_one_door.sh` on the vectors + `reviewer`.

### CONV-028 — `HirVisit` / `HirVisitMut` exhaustive; never in codegen

**Rule**: every HIR walker goes through `HirVisit` / `HirVisitMut` (exhaustive:
adding a field breaks the walkers, intentionally). `axle_codegen` neither imports
nor implements these traits.

**Why**: exhaustiveness forces every consumer to update when the HIR changes;
codegen walking the HIR re-derives what sema should have stamped (CONV-001).

**✅**: escape collector, termination walker, ownership walker in sema ride
`HirVisit`.

**❌**: `impl HirVisit for SomeCodegenPass` in `axle_codegen`.

**Enforcement**: `axle_internal_lint`, rule `hir-visit-in-codegen` +
compile-time exhaustiveness.

### CONV-040 — A fact a pass stamps is written through a named setter

**Rule**: a field a pass writes to conclude a fact is written through
`set_<fact>` and nowhere else. No module assigns the bare field. Reading stays
bare: a read is not the drift, and a read door over a `pub` field guards
nothing.

**Why**: a field assigned from anywhere acquires as many writers as there are
sites that believe they know it, and two of them diverge with no diagnostic —
the drift CONV-001 forbids for readers, one level down. A named setter makes
the writer a thing you can name: `git grep set_uses_arena` states exactly who
concludes the fact, and the write lands at one point where the invariant it
rests on can be held.

**On visibility**: the field stays `pub`, not by preference but because Rust
leaves no choice. There is no `readonly` attribute, and the two real barriers
both fail here: a **private** field breaks the `..Default::default()`
construction CONV-026 mandates — functional update demands every field visible
at the literal's site — and `pub(crate)` would hide the field from the sema
crate that reads it. So the writer is pinned by the confinement rule, the
mechanism §11 gives to a property of code.

**✅**: `HirFunction::uses_arena` written by `f.set_uses_arena(v)`, called from
`hir_analyses::arena_usage` alone.

**❌**: `f.uses_arena = true;` inside a pass.

**Enforcement**: `axle_internal_lint`, rule `fact-write-outside-setter` — a
bare assignment to a fact a `set_<fact>` declares, on a node a sema or `axle_hir`
module holds outside the declaring folder. The subject is derived from the
setters themselves, so a fact joins the rule the day its setter is written. The
expression payloads `HirIndexExpr` and `HirLValue` are covered through the
patterns that reach them: `i.check = …` on the `i` an `HirExprKind::Index(i)`
binds, and `*check = …` on the `check` an `HirLValue::Index { check, .. }`
binds (a setter `set_index_check` on the enum declares the `Index` variant's
`check`). `reviewer` carries the fields no setter names yet.

---

## 8. Comments

### CONV-029 — INTENT and WHY, never the WHAT — and no longer than the WHY

**Rule**: a comment carries the **why**, the **how** (the mechanism, the
invariant it rests on, which way "conservative" runs) and its **references** —
the page, the rule, the call site that settles it. Cut what the reader already
has: a sentence paraphrasing the name or restating the signature, and the same
reason restated on each member of a family (it belongs on the module `//!`,
once).
**Placement is half the rule.** A rationale belongs on the *item*, not wedged
into a body where the reader steps over it; inside a body a comment is one or two
lines, and more means the block wants a name — extract it, and the paragraph
becomes the new function's doc. A reason too long for a comment **is** a page
under `docs/internal/` (CONV-035).

**Why**: the WHAT is in the code; the HOW and the WHY are the non-recoverable
part. Every other rule pushes volume up (CONV-030); this one says where it must
not come from.

**✅**: `program_codegen.rs` documents *why* the `functions` table is frozen
(index shift = corruption).

**❌**: `// increment the counter`; `/// Load the config file.`; a family's
rationale restated on each member.

**Enforcement**: `reviewer`.

### CONV-030 — Module `//!` = pipeline role + entry/exit invariants; concrete `// SAFETY:`; doc on `pub` surface

**Rule**: every module carries a `//!` situating its role in the pipeline and
stating its entry/exit invariants; every `unsafe` block carries a concrete
`// SAFETY:`; every `pub` item carries a doc comment.

**Why**: the `//!` is the first thing a reader sees; a hollow
`// SAFETY:` invalidates the guarantee; an undocumented `pub` is an unwritten
contract.

**✅**: `expr/dispatcher.rs`
`//! HIR expression dispatcher — pure match … router. … emits no IR.`.

**❌**: a lowering module with no `//!`, an `unsafe { … }` with no `// SAFETY:`.

**Enforcement**: `reviewer`.

### CONV-031 — Absolute ban on any temporal or process marker

**Rule**: no comment contains a temporal/process marker: no "audit B.7", "S4-9",
"vague 6", "in this commit", "a future PR will", "for now", "recently",
"TODO/FIXME/XXX/WIP", nor a "no longer / used to / previously" narration of how
the code evolved. The comment describes the **current state as definitive and
timeless**.
Nor does it **point at the process**: a `.claude/…` path, a `CLAUDE.md` rule, a
`§N` section. The reason belongs in the comment in its own words; where the work
is tracked belongs in the commit message, which is where a pointer can be
closed. A pointer rots silently — nothing goes red, and a reader follows it to a
file that no longer says it.

**Why**: these markers rot — the audit is gone in three months, "no longer X"
only makes sense to someone who knew the before.

**✅**: "The element type comes from `expr.ty`'s `Range(elem)` payload set by
sema."

**❌**: "codegen no longer re-derives X", "previously open-coded in codegen", a
comment citing its own ledger entry.

**Enforcement**: `axle_internal_lint`, rules `temporal-marker` (dated markers)
and `process-document-pointer` (the pointer half) + `reviewer` (historical
narration, which collides with present-tense English when grepped).

### CONV-039 — A name says what the thing does, in the reader's vocabulary

**Rule**: name a type, a variant or a function for what it means in the language
being compiled — not for a dependency's spelling of it, and not with an
abbreviation the reader has to expand. A name that speaks earns its lines by
removing a comment; an opaque one costs a comment on every use.

**Why**: the reader knows the language — `FloatCmp::Ne` is `!=`, while
`UnorderedNe` is LLVM's word for the same thing and sends them to a manual to
learn that a NaN answers true. A contraction runs the other way: it buys nothing
at a call site and costs a lookup at every reading. The corollary: a comment is
for what a name cannot carry (CONV-029).

**✅**: `Signedness::Signed`, `entry_slot`, `with_narrowed_guard`.

**❌**: a variant named for LLVM's token rather than the operator it lowers, a
per-door enum for a thing that is a signedness, `mk_fn` / `TgtSpc`, a `///`
restating the name below it.

**Enforcement**: `reviewer`.

### CONV-038 — No measured figure in a comment

**Rule**: a comment carries **no number that came from running something**: byte
counts, timings, symbol or instruction tallies, benchmark allocation counts.
State the **mechanism and its direction** instead — *what* is paid and *why*,
never *how much it measured here*. A magnitude from the design — a named
threshold, a buffer size, an ABI offset — is not a measurement: the test is
provenance, not the presence of a digit.

**Why**: such a figure is true for one machine, one toolchain, one commit, one
input; it is stale the day after and the reader cannot tell — worse than absent,
because a wrong number is read with confidence, and nothing goes red. Its home is
the ledger entry and the commit message.

**✅**: "code unreachable at runtime is still linked; only deciding at codegen
lets the linker drop the chain."

**✅**: `const MAX_READ_BYTES: usize = 65536;` — a design bound, named.

**❌**: "the chain weighed 11 776 bytes in every binary", "measured: 200 000
calls retained ~6 MB".

**Enforcement**: `reviewer`. Not greppable: a digit beside a unit is legitimate
in a threshold, a layout and an error message, so a mechanical gate would flag
mostly correct code.

---

## 9. Tests

### CONV-032 — Naming `test_<unit>_<scenario>_<expected>`

**Rule**: a test is named `test_<unit>_<scenario>_<expected_result>`.

**Why**: the name alone says what breaks when it goes red.

**✅**: `test_parse_function_declaration_*`, `test_lower_index_unsigned_*`.

**❌**: `test1`, `it_works`.

**Enforcement**: `reviewer`.

### CONV-033 — Happy path + error case; `unwrap` tolerated in tests

**Rule**: each tested unit covers the nominal path AND at least one error case;
`.unwrap()` / `.expect()` are tolerated *only* in tests.

**Why**: a test that covers only success lets diagnostic regressions through; in
a test a panic IS the assertion.

**✅**: `crates/2-sema/axle_sema/tests/pipeline/error_cases.rs` covers the E0xxx.

**❌**: a test module with no `is_err()` case.

**Enforcement**: `reviewer`.

### CONV-034 — Samples are the ground truth

**Rule**: `tests/samples/{compile_pass,compile_fail,pending_features}` and
`crates/2-sema/axle_sema/tests/invariants.rs` are authoritative on what compiles
/ fails; every change must preserve them.

**Why**: these are the end-to-end contracts, and the cross-pass invariants suite
locks the pass ordering.

**✅**: `control_flow/try_catch_basic.axle` + `control_flow/try_catch_caught.axle` +
`try_catch_function_throw.axle` must stay green.

**❌**: a refactor flipping a `compile_fail` or reddening an invariant with no
justification.

**Enforcement**: `cargo test --workspace` + `reviewer`.

---

## 10. `docs/internal/` knowledge base

`docs/internal/` is **the** source of truth for how this compiler works: read
before the code, true at the end of every change. The `.rs` says what happens;
the page says what was decided and why. `docs/` is its user-facing counterpart,
updated by the same duty.

### CONV-035 — The docs are read first and updated in the SAME commit

**Rule**: three obligations, one duty — **read first** (the area's `README.md`,
then the targeted sub-page, before touching the area; a page contradicting the
code is a bug in one of them), **update with the behaviour** in the same commit
(the page is timeless, CONV-031), and **update the public tree too** for a change
visible from the language (syntax, stdlib surface, CLI flags, a diagnostic a user
reads), `docs/` and the CHANGELOG carrying it. The three are developed in
[`docs/internal/overview/doc-integrity.md`](/docs/internal/overview/doc-integrity.md);
the ledger runs the other way: fixing what it lists **deletes** the entry.

**Why**: a doc that lies is worse than an absent one — an absent page sends the
reader to the source, a lying page to a wrong conclusion held with confidence.

**✅**: `sema/analyses/lowering-stamps.md` describes the fields actually stamped.

**❌**: an HIR field added without the area doc; a stdlib rename leaving `docs/`
naming the old symbol; a page describing a removed codegen path.

**Enforcement**: `reviewer` + `coherence`.

### CONV-036 — Area search must yield the truth

**Rule**: the area-indexed docs (`memory:` → memory model, `sema:` → passes, …)
must be complete and accurate so search returns the truth; file references point
to existing targets.

**Why**: an agent reading `memory/` must find the complete memory model, not a
partial one; a broken reference sends it nowhere.

**✅**: `docs/internal/overview/{pipeline,crate-layout}.md` describe the real
pipeline + R-01…R-09.

**❌**: a reference to a file that does not exist at the cited path.

**Enforcement**: hard — `axle_doccheck` (`crates/7-dev/axle_doccheck/`), run on
every `cargo test --workspace` and in CI, checks the roots and closed sets
`docs/internal/overview/doc-integrity.md` defines; exceptions live in
`tools/doccheck.toml`, and an entry that silences nothing fails the run. Plus
`reviewer` + `coherence` for what no gate decides — whether the page is
*complete*.

### CONV-037 — A pass declares its tier; "optional" is a claim two guards hold

**Rule**: every row of a sema pass table declares a
[`PassTier`](/crates/2-sema/axle_sema_kernel/src/pass/order.rs) — `Verify`,
`Lower` or `Optimise`. `Optimise` means the pass can be left out with **no change
to any diagnostic or to observable behaviour**; `Lower` is the answer whenever
something mandatory reads what the pass produced; a `Verify` row is built from
`VerifyPass`, whose body takes `&HirProgram` and so cannot rewrite the program.

**Why**: the mistake is asymmetric — a wrongly `Lower` pass runs more than it
must, a wrongly `Optimise` pass miscompiles silently (`escape_promote` was the
proof: classified optional, and without it `drop_insertion` emits no destructor
for a heap-resident owned local).

**✅**: `Transform::tier` — each `Lower` verdict names what reads the pass's
output.

**❌**: a transform in `TransformsToggle` with no tier verdict, or `Optimise`
claimed without running the two guards.

**Enforcement**: hard — `check_order`'s two tier rules (no `Optimise` before a
`Verify`; no `Verify`/`Lower` `requires` an `Optimise`) reject a violating table
in every profile; `axle_sema/tests/transform_independence.rs` and `axle_cli`'s
`opt_floor_equivalence` hold the two halves over the real corpus, each with a
non-vacuity assertion. Both doors accepting a "run without X"
(`TransformsToggle::try_disable`, `axle_matrix`) reject a `Lower` name.

### The CHANGELOG is part of a release
A version bump in the root `Cargo.toml` (driving the `v$VERSION` tag and the
release pipeline) lands with a matching [`CHANGELOG.md`](/CHANGELOG.md)
entry **and the version badge in [`README.md`](/README.md)** in the same
change — nothing derives that badge from the manifest. The entry is written for
people who *use* the language; the per-heading contract is in
[`CLAUDE.md`](/CLAUDE.md) §"The ledger and the CHANGELOG".

The heading carries the release name, `## [X.Y.Z] - DATE — Name`, and the
first line of the tag message repeats it as `vX.Y.Z — Name`; the rule is in
[`releases.md`](/docs/internal/overview/releases.md).

**Enforcement**: `tools/scripts/check-release-tag.sh` for the name in the heading
(run by the release workflow before the tag exists); `reviewer` for the rest.

---

## 11. Enforcement mechanism

A hard rule is mechanical, in one of two mechanisms: a property of **code** — a
call, a `match`, a walker — is a pass in `axle_internal_lint`, which parses each
source once and asks the syntax tree; a property of **text or of the tree around
the code** — a comment's wording, a build line, a file's length, a manifest —
stays a `tools/watchdogs/check_*.sh`, because a text scanner is written against
one spelling of a shape and rustfmt produces another. Soft rule ⇒ `reviewer`.

**Which tool holds which rule is the `Enforcement:` line each rule above already
carries**, kept beside the rule so the two cannot drift. A rule is *hard
(compile)* when the Rust compiler is the gate (exhaustiveness, a trait bound) and
*hard* when a mechanism names it. The gates not tied to a single CONV are
[`docs/internal/overview/watchdogs.md`](/docs/internal/overview/watchdogs.md), one row
each with the harness proving a gate still looks for something.

---

## 12. Generic Rust hygiene

Seven workspace-wide hygiene rules, not Axle-specific and carrying no watchdog:
judgement calls the `reviewer` agent enforces. (Everything mechanically gated is
in §1–§11 above.)

### G-1 — Clone with a reason
Clone only when the value must outlive its source, needs an independent
mutation, or must cross a thread boundary. A `.clone()` used to dodge the borrow
checker is a design smell — understand the lifetime instead. A reference is the
default; `clone()` is the exception you can justify.

### G-2 — Explicit lifetimes when several are in play
Lifetime elision is fine for the single-input case. When two references of
different provenance flow through a function or struct, annotate the lifetimes
so the relationship is documented, not inferred by the reader.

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

### G-6 — Imports in groups: `std`, third-party, vocabulary, sema, back end, local
A file's `use` block reads as groups separated by a blank line:

1. `std` / `core` / `alloc`;
2. the **third-party** crates — `inkwell`, `syn`, `tempfile`, …;
3. the **vocabulary** crates — what the file is *about*, in two groups, the
   lower layer first: L0 `axle_common`, `axle_diagnostics`, `axle_interval`,
   `axle_hir_core`; then L1 `axle_ast`, `axle_hir`, `axle_hir_exports`. A core
   crate is read before the tree built on it, and a blank line between the two
   keeps rustfmt from sorting `axle_hir` back above `axle_hir_core`;
4. the **sema** crates — every `axle_sema*`: the kernel, the facts, the decision
   journal, the lowering, the passes;
5. the **back-end** crates — every `axle_codegen*` and `axle_link`;
6. `self` / `super` / `crate`.

A phase crate never sorts into the vocabulary group: the vocabulary a file
reasons *in* is not the phase it works *through*, and `axle_codegen_lowering`
between `axle_common` and `axle_hir` hides which is which. `inkwell` earns its
own line for the same reason: it is the dependency a back end is weaned off, so
a file under `axle_codegen` naming it does not compile. rustfmt sorts inside
each group, and sorted flat the question a reader has, *is this name ours or a
dependency's*, loses its answer.

One `use` per module, one module per `use`: `use k::machine;` beside
`use k::machine::{Machine};` is the same line twice where
`use k::machine::{self, Machine};` is one, and distinct modules stay on distinct
lines, not nested into one tree.

### G-7 — A path stops where the name starts speaking
The `use` carries the addressing; the call site keeps the part that says *what
the thing is*. Read the segments right to left and cut at the first one that
means something to a reader of this compiler:

| the path names | the call site keeps | example |
|---|---|---|
| a type or a trait | the bare name | `TypeId::new(1)`, `IntType` |
| an associated fn or a variant | its owner | `HirTypeDef::Class`, `Signedness::Signed` |
| a free fn or a const | its **module** | `mem::take`, `limits::ARRAY_CAP_OFFSET` |

The third row looks inconsistent and is not: a module is what tells `mem::take`
from `fs::write`. Two cases override the table, both *precision where the name
alone would mislead*: a leaf several crates define keeps the separating segment
(three `Span` types live here, so `axle_diagnostics::Span` and `axle_ast::Span`
stay spelled), and a module whose own name repeats the item's does not earn the
qualifier twice (`pretty::pretty_type`, the enclosing method being *also*
`pretty_type`). A module calling its own function calls it by name.

**Why**: the level is the only thing in the line answering "where does this come
from" — too much and the reader steps over addressing, too little and they must
go and look.

**Enforcement**: `reviewer`.
