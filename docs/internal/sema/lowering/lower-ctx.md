# `LowerCtx` — sema state design

**What.** The state `LowerCtx` carries during the AST → HIR walk.

**Why.** Each cluster of state has one write window, so a reader can tell a fact
that is still moving from one that is settled.

**How to read it.** Start with the cluster table, then open the section of the
cluster you are changing. The snapshot, minting and scope sections are the doors
every lowering site uses.

`LowerCtx` (`hir_builder/ctx/lower_ctx.rs`) is `pub(crate)`, so it never leaves
`axle_sema_lowering`. Sema's external surface is `analyze_with_opts` /
`AnalyzeOptions`.

Each cluster lives in its own module under `hir_builder/ctx/`, and that module
also carries the `impl LowerCtx` block that reaches it. The rules a piece of
state obeys sit beside the state.

## In the code

| Question | File (under `crates/2-sema/axle_sema_lowering/src/`) | Entry point |
|---|---|---|
| The context itself | `hir_builder/ctx/lower_ctx.rs` | `LowerCtx` |
| Per-function state and its snapshot | `hir_builder/ctx/snapshot.rs` | `begin_function`, `LowerFnCtx` |
| Balanced scopes | `hir_builder/ctx/scope_doors.rs` | `with_scope`, `with_narrowed_guard` |
| The run and the freeze | `lowering/mod.rs` | `Lowering::run` |

| cluster | field | module | write window |
|---|---|---|---|
| the caller's request | `opts: LoweringOptions` | `ctx/options.rs` | once, at construction |
| what the run has built | `program`, `errors`, `naming`, `stdlib_meta`, `node_ids` | `ctx/lower_ctx.rs` | monotone growth, whole run |
| per function | `fn_ctx: FunctionCtx` | `ctx/function_ctx.rs` | one function, reset by `begin_function` |
| monomorphisation | `generics: GenericsCtx` | `ctx/generics.rs` | `stdlib_class::instantiate` only |
| class-synthesis re-entry | `synthesis_guards: SynthesisGuards` | `ctx/synthesis_guards.rs` | while a `synthesize` call is on the stack |
| per crate | `crate_ctx: CrateCtx` | `ctx/crate_ctx.rs` | once per crate: `enter_crate` installs the crate and its aliases, `record_exports` fills the export table |
| per declaration | `current_module: ModuleKey` | `ctx/lower_ctx.rs` | once per top-level declaration, by the walk |
| value gestures | `value_gestures: ValueGestureFns` | `ctx/lower_ctx.rs` | grows while bodies lower; owed copy bodies settled after each crate's bodies ([`value-gestures.md`](value-gestures.md)) |

The doors onto each cluster live with it: `ctx/scope_doors.rs` (the balanced
scope / guard / `unsafe` helpers), `ctx/diagnostics.rs` (the error sink and
user-facing type rendering), `ctx/snapshot.rs` (per-function save / restore),
`ctx/crate_ctx.rs` (the crate and cross-crate resolution doors),
`ctx/callable.rs` (callable-name resolution).

## The caller's request (`opts: LoweringOptions`)

The part of the caller's request lowering reads: whose source this is, under
which module, for which target and which SIMD capabilities. The entry point
builds it **as one struct literal** (`AnalyzeOptions::lowering_options`, in
`crates/2-sema/axle_sema/src/api.rs`) and hands it to `Lowering`.

Nothing in lowering writes a knob back, so every reader sees what the caller
asked for. What the caller asks of the pass tables travels separately, as the
passes' `RunRequest`: lowering cannot read it.

Grouping them is the point. There are two entry points (single-crate and
workspace), and a knob copied field by field at each is a knob that can be
missed on one of them and silently take its default there. A field added to
`LoweringOptions` is a compile error until that literal answers for it.

| Field | Role |
|---|---|
| `is_stdlib_module: bool` | relaxations for stdlib `.axle` source, the annotation vocabulary among them (`LoweringOptions::annotations` derives it rather than storing a copy, so the two cannot disagree). Not the predicate for the *isolation* ones, see below |
| `module_path: Option<String>` | the module this source declares its types under; stamped onto each into `HirProgram::type_modules` so a name written into LLVM metadata survives the stdlib's per-module bitcode merge |
| `simd_capabilities: SimdCapabilities` | SIMD features of the emitted code for `@vectorize` validation; the baseline by default |
| `target_facts: TargetFacts` | what this build compiles for; the same value `@target(…)` filtered declarations with |

The knobs only the pass tables read are fields of `RunRequest`
(`axle_sema_passes/src/pipeline/program_run.rs`), which the driver builds in
`AnalyzeOptions::run_request`. Lowering cannot read them.

| `RunRequest` field | Role |
|---|---|
| `trivial_inlining: TrivialInlining` | gate for the post-check `inline_trivial` transform |
| `disabled_transforms: Vec<Transform>` | transforms to run without, for pass attribution |
| `optional_passes: OptionalPasses` | whether the optional passes run at all; `Floor` is the `-O0` floor |
| `entry_point: EntryPoint` | gate for `E0001` (main-present check): `Required` for the CLI, `Optional` for the LSP |

## Per-program state (on `LowerCtx` directly)

Survives the whole sema run.

| Field | Role |
|---|---|
| `program: HirProgram` | the HIR being built |
| `errors: Vec<SemanticError>` | accumulated diagnostics |
| `naming: NamingCache` | grouped ids + signatures; `naming.ids.freeze()` runs after the body-lowering pass (which may still register nested-function names) and before the blocking checks / analyses |
| `stdlib_meta: Arc<StdlibMetadata>` | empty by `new()`; populated via `with_stdlib_metadata(meta)` (production) or injected by tests |
| `node_ids: NodeIdAllocator` | the `HirNodeId` minter, exposed through the `axle_hir::build::NodeBuilder` impl — the same allocator type the post-lowering passes use, so both halves of sema share one fresh-id mechanism |
| `type_param_scope: Vec<String>` | the generic type params in scope at this point in the walk; push/pop balanced via `with_type_param_scope` |
| `current_module: ModuleKey` | the module whose declarations are being lowered — set once per top-level declaration by the walk. The per-declaration half of the workspace state; its per-crate companion lives on `crate_ctx` (see below) |
| `declared_types: HashSet<String>` | every top-level type name the program declares, collected before the prelude is materialised: the prelude's exclusion list (`ctx/type_declarations.rs`) |
| `value_gestures: ValueGestureFns` | the functions synthesised for `copy` / `own` on a struct, and the copies whose body is owed |

## Per-crate state (`crate_ctx: CrateCtx`)

`ctx/crate_ctx.rs`. A workspace build installs one crate's context through
`enter_crate` before walking that member's declarations; the single-crate path
never calls the door, so the context stays at the root crate with no aliases
and no export entries — inert, which every reader already handles.

| Field | Role |
|---|---|
| `current_crate: CrateId` | the crate being lowered; stamped onto each `HirFunction` so two crates' identically-named items get distinct mangled symbols |
| `dep_aliases: HashMap<String, CrateId>` | the crate's `use <alias>::…` → `CrateId` map, consulted when a path root is neither a local name nor a stdlib module alias |
| `exports: ExportTable` | the whole-workspace `pub`-item index, filled crate-by-crate by `record_exports` and read by cross-crate resolution |

`enter_crate` is the door that installs `current_crate` and `dep_aliases` and
clears `current_module`; `record_exports` fills `exports` beside it.

The two halves are installed by the two steps of one loop iteration, so an alias
the export table does not back resolves every `dep::item` through it to
`Missing` (`ctx/crate_ctx.rs`, module `//!`). `resolve_crate_item` and
`crate_class_statics` are the readers.

The module whose declarations are being lowered is **per-declaration** state and
stays on `LowerCtx` as `current_module`, because a trait's default body and a
`when` method are grafted onto a class in another file: the module moves per
declaration while the crate does not.

## Monomorphisation state (`generics: GenericsCtx`)

`ctx/generics.rs`. Empty for a program that names no generic, so nothing
downstream has to ask whether generics were used.

| Field | Role |
|---|---|
| `instances: HashMap<(TypeId, InstantiationKey), TypeId>` | memoization of generic class instantiations, keyed `(template, concrete-arg identity)` |
| `free_fns: HashMap<(FunctionId, InstantiationKey), FunctionId>` | generic free-function monomorphisation cache |
| `param_bounds` / `trait_impl_targets` | resolved bounds per generic-class param (E0601) / exact types a trait's impl blocks equip |
| `depth: u32` | recursion guard for `try_instantiate` |
| `template_in_progress: Option<GenericOwner>` | the class or generic function being lowered, so a generic application written there becomes an abstract instance it owns; written only by `with_template_in_progress` |
| `abstract_uses: HashMap<GenericOwner, Vec<TypeId>>` | per generic class or function, the abstract instances it names, in first-named order; written by `note_abstract_use` |
| `awaited_elements: Vec<AwaitedElement>` | owned elements a collection was instantiated with while their declaration was only reserved; judged by `settle_awaited_elements` |

`InstantiationKey` is a newtype over the argument list's derived `Debug`
rendering, minted only by `InstantiationKey::of`.

`HirType` is `PartialEq` but neither `Eq` nor `Hash`, so a `Vec<HirType>` cannot
key a map directly; the newtype is what keeps the two caches on **one** identity
grammar instead of each spelling `format!("{args:?}")` for itself.

The rendering must stay structurally injective — a collision silently shares one
monomorphisation between two argument lists — and `test_instantiation_key_*` is
what holds it.

## Class-synthesis re-entry (`synthesis_guards: SynthesisGuards`)

`ctx/synthesis_guards.rs`. Two name sets, both private, reachable only through
balanced doors: `with_layout_in_progress` (a class whose `materialise` is
running, so its `field_layouts` entry does not exist yet) and
`with_extends_lookup` (a class whose parent lookup is running). A hand-written
`insert` / `remove` pair left a name behind on an early return and made every
later inheritance from that class report a cycle that was not there.

`parent_layout_block(parent)` is the single query: `None` when the parent can
be laid out, else `ParentBlock::CyclicExtends` (the hierarchy cycles) or
`ParentBlock::LayoutUnfinished` (the parent named this class from one of its
own fields). Two verdicts because they are different faults, asked in one
place because the second set is only meaningful once the first has said yes.

### One dispensation, three readers — `may_drop_unresolved_name`

Each stdlib `.axle` file is analysed on its own, so a name declared by a
sibling module does not resolve. Three sites would otherwise report it, and
each drops it in silence instead: an unresolved throwable
(`unknown_exception_policy` → `Degrade`), an unresolved class base
(`type_def::class_inherit::resolve_inherited_type`), an unresolved trait
supertype (`type_def::trait_def::resolve_trait_supertype`).

The predicate for all three is `LowerCtx::may_drop_unresolved_name`, and it is
**not** `is_stdlib_module`:

```rust
self.opts.is_stdlib_module && self.stdlib_meta.modules.is_empty()
```

`is_stdlib_module` alone answers *"this source may name a sibling"*.

The question the silence needs answered yes is *"this compilation is blind to
its siblings"*, and the two differ exactly where the dispensation stops being
warranted: the stdlib's own build is handed the pre-discovery view of every
sibling module (`axle_stdlib/build.rs`), so its metadata is never empty, and a
name that still fails there is a name that is wrong.

The empty-metadata case is the runtime's own `.axle` sources, which name types
the stdlib declares while the stdlib is built on top of them.

What a silent drop costs, per reader, and why none of it is visible:

| reader | dropped name becomes | consequence |
|---|---|---|
| `unknown_exception_policy` | a type with no class id in an `!` set | `exception_check` has nothing to compare and skips it |
| `resolve_inherited_type` | a class with no parent | its layout is its own fields alone, so **every inherited slot index is off by the base's field count** — and codegen transcribes those into GEP offsets |
| `resolve_trait_supertype` | a trait with one fewer contract | every declarer is checked against the shorter one |

Held by `test_may_drop_unresolved_name_only_without_a_sibling_view`, plus one
reader-level guard per site — each shown red against `is_stdlib_module` alone.

## Per-function state (`fn_ctx: FunctionCtx`)

`FunctionCtx` lives in `hir_builder/ctx/function_ctx.rs`. Reset by
`begin_function` at the start of every function body.

| Field | Role |
|---|---|
| `scope: ScopeEnv` | lexical scope for name resolution |
| `current_locals: Vec<HirLocal>` | locals introduced by the function being converted; drained into the resulting `HirFunction` at the end of assembly |
| `current_class: Option<TypeId>` | `Some(_)` while lowering a method/ctor/dtor body |
| `current_self_param: Option<ParamId>` | `ParamId` of the implicit `self` |
| `current_ctor_class: Option<TypeId>` | `Some(_)` only while lowering a **constructor** body; lets `lvalue::convert` permit `readonly`-field writes on `self` in the ctor and reject them everywhere else |
| `current_value_self: Option<(ParamId, HirType)>` | by-value `Self` receiver while lowering an impl-block body for a primitive |
| `bounds_scope: BoundsScope` | compile-time integer-range table |
| `null_scope: NullScope` | null-narrowing table |
| `type_scope: TypeScope` | flow type-narrowing table (`is` checks) |
| `next_local_id: IdAllocator<LocalId>` | per-function `LocalId` minter (checked monotone bump) |
| `next_param_id: IdAllocator<ParamId>` | per-function `ParamId` minter |
| `current_return_type: Option<HirType>` | declared return type of the body being lowered |
| `unsafe_depth: u32` | lexical nesting depth of `unsafe { … }` blocks; `> 0` permits raw-pointer ops (deref of `ptr<T>`, `i64 ↔ ptr` casts), else they are rejected with **E0707**. Per-function so a nested `fn` does not inherit the marker |
| `expected_lambda_sig: Option<FunctionSig>` | expected signature for the next lambda expression lowered; `take()`n by `lambda::check` to type an untyped lambda parameter from context |
| `rebound_names: HashSet<String>` | every name a whole-binding write in this body can reach (`a = …`, `a += …`, `a++`, `&a`); see below |
| `serving_trait: Option<TypeId>` | the trait whose default body is being lowered, so a bare `self.m()` there means that trait's `m` |
| `lambda_depth: u32` | lexical nesting depth of lambda bodies; `> 0` at a lambda's `check` marks a nested capturing closure, rejected with **E0700** |

**`rebound_names`** is read off the AST before the walk starts, because both
readers decide at the **declaration**: the array slot shape
(`var_decl::promote_array_size`) and whether the binding carries its
initialiser's range
([`bounds-analysis.md`](../typing/bounds-analysis.md#tier-0--what-infer-and-propagate-know)).

It is answered by name, so homonyms in sibling scopes share the answer. A false
*yes* costs a promotion or a range; a false *no* is unsound.

## Nested-function lowering: snapshot / restore

When the lowering walker enters a nested function, the entire per-fn
state needs to be saved and restored on exit. Enumerating the fields by
hand is an error-prone source of leaks (a forgotten `bounds_scope` /
`null_scope` would bleed into the parent), so the snapshot is an atomic
en-bloc swap:

```rust
// hir_builder/ctx/function_ctx.rs
impl FunctionCtx {
    pub(crate) fn snapshot(&mut self) -> FunctionCtx { std::mem::take(self) }
    pub(crate) fn restore(&mut self, snap: FunctionCtx) { *self = snap; }
}
```

`LowerCtx::save_function_state` and `restore_function_state`
(`hir_builder/ctx/snapshot.rs`) are the two doors under the walker. The walker
does not call them by hand: `LowerFnCtx` (`hir_builder/ctx/snapshot.rs`) is a
`Drop` guard that takes the snapshot when it is built and restores it when it
is dropped, so an early return from the nested body still restores the parent.
`hir_builder/stmt/nested.rs` constructs it around each nested function.

```text
  stmt::nested::lower_function
          │
          ▼
  LowerFnCtx::new ── save_function_state: fn_ctx moved out as the snapshot,
          │          fn_ctx reset to FunctionCtx::fresh()
          ▼
  function::convert (the nested body, on the blank slate)
          │
          ▼
  drop(LowerFnCtx) ── restore_function_state: the snapshot is put back
```

Any new per-fn field added to `FunctionCtx` is captured by the swap
without touching the snapshot site — the bug class is closed
structurally.

A nested `fn` sees none of its parent's locals:

```axle
fn main() : void {
    let base : i32 = 1;
    fn twice(n : i32) : i32 { return n * 2; }
    twice(base);
}
```

A bare reference to `base` inside `twice` is **E0002**.

Guard: `with_narrowed_guard_balances_all_three_frames`
(`ctx/scope_doors.rs`), `test_may_drop_unresolved_name_only_without_a_sibling_view`
(`ctx/lower_ctx.rs`).

## Minting helpers

The boilerplate every lowering site repeats is absorbed by inherent
constructors on `LowerCtx`:

- `make_expr(span, ty, kind)` / `make_error(span, ty)` — mint a node id
  and build the expression (the error form is the placeholder for a
  lowering that failed — never a `TypeId::new(0)` sentinel).
- `make_call(span, ty, target, args, callee_span)` — the shortcut over
  `NodeBuilder::build_call`; the per-site `CallEffect` is stamped later
  by `hir_analyses::call_effects`, except `CallReturn`, which `make_call`
  writes from the callee's catalogue row because the flow facts that read
  it run while the body is still being lowered.
- `push_local(id, name, ty, span)` — push `HirLocal::new(id, name, ty,
  span)` onto `fn_ctx.current_locals`; the analysis-phase fields keep
  their defaults until their passes stamp them. Sites needing a
  non-default field still build `HirLocal { field, ..HirLocal::new(…) }`.

## Scope helpers

- `with_type_param_scope(params, f)` — push generic params, run `f`,
  pop. Outer params stay visible from inside (stack semantics).
- `with_scope(f)` — push `scope` + `bounds_scope` + `null_scope` +
  `type_scope`, run `f`, pop all four in reverse order. The single push/pop
  point for every nested-scope lowering site (block, if, while, for-loop,
  try-resources, lambda, match-arm, catch).
- `with_narrowed_guard(cond, guard, f)` (`Guard::Holds` / `Guard::Fails`) — push the three *narrowing* frames
  only, propagate `cond` (or its negation) into them, run `f`, pop. The
  lexical `scope` frame is left to the inner block, which opens its own.
- `with_proven_non_null(key, f)` — the single-binding sibling: records a proof
  the `?.` desugar holds rather than a condition the source wrote.
- `with_unsafe(f)` — raise `unsafe_depth` around `f`, restore on exit.
  Wrapped around an `unsafe { … }` block's body lowering so the
  raw-pointer gates (`in_unsafe()`) accept `ptr<T>` deref / `i64 ↔ ptr`
  casts inside it.

All four live in `ctx/scope_doors.rs` and are balanced for the normal return
path only: `f` returns by value and production code never panics (CONV-023),
so the pops always run. None is a `Drop` guard.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Balancing of the scope doors | `with_scope`, `with_narrowed_guard`, `with_proven_non_null` and `with_unsafe` are not `Drop` guards: a panic inside `f` would leave the frame pushed | `ctx/scope_doors.rs` |

## See also

- [`../pipeline/pre-passes.md`](../pipeline/pre-passes.md) — when LowerCtx is created
- [`type-resolution.md`](type-resolution.md) — how LowerCtx resolves types
- [`../typing/nullable-narrowing.md`](../typing/nullable-narrowing.md) — `null_scope` usage